//! The pieces that start one issue's builder session, each pure or with its
//! child process injectable: the agent's environment for `osti guard
//! install`, the worktree, the install, the sandbox value, the builder's
//! brief and the `claude` command line. `osti loop` runs them in that
//! order, clearing a stale hand-over note before the session starts and
//! reading the new one once it ends.

mod agent;
mod brief;
mod command;
mod handover;
mod sandbox;
mod worktree;

pub use agent::{AgentEnv, agent_env};
pub use brief::{BriefInput, HANDOVER_FILE, builder_brief};
pub use command::{SessionCommand, builder_command};
pub use handover::{HANDOVER_LIMIT, HandoverError, clear_handover, read_handover};
pub use sandbox::{SandboxError, SandboxValue, sandbox_value};
pub use worktree::{Worktree, WorktreeError, branch_for};
