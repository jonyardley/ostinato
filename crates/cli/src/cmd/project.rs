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
            let checked = ostinato_project::check(&options)?;
            if checked.problems.is_empty() {
                match &checked.commit {
                    Some(commit) => println!(
                        "ostinato/ is valid, read from origin/main at {commit} (local copy, not fetched; run git fetch first if main has moved)."
                    ),
                    None => println!("ostinato/ is valid, read from the working tree."),
                }
                return Ok(ExitCode::SUCCESS);
            }
            for problem in &checked.problems {
                eprintln!("{problem}");
            }
            Ok(ExitCode::FAILURE)
        }
    }
}
