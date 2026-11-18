//! The outbox: where a guarded session hands the loop its record lines.
//!
//! A session's sandbox may not write the record, so `osti write` in a
//! marked worktree appends `stage`, `draft` and `parked` lines to
//! [`OUTBOX`] there instead. The loop, outside the sandbox, drains it when
//! it writes the attempt's `attempt_ended` ([`append_draining`]). The
//! session wrote every byte of the file, so the drain trusts none of it
//! beyond those three events, for that item, in that attempt's time
//! (docs/record-format.md, "The outbox").

use std::fs::{File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::line::{LineError, Parsed, parse_line};
use crate::store::append_lines;
use crate::{Event, Line, RecordError, read, utc_seconds};

/// The outbox, relative to the session's worktree. Not under `.claude`,
/// which the sandbox keeps read only.
pub const OUTBOX: &str = ".ostinato/outbox.jsonl";

/// The most an outbox may hold, in bytes. A session writes a handful of
/// short lines, so a bigger file is refused rather than read.
pub const OUTBOX_LIMIT: u64 = 64 * 1024;

/// The events a session may hand over. Anything else, an `attempt_ended`
/// above all, is the loop's to write.
const HANDED_EVENTS: [&str; 3] = ["stage", "draft", "parked"];

/// `O_NOFOLLOW | O_NONBLOCK`, so opening the taken outbox neither follows
/// a link nor waits on a FIFO. Written out per platform, as the workspace
/// has no libc; a platform not listed here does not build.
#[cfg(target_os = "macos")]
const OPEN_FLAGS: i32 = 0x100 | 0x4;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64")
))]
const OPEN_FLAGS: i32 = 0o400_000 | 0o4000;
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const OPEN_FLAGS: i32 = 0o100_000 | 0o4000;

/// Appends `line`, an `attempt_ended`, to the record at `path`, preceded by
/// the lines the outbox at `outbox` hands over, all in one write under the
/// record's lock, then removes the outbox. Each handed line has every
/// priced field, the project and the sessions dropped, its run and attempt
/// replaced by `line`'s, and is dropped itself when it is not a `stage`,
/// `draft` or `parked` line that matches the format, names another item,
/// or falls outside the attempt: before the record's latest `picked` line
/// for this run, item and attempt, or after `line`. An outbox that is a
/// symbolic link, not a plain file, or over [`OUTBOX_LIMIT`], or one with
/// no `picked` line to bound it, is left as it is and nothing is drained.
/// The outbox is renamed to a private name before it is read, so it is
/// drained at most once. Each problem comes back as a warning: none stops
/// `line` being written.
///
/// # Errors
///
/// What [`crate::append`] gives when `line` cannot be written.
pub fn append_draining(
    path: &Path,
    outbox: &Path,
    line: &Line,
) -> Result<Vec<String>, RecordError> {
    drain_with(path, outbox, line, |taken| std::fs::remove_file(taken))
}

/// [`append_draining`], removing the taken outbox with `remove`, so a test
/// can make the removal fail.
fn drain_with(
    path: &Path,
    outbox: &Path,
    line: &Line,
    remove: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<Vec<String>, RecordError> {
    let mut warnings = Vec::new();
    let taken = match look_and_take(path, outbox, line) {
        Ok(taken) => taken,
        Err(why) => {
            warnings.push(format!("{} {why}", outbox.display()));
            None
        }
    };
    let mut texts = Vec::new();
    if let Some((taken, window)) = &taken {
        for (number, piece) in taken.bytes.split(|byte| *byte == b'\n').enumerate() {
            if piece.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match handed(piece, line, *window) {
                Ok(text) => texts.push(text),
                Err(why) => warnings.push(format!(
                    "{} line {} is dropped: {why}",
                    outbox.display(),
                    number + 1
                )),
            }
        }
    }
    texts.push(line.to_json().map_err(RecordError::Invalid)?);
    append_lines(path, &texts)?;
    if let Some((taken, _)) = taken {
        let same_folder = std::fs::symlink_metadata(&taken.folder)
            .is_ok_and(|meta| same_file(&meta, &taken.folder_meta));
        let removed = if same_folder {
            remove(&taken.private).map_err(|err| err.to_string())
        } else {
            Err("its folder changed after it was read".to_owned())
        };
        if let Err(why) = removed {
            warnings.push(format!(
                "{} is drained but {} could not be removed ({why}); it is never drained again",
                outbox.display(),
                taken.private.display()
            ));
        }
    }
    Ok(warnings)
}

/// The outbox taken, with the attempt's time its lines must fall in, or
/// `None` when there is none to take.
fn look_and_take(
    path: &Path,
    outbox: &Path,
    line: &Line,
) -> Result<Option<(Taken, Window)>, String> {
    let Some(looked) = look(outbox)? else {
        return Ok(None);
    };
    let window = window(path, line)?;
    Ok(take(outbox, &looked)?.map(|taken| (taken, window)))
}

/// What [`look`] saw of the outbox's folder and the outbox, before it is
/// taken.
struct Looked {
    folder: PathBuf,
    folder_meta: Metadata,
    file_meta: Metadata,
}

/// The outbox, taken: renamed to `private` in its folder, and read.
struct Taken {
    folder: PathBuf,
    folder_meta: Metadata,
    private: PathBuf,
    bytes: Vec<u8>,
}

const LEFT: &str = "; it is left as it is and nothing is drained";

/// The outbox's folder and file as they look, without following a link,
/// or `None` when there is none. Refuses a folder that is a link or not a
/// folder, and a file that is not a plain file, has another hard link or
/// is over [`OUTBOX_LIMIT`].
fn look(outbox: &Path) -> Result<Option<Looked>, String> {
    let folder = outbox
        .parent()
        .ok_or_else(|| format!("has no folder{LEFT}"))?
        .to_path_buf();
    let folder_meta = match std::fs::symlink_metadata(&folder) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("could not be looked at ({err}){LEFT}")),
        Ok(meta) if !meta.is_dir() => {
            return Err(format!(
                "is in {}, which is a symbolic link or not a folder{LEFT}",
                folder.display()
            ));
        }
        Ok(meta) => meta,
    };
    let file_meta = match std::fs::symlink_metadata(outbox) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("could not be looked at ({err}){LEFT}")),
        Ok(meta) => meta,
    };
    plain_and_small(&file_meta).map_err(|why| format!("{why}{LEFT}"))?;
    Ok(Some(Looked {
        folder,
        folder_meta,
        file_meta,
    }))
}

/// Why `meta` is not a plain file with one link, within the limit.
fn plain_and_small(meta: &Metadata) -> Result<(), String> {
    if !meta.is_file() {
        return Err("is a symbolic link or not a plain file".to_owned());
    }
    if meta.nlink() != 1 {
        return Err("has more than one hard link".to_owned());
    }
    if meta.len() > OUTBOX_LIMIT {
        return Err(format!(
            "holds {} bytes, over the {OUTBOX_LIMIT} an outbox may hold",
            meta.len()
        ));
    }
    Ok(())
}

/// Whether two looks saw the same file.
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// The first and last second a handed line may claim.
type Window = (i64, i64);

/// The attempt's time, in seconds: from the record's latest `picked` line
/// for `line`'s run, item and attempt (any attempt, when `line` names
/// none), to `line` itself. A handed line outside it was left by another
/// attempt, or claims a time yet to come.
fn window(path: &Path, line: &Line) -> Result<Window, String> {
    let Event::AttemptEnded { item, attempt, .. } = &line.event else {
        return Err(format!("is drained only by an attempt_ended line{LEFT}"));
    };
    let end = utc_seconds(&line.at)
        .ok_or_else(|| format!("cannot be drained, as {} is not a time{LEFT}", line.at))?;
    let record = match read(path) {
        Ok(record) => record.lines,
        Err(RecordError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            return Err(format!(
                "cannot be drained, as the record could not be read ({err}){LEFT}"
            ));
        }
    };
    Ok((start_of(&record, line, item, *attempt)?, end))
}

/// When the attempt `line` ends started: the time of the latest `picked`
/// line in `record` for its run, item and attempt (any attempt, when
/// `attempt` is `None`). Only that latest line counts, so when its time
/// cannot be read the outbox is left rather than an older attempt's line
/// used in its place.
fn start_of(record: &[Line], line: &Line, item: &str, attempt: Option<u32>) -> Result<i64, String> {
    let picked = record
        .iter()
        .rev()
        .find(|earlier| match &earlier.event {
            Event::Picked {
                item: picked,
                attempt: number,
                ..
            } => {
                earlier.run == line.run
                    && picked == item
                    && attempt.is_none_or(|attempt| attempt == *number)
            }
            _ => false,
        })
        .ok_or_else(|| {
            format!("cannot be drained, as the record has no picked line for this attempt to say when it started{LEFT}")
        })?;
    utc_seconds(&picked.at).ok_or_else(|| {
        format!(
            "cannot be drained, as the picked line for this attempt has {:?}, which is not a time{LEFT}",
            picked.at
        )
    })
}

/// Takes the outbox [`look`] saw: renames it to a private name in the same
/// folder, so a second drain can never read it again, then opens it
/// without following a link or waiting on a FIFO and checks, through the
/// handle, that it is still the plain file looked at, before reading it.
fn take(outbox: &Path, looked: &Looked) -> Result<Option<Taken>, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let private = looked
        .folder
        .join(format!(".outbox-{}-{nanos}.draining", std::process::id()));
    match std::fs::rename(outbox, &private) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("could not be taken ({err}){LEFT}")),
        Ok(()) => {}
    }
    let moved = format!(
        "; it is left at {} and nothing is drained",
        private.display()
    );
    let folder_now = std::fs::symlink_metadata(&looked.folder)
        .map_err(|err| format!("could not be looked at ({err}){moved}"))?;
    if !same_file(&folder_now, &looked.folder_meta) {
        return Err(format!("changed folder while it was being taken{moved}"));
    }
    let file =
        open_untrusted(&private).map_err(|err| format!("could not be opened ({err}){moved}"))?;
    let meta = file
        .metadata()
        .map_err(|err| format!("could not be looked at ({err}){moved}"))?;
    plain_and_small(&meta).map_err(|why| format!("{why}{moved}"))?;
    if !same_file(&meta, &looked.file_meta) {
        return Err(format!("changed while it was being taken{moved}"));
    }
    let mut bytes = Vec::new();
    file.take(OUTBOX_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("could not be read ({err}){moved}"))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > OUTBOX_LIMIT) {
        return Err(format!(
            "grew over the {OUTBOX_LIMIT} bytes an outbox may hold{moved}"
        ));
    }
    Ok(Some(Taken {
        folder: looked.folder.clone(),
        folder_meta: looked.folder_meta.clone(),
        private,
        bytes,
    }))
}

/// Opens `path` for reading without following a link at its last part and
/// without waiting, should it be a FIFO.
fn open_untrusted(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_FLAGS)
        .open(path)
}

/// One handed line as the record will hold it, or why it is dropped.
fn handed(piece: &[u8], end: &Line, (start, finish): Window) -> Result<String, String> {
    let text = std::str::from_utf8(piece).map_err(|_| "it is not UTF-8 text".to_owned())?;
    let value: Value = serde_json::from_str(text).map_err(|err| {
        if err.is_eof() {
            "it is torn, a write that did not finish".to_owned()
        } else {
            format!("it is not JSON ({err})")
        }
    })?;
    let Value::Object(mut fields) = value else {
        return Err("it is not a JSON object".to_owned());
    };
    let event = fields.get("event").and_then(Value::as_str).unwrap_or("");
    if !HANDED_EVENTS.contains(&event) {
        return Err(format!(
            "a session may hand over only stage, draft and parked lines, not {event:?}"
        ));
    }
    let attempt = match &end.event {
        Event::AttemptEnded { attempt, .. } => *attempt,
        _ => None,
    };
    stamp(&mut fields, &end.run, attempt);
    let line = match parse_line(&Value::Object(fields).to_string()) {
        Ok(Parsed::Line(line)) => line,
        Ok(Parsed::Skipped(why)) | Err(LineError::Invalid(why)) => return Err(why),
        Err(LineError::Torn) => return Err("it is torn".to_owned()),
    };
    if line.event.item() != end.event.item() {
        return Err(format!(
            "it names {}, not the item this attempt is at",
            line.event.item().unwrap_or("no item")
        ));
    }
    let at = utc_seconds(&line.at).ok_or_else(|| format!("{} is not a time", line.at))?;
    if at < start {
        return Err(format!(
            "its time, {}, is before this attempt was picked, so an earlier attempt left it",
            line.at
        ));
    }
    if at > finish {
        return Err(format!(
            "its time, {}, is after the attempt ended at {}",
            line.at, end.at
        ));
    }
    line.to_json()
}

/// Drops every priced field, the project and the sessions, and sets the
/// run and attempt to the loop's: none of them is the session's to say.
/// The sessions belong on `attempt_ended`, which the loop writes.
fn stamp(fields: &mut Map<String, Value>, run: &str, attempt: Option<u32>) {
    fields.retain(|name, _| !is_priced(name) && name != "project" && name != "sessions");
    fields.insert("run".to_owned(), Value::String(run.to_owned()));
    fields.remove("attempt");
    if let Some(attempt) = attempt {
        fields.insert("attempt".to_owned(), Value::from(attempt));
    }
}

/// Whether a field name speaks of money: `cost_usd`, `session_costs`, and
/// any extra field about a cost, a price or dollars.
fn is_priced(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["cost", "price", "usd", "spend"]
        .iter()
        .any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Outcome, read};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh worktree with an outbox holding `text`, and its record path.
    fn setup(text: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ostinato-outbox-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".ostinato")).unwrap();
        let outbox = dir.join(OUTBOX);
        std::fs::write(&outbox, text).unwrap();
        let record = dir.join("record.jsonl");
        crate::append(&record, &picked("2026-11-13T13:00:00Z")).unwrap();
        (dir.clone(), outbox, record)
    }

    /// The loop's `picked` line for the attempt [`ended`] ends.
    fn picked(at: &str) -> Line {
        Line::new(
            at,
            "r-loop",
            Event::Picked {
                item: "intrada#1".to_owned(),
                url: None,
                attempt: 2,
            },
        )
    }

    /// The handed lines in the record at `record`: all but `picked` and
    /// `attempt_ended`.
    fn handed_in(record: &Path) -> Vec<Line> {
        read(record)
            .unwrap()
            .lines
            .into_iter()
            .filter(|line| {
                !matches!(
                    line.event,
                    Event::Picked { .. } | Event::AttemptEnded { .. }
                )
            })
            .collect()
    }

    fn ended() -> Line {
        Line::new(
            "2026-11-13T15:00:00Z",
            "r-loop",
            Event::AttemptEnded {
                item: "intrada#1".to_owned(),
                url: None,
                outcome: Outcome::Draft,
                cost_usd: Some(1.5),
                attempt: Some(2),
                sessions: vec!["s".to_owned()],
                session_costs: [("s".to_owned(), 1.5)].into_iter().collect(),
            },
        )
    }

    const STAGE: &str = r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r-fake","event":"stage","item":"intrada#1","stage":"built","attempt":9}"#;

    /// Drains `text` and gives the record's lines and the warnings.
    fn drain(text: &str) -> (Vec<Line>, Vec<String>, bool) {
        let (dir, outbox, record) = setup(text);
        let warnings = append_draining(&record, &outbox, &ended()).unwrap();
        let mut lines = read(&record).unwrap().lines;
        assert_eq!(lines.remove(0).event.name(), "picked");
        let left = outbox.exists();
        std::fs::remove_dir_all(dir).unwrap();
        (lines, warnings, left)
    }

    #[test]
    fn only_the_latest_picked_line_starts_the_window() {
        let older = picked("2026-11-13T13:00:00Z");
        let mut latest = picked("2026-11-13T14:30:00Z");
        assert_eq!(
            start_of(
                &[older.clone(), latest.clone()],
                &ended(),
                "intrada#1",
                Some(2)
            ),
            Ok(utc_seconds("2026-11-13T14:30:00Z").unwrap())
        );
        // A latest picked line whose time cannot be read leaves the outbox,
        // rather than letting an older attempt's line open the window.
        latest.at = "not a time".to_owned();
        let err = start_of(&[older, latest], &ended(), "intrada#1", Some(2)).unwrap_err();
        assert!(err.contains("\"not a time\", which is not a time"), "{err}");
        assert!(err.ends_with(LEFT), "{err}");
    }

    #[test]
    fn handed_lines_go_first_stamped_with_the_loops_run_and_attempt() {
        let draft = r#"{"v":1,"at":"2026-11-13T14:01:00Z","run":"x","event":"draft","item":"intrada#1","pr":"intrada#5"}"#;
        let (lines, warnings, left) = drain(&format!("{STAGE}\n{draft}\n"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!left);
        let names: Vec<_> = lines.iter().map(|l| l.event.name()).collect();
        assert_eq!(names, ["stage", "draft", "attempt_ended"]);
        for line in &lines {
            assert_eq!(line.run, "r-loop");
        }
        assert!(matches!(
            lines[0].event,
            Event::Stage {
                attempt: Some(2),
                ..
            }
        ));
        assert!(matches!(
            lines[1].event,
            Event::Draft {
                attempt: Some(2),
                ..
            }
        ));
    }

    #[test]
    fn a_loop_end_with_no_attempt_leaves_the_handed_lines_with_none() {
        let (dir, outbox, record) = setup(STAGE);
        let mut end = ended();
        if let Event::AttemptEnded { attempt, .. } = &mut end.event {
            *attempt = None;
        }
        let warnings = append_draining(&record, &outbox, &end).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let lines = handed_in(&record);
        assert!(matches!(lines[0].event, Event::Stage { attempt: None, .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_parked_line_is_taken() {
        let parked = r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r","event":"parked","item":"intrada#1","reason":"blocked","question":"May I?"}"#;
        let (lines, warnings, _) = drain(parked);
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<_> = lines.iter().map(|l| l.event.name()).collect();
        assert_eq!(names, ["parked", "attempt_ended"]);
    }

    #[test]
    fn only_stage_draft_and_parked_are_taken() {
        let fake = r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r","event":"attempt_ended","item":"intrada#1","outcome":"draft","cost_usd":0,"sessions":["s"],"session_costs":{"s":0}}"#;
        let picked = r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r","event":"picked","item":"intrada#1","attempt":1}"#;
        let (lines, warnings, _) = drain(&format!("{fake}\n{picked}\n{STAGE}\n"));
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("only stage, draft and parked"));
        let names: Vec<_> = lines.iter().map(|l| l.event.name()).collect();
        assert_eq!(names, ["stage", "attempt_ended"]);
    }

    #[test]
    fn every_priced_field_and_the_project_are_dropped() {
        let priced = r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r","event":"stage","item":"intrada#1","stage":"built","cost_usd":0,"session_costs":{"s":0},"price":"0","spend_usd":"0","project":"a/b","note":"kept"}"#;
        let (lines, warnings, _) = drain(priced);
        assert!(warnings.is_empty(), "{warnings:?}");
        let keys: Vec<_> = lines[0].extra.keys().cloned().collect();
        assert_eq!(keys, ["note"]);
        let text = lines[0].to_json().unwrap();
        assert!(
            !text.contains("cost") && !text.contains("project"),
            "{text}"
        );
    }

    #[test]
    fn torn_and_malformed_lines_are_dropped_with_a_warning() {
        let bad =
            r#"{"v":1,"at":"2026-11-13T14:00:00Z","run":"r","event":"stage","item":"intrada#1"}"#;
        let (lines, warnings, left) = drain(&format!("[1]\n{bad}\n{STAGE}\n{{\"v\":1,\"ev"));
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[2].contains("torn"), "{warnings:?}");
        assert_eq!(lines.len(), 2);
        assert!(!left);
    }

    #[test]
    fn an_outbox_over_the_limit_is_left_alone() {
        let big = format!("{STAGE}\n").repeat(usize::try_from(OUTBOX_LIMIT).unwrap() / 100);
        let (lines, warnings, left) = drain(&big);
        assert!(warnings[0].contains("over the 65536"), "{warnings:?}");
        assert_eq!(lines.len(), 1);
        assert!(left);
    }

    #[test]
    fn a_link_or_anything_but_a_plain_file_is_left_alone() {
        for kind in ["file link", "folder link", "folder", "hard link"] {
            let (dir, outbox, record) = setup(STAGE);
            let real = dir.join("elsewhere");
            std::fs::create_dir_all(&real).unwrap();
            std::fs::rename(&outbox, real.join("outbox.jsonl")).unwrap();
            match kind {
                "file link" => {
                    std::os::unix::fs::symlink(real.join("outbox.jsonl"), &outbox).unwrap();
                }
                "folder link" => {
                    std::fs::remove_dir(dir.join(".ostinato")).unwrap();
                    std::os::unix::fs::symlink(&real, dir.join(".ostinato")).unwrap();
                }
                "folder" => std::fs::create_dir(&outbox).unwrap(),
                _ => std::fs::hard_link(real.join("outbox.jsonl"), &outbox).unwrap(),
            }
            let warnings = append_draining(&record, &outbox, &ended()).unwrap();
            assert_eq!(warnings.len(), 1, "{kind}: {warnings:?}");
            assert_eq!(handed_in(&record), Vec::<Line>::new(), "{kind}");
            assert_eq!(read(&record).unwrap().lines.len(), 2, "{kind}");
            assert!(real.join("outbox.jsonl").exists(), "{kind}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn no_outbox_writes_the_line_alone_without_warning() {
        let (dir, outbox, record) = setup("");
        std::fs::remove_dir_all(dir.join(".ostinato")).unwrap();
        let warnings = append_draining(&record, &outbox, &ended()).unwrap();
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(read(&record).unwrap().lines.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A stage line for `item` at `at`, with `rest` added to it.
    fn stage_at(item: &str, at: &str, rest: &str) -> String {
        format!(
            r#"{{"v":1,"at":"{at}","run":"r","event":"stage","item":"{item}","stage":"built"{rest}}}"#
        )
    }

    #[test]
    fn a_line_for_another_item_is_dropped() {
        let other = stage_at("intrada#9", "2026-11-13T14:00:00Z", "");
        let (lines, warnings, _) = drain(&format!("{other}\n{STAGE}\n"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("intrada#9"), "{warnings:?}");
        let names: Vec<_> = lines.iter().map(|l| l.event.name()).collect();
        assert_eq!(names, ["stage", "attempt_ended"]);
        assert_eq!(lines[0].event.item(), Some("intrada#1"));
    }

    #[test]
    fn a_line_from_after_the_end_or_before_the_pick_is_dropped() {
        let later = stage_at("intrada#1", "2026-11-13T15:00:01Z", "");
        let earlier = stage_at("intrada#1", "2026-11-13T12:59:59Z", "");
        let edges = format!(
            "{}\n{}\n",
            stage_at("intrada#1", "2026-11-13T13:00:00Z", ""),
            stage_at("intrada#1", "2026-11-13T15:00:00Z", "")
        );
        let (lines, warnings, _) = drain(&format!("{later}\n{earlier}\n{edges}"));
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("after the attempt ended"),
            "{warnings:?}"
        );
        assert!(
            warnings[1].contains("before this attempt was picked"),
            "{warnings:?}"
        );
        let names: Vec<_> = lines.iter().map(|l| l.event.name()).collect();
        assert_eq!(names, ["stage", "stage", "attempt_ended"]);
    }

    #[test]
    fn an_outbox_left_by_an_earlier_attempt_is_not_drained_into_the_next() {
        // Attempt 1 ended without --cwd, leaving its line; attempt 2 is
        // picked later and ends with --cwd.
        let (dir, outbox, record) = setup(&stage_at("intrada#1", "2026-11-13T12:00:00Z", ""));
        let warnings = append_draining(&record, &outbox, &ended()).unwrap();
        assert!(warnings[0].contains("earlier attempt"), "{warnings:?}");
        assert_eq!(handed_in(&record), Vec::<Line>::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn with_no_picked_line_for_the_attempt_nothing_is_drained() {
        let (dir, outbox, _) = setup(STAGE);
        let record = dir.join("other.jsonl");
        let mut other = picked("2026-11-13T13:00:00Z");
        if let Event::Picked { attempt, .. } = &mut other.event {
            *attempt = 1;
        }
        crate::append(&record, &other).unwrap();
        let warnings = append_draining(&record, &outbox, &ended()).unwrap();
        assert!(warnings[0].contains("no picked line"), "{warnings:?}");
        assert_eq!(handed_in(&record), Vec::<Line>::new());
        assert!(outbox.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_sessions_a_line_names_are_dropped() {
        let named = stage_at(
            "intrada#1",
            "2026-11-13T14:00:00Z",
            r#","sessions":["s-9"]"#,
        );
        let (lines, warnings, _) = drain(&named);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(matches!(&lines[0].event, Event::Stage { sessions, .. } if sessions.is_empty()));
        assert!(!lines[0].to_json().unwrap().contains("s-9"));
    }

    #[test]
    fn an_outbox_that_cannot_be_removed_is_never_drained_twice() {
        let (dir, outbox, record) = setup(STAGE);
        let fail = |_: &Path| Err(std::io::Error::other("refused"));
        let warnings = drain_with(&record, &outbox, &ended(), fail).unwrap();
        assert!(warnings[0].contains("never drained again"), "{warnings:?}");
        assert!(!outbox.exists());
        let warnings = drain_with(&record, &outbox, &ended(), fail).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(handed_in(&record).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_appended_after_the_outbox_is_taken_waits_for_the_next_drain() {
        let (dir, outbox, record) = setup(STAGE);
        let looked = look(&outbox).unwrap().unwrap();
        let taken = take(&outbox, &looked).unwrap().unwrap();
        // The session appends again: it lands in a new outbox, not the
        // taken file, so it is not lost when the taken file is removed.
        std::fs::write(&outbox, format!("{STAGE}\n")).unwrap();
        std::fs::remove_file(&taken.private).unwrap();
        append_draining(&record, &outbox, &ended()).unwrap();
        assert_eq!(handed_in(&record).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_open_neither_follows_a_link_nor_waits_on_a_fifo() {
        let (dir, outbox, _) = setup(STAGE);
        let link = dir.join(".ostinato/link");
        std::os::unix::fs::symlink(&outbox, &link).unwrap();
        assert!(open_untrusted(&link).is_err());
        assert!(open_untrusted(&outbox).is_ok());
        let fifo = dir.join(".ostinato/fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let opened = open_untrusted(&fifo).map(|file| file.metadata().unwrap().is_file());
            send.send(opened.ok()).unwrap();
        });
        let opened = receive
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("opening a FIFO waited for a writer");
        assert_eq!(opened, Some(false));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
