//! `osti guard` and `osti guard install`: owned by lane C (guards).
//!
//! Bare `osti guard` is a Claude Code `PreToolUse` hook: it reads the event on
//! standard input and exits 2 to refuse the command, with the reason on
//! standard error. It fails closed: any error refuses. docs/guards.md says
//! what it refuses.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::CmdResult;
use crate::{GuardAction, GuardArgs};

/// The exit code that tells Claude Code to refuse the tool call.
const REFUSE: u8 = 2;

/// Names the osti the hook should run, overriding the choice below. For a
/// loop that keeps osti somewhere of its own, and for the tests.
const OSTI_VAR: &str = "OSTINATO_GUARD_OSTI";

/// Runs `osti guard`.
pub fn run(args: &GuardArgs) -> CmdResult {
    match &args.action {
        Some(GuardAction::Install { worktree }) => {
            let osti = osti_for_hook()?;
            let written = ostinato_guard::install(worktree, &osti)?;
            println!("{}", written.display());
            Ok(ExitCode::SUCCESS)
        }
        None => {
            let reason = match decide() {
                Ok(ostinato_guard::Decision::Allow) => return Ok(ExitCode::SUCCESS),
                Ok(ostinato_guard::Decision::Refuse(reason)) => reason,
                Ok(other) => format!("unknown decision {other:?}"),
                Err(err) => err,
            };
            eprintln!("osti guard refused this command: {reason}");
            Ok(ExitCode::from(REFUSE))
        }
    }
}

/// The osti the installed hook runs, by full path. `OSTINATO_GUARD_OSTI`
/// when set; otherwise this osti, unless it runs from a cargo build folder
/// (a `target` folder), which `cargo clean` empties and would leave the
/// hook refusing every command; then the first osti on the PATH outside a
/// build folder. With none, the install fails and says how to fix it.
fn osti_for_hook() -> Result<PathBuf, String> {
    if let Some(named) = std::env::var_os(OSTI_VAR).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(named));
    }
    let this = std::env::current_exe()
        .map_err(|err| format!("could not find this osti's own path: {err}"))?;
    if !in_build_folder(&this) {
        return Ok(this);
    }
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("osti"))
        .find(|osti| osti.is_file() && !in_build_folder(osti))
        .ok_or_else(|| {
            format!(
                "this osti runs from a cargo build folder ({}), which cargo \
                 clean empties, and no osti outside one is on the PATH. Run \
                 `just install` first, or set {OSTI_VAR} to the osti the hook \
                 should run.",
                this.display()
            )
        })
}

/// Whether `path` sits in a cargo build folder.
fn in_build_folder(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == "target")
}

/// Reads the hook event on standard input and decides it.
fn decide() -> Result<ostinato_guard::Decision, String> {
    let event = std::io::read_to_string(std::io::stdin())
        .map_err(|err| format!("could not read the hook event: {err}"))?;
    let cwd = std::env::current_dir()
        .map_err(|err| format!("could not find the working directory: {err}"))?;
    ostinato_guard::run_hook(&event, &cwd).map_err(|err| err.to_string())
}
