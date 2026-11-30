//! The tools run as CI and Claude Code run them, checking the real exit
//! codes: the ready hook on its own, the hook as .claude/settings.json
//! runs it (the copy `just install-hooks` puts in the home folder), the
//! install itself, and `pr-body` on a CI event.
//!
//! Helpers return a `Result` and the tests use `?`, as CLAUDE.md asks.

use std::error::Error;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use ostinato_repo_tools::ready::HOOK_VERSION;

type TestResult = Result<(), Box<dyn Error>>;

const TOOL: &str = env!("CARGO_BIN_EXE_ostinato-repo-tools");
const PREFIX: &str = "ostinato-repo-tools ready-hook";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A fresh folder for one test, emptied first.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("repo-tools-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Runs `command` with `stdin`, git's and gh's variables cleared and git's
/// global and system config ignored, so a run from inside a git hook, or
/// under a global `core.hooksPath`, reads the temp repos, not this one.
fn feed(command: &mut Command, stdin: &str) -> Result<Output, Box<dyn Error>> {
    feed_with_gh_repo(command, stdin, None)
}

/// [`feed`], with `GH_REPO` set to `gh_repo` when one is given.
fn feed_with_gh_repo(
    command: &mut Command,
    stdin: &str,
    gh_repo: Option<&str>,
) -> Result<Output, Box<dyn Error>> {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GH_REPO");
    if let Some(gh_repo) = gh_repo {
        command.env("GH_REPO", gh_repo);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let written = child
        .stdin
        .take()
        .ok_or("no standard input")?
        .write_all(stdin.as_bytes());
    // The tool may exit before reading its input (a bad subcommand, say),
    // closing the pipe; its exit code is what the tests check, so that is
    // not an error.
    match written {
        Err(err) if err.kind() != ErrorKind::BrokenPipe => return Err(err.into()),
        _ => {}
    }
    Ok(child.wait_with_output()?)
}

fn hook(stdin: &str) -> Result<Output, Box<dyn Error>> {
    feed(Command::new(TOOL).arg("ready-hook"), stdin)
}

fn bash(command: &str, cwd: &Path) -> String {
    serde_json::json!({
        "tool_name": "Bash",
        "tool_input": {"command": command},
        "cwd": cwd.to_string_lossy(),
    })
    .to_string()
}

#[test]
fn unreadable_input_exits_2() -> TestResult {
    for stdin in [
        "{}",
        "[]",
        "",
        "not json",
        "null",
        r#"{"tool_name": "Bash"}"#,
    ] {
        let out = hook(stdin)?;
        assert_eq!(out.status.code(), Some(2), "{stdin:?}");
        assert!(String::from_utf8(out.stderr)?.contains(PREFIX), "{stdin:?}");
    }
    Ok(())
}

#[test]
fn plain_commands_exit_0() -> TestResult {
    assert_eq!(
        hook(&bash("cargo test", Path::new("/tmp")))?.status.code(),
        Some(0)
    );
    assert_eq!(hook(r#"{"tool_name": "Edit"}"#)?.status.code(), Some(0));
    Ok(())
}

#[test]
fn a_bad_subcommand_for_the_hook_still_refuses() -> TestResult {
    let out = feed(Command::new(TOOL).arg("ready-hok"), "{}")?;
    assert_eq!(out.status.code(), Some(2));
    Ok(())
}

/// A git repo in `dir`, with `url` as origin when given.
fn repo(dir: &Path, url: Option<&str>) -> Result<PathBuf, Box<dyn Error>> {
    let path = dir.join("r");
    std::fs::create_dir_all(&path)?;
    let init = feed(Command::new("git").arg("init").arg("-q").arg(&path), "")?;
    if !init.status.success() {
        return Err("git init failed".into());
    }
    if let Some(url) = url {
        let add = feed(
            Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["remote", "add", "origin", url]),
            "",
        )?;
        if !add.status.success() {
            return Err("git remote add failed".into());
        }
    }
    Ok(path)
}

#[test]
fn remotes_are_read_from_real_repos() -> TestResult {
    let dir = scratch("remotes")?;
    let intrada = repo(
        &dir.join("a"),
        Some("git@github.com:jonyardley/intrada.git"),
    )?;
    // Another repo's pull request: no description is fetched, so it passes.
    let out = hook(&bash("gh pr ready 5", &intrada))?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // No remote, or no repo at all: the hook cannot tell, so it refuses.
    let bare = repo(&dir.join("b"), None)?;
    assert_eq!(hook(&bash("gh pr ready 5", &bare))?.status.code(), Some(2));
    let missing = dir.join("missing");
    assert_eq!(
        hook(&bash("gh pr ready 5", &missing))?.status.code(),
        Some(2)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs the hook on `stdin` with `bin` first on the path and `GH_REPO`
/// set to `gh_repo` when one is given.
fn hook_with(stdin: &str, bin: &Path, gh_repo: Option<&str>) -> Result<Output, Box<dyn Error>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![bin.to_path_buf()];
    dirs.extend(std::env::split_paths(&path));
    let mut command = Command::new(TOOL);
    command
        .arg("ready-hook")
        .env("PATH", std::env::join_paths(dirs)?);
    feed_with_gh_repo(&mut command, stdin, gh_repo)
}

#[test]
fn gh_repo_in_the_hooks_environment_is_read() -> TestResult {
    let dir = scratch("gh-repo")?;
    let intrada = repo(
        &dir.join("a"),
        Some("git@github.com:jonyardley/intrada.git"),
    )?;
    // A stand in gh that hands over a description with no Review section.
    let bin = dir.join("bin");
    script(
        &bin.join("gh"),
        "printf '## Look at\\n\\nThe help text.\\n'",
    )?;
    let event = bash("gh pr ready 5", &intrada);
    // In Intrada's folder with no GH_REPO, the call is not Ostinato's.
    assert_eq!(hook_with(&event, &bin, None)?.status.code(), Some(0));
    // GH_REPO naming Ostinato makes it Ostinato's, so the description is
    // read, and refused for its empty Review section.
    let out = hook_with(&event, &bin, Some("jonyardley/ostinato"))?;
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr)?;
    assert!(stderr.contains("## Review"), "{stderr}");
    // GH_REPO naming another repo leaves the folder to decide.
    assert_eq!(
        hook_with(&event, &bin, Some("jonyardley/intrada"))?
            .status
            .code(),
        Some(0)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The hook command .claude/settings.json gives Claude Code, checking it
/// also asks Claude Code to refuse when the hook fails or times out, and
/// that it runs for Monitor as well as Bash, since both run shell commands.
fn settings_command() -> Result<String, Box<dyn Error>> {
    let text = std::fs::read_to_string(workspace().join(".claude/settings.json"))?;
    let settings: serde_json::Value = serde_json::from_str(&text)?;
    if settings
        .pointer("/hooks/PreToolUse/0/matcher")
        .and_then(serde_json::Value::as_str)
        != Some("Bash|Monitor")
    {
        return Err("the hook's matcher is not Bash|Monitor".into());
    }
    let entry = settings
        .pointer("/hooks/PreToolUse/0/hooks/0")
        .ok_or("no PreToolUse hook in .claude/settings.json")?;
    if entry.get("onFailure").and_then(serde_json::Value::as_str) != Some("block") {
        return Err("the hook does not set onFailure to block".into());
    }
    Ok(entry
        .get("command")
        .and_then(serde_json::Value::as_str)
        .ok_or("the hook has no command")?
        .to_owned())
}

/// Writes an executable shell script.
fn script(path: &Path, body: &str) -> TestResult {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Where `just install-hooks` puts the tool under a home folder.
fn installed(home: &Path) -> PathBuf {
    home.join(".local/share/ostinato/bin/ostinato-repo-tools")
}

/// Runs the settings command as Claude Code does, with `sh -c`, from an
/// empty project folder, with `home` as the home folder.
fn run_settings(home: Option<&Path>, stdin: &str) -> Result<Output, Box<dyn Error>> {
    let project = scratch("settings-project")?;
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(settings_command()?)
        .current_dir(&project)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CLAUDE_PROJECT_DIR", &project);
    if let Some(home) = home {
        command.env("HOME", home);
    }
    feed(&mut command, stdin)
}

const EDIT: &str = r#"{"tool_name": "Edit"}"#;

#[test]
fn the_settings_hook_runs_only_the_installed_tool() -> TestResult {
    let command = settings_command()?;
    for worktree in ["CLAUDE_PROJECT_DIR", "cargo", "scripts/", "target/"] {
        assert!(!command.contains(worktree), "{worktree} in: {command}");
    }
    let expected: u32 = command
        .split("ready-hook --version ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or("no ready-hook --version in the settings")?
        .parse()?;
    assert!(
        (1..=HOOK_VERSION).contains(&expected),
        "the settings expect version {expected}, the tool is {HOOK_VERSION}"
    );
    let home = scratch("settings-ok")?;
    let tool = installed(&home);
    std::fs::create_dir_all(tool.parent().ok_or("no parent")?)?;
    std::fs::copy(TOOL, &tool)?;
    assert_eq!(run_settings(Some(&home), EDIT)?.status.code(), Some(0));
    let out = run_settings(Some(&home), "{}")?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains(PREFIX));
    std::fs::remove_dir_all(&home)?;
    Ok(())
}

#[test]
fn the_settings_hook_fails_closed() -> TestResult {
    // No home folder at all, and one with nothing installed.
    assert_eq!(run_settings(None, EDIT)?.status.code(), Some(2));
    let home = scratch("settings-closed")?;
    let out = run_settings(Some(&home), EDIT)?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("just install-hooks"));
    // A tool that fails in any way but exit 0 refuses.
    for body in [
        "exit 1",
        "exit 101",
        "exit 3",
        "kill -9 $$",
        "kill -SEGV $$",
    ] {
        script(&installed(&home), body)?;
        let out = run_settings(Some(&home), EDIT)?;
        assert_eq!(out.status.code(), Some(2), "{body}");
    }
    // A tool that is there but cannot run.
    std::fs::write(installed(&home), "not a program")?;
    assert_eq!(run_settings(Some(&home), EDIT)?.status.code(), Some(2));
    std::fs::remove_dir_all(&home)?;
    Ok(())
}

fn hook_expecting(version: &str) -> Result<Output, Box<dyn Error>> {
    feed(
        Command::new(TOOL).args(["ready-hook", "--version", version]),
        EDIT,
    )
}

fn refuses_as_too_old(version: &str) -> TestResult {
    let out = hook_expecting(version)?;
    assert_eq!(out.status.code(), Some(2), "{version}");
    let stderr = String::from_utf8(out.stderr)?;
    assert!(
        stderr.contains(PREFIX) && stderr.contains("just install-hooks"),
        "{stderr}"
    );
    assert!(!stderr.contains('"'), "{stderr}");
    Ok(())
}

#[test]
fn settings_expecting_the_installed_version_pass() -> TestResult {
    assert_eq!(
        hook_expecting(&HOOK_VERSION.to_string())?.status.code(),
        Some(0)
    );
    Ok(())
}

#[test]
fn settings_expecting_an_older_version_pass() -> TestResult {
    for version in [0, HOOK_VERSION.saturating_sub(1)] {
        assert_eq!(
            hook_expecting(&version.to_string())?.status.code(),
            Some(0),
            "{version}"
        );
    }
    Ok(())
}

#[test]
fn settings_expecting_a_newer_version_refuse() -> TestResult {
    refuses_as_too_old(&(HOOK_VERSION + 1).to_string())?;
    let out = hook_expecting(&(HOOK_VERSION + 1).to_string())?;
    let stderr = String::from_utf8(out.stderr)?;
    let named = format!("expect version {}, ", HOOK_VERSION + 1);
    assert!(stderr.contains(&named), "{named} missing: {stderr}");
    for version in ["x", "", "-1"] {
        refuses_as_too_old(version)?;
    }
    Ok(())
}

/// Runs git in `dir` with `args`, failing when git does.
fn git(dir: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    let out = feed(
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir),
        "",
    )?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed: {out:?}").into());
    }
    Ok(out)
}

/// A clone on main of a fresh origin, both holding the real pre-commit
/// hook in one commit, as the main checkout would.
fn main_clone(dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let origin = dir.join("origin.git");
    let root = dir.join("r");
    git(dir, &["init", "-q", "--bare", "-b", "main", "origin.git"])?;
    git(dir, &["init", "-q", "-b", "main", "r"])?;
    std::fs::create_dir_all(root.join("scripts/hooks"))?;
    std::fs::copy(
        workspace().join("scripts/hooks/pre-commit"),
        root.join("scripts/hooks/pre-commit"),
    )?;
    std::fs::copy(workspace().join(".gitignore"), root.join(".gitignore"))?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-q", "-m", "hooks"])?;
    git(
        &root,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    )?;
    git(&root, &["push", "-q", "-u", "origin", "main"])?;
    Ok(root)
}

/// Runs scripts/install-hooks.sh in `root`, with `home` as the home folder
/// and a stand in cargo whose body is `cargo`.
fn install_in(root: &Path, home: &Path, cargo: &str) -> Result<Output, Box<dyn Error>> {
    let bin = home.join("stand-in-bin");
    script(&bin.join("cargo"), cargo)?;
    let git = feed(Command::new("which").arg("git"), "")?;
    let git = String::from_utf8(git.stdout)?;
    let git_dir = Path::new(git.trim()).parent().ok_or("no git")?;
    let mut command = Command::new("sh");
    command
        .arg(workspace().join("scripts/install-hooks.sh"))
        .current_dir(root)
        .env_clear()
        .env("HOME", home)
        .env(
            "PATH",
            format!("{}:{}:/usr/bin:/bin", bin.display(), git_dir.display()),
        );
    // Without TMPDIR, mktemp and git on macOS fall back to the system temp folder, which a loop session's sandbox refuses (#113's first run).
    if let Some(temp) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", temp);
    }
    feed(&mut command, "")
}

/// [`install_in`], in a fresh clean clone of main.
fn install(home: &Path, cargo: &str) -> Result<(Output, PathBuf), Box<dyn Error>> {
    let root = main_clone(home.parent().ok_or("no parent")?)?;
    Ok((install_in(&root, home, cargo)?, root))
}

/// The stand in cargo writes a tool where `cargo install --root` would.
const CARGO_OK: &str = r#"echo "$@" > "$HOME/cargo-args"
while [ $# -gt 0 ]; do [ "$1" = --root ] && root=$2; shift; done
mkdir -p "$root/bin" && printf '#!/bin/sh\nexit 0\n' > "$root/bin/ostinato-repo-tools" && chmod 755 "$root/bin/ostinato-repo-tools""#;

fn hooks_path(root: &Path) -> Result<String, Box<dyn Error>> {
    let out = feed(
        Command::new("git")
            .args(["config", "--get", "core.hooksPath"])
            .current_dir(root),
        "",
    )?;
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

#[test]
fn install_hooks_puts_both_hooks_outside_the_checkout() -> TestResult {
    let dir = scratch("install-ok")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (out, root) = install(&home, CARGO_OK)?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let given = std::fs::read_to_string(home.join("cargo-args"))?;
    for flag in [
        "install",
        "--locked",
        "--path crates/repo-tools",
        "--force",
        "--target-dir ",
    ] {
        assert!(given.contains(flag), "{flag} missing from: {given}");
    }
    let target = given
        .split("--target-dir ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or("no --target-dir")?;
    assert!(!Path::new(target).starts_with(&root), "{target}");
    assert!(!Path::new(target).exists(), "{target} left behind");
    assert!(installed(&home).is_file());
    let hooks = home.join(".local/share/ostinato/hooks");
    let pre_commit = hooks.join("pre-commit");
    assert_eq!(
        std::fs::read(&pre_commit)?,
        std::fs::read(workspace().join("scripts/hooks/pre-commit"))?
    );
    assert_ne!(
        std::fs::metadata(&pre_commit)?.permissions().mode() & 0o111,
        0
    );
    assert_eq!(hooks_path(&root)?, hooks.to_string_lossy());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_hooks_builds_where_a_sandboxed_session_cannot_write() -> TestResult {
    let dir = scratch("install-stage")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (out, _) = install(&home, CARGO_OK)?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let given = std::fs::read_to_string(home.join("cargo-args"))?;
    let share = home.join(".local/share/ostinato");
    for flag in ["--target-dir ", "--root "] {
        let path = given
            .split(flag)
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .ok_or(format!("no {flag}in: {given}"))?;
        assert!(Path::new(path).starts_with(&share), "{flag}{path}");
    }
    let mut left: Vec<String> = std::fs::read_dir(&share)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    left.sort();
    assert_eq!(left, ["bin", "hooks"]);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_failed_install_leaves_git_alone() -> TestResult {
    let dir = scratch("install-failed")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (out, root) = install(&home, "echo broken >&2; exit 101")?;
    nothing_installed(&out, &root, &home, "cargo could not build")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Checks a failed install said nothing was installed and left git and
/// both hooks alone.
fn nothing_installed(out: &Output, root: &Path, home: &Path, why: &str) -> TestResult {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8(out.stderr.clone())?;
    assert!(
        stderr.contains(why) && stderr.contains("Nothing was installed"),
        "{why} missing: {stderr}"
    );
    assert_eq!(hooks_path(root)?, "");
    assert!(!installed(home).exists());
    let hooks = home.join(".local/share/ostinato/hooks");
    for name in ["pre-commit", "pre-commit.new"] {
        assert!(!hooks.join(name).exists(), "{name}");
    }
    Ok(())
}

#[test]
fn a_build_that_leaves_no_tool_installs_nothing() -> TestResult {
    let dir = scratch("install-no-tool")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (out, root) = install(&home, "exit 0")?;
    nothing_installed(&out, &root, &home, "left no tool")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_hooks_ignores_agent_worktrees_in_the_checkout() -> TestResult {
    let dir = scratch("install-nested")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let root = main_clone(&dir)?;
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            ".claude/worktrees/lane",
        ],
    )?;
    let out = install_in(&root, &home, CARGO_OK)?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(installed(&home).is_file());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_hooks_refuses_a_linked_worktree() -> TestResult {
    let dir = scratch("install-linked")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let root = main_clone(&dir)?;
    git(&root, &["switch", "-q", "--detach"])?;
    let linked = dir.join("linked");
    git(
        &root,
        &["worktree", "add", "-q", &linked.to_string_lossy(), "main"],
    )?;
    let out = install_in(&linked, &home, CARGO_OK)?;
    refused(&out, &root, &home, "run it from the main checkout")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Checks the install refused in `root`, naming `why`, and left git and
/// the home folder alone.
fn refused(out: &Output, root: &Path, home: &Path, why: &str) -> TestResult {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8(out.stderr.clone())?;
    assert!(
        stderr.contains(why) && stderr.contains("Nothing was installed"),
        "{why} missing: {stderr}"
    );
    assert_eq!(hooks_path(root)?, "");
    assert!(!home.join("cargo-args").exists());
    assert!(!home.join(".local/share/ostinato").exists());
    Ok(())
}

#[test]
fn install_hooks_refuses_a_branch_other_than_main() -> TestResult {
    let dir = scratch("install-branch")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let root = main_clone(&dir)?;
    git(&root, &["switch", "-q", "-c", "lane"])?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "on lane, not main")?;
    git(&root, &["switch", "-q", "--detach"])?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "detached HEAD, not main")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_hooks_refuses_main_that_differs_from_origin() -> TestResult {
    let dir = scratch("install-origin")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let root = main_clone(&dir)?;
    git(&root, &["commit", "-q", "--allow-empty", "-m", "ahead"])?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "does not match origin/main")?;
    git(&root, &["push", "-q", "origin", "main"])?;
    git(&root, &["reset", "-q", "--hard", "HEAD~1"])?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "does not match origin/main")?;
    git(&root, &["remote", "remove", "origin"])?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "could not fetch origin/main")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_hooks_refuses_a_dirty_tree() -> TestResult {
    let dir = scratch("install-dirty")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let root = main_clone(&dir)?;
    std::fs::write(root.join("scripts/hooks/pre-commit"), "#!/bin/sh\n")?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "uncommitted or untracked")?;
    git(&root, &["checkout", "-q", "--", "."])?;
    std::fs::write(root.join("planted.rs"), "")?;
    let out = install_in(&root, &home, CARGO_OK)?;
    refused(&out, &root, &home, "uncommitted or untracked")?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn pr_body_reads_the_ci_event() -> TestResult {
    let dir = scratch("event")?;
    let event = dir.join("event.json");
    let filled = "## Look at\n\nThe help text.\n\n## Review\n\nNo findings.\n";
    for (body, code) in [
        (serde_json::json!(filled), 0),
        (serde_json::json!("## Look at\n\nPending.\n"), 1),
        (serde_json::Value::Null, 1),
    ] {
        std::fs::write(
            &event,
            serde_json::json!({"pull_request": {"body": body}}).to_string(),
        )?;
        let out = feed(
            Command::new(TOOL)
                .arg("pr-body")
                .env("GITHUB_EVENT_PATH", &event),
            "",
        )?;
        assert_eq!(out.status.code(), Some(code), "{body}");
    }
    std::fs::write(&event, "not json")?;
    let out = feed(
        Command::new(TOOL)
            .arg("pr-body")
            .env("GITHUB_EVENT_PATH", &event),
        "",
    )?;
    assert_eq!(out.status.code(), Some(1));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn check_lints_reads_paths_beyond_ascii() -> TestResult {
    let dir = scratch("lints")?;
    let root = repo(&dir, None)?;
    // git quotes such paths unless asked for -z, which the check once
    // missed, so a lint escape in one went unseen.
    let escape = format!("#[{}(dead_code)]\nfn f() {{}}\n", "allow");
    std::fs::write(root.join("caf\u{e9}.rs"), &escape)?;
    std::fs::write(root.join("with space.rs"), &escape)?;
    std::fs::create_dir_all(root.join("cr\u{e2}te"))?;
    std::fs::write(
        root.join("cr\u{e2}te/Cargo.toml"),
        "[package]\nname = \"x\"\n",
    )?;
    let out = feed(Command::new(TOOL).arg("check-lints").current_dir(&root), "")?;
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr)?;
    for path in ["caf\u{e9}.rs:1", "with space.rs:1", "cr\u{e2}te/Cargo.toml"] {
        assert!(stderr.contains(path), "{path} missing from: {stderr}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
