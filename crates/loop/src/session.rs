//! Starting, reading, watching and stopping one Claude Code background
//! session through the `claude` program. The formats were captured from
//! Claude Code 2.1.332; fixtures/session holds hand-written copies.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::start::SessionCommand;
use crate::watch::{LatestWrite, SessionState, WaitingOn};

const POLL: Duration = Duration::from_millis(20);
const FOLDER_LIMIT: usize = 200;
const UNTRUSTED: &str = "Workspace not trusted";

#[derive(Debug, Clone, Copy)]
struct Waits {
    start: Duration,
    list: Duration,
    stop: Duration,
}

const WAITS: Waits = Waits {
    start: Duration::from_secs(120),
    list: Duration::from_secs(30),
    stop: Duration::from_secs(30),
};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("could not run {program}: {source}")]
    Run { program: String, source: io::Error },
    #[error("{program} {action} gave no answer within {seconds} seconds, so osti killed it")]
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
    #[error("Claude Code does not trust {}, so no session started: {said}", dir.display())]
    Untrusted { dir: PathBuf, said: String },
    #[error("{}", abandoned(cause, stopped, problems))]
    Abandoned {
        cause: Box<SessionError>,
        stopped: Vec<SessionId>,
        problems: Vec<String>,
    },
    #[error("claude --bg printed no session id; it printed: {0}")]
    NoId(String),
    #[error("claude agents --json did not print a list osti can read: {0}")]
    BadList(String),
    #[error("claude agents lists session {} in {}, not in {}", id.as_str(), listed.display(), worktree.display())]
    Elsewhere {
        id: SessionId,
        listed: PathBuf,
        worktree: PathBuf,
    },
    #[error("claude agents lists {count} sessions {} in {}, so osti cannot tell which is this one", id.as_str(), worktree.display())]
    Ambiguous {
        id: SessionId,
        worktree: PathBuf,
        count: usize,
    },
    #[error("{} cannot start a session: {why}", path.display())]
    NotProgram { path: PathBuf, why: &'static str },
    #[error("{} is not UTF-8, so osti cannot name its Claude Code folder", .0.display())]
    NotUtf8(PathBuf),
    #[error("could not read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("HOME is not set, so osti cannot find Claude Code's folders")]
    NoHome,
}

fn abandoned(cause: &SessionError, stopped: &[SessionId], problems: &[String]) -> String {
    let mut said = format!("the session did not start ({cause}); ");
    if stopped.is_empty() {
        said.push_str("osti found no live session in its folder to stop");
    } else {
        let ids: Vec<&str> = stopped.iter().map(SessionId::as_str).collect();
        let _ = write!(said, "osti stopped {} in its folder", ids.join(", "));
    }
    for problem in problems {
        let _ = write!(said, "; {problem}");
    }
    said
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionId(String);

impl SessionId {
    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        is_short_id(id).then(|| Self(id.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_hex(part: &str, len: usize) -> bool {
    part.len() == len
        && part
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_short_id(id: &str) -> bool {
    is_hex(id, 8)
}

fn is_uuid(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(part, len)| is_hex(part, len))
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
    pub transcript_id: String,
    pub cwd: PathBuf,
    /// What Claude Code says the session waits for, in its own words.
    pub waiting_for: Option<String>,
    /// The `state` and `status` Claude Code reported, as it wrote them.
    pub reported: String,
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
    /// `/tmp/claude-<uid>`, the uid this process runs as.
    ///
    /// # Errors
    ///
    /// HOME is not set, or osti cannot create a file to learn its uid.
    pub fn for_user() -> Result<Self, SessionError> {
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or(SessionError::NoHome)?;
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| home.join(".claude"), PathBuf::from);
        let uid = own_uid()?;
        Ok(Self {
            projects: config.join("projects"),
            temp: PathBuf::from(format!("/tmp/claude-{uid}")),
        })
    }
}

fn own_uid() -> Result<u32, SessionError> {
    let (scratch, file) = Scratch::new()?;
    Ok(file.metadata().map_err(read(&scratch.0))?.uid())
}

/// Runs the claude program at `claude`, an absolute path to the program
/// itself rather than a script in front of it, with the command's
/// arguments, folder and environment, and reads the id it prints.
///
/// # Errors
///
/// `claude` is not an absolute path to a program; the folder is not
/// trusted ([`SessionError::Untrusted`]); or claude could not run, took
/// too long, failed or printed no id, in which case osti stops every live
/// session in the folder and says so ([`SessionError::Abandoned`]).
pub fn start(command: &SessionCommand, claude: &Path) -> Result<SessionId, SessionError> {
    check_program(claude)?;
    start_within(command, claude, WAITS)
}

/// Whether `claude` could start a session: an absolute path to a program,
/// not a script in front of one.
///
/// # Errors
///
/// [`SessionError::NotProgram`], or [`SessionError::Read`] when the file
/// cannot be read.
pub fn check_program(claude: &Path) -> Result<(), SessionError> {
    let refuse = |why| SessionError::NotProgram {
        path: claude.to_path_buf(),
        why,
    };
    if !claude.is_absolute() {
        return Err(refuse("it is not an absolute path"));
    }
    let mut first = Vec::with_capacity(2);
    File::open(claude)
        .and_then(|file| file.take(2).read_to_end(&mut first))
        .map_err(read(claude))?;
    if first == b"#!" {
        return Err(refuse("it is a script, not the claude program"));
    }
    Ok(())
}

fn start_within(
    command: &SessionCommand,
    claude: &Path,
    waits: Waits,
) -> Result<SessionId, SessionError> {
    let started = run(claude, &command.args, "--bg", waits.start, |child| {
        child.current_dir(&command.dir);
        for name in &command.env_remove {
            child.env_remove(name);
        }
        for (name, value) in &command.env {
            child.env(name, value);
        }
    })
    .and_then(|out| parse_started(&out).ok_or_else(|| SessionError::NoId(out.trim().to_owned())));
    match started {
        Err(SessionError::Failed { said, .. }) if said.contains(UNTRUSTED) => {
            Err(SessionError::Untrusted {
                dir: command.dir.clone(),
                said,
            })
        }
        Err(cause) => Err(abandon(claude, &command.dir, cause, waits)),
        Ok(id) => Ok(id),
    }
}

fn abandon(claude: &Path, dir: &Path, cause: SessionError, waits: Waits) -> SessionError {
    let mut stopped = Vec::new();
    let mut problems = Vec::new();
    match list(claude, waits.list) {
        Err(err) => problems.push(format!("osti could not list sessions to stop: {err}")),
        Ok(entries) => {
            for entry in entries.iter().filter(|entry| live_in(entry, dir)) {
                let Some(id) = entry
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(SessionId::parse)
                else {
                    problems
                        .push("a live session in its folder has no id osti can stop".to_owned());
                    continue;
                };
                match stop_within(claude, &id, waits.stop) {
                    Ok(()) => stopped.push(id),
                    Err(err) => problems.push(format!("could not stop {}: {err}", id.as_str())),
                }
            }
        }
    }
    SessionError::Abandoned {
        cause: Box::new(cause),
        stopped,
        problems,
    }
}

fn live_in(entry: &Map<String, Value>, dir: &Path) -> bool {
    entry.get("kind").and_then(Value::as_str) == Some("background")
        && entry.get("pid").is_some_and(|pid| !pid.is_null())
        && entry
            .get("cwd")
            .and_then(Value::as_str)
            .is_some_and(|cwd| same_folder(Path::new(cwd), dir))
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    real(a) == real(b)
}

fn parse_started(stdout: &str) -> Option<SessionId> {
    stdout.lines().find_map(|line| {
        let mut parts = line.strip_prefix("backgrounded")?.split('·');
        if !parts.next()?.trim().is_empty() {
            return None;
        }
        SessionId::parse(parts.next()?.trim())
    })
}

fn list(claude: &Path, wait: Duration) -> Result<Vec<Map<String, Value>>, SessionError> {
    let args = ["agents", "--json", "--all"].map(OsString::from);
    let out = run(claude, &args, "agents --json --all", wait, |_| {})?;
    let list: Vec<Value> = serde_json::from_str(&out).map_err(|_| bad_list(&out))?;
    Ok(list
        .into_iter()
        .filter_map(|entry| match entry {
            Value::Object(entry) => Some(entry),
            _ => None,
        })
        .collect())
}

fn bad_list(out: &str) -> SessionError {
    SessionError::BadList(out.trim().chars().take(200).collect())
}

/// The session `id` started in `worktree`, as `claude agents --json --all`
/// lists it.
///
/// # Errors
///
/// claude could not run, took too long, failed, or printed no list; the
/// id is listed in another folder, more than once in this one, or with a
/// full id that does not fit it.
pub fn state(claude: &Path, id: &SessionId, worktree: &Path) -> Result<Listing, SessionError> {
    let entries = list(claude, WAITS.list)?;
    let same_id: Vec<&Map<String, Value>> = entries
        .iter()
        .filter(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()))
        .collect();
    let cwd_of = |entry: &Map<String, Value>| {
        entry
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or_else(|| bad_list(&Value::Object(entry.clone()).to_string()))
    };
    let mut here = Vec::new();
    let mut elsewhere = None;
    for entry in same_id {
        let cwd = cwd_of(entry)?;
        if same_folder(&cwd, worktree) {
            here.push((entry, cwd));
        } else {
            elsewhere.get_or_insert(cwd);
        }
    }
    let (entry, cwd) = match here.as_slice() {
        [] => {
            return match elsewhere {
                None => Ok(Listing::Missing),
                Some(listed) => Err(SessionError::Elsewhere {
                    id: id.clone(),
                    listed,
                    worktree: worktree.to_path_buf(),
                }),
            };
        }
        [one] => one,
        more => {
            return Err(SessionError::Ambiguous {
                id: id.clone(),
                worktree: worktree.to_path_buf(),
                count: more.len(),
            });
        }
    };
    let transcript_id = entry
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|full| is_uuid(full) && full.starts_with(id.as_str()))
        .ok_or_else(|| bad_list(&Value::Object((*entry).clone()).to_string()))?;
    Ok(Listing::Listed(Listed {
        state: state_of(entry),
        transcript_id: transcript_id.to_owned(),
        cwd: cwd.clone(),
        waiting_for: entry
            .get("waitingFor")
            .and_then(Value::as_str)
            .map(str::to_owned),
        reported: reported(entry),
    }))
}

fn reported(entry: &Map<String, Value>) -> String {
    let field = |key| {
        entry
            .get(key)
            .map_or_else(|| "none".to_owned(), Value::to_string)
    };
    format!("state {}, status {}", field("state"), field("status"))
}

// The waitingFor strings are those Claude Code 2.1.332 sets; a permission prompt was captured as state blocked.
// Claude Code 2.1.333 also marks a session blocked, with no waitingFor, when its turn ended on a message it judged to need the owner (seen in ~/.claude/jobs/*/state.json, #142).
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
        Some("done" | "stopped") => SessionState::Finished,
        Some("blocked") if turn_ended(entry, has_pid) => SessionState::Finished,
        Some("failed") => SessionState::Failed,
        _ => SessionState::Unknown,
    }
}

fn turn_ended(entry: &Map<String, Value>, has_pid: bool) -> bool {
    match entry.get("status").and_then(Value::as_str) {
        Some("idle") => true,
        None => !has_pid,
        Some(_) => false,
    }
}

/// The latest write to the session's transcript, its subagents'
/// transcripts and its background tasks' output; `None` before any.
///
/// # Errors
///
/// The folder is not UTF-8, or a file or folder exists but cannot be read.
pub fn latest_write(
    dirs: &ClaudeDirs,
    listed: &Listed,
) -> Result<Option<LatestWrite>, SessionError> {
    let folder = project_folder(&listed.cwd)?;
    let project = dirs.projects.join(&folder);
    let id = &listed.transcript_id;
    let transcript = modified(&project.join(format!("{id}.jsonl")))?;
    let mut subagents = Vec::new();
    subagent_times(&project.join(id).join("subagents"), &mut subagents)?;
    let mut background = Vec::new();
    task_times(
        &dirs.temp.join(&folder).join(id).join("tasks"),
        &mut background,
    )?;
    Ok(LatestWrite::across(transcript, &subagents, &background))
}

/// The text of the last assistant message in the transcript of session
/// `transcript_id`, run in `cwd`; `None` when there is no such file or
/// no assistant text in it.
#[must_use]
pub fn last_said(dirs: &ClaudeDirs, cwd: &Path, transcript_id: &str) -> Option<String> {
    transcript_lines(dirs, cwd, transcript_id)?
        .iter()
        .rev()
        .filter(|line| line.get("type").and_then(Value::as_str) == Some("assistant"))
        .find_map(assistant_text)
}

/// The text of the transcript's very last assistant entry that is not a
/// subagent's, for a verdict: `None` when that entry has no text, so an
/// earlier message is never read as the session's last word.
#[must_use]
pub fn final_said(dirs: &ClaudeDirs, cwd: &Path, transcript_id: &str) -> Option<String> {
    let lines = transcript_lines(dirs, cwd, transcript_id)?;
    let last = lines.iter().rev().find(|line| {
        line.get("type").and_then(Value::as_str) == Some("assistant")
            && line.get("isSidechain").and_then(Value::as_bool) != Some(true)
    })?;
    assistant_text(last)
}

/// Claude's usage limit stopped the session; `resets_at` is in seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimit {
    pub resets_at: Option<i64>,
}

/// Whether Claude's usage limit stopped session `transcript_id`, run in
/// `cwd`: its very last assistant entry that is not a subagent's is the
/// usage limit's API error, so a limit retried past does not count.
#[must_use]
pub fn usage_limit(dirs: &ClaudeDirs, cwd: &Path, transcript_id: &str) -> Option<UsageLimit> {
    usage_limit_in(&transcript_lines(dirs, cwd, transcript_id)?)
}

// Seen on Claude Code 2.1.325 to 2.1.333; the message text varies by limit, so it is not read.
fn usage_limit_in(lines: &[Value]) -> Option<UsageLimit> {
    let last = lines.iter().rev().find(|line| {
        line.get("type").and_then(Value::as_str) == Some("assistant")
            && line.get("isSidechain").and_then(Value::as_bool) != Some(true)
    })?;
    let text = |key: &str| last.get(key).and_then(Value::as_str);
    let limited = match text("apiError") {
        Some(error) => error == "usage_limit_reached",
        None => {
            text("error") == Some("rate_limit")
                && last.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true)
        }
    };
    limited.then(|| UsageLimit {
        resets_at: last
            .pointer("/apiErrorParams/rate_limit_info/resetsAt")
            .and_then(Value::as_i64),
    })
}

/// Each JSON line of session `transcript_id`'s transcript, run in `cwd`;
/// `None` when there is no such file.
fn transcript_lines(dirs: &ClaudeDirs, cwd: &Path, transcript_id: &str) -> Option<Vec<Value>> {
    let folder = project_folder(cwd).ok()?;
    let path = dirs
        .projects
        .join(folder)
        .join(format!("{transcript_id}.jsonl"));
    let bytes = fs::read(path).ok()?;
    Some(
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect(),
    )
}

fn assistant_text(line: &Value) -> Option<String> {
    let content = line.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => return None,
    };
    Some(text).filter(|text| !text.trim().is_empty())
}

// Claude Code 2.1.332 replaces each UTF-16 unit that is not an ASCII letter or digit, and past 200 adds a hash.
fn project_folder(cwd: &Path) -> Result<String, SessionError> {
    let text = cwd
        .to_str()
        .ok_or_else(|| SessionError::NotUtf8(cwd.to_path_buf()))?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let name: String = units
        .iter()
        .map(|&unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
            _ => '-',
        })
        .collect();
    if name.len() <= FOLDER_LIMIT {
        return Ok(name);
    }
    let kept: String = name.chars().take(FOLDER_LIMIT).collect();
    Ok(format!(
        "{kept}-{}",
        base36(folder_hash(&units).unsigned_abs())
    ))
}

fn folder_hash(units: &[u16]) -> i32 {
    units.iter().fold(0_i32, |hash, &unit| {
        hash.wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(unit))
    })
}

fn base36(mut value: u32) -> String {
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        let digit = usize::try_from(value % 36).unwrap_or(0);
        out.push(char::from(digits.get(digit).copied().unwrap_or(b'0')));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    out.iter().rev().collect()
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

fn entries(dir: &Path) -> Result<Vec<PathBuf>, SessionError> {
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()).map_err(read(dir)))
            .collect(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(read(dir)(err)),
    }
}

fn subagent_times(dir: &Path, out: &mut Vec<i64>) -> Result<(), SessionError> {
    for path in entries(dir)? {
        let kind = fs::symlink_metadata(&path)
            .map_err(read(&path))?
            .file_type();
        if kind.is_dir() {
            subagent_times(&path, out)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            out.extend(modified(&path)?);
        }
    }
    Ok(())
}

fn task_times(dir: &Path, out: &mut Vec<i64>) -> Result<(), SessionError> {
    for path in entries(dir)? {
        if path.extension().is_none_or(|ext| ext != "output") {
            continue;
        }
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                out.extend(seconds(meta.modified().map_err(read(&path))?));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(read(&path)(err)),
        }
    }
    Ok(())
}

/// # Errors
///
/// claude could not run, took too long, or failed, as it does for an id it
/// does not know. Stopping a stopped session succeeds.
pub fn stop(claude: &Path, id: &SessionId) -> Result<(), SessionError> {
    stop_within(claude, id, WAITS.stop)
}

fn stop_within(claude: &Path, id: &SessionId, wait: Duration) -> Result<(), SessionError> {
    let args = [OsString::from("stop"), OsString::from(id.as_str())];
    run(claude, &args, "stop", wait, |_| {}).map(|_| ())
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

    const QUICK: Waits = Waits {
        start: Duration::from_secs(4),
        list: Duration::from_secs(4),
        stop: Duration::from_secs(4),
    };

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
        fake_named(dir, "claude", body)
    }

    // Another test's fork can hold this file's write handle until it execs, so the first run may meet ETXTBSY.
    fn fake_named(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$1\" = osti-probe ] && exit 0\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..100 {
            match Command::new(&path).arg("osti-probe").status() {
                Err(err) if err.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                ran => {
                    assert!(ran.unwrap().success());
                    return path;
                }
            }
        }
        panic!("{} stayed busy", path.display());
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
    fn a_short_id_is_eight_lowercase_hex_and_a_full_id_a_uuid() {
        assert!(SessionId::parse("0a1b2c3d").is_some());
        for bad in [
            "",
            "0a1b2c3",
            "0a1b2c3d4",
            "0A1B2C3D",
            "0a1b2c3g",
            "0a1b-c3d",
            "../etc/x",
        ] {
            assert_eq!(SessionId::parse(bad), None, "{bad}");
        }
        assert!(is_uuid("0a1b2c3d-0000-4000-8000-000000000002"));
        for bad in [
            "0a1b2c3d",
            "0a1b2c3d-0000-4000-8000-00000000000",
            "0a1b2c3d-0000-4000-8000-0000000000020",
            "0A1B2C3D-0000-4000-8000-000000000002",
            "0a1b2c3d-0000-4000-8000-000000000002-0",
            "0a1b2c3d_0000-4000-8000-000000000002",
        ] {
            assert!(!is_uuid(bad), "{bad}");
        }
    }

    #[test]
    fn reads_the_id_from_any_line_bg_prints() {
        let printed = fs::read_to_string(fixture("bg-started.txt")).unwrap();
        assert_eq!(parse_started(&printed), Some(id("0a1b2c3d")));
        let printed = fs::read_to_string(fixture("bg-started-unnamed.txt")).unwrap();
        assert_eq!(parse_started(&printed), Some(id("0a1b2c3d")));
        for printed in [
            "",
            "ok\n",
            "backgrounded · ../etc · x\n",
            "xbackgrounded · 0a1b2c3d · c\n",
            "note\nbackgrounded · 0A1B2C3D\n",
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
        let started = start_within(&command(&dir), &claude, QUICK).unwrap();
        assert_eq!(started, id("0a1b2c3d"));
        let real = fs::canonicalize(&dir).unwrap();
        assert_eq!(
            fs::read_to_string(seen).unwrap(),
            format!("{}\nrun-1\nunset\n--bg\nBuild it.\n", real.display())
        );
    }

    #[test]
    fn start_takes_only_an_absolute_path_to_a_program() {
        let dir = scratch("program");
        let script = fake_claude(&dir, "exit 0");
        let err = start(&command(&dir), &script).unwrap_err();
        assert!(
            matches!(&err, SessionError::NotProgram { why, .. } if why.contains("script")),
            "{err}"
        );
        let err = start(&command(&dir), Path::new("claude")).unwrap_err();
        assert!(
            matches!(&err, SessionError::NotProgram { why, .. } if why.contains("absolute")),
            "{err}"
        );
        check_program(Path::new("/bin/sh")).unwrap();
    }

    #[test]
    fn an_untrusted_folder_is_its_own_error_and_stops_nothing() {
        let dir = scratch("untrusted");
        let asked = dir.join("asked");
        let claude = fake_claude(
            &dir,
            &format!(
                "echo \"$1\" >> '{}'\ncat '{}' >&2\nexit 1",
                asked.display(),
                fixture("bg-untrusted.txt").display()
            ),
        );
        let err = start_within(&command(&dir), &claude, QUICK).unwrap_err();
        assert!(
            matches!(&err, SessionError::Untrusted { said, .. } if said.starts_with("Workspace not trusted")),
            "{err}"
        );
        assert_eq!(fs::read_to_string(asked).unwrap(), "--bg\n");
    }

    fn abandoning_claude(dir: &Path, on_start: &str) -> (PathBuf, PathBuf) {
        let stops = dir.join("stops");
        let listing = dir.join("listing.json");
        let here = dir.display();
        fs::write(
            &listing,
            format!(
                r#"[
  {{"pid": 1, "id": "0a1b2c3d", "cwd": "{here}", "kind": "background", "sessionId": "0a1b2c3d-0000-4000-8000-000000000002", "state": "working"}},
  {{"id": "1b2c3d4e", "cwd": "{here}", "kind": "background", "sessionId": "1b2c3d4e-0000-4000-8000-000000000003", "state": "done"}},
  {{"pid": 2, "id": "2c3d4e5f", "cwd": "/work/elsewhere", "kind": "background", "sessionId": "2c3d4e5f-0000-4000-8000-000000000004", "state": "working"}},
  {{"pid": 3, "cwd": "{here}", "kind": "interactive", "sessionId": "00000000-0000-4000-8000-000000000001"}}
]"#
            ),
        )
        .unwrap();
        let claude = fake_claude(
            dir,
            &format!(
                "case \"$1\" in\n  agents) cat '{}' ;;\n  stop) echo \"$2\" >> '{}'; echo \"stopped $2\" ;;\n  *) {on_start} ;;\nesac",
                listing.display(),
                stops.display()
            ),
        );
        (claude, stops)
    }

    #[test]
    fn a_start_that_never_answers_stops_the_live_sessions_in_its_folder() {
        let dir = scratch("slow");
        let (claude, stops) = abandoning_claude(&dir, "exec sleep 10");
        let waits = Waits {
            start: Duration::from_millis(200),
            ..QUICK
        };
        let began = Instant::now();
        let err = start_within(&command(&dir), &claude, waits).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(5));
        let SessionError::Abandoned {
            cause,
            stopped,
            problems,
        } = &err
        else {
            panic!("{err}");
        };
        assert!(matches!(**cause, SessionError::TimedOut { .. }), "{cause}");
        assert_eq!(stopped, &[id("0a1b2c3d")]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(fs::read_to_string(stops).unwrap(), "0a1b2c3d\n");
        let said = err.to_string();
        assert!(
            said.contains("killed it") && said.contains("osti stopped 0a1b2c3d"),
            "{said}"
        );
    }

    #[test]
    fn a_start_that_prints_no_id_stops_the_live_sessions_in_its_folder() {
        let dir = scratch("noid");
        let (claude, stops) = abandoning_claude(&dir, "echo started");
        let err = start_within(&command(&dir), &claude, QUICK).unwrap_err();
        assert!(
            matches!(&err, SessionError::Abandoned { cause, stopped, .. }
                if matches!(**cause, SessionError::NoId(ref printed) if printed == "started")
                    && stopped == &[id("0a1b2c3d")]),
            "{err}"
        );
        assert_eq!(fs::read_to_string(stops).unwrap(), "0a1b2c3d\n");
    }

    #[test]
    fn a_failed_cleanup_keeps_the_cause_and_says_so() {
        let dir = scratch("nolist");
        let claude = fake_claude(&dir, "[ \"$1\" = agents ] && exit 4\necho started");
        let err = start_within(&command(&dir), &claude, QUICK).unwrap_err();
        assert!(
            matches!(&err, SessionError::Abandoned { cause, stopped, problems }
                if matches!(**cause, SessionError::NoId(_)) && stopped.is_empty() && problems.len() == 1),
            "{err}"
        );
        assert!(err.to_string().contains("could not list"), "{err}");
    }

    #[test]
    fn a_service_holding_the_output_open_does_not_hold_up_the_start() {
        let dir = scratch("held");
        let claude = fake_claude(
            &dir,
            &format!("cat '{}'\nsleep 5 &", fixture("bg-started.txt").display()),
        );
        let began = Instant::now();
        let started = start_within(&command(&dir), &claude, QUICK);
        assert_eq!(started.unwrap(), id("0a1b2c3d"));
        assert!(began.elapsed() < Duration::from_secs(3));
    }

    fn listing_claude(dir: &Path, json: &str) -> PathBuf {
        let listing = dir.join("listing.json");
        fs::write(&listing, json).unwrap();
        fake_claude(
            dir,
            &format!(
                "[ \"$*\" = 'agents --json --all' ] || exit 9\ncat '{}'",
                listing.display()
            ),
        )
    }

    #[test]
    fn reads_each_listed_state_and_tells_missing_apart() {
        let dir = scratch("list");
        let claude = listing_claude(&dir, &fs::read_to_string(fixture("agents.json")).unwrap());
        let listed = |short: &str, folder: &str| match state(&claude, &id(short), Path::new(folder))
            .unwrap()
        {
            Listing::Listed(listed) => Some(listed),
            Listing::Missing => None,
        };
        let working = listed("0a1b2c3d", "/work/repo-7").unwrap();
        assert_eq!(working.state, SessionState::Working);
        assert_eq!(
            working.transcript_id,
            "0a1b2c3d-0000-4000-8000-000000000002"
        );
        assert_eq!(working.cwd, PathBuf::from("/work/repo-7"));
        for (short, folder, expected) in [
            ("1b2c3d4e", "/work/repo-8", SessionState::Finished),
            ("2c3d4e5f", "/work/repo-9", SessionState::Finished),
            ("3d4e5f60", "/work/repo-10", SessionState::Failed),
            ("4e5f6071", "/work/repo-11", SessionState::Finished),
            (
                "5f607182",
                "/work/repo-12",
                SessionState::Waiting(WaitingOn::Permission),
            ),
            ("607182a3", "/work/repo-13", SessionState::Finished),
            ("7182a3b4", "/work/repo-14", SessionState::Unknown),
        ] {
            assert_eq!(
                listed(short, folder).map(|l| l.state),
                Some(expected),
                "{short}"
            );
        }
        assert_eq!(listed("ffffffff", "/work/repo-7"), None);
        assert_eq!(
            listed("7182a3b4", "/work/repo-14").unwrap().reported,
            r#"state "pondering", status "busy""#
        );
        assert_eq!(
            listed("2c3d4e5f", "/work/repo-9").unwrap().reported,
            r#"state "done", status none"#
        );
    }

    #[test]
    fn a_session_listed_in_another_folder_or_twice_is_an_error() {
        let dir = scratch("where");
        let claude = listing_claude(&dir, &fs::read_to_string(fixture("agents.json")).unwrap());
        let err = state(&claude, &id("0a1b2c3d"), Path::new("/work/repo-8")).unwrap_err();
        assert!(matches!(err, SessionError::Elsewhere { .. }), "{err}");

        let here = dir.display();
        let twice = format!(
            r#"[
  {{"id": "0a1b2c3d", "cwd": "{here}", "sessionId": "0a1b2c3d-0000-4000-8000-000000000002", "state": "done"}},
  {{"id": "0a1b2c3d", "cwd": "/work/elsewhere", "sessionId": "0a1b2c3d-0000-4000-8000-000000000009", "state": "done"}},
  {{"pid": 1, "id": "0a1b2c3d", "cwd": "{here}/", "sessionId": "0a1b2c3d-0000-4000-8000-000000000003", "state": "working"}}
]"#
        );
        let claude = listing_claude(&dir, &twice);
        let err = state(&claude, &id("0a1b2c3d"), &dir).unwrap_err();
        assert!(
            matches!(err, SessionError::Ambiguous { count: 2, .. }),
            "{err}"
        );
    }

    #[test]
    fn the_worktree_is_matched_through_links() {
        let dir = scratch("linked");
        let real = dir.join("real");
        fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
        let claude = listing_claude(
            &dir,
            &format!(
                r#"[{{"pid": 1, "id": "0a1b2c3d", "cwd": "{}", "sessionId": "0a1b2c3d-0000-4000-8000-000000000002", "state": "working"}}]"#,
                real.display()
            ),
        );
        let found = state(&claude, &id("0a1b2c3d"), &dir.join("link")).unwrap();
        assert!(matches!(
            found,
            Listing::Listed(Listed {
                state: SessionState::Working,
                ..
            })
        ));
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
            let json =
                format!(r#"{{"pid":1,"status":"waiting","state":"blocked","waitingFor":{on}}}"#);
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
            of(r#"{"pid":1,"status":"idle","state":"blocked"}"#),
            SessionState::Finished
        );
        assert_eq!(of(r#"{"pid":1,"state":"blocked"}"#), SessionState::Unknown);
        assert_eq!(
            of(r#"{"status":"busy","state":"blocked"}"#),
            SessionState::Unknown
        );
        assert_eq!(
            of(r#"{"pid":1,"status":"busy","state":"blocked"}"#),
            SessionState::Unknown
        );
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
            r#"echo '[{"id":"0a1b2c3d","sessionId":"1b2c3d4e-0000-4000-8000-000000000002","cwd":"/w"}]'"#,
            r#"echo '[{"id":"0a1b2c3d","sessionId":"0a1b2c3d-0000-4000-8000-000000000002"}]'"#,
        ] {
            let claude = fake_claude(&dir, body);
            let err = state(&claude, &id("0a1b2c3d"), Path::new("/w")).unwrap_err();
            assert!(matches!(err, SessionError::BadList(_)), "{body}: {err}");
        }
        let claude = fake_claude(&dir, "exit 3");
        assert!(matches!(
            state(&claude, &id("0a1b2c3d"), Path::new("/w")),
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
        let folder = |path: &str| project_folder(Path::new(path)).unwrap();
        assert_eq!(
            folder("/Users/a/Dev/Ostinato/.claude/worktrees/x-64i"),
            "-Users-a-Dev-Ostinato--claude-worktrees-x-64i"
        );
        assert_eq!(folder("/work/my repo.v2/café"), "-work-my-repo-v2-caf-");
        assert_eq!(folder("/work/emoji-🎹-x"), "-work-emoji----x");
        let long = format!("/work/{}", "a".repeat(300));
        assert_eq!(folder(&long), format!("-work-{}-292i0f", "a".repeat(194)));
        let wide = format!("/work/{}", "é".repeat(250));
        assert_eq!(folder(&wide), format!("-work-{}fo3mfj", "-".repeat(195)));
        assert_eq!(base36(0), "0");
        assert_eq!(folder_hash(&[]), 0);
        assert_eq!(i32::MIN.unsigned_abs(), 2_147_483_648);
    }

    #[test]
    fn a_folder_that_is_not_utf8_is_an_error() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/work/\xff"));
        assert!(matches!(
            project_folder(path),
            Err(SessionError::NotUtf8(_))
        ));
    }

    #[test]
    fn the_uid_is_the_one_this_process_runs_as() {
        let printed = Command::new("id").arg("-u").output().unwrap();
        let expected: u32 = String::from_utf8(printed.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(own_uid().unwrap(), expected);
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
            waiting_for: None,
            reported: String::new(),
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

    #[test]
    fn task_output_follows_links_to_files_and_counts_only_output_files() {
        let root = scratch("tasks");
        let dirs = ClaudeDirs {
            projects: root.join("projects"),
            temp: root.join("temp"),
        };
        let listed = Listed {
            state: SessionState::Working,
            transcript_id: "s-1".to_owned(),
            cwd: PathBuf::from("/work/repo-7"),
            waiting_for: None,
            reported: String::new(),
        };
        let latest = || {
            latest_write(&dirs, &listed)
                .unwrap()
                .map(LatestWrite::seconds)
        };
        let tasks = dirs.temp.join("-work-repo-7/s-1/tasks");
        fs::create_dir_all(&tasks).unwrap();
        touch(&root.join("elsewhere/log"), 5_000);
        touch(&tasks.join("b1.log"), 9_000);
        fs::create_dir_all(root.join("elsewhere/folder")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere/folder"), tasks.join("b2.output")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), tasks.join("b3.output")).unwrap();
        assert_eq!(latest(), None);
        std::os::unix::fs::symlink(root.join("elsewhere/log"), tasks.join("b4.output")).unwrap();
        assert_eq!(latest(), Some(5_000));
    }

    #[test]
    fn the_last_assistant_text_is_read_from_the_transcript() {
        let root = scratch("last-said");
        let dirs = ClaudeDirs {
            projects: root.join("projects"),
            temp: root.join("temp"),
        };
        let cwd = Path::new("/work/repo-7");
        let said = || last_said(&dirs, cwd, "s-1");
        assert_eq!(said(), None);

        let project = dirs.projects.join("-work-repo-7");
        fs::create_dir_all(&project).unwrap();
        let path = project.join("s-1.jsonl");
        fs::write(
            &path,
            concat!(
                r#"{"type":"user","message":{"role":"user","content":"Build it."}}"#,
                "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(said(), None);

        fs::write(
            &path,
            concat!(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"First."}]}}"#,
                "\n",
                "not json\n",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"The hook refused."},{"type":"tool_use","name":"Bash"},{"type":"text","text":"So I stopped."}]}}"#,
                "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"  "}]}}"#,
                "\n",
                r#"{"type":"user","message":{"role":"user","content":"ok"}}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(
            said().as_deref(),
            Some("The hook refused.\n\nSo I stopped.")
        );
        assert_eq!(last_said(&dirs, cwd, "s-2"), None);

        let mut bytes = b"{\"type\":\"user\",\"message\":{\"content\":\"\xff\xfe\"}}\n".to_vec();
        bytes.extend_from_slice(
            br#"{"type":"assistant","message":{"content":[{"type":"text","text":"Still read."}]}}"#,
        );
        fs::write(&path, bytes).unwrap();
        assert_eq!(said().as_deref(), Some("Still read."));
    }

    #[test]
    fn a_verdict_is_read_from_the_very_last_main_assistant_entry_only() {
        let root = scratch("final-said");
        let dirs = ClaudeDirs {
            projects: root.join("projects"),
            temp: root.join("temp"),
        };
        let cwd = Path::new("/work/repo-7");
        let project = dirs.projects.join("-work-repo-7");
        fs::create_dir_all(&project).unwrap();
        let path = project.join("s-1.jsonl");
        let said = |lines: &[&str]| {
            fs::write(&path, lines.join("\n")).unwrap();
            final_said(&dirs, cwd, "s-1")
        };
        let text = |words: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{words}"}}]}}}}"#
            )
        };
        let pass = text("Pass: it works.");
        let tool =
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#;
        let side = r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"No findings."}]}}"#;
        let user = r#"{"type":"user","message":{"content":"ok"}}"#;
        assert_eq!(said(&[&pass, user]).as_deref(), Some("Pass: it works."));
        assert_eq!(said(&[&pass, side]).as_deref(), Some("Pass: it works."));
        assert_eq!(said(&[&pass, tool]), None);
        assert_eq!(said(&[&pass, &text("  ")]), None);
        assert_eq!(said(&[side]), None);
        fs::write(&path, [pass.as_str(), tool].join("\n")).unwrap();
        assert_eq!(
            last_said(&dirs, cwd, "s-1").as_deref(),
            Some("Pass: it works.")
        );
    }

    fn fixture_lines(name: &str) -> Vec<Value> {
        let text = fs::read_to_string(fixture(name)).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn the_usage_limit_is_read_from_the_last_main_assistant_entry() {
        let limit = |at| Some(UsageLimit { resets_at: at });
        let five = fixture_lines("usage-limit-five-hour.jsonl");
        assert_eq!(usage_limit_in(&five), limit(Some(1_800_003_600)));
        let weekly = fixture_lines("usage-limit-weekly.jsonl");
        assert_eq!(usage_limit_in(&weekly), limit(Some(1_800_400_000)));
        let ended = fixture_lines("ended-no-note.jsonl");
        assert_eq!(usage_limit_in(&ended), None);

        let hit = five.last().unwrap().clone();
        let mut retried = five.clone();
        retried.push(ended.last().unwrap().clone());
        assert_eq!(usage_limit_in(&retried), None);
        let mut side = hit.clone();
        side["isSidechain"] = Value::Bool(true);
        assert_eq!(usage_limit_in(&[ended[1].clone(), side]), None);
        let mut then_side = five.clone();
        then_side.push(ended[1].clone());
        then_side.last_mut().unwrap()["isSidechain"] = Value::Bool(true);
        assert_eq!(usage_limit_in(&then_side), limit(Some(1_800_003_600)));

        for other in [
            "connection_failed",
            "computer_slept",
            "authentication_failed",
            "server_error",
        ] {
            let mut line = hit.clone();
            line["apiError"] = Value::from(other);
            assert_eq!(usage_limit_in(&[line]), None, "{other}");
        }
        let mut bare = hit.clone();
        bare.as_object_mut().unwrap().remove("apiError");
        bare.as_object_mut().unwrap().remove("apiErrorParams");
        assert_eq!(usage_limit_in(&[bare.clone()]), limit(None));
        bare["isApiErrorMessage"] = Value::Bool(false);
        assert_eq!(usage_limit_in(&[bare]), None);
    }

    #[test]
    fn the_usage_limit_is_read_where_the_session_ran() {
        let root = scratch("usage-limit");
        let dirs = ClaudeDirs {
            projects: root.join("projects"),
            temp: root.join("temp"),
        };
        let cwd = Path::new("/work/repo-7");
        assert_eq!(usage_limit(&dirs, cwd, "s-1"), None);
        let project = dirs.projects.join("-work-repo-7");
        fs::create_dir_all(&project).unwrap();
        fs::copy(
            fixture("usage-limit-weekly.jsonl"),
            project.join("s-1.jsonl"),
        )
        .unwrap();
        assert_eq!(
            usage_limit(&dirs, cwd, "s-1"),
            Some(UsageLimit {
                resets_at: Some(1_800_400_000)
            })
        );
    }
}
