//! `osti project check`: owned by lane 2 (project file), a stub until then.

use super::CmdResult;
use crate::{ProjectAction, ProjectArgs};
use ostinato_project::CheckOptions;

/// Runs `osti project`.
pub fn run(args: &ProjectArgs) -> CmdResult {
    match args.action {
        ProjectAction::Check { working_tree } => {
            let mut options = CheckOptions::default();
            options.working_tree = working_tree;
            ostinato_project::check(&options)?;
            Ok(std::process::ExitCode::SUCCESS)
        }
    }
}
