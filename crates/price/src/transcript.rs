//! Finding a session's transcripts and reading the usage out of them.

use crate::PriceError;
use crate::table::Counts;
use serde::Deserialize;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

/// The folders that may hold transcripts when the query names none: the
/// `projects` folder under `CLAUDE_CONFIG_DIR` if set, then under
/// `~/.claude`, without repeats.
pub(crate) fn default_roots(config_dir: Option<OsString>, home: Option<OsString>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let candidates = [
        config_dir
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("projects")),
        home.filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join(".claude").join("projects")),
    ];
    for root in candidates.into_iter().flatten() {
        let real = fs::canonicalize(&root).unwrap_or(root);
        if !roots.contains(&real) {
            roots.push(real);
        }
    }
    roots
}

/// The project folder name Claude Code uses for a working directory: every
/// character that is not an ASCII letter or digit becomes a dash.
pub(crate) fn project_folder_name(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Whether `id` is safe to use as a file name: not empty, no separators and
/// not a dot segment.
pub(crate) fn is_plain_name(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\', '\0'])
}

fn io_error(path: &Path, source: io::Error) -> PriceError {
    PriceError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The entries of a folder, or none when the folder does not exist.
fn entries(dir: &Path) -> Result<Vec<fs::DirEntry>, PriceError> {
    match fs::read_dir(dir) {
        Ok(read) => read
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| io_error(dir, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(io_error(dir, e)),
    }
}

/// Every `.jsonl` file under `dir`, any depth, never following a symlink.
fn jsonl_files_under(dir: &Path, found: &mut Vec<PathBuf>) -> Result<(), PriceError> {
    for entry in entries(dir)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io_error(&path, e))?;
        if kind.is_dir() {
            jsonl_files_under(&path, found)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            found.push(path);
        }
    }
    Ok(())
}

/// The session's main transcript and its subagents' transcripts inside one
/// project folder: `<project>/<session>.jsonl` and
/// `<project>/<session>/subagents/**/*.jsonl`.
fn files_in_project(project: &Path, session_id: &str) -> Result<Vec<PathBuf>, PriceError> {
    let mut found = Vec::new();
    let main = project.join(format!("{session_id}.jsonl"));
    if fs::symlink_metadata(&main).is_ok_and(|meta| meta.is_file()) {
        found.push(main);
    }
    let mut subagents = Vec::new();
    jsonl_files_under(&project.join(session_id).join("subagents"), &mut subagents)?;
    subagents.sort();
    found.extend(subagents);
    Ok(found)
}

/// Every transcript for the session under `roots`. When `cwd` is given the
/// search starts in that directory's project folder, and widens to every
/// project folder only if the session is not there.
pub(crate) fn find_transcripts(
    roots: &[PathBuf],
    session_id: &str,
    cwd: Option<&Path>,
) -> Result<Vec<PathBuf>, PriceError> {
    if let Some(cwd) = cwd {
        let name = project_folder_name(cwd);
        let mut found = Vec::new();
        for root in roots {
            found.extend(files_in_project(&root.join(&name), session_id)?);
        }
        if !found.is_empty() {
            return Ok(found);
        }
    }
    let mut found = Vec::new();
    for root in roots {
        let mut projects: Vec<PathBuf> = entries(root)?
            .into_iter()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect();
        projects.sort();
        for project in projects {
            found.extend(files_in_project(&project, session_id)?);
        }
    }
    Ok(found)
}

/// The fields of a transcript line that pricing reads. Every other field,
/// and every other kind of line, is ignored.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<MessageField>,
}

/// A line's `message` is an object on the lines that matter and may be
/// anything else on the lines that do not.
#[derive(Deserialize)]
#[serde(untagged)]
enum MessageField {
    Body(Message),
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

impl Usage {
    /// The counts, or `None` when one is too large to price exactly. The
    /// five minute write count is the total written less the one hour
    /// count, as the usage report does it.
    fn counts(&self) -> Option<Counts> {
        let (five, hour) = self.cache_creation.as_ref().map_or((None, None), |c| {
            (c.ephemeral_5m_input_tokens, c.ephemeral_1h_input_tokens)
        });
        let hour = hour.unwrap_or(0);
        let written = self
            .cache_creation_input_tokens
            .unwrap_or_else(|| five.unwrap_or(0).saturating_add(hour));
        let hour = hour.min(written);
        Some(Counts {
            input: u32::try_from(self.input_tokens.unwrap_or(0)).ok()?,
            output: u32::try_from(self.output_tokens.unwrap_or(0)).ok()?,
            cache_read: u32::try_from(self.cache_read_input_tokens.unwrap_or(0)).ok()?,
            cache_write_5m: u32::try_from(written - hour).ok()?,
            cache_write_1h: u32::try_from(hour).ok()?,
        })
    }
}

/// One priced request, ready to add to a model's row.
#[derive(Debug)]
pub(crate) struct Request {
    pub model: String,
    pub counts: Counts,
}

/// Everything read from one transcript file.
#[derive(Debug, Default)]
pub(crate) struct FileUsage {
    pub requests: Vec<Request>,
    pub malformed_lines: u64,
}

/// Reads one transcript. A line that is not valid JSON, or whose usage cannot
/// be read, is counted and skipped. A request spread over several lines is
/// counted once, by its request id (or its message id when it has no request
/// id); synthetic messages and requests that used no tokens are skipped.
pub(crate) fn read_usage(path: &Path) -> Result<FileUsage, PriceError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut reader = BufReader::new(file);
    let mut usage = FileUsage::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|e| io_error(path, e))?;
        if read == 0 {
            break;
        }
        if buffer.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(line) = serde_json::from_slice::<Line>(&buffer) else {
            usage.malformed_lines += 1;
            continue;
        };
        if line.kind.as_deref() != Some("assistant") {
            continue;
        }
        let Some(MessageField::Body(message)) = line.message else {
            continue;
        };
        let Some(raw) = message.usage else {
            continue;
        };
        let model = message.model.unwrap_or_else(|| "unknown".to_owned());
        if model == "<synthetic>" {
            continue;
        }
        let Some(counts) = raw.counts() else {
            usage.malformed_lines += 1;
            continue;
        };
        if counts.input == 0
            && counts.output == 0
            && counts.cache_read == 0
            && counts.cache_write_5m == 0
            && counts.cache_write_1h == 0
        {
            continue;
        }
        if let Some(key) = line.request_id.or(message.id)
            && !seen.insert(key)
        {
            continue;
        }
        usage.requests.push(Request { model, counts });
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_folder_names_replace_every_symbol_with_a_dash() {
        assert_eq!(
            project_folder_name(Path::new("/Users/someone/.config/app")),
            "-Users-someone--config-app"
        );
        assert_eq!(
            project_folder_name(Path::new("/work/my project")),
            "-work-my-project"
        );
    }

    #[test]
    fn plain_names_exclude_paths_and_dot_segments() {
        assert!(is_plain_name("0196d07f-88f9-42a2-99a3-d6d38c1fa17b"));
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "a\0b"] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn default_roots_prefer_the_config_dir_and_drop_repeats() {
        let roots = default_roots(Some("/cfg".into()), Some("/home/me".into()));
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/cfg/projects"),
                PathBuf::from("/home/me/.claude/projects")
            ]
        );
        let same = default_roots(Some("/home/me/.claude".into()), Some("/home/me".into()));
        assert_eq!(same, vec![PathBuf::from("/home/me/.claude/projects")]);
        assert_eq!(
            default_roots(Some(OsString::new()), None),
            Vec::<PathBuf>::new()
        );
    }

    fn usage(json: &str) -> Counts {
        serde_json::from_str::<Usage>(json)
            .unwrap()
            .counts()
            .unwrap()
    }

    #[test]
    fn five_minute_writes_are_the_total_less_the_hour_writes() {
        let counts = usage(
            r#"{"cache_creation_input_tokens":100,"cache_creation":{"ephemeral_5m_input_tokens":30,"ephemeral_1h_input_tokens":70}}"#,
        );
        assert_eq!((counts.cache_write_5m, counts.cache_write_1h), (30, 70));
        let no_split = usage(r#"{"cache_creation_input_tokens":100}"#);
        assert_eq!((no_split.cache_write_5m, no_split.cache_write_1h), (100, 0));
        let only_split = usage(
            r#"{"cache_creation":{"ephemeral_5m_input_tokens":5,"ephemeral_1h_input_tokens":7}}"#,
        );
        assert_eq!(
            (only_split.cache_write_5m, only_split.cache_write_1h),
            (5, 7)
        );
    }

    #[test]
    fn an_hour_count_above_the_total_is_clamped() {
        let counts = usage(
            r#"{"cache_creation_input_tokens":10,"cache_creation":{"ephemeral_1h_input_tokens":99}}"#,
        );
        assert_eq!((counts.cache_write_5m, counts.cache_write_1h), (0, 10));
    }

    #[test]
    fn a_count_too_large_to_price_exactly_is_refused() {
        let huge = serde_json::from_str::<Usage>(r#"{"output_tokens":99999999999}"#).unwrap();
        assert!(huge.counts().is_none());
    }
}
