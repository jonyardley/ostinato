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

/// A session's transcripts: the main ones fail the price when they cannot be
/// read, the subagents' are counted and left out.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// `<project>/<session>.jsonl`, once per project folder that has it.
    pub main: Vec<PathBuf>,
    /// `<project>/<session>/subagents/**/*.jsonl`.
    pub subagents: Vec<PathBuf>,
    /// Folders or entries inside the session's subagents folder that could
    /// not be read.
    pub unreadable: u64,
}

impl Found {
    fn is_empty(&self) -> bool {
        self.main.is_empty() && self.subagents.is_empty()
    }

    /// Drops a file reached twice, say through a symlinked project folder,
    /// so it is priced once.
    fn dedupe(&mut self) {
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for list in [&mut self.main, &mut self.subagents] {
            list.retain(|path| {
                seen.insert(fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
            });
        }
    }
}

/// Every `.jsonl` file under `dir`, any depth, never following a symlink.
/// A folder or entry that cannot be read is counted in `unreadable` and
/// skipped; a folder that does not exist holds nothing.
fn jsonl_files_under(dir: &Path, files: &mut Vec<PathBuf>, unreadable: &mut u64) {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            *unreadable += 1;
            return;
        }
    };
    for entry in read {
        let Ok(entry) = entry else {
            *unreadable += 1;
            continue;
        };
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            *unreadable += 1;
            continue;
        };
        if kind.is_dir() {
            jsonl_files_under(&path, files, unreadable);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(path);
        }
    }
}

/// Adds the session's main transcript and its subagents' transcripts inside
/// one project folder. Symlinks to the project folder or the main transcript
/// are followed. A project folder that cannot be read is skipped, since it
/// may not be this session's.
fn files_in_project(project: &Path, session_id: &str, found: &mut Found) {
    let main = project.join(format!("{session_id}.jsonl"));
    if fs::metadata(&main).is_ok_and(|meta| meta.is_file()) {
        found.main.push(main);
    }
    let session_dir = project.join(session_id);
    if fs::metadata(&session_dir).is_ok_and(|meta| meta.is_dir()) {
        let mut subagents = Vec::new();
        jsonl_files_under(
            &session_dir.join("subagents"),
            &mut subagents,
            &mut found.unreadable,
        );
        subagents.sort();
        found.subagents.extend(subagents);
    }
}

/// Every transcript for the session under `roots`. When `cwd` is given the
/// search starts in that directory's project folder, and widens to every
/// project folder only if the session is not there. Project folders that
/// cannot be read are skipped.
///
/// # Errors
///
/// [`PriceError::Io`] when a root folder cannot be listed and the session
/// was not found under any other.
pub(crate) fn find_transcripts(
    roots: &[PathBuf],
    session_id: &str,
    cwd: Option<&Path>,
) -> Result<Found, PriceError> {
    if let Some(cwd) = cwd {
        let name = project_folder_name(cwd);
        let mut found = Found::default();
        for root in roots {
            files_in_project(&root.join(&name), session_id, &mut found);
        }
        if !found.is_empty() {
            found.dedupe();
            return Ok(found);
        }
    }
    let mut found = Found::default();
    let mut unlisted: Option<PriceError> = None;
    for root in roots {
        let read = match fs::read_dir(root) {
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                unlisted.get_or_insert_with(|| io_error(root, e));
                continue;
            }
        };
        let mut projects: Vec<PathBuf> = read
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| fs::metadata(path).is_ok_and(|meta| meta.is_dir()))
            .collect();
        projects.sort();
        for project in projects {
            files_in_project(&project, session_id, &mut found);
        }
    }
    if found.is_empty()
        && let Some(error) = unlisted
    {
        return Err(error);
    }
    found.dedupe();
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
    /// Read loosely, since it may be anything on the lines that do not
    /// matter; an assistant line's object is then read as a [`Message`].
    message: Option<serde_json::Value>,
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

/// Reads one transcript. See [`read_lines`].
pub(crate) fn read_usage(path: &Path) -> Result<FileUsage, PriceError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    read_lines(BufReader::new(file), path)
}

/// Reads a transcript's lines. A line that is not valid JSON, or an
/// assistant line whose message or usage has the wrong shape (a negative or
/// quoted token count, say), is counted and skipped; so is a half written
/// last line, which a live session's transcript can end with. A request
/// spread over several lines is counted once, by its request id (or its
/// message id when it has no request id), with its first line's usage: the
/// lines of one request repeat the same usage. Synthetic messages and
/// requests that used no tokens are skipped.
fn read_lines(mut reader: impl BufRead, path: &Path) -> Result<FileUsage, PriceError> {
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
        let Some(value @ serde_json::Value::Object(_)) = line.message else {
            continue;
        };
        let Ok(message) = serde_json::from_value::<Message>(value) else {
            usage.malformed_lines += 1;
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

    fn read(text: &str) -> FileUsage {
        read_lines(text.as_bytes(), Path::new("test.jsonl")).unwrap()
    }

    #[test]
    fn usage_of_the_wrong_shape_is_malformed_not_ignored() {
        let usage = read(concat!(
            r#"{"type":"assistant","requestId":"r1","message":{"model":"m","usage":{"input_tokens":-5}}}"#,
            "\n",
            r#"{"type":"assistant","requestId":"r2","message":{"model":"m","usage":{"input_tokens":"100"}}}"#,
            "\n",
            r#"{"type":"assistant","requestId":"r3","message":{"model":"m","usage":"none"}}"#,
            "\n",
            r#"{"type":"assistant","requestId":"r4","message":{"model":"m","usage":{"input_tokens":100}}}"#,
            "\n",
        ));
        assert_eq!(usage.malformed_lines, 3);
        assert_eq!(usage.requests.len(), 1);
        assert_eq!(usage.requests[0].counts.input, 100);
    }

    #[test]
    fn a_message_that_is_not_an_object_is_ignored() {
        let usage = read(concat!(
            r#"{"type":"assistant","message":"text"}"#,
            "\n",
            r#"{"type":"user","message":{"usage":{"input_tokens":-1}}}"#,
            "\n",
        ));
        assert_eq!(usage.malformed_lines, 0);
        assert!(usage.requests.is_empty());
    }

    #[test]
    fn a_half_written_last_line_is_counted_as_malformed() {
        let usage = read(concat!(
            r#"{"type":"assistant","requestId":"r1","message":{"model":"m","usage":{"output_tokens":7}}}"#,
            "\n",
            r#"{"type":"assistant","requestId":"r2","message":{"model":"m","usa"#,
        ));
        assert_eq!(usage.malformed_lines, 1);
        assert_eq!(usage.requests.len(), 1);
    }

    #[test]
    fn a_count_too_large_to_price_exactly_is_refused() {
        let huge = serde_json::from_str::<Usage>(r#"{"output_tokens":99999999999}"#).unwrap();
        assert!(huge.counts().is_none());
    }
}
