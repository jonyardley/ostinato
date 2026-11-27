//! `osti project check`: owned by lane 2 (project file).

use super::CmdResult;
use crate::{ProjectAction, ProjectArgs};
use ostinato_project::CheckOptions;
use std::process::ExitCode;

/// Runs `osti project`.
pub fn run(args: &ProjectArgs) -> CmdResult {
    match args.action {
        ProjectAction::Check { working_tree } => {
            let mut options = CheckOptions::default();
            options.working_tree = working_tree;
            let problems = ostinato_project::check(&options)?;
            if problems.is_empty() {
                let from = if working_tree {
                    "the working tree"
                } else {
                    "origin/main"
                };
                println!("ostinato/ is valid, read from {from}.");
                return Ok(ExitCode::SUCCESS);
            }
            for problem in &problems {
                eprintln!("{problem}");
            }
            Ok(ExitCode::FAILURE)
        }
    }
}
