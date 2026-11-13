//! One file per subcommand. Owned by the foundation; each file below belongs
//! to the lane named at its top.
//!
//! Every `run` returns the exit code to leave with, or an error that `main`
//! prints before exiting with 1. A guard must not fail open, so `guard`
//! turns its own errors into a refusal rather than returning them.

pub mod check;
pub mod guard;
pub mod price;
pub mod report;
pub mod write;

/// What every subcommand returns.
pub type CmdResult = Result<std::process::ExitCode, Box<dyn std::error::Error>>;
