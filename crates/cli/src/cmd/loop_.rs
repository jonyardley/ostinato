//! `osti loop` and `osti loop stop`: owned by lanes 3a and 3b, in Rust.
//! docs/loop.md is the design. `osti loop --issue N` prepares one issue's
//! guarded builder session with `ostinato_loop::start`, refusing at the
//! first step that fails; starting the session is part 2 of #64. Bare
//! `osti loop` and `osti loop stop` are not built yet.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use ostinato_loop::start::{
    AgentEnv, BriefInput, SandboxValue, Worktree, WorktreeError, agent_env, builder_brief,
    builder_command, clear_handover, sandbox_value,
};
use ostinato_project::CheckOptions;

use super::CmdResult;
use crate::{LoopAction, LoopArgs};

/// Name the programs run in place of gh and osti, read only by a debug
/// build, for the tests.
const GH_VAR: &str = "OSTINATO_LOOP_GH";
const OSTI_VAR: &str = "OSTINATO_LOOP_OSTI";

/// The step part 2 of #64 builds: every step before it has run.
#[derive(Debug)]
pub struct SessionNotBuilt;

impl fmt::Display for SessionNotBuilt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("starting the session is not built yet (#64, part 2)")
    }
}

impl Error for SessionNotBuilt {}

/// Runs `osti loop`.
pub fn run(args: &LoopArgs) -> CmdResult {
    match (&args.action, args.issue) {
        (Some(LoopAction::Stop), _) => Err("osti loop stop is not built yet".into()),
        (None, Some(issue)) => start(issue),
        (None, None) => Err("osti loop is not built yet".into()),
    }
}

/// Prepares issue `issue`'s session, in the order docs/loop.md gives.
fn start(issue: u64) -> CmdResult {
    let gh = program(GH_VAR, || Ok("gh".into()))?;
    let osti = program(OSTI_VAR, || Ok(std::env::current_exe()?.into_os_string()))?;

    let top = checked(
        git_in(Path::new("."), &["rev-parse", "--show-toplevel"]),
        "git rev-parse",
    )?;
    let checkout = PathBuf::from(top);
    checked(
        git_in(&checkout, &["fetch", "--quiet", "origin"]),
        "git fetch origin",
    )?;
    let project = ostinato_project::load(&CheckOptions::default())?;
    let settings = &project.settings;

    let users = format!("users/{}", settings.agent);
    let id = answer(&gh, &["api", &users, "--jq", ".id"], "the agent's id")?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("GitHub gave {id:?} as the id of {}", settings.agent).into());
    }
    let email = format!("{id}+{}@users.noreply.github.com", settings.agent);
    let env = agent_env(settings, &email);

    let repo = [
        "repo",
        "view",
        &settings.project,
        "--json",
        "defaultBranchRef",
        "--jq",
        ".defaultBranchRef.name",
    ];
    let branch = answer(&gh, &repo, "the default branch")?;
    let worktree = Worktree::for_issue(&checkout, &settings.project, issue);
    worktree
        .make(OsStr::new("git"), &format!("origin/{branch}"))
        .map_err(|err| match err {
            WorktreeError::FolderExists(_) | WorktreeError::BranchExists(_) => format!(
                "{err}, left by an earlier attempt at #{issue}; remove the worktree {} and the \
                 branch {} before trying again",
                worktree.path.display(),
                worktree.branch
            ),
            other => format!("could not make the worktree for #{issue}: {other}"),
        })?;
    let sandbox = guard(&osti, &env, &worktree.path, &settings.labels.ready)?;

    let number = issue.to_string();
    let view = [
        "issue",
        "view",
        &number,
        "--repo",
        &settings.project,
        "--json",
        "body",
        "--jq",
        ".body",
    ];
    let plan = answer(&gh, &view, "the issue's plan text")?;
    let brief = builder_brief(&BriefInput {
        issue,
        plan: &plan,
        project_brief: &project.brief,
        checks: &settings.commands.checks,
    });
    let since = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let run = format!("r-{since}");
    let command = builder_command(&sandbox, &brief, &worktree.path, &run);
    eprintln!(
        "osti loop: #{issue} is ready to start: {} in {}, run {run}, with a brief of {} characters",
        command.program.to_string_lossy(),
        command.dir.display(),
        brief.chars().count()
    );
    Err(SessionNotBuilt.into())
}

/// Installs the guard in `worktree`, clears a stale hand-over note, probes
/// the sandbox and returns the checked `--settings` value.
fn guard(
    osti: &OsStr,
    env: &AgentEnv,
    worktree: &Path,
    ready: &str,
) -> Result<SandboxValue, Box<dyn Error>> {
    let path = worktree.as_os_str();
    let install = guarded(osti, env)
        .args(["guard", "install", "--worktree"])
        .arg(path)
        .args(["--ready-label", ready])
        .output();
    checked(install, "osti guard install")?;
    clear_handover(worktree)?;
    let probe = guarded(osti, env)
        .args(["guard", "probe", "--worktree"])
        .arg(path)
        .output();
    checked(probe, "osti guard probe")?;
    let printed = guarded(osti, env)
        .args(["guard", "sandbox-settings", "--worktree"])
        .arg(path)
        .output()
        .map_err(|err| format!("could not run osti guard sandbox-settings: {err}"))?;
    Ok(sandbox_value(printed.status, &printed.stdout)?)
}

/// `default`, or in a debug build the program `var` names.
fn program(
    var: &str,
    default: impl FnOnce() -> std::io::Result<OsString>,
) -> std::io::Result<OsString> {
    match std::env::var_os(var).filter(|v| cfg!(debug_assertions) && !v.is_empty()) {
        Some(found) => Ok(found),
        None => default(),
    }
}

/// `osti` with the agent's environment, from which `osti guard` reads who
/// the session acts as.
fn guarded(osti: &OsStr, env: &AgentEnv) -> Command {
    let mut command = Command::new(osti);
    command.stdin(Stdio::null());
    for name in &env.remove {
        command.env_remove(name);
    }
    command.envs(env.set.iter().map(|(name, value)| (name, value)));
    command
}

/// git in `dir` with every `GIT_` variable cleared, as
/// crates/loop/src/start/worktree.rs runs it.
fn git_in(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command.output()
}

/// What gh printed for `args`, trimmed, refusing a failure or nothing.
fn answer(gh: &OsStr, args: &[&str], what: &str) -> Result<String, String> {
    let output = Command::new(gh).args(args).stdin(Stdio::null()).output();
    let text = checked(output, "gh").map_err(|why| format!("could not read {what}: {why}"))?;
    if text.is_empty() {
        return Err(format!("GitHub gave nothing for {what}"));
    }
    Ok(text)
}

/// The trimmed standard output of a child that succeeded, or why not.
fn checked(output: std::io::Result<Output>, what: &str) -> Result<String, String> {
    let output = output.map_err(|err| format!("could not run {what}: {err}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{what} failed ({}): {}",
            output.status,
            said.trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| format!("{what} printed something that is not UTF-8 text"))
}
