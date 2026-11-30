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

/// Runs `command` with `stdin`, git's and gh's variables cleared, so a run
/// from inside a git hook reads the temp repos, not this one.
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
    command.env_remove("GH_REPO");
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
    let expected = format!("ready-hook --version {HOOK_VERSION} ");
    assert!(command.contains(&expected), "{expected} missing: {command}");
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

#[test]
fn an_installed_tool_older_than_the_settings_refuses() -> TestResult {
    for version in [
        HOOK_VERSION.to_string(),
        HOOK_VERSION.saturating_sub(1).to_string(),
    ] {
        assert_eq!(
            hook_expecting(&version)?.status.code(),
            Some(0),
            "{version}"
        );
    }
    for version in [
        (HOOK_VERSION + 1).to_string(),
        "x".to_owned(),
        String::new(),
    ] {
        let out = hook_expecting(&version)?;
        assert_eq!(out.status.code(), Some(2), "{version}");
        let stderr = String::from_utf8(out.stderr)?;
        assert!(
            stderr.contains(PREFIX) && stderr.contains("just install-hooks"),
            "{stderr}"
        );
    }
    Ok(())
}

/// Runs scripts/install-hooks.sh in a fresh git repo holding the real
/// pre-commit hook, with `home` as the home folder and a stand in cargo
/// whose body is `cargo`.
fn install(home: &Path, cargo: &str) -> Result<(Output, PathBuf), Box<dyn Error>> {
    let dir = home.parent().ok_or("no parent")?;
    let root = repo(dir, None)?;
    std::fs::create_dir_all(root.join("scripts/hooks"))?;
    std::fs::copy(
        workspace().join("scripts/hooks/pre-commit"),
        root.join("scripts/hooks/pre-commit"),
    )?;
    let bin = dir.join("bin");
    script(&bin.join("cargo"), cargo)?;
    let git = feed(Command::new("which").arg("git"), "")?;
    let git = String::from_utf8(git.stdout)?;
    let git_dir = Path::new(git.trim()).parent().ok_or("no git")?;
    let out = feed(
        Command::new("sh")
            .arg(workspace().join("scripts/install-hooks.sh"))
            .current_dir(&root)
            .env_clear()
            .env("HOME", home)
            .env(
                "PATH",
                format!("{}:{}:/usr/bin:/bin", bin.display(), git_dir.display()),
            ),
        "",
    )?;
    Ok((out, root))
}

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
    // The stand in cargo writes a tool where `cargo install --root` would.
    let cargo = r#"echo "$@" > "$HOME/cargo-args"
while [ $# -gt 0 ]; do [ "$1" = --root ] && root=$2; shift; done
mkdir -p "$root/bin" && printf '#!/bin/sh\nexit 0\n' > "$root/bin/ostinato-repo-tools" && chmod 755 "$root/bin/ostinato-repo-tools""#;
    let (out, root) = install(&home, cargo)?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let given = std::fs::read_to_string(home.join("cargo-args"))?;
    for flag in ["install", "--locked", "--path crates/repo-tools", "--force"] {
        assert!(given.contains(flag), "{flag} missing from: {given}");
    }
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
fn a_failed_install_leaves_git_alone() -> TestResult {
    let dir = scratch("install-failed")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (out, root) = install(&home, "echo broken >&2; exit 101")?;
    assert_ne!(out.status.code(), Some(0));
    assert_eq!(hooks_path(&root)?, "");
    assert!(!home.join(".local/share/ostinato/hooks/pre-commit").exists());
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
