//! `osti guard`, `osti guard install`, `osti guard sandbox-settings` and
//! `osti guard probe`: owned by lane C (guards).
//!
//! Bare `osti guard` is a Claude Code `PreToolUse` hook: it reads the event on
//! standard input and exits 2 to refuse the command, with the reason on
//! standard error. It fails closed: any error refuses. docs/guards.md says
//! what it refuses.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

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
            ready_label,
        }) => {
            for name in default_branches {
                ostinato_guard::check_branch_name(name)
                    .map_err(|err| format!("--default-branch {err}"))?;
            }
            // The agent settings are read first, so an install that was not
            // told who sessions act as writes nothing (docs/guards.md, "The
            // agent's identity").
            let agent = ostinato_guard::Agent::from_env(|var| std::env::var_os(var))?;
            let osti = osti_for_hook(*force)?;
            // The marker is read and its new text built before anything is
            // written, so a marker that cannot be read fails the install
            // with the hook still unwritten.
            let marker = marker_to_write(worktree, default_branches, ready_label.as_deref())?;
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
        Some(GuardAction::SandboxSettings { worktree }) => {
            let mut text = ostinato_guard::sandbox_settings(worktree)?;
            text.push('\n');
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())
                .and_then(|()| out.flush())
                .map_err(|err| format!("could not write the settings: {err}"))?;
            Ok(ExitCode::SUCCESS)
        }
        Some(GuardAction::Probe { worktree }) => probe(worktree),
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
/// hold. Every install marks the worktree: one with no marker of its own
/// gets one, empty when no names are given, so a session there always
/// finds it. `None` when the worktree's own marker is there and there is
/// nothing to add; that marker is kept byte for byte. When the worktree has
/// no marker of its own but a folder above it has one, the new marker
/// starts from that one's `default_branch` lines, and only those: the
/// guard reads only the nearest marker, so a new one that left them out
/// would stop protecting the branches they name. A
/// marker or `.claude` folder that is a link or the wrong kind of thing,
/// one that cannot be checked or read, or a partial file in the way, fails
/// here, before anything is written. The lines are read and added by the
/// guard's own [`ostinato_guard::marker_branches`] and
/// [`ostinato_guard::add_default_branches`], so the two read a marker the
/// same way; the file handling, which never follows a link, stays here.
fn marker_to_write(
    worktree: &Path,
    names: &[String],
    label: Option<&str>,
) -> Result<Option<(PathBuf, Vec<u8>)>, MarkerError> {
    // Walked from its full path, as the guard walks the session's folder,
    // so a relative or roundabout path finds the same folders above.
    let worktree = fs::canonicalize(worktree)
        .map_err(MarkerError::at(worktree, "could not find the worktree"))?;
    let marker = worktree.join(ostinato_guard::MARKER);
    let folder = marker.parent().unwrap_or(&worktree).to_path_buf();
    check_folder(&folder)?;
    let own = read_plain(&marker, "could not read the marker")?;
    let has_own = own.is_some();
    let mut bytes = if let Some(bytes) = own {
        bytes
    } else {
        // Only the branch and ready label lines of the marker above are
        // carried over.
        let mut seeded = Vec::new();
        if let Some(above) = marker_above(&worktree)? {
            let seed = read_plain(&above, "could not read the marker above")?.unwrap_or_default();
            ostinato_guard::add_default_branches(
                &mut seeded,
                &ostinato_guard::marker_branches(&seed),
            )
            .map_err(|_| {
                MarkerError::wrong(
                    &above,
                    "names a default branch a new marker line could not hold",
                )
            })?;
            let bad = |_| MarkerError::wrong(&above, "names a ready label a marker cannot hold");
            for above_label in ostinato_guard::marker_ready_labels(&seed).map_err(bad)? {
                ostinato_guard::add_ready_label(&mut seeded, &above_label).map_err(bad)?;
            }
        }
        seeded
    };
    ostinato_guard::marker_ready_labels(&bytes)
        .map_err(|_| MarkerError::wrong(&marker, "names a ready label a marker cannot hold"))?;
    // The names were checked before anything else; this cannot fail.
    let mut added = ostinato_guard::add_default_branches(&mut bytes, names)
        .map_err(|_| MarkerError::wrong(&marker, "a --default-branch name is not a branch name"))?;
    if let Some(label) = label {
        added |= ostinato_guard::add_ready_label(&mut bytes, label)
            .map_err(|_| MarkerError::wrong(&marker, "names a ready label a marker cannot hold"))?;
    }
    if has_own && !added {
        return Ok(None);
    }
    check_partial(&folder.join(PARTIAL))?;
    Ok(Some((marker, bytes)))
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

/// The nearest marker in a folder above `worktree` (a full path), in the
/// folders the guard's own search walks ([`ostinato_guard::marker_folders`]):
/// folder by folder upwards, stopping at the home folder or any folder
/// above it.
///
/// Deliberately stricter than the guard: where the guard passes over a
/// folder above the worktree that it cannot check, so a locked folder
/// elsewhere on the machine does not refuse every command, this fails,
/// since a marker there might name a branch the new marker must keep
/// protecting, and an install can simply be run again once it is fixed.
fn marker_above(worktree: &Path) -> Result<Option<PathBuf>, MarkerError> {
    let home = ostinato_guard::home_folder();
    for folder in ostinato_guard::marker_folders(worktree, home.as_deref()).skip(1) {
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

/// Names the program `osti guard probe` runs in place of `claude`, read
/// only by a debug build, for the tests.
const PROBE_CLAUDE_VAR: &str = "OSTINATO_PROBE_CLAUDE";

/// Fixes the suffix of the probe's throwaway branch, read only by a debug
/// build, for the tests.
const PROBE_SUFFIX_VAR: &str = "OSTINATO_PROBE_SUFFIX";

/// A suffix for the probe's throwaway branch that no earlier run used: the
/// time in nanoseconds and the process id, in hex.
fn probe_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{nanos:x}-{:x}", std::process::id())
}

/// Overrides how many seconds `osti guard probe` waits for its session.
const PROBE_TIMEOUT_VAR: &str = "OSTINATO_PROBE_TIMEOUT_SECS";

/// How long `osti guard probe` waits for its session by default.
const PROBE_TIMEOUT: Duration = Duration::from_secs(180);

/// How long the probe waits for the session's output to close once the
/// session has exited.
const PROBE_GRACE: Duration = Duration::from_secs(5);

/// How often the probe checks whether its session has ended.
const PROBE_POLL: Duration = Duration::from_millis(50);

/// Runs `osti guard probe`: starts a short session in `worktree` with the
/// value `osti guard sandbox-settings` prints, and passes only when that
/// session holds no GitHub token and cannot reach GitHub's API, then
/// [`as_agent`] shows the agent can push. Any doubt fails.
fn probe(worktree: &Path) -> CmdResult {
    let identity = match ostinato_guard::Agent::from_env(|var| std::env::var_os(var))? {
        ostinato_guard::Agent::Account(identity) => identity,
        ostinato_guard::Agent::None => {
            return Err(format!(
                "the probe checks that the agent account can push, and {}=none says \
                 this project has none",
                ostinato_guard::AGENT_VAR
            )
            .into());
        }
    };
    let timeout = match std::env::var(PROBE_TIMEOUT_VAR) {
        Ok(text) => Duration::from_secs(
            text.trim()
                .parse()
                .map_err(|_| format!("{PROBE_TIMEOUT_VAR} {text:?} is not a whole number"))?,
        ),
        Err(std::env::VarError::NotPresent) => PROBE_TIMEOUT,
        Err(err) => return Err(format!("{PROBE_TIMEOUT_VAR}: {err}").into()),
    };
    let program = if cfg!(debug_assertions) {
        std::env::var_os(PROBE_CLAUDE_VAR)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "claude".into())
    } else {
        "claude".into()
    };
    let project = ostinato_project::load(&ostinato_project::CheckOptions::default())
        .map_err(|why| format!("probe failed: {why}"))?;
    let repo = project.settings.project;
    let fixed = if cfg!(debug_assertions) {
        std::env::var(PROBE_SUFFIX_VAR)
            .ok()
            .filter(|v| !v.is_empty())
    } else {
        None
    };
    let suffix = fixed.unwrap_or_else(probe_suffix);
    let target = ostinato_guard::probe_push_target(&repo, &suffix)
        .map_err(|why| format!("probe failed: {why}"))?;
    let home = ostinato_guard::home_folder()
        .ok_or("probe failed: HOME is not set, so the session env files cannot be checked")?;
    let stale = ostinato_guard::tokens_in_session_envs(&home.join(".claude/session-env"));
    if !stale.is_empty() {
        let names: Vec<String> = stale.iter().map(|f| f.display().to_string()).collect();
        return Err(format!(
            "probe failed: these env files from earlier sessions hold a GitHub token any \
             session could read: {}. Delete each once its session has ended",
            names.join(", ")
        )
        .into());
    }
    let settings = ostinato_guard::sandbox_settings(worktree)?;
    let prompt = ostinato_guard::probe_prompt();
    let stream = run_session(&program, worktree, &prompt, &settings, timeout)?;
    ostinato_guard::probe_check(&stream).map_err(|why| format!("probe failed: {why}"))?;
    let login = as_agent(&identity, worktree, &repo, &target)
        .map_err(|why| format!("probe failed: {why}"))?;
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "osti guard probe: a sandboxed session in {} holds no GitHub token and cannot \
         reach GitHub's API, and GitHub would take a push to {repo} from osti as {login}",
        worktree.display()
    )
    .and_then(|()| out.flush())
    .map_err(|err| format!("could not write the result: {err}"))?;
    Ok(ExitCode::SUCCESS)
}

/// osti's own calls as the agent, outside every session, with the token
/// from the agent's Keychain item and the gh and git first on `PATH`, as
/// `osti loop` makes them: gh must answer as the agent account, and GitHub
/// must take a dry-run push of the worktree's `HEAD` to the probe's
/// throwaway branch `target` of `repo`. Returns the login.
fn as_agent(
    identity: &ostinato_guard::Identity,
    worktree: &Path,
    repo: &str,
    (url, branch): &(String, String),
) -> Result<String, String> {
    use ostinato_github::Runner;
    let path = std::env::var_os("PATH");
    let pin = |name: &str| {
        ostinato_github::Pinned::find(name, path.as_deref())
            .map_err(|err| format!("{name}, which osti runs as the agent: {err}"))
    };
    let (gh, git) = (pin("gh")?, pin("git")?);
    let home = ostinato_guard::home_folder().ok_or("HOME is not set")?;
    let workdir = ostinato_guard::agent_workdir(&home)?;
    let agent = ostinato_loop::finish::agent_gh(
        identity.security(),
        identity.keychain(),
        Duration::from_secs(30),
        (&gh, &workdir),
    )
    .map_err(|err| format!("could not act as the agent: {err}"))?;
    let asked = agent
        .run(&["api", "user", "--jq", ".login"], "")
        .map_err(|err| format!("could not run gh as the agent: {err}"))?;
    if let Some(status) = &asked.failure {
        return Err(format!(
            "gh api user failed as the agent ({status}): {}",
            asked.stderr.trim()
        ));
    }
    let login = ostinato_guard::probe_login_check(&asked.stdout, identity.account())?;
    let read = |args: &[&str]| -> Result<String, String> {
        let out = super::loop_::git_untrusted(worktree, args)
            .map_err(|err| format!("could not run git: {err}"))?;
        if !out.status.success() {
            return Err(format!(
                "git {} failed in {}: {}",
                args.join(" "),
                worktree.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let sha = read(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    let common = read(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let objects = Path::new(&common).join("objects");
    let ran = agent
        .dry_run_push(&git, &objects, url, (&sha, branch))
        .map_err(|err| format!("could not run the dry-run push: {err}"))?;
    ostinato_guard::probe_push_check(
        repo,
        branch,
        (ran.failure.as_deref(), &ran.stdout, &ran.stderr),
    )?;
    Ok(login)
}

/// Runs the probe session on `prompt` with `settings` as its `--settings`
/// value, the way a loop passes it, and returns what it printed. It runs
/// in a process group of its own, so stopping it stops whatever it started.
fn run_session(
    program: &std::ffi::OsStr,
    worktree: &Path,
    prompt: &str,
    settings: &str,
    timeout: Duration,
) -> Result<String, String> {
    let name = Path::new(program).display().to_string();
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| format!("{PROBE_TIMEOUT_VAR} is too large to wait for"))?;
    let mut command = Command::new(program);
    command.env_remove("GH_TOKEN");
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_none_or(ostinato_guard::is_token_name) {
            command.env_remove(name);
        }
    }
    let mut child = command
        .args([
            "-p",
            prompt,
            "--setting-sources",
            "project,local",
            "--settings",
            settings,
            "--strict-mcp-config",
            "--permission-mode",
            "auto",
            "--model",
            "haiku",
            "--output-format",
            "stream-json",
            "--verbose",
        ])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|err| match err.kind() {
            ErrorKind::NotFound => format!("probe failed: {name} was not found"),
            _ => format!("probe failed: could not start {name}: {err}"),
        })?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(PROBE_POLL),
            Ok(None) => {
                stop(&mut child);
                return Err(format!(
                    "probe failed: {name} did not finish within {} seconds, so it was stopped",
                    timeout.as_secs()
                ));
            }
            Err(err) => {
                stop(&mut child);
                return Err(format!("probe failed: could not wait for {name}: {err}"));
            }
        }
    };
    if !status.success() {
        let err = stderr.recv_timeout(PROBE_GRACE).unwrap_or_default();
        return Err(format!(
            "probe failed: {name} exited with {status}: {}",
            String::from_utf8_lossy(&err).trim()
        ));
    }
    let Ok(out) = stdout.recv_timeout(PROBE_GRACE) else {
        // The leader is reaped, but its output is still held open, so
        // something it started is alive in its group, and a group id is not
        // given to a new process while the group has a member.
        kill_group(child.id());
        return Err(format!(
            "probe failed: {name} exited but its output was still open after {} seconds, \
             so what it left running was stopped",
            PROBE_GRACE.as_secs()
        ));
    };
    String::from_utf8(out)
        .map_err(|_| format!("probe failed: {name} printed text that is not UTF-8"))
}

/// Reads all of `pipe` on a thread of its own and sends it when the pipe
/// closes, so a full pipe never stops the session and a waiter can give up.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = send.send(bytes);
        });
    }
    receive
}

/// Kills the session's process group while its leader is still unreaped,
/// so the group id cannot yet belong to anyone else, then the leader
/// itself, and reaps it. Run only before the leader has been reaped.
fn stop(child: &mut std::process::Child) {
    kill_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// Sends SIGKILL to every process in the process group `group`.
fn kill_group(group: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
