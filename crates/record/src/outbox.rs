//! The outbox: where a guarded session hands the loop its record lines.
//!
//! A session's sandbox may not write the record, so `osti write` in a
//! marked worktree appends `stage`, `draft` and `parked` lines to
//! [`OUTBOX`] there instead. The loop, outside the sandbox, drains it when
//! it writes the attempt's `attempt_ended` ([`append_draining`]). The
//! session wrote every byte of the file, so the drain trusts none of it
//! beyond those three events (docs/record-format.md, "The outbox").

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use serde_json::{Map, Value};

use crate::line::{LineError, Parsed, parse_line};
use crate::store::append_lines;
use crate::{Event, Line, RecordError};

/// The outbox, relative to the session's worktree. Not under `.claude`,
/// which the sandbox keeps read only.
pub const OUTBOX: &str = ".ostinato/outbox.jsonl";

/// The most an outbox may hold, in bytes. A session writes a handful of
/// short lines, so a bigger file is refused rather than read.
pub const OUTBOX_LIMIT: u64 = 64 * 1024;

/// The events a session may hand over. Anything else, an `attempt_ended`
/// above all, is the loop's to write.
const HANDED_EVENTS: [&str; 3] = ["stage", "draft", "parked"];

/// Appends `line`, an `attempt_ended`, to the record at `path`, preceded by
/// the lines the outbox at `outbox` hands over, all in one write under the
/// record's lock, then removes the outbox. Each handed line has every
/// priced field dropped, its run and attempt replaced by `line`'s, and is
/// dropped itself when it is not a `stage`, `draft` or `parked` line that
/// matches the format. An outbox that is a symbolic link, not a plain file,
/// or over [`OUTBOX_LIMIT`] is left as it is and nothing is drained. Each
/// such problem comes back as a warning: none stops `line` being written.
///
/// # Errors
///
/// What [`crate::append`] gives when `line` cannot be written.
pub fn append_draining(
    path: &Path,
    outbox: &Path,
    line: &Line,
) -> Result<Vec<String>, RecordError> {
    let mut warnings = Vec::new();
    let attempt = match &line.event {
        Event::AttemptEnded { attempt, .. } => *attempt,
        _ => None,
    };
    let bytes = match read_outbox(outbox) {
        Ok(bytes) => bytes,
        Err(why) => {
            warnings.push(format!("{} {why}", outbox.display()));
            None
        }
    };
    let mut texts = Vec::new();
    for (number, piece) in bytes
        .iter()
        .flat_map(|b| b.split(|byte| *byte == b'\n'))
        .enumerate()
    {
        if piece.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match handed(piece, &line.run, attempt) {
            Ok(text) => texts.push(text),
            Err(why) => warnings.push(format!(
                "{} line {} is dropped: {why}",
                outbox.display(),
                number + 1
            )),
        }
    }
    texts.push(line.to_json().map_err(RecordError::Invalid)?);
    append_lines(path, &texts)?;
    if bytes.is_some()
        && let Err(err) = std::fs::remove_file(outbox)
    {
        warnings.push(format!(
            "{} is drained but could not be removed: {err}",
            outbox.display()
        ));
    }
    Ok(warnings)
}

/// The outbox's bytes, or `None` when there is none. Its folder and the
/// file are looked at without following a link, the file opened is checked
/// to be the one looked at, and no more than [`OUTBOX_LIMIT`] is read.
fn read_outbox(outbox: &Path) -> Result<Option<Vec<u8>>, String> {
    let left = "; it is left as it is and nothing is drained";
    if let Some(folder) = outbox.parent() {
        match std::fs::symlink_metadata(folder) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("could not be looked at ({err}){left}")),
            Ok(meta) if !meta.is_dir() => {
                return Err(format!(
                    "is in {}, which is a symbolic link or not a folder{left}",
                    folder.display()
                ));
            }
            Ok(_) => {}
        }
    }
    let before = match std::fs::symlink_metadata(outbox) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("could not be looked at ({err}){left}")),
        Ok(meta) => meta,
    };
    if !before.is_file() {
        return Err(format!("is a symbolic link or not a plain file{left}"));
    }
    if before.nlink() != 1 {
        return Err(format!("has more than one hard link{left}"));
    }
    if before.len() > OUTBOX_LIMIT {
        return Err(format!(
            "holds {} bytes, over the {OUTBOX_LIMIT} an outbox may hold{left}",
            before.len()
        ));
    }
    let file = File::open(outbox).map_err(|err| format!("could not be opened ({err}){left}"))?;
    let after = file
        .metadata()
        .map_err(|err| format!("could not be looked at ({err}){left}"))?;
    if (after.dev(), after.ino()) != (before.dev(), before.ino()) {
        return Err(format!("changed while it was being opened{left}"));
    }
    let mut bytes = Vec::new();
    file.take(OUTBOX_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("could not be read ({err}){left}"))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > OUTBOX_LIMIT) {
        return Err(format!(
            "grew over the {OUTBOX_LIMIT} bytes an outbox may hold{left}"
        ));
    }
    Ok(Some(bytes))
}

/// One handed line as the record will hold it, or why it is dropped.
fn handed(piece: &[u8], run: &str, attempt: Option<u32>) -> Result<String, String> {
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
    stamp(&mut fields, run, attempt);
    let line = match parse_line(&Value::Object(fields).to_string()) {
        Ok(Parsed::Line(line)) => line,
        Ok(Parsed::Skipped(why)) | Err(LineError::Invalid(why)) => return Err(why),
        Err(LineError::Torn) => return Err("it is torn".to_owned()),
    };
    line.to_json()
}

/// Drops every priced field and the project, and sets the run and attempt
/// to the loop's: none of them is the session's to say.
fn stamp(fields: &mut Map<String, Value>, run: &str, attempt: Option<u32>) {
    fields.retain(|name, _| !is_priced(name) && name != "project");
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
        (dir.clone(), outbox, dir.join("record.jsonl"))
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
        let lines = read(&record).unwrap().lines;
        let left = outbox.exists();
        std::fs::remove_dir_all(dir).unwrap();
        (lines, warnings, left)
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
        let lines = read(&record).unwrap().lines;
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
            assert_eq!(read(&record).unwrap().lines.len(), 1, "{kind}");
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
        assert_eq!(read(&record).unwrap().lines.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
