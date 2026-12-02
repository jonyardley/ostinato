//! The pieces that start one issue's builder session, each pure or with its
//! child process injectable: the agent's environment for `osti guard
//! install`, the worktree, the install, the sandbox value, the builder's
//! brief and the `claude` command line. `osti loop` runs them in that
//! order, clearing a stale hand-over note before the session starts and
//! reading and checking the new one once it ends. The reviewer's and QA's
//! briefs are filled here too.

mod agent;
mod brief;
mod command;
mod handover;
mod note;
mod sandbox;
mod worktree;

pub use agent::{AgentEnv, agent_env};
pub(crate) use brief::capped_text;
pub use brief::{
    BriefInput, DIFF_CAP, FINDINGS_CAP, Finding, FindingSource, FixInput, HANDOVER_FILE,
    NO_QA_NOTES, QaInput, RetroInput, ReviewerInput, builder_brief, capped_diff, fix_brief,
    qa_brief, retro_brief, reviewer_brief,
};
pub use command::{SessionCommand, builder_command};
pub use handover::{
    HANDOVER_LIMIT, HandoverError, clear_handover, clear_retro, read_handover, read_retro,
};
pub use note::{NO_RUN, NoteLine, missing_lines, run_part, unfinished_question};
pub use sandbox::{SandboxError, SandboxValue, sandbox_value};
pub use worktree::{Worktree, WorktreeError, branch_for};
