//! `osti check`: owned by lane A (record and write). Checks one project's
//! record, or one file, against the format and reports each problem line.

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
    Err(format!("reporting {} lines is not built yet", report.lines).into())
}
