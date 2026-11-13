//! `osti write`: owned by lane A (record and write).
//!
//! Builds the line for the event, appends it to the project's record, posts
//! the issue note for a stage, and at `attempt_ended` prices the sessions
//! through `ostinato_price::price_session`, leaving the cost out when pricing
//! returns any error, not only "not built". Prints nothing on success.

use super::CmdResult;
use crate::WriteArgs;

/// Runs `osti write`.
pub fn run(args: &WriteArgs) -> CmdResult {
    let _ = args;
    let dir = ostinato_record::records_dir()?;
    Err(format!(
        "write is not built yet (records would go to {})",
        dir.display()
    )
    .into())
}
