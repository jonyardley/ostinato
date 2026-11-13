//! Record files: where they live, appending a line, reading them back and
//! checking them against the format.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::line::{LineError, Parsed, check_project, parse_line};
use crate::{Line, RecordError};

/// The folder that holds every project's record: `$OSTINATO_HOME` when it
/// is set and not empty, otherwise `~/.local/state/ostinato/records/`.
///
/// # Errors
///
/// [`RecordError::NoHome`] when neither `$OSTINATO_HOME` nor a home folder
/// can be found.
pub fn records_dir() -> Result<PathBuf, RecordError> {
    if let Some(home) = std::env::var_os("OSTINATO_HOME").filter(|home| !home.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    let home = std::env::home_dir()
        .filter(|home| !home.as_os_str().is_empty())
        .ok_or(RecordError::NoHome)?;
    Ok(home.join(".local/state/ostinato/records"))
}

/// The record file for a project (`owner/repo`) inside `dir`, named
/// `owner__repo.jsonl` in lower case, so `Owner/Repo` and `owner/repo`
/// share one file.
///
/// # Errors
///
/// [`RecordError::Invalid`] when the project is not `owner/repo` made of
/// letters, digits, dots, dashes and underscores, so a name can never reach
/// outside `dir`.
pub fn record_path(dir: &Path, project: &str) -> Result<PathBuf, RecordError> {
    check_project(project).map_err(RecordError::Invalid)?;
    let name = project.to_lowercase().replacen('/', "__", 1);
    Ok(dir.join(format!("{name}.jsonl")))
}

/// Appends one line to the record at `path`, creating the file and its
/// folder when they are missing. The line is checked against the format
/// first, then written with one write under an exclusive lock on the file,
/// so writers never interleave. A file that does not end in a newline, left
/// by a write that did not finish, gets one first, so the torn line stays
/// on its own.
///
/// # Errors
///
/// [`RecordError::Invalid`] when the line does not match the format, and
/// [`RecordError::Io`] when the file cannot be opened, locked or written.
pub fn append(path: &Path, line: &Line) -> Result<(), RecordError> {
    let text = line.to_json().map_err(RecordError::Invalid)?;
    let io = |source| RecordError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)
        .map_err(io)?;
    file.lock().map_err(io)?;
    let mut out = String::with_capacity(text.len() + 2);
    if !ends_in_newline(&mut file).map_err(io)? {
        out.push('\n');
    }
    out.push_str(&text);
    out.push('\n');
    file.write_all(out.as_bytes()).map_err(io)?;
    file.sync_data().map_err(io)?;
    file.unlock().map_err(io)
}

/// True when the file is empty or its last byte is a newline.
fn ends_in_newline(file: &mut File) -> std::io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0_u8];
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

/// Reads every line of the record at `path`. Torn lines and lines readers
/// skip (an unknown event, a newer version) are left out.
///
/// # Errors
///
/// [`RecordError::Io`] when the file cannot be read, and
/// [`RecordError::Malformed`] for the first line that does not match the
/// format; `osti check` lists them all.
pub fn read(path: &Path) -> Result<Vec<Line>, RecordError> {
    let mut lines = Vec::new();
    for (number, outcome) in scan(path)? {
        match outcome {
            Scanned::Line(line) => lines.push(line),
            Scanned::Skipped(_) | Scanned::Torn => {}
            Scanned::Invalid(message) => {
                return Err(RecordError::Malformed {
                    path: path.to_path_buf(),
                    line: number,
                    message,
                });
            }
        }
    }
    Ok(lines)
}

/// What [`check`] found in a record file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReport {
    /// Lines of known events that match the format.
    pub lines: usize,
    /// Lines that do not match the format, with their line numbers.
    pub problems: Vec<(usize, String)>,
    /// Lines readers skip, with their line numbers and why: an unknown
    /// event, or a newer version.
    pub skipped: Vec<(usize, String)>,
    /// The numbers of torn lines, which readers skip.
    pub torn: Vec<usize>,
}

impl CheckReport {
    /// True when no line breaks the format. Skipped and torn lines are not
    /// problems.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Checks the record at `path` against the format, line by line, for
/// `osti check`.
///
/// # Errors
///
/// [`RecordError::Io`] when the file cannot be read.
pub fn check(path: &Path) -> Result<CheckReport, RecordError> {
    let mut report = CheckReport::default();
    for (number, outcome) in scan(path)? {
        match outcome {
            Scanned::Line(_) => report.lines += 1,
            Scanned::Skipped(why) => report.skipped.push((number, why)),
            Scanned::Torn => report.torn.push(number),
            Scanned::Invalid(message) => report.problems.push((number, message)),
        }
    }
    Ok(report)
}

/// One line of a file, as [`scan`] found it.
enum Scanned {
    Line(Line),
    Skipped(String),
    Torn,
    Invalid(String),
}

/// Reads the file at `path` and sorts each line, numbered from 1. The last
/// line, when it has no newline and does not parse, is torn whatever the
/// parser says, since a write cut short can stop anywhere.
fn scan(path: &Path) -> Result<Vec<(usize, Scanned)>, RecordError> {
    let bytes = std::fs::read(path).map_err(|source| RecordError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let ends_in_newline = bytes.last().is_none_or(|last| *last == b'\n');
    let mut pieces: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
    if ends_in_newline {
        pieces.pop();
    }
    let count = pieces.len();
    let mut scanned = Vec::with_capacity(count);
    for (index, piece) in pieces.into_iter().enumerate() {
        let unfinished = !ends_in_newline && index + 1 == count;
        let outcome = match std::str::from_utf8(piece) {
            // A write cut short inside a character leaves it unfinished at
            // the end of the line.
            Err(err) if unfinished || err.error_len().is_none() => Scanned::Torn,
            Err(_) => Scanned::Invalid("not UTF-8 text".to_owned()),
            Ok(text) if text.trim().is_empty() => Scanned::Invalid("an empty line".to_owned()),
            Ok(text) => match parse_line(text) {
                Ok(Parsed::Line(line)) => Scanned::Line(line),
                Ok(Parsed::Skipped(why)) => Scanned::Skipped(why),
                Err(LineError::Torn) => Scanned::Torn,
                Err(LineError::Invalid(_)) if unfinished => Scanned::Torn,
                Err(LineError::Invalid(message)) => Scanned::Invalid(message),
            },
        };
        scanned.push((index + 1, outcome));
    }
    Ok(scanned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh, empty folder under the system's temporary folder.
    fn scratch() -> PathBuf {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ostinato-record-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stage(n: usize) -> Line {
        Line::new(
            "2026-11-13T14:02:11Z",
            "r-1",
            Event::Stage {
                item: format!("intrada#{}", n + 1),
                url: None,
                stage: "built".to_owned(),
                attempt: Some(1),
                sessions: Vec::new(),
            },
        )
    }

    #[test]
    fn record_paths_are_one_file_per_project() {
        let dir = Path::new("/records");
        assert_eq!(
            record_path(dir, "jonyardley/intrada").unwrap(),
            Path::new("/records/jonyardley__intrada.jsonl")
        );
        assert_eq!(
            record_path(dir, "JonYardley/Intrada").unwrap(),
            Path::new("/records/jonyardley__intrada.jsonl")
        );
        assert_eq!(
            record_path(dir, "a-b/c.d_e").unwrap(),
            Path::new("/records/a-b__c.d_e.jsonl")
        );
    }

    #[test]
    fn a_project_cannot_reach_outside_the_folder() {
        for bad in [
            "", "intrada", "a/b/c", "../x", "x/..", "./x", "/x", "x/", "a/b c", "a\\b/c", "a/b\nc",
            "..", "a/.",
        ] {
            assert!(
                matches!(
                    record_path(Path::new("/r"), bad),
                    Err(RecordError::Invalid(_))
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn appended_lines_read_back() {
        let dir = scratch();
        let path = dir.join("deep/down/o__r.jsonl");
        for n in 0..3 {
            append(&path, &stage(n)).unwrap();
        }
        let lines = read(&path).unwrap();
        assert_eq!(lines, (0..3).map(stage).collect::<Vec<_>>());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.ends_with('\n'));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bad_line_is_never_written() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let bad = Line::new("now", "r", Event::RunEnded { attempts: None });
        assert!(matches!(append(&path, &bad), Err(RecordError::Invalid(_))));
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writers_at_once_never_interleave() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    for n in 0..40 {
                        append(path, &stage(writer * 100 + n)).unwrap();
                    }
                });
            }
        });
        let report = check(&path).unwrap();
        assert_eq!(report.lines, 320);
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(report.torn, Vec::<usize>::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_torn_last_line_is_skipped_and_the_next_append_starts_fresh() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        append(&path, &stage(0)).unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(br#"{"v":1,"at":"2026-11-13T14:0"#).unwrap();
        drop(file);
        assert_eq!(read(&path).unwrap(), vec![stage(0)]);
        assert_eq!(check(&path).unwrap().torn, vec![2]);
        append(&path, &stage(1)).unwrap();
        assert_eq!(read(&path).unwrap(), vec![stage(0), stage(1)]);
        let report = check(&path).unwrap();
        assert_eq!(report.torn, vec![2]);
        assert!(report.is_clean());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_torn_inside_a_character_stays_torn_after_the_next_append() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let mut whole = br#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"parked","item":"a#1","reason":"x","question":"Caf"#.to_vec();
        whole.extend(b"\xc3\xa9?\"}");
        let cut = whole.iter().position(|b| *b == 0xc3).unwrap() + 1;
        std::fs::write(&path, whole.get(..cut).unwrap()).unwrap();
        assert_eq!(read(&path).unwrap(), Vec::new());
        append(&path, &stage(0)).unwrap();
        assert_eq!(read(&path).unwrap(), vec![stage(0)]);
        let report = check(&path).unwrap();
        assert_eq!(report.torn, vec![1]);
        assert!(report.is_clean(), "{report:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_last_line_without_a_newline_that_parses_is_kept() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let text = stage(0).to_json().unwrap();
        std::fs::write(&path, &text).unwrap();
        assert_eq!(read(&path).unwrap(), vec![stage(0)]);
        append(&path, &stage(1)).unwrap();
        assert_eq!(read(&path).unwrap(), vec![stage(0), stage(1)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bad_line_in_the_middle_fails_read_and_shows_in_check() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let good = stage(0).to_json().unwrap();
        let unknown = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"board_synced"}"#;
        let bad = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked"}"#;
        let mut bytes = format!("{good}\n{unknown}\n{bad}\n\n{good}\n").into_bytes();
        bytes.extend(b"\xff\n");
        std::fs::write(&path, bytes).unwrap();
        match read(&path) {
            Err(RecordError::Malformed { line, message, .. }) => {
                assert_eq!(line, 3);
                assert!(message.contains("missing item"), "{message}");
            }
            other => panic!("expected malformed, got {other:?}"),
        }
        let report = check(&path).unwrap();
        assert_eq!(report.lines, 2);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped.first().map(|s| s.0), Some(2));
        let numbers: Vec<usize> = report.problems.iter().map(|p| p.0).collect();
        assert_eq!(numbers, [3, 4, 6]);
        assert!(!report.is_clean());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let dir = scratch();
        assert!(matches!(
            read(&dir.join("none.jsonl")),
            Err(RecordError::Io { .. })
        ));
        assert!(matches!(
            check(&dir.join("none.jsonl")),
            Err(RecordError::Io { .. })
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_file_has_no_lines() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        std::fs::write(&path, "").unwrap();
        assert_eq!(read(&path).unwrap(), Vec::new());
        assert_eq!(check(&path).unwrap(), CheckReport::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
