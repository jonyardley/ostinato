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
mod label;
mod launch;
mod programs;
mod protect;
mod rules;
mod sandbox;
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

/// The folder `osti guard install` keeps out of git: the one that holds a
/// session's outbox (docs/record-format.md, "The outbox").
pub use install::OUTBOX_EXCLUDE;

/// What a loop starts a session with, and what `osti guard probe` reads
/// back: the full `--settings` value, and the checks on the probe
/// session's evidence and on osti's own calls as the agent (docs/guards.md,
/// "Installing it").
pub use launch::{
    PROBE_CURL, PROBE_NO_TOKEN, PROBE_TOKEN, probe_check, probe_login_check, probe_prompt,
    probe_push_check, probe_push_target, sandbox_settings,
};

/// The folder osti acts as the agent from, which every session is denied
/// reading.
pub use sandbox::{AGENT_WORKDIR, agent_workdir};

/// The agent's GitHub identity, which `osti guard install` hands a session
/// (docs/guards.md, "The agent's identity"), and the variables the install
/// reads it from.
pub use identity::{
    ACCOUNT_VAR, AGENT_VAR, Agent, EMAIL_VAR, Identity, NAME_VAR, SECURITY_VAR, SERVICE_VAR,
    is_token_name, tokens_in_session_envs,
};

/// The environment variable that marks an Ostinato session: any value but
/// empty. The loop sets it for `osti write` anyway, so its sessions carry
/// it.
pub const RUN_VAR: &str = "OSTINATO_RUN";

/// The marker file, relative to a worktree, that marks an Ostinato session.
/// The loop writes it; the guard looks for it in the session's folder and
/// every folder above, stopping below `$HOME`. It may be empty, or hold
/// lines of `default_branch=<name>`, each naming one more branch the guard
/// treats as a default branch, and of `ready_label=<name>`, each naming a
/// label the session may not add.
pub const MARKER: &str = ".claude/ostinato-session";

/// The key of the marker line that names one more default branch, as in
/// `default_branch=trunk`.
pub const DEFAULT_BRANCH_KEY: &str = "default_branch";

/// The key of the marker line that names the project's ready label, as in
/// `ready_label=ready`.
pub const READY_LABEL_KEY: &str = "ready_label";

/// The default branches a marker's bytes name, in order, as the guard
/// reads them: each `default_branch=<name>` line, spaces around the key and
/// the name ignored, empty names skipped. Bytes that are not UTF-8 do not
/// stop the lines around them counting, and lines the guard does not know
/// are ignored.
#[must_use]
pub fn marker_branches(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == DEFAULT_BRANCH_KEY)
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect()
}

/// A name a marker line cannot hold as a branch of its own: empty, or with
/// whitespace, a line break or another control character in it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a branch name: it must be one word, with no spaces or line breaks")]
pub struct BadBranchName(pub String);

/// Checks that `name` can stand in a `default_branch=<name>` line and be
/// read back as the same branch: not empty, with no whitespace and no
/// control characters.
///
/// # Errors
///
/// [`BadBranchName`] when it cannot.
pub fn check_branch_name(name: &str) -> Result<(), BadBranchName> {
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(BadBranchName(name.to_owned()));
    }
    Ok(())
}

/// Adds a `default_branch=<name>` line to a marker's bytes for each of
/// `names` it does not already name, keeping every byte already there and
/// ending the last line first if it has no line break. Returns whether
/// anything was added.
///
/// # Errors
///
/// [`BadBranchName`] for the first of `names` that [`check_branch_name`]
/// refuses. Every name is checked before anything is added, so `bytes` is
/// left as it was.
pub fn add_default_branches(bytes: &mut Vec<u8>, names: &[String]) -> Result<bool, BadBranchName> {
    for name in names {
        check_branch_name(name)?;
    }
    let mut known = marker_branches(bytes);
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
    Ok(added)
}

/// A ready label a marker line cannot hold: empty or only whitespace, or
/// with a comma, a line break, another control character or bytes that are
/// not UTF-8 in it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a ready label: it must not be empty or hold a comma, a line break, another control character or text that is not UTF-8"
)]
pub struct BadReadyLabel(pub String);

/// Checks that `name` can stand in a `ready_label=<name>` line and be read
/// back as the same label. Spaces are kept, since GitHub labels hold them.
/// A comma is refused because gh splits label values on commas.
///
/// # Errors
///
/// [`BadReadyLabel`] when it cannot.
pub fn check_ready_label(name: &str) -> Result<(), BadReadyLabel> {
    if name.trim().is_empty()
        || name
            .chars()
            .any(|c| c.is_control() || c == ',' || c == char::REPLACEMENT_CHARACTER)
    {
        return Err(BadReadyLabel(name.to_owned()));
    }
    Ok(())
}

/// The ready labels a marker's bytes name, in order: each
/// `ready_label=<name>` line, whitespace around the key and the name
/// ignored, as for a default branch.
///
/// # Errors
///
/// [`BadReadyLabel`] for the first line whose name [`check_ready_label`]
/// refuses, so a hand-edited marker fails closed rather than dropping the
/// rule. A line naming `ready_label` with bytes that are not UTF-8 in it
/// is refused too.
pub fn marker_ready_labels(bytes: &[u8]) -> Result<Vec<String>, BadReadyLabel> {
    let text = String::from_utf8_lossy(bytes);
    let mut labels = Vec::new();
    for line in text.lines() {
        if line.contains(char::REPLACEMENT_CHARACTER) && line.contains(READY_LABEL_KEY) {
            return Err(BadReadyLabel(line.to_owned()));
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != READY_LABEL_KEY {
            continue;
        }
        let value = value.trim();
        check_ready_label(value)?;
        labels.push(value.to_owned());
    }
    Ok(labels)
}

/// Adds a `ready_label=<name>` line to a marker's bytes unless it already
/// names that label, keeping every byte already there. Returns whether
/// anything was added.
///
/// # Errors
///
/// [`BadReadyLabel`] when `name`, or a label the marker already names,
/// cannot stand in a marker line; `bytes` is then left as it was.
pub fn add_ready_label(bytes: &mut Vec<u8>, name: &str) -> Result<bool, BadReadyLabel> {
    check_ready_label(name)?;
    if marker_ready_labels(bytes)?
        .iter()
        .any(|have| label::same(have, name))
    {
        return Ok(false);
    }
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    bytes.extend_from_slice(format!("{READY_LABEL_KEY}={name}\n").as_bytes());
    Ok(true)
}

/// The home folder the marker search stops below: `HOME`, when it is set
/// and not empty.
#[must_use]
pub fn home_folder() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The folders the marker search looks in, nearest first: `dir` and each
/// folder above it, stopping at `home` or any folder above it, so a marker
/// in the home folder marks nothing. Each may hold [`MARKER`]. The guard
/// walks these from the session's folder; `osti guard install` walks the
/// same ones from above the worktree, so both find the same marker.
pub fn marker_folders<'a>(
    dir: &'a Path,
    home: Option<&'a Path>,
) -> impl Iterator<Item = &'a Path> + 'a {
    dir.ancestors()
        .take_while(move |folder| !home.is_some_and(|home| home.starts_with(folder)))
}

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
    /// The marker names a ready label it cannot hold.
    #[error("the Ostinato marker at {path} has a bad ready_label line: {source}")]
    MarkerLabel {
        path: PathBuf,
        source: BadReadyLabel,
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
    detect(std::env::var_os(RUN_VAR), &dirs, home_folder().as_deref()).map(|found| found.session)
}

/// The folder holding the marker that makes the session in `cwd` a guarded
/// one, found as [`detect_session`] finds it: from `cwd`, then from the
/// folder in `CLAUDE_PROJECT_DIR`, each upwards and short of `$HOME`.
/// `None` when no marker marks the session, even when `RUN_VAR` does,
/// since then there is no marked worktree. `osti write` hands a guarded
/// session's lines to the outbox in this folder.
///
/// # Errors
///
/// [`GuardError::Marker`] as for [`detect_session`]: a folder inside the
/// worktree that cannot be checked for the marker.
pub fn session_folder(cwd: &Path) -> Result<Option<PathBuf>, GuardError> {
    let project = project_dir();
    let home = home_folder();
    for dir in std::iter::once(cwd).chain(project.as_deref()) {
        if let Some(marker) = find_marker(dir, home.as_deref())? {
            let depth = Path::new(MARKER).components().count();
            return Ok(marker.ancestors().nth(depth).map(Path::to_path_buf));
        }
    }
    Ok(None)
}

fn project_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_PROJECT_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// What the session search found: the session, and the default branches
/// and ready labels the markers name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    session: Session,
    branches: Vec<String>,
    labels: Vec<String>,
}

impl Found {
    fn other() -> Self {
        Self {
            session: Session::Other,
            branches: Vec::new(),
            labels: Vec::new(),
        }
    }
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
        labels: Vec::new(),
    };
    for dir in dirs {
        if let Some(marker) = find_marker(dir, home)? {
            found.session = Session::Ostinato;
            let (branches, labels) = read_marker(&marker)?;
            for branch in branches {
                if !found.branches.contains(&branch) {
                    found.branches.push(branch);
                }
            }
            for label in labels {
                if !found.labels.contains(&label) {
                    found.labels.push(label);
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
    for folder in marker_folders(dir, home) {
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

/// The default branches and ready labels a marker names. An empty marker,
/// or one with lines the guard does not know, still marks a session; one
/// it cannot read, or with a ready label it cannot hold, refuses, since it
/// may name a branch or label to protect.
fn read_marker(path: &Path) -> Result<(Vec<String>, Vec<String>), GuardError> {
    let bytes = std::fs::read(path).map_err(|source| GuardError::Marker {
        path: path.to_path_buf(),
        source,
    })?;
    let labels = marker_ready_labels(&bytes).map_err(|source| GuardError::MarkerLabel {
        path: path.to_path_buf(),
        source,
    })?;
    Ok((marker_branches(&bytes), labels))
}

/// The Claude Code tools that run a shell command given as
/// `tool_input.command`: Bash, and Monitor, which runs its command in the
/// background and streams what it prints. The installed hook matches
/// both, and the guard reads both commands the same way.
const SHELL_TOOLS: &[&str] = &["Bash", "Monitor"];

/// One `PreToolUse` event, checked for the fields the guard needs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    /// The shell command, for a Bash or Monitor call; `None` for any other
    /// tool, and for a Monitor that watches a WebSocket.
    command: Option<String>,
    /// The session's working directory, when the event names one.
    cwd: Option<PathBuf>,
}

impl Event {
    /// Reads the event. Only `hook_event_name`, `tool_name` and, for Bash
    /// and Monitor, `tool_input.command` are required (a Monitor may name
    /// a WebSocket instead, as a `ws` object); other fields are ignored, so
    /// a field Claude Code adds later does not refuse every command.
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
        if !SHELL_TOOLS.contains(&tool) {
            return Ok(Self { command: None, cwd });
        }
        let input = event
            .get("tool_input")
            .and_then(Value::as_object)
            .ok_or_else(|| GuardError::BadEvent(format!("is a {tool} call with no tool_input")))?;
        let command = match input.get("command") {
            Some(Value::String(command)) => command,
            // A Monitor that watches a WebSocket runs no shell command.
            None if tool == "Monitor" && matches!(input.get("ws"), Some(Value::Object(_))) => {
                return Ok(Self { command: None, cwd });
            }
            _ => {
                return Err(GuardError::BadEvent(format!(
                    "is a {tool} call with no command"
                )));
            }
        };
        Ok(Self {
            command: Some(command.clone()),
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
    Ok(decide(&event, session, &Found::other(), &git::Git))
}

fn decide(event: &Event, session: Session, found: &Found, repo: &dyn git::Repo) -> Decision {
    if session != Session::Ostinato {
        return Decision::Allow;
    }
    let Some(command) = &event.command else {
        return Decision::Allow;
    };
    match rules::check(
        command,
        event.cwd.as_deref(),
        &found.branches,
        &found.labels,
        repo,
    ) {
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
        let inherited: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
        identity::session_start(|var| std::env::var_os(var), &inherited)?;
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
    let found = detect(std::env::var_os(RUN_VAR), &dirs, home_folder().as_deref())?;
    Ok(decide(&event, found.session, &found, &git::Git))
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
/// session's PATH, and matches Bash and Monitor. Deny rules go in too, so
/// the session's file tools cannot change this file, the marker or the
/// project's `.claude/settings.json`, and `disableAllHooks` is set to
/// false, so the project settings cannot turn the hook off. With an agent
/// account, a `SessionStart` hook that hands the session the agent's
/// GitHub identity goes in too; with [`Agent::None`], any such hook from an
/// earlier install is removed. Other settings and hooks in the file are
/// kept; older guard and identity hooks are replaced, so running it twice
/// adds nothing.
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

    /// A Monitor event in the shape Claude Code 2.1.325 sent in the probe
    /// (docs/guards.md, "Monitor").
    fn monitor(input: &str) -> String {
        format!(
            r#"{{"session_id":"s","cwd":"/tmp","hook_event_name":"PreToolUse","tool_name":"Monitor","tool_input":{input},"tool_use_id":"t"}}"#
        )
    }

    #[test]
    fn monitor_commands_are_read_like_bash() {
        let event = Event::parse(&monitor(
            r#"{"description":"watch CI","timeout_ms":60000,"command":"gh pr merge 1"}"#,
        ))
        .unwrap();
        assert_eq!(event.command.as_deref(), Some("gh pr merge 1"));
        assert_eq!(event.cwd, Some(PathBuf::from("/tmp")));
        assert!(matches!(
            evaluate(
                &monitor(r#"{"description":"x","command":"gh pr merge 1"}"#),
                Session::Ostinato
            )
            .unwrap(),
            Decision::Refuse(_)
        ));
        assert_eq!(
            evaluate(
                &monitor(r#"{"description":"x","command":"gh run watch 5"}"#),
                Session::Ostinato
            )
            .unwrap(),
            Decision::Allow
        );
        // A WebSocket monitor runs no shell command.
        let ws = monitor(r#"{"description":"x","ws":{"url":"wss://example.test"}}"#);
        assert_eq!(Event::parse(&ws).unwrap().command, None);
        assert_eq!(evaluate(&ws, Session::Ostinato).unwrap(), Decision::Allow);
    }

    #[test]
    fn refuses_malformed_monitor_events() {
        for input in [
            r#"{"description":"x"}"#,
            r#"{"command":5}"#,
            r#"{"ws":{},"command":5}"#,
            r#"{"ws":{},"command":null}"#,
            r#"{"ws":null}"#,
            r#"{"ws":"x"}"#,
            r#""gh pr merge 1""#,
        ] {
            for session in [Session::Ostinato, Session::Other] {
                assert!(evaluate(&monitor(input), session).is_err(), "{input}");
            }
        }
        let none = r#"{"hook_event_name":"PreToolUse","tool_name":"Monitor"}"#;
        assert!(evaluate(none, Session::Other).is_err());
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

    #[test]
    fn marker_lines_are_read_and_added_as_the_guard_reads_them() {
        assert_eq!(
            marker_branches(b"# x\n\xff\n default_branch = trunk \ndefault_branch=\nother=y\n"),
            ["trunk"]
        );
        // Kept byte for byte; only what is missing is added, after a line
        // break.
        let mut bytes = b"# \xff\ndefault_branch=trunk".to_vec();
        assert!(
            add_default_branches(
                &mut bytes,
                &["trunk".to_owned(), "next".to_owned(), "next".to_owned()]
            )
            .unwrap()
        );
        assert_eq!(
            bytes,
            b"# \xff\ndefault_branch=trunk\ndefault_branch=next\n"
        );
        assert!(!add_default_branches(&mut bytes, &["next".to_owned()]).unwrap());
        let mut empty = Vec::new();
        assert!(!add_default_branches(&mut empty, &[]).unwrap());
        assert_eq!(empty, b"");
    }

    #[test]
    fn a_name_the_marker_cannot_hold_is_refused_before_anything_is_added() {
        for bad in ["", "a b", "a\nb", "a\tb", "a\rb", "a\u{7}b", "a\u{a0}b"] {
            assert!(check_branch_name(bad).is_err(), "{bad:?}");
            let mut bytes = b"default_branch=trunk\n".to_vec();
            let names = ["next".to_owned(), bad.to_owned()];
            assert_eq!(
                add_default_branches(&mut bytes, &names),
                Err(BadBranchName(bad.to_owned()))
            );
            assert_eq!(bytes, b"default_branch=trunk\n", "{bad:?}");
        }
        for good in ["main", "trunk", "release/1.2", "feature-x"] {
            assert_eq!(check_branch_name(good), Ok(()));
        }
        assert_eq!(
            BadBranchName("a b".to_owned()).to_string(),
            "\"a b\" is not a branch name: it must be one word, with no spaces or \
             line breaks"
        );
    }

    #[test]
    fn ready_label_lines_are_read_and_added_as_the_guard_reads_them() {
        assert_eq!(
            marker_ready_labels(b"default_branch=trunk\n ready_label = queue me \nother=x\n")
                .unwrap(),
            ["queue me"]
        );
        for bad in [
            "ready_label=\n",
            "ready_label=  \n",
            "ready_label=a\tb\n",
            "ready_label=a\rb\n",
            "ready_label=bug,queue me\n",
            "ready_label=\"a,b\"\n",
        ] {
            assert!(marker_ready_labels(bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert!(marker_ready_labels(b"ready_label=queue \xffme\n").is_err());
        assert!(marker_ready_labels(b"ready_label\xff=queue me\n").is_err());
        assert_eq!(
            marker_ready_labels(b"# \xff\nready_label=queue me\t\n").unwrap(),
            ["queue me"]
        );
        assert_eq!(
            marker_branches(b"default_branch=trunk\t\n"),
            ["trunk"],
            "branches and labels drop the same whitespace"
        );
        let mut bytes = b"default_branch=trunk".to_vec();
        assert!(add_ready_label(&mut bytes, "queue me").unwrap());
        assert!(!add_ready_label(&mut bytes, "Queue Me").unwrap());
        assert_eq!(bytes, b"default_branch=trunk\nready_label=queue me\n");
        for bad in ["", " ", "a\nb", "a\u{7}b", "a,b", "a\u{fffd}b"] {
            assert_eq!(
                add_ready_label(&mut bytes, bad),
                Err(BadReadyLabel(bad.to_owned()))
            );
        }
        assert_eq!(bytes, b"default_branch=trunk\nready_label=queue me\n");
        let root = std::env::temp_dir().join(format!("osti-guard-label-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(MARKER), "ready_label=queue me\n").unwrap();
        assert_eq!(detect(None, &[&root], None).unwrap().labels, ["queue me"]);
        std::fs::write(root.join(MARKER), "ready_label=queue\u{7}me\n").unwrap();
        assert!(matches!(
            detect(None, &[&root], None),
            Err(GuardError::MarkerLabel { .. })
        ));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn marker_folders_stop_below_home() {
        let all: Vec<&Path> = marker_folders(Path::new("/a/b/c"), None).collect();
        assert_eq!(
            all,
            [
                Path::new("/a/b/c"),
                Path::new("/a/b"),
                Path::new("/a"),
                Path::new("/")
            ]
        );
        let below: Vec<&Path> =
            marker_folders(Path::new("/a/b/c"), Some(Path::new("/a/b"))).collect();
        assert_eq!(below, [Path::new("/a/b/c")]);
        assert_eq!(
            marker_folders(Path::new("/a/b"), Some(Path::new("/a/b/c"))).count(),
            0
        );
    }
}
