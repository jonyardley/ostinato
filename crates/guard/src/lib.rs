//! The guards an unattended Ostinato session runs before each shell command.
//!
//! Owned by lane C (guards); docs/guards.md says what is refused and why. A
//! guard fails closed: whatever cannot be read or understood is refused, so
//! callers treat an error as a refusal.

mod git;
mod install;
mod rules;
mod shell;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The environment variable that marks an Ostinato session: any value but
/// empty. The loop sets it for `osti write` anyway, so its sessions carry
/// it.
pub const RUN_VAR: &str = "OSTINATO_RUN";

/// The marker file, relative to a worktree, that marks an Ostinato session.
/// The loop writes it; the guard looks for it in the session's folder and
/// every folder above.
pub const MARKER: &str = ".claude/ostinato-session";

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
/// Claude Code names in `CLAUDE_PROJECT_DIR` or one above that.
///
/// # Errors
///
/// [`GuardError::Marker`] when a folder cannot be checked for the marker.
pub fn detect_session(cwd: &Path) -> Result<Session, GuardError> {
    let project = std::env::var_os("CLAUDE_PROJECT_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    let mut dirs = vec![cwd];
    if let Some(project) = &project {
        dirs.push(project);
    }
    detect(std::env::var_os(RUN_VAR), &dirs)
}

fn detect(run: Option<OsString>, dirs: &[&Path]) -> Result<Session, GuardError> {
    if run.is_some_and(|value| !value.is_empty()) {
        return Ok(Session::Ostinato);
    }
    for dir in dirs {
        for folder in dir.ancestors() {
            let path = folder.join(MARKER);
            match path.try_exists() {
                Ok(true) => return Ok(Session::Ostinato),
                Ok(false) => {}
                Err(source) => return Err(GuardError::Marker { path, source }),
            }
        }
    }
    Ok(Session::Other)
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
    Ok(decide(&event, session, &git::Git))
}

fn decide(event: &Event, session: Session, repo: &dyn git::Repo) -> Decision {
    if session != Session::Ostinato {
        return Decision::Allow;
    }
    let Some(command) = &event.command else {
        return Decision::Allow;
    };
    match rules::check(command, event.cwd.as_deref(), repo) {
        None => Decision::Allow,
        Some(reason) => Decision::Refuse(reason),
    }
}

/// The whole hook: reads the event, works out the session from the event's
/// working directory and `process_cwd`, and decides. This is what
/// `osti guard` runs.
///
/// # Errors
///
/// [`GuardError::BadEvent`] for a malformed event and
/// [`GuardError::Marker`] when the marker cannot be looked for; the caller
/// refuses on either.
pub fn run_hook(hook_input: &str, process_cwd: &Path) -> Result<Decision, GuardError> {
    let event = Event::parse(hook_input)?;
    let mut session = detect_session(process_cwd)?;
    if session != Session::Ostinato
        && let Some(cwd) = &event.cwd
    {
        session = detect(None, &[cwd])?;
    }
    Ok(decide(&event, session, &git::Git))
}

/// Writes the guard hook into `worktree`'s local Claude settings
/// (`.claude/settings.local.json`) and returns the file it wrote. The hook
/// runs the osti at `osti`, by its full path, so it does not depend on the
/// session's PATH. Other settings and hooks in the file are kept; an older
/// guard hook is replaced, so running it twice adds nothing.
///
/// # Errors
///
/// [`GuardError::Settings`] when the worktree is not a folder, or the file
/// cannot be read, is not a JSON object of the expected shape, or cannot be
/// written. A file it cannot read is left as it is.
pub fn install(worktree: &Path, osti: &Path) -> Result<PathBuf, GuardError> {
    install::install(worktree, osti)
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
        assert_eq!(detect(None, &[&deep]).unwrap(), Session::Other);
        assert_eq!(
            detect(Some(OsString::new()), &[&deep]).unwrap(),
            Session::Other
        );
        assert_eq!(
            detect(Some(OsString::from("r-1")), &[&deep]).unwrap(),
            Session::Ostinato
        );
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(MARKER), "").unwrap();
        assert_eq!(detect(None, &[&deep]).unwrap(), Session::Ostinato);
        assert_eq!(
            detect(None, &[Path::new("/no/such"), &deep]).unwrap(),
            Session::Ostinato
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
