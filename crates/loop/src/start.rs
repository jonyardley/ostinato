//! The pieces that start one issue's builder session, each pure or with its
//! child process injectable: the worktree, the sandbox value, the agent's
//! environment for `osti guard install`, the builder's brief and the
//! `claude` command line. `osti loop` runs them in that order.

mod agent;
mod brief;
mod command;
mod sandbox;
mod worktree;

pub use agent::agent_env;
pub use brief::{BriefInput, HANDOVER_FILE, builder_brief};
pub use command::{SessionCommand, builder_command};
pub use sandbox::{SandboxError, sandbox_value};
pub use worktree::{Worktree, WorktreeError, branch_for};
