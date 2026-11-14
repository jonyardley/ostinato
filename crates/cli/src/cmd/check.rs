//! `osti check`: owned by lane A (record and write). Checks one project's
//! record, or one file, against the format and reports each problem line.
//!
//! Prints one line per problem, then a note for each run that never ended,
//! then a summary. Lines readers skip (an unknown event, a newer version, a
//! torn line) are listed as notes but do not fail the check. A run with no
//! `run_ended` that a later `run_started` closed is listed as never ended,
//! and the newest run with no `run_ended` as still running; neither fails
//! the check, since lines are only ever appended and a crashed run could
//! never be put right. When readers could not read a line after a run
//! started (a malformed or torn line), that run's note says it may be
//! wrong and names the line, since the line may have been its end. Exits 0 when no line breaks the format, 1 when one
//! does, and 1 with an error when the file cannot be read. When whatever
//! reads the output stops early (`osti check ... | head -1`), the rest is
//! dropped quietly and the exit code is still the check's.

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::ExitCode;

use ostinato_record::{CheckReport, RunEnd};

use super::CmdResult;
use crate::CheckArgs;

/// Runs `osti check`.
pub fn run(args: &CheckArgs) -> CmdResult {
    let path = match (&args.file, &args.project) {
        (Some(file), _) => file.clone(),
        (None, Some(project)) => {
            ostinato_record::record_path(&ostinato_record::records_dir()?, project)?
        }
        (None, None) => return Err("give --project owner/repo or --file PATH".into()),
    };
    let report = ostinato_record::check(&path)?;
    match print(&describe(&path, &report)) {
        Err(err) if err.kind() != ErrorKind::BrokenPipe => return Err(err.into()),
        _ => {}
    }
    Ok(if report.is_clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Writes `lines` to standard output, one per line, stopping at the first
/// error, such as a closed pipe.
fn print(lines: &[String]) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for line in lines {
        writeln!(out, "{line}")?;
    }
    out.flush()
}

/// What `osti check` prints for a report: each line worth a mention in
/// line order, then each run that never ended, then a summary.
fn describe(path: &Path, report: &CheckReport) -> Vec<String> {
    let mut notes: Vec<(usize, String)> = report
        .problems
        .iter()
        .map(|(line, message)| (*line, format!("problem: {message}")))
        .chain(
            report
                .skipped
                .iter()
                .map(|(line, why)| (*line, format!("skipped by readers: {why}"))),
        )
        .chain(
            report
                .torn
                .iter()
                .map(|line| (*line, "torn, skipped by readers".to_owned())),
        )
        .collect();
    notes.sort_by_key(|(line, _)| *line);
    let shown = path.display();
    let mut out: Vec<String> = notes
        .into_iter()
        .map(|(line, note)| format!("{shown}:{line}: {note}"))
        .collect();
    out.extend(report.runs.iter().filter_map(|run| {
        let name = &run.run;
        let note = match &run.end {
            RunEnd::Closed { line, by, .. } if by == name => format!(
                "run {name:?} never ended: closed when run {by:?} started again at line {line}, outcome unknown"
            ),
            RunEnd::Closed { line, by, .. } => format!(
                "run {name:?} never ended: closed by run {by:?} starting at line {line}, outcome unknown"
            ),
            RunEnd::Running => format!(
                "run {name:?} has not ended: still running, or stopped with no run after it yet"
            ),
            _ => return None,
        };
        let unread: Vec<usize> = report
            .unread
            .iter()
            .copied()
            .filter(|line| *line > run.line)
            .collect();
        let caveat = list(&unread)
            .map_or_default(|lines| format!("; this may be wrong, since {lines} could not be read"));
        Some(format!("{shown}:{}: {note}{caveat}", run.line))
    }));
    let problems = match report.problems.len() {
        0 => "no problems".to_owned(),
        1 => "1 problem".to_owned(),
        n => format!("{n} problems"),
    };
    let lines = match report.lines {
        1 => "1 line matches".to_owned(),
        n => format!("{n} lines match"),
    };
    out.push(format!(
        "{shown}: {lines} version {} of the format, {problems}",
        ostinato_record::VERSION
    ));
    out
}

/// Line numbers in words: `line 4`, `lines 4 and 9`, `lines 4, 9 and 12`,
/// or, past three, the first three and how many more. None when there are
/// none.
fn list(lines: &[usize]) -> Option<String> {
    const SHOWN: usize = 3;
    let words: Vec<String> = lines.iter().map(ToString::to_string).collect();
    match words.as_slice() {
        [] => None,
        [one] => Some(format!("line {one}")),
        [first @ .., last] if words.len() <= SHOWN => {
            Some(format!("lines {} and {last}", first.join(", ")))
        }
        _ => {
            let shown = words.get(..SHOWN).unwrap_or_default().join(", ");
            let more = words.len() - SHOWN;
            Some(format!("lines {shown} and {more} more"))
        }
    }
}
