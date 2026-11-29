//! `osti spend`: owned by loop lane 6 (#67), a stub until then.

use super::CmdResult;
use crate::SpendArgs;

/// Runs `osti spend`.
pub fn run(args: &SpendArgs) -> CmdResult {
    Err(format!(
        "osti spend --project {} --hours {} is not built yet",
        args.project, args.hours
    )
    .into())
}
