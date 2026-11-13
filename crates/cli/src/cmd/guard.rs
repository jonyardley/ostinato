//! `osti guard` and `osti guard install`: owned by lane C (guards).
//!
//! Bare `osti guard` is a Claude Code `PreToolUse` hook: it reads the event on
//! standard input and exits 2 to refuse the command, with the reason on
//! standard error. It fails closed: any error refuses.

use std::process::ExitCode;

use super::CmdResult;
use crate::{GuardAction, GuardArgs};

/// The exit code that tells Claude Code to refuse the tool call.
const REFUSE: u8 = 2;

/// Runs `osti guard`.
pub fn run(args: &GuardArgs) -> CmdResult {
    match &args.action {
        Some(GuardAction::Install { worktree }) => {
            let written = ostinato_guard::install(worktree)?;
            println!("{}", written.display());
            Ok(ExitCode::SUCCESS)
        }
        None => {
            let reason = match read_event_and_session() {
                Ok((event, session)) => match ostinato_guard::evaluate(&event, session) {
                    Ok(ostinato_guard::Decision::Allow) => return Ok(ExitCode::SUCCESS),
                    Ok(ostinato_guard::Decision::Refuse(reason)) => reason,
                    Ok(other) => format!("unknown decision {other:?}"),
                    Err(err) => err.to_string(),
                },
                Err(err) => err,
            };
            eprintln!("osti guard refused this command: {reason}");
            Ok(ExitCode::from(REFUSE))
        }
    }
}

/// The hook event on standard input, and which kind of session runs it.
fn read_event_and_session() -> Result<(String, ostinato_guard::Session), String> {
    let event = std::io::read_to_string(std::io::stdin())
        .map_err(|err| format!("could not read the hook event: {err}"))?;
    let cwd = std::env::current_dir()
        .map_err(|err| format!("could not find the working directory: {err}"))?;
    let session = ostinato_guard::detect_session(&cwd).map_err(|err| err.to_string())?;
    Ok((event, session))
}
