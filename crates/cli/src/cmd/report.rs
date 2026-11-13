//! `osti report`: owned by lane F (weekly report), a stub until phase 3.

use super::CmdResult;
use crate::ReportArgs;
use ostinato_report::ReportOptions;

/// Runs `osti report`.
pub fn run(args: &ReportArgs) -> CmdResult {
    let mut options = ReportOptions::default();
    options.records_dir.clone_from(&args.records_dir);
    options.since.clone_from(&args.since);
    let page = ostinato_report::build(&options)?;
    Err(format!("writing the {} byte page is not built yet", page.len()).into())
}
