//! The guards an unattended Ostinato session runs before each shell command.
//!
//! Owned by lane C (guards); docs/guards.md says what is refused and why. A
//! guard fails closed: whatever cannot be read or understood is refused, so
//! callers treat an error as a refusal.

mod api;
mod git;
mod identity;
mod install;
mod json;
mod programs;
mod protect;
mod rules;
mod shell;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The shell reader the guard reads every command with, for other tools
/// that must read commands the same way: the repo's `gh pr ready` hook in
/// crates/repo-tools uses it, so the two cannot drift apart.
pub use shell::{MAX_DEPTH, Parsed, Redirect, Simple, Syntax, Word, parse};

/// The command words the guard reads specially, for the same tools: the
/// reserved words that open a compound command, the words that open a line
/// with no command of its own, and the commands that run another command.
pub use rules::{HEADERS, LEADING_RESERVED, WRAPPERS, is_wrapper};

/// The agent's GitHub identity, which `osti guard install` hands a session
/// (docs/guards.md, "The agent's identity"), and the variables the install
/// reads it from.
pub use identity::{
    ACCOUNT_VAR, AGENT_VAR, Agent, EMAIL_VAR, Identity, NAME_VAR, SECURITY_VAR, SERVICE_VAR,
};

/// The environment variable that marks an Ostinato session: any value but
/// empty. The loop sets it for `osti write` anyway, so its sessions carry
/// it.
pub const RUN_VAR: &str = "OSTINATO_RUN";

/// The marker file, relative to a worktree, that marks an Ostinato session.
/// The loop writes it; the guard looks for it in the session's folder and
/// every folder above, stopping below `$HOME`. It may be empty, or hold
/// lines of `default_branch=<name>`, each naming one more branch the guard
/// treats as a default branch.
pub const MARKER: &str = ".claude/ostinato-session";

/// The marker line that names one more default branch.
const DEFAULT_BRANCH_KEY: &str = "default_branch";

/// What can go wrong deciding or installing a guard.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GuardError {
    /// The hook event is not what Claude Code sends before a tool call.
    #[error("the hook event {0}")]
    BadEvent(String),
    /// Looking for the marker file failed.
    #[error("could not look for the Ostinato marker at {path}: {source}")]
    Marker {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The worktree or its settings file could not be read or written.
    #[error("{path} {why}")]
    Settings { path: PathBuf, why: String },
    /// The agent's identity could not be read from the settings, or handed
    /// to a session.
    #[error("{0}")]
    Identity(String),
}

/// Whether the session running the command is an Ostinato session, which
/// the loop marks with an environment variable or a marker file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Session {
    /// An unattended Ostinato session: the guards apply.
    Ostinato,
    /// Any other session: everything is allowed.
    Other,
}

/// The guard's answer for one command.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    /// Let the command run.
    Allow,
    /// Refuse it, saying why.
    Refuse(String),
}

/// Works out whether the session in `cwd` is an Ostinato session: `RUN_VAR`
/// is set, or `MARKER` sits in `cwd`, a folder above it, or the folder
/// Claude Code names in `CLAUDE_PROJECT_DIR` or one above that. The search
/// stops below `$HOME`, so a marker in the home folder marks nothing.
///
/// # Errors
///
/// [`GuardError::Marker`] when a folder inside the worktree cannot be
/// checked for the marker, or the marker cannot be read.
pub fn detect_session(cwd: &Path) -> Result<Session, GuardError> {
    let project = project_dir();
    let mut dirs = vec![cwd];
    if let Some(project) = &project {
        dirs.push(project);
    }
    detect(std::env::var_os(RUN_VAR), &dirs, home().as_deref()).map(|found| found.session)
}

fn project_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_PROJECT_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// What the session search found: the session, and the default branches
/// the markers name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    session: Session,
    branches: Vec<String>,
}

/// Looks for the marker from each of `dirs` upwards, and reads the branches
/// each marker found names. `run` (the variable) marks a session on its
/// own, but the markers are still read for their branches.
fn detect(run: Option<OsString>, dirs: &[&Path], home: Option<&Path>) -> Result<Found, GuardError> {
    let mut found = Found {
        session: if run.is_some_and(|value| !value.is_empty()) {
            Session::Ostinato
        } else {
            Session::Other
        },
        branches: Vec::new(),
    };
    for dir in dirs {
        if let Some(marker) = find_marker(dir, home)? {
            found.session = Session::Ostinato;
            for branch in read_marker(&marker)? {
                if !found.branches.contains(&branch) {
                    found.branches.push(branch);
                }
            }
        }
    }
    Ok(found)
}

/// The marker in `dir` or the nearest folder above it, never at or above
/// `home`. A folder that cannot be checked refuses when it sits in the
/// worktree (at or below the first folder holding `.git`); above the
/// worktree, or with no worktree at all, it is passed over, so a locked
/// folder elsewhere on the machine does not refuse every command. The
/// search goes on above the worktree, so a marker above a nested
/// repository or submodule is still found.
fn find_marker(dir: &Path, home: Option<&Path>) -> Result<Option<PathBuf>, GuardError> {
    let mut pending: Option<GuardError> = None;
    let mut inside = true;
    for folder in dir.ancestors() {
        if home.is_some_and(|home| home.starts_with(folder)) {
            break;
        }
        let path = folder.join(MARKER);
        match path.try_exists() {
            Ok(true) => return Ok(Some(path)),
            Ok(false) => {}
            Err(source) => {
                if inside && pending.is_none() {
                    pending = Some(GuardError::Marker { path, source });
                }
            }
        }
        if inside && folder.join(".git").try_exists().unwrap_or(false) {
            if let Some(err) = pending.take() {
                return Err(err);
            }
            inside = false;
        }
    }
    Ok(None)
}

/// The default branches a marker names. An empty marker, or one with
/// lines the guard does not know, still marks a session; one it cannot
/// read refuses, since it may name a branch to protect.
fn read_marker(path: &Path) -> Result<Vec<String>, GuardError> {
    let bytes = std::fs::read(path).map_err(|source| GuardError::Marker {
        path: path.to_path_buf(),
        source,
    })?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == DEFAULT_BRANCH_KEY)
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect())
}

/// One `PreToolUse` event, checked for the fields the guard needs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    /// The shell command, for a Bash call; `None` for any other tool.
    command: Option<String>,
    /// The session's working directory, when the event names one.
    cwd: Option<PathBuf>,
}

impl Event {
    /// Reads the event. Only `hook_event_name`, `tool_name` and, for Bash,
    /// `tool_input.command` are required; other fields are ignored, so a
    /// field Claude Code adds later does not refuse every command.
    fn parse(hook_input: &str) -> Result<Self, GuardError> {
        let bad = |why: &str| GuardError::BadEvent(why.to_owned());
        let value: Value = serde_json::from_str(hook_input)
            .map_err(|err| GuardError::BadEvent(format!("is not JSON ({err})")))?;
        let event = value
            .as_object()
            .ok_or_else(|| bad("is not a JSON object"))?;
        match event.get("hook_event_name") {
            Some(Value::String(name)) if name == "PreToolUse" => {}
            Some(Value::String(name)) => {
                return Err(GuardError::BadEvent(format!(
                    "is a {name} event; the guard runs only as a PreToolUse hook"
                )));
            }
            _ => return Err(bad("has no hook_event_name")),
        }
        let tool = event
            .get("tool_name")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("has no tool_name"))?;
        let cwd = match event.get("cwd") {
            None | Some(Value::Null) => None,
            Some(Value::String(cwd)) => Some(PathBuf::from(cwd)),
            Some(_) => return Err(bad("has a cwd that is not text")),
        };
        if tool != "Bash" {
            return Ok(Self { command: None, cwd });
        }
        let command = event
            .get("tool_input")
            .and_then(Value::as_object)
            .ok_or_else(|| bad("is a Bash call with no tool_input"))?
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("is a Bash call with no command"))?;
        Ok(Self {
            command: Some(command.to_owned()),
            cwd,
        })
    }
}

/// Decides one `PreToolUse` hook event, given as the JSON Claude Code sends
/// on standard input. The event is checked first, so a malformed one is
/// refused in any session; then outside an Ostinato session everything is
/// allowed.
///
/// # Errors
///
/// [`GuardError::BadEvent`] when the input is not a `PreToolUse` event.
pub fn evaluate(hook_input: &str, session: Session) -> Result<Decision, GuardError> {
    let event = Event::parse(hook_input)?;
    Ok(decide(&event, session, &[], &git::Git))
}

fn decide(event: &Event, session: Session, branches: &[String], repo: &dyn git::Repo) -> Decision {
    if session != Session::Ostinato {
        return Decision::Allow;
    }
    let Some(command) = &event.command else {
        return Decision::Allow;
    };
    match rules::check(command, event.cwd.as_deref(), branches, repo) {
        None => Decision::Allow,
        Some(reason) => Decision::Refuse(reason),
    }
}

/// The whole hook: reads the event, works out the session from the event's
/// working directory and `process_cwd`, and decides. This is what
/// `osti guard` runs. A `SessionStart` event, from the hook `osti guard
/// install` adds for the agent's identity, hands the session that identity
/// instead and is allowed when that works.
///
/// # Errors
///
/// [`GuardError::BadEvent`] for a malformed event,
/// [`GuardError::Marker`] when the marker cannot be looked for, and
/// [`GuardError::Identity`] when a session could not be given the agent's
/// identity; the caller refuses on any.
pub fn run_hook(hook_input: &str, process_cwd: &Path) -> Result<Decision, GuardError> {
    if is_session_start(hook_input) {
        identity::session_start(|var| std::env::var_os(var))?;
        return Ok(Decision::Allow);
    }
    let event = Event::parse(hook_input)?;
    let project = project_dir();
    let mut dirs = vec![process_cwd];
    if let Some(project) = &project {
        dirs.push(project);
    }
    if let Some(cwd) = &event.cwd {
        dirs.push(cwd);
    }
    let found = detect(std::env::var_os(RUN_VAR), &dirs, home().as_deref())?;
    Ok(decide(&event, found.session, &found.branches, &git::Git))
}

/// Whether the hook input is a `SessionStart` event: a JSON object whose
/// `hook_event_name` is `SessionStart`. Anything else goes on to be read as
/// a `PreToolUse` event, and refused when it is not one.
fn is_session_start(hook_input: &str) -> bool {
    serde_json::from_str::<Value>(hook_input).is_ok_and(|value| {
        value.get("hook_event_name").and_then(Value::as_str) == Some("SessionStart")
    })
}

/// Writes the guard hook into `worktree`'s local Claude settings
/// (`.claude/settings.local.json`) and returns the file it wrote. The hook
/// runs the osti at `osti`, by its full path, so it does not depend on the
/// session's PATH. With an agent account, a `SessionStart` hook that hands
/// the session the agent's GitHub identity goes in too; with
/// [`Agent::None`], any such hook from an earlier install is removed. Other
/// settings and hooks in the file are kept; older guard and identity hooks
/// are replaced, so running it twice adds nothing.
///
/// # Errors
///
/// [`GuardError::Settings`] when the worktree is not a folder, or the file
/// cannot be read, is not a JSON object of the expected shape, or cannot be
/// written. A file it cannot read is left as it is.
pub fn install(worktree: &Path, osti: &Path, agent: &Agent) -> Result<PathBuf, GuardError> {
    install::install(worktree, osti, agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASH: &str = r#"{"session_id":"s","cwd":"/tmp","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"gh pr merge 1"},"tool_use_id":"t"}"#;

    #[test]
    fn reads_a_real_event() {
        let event = Event::parse(BASH).unwrap();
        assert_eq!(event.command.as_deref(), Some("gh pr merge 1"));
        assert_eq!(event.cwd, Some(PathBuf::from("/tmp")));
        let read = r#"{"hook_event_name":"PreToolUse","tool_name":"Read","tool_input":{}}"#;
        assert_eq!(Event::parse(read).unwrap().command, None);
    }

    #[test]
    fn refuses_malformed_events() {
        for bad in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}"#,
            r#"{"hook_event_name":"PreToolUse","tool_input":{"command":"ls"}}"#,
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#,
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{}}"#,
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":7}}"#,
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":"ls"}"#,
            r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","cwd":3,"tool_input":{"command":"ls"}}"#,
        ] {
            for session in [Session::Ostinato, Session::Other] {
                assert!(evaluate(bad, session).is_err(), "{bad}");
            }
        }
    }

    #[test]
    fn allows_everything_outside_a_session() {
        assert_eq!(evaluate(BASH, Session::Other).unwrap(), Decision::Allow);
        assert!(matches!(
            evaluate(BASH, Session::Ostinato).unwrap(),
            Decision::Refuse(_)
        ));
    }

    #[test]
    fn other_tools_pass() {
        let edit =
            r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"x"}}"#;
        assert_eq!(evaluate(edit, Session::Ostinato).unwrap(), Decision::Allow);
    }

    #[test]
    fn the_variable_or_the_marker_marks_a_session() {
        let root = std::env::temp_dir().join(format!("osti-guard-detect-{}", std::process::id()));
        let deep = root.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::remove_file(root.join(MARKER)).ok();
        let session = |run: Option<&str>, dirs: &[&Path]| {
            detect(run.map(OsString::from), dirs, None).unwrap().session
        };
        assert_eq!(session(None, &[&deep]), Session::Other);
        assert_eq!(session(Some(""), &[&deep]), Session::Other);
        assert_eq!(session(Some("r-1"), &[&deep]), Session::Ostinato);
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(MARKER), "").unwrap();
        assert_eq!(session(None, &[&deep]), Session::Ostinato);
        assert_eq!(
            session(None, &[Path::new("/no/such"), &deep]),
            Session::Ostinato
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_search_stops_below_home() {
        let root = std::env::temp_dir().join(format!("osti-guard-home-{}", std::process::id()));
        let deep = root.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(MARKER), "").unwrap();
        // The marker sits in "home" itself: not found.
        let found = detect(None, &[&deep], Some(&root)).unwrap();
        assert_eq!(found.session, Session::Other);
        // Nor from above it.
        let found = detect(None, &[&deep], Some(&root.join("a"))).unwrap();
        assert_eq!(found.session, Session::Other);
        // Below a home elsewhere, it is.
        let found = detect(None, &[&deep], Some(Path::new("/no/such/home"))).unwrap();
        assert_eq!(found.session, Session::Ostinato);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_locked_folder_refuses_only_inside_the_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("osti-guard-locked-{}", std::process::id()));
        let repo = root.join("repo");
        let deep = repo.join("src/deep");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let lock = |dir: &Path, mode: u32| {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        // A locked .claude above the worktree is passed over.
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        lock(&root.join(".claude"), 0);
        let found = detect(None, &[&deep], None);
        lock(&root.join(".claude"), 0o755);
        assert_eq!(found.unwrap().session, Session::Other);
        // One in the worktree refuses.
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        lock(&repo.join(".claude"), 0);
        let found = detect(None, &[&deep], None);
        lock(&repo.join(".claude"), 0o755);
        assert!(found.is_err());
        // With no worktree at all, it is passed over.
        std::fs::remove_dir_all(repo.join(".git")).unwrap();
        lock(&repo.join(".claude"), 0);
        let found = detect(None, &[&deep], None);
        lock(&repo.join(".claude"), 0o755);
        assert_eq!(found.unwrap().session, Session::Other);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_marker_can_name_default_branches() {
        let root = std::env::temp_dir().join(format!("osti-guard-branches-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(
            root.join(MARKER),
            "# written by the loop\ndefault_branch=trunk\n default_branch = release \nother=x\ngarbage\n",
        )
        .unwrap();
        let found = detect(None, &[&root], None).unwrap();
        assert_eq!(found.session, Session::Ostinato);
        assert_eq!(found.branches, ["trunk", "release"]);
        // The variable marks the session; the marker still adds branches.
        let found = detect(Some(OsString::from("r-1")), &[&root], None).unwrap();
        assert_eq!(found.branches, ["trunk", "release"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
