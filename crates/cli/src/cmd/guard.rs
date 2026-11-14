//! `osti guard` and `osti guard install`: owned by lane C (guards).
//!
//! Bare `osti guard` is a Claude Code `PreToolUse` hook: it reads the event on
//! standard input and exits 2 to refuse the command, with the reason on
//! standard error. It fails closed: any error refuses. docs/guards.md says
//! what it refuses.

use std::fs;
use std::io::{ErrorKind, Write};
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
            // The agent settings are read first, so an install that was not
            // told who sessions act as writes nothing (docs/guards.md, "The
            // agent's identity").
            let agent = ostinato_guard::Agent::from_env(|var| std::env::var_os(var))?;
            let osti = osti_for_hook(*force)?;
            // The marker is read and its new text built before anything is
            // written, so a marker that cannot be read fails the install
            // with the hook still unwritten.
            let marker = marker_with_branches(worktree, default_branches)?;
            let written = ostinato_guard::install(worktree, &osti, &agent)?;
            if let Some((path, bytes)) = marker {
                write_marker(&path, &bytes)?;
            }
            println!("{}", written.display());
            match &agent {
                ostinato_guard::Agent::Account(identity) => eprintln!(
                    "osti guard install: sessions here act on GitHub as {}",
                    identity.account()
                ),
                ostinato_guard::Agent::None => eprintln!(
                    "osti guard install: no agent account, as {}=none says; \
                     sessions here act on GitHub as whoever runs them",
                    ostinato_guard::AGENT_VAR
                ),
            }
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

/// A marker file, or a folder that might hold one, that could not be
/// checked, read or written, or that is not what it should be. The install
/// stops at the first.
#[derive(Debug)]
struct MarkerError {
    path: PathBuf,
    what: &'static str,
    source: Option<std::io::Error>,
}

impl MarkerError {
    /// An error from the file system at `path`.
    fn at(path: &Path, what: &'static str) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self {
            path,
            what,
            source: Some(source),
        }
    }

    /// `path` is there but is the wrong kind of thing.
    fn wrong(path: &Path, what: &'static str) -> Self {
        Self {
            path: path.to_path_buf(),
            what,
            source: None,
        }
    }
}

impl std::fmt::Display for MarkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.what)?;
        if let Some(source) = &self.source {
            write!(f, ": {source}")?;
        }
        write!(f, "; nothing written to the marker")
    }
}

impl std::error::Error for MarkerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}

/// The name of the file the marker is written to before it is renamed
/// over the marker, in the marker's own folder.
const PARTIAL: &str = ".ostinato-session.osti-partial";

/// The worktree's marker file and its new contents, with a
/// `default_branch=<name>` line added for each name it does not already
/// hold; `None` when there is nothing to add. The worktree's own marker is
/// kept byte for byte. When the worktree has no marker of its own but a
/// folder above it has one, the new marker starts from that one's
/// `default_branch` lines, and only those: the guard reads only the
/// nearest marker, so a new one that left them out would stop protecting
/// the branches they name, and the new file alone marks the session. A
/// marker or `.claude` folder that is a link or the wrong kind of thing,
/// one that cannot be checked or read, or a partial file in the way, fails
/// here, before anything is written.
fn marker_with_branches(
    worktree: &Path,
    names: &[String],
) -> Result<Option<(PathBuf, Vec<u8>)>, MarkerError> {
    if names.is_empty() {
        return Ok(None);
    }
    // Walked from its full path, as the guard walks the session's folder,
    // so a relative or roundabout path finds the same folders above.
    let worktree = fs::canonicalize(worktree)
        .map_err(MarkerError::at(worktree, "could not find the worktree"))?;
    let marker = worktree.join(ostinato_guard::MARKER);
    let folder = marker.parent().unwrap_or(&worktree).to_path_buf();
    check_folder(&folder)?;
    let mut bytes = match read_plain(&marker, "could not read the marker")? {
        Some(bytes) => bytes,
        None => match marker_above(&worktree)? {
            Some(above) => {
                let seed =
                    read_plain(&above, "could not read the marker above")?.unwrap_or_default();
                branch_lines(&seed)
            }
            None => Vec::new(),
        },
    };
    let mut known = branches(&bytes);
    let mut added = false;
    for name in names {
        if known.iter().any(|have| have == name) {
            continue;
        }
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(format!("{DEFAULT_BRANCH_KEY}={name}\n").as_bytes());
        known.push(name.clone());
        added = true;
    }
    if !added {
        return Ok(None);
    }
    check_partial(&folder.join(PARTIAL))?;
    Ok(Some((marker, bytes)))
}

/// The default branches a marker's bytes name, read as the guard reads
/// them: bytes that are not UTF-8 do not stop the lines around them
/// counting.
fn branches(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == DEFAULT_BRANCH_KEY)
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect()
}

/// A marker holding only the default branches `bytes` names, one line each.
fn branch_lines(bytes: &[u8]) -> Vec<u8> {
    let mut lines = Vec::new();
    for name in branches(bytes) {
        lines.extend_from_slice(format!("{DEFAULT_BRANCH_KEY}={name}\n").as_bytes());
    }
    lines
}

/// Refuses a `.claude` folder that is a link or not a folder, so the
/// marker is never written outside the worktree. A missing one is fine.
fn check_folder(folder: &Path) -> Result<(), MarkerError> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(MarkerError::wrong(
            folder,
            "is a link or not a folder; left as it is",
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(MarkerError::at(folder, "could not check the folder")(err)),
    }
}

/// The bytes of the plain file at `path`, or `None` when nothing is there.
/// A link, or anything else that is not a plain file, is refused and not
/// followed.
fn read_plain(path: &Path, what: &'static str) -> Result<Option<Vec<u8>>, MarkerError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => fs::read(path)
            .map(Some)
            .map_err(MarkerError::at(path, what)),
        Ok(_) => Err(MarkerError::wrong(
            path,
            "is a link or not a plain file, so it is not read; left as it is",
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(MarkerError::at(path, what)(err)),
    }
}

/// The nearest marker in a folder above `worktree` (a full path), as the
/// guard looks for one: folder by folder upwards, stopping at the home
/// folder (`HOME`, when set and not empty) or any folder above it. Where
/// the guard passes over a folder it cannot check above the worktree, this
/// fails instead, since a marker there might name a branch to protect.
/// This copies the guard's own search, which crates/guard does not expose.
fn marker_above(worktree: &Path) -> Result<Option<PathBuf>, MarkerError> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    for folder in worktree.ancestors().skip(1) {
        if home.as_deref().is_some_and(|home| home.starts_with(folder)) {
            break;
        }
        let path = folder.join(ostinato_guard::MARKER);
        if path
            .try_exists()
            .map_err(MarkerError::at(&path, "could not check for a marker"))?
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Refuses a partial file that is a symbolic link or not a plain file, and
/// removes a plain one left behind by an install that stopped part way.
fn check_partial(partial: &Path) -> Result<(), MarkerError> {
    match fs::symlink_metadata(partial) {
        Ok(meta) if meta.file_type().is_file() => fs::remove_file(partial).map_err(
            MarkerError::at(partial, "could not remove an old partial file"),
        ),
        Ok(_) => Err(MarkerError::wrong(
            partial,
            "is in the way and is not a plain file; left as it is",
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(MarkerError::at(partial, "could not check the partial file")(err)),
    }
}

/// Writes the marker beside itself, then renames it over the old one, so a
/// session never reads half a file. The folder and the marker are checked
/// again first, and the partial file is created new, so no link planted in
/// the way is followed. The new file keeps the old one's permissions.
fn write_marker(marker: &Path, bytes: &[u8]) -> Result<(), MarkerError> {
    let folder = marker.parent().unwrap_or(marker);
    check_folder(folder)?;
    fs::create_dir_all(folder).map_err(MarkerError::at(folder, "could not create the folder"))?;
    check_folder(folder)?;
    let old = match fs::symlink_metadata(marker) {
        Ok(meta) if meta.file_type().is_file() => Some(meta.permissions()),
        Ok(_) => {
            return Err(MarkerError::wrong(
                marker,
                "is a link or not a plain file; left as it is",
            ));
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => return Err(MarkerError::at(marker, "could not check the marker")(err)),
    };
    let partial = folder.join(PARTIAL);
    check_partial(&partial)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(MarkerError::at(
            &partial,
            "could not create the partial file",
        ))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(MarkerError::at(
            &partial,
            "could not write the partial file",
        ))?;
    if let Some(permissions) = old {
        fs::set_permissions(&partial, permissions)
            .map_err(MarkerError::at(&partial, "could not set its permissions"))?;
    }
    fs::rename(&partial, marker).map_err(MarkerError::at(marker, "could not replace the marker"))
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
