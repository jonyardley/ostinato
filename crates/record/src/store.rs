//! Record files: where they live, appending a line, reading them back and
//! checking them against the format.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::line::{LineError, Parsed, check_project, consistent, parse_line};
use crate::runs::{Run, runs};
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
    append_lines(path, &[line.to_json().map_err(RecordError::Invalid)?])
}

/// Appends `texts`, lines already checked against the format, as
/// [`append`] does one: in one write under the file's lock.
pub(crate) fn append_lines(path: &Path, texts: &[String]) -> Result<(), RecordError> {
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
    let mut out = String::new();
    if !ends_in_newline(&mut file).map_err(io)? {
        out.push('\n');
    }
    for text in texts {
        out.push_str(text);
        out.push('\n');
    }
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

/// A record as readers see it: the lines they keep, the malformed lines
/// they skipped, and the runs worked out from the lines they keep.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Record {
    /// Every line readers keep, in file order.
    pub lines: Vec<Line>,
    /// Lines that break the format and were skipped, with their line
    /// numbers and what is wrong with each. A reader shows a warning for
    /// each, since what it reports may be missing what they held.
    pub malformed: Vec<(usize, String)>,
    /// The runs, worked out from the kept lines when the file was read.
    runs: Vec<Run>,
}

impl Record {
    /// The runs in the record, in the order they started, each with how
    /// it ended: at its own `run_ended`, closed by a later `run_started`
    /// for the same project (ended, outcome unknown), or still running.
    /// They are worked out when the file is read, so changing
    /// [`Record::lines`] afterwards does not change them.
    #[must_use]
    pub fn runs(&self) -> Vec<Run> {
        self.runs.clone()
    }
}

/// Reads the record at `path` as readers do. Torn lines and lines readers
/// skip (an unknown event, a newer version) are left out. A line that
/// breaks the format in any other way, such as a known event missing a
/// field, is left out too and listed in [`Record::malformed`], so one bad
/// line never hides the rest. A line that names a session or a cap twice
/// is kept, and an outcome this version does not know is kept as text;
/// `osti check` reports the first as a problem.
///
/// # Errors
///
/// [`RecordError::Io`] when the file cannot be read.
pub fn read(path: &Path) -> Result<Record, RecordError> {
    let sorted = sort(path)?;
    let runs = sorted.runs();
    Ok(Record {
        lines: sorted.kept.into_iter().map(|(_, line)| line).collect(),
        malformed: sorted.invalid,
        runs,
    })
}

/// What [`check`] found in a record file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReport {
    /// Lines of known events that match the format. A line in `problems`
    /// is not counted here, even when readers keep it.
    pub lines: usize,
    /// Lines that do not match the format, with their line numbers, in
    /// file order.
    pub problems: Vec<(usize, String)>,
    /// Lines readers skip, with their line numbers and why: an unknown
    /// event, or a newer version.
    pub skipped: Vec<(usize, String)>,
    /// The numbers of torn lines, which readers skip.
    pub torn: Vec<usize>,
    /// Every run, worked out from the lines readers keep, as
    /// [`Record::runs`] gives them. A run that never ended is not a
    /// problem: lines are only ever appended, so it could never be put
    /// right.
    pub runs: Vec<Run>,
    /// The numbers of the lines readers cannot read and leave out, in
    /// order: the problem lines they skip and the torn lines. Any of them
    /// may have been a `run_started` or a `run_ended`, so a run that
    /// started before one may have ended other than as `runs` says.
    pub unread: Vec<usize>,
}

impl CheckReport {
    /// True when no line breaks the format. Skipped and torn lines, and
    /// runs that never ended, are not problems.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Checks the record at `path` against the format, line by line, for
/// `osti check`, and works out its runs.
///
/// # Errors
///
/// [`RecordError::Io`] when the file cannot be read.
pub fn check(path: &Path) -> Result<CheckReport, RecordError> {
    let sorted = sort(path)?;
    let mut report = CheckReport {
        runs: sorted.runs(),
        ..CheckReport::default()
    };
    for (number, line) in &sorted.kept {
        match consistent(line) {
            Ok(()) => report.lines += 1,
            Err(message) => report.problems.push((*number, message)),
        }
    }
    report.unread = sorted
        .invalid
        .iter()
        .map(|(number, _)| *number)
        .chain(sorted.torn.iter().copied())
        .collect();
    report.unread.sort_unstable();
    report.problems.extend(sorted.invalid);
    report.problems.sort_by_key(|(number, _)| *number);
    report.skipped = sorted.skipped;
    report.torn = sorted.torn;
    Ok(report)
}

/// The lines of a record file sorted as readers see them, each with its
/// line number, in file order. [`read`] and [`check`] both start here, so
/// they always agree on which lines readers keep.
#[derive(Default)]
struct Sorted {
    /// The lines readers keep.
    kept: Vec<(usize, Line)>,
    /// Lines readers skip, with why: an unknown event, or a newer version.
    skipped: Vec<(usize, String)>,
    /// Torn lines, which readers skip.
    torn: Vec<usize>,
    /// Lines that break the format and are left out, with what is wrong.
    invalid: Vec<(usize, String)>,
}

impl Sorted {
    /// The runs worked out from the kept lines.
    fn runs(&self) -> Vec<Run> {
        runs(self.kept.iter().map(|(number, line)| (*number, line)))
    }
}

/// Reads the file at `path` and sorts its lines with [`scan`].
fn sort(path: &Path) -> Result<Sorted, RecordError> {
    let mut sorted = Sorted::default();
    for (number, outcome) in scan(path)? {
        match outcome {
            Scanned::Line(line) => sorted.kept.push((number, line)),
            Scanned::Skipped { why, .. } => sorted.skipped.push((number, why)),
            Scanned::Torn => sorted.torn.push(number),
            Scanned::Invalid { why, .. } => sorted.invalid.push((number, why)),
        }
    }
    Ok(sorted)
}

/// One line of a file, as [`scan`] found it. A line left out keeps its
/// text, when it is UTF-8, for a reader that must judge what it held.
pub(crate) enum Scanned {
    Line(Line),
    Skipped { why: String, text: String },
    Torn,
    Invalid { why: String, text: Option<String> },
}

/// Reads the file at `path` and sorts each line, numbered from 1. A line is
/// torn only when it can be a write cut short: it stops in the middle of a
/// JSON value, or its last character is cut in two and what comes before
/// stops in the middle of a JSON value. A whole JSON object that breaks the
/// format is invalid, last line or not, so a line's verdict never changes
/// when the next append ends it with a newline.
pub(crate) fn scan(path: &Path) -> Result<Vec<(usize, Scanned)>, RecordError> {
    let bytes = std::fs::read(path).map_err(|source| RecordError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let ends_in_newline = bytes.last().is_none_or(|last| *last == b'\n');
    let mut pieces: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
    if ends_in_newline {
        pieces.pop();
    }
    let mut scanned = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.into_iter().enumerate() {
        let outcome = match std::str::from_utf8(piece) {
            Err(err)
                if err.error_len().is_none() && cut_in_a_character(piece, err.valid_up_to()) =>
            {
                Scanned::Torn
            }
            Err(_) => Scanned::Invalid {
                why: "not UTF-8 text".to_owned(),
                text: None,
            },
            Ok(text) if text.trim().is_empty() => Scanned::Invalid {
                why: "an empty line".to_owned(),
                text: None,
            },
            Ok(text) => match parse_line(text) {
                Ok(Parsed::Line(line)) => Scanned::Line(line),
                Ok(Parsed::Skipped(why)) => Scanned::Skipped {
                    why,
                    text: text.to_owned(),
                },
                Err(LineError::Torn) => Scanned::Torn,
                Err(LineError::Invalid(why)) => Scanned::Invalid {
                    why,
                    text: Some(text.to_owned()),
                },
            },
        };
        scanned.push((index + 1, outcome));
    }
    Ok(scanned)
}

/// True when `piece`, whose bytes are UTF-8 up to `valid` and then end
/// part way through a character, is a write cut short: what comes before
/// the cut character stops in the middle of a JSON value. A whole JSON
/// object followed by part of a character is not.
fn cut_in_a_character(piece: &[u8], valid: usize) -> bool {
    piece
        .get(..valid)
        .and_then(|before| std::str::from_utf8(before).ok())
        .is_some_and(|before| {
            !before.trim().is_empty() && parse_line(before) == Err(LineError::Torn)
        })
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
        let lines = read(&path).unwrap().lines;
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
        assert_eq!(read(&path).unwrap().lines, vec![stage(0)]);
        assert_eq!(check(&path).unwrap().torn, vec![2]);
        append(&path, &stage(1)).unwrap();
        assert_eq!(read(&path).unwrap().lines, vec![stage(0), stage(1)]);
        let report = check(&path).unwrap();
        assert_eq!(report.torn, vec![2]);
        assert_eq!(report.unread, vec![2]);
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
        assert_eq!(read(&path).unwrap().lines, Vec::new());
        append(&path, &stage(0)).unwrap();
        assert_eq!(read(&path).unwrap().lines, vec![stage(0)]);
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
        assert_eq!(read(&path).unwrap().lines, vec![stage(0)]);
        append(&path, &stage(1)).unwrap();
        assert_eq!(read(&path).unwrap().lines, vec![stage(0), stage(1)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_whole_bad_line_without_a_newline_is_invalid_before_and_after_an_append() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let missing_item =
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","attempt":1}"#;
        std::fs::write(&path, missing_item).unwrap();
        let record = read(&path).unwrap();
        assert_eq!(record.lines, Vec::new());
        assert_eq!(record.malformed, [(1, "missing item".to_owned())]);
        let before = check(&path).unwrap();
        assert_eq!(before.torn, Vec::<usize>::new());
        assert_eq!(before.problems.len(), 1);
        append(&path, &stage(0)).unwrap();
        let record = read(&path).unwrap();
        assert_eq!(record.lines, vec![stage(0)]);
        assert_eq!(record.malformed, [(1, "missing item".to_owned())]);
        let after = check(&path).unwrap();
        assert_eq!(after.problems, before.problems);
        assert_eq!(after.lines, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_line_that_can_have_been_cut_short_is_torn() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let good = stage(0).to_json().unwrap();
        let mut bytes = Vec::new();
        // Line 1: a bad byte in the middle of the line, which no cut leaves.
        bytes.extend(br#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r"#);
        bytes.push(0xff);
        bytes.extend(br#"","event":"run_ended"}"#);
        bytes.push(b'\n');
        // Line 2: a whole object, then half a character.
        bytes.extend(good.as_bytes());
        bytes.extend(b"\xc3\n");
        // Line 3: cut inside a character in the middle of a value: torn.
        bytes.extend(br#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"Caf"#);
        bytes.extend(b"\xc3\n");
        // Line 4, the last, with no newline: a bad byte, then cut short.
        bytes.extend(br#"{"v":1,"at":""#);
        bytes.push(0xff);
        bytes.extend(b"2026-11-13T14:0");
        std::fs::write(&path, &bytes).unwrap();
        let report = check(&path).unwrap();
        let numbers: Vec<usize> = report.problems.iter().map(|p| p.0).collect();
        assert_eq!(numbers, [1, 2, 4]);
        assert_eq!(report.torn, [3]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_session_named_twice_is_read_and_reported_by_check() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let twice = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":"qa","sessions":["s-1","s-1"]}"#;
        let good = stage(0).to_json().unwrap();
        std::fs::write(&path, format!("{twice}\n{good}\n")).unwrap();
        assert_eq!(read(&path).unwrap().lines.len(), 2);
        let report = check(&path).unwrap();
        assert_eq!(report.lines, 1);
        assert_eq!(
            report.problems,
            [(1, r#"the session "s-1" is named twice"#.to_owned())]
        );
        assert!(!report.is_clean());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bad_line_in_the_middle_is_skipped_with_a_warning_and_shows_in_check() {
        let dir = scratch();
        let path = dir.join("o__r.jsonl");
        let good = stage(0).to_json().unwrap();
        let unknown = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"board_synced"}"#;
        let bad = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked"}"#;
        let mut bytes = format!("{good}\n{unknown}\n{bad}\n\n{good}\n").into_bytes();
        bytes.extend(b"\xff\n");
        std::fs::write(&path, bytes).unwrap();
        let record = read(&path).unwrap();
        assert_eq!(record.lines, vec![stage(0), stage(0)]);
        assert_eq!(
            record.malformed,
            [
                (3, "missing item".to_owned()),
                (4, "an empty line".to_owned()),
                (6, "not UTF-8 text".to_owned()),
            ]
        );
        let report = check(&path).unwrap();
        assert_eq!(report.lines, 2);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped.first().map(|s| s.0), Some(2));
        let numbers: Vec<usize> = report.problems.iter().map(|p| p.0).collect();
        assert_eq!(numbers, [3, 4, 6]);
        assert_eq!(report.unread, [3, 4, 6]);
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
        assert_eq!(read(&path).unwrap().lines, Vec::new());
        assert_eq!(check(&path).unwrap(), CheckReport::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
