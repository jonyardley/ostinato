//! The Ostinato repo's own safety checks, kept apart from `osti`, which
//! ships to loops. One binary, `ostinato-repo-tools`, with a subcommand for
//! each:
//!
//! - `pr-body [PR]`: the check that a pull request's "## Look at" and
//!   "## Review" sections are filled in ([`pr_body`]), run by CI and by
//!   `just pr-body`.
//! - `ready-hook`: the Claude Code hook that refuses `gh pr ready` while
//!   those sections are empty ([`ready`]), run through
//!   scripts/hooks/guard-ready.sh from .claude/settings.json.
//! - `check-lints`: the lint escape check ([`lints`]), run by `just check`.
//!
//! Owned by the foundation, like the scripts it replaced.

pub mod lints;
pub mod pr_body;
pub mod process;
pub mod ready;
