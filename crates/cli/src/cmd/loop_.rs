//! `osti loop` and `osti loop stop`: owned by lanes 3a and 3b (the shell
//! loop), then lane 8 (run in Rust). A stub until then; docs/loop.md is the
//! design.

use super::CmdResult;
use crate::{LoopAction, LoopArgs};

/// Runs `osti loop`.
pub fn run(args: &LoopArgs) -> CmdResult {
    match args.action {
        None => Err("osti loop is not built yet".into()),
        Some(LoopAction::Stop) => Err("osti loop stop is not built yet".into()),
    }
}
