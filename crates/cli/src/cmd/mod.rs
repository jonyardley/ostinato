//! One file per subcommand. Owned by the foundation; each file below belongs
//! to the lane named at its top.
//!
//! Every `run` returns the exit code to leave with, or an error that `main`
//! prints before exiting with 1. The guard hook is the exception: Claude
//! Code refuses a command only on exit 2, so for bare `osti guard` main
//! turns any error into exit 2, and a panic too. `guard` returns
//! `ExitCode::from(2)` itself to refuse.

pub mod check;
pub mod guard;
pub mod loop_;
pub mod price;
pub mod project;
pub mod report;
pub mod write;

/// The loop crate, linked ahead of lane 3a (#64), which calls it from
/// `loop_.rs`.
use ostinato_loop as _;

/// `osti spend`: lane 6 (#67) moves this into spend.rs. A stub until then.
pub mod spend {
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
}

/// What every subcommand returns.
pub type CmdResult = Result<std::process::ExitCode, Box<dyn std::error::Error>>;
