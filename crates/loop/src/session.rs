//! Starting, reading, watching and stopping one Claude Code background
//! session through the `claude` program. The formats were captured from
//! Claude Code 2.1.332; fixtures/session holds hand-written copies.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::start::SessionCommand;
use crate::watch::{LatestWrite, SessionState, WaitingOn};

const START_WAIT: Duration = Duration::from_secs(120);
const LIST_WAIT: Duration = Duration::from_secs(30);
const STOP_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("could not run {program}: {source}")]
    Run { program: String, source: io::Error },
    #[error("{program} {action} gave no answer within {seconds} seconds, so it was stopped")]
    TimedOut {
        program: String,
        action: String,
        seconds: u64,
    },
    #[error("{program} {action} failed ({status}): {said}")]
    Failed {
        program: String,
        action: String,
        status: ExitStatus,
        said: String,
    },
    #[error("claude --bg printed no session id; it printed: {0}")]
    NoId(String),
    #[error("claude agents --json did not print a list osti can read: {0}")]
    BadList(String),
    #[error("could not read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("HOME is not set, so osti cannot find Claude Code's folders")]
    NoHome,
}

/// The short id `claude --bg` prints, which `claude agents` lists as `id`
/// and `claude stop` takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionId(String);

impl SessionId {
    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        is_id(id).then(|| Self(id.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// What `claude agents --json --all` says of one session. A stopped or
/// ended session stays in that list, so `Missing` is never a finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    Listed(Listed),
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub state: SessionState,
    /// The full id the session's transcript and output files are named by.
    pub transcript_id: String,
    pub cwd: PathBuf,
}

/// Where Claude Code writes a session's files: transcripts under
/// `projects`, background task output under `temp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeDirs {
    pub projects: PathBuf,
    pub temp: PathBuf,
}

impl ClaudeDirs {
    /// `$CLAUDE_CONFIG_DIR/projects` (else `~/.claude/projects`) and
    /// `/tmp/claude-<uid>`, the uid read from the home folder's owner.
    ///
    /// # Errors
    ///
    /// HOME is not set or its folder cannot be read.
    pub fn for_user() -> Result<Self, SessionError> {
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or(SessionError::NoHome)?;
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| home.join(".claude"), PathBuf::from);
        let uid = fs::metadata(&home).map_err(read(&home))?.uid();
        Ok(Self {
            projects: config.join("projects"),
            temp: PathBuf::from(format!("/tmp/claude-{uid}")),
        })
    }
}

/// Runs `claude` with the command's arguments, folder and environment, and
/// reads the id it prints.
///
/// # Errors
///
/// claude could not run, took too long, failed (an untrusted folder, say;
/// its message is kept), or printed no id.
pub fn start(command: &SessionCommand, claude: &Path) -> Result<SessionId, SessionError> {
    start_within(command, claude, START_WAIT)
}

fn start_within(
    command: &SessionCommand,
    claude: &Path,
    wait: Duration,
) -> Result<SessionId, SessionError> {
    let out = run(claude, &command.args, "--bg", wait, |child| {
        child.current_dir(&command.dir);
        for name in &command.env_remove {
            child.env_remove(name);
        }
        for (name, value) in &command.env {
            child.env(name, value);
        }
    })?;
    parse_started(&out).ok_or_else(|| SessionError::NoId(out.trim().to_owned()))
}

fn parse_started(stdout: &str) -> Option<SessionId> {
    let mut parts = stdout
        .lines()
        .next()?
        .strip_prefix("backgrounded")?
        .split('·');
    let empty = parts.next()?;
    if !empty.trim().is_empty() {
        return None;
    }
    SessionId::parse(parts.next()?.trim())
}

/// # Errors
///
/// claude could not run, took too long, failed, or printed no list.
pub fn state(claude: &Path, id: &SessionId) -> Result<Listing, SessionError> {
    let args = ["agents", "--json", "--all"].map(OsString::from);
    let out = run(claude, &args, "agents --json --all", LIST_WAIT, |_| {})?;
    let bad = || SessionError::BadList(out.trim().chars().take(200).collect());
    let list: Vec<Value> = serde_json::from_str(&out).map_err(|_| bad())?;
    let Some(entry) = list
        .iter()
        .filter_map(Value::as_object)
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()))
    else {
        return Ok(Listing::Missing);
    };
    let transcript_id = entry
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|full| is_id(full))
        .ok_or_else(bad)?;
    let cwd = entry.get("cwd").and_then(Value::as_str).ok_or_else(bad)?;
    Ok(Listing::Listed(Listed {
        state: state_of(entry),
        transcript_id: transcript_id.to_owned(),
        cwd: PathBuf::from(cwd),
    }))
}

// The waiting fields and the ended states come from Intrada's crew loop spec.
fn state_of(entry: &Map<String, Value>) -> SessionState {
    if let Some(on) = entry.get("waitingFor").filter(|on| !on.is_null()) {
        return SessionState::Waiting(match on.as_str() {
            Some("permission prompt") => WaitingOn::Permission,
            Some("input needed") => WaitingOn::Input,
            Some("sandbox request") => WaitingOn::Sandbox,
            Some("worker request") => WaitingOn::Worker,
            Some("dialog open") => WaitingOn::Dialog,
            _ => WaitingOn::Unknown,
        });
    }
    if entry.get("status").and_then(Value::as_str) == Some("waiting") {
        return SessionState::Waiting(WaitingOn::Unknown);
    }
    let has_pid = entry.get("pid").is_some_and(|pid| !pid.is_null());
    match entry.get("state").and_then(Value::as_str) {
        Some("working") if has_pid => SessionState::Working,
        Some("working") => SessionState::NoProcess,
        Some("done" | "blocked" | "stopped") => SessionState::Finished,
        Some("failed") => SessionState::Failed,
        _ => SessionState::Unknown,
    }
}

/// The latest write to the session's transcript, its subagents'
/// transcripts and its background tasks' output; `None` before any.
///
/// # Errors
///
/// A file or folder exists but cannot be read.
pub fn latest_write(
    dirs: &ClaudeDirs,
    listed: &Listed,
) -> Result<Option<LatestWrite>, SessionError> {
    let folder = project_folder(&listed.cwd);
    let project = dirs.projects.join(&folder);
    let id = &listed.transcript_id;
    let transcript = modified(&project.join(format!("{id}.jsonl")))?;
    let mut subagents = Vec::new();
    times(&project.join(id).join("subagents"), true, &mut subagents)?;
    let mut background = Vec::new();
    let tasks = dirs.temp.join(&folder).join(id).join("tasks");
    times(&tasks, false, &mut background)?;
    Ok(LatestWrite::across(transcript, &subagents, &background))
}

fn project_folder(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn modified(path: &Path) -> Result<Option<i64>, SessionError> {
    match fs::metadata(path) {
        Ok(meta) => Ok(seconds(meta.modified().map_err(read(path))?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(read(path)(err)),
    }
}

fn seconds(at: SystemTime) -> Option<i64> {
    at.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
}

/// Subagents' transcripts are `.jsonl` files at any depth; background
/// output is every file directly in `tasks`.
fn times(dir: &Path, subagents: bool, out: &mut Vec<i64>) -> Result<(), SessionError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(read(dir)(err)),
    };
    for entry in entries {
        let entry = entry.map_err(read(dir))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(read(&path))?;
        if kind.is_dir() && subagents {
            times(&path, true, out)?;
        } else if kind.is_file()
            && (!subagents || path.extension().is_some_and(|ext| ext == "jsonl"))
        {
            out.extend(modified(&path)?);
        }
    }
    Ok(())
}

/// # Errors
///
/// claude could not run, took too long, or failed, as it does for an id it
/// does not know. Stopping a stopped session succeeds.
pub fn stop(claude: &Path, id: &SessionId) -> Result<(), SessionError> {
    let args = [OsString::from("stop"), OsString::from(id.as_str())];
    run(claude, &args, "stop", STOP_WAIT, |_| {}).map(|_| ())
}

fn read(path: &Path) -> impl Fn(io::Error) -> SessionError + '_ {
    move |source| SessionError::Read {
        path: path.to_path_buf(),
        source,
    }
}

/// Output goes to files, never pipes: `--bg` starts a service that may
/// hold an inherited pipe open long after claude itself exits.
fn run(
    program: &Path,
    args: &[OsString],
    action: &str,
    wait: Duration,
    setup: impl FnOnce(&mut Command),
) -> Result<String, SessionError> {
    let shown = program.display().to_string();
    let ran = |source| SessionError::Run {
        program: shown.clone(),
        source,
    };
    let (stdout, out_file) = Scratch::new()?;
    let (stderr, err_file) = Scratch::new()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(out_file)
        .stderr(err_file);
    setup(&mut command);
    let mut child = command.spawn().map_err(ran)?;
    let deadline = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            outcome => {
                child.kill().ok();
                child.wait().ok();
                return Err(match outcome {
                    Err(source) => ran(source),
                    Ok(_) => SessionError::TimedOut {
                        program: shown,
                        action: action.to_owned(),
                        seconds: wait.as_secs(),
                    },
                });
            }
        }
    };
    let out = stdout.read()?;
    if !status.success() {
        let err = stderr.read()?;
        let said = if err.trim().is_empty() { &out } else { &err };
        return Err(SessionError::Failed {
            program: shown,
            action: action.to_owned(),
            status,
            said: said.trim().to_owned(),
        });
    }
    Ok(out)
}

/// A file in the temporary folder, removed when dropped.
struct Scratch(PathBuf);

static SCRATCH: AtomicU64 = AtomicU64::new(0);

impl Scratch {
    fn new() -> Result<(Self, File), SessionError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "osti-session-{}-{nanos}-{}",
            std::process::id(),
            SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(read(&path))?;
        Ok((Self(path), file))
    }

    fn read(&self) -> Result<String, SessionError> {
        let bytes = fs::read(&self.0).map_err(read(&self.0))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_file(&self.0).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/session")
            .join(name)
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("osti-session-test-{}-{name}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_claude(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("claude");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn command(dir: &Path) -> SessionCommand {
        SessionCommand {
            program: OsString::from("claude"),
            args: ["--bg", "Build it."].map(OsString::from).to_vec(),
            dir: dir.to_path_buf(),
            env: vec![(OsString::from("OSTINATO_RUN"), OsString::from("run-1"))],
            env_remove: vec![OsString::from("HOME")],
        }
    }

    fn id(id: &str) -> SessionId {
        SessionId::parse(id).unwrap()
    }

    #[test]
    fn reads_the_id_from_what_bg_prints() {
        let printed = fs::read_to_string(fixture("bg-started.txt")).unwrap();
        assert_eq!(parse_started(&printed), Some(id("0a1b2c3d")));
        assert_eq!(
            parse_started("backgrounded · 0a1b2c3d\n"),
            Some(id("0a1b2c3d"))
        );
        for printed in [
            "",
            "ok\n",
            "backgrounded · ../etc · x\n",
            "xbackgrounded · ab · c\n",
        ] {
            assert_eq!(parse_started(printed), None, "{printed}");
        }
    }

    #[test]
    fn starts_in_the_folder_with_the_arguments_and_environment() {
        let dir = scratch("start");
        let seen = dir.join("seen");
        let claude = fake_claude(
            &dir,
            &format!(
                "{{ pwd -P; echo \"$OSTINATO_RUN\"; echo \"${{HOME-unset}}\"; printf '%s\\n' \"$@\"; }} > '{}'\ncat '{}'",
                seen.display(),
                fixture("bg-started.txt").display()
            ),
        );
        let started = start(&command(&dir), &claude).unwrap();
        assert_eq!(started, id("0a1b2c3d"));
        let real = fs::canonicalize(&dir).unwrap();
        assert_eq!(
            fs::read_to_string(seen).unwrap(),
            format!("{}\nrun-1\nunset\n--bg\nBuild it.\n", real.display())
        );
    }

    #[test]
    fn a_refused_start_keeps_claudes_message() {
        let dir = scratch("refused");
        let claude = fake_claude(
            &dir,
            &format!(
                "cat '{}' >&2\nexit 1",
                fixture("bg-untrusted.txt").display()
            ),
        );
        let err = start(&command(&dir), &claude).unwrap_err();
        assert!(
            matches!(&err, SessionError::Failed { said, .. } if said.starts_with("Workspace not trusted")),
            "{err}"
        );
        let silent = fake_claude(&dir, "echo started");
        assert!(matches!(
            start(&command(&dir), &silent),
            Err(SessionError::NoId(printed)) if printed == "started"
        ));
    }

    #[test]
    fn a_service_holding_the_output_open_does_not_hold_up_the_start() {
        let dir = scratch("held");
        let claude = fake_claude(
            &dir,
            &format!("cat '{}'\nsleep 5 &", fixture("bg-started.txt").display()),
        );
        let began = Instant::now();
        let started = start_within(&command(&dir), &claude, Duration::from_secs(4));
        assert_eq!(started.unwrap(), id("0a1b2c3d"));
        assert!(began.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_start_that_never_answers_is_stopped_at_the_deadline() {
        let dir = scratch("slow");
        let claude = fake_claude(&dir, "exec sleep 10");
        let began = Instant::now();
        let err = start_within(&command(&dir), &claude, Duration::from_millis(200)).unwrap_err();
        assert!(matches!(err, SessionError::TimedOut { .. }), "{err}");
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn reads_each_listed_state_and_tells_missing_apart() {
        let dir = scratch("list");
        let claude = fake_claude(
            &dir,
            &format!(
                "[ \"$*\" = 'agents --json --all' ] || exit 9\ncat '{}'",
                fixture("agents.json").display()
            ),
        );
        let listed = |short: &str| match state(&claude, &id(short)).unwrap() {
            Listing::Listed(listed) => Some(listed),
            Listing::Missing => None,
        };
        let working = listed("0a1b2c3d").unwrap();
        assert_eq!(working.state, SessionState::Working);
        assert_eq!(
            working.transcript_id,
            "0a1b2c3d-0000-4000-8000-000000000002"
        );
        assert_eq!(working.cwd, PathBuf::from("/work/repo-7"));
        for (short, expected) in [
            ("1b2c3d4e", SessionState::Finished),
            ("2c3d4e5f", SessionState::Finished),
            ("3d4e5f60", SessionState::Failed),
            ("4e5f6071", SessionState::Finished),
        ] {
            assert_eq!(listed(short).map(|l| l.state), Some(expected), "{short}");
        }
        assert_eq!(listed("ffffffff"), None);
        assert_eq!(listed("00000000-0000-4000-8000-000000000001"), None);
    }

    #[test]
    fn waits_no_process_and_unknown_states() {
        let of = |json: &str| {
            state_of(
                serde_json::from_str::<Value>(json)
                    .unwrap()
                    .as_object()
                    .unwrap(),
            )
        };
        for (on, expected) in [
            ("\"permission prompt\"", WaitingOn::Permission),
            ("\"input needed\"", WaitingOn::Input),
            ("\"sandbox request\"", WaitingOn::Sandbox),
            ("\"worker request\"", WaitingOn::Worker),
            ("\"dialog open\"", WaitingOn::Dialog),
            ("\"a new kind\"", WaitingOn::Unknown),
            ("7", WaitingOn::Unknown),
        ] {
            let json = format!(r#"{{"pid":1,"state":"working","waitingFor":{on}}}"#);
            assert_eq!(of(&json), SessionState::Waiting(expected), "{on}");
        }
        assert_eq!(
            of(r#"{"pid":1,"status":"waiting","state":"working"}"#),
            SessionState::Waiting(WaitingOn::Unknown)
        );
        assert_eq!(of(r#"{"state":"working"}"#), SessionState::NoProcess);
        assert_eq!(
            of(r#"{"pid":null,"state":"working"}"#),
            SessionState::NoProcess
        );
        assert_eq!(of(r#"{"state":"blocked"}"#), SessionState::Finished);
        assert_eq!(
            of(r#"{"pid":1,"state":"pondering"}"#),
            SessionState::Unknown
        );
        assert_eq!(of(r#"{"pid":1,"status":"busy"}"#), SessionState::Unknown);
    }

    #[test]
    fn a_list_osti_cannot_read_is_an_error() {
        let dir = scratch("badlist");
        for body in [
            "echo '{}'",
            "echo 'not json'",
            r#"echo '[{"id":"0a1b2c3d","cwd":"/w","state":"done"}]'"#,
            r#"echo '[{"id":"0a1b2c3d","sessionId":"../x","cwd":"/w"}]'"#,
        ] {
            let claude = fake_claude(&dir, body);
            let err = state(&claude, &id("0a1b2c3d")).unwrap_err();
            assert!(matches!(err, SessionError::BadList(_)), "{body}: {err}");
        }
        let claude = fake_claude(&dir, "exit 3");
        assert!(matches!(
            state(&claude, &id("0a1b2c3d")),
            Err(SessionError::Failed { .. })
        ));
    }

    #[test]
    fn stops_a_session_and_reports_one_it_does_not_know() {
        let dir = scratch("stop");
        let claude = fake_claude(
            &dir,
            &format!(
                "[ \"$*\" = 'stop 0a1b2c3d' ] && exec cat '{}'\ncat '{}' >&2\nexit 1",
                fixture("stop.txt").display(),
                fixture("stop-unknown.txt").display()
            ),
        );
        stop(&claude, &id("0a1b2c3d")).unwrap();
        let err = stop(&claude, &id("ffffffff")).unwrap_err();
        assert!(
            matches!(&err, SessionError::Failed { said, .. } if said.starts_with("No session matching")),
            "{err}"
        );
    }

    #[test]
    fn names_the_project_folder_as_claude_code_does() {
        assert_eq!(
            project_folder(Path::new("/Users/a/Dev/Ostinato/.claude/worktrees/x-64i")),
            "-Users-a-Dev-Ostinato--claude-worktrees-x-64i"
        );
    }

    fn touch(path: &Path, at: i64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
        let when = UNIX_EPOCH + Duration::from_secs(u64::try_from(at).unwrap());
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    #[test]
    fn the_latest_write_spans_transcript_subagents_and_background_output() {
        let root = scratch("latest");
        let dirs = ClaudeDirs {
            projects: root.join("projects"),
            temp: root.join("temp"),
        };
        let listed = Listed {
            state: SessionState::Working,
            transcript_id: "s-1".to_owned(),
            cwd: PathBuf::from("/work/repo-7"),
        };
        let latest = || {
            latest_write(&dirs, &listed)
                .unwrap()
                .map(LatestWrite::seconds)
        };
        assert_eq!(latest(), None);

        let project = dirs.projects.join("-work-repo-7");
        let tasks = dirs.temp.join("-work-repo-7/s-1/tasks");
        touch(&project.join("s-1.jsonl"), 1_000);
        touch(&project.join("s-2.jsonl"), 9_000);
        touch(&project.join("s-1/subagents/notes.txt"), 9_000);
        assert_eq!(latest(), Some(1_000));
        touch(&project.join("s-1/subagents/agent-a.jsonl"), 2_000);
        assert_eq!(latest(), Some(2_000));
        touch(&project.join("s-1/subagents/deeper/agent-b.jsonl"), 3_000);
        assert_eq!(latest(), Some(3_000));
        touch(&tasks.join("b1.output"), 4_000);
        assert_eq!(latest(), Some(4_000));
        touch(&dirs.temp.join("-work-repo-7/s-2/tasks/b2.output"), 9_000);
        assert_eq!(latest(), Some(4_000));

        fs::remove_file(project.join("s-1.jsonl")).unwrap();
        assert_eq!(latest(), Some(4_000));
    }
}
