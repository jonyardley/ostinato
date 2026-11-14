//! `osti guard` and `osti guard install`: owned by lane C (guards).
//!
//! Bare `osti guard` is a Claude Code `PreToolUse` hook: it reads the event on
//! standard input and exits 2 to refuse the command, with the reason on
//! standard error. It fails closed: any error refuses. docs/guards.md says
//! what it refuses.

use std::fs;
use std::io::ErrorKind;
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
        Some(GuardAction::Install {
            worktree,
            default_branches,
            force,
        }) => {
            for name in default_branches {
                check_branch_name(name)?;
            }
            let osti = osti_for_hook(*force)?;
            let written = ostinato_guard::install(worktree, &osti)?;
            if !default_branches.is_empty() {
                add_default_branches(worktree, default_branches)?;
            }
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
/// hook refusing every command, and `force` is not given; then the first
/// osti on the PATH outside a build folder. With none, the install fails
/// and says how to fix it.
fn osti_for_hook(force: bool) -> Result<PathBuf, String> {
    if let Some(named) = std::env::var_os(OSTI_VAR).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(named));
    }
    let this = std::env::current_exe()
        .map_err(|err| format!("could not find this osti's own path: {err}"))?;
    if force || !in_build_folder(&this) {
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
                 `just install` first, set {OSTI_VAR} to the osti the hook \
                 should run, or pass --force to name this one anyway.",
                this.display()
            )
        })
}

/// The marker line key that names one more default branch, as the guard
/// reads it (docs/guards.md, step 3).
const DEFAULT_BRANCH_KEY: &str = "default_branch";

/// Refuses a branch name the marker could not hold as one line, before
/// anything is written.
fn check_branch_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "--default-branch {name:?} is not a branch name: it must be one \
             word, with no spaces or line breaks"
        ));
    }
    Ok(())
}

/// Adds a `default_branch=<name>` line to the worktree's marker file for
/// each name it does not already hold, creating the file when it is
/// missing. Lines already there are kept as they are.
fn add_default_branches(worktree: &Path, names: &[String]) -> Result<(), String> {
    let marker = worktree.join(ostinato_guard::MARKER);
    let marker_err = |err: std::io::Error| format!("{}: {err}", marker.display());
    let mut text = match fs::read(&marker) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text; left as it is", marker.display()))?,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => return Err(marker_err(err)),
    };
    let mut known: Vec<String> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == DEFAULT_BRANCH_KEY)
        .map(|(_, value)| value.trim().to_owned())
        .collect();
    let mut added = false;
    for name in names {
        if known.iter().any(|have| have == name) {
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        for part in [DEFAULT_BRANCH_KEY, "=", name, "\n"] {
            text.push_str(part);
        }
        known.push(name.clone());
        added = true;
    }
    if !added {
        return Ok(());
    }
    if let Some(folder) = marker.parent() {
        fs::create_dir_all(folder).map_err(marker_err)?;
    }
    fs::write(&marker, text).map_err(marker_err)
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
