//! `osti check`: owned by lane A (record and write). Checks one project's
//! record, or one file, against the format and reports each problem line.
//!
//! Prints one line per problem, then a summary. Lines readers skip (an
//! unknown event, a newer version, a torn line) are listed as notes but do
//! not fail the check. Exits 0 when no line breaks the format, 1 when one
//! does, and 1 with an error when the file cannot be read.

use std::path::Path;
use std::process::ExitCode;

use ostinato_record::CheckReport;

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
    print!("{}", describe(&path, &report));
    Ok(if report.is_clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// What `osti check` prints for a report: each line worth a mention in
/// line order, then a summary.
fn describe(path: &Path, report: &CheckReport) -> String {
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
        .map(|(line, note)| format!("{shown}:{line}: {note}\n"))
        .collect();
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
        "{shown}: {lines} version {} of the format, {problems}\n",
        ostinato_record::VERSION
    ));
    out.concat()
}
