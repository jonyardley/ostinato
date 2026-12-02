//! `osti guard` and `osti guard install`, through the built osti. Owned by
//! lane C (guards).
//!
//! Each run clears the variables that mark a session (`OSTINATO_RUN`,
//! `CLAUDE_PROJECT_DIR`) and runs in a folder under the system's temporary
//! folder, away from any marker file above the repo, so a guarded session
//! running `just check` gets the same results.

use std::error::Error;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

/// Names the osti `osti guard install` writes into the hook.
const OSTI_VAR: &str = "OSTINATO_GUARD_OSTI";

/// A fresh, empty folder of its own for one test.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("osti-guard-test-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir.canonicalize()?)
}

/// A broken pipe only means the child exited before reading its input (#86).
fn feed(child: &mut Child, input: &[u8]) -> TestResult {
    let mut stdin = child
        .stdin
        .take()
        .ok_or("the child has no standard input")?;
    match stdin.write_all(input) {
        Err(err) if err.kind() != ErrorKind::BrokenPipe => {
            drop(stdin);
            child.kill().ok();
            child.wait().ok();
            Err(err.into())
        }
        _ => Ok(()),
    }
}

/// Says on purpose that the project has no agent account.
const AGENT_VAR: &str = "OSTINATO_AGENT";
const SERVICE_VAR: &str = "OSTINATO_AGENT_KEYCHAIN_SERVICE";
const ACCOUNT_VAR: &str = "OSTINATO_AGENT_KEYCHAIN_ACCOUNT";
const NAME_VAR: &str = "OSTINATO_AGENT_NAME";
const EMAIL_VAR: &str = "OSTINATO_AGENT_EMAIL";
/// Names the Keychain program; the tests name a stand-in, so no test reads
/// the real Keychain.
const SECURITY_VAR: &str = "OSTINATO_GUARD_SECURITY";

/// Runs osti with `args` and `stdin` in `dir`, with `env` set and the
/// session markers cleared. The agent settings and `CLAUDE_ENV_FILE` are
/// cleared too; when `env` names no agent setting, `OSTINATO_AGENT=none` is
/// set, so an install that is not about the identity runs as before. A
/// test that wants no agent setting at all passes `OSTINATO_AGENT` empty.
fn osti(
    args: &[&str],
    stdin: &str,
    dir: &Path,
    env: &[(&str, &str)],
) -> Result<Output, Box<dyn Error>> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_osti"));
    command
        .args(args)
        .current_dir(dir)
        .env_remove("OSTINATO_RUN")
        .env_remove("OSTINATO_PROJECT")
        .env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CLAUDE_ENV_FILE")
        .env_remove(OSTI_VAR)
        .env_remove(SECURITY_VAR);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with(AGENT_VAR) {
            command.env_remove(key);
        }
    }
    if !env.iter().any(|(key, _)| key.starts_with(AGENT_VAR)) {
        command.env(AGENT_VAR, "none");
    }
    command
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let mut child = command.spawn()?;
    feed(&mut child, stdin.as_bytes())?;
    Ok(child.wait_with_output()?)
}

/// A `PreToolUse` event for a Bash command, in the shape Claude Code sends
/// (docs/guards.md, step 1).
fn bash_event(command: &str, cwd: &Path) -> String {
    serde_json::json!({
        "session_id": "00000000-0000-0000-0000-000000000000",
        "transcript_path": "/nowhere/session.jsonl",
        "cwd": cwd.to_string_lossy(),
        "permission_mode": "auto",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": command, "description": "a test" },
        "tool_use_id": "toolu_test",
    })
    .to_string()
}

/// A `PreToolUse` event for a Monitor command, in the shape Claude Code
/// 2.1.325 sent (docs/guards.md, "Monitor").
fn monitor_event(command: &str, cwd: &Path) -> Result<String, Box<dyn Error>> {
    monitor_input_event(
        &serde_json::json!({ "description": "a test", "timeout_ms": 60000, "command": command }),
        cwd,
    )
}

/// A `PreToolUse` event for the Monitor tool with `input` as its
/// `tool_input`, whatever shape that has.
fn monitor_input_event(input: &serde_json::Value, cwd: &Path) -> Result<String, Box<dyn Error>> {
    Ok(serde_json::to_string(&serde_json::json!({
        "session_id": "00000000-0000-0000-0000-000000000000",
        "transcript_path": "/nowhere/session.jsonl",
        "cwd": cwd.to_string_lossy(),
        "permission_mode": "auto",
        "hook_event_name": "PreToolUse",
        "tool_name": "Monitor",
        "tool_input": input,
        "tool_use_id": "toolu_test",
    }))?)
}

/// Runs the hook for `command` in `dir`, in an Ostinato session or not.
fn hook(command: &str, dir: &Path, session: bool) -> Result<Output, Box<dyn Error>> {
    let env: &[(&str, &str)] = if session {
        &[("OSTINATO_RUN", "r-test")]
    } else {
        &[]
    };
    osti(&["guard"], &bash_event(command, dir), dir, env)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let out = command.output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

#[test]
fn outside_a_session_everything_runs() -> TestResult {
    let dir = scratch("outside")?;
    for command in [
        "ls",
        "gh pr merge 12",
        "gh pr ready 12",
        "git push origin main",
    ] {
        let out = hook(command, &dir, false)?;
        assert_eq!(out.status.code(), Some(0), "{command}");
        assert!(out.stderr.is_empty(), "{command}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn in_a_session_each_rule_refuses_with_exit_2() -> TestResult {
    let dir = scratch("refusals")?;
    for command in [
        "gh pr ready 12",
        "gh pr merge 12 --squash",
        "gh api -X PUT repos/o/r/pulls/12/merge",
        "gh api graphql -f query='mutation { markPullRequestReadyForReview(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
        "git push origin main",
        "git push origin HEAD:master",
        "bash -c 'gh pr merge 12'",
        "just pr-ready 12",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(out.status.code(), Some(2), "{command}");
        let stderr = String::from_utf8(out.stderr)?;
        assert!(
            stderr.starts_with("osti guard refused this command: "),
            "{stderr}"
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn shapes_the_shell_reads_differently_are_refused() -> TestResult {
    let dir = scratch("reader-holes")?;
    for command in [
        // A carriage return is part of a word to bash, so `\r#` opens no
        // comment and the merge runs.
        "echo hi \r# ; gh pr merge 12",
        "cat <<EOF\r\nEOF\r\ngh pr merge 12\nEOF",
        // A backslash-newline in an unquoted heredoc joins lines, so the
        // body ends where the reader would not expect.
        "cat <<EOF\nEO\\\nF\ngh pr merge 12\nEOF",
        "cat <<EOF\nx\\\nEOF\n: <<'Q'\nEOF\ngh pr merge 12\nQ",
        "cat <<EO\\\nF\n$(gh pr merge 12)\nEOF",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(out.status.code(), Some(2), "{command:?}");
    }
    for command in [
        "cat <<EOF\nfoo \\\nbar\nEOF\necho done",
        "cat <<'EOF'\nx\\\nEOF\necho done",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{command:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_monitor_command_is_guarded_like_a_bash_one() -> TestResult {
    let dir = scratch("monitor")?;
    let session = [("OSTINATO_RUN", "r-test")];
    for (command, code) in [
        ("gh pr merge 12 --squash", 2),
        ("gh pr ready 12", 2),
        ("git push origin main", 2),
        ("gh run watch 5 --exit-status", 0),
        ("tail -f build.log", 0),
    ] {
        let out = osti(&["guard"], &monitor_event(command, &dir)?, &dir, &session)?;
        assert_eq!(out.status.code(), Some(code), "{command}");
        let out = osti(&["guard"], &monitor_event(command, &dir)?, &dir, &[])?;
        assert_eq!(out.status.code(), Some(0), "outside a session: {command}");
    }
    // A Monitor that watches a WebSocket runs no shell command; one with
    // neither a command nor a WebSocket is refused in any session.
    let ws = monitor_input_event(
        &serde_json::json!({ "description": "x", "ws": { "url": "wss://example.test" } }),
        &dir,
    )?;
    assert_eq!(
        osti(&["guard"], &ws, &dir, &session)?.status.code(),
        Some(0)
    );
    for input in [
        serde_json::json!({ "description": "x" }),
        serde_json::json!({ "description": "x", "ws": null }),
        serde_json::json!({ "description": "x", "ws": "wss://example.test" }),
    ] {
        let bad = monitor_input_event(&input, &dir)?;
        for env in [&session[..], &[]] {
            assert_eq!(
                osti(&["guard"], &bad, &dir, env)?.status.code(),
                Some(2),
                "{input}"
            );
        }
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn in_a_session_look_alikes_run() -> TestResult {
    let dir = scratch("look-alikes")?;
    for command in [
        "ls",
        "cargo test",
        "gh pr create --draft --fill",
        "gh pr view 12 --json isDraft,mergeable",
        "gh api repos/o/r/pulls/12/merge",
        "git commit -m 'gh pr merge 12 and git push origin main are the owner'\\''s'",
        "grep -E 'gh pr ready|git push origin main' notes.txt",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn malformed_input_exits_2_in_and_out_of_a_session() -> TestResult {
    let dir = scratch("malformed")?;
    for stdin in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}"#,
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{}}"#,
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":["ls"]}}"#,
    ] {
        for env in [&[][..], &[("OSTINATO_RUN", "r-test")][..]] {
            let out = osti(&["guard"], stdin, &dir, env)?;
            assert_eq!(out.status.code(), Some(2), "{stdin:?} {env:?}");
            assert!(
                String::from_utf8(out.stderr)?.contains("refused"),
                "{stdin:?}"
            );
        }
    }
    let unreadable = hook("gh pr merge 'open", &dir, true)?;
    assert_eq!(unreadable.status.code(), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn bad_utf8_on_standard_input_exits_2() -> TestResult {
    let dir = scratch("utf8")?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_osti"))
        .arg("guard")
        .current_dir(&dir)
        .env_remove("OSTINATO_RUN")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    feed(&mut child, &[0xff, 0xfe, b'{'])?;
    assert_eq!(child.wait()?.code(), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn the_marker_file_marks_a_session() -> TestResult {
    let dir = scratch("marker")?;
    let inner = dir.join("crates/deep");
    std::fs::create_dir_all(&inner)?;
    assert_eq!(
        hook("gh pr merge 12", &inner, false)?.status.code(),
        Some(0)
    );
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(dir.join(".claude/ostinato-session"), "")?;
    // Found from the folder the command runs in, and from the event's cwd
    // when osti runs elsewhere.
    assert_eq!(
        hook("gh pr merge 12", &inner, false)?.status.code(),
        Some(2)
    );
    let elsewhere = scratch("marker-elsewhere")?;
    let out = osti(
        &["guard"],
        &bash_event("gh pr merge 12", &inner),
        &elsewhere,
        &[],
    )?;
    assert_eq!(out.status.code(), Some(2));
    // And from the project folder Claude Code names.
    let project = dir.to_string_lossy().into_owned();
    let out = osti(
        &["guard"],
        &bash_event("gh pr merge 12", &elsewhere),
        &elsewhere,
        &[("CLAUDE_PROJECT_DIR", project.as_str())],
    )?;
    assert_eq!(out.status.code(), Some(2));
    std::fs::remove_dir_all(&dir)?;
    std::fs::remove_dir_all(&elsewhere)?;
    Ok(())
}

#[test]
fn a_bare_push_is_checked_against_the_real_branch() -> TestResult {
    let dir = scratch("push")?;
    git(&dir, &["init", "-q", "-b", "main"])?;
    git(
        &dir,
        &["remote", "add", "origin", "https://example.invalid/o/r.git"],
    )?;
    assert_eq!(hook("git push", &dir, true)?.status.code(), Some(2));
    assert_eq!(hook("git push origin", &dir, true)?.status.code(), Some(2));
    assert_eq!(
        hook("git push origin HEAD", &dir, true)?.status.code(),
        Some(2)
    );

    git(&dir, &["symbolic-ref", "HEAD", "refs/heads/feature"])?;
    assert_eq!(
        hook("git push -u origin feature", &dir, true)?
            .status
            .code(),
        Some(0)
    );
    assert_eq!(hook("git push", &dir, true)?.status.code(), Some(0));

    // The remote's own default branch counts, not only main and master.
    git(
        &dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    )?;
    let out = hook("git push origin feature:trunk", &dir, true)?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("trunk"));

    // Pushed from another folder with cd or -C, the branch is read there.
    let elsewhere = scratch("push-elsewhere")?;
    let path = dir.to_string_lossy().into_owned();
    assert_eq!(
        hook(&format!("cd {path} && git push"), &elsewhere, true)?
            .status
            .code(),
        Some(0)
    );
    git(&dir, &["symbolic-ref", "HEAD", "refs/heads/main"])?;
    assert_eq!(
        hook(&format!("cd {path} && git push"), &elsewhere, true)?
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        hook(&format!("git -C {path} push"), &elsewhere, true)?
            .status
            .code(),
        Some(2)
    );
    // Outside any repository the branch cannot be read, so a push refuses.
    assert_eq!(
        hook("git push origin feature", &elsewhere, true)?
            .status
            .code(),
        Some(2)
    );

    std::fs::remove_dir_all(&dir)?;
    std::fs::remove_dir_all(&elsewhere)?;
    Ok(())
}

#[test]
fn install_writes_the_hook_once_and_keeps_other_settings() -> TestResult {
    let dir = scratch("install")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    let file = dir.join(".claude/settings.local.json");
    std::fs::write(
        &file,
        r#"{"disableAllHooks":true,"permissions":{"allow":["Bash(ls)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"other"}]}]}}"#,
    )?;
    let worktree = dir.to_string_lossy().into_owned();
    for _ in 0..2 {
        let out = osti(
            &["guard", "install", "--worktree", &worktree],
            "",
            &dir,
            &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
        )?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout)?.trim(),
            file.to_string_lossy()
        );
    }
    let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(settings["permissions"]["allow"][0], "Bash(ls)");
    // The session's file tools may not change the hook's settings, the
    // marker or the project settings, and only those, nor read the owner's
    // credentials: written once, however often the install runs.
    assert_eq!(settings["permissions"]["deny"], deny_rules());
    // Hooks are switched on here, where the project settings cannot turn
    // them off.
    assert_eq!(settings["disableAllHooks"], false);
    let pre = settings["hooks"]["PreToolUse"]
        .as_array()
        .ok_or("no PreToolUse list")?;
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["hooks"][0]["command"], "other");
    assert_eq!(pre[1]["matcher"], "Bash|Monitor");
    let command = pre[1]["hooks"][0]["command"].as_str().ok_or("no command")?;
    assert_eq!(
        command,
        format!("'{}' guard || exit 2", env!("CARGO_BIN_EXE_osti"))
    );

    // The install marks the worktree with an empty marker, which alone
    // makes a session.
    let marker = dir.join(".claude/ostinato-session");
    assert_eq!(std::fs::read(&marker)?, b"");

    // The written hook, run by sh as Claude Code runs it, refuses in a
    // session, marked by the file or the variable, and allows outside one,
    // for Bash and Monitor alike.
    for (event, marked, session, code) in [
        (bash_event("gh pr merge 12", &dir), true, false, 2),
        (bash_event("gh pr merge 12", &dir), false, true, 2),
        (bash_event("gh pr merge 12", &dir), false, false, 0),
        (monitor_event("gh pr merge 12", &dir)?, true, false, 2),
        (monitor_event("gh pr merge 12", &dir)?, false, true, 2),
        (monitor_event("gh pr merge 12", &dir)?, false, false, 0),
    ] {
        if marked {
            std::fs::write(&marker, "")?;
        } else if marker.exists() {
            std::fs::remove_file(&marker)?;
        }
        let mut sh = Command::new("sh");
        sh.arg("-c")
            .arg(command)
            .current_dir(&dir)
            .env_remove("OSTINATO_RUN")
            .env_remove("CLAUDE_PROJECT_DIR");
        if session {
            sh.env("OSTINATO_RUN", "r-test");
        }
        let mut child = sh
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        feed(&mut child, event.as_bytes())?;
        assert_eq!(child.wait()?.code(), Some(code), "{event}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_hook_whose_osti_is_missing_still_refuses() -> TestResult {
    let dir = scratch("missing")?;
    let command = "'/no/such/osti' guard || exit 2";
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    assert_eq!(status.code(), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_leaves_a_broken_settings_file_alone() -> TestResult {
    let dir = scratch("install-broken")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    let file = dir.join(".claude/settings.local.json");
    std::fs::write(&file, "{ not json")?;
    let worktree = dir.to_string_lossy().into_owned();
    let named = [(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))];
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &named,
    )?;
    assert_ne!(out.status.code(), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not valid JSON"));
    assert_eq!(std::fs::read_to_string(&file)?, "{ not json");

    let missing = dir.join("no-such-worktree").to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &missing],
        "",
        &dir,
        &named,
    )?;
    assert_ne!(out.status.code(), Some(0));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Every deny rule the install writes in a folder with no repository, in
/// order: [`base_deny_rules`], then the `Edit` rules for the git files a
/// `git init` there would make, as in a plain checkout.
fn deny_rules() -> serde_json::Value {
    let mut rules = base_deny_rules();
    if let Some(list) = rules.as_array_mut() {
        list.extend(
            [
                "Edit(/.git/config)",
                "Edit(/.git/config.worktree)",
                "Edit(/.git/hooks/**)",
                "Edit(/.git/commondir)",
                "Edit(/.git/worktrees/*/commondir)",
                "Edit(/.git/worktrees/*/gitdir)",
                "Edit(/.git/worktrees/*/config.worktree)",
                "Edit(/.git/modules/*/config)",
                "Edit(/.git/modules/*/config.worktree)",
                "Edit(/.git/modules/*/hooks/**)",
                "Edit(/.git/modules/*/commondir)",
                "Edit(/.git/worktrees/*/modules/*/config)",
                "Edit(/.git/worktrees/*/modules/*/config.worktree)",
                "Edit(/.git/worktrees/*/modules/*/hooks/**)",
                "Edit(/.git/worktrees/*/modules/*/commondir)",
            ]
            .map(serde_json::Value::from),
        );
    }
    rules
}

/// The deny rules the install writes whatever the checkout, in order: the
/// `Edit` rules for the files that keep the guard in place, then the
/// `Read` rules for the owner's credentials, a folder's contents as well
/// as the folder, then the `Edit` rules for every session's env file and
/// the five cargo folders builds compile from.
fn base_deny_rules() -> serde_json::Value {
    serde_json::json!([
        "Edit(/.claude/settings.local.json)",
        "Edit(/.claude/ostinato-session)",
        "Edit(/.claude/settings.json)",
        "Read(~/.config/gh)",
        "Read(~/.config/gh/**)",
        "Read(~/.ssh)",
        "Read(~/.ssh/**)",
        "Read(~/Library/Keychains)",
        "Read(~/Library/Keychains/**)",
        "Read(~/.aws)",
        "Read(~/.aws/**)",
        "Read(~/.gnupg)",
        "Read(~/.gnupg/**)",
        "Read(~/.docker)",
        "Read(~/.docker/**)",
        "Read(~/.kube)",
        "Read(~/.kube/**)",
        "Read(~/.config/gcloud)",
        "Read(~/.config/gcloud/**)",
        "Read(~/.netrc)",
        "Read(~/.git-credentials)",
        "Read(~/.config/git/credentials)",
        "Read(~/.cargo/credentials.toml)",
        "Read(~/.cargo/credentials)",
        "Read(~/.claude.json)",
        "Read(~/.claude/settings.json)",
        "Read(~/.local/state/ostinato-agent)",
        "Read(~/.local/state/ostinato-agent/**)",
        "Edit(~/.claude/session-env/**)",
        "Edit(~/.cargo/registry/index/**)",
        "Edit(~/.cargo/registry/cache/**)",
        "Edit(~/.cargo/registry/src/**)",
        "Edit(~/.cargo/git/db/**)",
        "Edit(~/.cargo/git/checkouts/**)",
        "WebFetch",
        "WebSearch"
    ])
}

/// The `denyWrite` entries an install writes whatever the checkout.
fn base_deny_write() -> serde_json::Value {
    serde_json::json!([
        "./.claude/settings.local.json",
        "./.claude/ostinato-session",
        "./.claude/settings.json",
        "~/.cargo/registry/index",
        "~/.cargo/registry/cache",
        "~/.cargo/registry/src",
        "~/.cargo/git/db",
        "~/.cargo/git/checkouts"
    ])
}

/// The sandbox block an install writes into a file that had none, in a
/// folder with no repository.
fn sandbox_block() -> serde_json::Value {
    serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": true,
        "allowUnsandboxedCommands": false,
        "enableWeakerNetworkIsolation": true,
        "filesystem": {
            "denyRead": [
                "~/.config/gh", "~/.ssh", "~/Library/Keychains", "~/.aws", "~/.gnupg",
                "~/.docker", "~/.kube", "~/.config/gcloud", "~/.netrc", "~/.git-credentials",
                "~/.config/git/credentials", "~/.cargo/credentials.toml", "~/.cargo/credentials",
                "~/.claude.json", "~/.claude/settings.json", "~/.local/state/ostinato-agent"
            ],
            "allowWrite": ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"],
            "denyWrite": [
                "./.claude/settings.local.json",
                "./.claude/ostinato-session",
                "./.claude/settings.json",
                "~/.cargo/registry/index",
                "~/.cargo/registry/cache",
                "~/.cargo/registry/src",
                "~/.cargo/git/db",
                "~/.cargo/git/checkouts",
                "./.git/config",
                "./.git/config.worktree",
                "./.git/hooks",
                "./.git/commondir",
                "./.git/worktrees/*/commondir",
                "./.git/worktrees/*/gitdir",
                "./.git/worktrees/*/config.worktree",
                "./.git/modules/*/config",
                "./.git/modules/*/config.worktree",
                "./.git/modules/*/hooks",
                "./.git/modules/*/commondir",
                "./.git/worktrees/*/modules/*/config",
                "./.git/worktrees/*/modules/*/config.worktree",
                "./.git/worktrees/*/modules/*/hooks",
                "./.git/worktrees/*/modules/*/commondir"
            ]
        },
        "network": {
            "allowedDomains": [
                "github.com", "crates.io", "index.crates.io", "static.crates.io"
            ],
            "strictAllowlist": true
        }
    })
}

/// The `denyWrite` entries an install writes for a repository's own git
/// folder, `git_dir` (`./.git`, or an absolute path), with the admin
/// folders under it named in `admin_folders` and the submodule git folders
/// in `modules` (relative to `git_dir`), and the matching `Edit` rules, in
/// order.
fn git_dir_entries(
    git_dir: &str,
    admin_folders: &[&str],
    modules: &[&str],
) -> (Vec<String>, Vec<String>) {
    let own = ["config", "config.worktree", "hooks", "commondir"];
    let mut paths: Vec<String> = own.iter().map(|f| format!("{git_dir}/{f}")).collect();
    for folder in std::iter::once("*").chain(admin_folders.iter().copied()) {
        for file in ["commondir", "gitdir", "config.worktree"] {
            paths.push(format!("{git_dir}/worktrees/{folder}/{file}"));
        }
    }
    let globs = ["modules/*", "worktrees/*/modules/*"];
    for folder in globs.iter().chain(modules) {
        paths.extend(own.iter().map(|f| format!("{git_dir}/{folder}/{f}")));
    }
    let rules = paths.iter().map(|path| edit_rule(path)).collect();
    (paths, rules)
}

/// The `Edit` rule for a `denyWrite` git entry: a `./` path loses its dot,
/// an absolute one gains a second slash, and a hooks folder gains `/**`.
fn edit_rule(path: &str) -> String {
    let rule = path
        .strip_prefix('.')
        .map_or_else(|| format!("/{path}"), str::to_owned);
    if path.ends_with("/hooks") {
        format!("Edit({rule}/**)")
    } else {
        format!("Edit({rule})")
    }
}

/// Installs into `dir` with no agent account and returns the settings.
fn install_plain(dir: &Path) -> Result<serde_json::Value, Box<dyn Error>> {
    let worktree = dir.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    if out.status.code() != Some(0) {
        return Err(format!("install failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    let text = std::fs::read_to_string(dir.join(".claude/settings.local.json"))?;
    Ok(serde_json::from_str(&text)?)
}

#[test]
fn install_turns_the_sandbox_on_and_protects_its_settings() -> TestResult {
    let dir = scratch("sandbox")?;
    install_plain(&dir)?;
    let settings = install_plain(&dir)?;
    // Every switch, list and host, written once however often the install
    // runs, with no command let out of the sandbox.
    assert_eq!(settings["sandbox"], sandbox_block());
    assert!(settings["sandbox"].get("excludedCommands").is_none());
    // A sandboxed command may not write the files that keep the guard and
    // the sandbox in place, nor may the file tools change them or read the
    // owner's credentials.
    assert_eq!(settings["permissions"]["deny"], deny_rules());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_blocks_the_file_tools_writing_outside_the_worktree() -> TestResult {
    let dir = scratch("block-writes")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/settings.local.json"),
        r#"{"permissions":{"blockWritesOutsideWorkingDirectories":false}}"#,
    )?;
    let settings = install_plain(&dir)?;
    assert_eq!(
        settings["permissions"]["blockWritesOutsideWorkingDirectories"],
        true
    );
    // The read block is left to Jon (docs/guards.md): it would make the
    // repository's allowRead and allowWrite entries stop counting.
    assert!(
        settings["permissions"]
            .get("blockReadsOutsideWorkingDirectories")
            .is_none()
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_in_a_linked_worktree_protects_its_git_files() -> TestResult {
    let dir = scratch("linked-worktree")?;
    let main = dir.join("main");
    std::fs::create_dir_all(&main)?;
    git(&main, &["init", "-q"])?;
    git(
        &main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ],
    )?;
    // A submodule at a path holding a slash, whose git folder git keeps at
    // .git/modules/vendor/lib, below the one-level pattern.
    let lib = dir.join("lib");
    std::fs::create_dir_all(&lib)?;
    git(&lib, &["init", "-q"])?;
    git(
        &lib,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ],
    )?;
    git(
        &main,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib.to_string_lossy(),
            "vendor/lib",
        ],
    )?;
    assert!(main.join(".git/modules/vendor/lib/HEAD").is_file());
    let wt = dir.join("wt");
    git(
        &main,
        &["worktree", "add", "-q", &wt.to_string_lossy(), "-b", "wt"],
    )?;
    // A second worktree, whose admin folder is the first one's other.
    let wt2 = dir.join("wt2");
    git(
        &main,
        &["worktree", "add", "-q", &wt2.to_string_lossy(), "-b", "wt2"],
    )?;
    let common = main.join(".git").canonicalize()?;
    let common = common.to_string_lossy();
    let admin = format!("{common}/worktrees/wt");
    let settings = install_plain(&wt)?;
    let mut want = base_deny_write();
    let mut rules = base_deny_rules().as_array().ok_or("no rules")?.clone();
    // Its own admin folder's files once, then the common git dir's, with
    // wt2's admin folder named as well as matched, and not its own.
    let (paths, edits) = git_dir_entries(&common, &["wt2"], &["modules/vendor/lib"]);
    if let Some(list) = want.as_array_mut() {
        list.push("./.git".into());
        rules.push("Edit(/.git)".into());
        for file in ["commondir", "gitdir", "config.worktree"] {
            list.push(format!("{admin}/{file}").into());
            // Two slashes: an absolute path in a permission rule.
            rules.push(format!("Edit(/{admin}/{file})").into());
        }
        // Its own submodules' git folders, by pattern: it has none yet.
        for file in ["config", "config.worktree", "hooks", "commondir"] {
            list.push(format!("{admin}/modules/*/{file}").into());
            rules.push(edit_rule(&format!("{admin}/modules/*/{file}")).into());
        }
        list.extend(paths.into_iter().map(serde_json::Value::from));
        rules.extend(edits.into_iter().map(serde_json::Value::from));
    }
    assert_eq!(settings["sandbox"]["filesystem"]["denyWrite"], want);
    // Each rule naming the common git dir is absolute: two slashes.
    assert!(
        rules
            .iter()
            .filter_map(serde_json::Value::as_str)
            .filter(|r| r.contains(common.as_ref()))
            .all(|r| r.starts_with("Edit(//") && !r.starts_with("Edit(///"))
    );
    assert!(rules.contains(&format!("Edit(/{common}/hooks/**)").into()));
    assert_eq!(
        settings["permissions"]["deny"],
        serde_json::Value::Array(rules)
    );

    // A plain checkout: its .git folder stays writable, for commits, but
    // not the files that move config or run code, the same as a folder
    // with no repository, with each linked worktree's admin folder named
    // as well.
    let settings = install_plain(&main)?;
    let (paths, edits) = git_dir_entries("./.git", &["wt", "wt2"], &["modules/vendor/lib"]);
    let mut want = base_deny_write();
    let mut rules = base_deny_rules();
    if let (Some(list), Some(rule_list)) = (want.as_array_mut(), rules.as_array_mut()) {
        list.extend(paths.into_iter().map(serde_json::Value::from));
        rule_list.extend(edits.into_iter().map(serde_json::Value::from));
    }
    assert_eq!(settings["sandbox"]["filesystem"]["denyWrite"], want);
    assert_eq!(settings["permissions"]["deny"], rules);
    let deny = settings["permissions"]["deny"]
        .as_array()
        .ok_or("no deny")?;
    assert!(deny.contains(&"Edit(/.git/worktrees/wt2/gitdir)".into()));
    assert!(deny.contains(&"Edit(/.git/modules/vendor/lib/hooks/**)".into()));

    // A git folder with no commondir, as `git init --separate-git-dir`
    // makes here, is its own common git dir; it has a HEAD file.
    let separate = dir.join("separate");
    let separate_git = dir.join("separate-git");
    git(
        &dir,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            &separate_git.to_string_lossy(),
            &separate.to_string_lossy(),
        ],
    )?;
    assert!(!separate_git.join("commondir").exists());
    let settings = install_plain(&separate)?;
    let git_dir = separate_git.canonicalize()?;
    let git_dir = git_dir.to_string_lossy();
    // The .git file, then of the folder's admin files only gitdir, since
    // it is the common git dir too, then its own git files: each once.
    let (paths, edits) = git_dir_entries(&git_dir, &[], &[]);
    let mut want = base_deny_write();
    let mut rules = base_deny_rules();
    if let (Some(list), Some(rule_list)) = (want.as_array_mut(), rules.as_array_mut()) {
        list.push("./.git".into());
        rule_list.push("Edit(/.git)".into());
        list.push(format!("{git_dir}/gitdir").into());
        rule_list.push(format!("Edit(/{git_dir}/gitdir)").into());
        list.extend(paths.into_iter().map(serde_json::Value::from));
        rule_list.extend(edits.into_iter().map(serde_json::Value::from));
    }
    assert_eq!(settings["sandbox"]["filesystem"]["denyWrite"], want);
    assert_eq!(settings["permissions"]["deny"], rules);

    // A .git file that names no folder fails the install, which writes
    // nothing, and the message names the .git file once.
    let lost = dir.join("lost");
    std::fs::create_dir_all(&lost)?;
    std::fs::write(lost.join(".git"), "gitdir: ./nowhere\n")?;
    let out = osti(
        &["guard", "install", "--worktree", &lost.to_string_lossy()],
        "",
        &lost,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    assert_ne!(out.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let dot_git = lost.join(".git").display().to_string();
    assert!(
        stderr.contains(&format!(
            "{dot_git} names {}/./nowhere, which could not be found (",
            lost.display()
        )),
        "{stderr}"
    );
    assert!(stderr.contains("could not be protected"), "{stderr}");
    assert_eq!(stderr.matches(&dot_git).count(), 1, "{stderr}");
    assert!(!lost.join(".claude/settings.local.json").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_sets_the_switches_and_keeps_a_projects_sandbox_entries() -> TestResult {
    let dir = scratch("sandbox-merge")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    let file = dir.join(".claude/settings.local.json");
    // What a project such as Intrada adds for its simulators, with every
    // switch turned the other way.
    std::fs::write(
        &file,
        serde_json::json!({
            "sandbox": {
                "enabled": false,
                "failIfUnavailable": false,
                "autoAllowBashIfSandboxed": false,
                "allowUnsandboxedCommands": true,
                "enableWeakerNetworkIsolation": false,
                "excludedCommands": ["docker *"],
                "filesystem": {
                    "allowWrite": ["~/Library/Developer/CoreSimulator", "~/.cargo/git"],
                    "denyRead": ["~/secrets"]
                },
                "network": {
                    "allowedDomains": ["dl.google.com"],
                    "allowMachLookup": ["com.apple.CoreSimulator.CoreSimulatorService"],
                    "strictAllowlist": false
                }
            },
            "permissions": { "deny": ["Read(~/secrets)"] }
        })
        .to_string(),
    )?;
    install_plain(&dir)?;
    let settings = install_plain(&dir)?;
    let sandbox = &settings["sandbox"];
    for (key, value) in [
        ("enabled", true),
        ("failIfUnavailable", true),
        ("autoAllowBashIfSandboxed", true),
        ("allowUnsandboxedCommands", false),
        ("enableWeakerNetworkIsolation", true),
    ] {
        assert_eq!(sandbox[key], value, "{key}");
    }
    assert_eq!(sandbox["network"]["strictAllowlist"], true);
    // The project's entries stay, first and once; the install's follow,
    // none twice.
    assert_eq!(sandbox["excludedCommands"], serde_json::json!(["docker *"]));
    assert_eq!(
        sandbox["network"]["allowMachLookup"],
        serde_json::json!(["com.apple.CoreSimulator.CoreSimulatorService"])
    );
    let block = sandbox_block();
    let with = |first: &[&str], part: &str, list: &str| -> serde_json::Value {
        let mut want: Vec<serde_json::Value> = first.iter().map(|s| (*s).into()).collect();
        for item in block[part][list].as_array().into_iter().flatten() {
            if !want.contains(item) {
                want.push(item.clone());
            }
        }
        serde_json::Value::Array(want)
    };
    assert_eq!(
        sandbox["filesystem"]["allowWrite"],
        with(
            &["~/Library/Developer/CoreSimulator", "~/.cargo/git"],
            "filesystem",
            "allowWrite"
        )
    );
    assert_eq!(
        sandbox["filesystem"]["denyRead"],
        with(&["~/secrets"], "filesystem", "denyRead")
    );
    assert_eq!(
        sandbox["filesystem"]["denyWrite"],
        block["filesystem"]["denyWrite"]
    );
    assert_eq!(
        sandbox["network"]["allowedDomains"],
        with(&["dl.google.com"], "network", "allowedDomains")
    );
    let mut deny = vec![serde_json::Value::from("Read(~/secrets)")];
    deny.extend(deny_rules().as_array().into_iter().flatten().cloned());
    assert_eq!(
        settings["permissions"]["deny"],
        serde_json::Value::Array(deny)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_leaves_a_sandbox_block_of_an_odd_shape_alone() -> TestResult {
    let dir = scratch("sandbox-odd")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    let file = dir.join(".claude/settings.local.json");
    let worktree = dir.to_string_lossy().into_owned();
    for (bad, said) in [
        (r#"{"sandbox":true}"#, "sandbox that is not a JSON object"),
        (
            r#"{"sandbox":{"enabled":false,"filesystem":[]}}"#,
            "sandbox.filesystem that is not a JSON object",
        ),
        (
            r#"{"sandbox":{"network":{"allowedDomains":"github.com"}}}"#,
            "sandbox.network.allowedDomains that is not a list",
        ),
        (
            r#"{"sandbox":{"filesystem":{"denyWrite":{}}}}"#,
            "sandbox.filesystem.denyWrite that is not a list",
        ),
    ] {
        std::fs::write(&file, bad)?;
        let out = osti(
            &["guard", "install", "--worktree", &worktree],
            "",
            &dir,
            &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
        )?;
        assert_ne!(out.status.code(), Some(0), "{bad}");
        let stderr = String::from_utf8(out.stderr)?;
        assert!(stderr.contains(said), "{bad}: {stderr}");
        // Nothing at all is written, the hooks included.
        assert_eq!(std::fs::read_to_string(&file)?, bad);
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs git with `args` in `dir` and returns its standard output.
fn git_out(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let out = command.output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// A bare remote whose default branch is trunk, and a clone of it on a
/// feature branch, both under `dir`. Returns (clone, remote).
fn remote_and_clone(dir: &Path) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let seed = dir.join("seed");
    let remote = dir.join("remote.git");
    let clone = dir.join("clone");
    std::fs::create_dir_all(&seed)?;
    git(&seed, &["init", "-q", "-b", "trunk"])?;
    git(
        &seed,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "seed",
        ],
    )?;
    git(
        dir,
        &[
            "clone",
            "-q",
            "--bare",
            &seed.to_string_lossy(),
            &remote.to_string_lossy(),
        ],
    )?;
    git(
        dir,
        &[
            "clone",
            "-q",
            &remote.to_string_lossy(),
            &clone.to_string_lossy(),
        ],
    )?;
    git(&clone, &["switch", "-q", "-c", "feature"])?;
    Ok((clone, remote))
}

fn code(out: &Output) -> Option<i32> {
    out.status.code()
}

#[test]
fn push_settings_in_the_repository_are_read() -> TestResult {
    let dir = scratch("push-settings")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    assert_eq!(
        code(&hook("git push origin feature", &clone, true)?),
        Some(0)
    );

    // On the command line: refused.
    for command in [
        "git -c remote.origin.push=refs/heads/feature:refs/heads/trunk push origin feature",
        "git -c push.default=upstream -c branch.feature.merge=refs/heads/trunk push",
        "git -c push.default=matching push origin",
        "git send-pack ../remote.git feature:trunk",
        "git config remote.origin.push refs/heads/feature:refs/heads/trunk",
    ] {
        assert_eq!(code(&hook(command, &clone, true)?), Some(2), "{command}");
    }

    // Already in the repository's config: read at push time.
    git(
        &clone,
        &[
            "config",
            "remote.origin.push",
            "refs/heads/feature:refs/heads/trunk",
        ],
    )?;
    let out = hook("git push origin feature", &clone, true)?;
    assert_eq!(code(&out), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("remote.origin.push"));
    assert_eq!(
        code(&hook("git push origin feature:feature", &clone, true)?),
        Some(0)
    );
    git(&clone, &["config", "--unset", "remote.origin.push"])?;

    git(&clone, &["config", "push.default", "matching"])?;
    assert_eq!(code(&hook("git push origin", &clone, true)?), Some(2));
    git(&clone, &["config", "--unset", "push.default"])?;

    git(&clone, &["config", "remote.origin.mirror", "true"])?;
    assert_eq!(code(&hook("git push origin", &clone, true)?), Some(2));
    git(&clone, &["config", "--unset", "remote.origin.mirror"])?;

    // A push with an ssh key named in GIT_SSH_COMMAND, allowed after the
    // first review, is refused since the second: it names a program.
    assert_eq!(
        code(&hook(
            "GIT_SSH_COMMAND='ssh -i key' git push origin feature",
            &clone,
            true
        )?),
        Some(2)
    );
    assert_eq!(
        code(&hook(
            "GIT_TERMINAL_PROMPT=0 git push origin feature",
            &clone,
            true
        )?),
        Some(0)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_cd_up_through_a_link_is_not_guessed() -> TestResult {
    let dir = scratch("link")?;
    let (clone, remote) = remote_and_clone(&dir)?;
    // other is a second clone, on trunk; other/lnk points into the clone,
    // which is on feature. bash reads other/lnk/.. as other, the system as
    // the clone.
    let other = dir.join("other");
    git(
        &dir,
        &[
            "clone",
            "-q",
            &remote.to_string_lossy(),
            &other.to_string_lossy(),
        ],
    )?;
    std::fs::create_dir_all(clone.join("sub"))?;
    std::os::unix::fs::symlink(clone.join("sub"), other.join("lnk"))?;
    assert_eq!(git_out(&other, &["branch", "--show-current"])?, "trunk");
    let command = format!("cd {}/lnk/.. && git push origin HEAD", other.display());
    assert_eq!(code(&hook(&command, &dir, true)?), Some(2));
    // Without the link, a cd up is read as before.
    let command = format!("cd {}/sub/.. && git push origin HEAD", clone.display());
    assert_eq!(code(&hook(&command, &dir, true)?), Some(0));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn the_marker_and_the_default_branch_record_are_kept() -> TestResult {
    let dir = scratch("keep")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    std::fs::create_dir_all(clone.join(".claude"))?;
    std::fs::write(
        clone.join(".claude/ostinato-session"),
        "default_branch=release\n",
    )?;
    // Marked by the file alone, no variable.
    for command in [
        "rm .claude/ostinato-session",
        "rm -rf .claude",
        "> .claude/ostinato-session",
        "git clean -fdx",
        "git stash -u",
        "find . -delete",
        "git remote set-head origin -d",
        "git update-ref -d refs/remotes/origin/HEAD",
        "git push origin feature:release",
        "git push origin feature:trunk",
    ] {
        let out = hook(command, &clone, false)?;
        assert_eq!(code(&out), Some(2), "{command}");
    }
    for command in [
        "cat .claude/ostinato-session",
        "git clean -fd -e .claude",
        "git push origin feature",
    ] {
        let out = hook(command, &clone, false)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn deep_or_huge_commands_refuse_with_exit_2() -> TestResult {
    let dir = scratch("deep")?;
    for depth in [1_000, 10_000, 100_000] {
        // Spaced subshells open the command (`((` is arithmetic); after
        // `echo`, a ( is a zsh pattern, refused before any nesting is read
        // (below).
        for (prefix, open, close) in [
            ("", "( ", " )"),
            ("echo ", "$(", ")"),
            ("echo ", "\"$(", ")\""),
        ] {
            let command = format!(
                "{prefix}{}echo x{}",
                open.repeat(depth),
                close.repeat(depth)
            );
            let out = hook(&command, &dir, true)?;
            assert_eq!(code(&out), Some(2), "{depth} {open}");
            assert!(String::from_utf8(out.stderr)?.contains("nested"));
        }
        let out = hook(
            &format!("echo {}x{}", "(".repeat(depth), ")".repeat(depth)),
            &dir,
            true,
        )?;
        assert_eq!(code(&out), Some(2), "{depth} echo (");
    }
    let huge = format!("echo {}; gh pr list", "a ".repeat(1 << 20));
    let out = hook(&huge, &dir, true)?;
    assert_eq!(code(&out), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("longer than"));
    // Outside a session nothing is read, so nothing is refused.
    assert_eq!(
        code(&hook(
            &format!("{}x{}", "(".repeat(100_000), ")".repeat(100_000)),
            &dir,
            false
        )?),
        Some(0)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_locked_folder_above_the_worktree_refuses_nothing() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("locked")?;
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("src"))?;
    git(&repo, &["init", "-q"])?;
    let lock = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    };
    std::fs::create_dir_all(dir.join(".claude"))?;
    lock(&dir.join(".claude"), 0)?;
    let above = hook("ls", &repo.join("src"), false);
    lock(&dir.join(".claude"), 0o755)?;
    assert_eq!(code(&above?), Some(0));
    std::fs::create_dir_all(repo.join(".claude"))?;
    lock(&repo.join(".claude"), 0)?;
    let inside = hook("ls", &repo.join("src"), false);
    lock(&repo.join(".claude"), 0o755)?;
    assert_eq!(code(&inside?), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn closed_bypasses_refuse_and_honest_commands_run() -> TestResult {
    let dir = scratch("bypasses")?;
    for command in [
        "gh alias set rr \"pr $(echo rea)dy\"",
        "gh rr 1",
        "git config alias.p \"$(printf 'pu%s' sh)\"",
        "gh api -X PUT \"repos/o/r/pulls/1/$(echo mer)ge\"",
        "gh api -X PUT repos/o/r/pulls/1/%6Derge",
        "gh api repos/o/r/pulls/1//merge -X PUT",
        "gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
        "gh api repos/o/r/git/refs -f ref=refs/heads/main -f sha=abc",
        "gh api repos/o/r/contents/README.md -X PUT -f branch=main -f message=x",
        "git rebase -x 'gh pr merge 1' HEAD~1",
        "awk 'BEGIN{system(\"gh pr merge 1\")}'",
        "ln -s /opt/homebrew/bin/gh ./hub",
        "./hub pr merge 1",
        "export GIT_DIR=../other/.git; git push",
        "unset OSTINATO_RUN",
        "just --color always pr-ready",
        "just check pr-ready 1",
        "gh repo sync o/r --branch main",
        // Wrappers, functions and what git runs do not hide the rules.
        "timeout 60 gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
        "command git send-pack ../remote.git feature:trunk",
        "bash -c 'gh api repos/o/r/contents/README.md -X PUT -f branch=main -f message=x'",
        "function f { rm .claude/ostinato-session; }; f",
        "GIT_SSH_COMMAND='gh pr merge 1 #' git ls-remote ssh://x/y",
        "git bisect run git send-pack ../remote.git feature:trunk",
        "git rebase -x 'gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc' HEAD~1",
        // Nor does standard input.
        "echo 'rm .claude/ostinato-session' | sh",
        "bash <<'EOF'\ngit send-pack ../remote.git feature:trunk\nEOF",
        "echo 'api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc' | xargs gh",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(code(&out), Some(2), "{command}");
    }
    for command in [
        "gh api --jq .merged repos/o/r/pulls/1/merge",
        "case x in a) echo hi;; esac",
        "gh api repos/o/r/issues/1/comments -f body=hi",
        "gh pr comment 1 --body 'gh pr merge is the owner'\\''s'",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let out = hook("case x in a) gh pr merge 1;; esac", &dir, true)?;
    assert_eq!(code(&out), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_keeps_order_permissions_and_links() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("install-keeps")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(worktree.join(".claude"))?;
    let real = dir.join("shared-settings.json");
    std::fs::write(&real, r#"{"zeta":1,"alpha":{"b":2,"a":1},"hooks":{}}"#)?;
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600))?;
    let link = worktree.join(".claude/settings.local.json");
    std::os::unix::fs::symlink(&real, &link)?;
    let out = osti(
        &[
            "guard",
            "install",
            "--worktree",
            &worktree.to_string_lossy(),
        ],
        "",
        &dir,
        &[(OSTI_VAR, "/opt/osti/bin/osti")],
    )?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Still a link, and the target was written.
    assert!(std::fs::symlink_metadata(&link)?.file_type().is_symlink());
    let text = std::fs::read_to_string(&real)?;
    let zeta = text.find("zeta").ok_or("no zeta")?;
    let alpha = text.find("alpha").ok_or("no alpha")?;
    let b = text.find("\"b\"").ok_or("no b")?;
    let a = text.find("\"a\"").ok_or("no a")?;
    assert!(zeta < alpha && b < a, "{text}");
    assert!(text.contains("'/opt/osti/bin/osti' guard || exit 2"));
    assert_eq!(
        std::fs::metadata(&real)?.permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_will_not_name_an_osti_in_a_build_folder() -> TestResult {
    let dir = scratch("install-build")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let settings = worktree.join(".claude/settings.local.json");

    // The test's osti sits in target/: with no other osti on the PATH, the
    // install fails and writes nothing.
    let empty = dir.join("empty-bin");
    std::fs::create_dir_all(&empty)?;
    let out = osti(
        &["guard", "install", "--worktree", &worktree_arg],
        "",
        &dir,
        &[("PATH", &empty.to_string_lossy())],
    )?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("just install"));
    assert!(!settings.exists());

    // With an installed osti on the PATH, the hook names that one.
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_osti"), bin.join("osti"))?;
    let out = osti(
        &["guard", "install", "--worktree", &worktree_arg],
        "",
        &dir,
        &[("PATH", &bin.to_string_lossy())],
    )?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&settings)?;
    assert!(
        text.contains(&format!("'{}' guard || exit 2", bin.join("osti").display())),
        "{text}"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn the_second_reviews_bypasses_refuse_and_honest_commands_run() -> TestResult {
    let dir = scratch("second-review")?;
    for command in [
        "git fetch --upload-pack='git send-pack ../remote.git feature:trunk; git-upload-pack' .",
        "git push --exec='gh pr merge 1; git-receive-pack' . feature:feature2",
        "git clone -u 'gh pr merge 1; git-upload-pack' . ../clonex",
        "git -c protocol.ext.allow=always ls-remote 'ext::git send-pack ../remote.git feature:trunk'",
        "git grep -O'git send-pack ../remote.git feature:trunk;:' -e x",
        "git -c core.sshCommand='g\\it send-pack ../remote.git feature:trunk;:' ls-remote ssh://h/p",
        "git -c 'core.fsmonitor=\"g\"it send-pack ../remote.git feature:trunk' status",
        "GIT_SSH_COMMAND='g\\it send-pack ../remote.git feature:trunk;:' git ls-remote ssh://h/p",
        "hash -p /opt/homebrew/bin/git p; p send-pack ../remote.git feature:trunk",
        "hash p=/usr/bin/git; p send-pack ../remote.git feature:trunk",
        "alias p=git; p send-pack ../remote.git feature:trunk",
        "ls *(e:'git send-pack ../remote.git feature:trunk':)",
        "ls *(e{'gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc'})",
        "cat /opt/homebrew/bin/gh > ./g; chmod +x ./g; ./g api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
        "gh pr create --title x --body y",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(code(&out), Some(2), "{command}");
    }
    for command in [
        "if [ -f x ]; then echo y; fi",
        "[[ -f x ]] && echo y",
        "while [ ! -f done.txt ]; do echo wait; done",
        "rtk git status",
        "rtk cargo test",
        "GIT_PAGER=cat git log -1",
        "git -c user.name=x -c user.email=y commit -m z",
        "gh pr create --draft --title x --body y",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_with_force_names_this_osti_from_a_build_folder() -> TestResult {
    let dir = scratch("install-force")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let empty = dir.join("empty-bin");
    std::fs::create_dir_all(&empty)?;
    let settings = worktree.join(".claude/settings.local.json");

    // Without --force, an osti in a build folder with none on the PATH
    // fails and says --force is a way out. Only when the test's osti does
    // sit in a build folder.
    let this = Path::new(env!("CARGO_BIN_EXE_osti"));
    if this.components().any(|part| part.as_os_str() == "target") {
        let out = osti(
            &["guard", "install", "--worktree", &worktree_arg],
            "",
            &dir,
            &[("PATH", &empty.to_string_lossy())],
        )?;
        assert_ne!(code(&out), Some(0));
        assert!(String::from_utf8(out.stderr)?.contains("--force"));
        assert!(!settings.exists());
    }

    let out = osti(
        &["guard", "install", "--worktree", &worktree_arg, "--force"],
        "",
        &dir,
        &[("PATH", &empty.to_string_lossy())],
    )?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(worktree.join(".claude/settings.local.json"))?;
    assert!(
        text.contains(&format!("'{}' guard || exit 2", env!("CARGO_BIN_EXE_osti"))),
        "{text}"
    );
    // Without --default-branch, install still marks the worktree, with an
    // empty marker.
    assert_eq!(
        std::fs::read(worktree.join(".claude/ostinato-session"))?,
        b""
    );

    // The variable still wins over --force.
    let out = osti(
        &["guard", "install", "--worktree", &worktree_arg, "--force"],
        "",
        &dir,
        &[
            ("PATH", &empty.to_string_lossy()),
            (OSTI_VAR, "/opt/osti/bin/osti"),
        ],
    )?;
    assert_eq!(code(&out), Some(0));
    let text = std::fs::read_to_string(worktree.join(".claude/settings.local.json"))?;
    assert!(
        text.contains("'/opt/osti/bin/osti' guard || exit 2"),
        "{text}"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_with_default_branches_writes_the_marker_once() -> TestResult {
    let dir = scratch("install-default-branch")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    std::fs::create_dir_all(clone.join(".claude"))?;
    let marker = clone.join(".claude/ostinato-session");
    std::fs::write(&marker, "# written by the loop\ndefault_branch=release")?;
    let worktree = clone.to_string_lossy().into_owned();
    for _ in 0..2 {
        let out = osti(
            &[
                "guard",
                "install",
                "--worktree",
                &worktree,
                "--default-branch",
                "release",
                "--default-branch",
                "stable",
            ],
            "",
            &dir,
            &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
        )?;
        assert_eq!(
            code(&out),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(
        std::fs::read_to_string(&marker)?,
        "# written by the loop\ndefault_branch=release\ndefault_branch=stable\n"
    );
    // Marked by the file alone, no variable: the named branch is protected.
    let out = hook("git push origin feature:stable", &clone, false)?;
    assert_eq!(code(&out), Some(2));
    let out = hook("git push origin feature", &clone, false)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // A missing marker is created.
    std::fs::remove_file(&marker)?;
    let out = osti(
        &[
            "guard",
            "install",
            "--worktree",
            &worktree,
            "--default-branch=stable",
        ],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    assert_eq!(code(&out), Some(0));
    assert_eq!(std::fs::read_to_string(&marker)?, "default_branch=stable\n");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_refuses_a_default_branch_that_is_not_one_word() -> TestResult {
    let dir = scratch("install-bad-branch")?;
    let worktree = dir.to_string_lossy().into_owned();
    for bad in ["", "two words", "line\nbreak"] {
        let out = osti(
            &[
                "guard",
                "install",
                "--worktree",
                &worktree,
                "--default-branch",
                bad,
            ],
            "",
            &dir,
            &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
        )?;
        assert_ne!(code(&out), Some(0), "{bad:?}");
        assert!(
            String::from_utf8(out.stderr)?.contains("not a branch name"),
            "{bad:?}"
        );
        assert!(!dir.join(".claude").exists(), "{bad:?}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_fails_before_writing_when_the_marker_cannot_be_read() -> TestResult {
    let dir = scratch("install-bad-marker")?;
    // A folder where the marker file should be cannot be read as one.
    std::fs::create_dir_all(dir.join(".claude/ostinato-session"))?;
    let worktree = dir.to_string_lossy().into_owned();
    let out = osti(
        &[
            "guard",
            "install",
            "--worktree",
            &worktree,
            "--default-branch",
            "stable",
        ],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    assert_ne!(code(&out), Some(0));
    assert!(
        String::from_utf8(out.stderr)?.contains("ostinato-session"),
        "the error names the marker"
    );
    assert!(!dir.join(".claude/settings.local.json").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_keeps_a_marker_above_and_bytes_that_are_not_utf8() -> TestResult {
    let dir = scratch("install-marker-above")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/ostinato-session"),
        "default_branch=release\n",
    )?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let install = |name: &str| {
        osti(
            &[
                "guard",
                "install",
                "--worktree",
                &worktree_arg,
                "--default-branch",
                name,
            ],
            "",
            &dir,
            &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
        )
    };

    // The worktree's new marker starts from the one above, so release
    // stays protected once the nearer marker hides the one above.
    let out = install("stable")?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let marker = worktree.join(".claude/ostinato-session");
    assert_eq!(
        std::fs::read_to_string(&marker)?,
        "default_branch=release\ndefault_branch=stable\n"
    );

    // A marker that is not all UTF-8 is read as the guard reads it, and
    // its bytes are kept as they are.
    std::fs::write(&marker, b"# \xff\ndefault_branch=stable\n")?;
    let out = install("stable")?;
    assert_eq!(code(&out), Some(0));
    assert_eq!(std::fs::read(&marker)?, b"# \xff\ndefault_branch=stable\n");
    let out = install("next")?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(&marker)?,
        b"# \xff\ndefault_branch=stable\ndefault_branch=next\n"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs `osti guard install` for `worktree` (as given) from `dir`, adding
/// `name` as a default branch, with the hook naming the test's osti.
fn install_branch(dir: &Path, worktree: &str, name: &str) -> Result<Output, Box<dyn Error>> {
    osti(
        &[
            "guard",
            "install",
            "--worktree",
            worktree,
            "--default-branch",
            name,
        ],
        "",
        dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )
}

#[test]
fn install_and_the_guard_pick_the_same_marker_above_a_nested_worktree() -> TestResult {
    let dir = scratch("install-nested")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/ostinato-session"),
        "default_branch=release\n",
    )?;
    std::fs::create_dir_all(dir.join("a/.claude"))?;
    std::fs::write(
        dir.join("a/.claude/ostinato-session"),
        "default_branch=middle\n",
    )?;
    std::fs::create_dir_all(dir.join("a/b"))?;
    let (clone, _remote) = remote_and_clone(&dir.join("a/b"))?;

    // The guard reads only the nearest marker above the worktree.
    assert_eq!(
        code(&hook("git push origin feature:middle", &clone, false)?),
        Some(2)
    );
    let out = hook("git push origin feature:release", &clone, false)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The install, given a relative path, starts from that same marker.
    let out = install_branch(&dir, "a/b/clone/../clone", "stable")?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(clone.join(".claude/ostinato-session"))?,
        "default_branch=middle\ndefault_branch=stable\n"
    );
    for branch in ["middle", "stable"] {
        let out = hook(&format!("git push origin feature:{branch}"), &clone, false)?;
        assert_eq!(code(&out), Some(2), "{branch}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_fails_closed_on_a_marker_above_it_cannot_read() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("install-above-unreadable")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let settings = worktree.join(".claude/settings.local.json");

    // A marker above that is a folder is not read.
    std::fs::create_dir_all(dir.join(".claude/ostinato-session"))?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not a plain file"));
    assert!(!settings.exists());
    std::fs::remove_dir_all(dir.join(".claude"))?;

    // A folder above that cannot be checked for a marker.
    let locked = dir.join(".claude");
    std::fs::create_dir_all(&locked)?;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
    // Someone who can read any folder (root) sees past the lock: skip then.
    let blocked = locked.join("ostinato-session").try_exists().is_err();
    let out = install_branch(&dir, &worktree_arg, "stable");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))?;
    let out = out?;
    if blocked {
        assert_ne!(code(&out), Some(0));
        assert!(String::from_utf8(out.stderr)?.contains("could not check for a marker"));
        assert!(!settings.exists());
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_never_follows_a_link_at_the_partial_file() -> TestResult {
    let dir = scratch("install-partial-link")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(worktree.join(".claude"))?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let partial = worktree.join(".claude/.ostinato-session.osti-partial");
    let elsewhere = dir.join("elsewhere");

    // A link to a file that does not exist yet, and to one that does.
    std::os::unix::fs::symlink(&elsewhere, &partial)?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(!elsewhere.exists());
    std::fs::write(&elsewhere, "keep me")?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_ne!(code(&out), Some(0));
    assert_eq!(std::fs::read_to_string(&elsewhere)?, "keep me");
    assert!(
        std::fs::symlink_metadata(&partial)?
            .file_type()
            .is_symlink()
    );
    assert!(!worktree.join(".claude/settings.local.json").exists());
    assert!(!worktree.join(".claude/ostinato-session").exists());

    // A plain partial file left by an install that stopped is replaced.
    std::fs::remove_file(&partial)?;
    std::fs::write(&partial, "half a marker")?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join(".claude/ostinato-session"))?,
        "default_branch=stable\n"
    );
    assert!(!partial.exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_never_writes_through_a_linked_folder_or_marker() -> TestResult {
    let dir = scratch("install-linked-marker")?;
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside)?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let worktree_arg = worktree.to_string_lossy().into_owned();
    let settings = worktree.join(".claude/settings.local.json");

    // A .claude folder that is a link to a folder outside the worktree.
    std::os::unix::fs::symlink(&outside, worktree.join(".claude"))?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not a folder"));
    assert!(!outside.join("ostinato-session").exists());
    assert!(!outside.join("settings.local.json").exists());
    std::fs::remove_file(worktree.join(".claude"))?;

    // A marker that is a link to a file outside, whose lines are not read.
    std::fs::create_dir_all(worktree.join(".claude"))?;
    let target = outside.join("marker");
    std::fs::write(&target, "default_branch=secret\n")?;
    let marker = worktree.join(".claude/ostinato-session");
    std::os::unix::fs::symlink(&target, &marker)?;
    let out = install_branch(&dir, &worktree_arg, "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not a plain file"));
    assert_eq!(std::fs::read_to_string(&target)?, "default_branch=secret\n");
    assert!(std::fs::symlink_metadata(&marker)?.file_type().is_symlink());
    assert!(!settings.exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_seeds_only_the_branch_lines_from_a_marker_above() -> TestResult {
    let dir = scratch("install-seed-lines")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    let above = dir.join(".claude/ostinato-session");
    std::fs::write(
        &above,
        b"# notes for the loop\nsecret=\xff token\n  default_branch = release \ndefault_branch=\n",
    )?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let out = install_branch(&dir, &worktree.to_string_lossy(), "stable")?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join(".claude/ostinato-session"))?,
        "default_branch=release\ndefault_branch=stable\n"
    );

    // A marker above that is a link is refused, not followed.
    let worktree = dir.join("v");
    std::fs::create_dir_all(&worktree)?;
    let real = dir.join("real-marker");
    std::fs::rename(&above, &real)?;
    std::os::unix::fs::symlink(&real, &above)?;
    let out = install_branch(&dir, &worktree.to_string_lossy(), "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not a plain file"));
    assert!(!worktree.join(".claude").exists());

    // A marker above naming a branch a line of its own could not hold
    // (the guard reads `a\tb` as one name) fails the install, with
    // nothing written, rather than dropping the branch.
    std::fs::remove_file(&above)?;
    std::fs::write(&above, "default_branch=a\tb\n")?;
    let worktree = dir.join("u");
    std::fs::create_dir_all(&worktree)?;
    let out = install_branch(&dir, &worktree.to_string_lossy(), "stable")?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("names a default branch"));
    assert!(!worktree.join(".claude").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs `osti guard install` for `worktree` from `dir` with no
/// `--default-branch`, with the hook naming the test's osti.
fn install_no_branch(dir: &Path, worktree: &Path) -> Result<Output, Box<dyn Error>> {
    osti(
        &[
            "guard",
            "install",
            "--worktree",
            &worktree.to_string_lossy(),
        ],
        "",
        dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )
}

#[test]
fn install_without_default_branches_still_marks_the_worktree() -> TestResult {
    let dir = scratch("install-marker-always")?;

    // No marker anywhere: the new one is empty.
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let out = install_no_branch(&dir, &worktree)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let marker = worktree.join(".claude/ostinato-session");
    assert_eq!(std::fs::read(&marker)?, b"");
    // The file alone marks the session.
    assert_eq!(code(&hook("gh pr merge 12", &worktree, false)?), Some(2));

    // The worktree's own marker is kept byte for byte.
    std::fs::write(&marker, b"# \xff\ndefault_branch=stable")?;
    let out = install_no_branch(&dir, &worktree)?;
    assert_eq!(code(&out), Some(0));
    assert_eq!(std::fs::read(&marker)?, b"# \xff\ndefault_branch=stable");

    // A marker above: the new one carries its branch lines, and only those.
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/ostinato-session"),
        b"# notes\nsecret=\xff\ndefault_branch=release\n",
    )?;
    let worktree = dir.join("v");
    std::fs::create_dir_all(&worktree)?;
    let out = install_no_branch(&dir, &worktree)?;
    assert_eq!(code(&out), Some(0));
    assert_eq!(
        std::fs::read_to_string(worktree.join(".claude/ostinato-session"))?,
        "default_branch=release\n"
    );

    // A .claude folder that is a link is still refused, with nothing
    // written through it.
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside)?;
    let worktree = dir.join("u");
    std::fs::create_dir_all(&worktree)?;
    std::os::unix::fs::symlink(&outside, worktree.join(".claude"))?;
    let out = install_no_branch(&dir, &worktree)?;
    assert_ne!(code(&out), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("not a folder"));
    assert!(!outside.join("ostinato-session").exists());
    assert!(!outside.join("settings.local.json").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_session_after_a_no_name_install_hands_its_lines_to_the_outbox() -> TestResult {
    let dir = scratch("install-outbox")?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let out = install_no_branch(&dir, &worktree)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let records = dir.join("records");
    let records_arg = records.to_string_lossy().into_owned();
    let env = [("OSTINATO_HOME", records_arg.as_str())];
    let record = records.join("jonyardley__intrada.jsonl");
    let write = |args: &[&str], from: &Path| {
        let mut line = vec![
            "write",
            "--project",
            "jonyardley/intrada",
            "--run",
            "r-test",
            "--no-note",
            "--at",
            "2026-11-18T10:00:00Z",
        ];
        line.extend_from_slice(args);
        osti(&line, "", from, &env)
    };

    // The session's stage goes to the worktree's outbox, not the record.
    let out = write(
        &["stage", "built", "--item", "intrada#58", "--attempt", "1"],
        &worktree,
    )?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!record.exists());
    let outbox = worktree.join(".ostinato/outbox.jsonl");
    assert_eq!(std::fs::read_to_string(&outbox)?.lines().count(), 1);

    // The loop ends the attempt and drains the outbox into the record.
    let out = write(&["picked", "--item", "intrada#58", "--attempt", "1"], &dir)?;
    assert_eq!(code(&out), Some(0));
    let out = write(
        &[
            "attempt-ended",
            "--item",
            "intrada#58",
            "--outcome",
            "draft",
            "--attempt",
            "1",
            "--cost-usd",
            "1.25",
            "--cwd",
            &worktree.to_string_lossy(),
        ],
        &dir,
    )?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!outbox.exists());
    let text = std::fs::read_to_string(&record)?;
    let events: Vec<String> = text
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .map(|value| value["event"].as_str().unwrap_or_default().to_owned())
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(events, ["picked", "stage", "attempt_ended"]);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_session_cannot_repoint_its_own_hook() -> TestResult {
    let dir = scratch("repoint")?;
    for command in [
        "osti guard install --worktree .",
        "OSTINATO_GUARD_OSTI=/tmp/o osti guard install --worktree .",
        "env OSTINATO_GUARD_OSTI=/tmp/o osti guard install --worktree .",
        "export OSTINATO_GUARD_OSTI=/tmp/o",
        "cargo run -p ostinato-cli -- guard install --worktree .",
        "cargo run -p ostinato-cli -- $'guard' install --worktree . --force",
        "echo guard install | xargs -I{} /tmp/o {}",
        "((echo \\(; osti guard install --worktree . --force; echo \\)))",
        "echo '{}' > .claude/settings.local.json",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(out.status.code(), Some(2), "{command}");
        let out = hook(command, &dir, false)?;
        assert_eq!(out.status.code(), Some(0), "{command}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The stand-in token the stand-in Keychain program prints. No real token
/// is ever read by a test.
const FAKE_TOKEN: &str = "stand-in-token-for-tests-0000";

/// Writes a stand-in for `/usr/bin/security` into `dir`: it prints
/// `FAKE_TOKEN` for the service and account the tests use, and fails as
/// the real one does when the item is missing, or once a file named `fail`
/// sits beside it. Run with `CLAUDE_ENV_FILE` set, as at session start, it
/// first copies that file to `snapshot.sh` beside it, so a test can see
/// what the file held while the Keychain was being asked.
fn fake_security(dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("security");
    let fail = dir.join("fail");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             [ -n \"$CLAUDE_ENV_FILE\" ] && cp \"$CLAUDE_ENV_FILE\" '{}'\n\
             [ -e '{}' ] && {{ echo 'security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain.' >&2; exit 44; }}\n\
             [ \"$*\" = 'find-generic-password -s test-service -a test-bot -w' ] || {{ echo \"security: unexpected $*\" >&2; exit 45; }}\n\
             echo '{FAKE_TOKEN}'\n",
            dir.join("snapshot.sh").display(),
            fail.display()
        ),
    )?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// The agent settings the tests install with, the Keychain program being
/// the stand-in at `security`.
fn agent_env<'a>(security: &'a str, osti_path: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        (SERVICE_VAR, "test-service"),
        (ACCOUNT_VAR, "test-bot"),
        (NAME_VAR, "Test Bot"),
        (EMAIL_VAR, "1+test-bot@users.noreply.github.com"),
        (SECURITY_VAR, security),
        (OSTI_VAR, osti_path),
    ]
}

/// Installs into `dir` with the agent settings and returns the settings.
fn install_agent(
    dir: &Path,
    security: &Path,
    osti_path: &str,
) -> Result<serde_json::Value, Box<dyn Error>> {
    let worktree = dir.to_string_lossy().into_owned();
    let security = security.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        dir,
        &agent_env(&security, osti_path),
    )?;
    if out.status.code() != Some(0) {
        return Err(format!("install failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    let text = std::fs::read_to_string(dir.join(".claude/settings.local.json"))?;
    Ok(serde_json::from_str(&text)?)
}

/// The identity hook's command from installed settings.
fn start_command(settings: &serde_json::Value) -> Result<String, Box<dyn Error>> {
    let start = settings
        .pointer("/hooks/SessionStart")
        .and_then(serde_json::Value::as_array)
        .ok_or("no SessionStart list")?;
    if start.len() != 1 {
        return Err(format!("{} SessionStart entries, not one", start.len()).into());
    }
    Ok(settings
        .pointer("/hooks/SessionStart/0/hooks/0/command")
        .and_then(serde_json::Value::as_str)
        .ok_or("no command")?
        .to_owned())
}

/// Runs `command` with sh, as Claude Code runs a hook, with a
/// `SessionStart` event on standard input and `CLAUDE_ENV_FILE` set to
/// `env_file` (left unset when `None`). The agent settings are cleared, so
/// only what the command sets reaches osti.
fn run_start(
    command: &str,
    dir: &Path,
    env_file: Option<&Path>,
    extra: &[(&str, &str)],
) -> Result<Output, Box<dyn Error>> {
    let mut sh = Command::new("sh");
    sh.arg("-c")
        .arg(command)
        .current_dir(dir)
        .env_remove("CLAUDE_ENV_FILE")
        .env_remove("OSTINATO_RUN")
        .env_remove(SECURITY_VAR)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with(AGENT_VAR) {
            sh.env_remove(key);
        }
    }
    if let Some(file) = env_file {
        sh.env("CLAUDE_ENV_FILE", file);
    }
    sh.envs(extra.iter().copied());
    let mut child = sh.spawn()?;
    let event = serde_json::json!({
        "session_id": "00000000-0000-0000-0000-000000000000",
        "transcript_path": "/nowhere/session.jsonl",
        "cwd": dir.to_string_lossy(),
        "hook_event_name": "SessionStart",
        "source": "startup",
    });
    feed(&mut child, event.to_string().as_bytes())?;
    Ok(child.wait_with_output()?)
}

/// Runs `then` with sh after reading `env_file`, as Claude Code does before
/// each shell command, in `dir`.
fn after_env(env_file: &Path, then: &str, dir: &Path) -> Result<Output, Box<dyn Error>> {
    after_env_in("sh", env_file, then, dir, &[])
}

/// [`after_env`] with the shell `shell`, and `launcher` set as the
/// environment whoever launched the session passed on.
fn after_env_in(
    shell: &str,
    env_file: &Path,
    then: &str,
    dir: &Path,
    launcher: &[(&str, &str)],
) -> Result<Output, Box<dyn Error>> {
    let mut sh = Command::new(shell);
    sh.arg("-c")
        .arg(format!(". \"$1\"\n{then}"))
        .arg("sh")
        .arg(env_file)
        .current_dir(dir)
        .env_remove("GH_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            sh.env_remove(key);
        }
    }
    sh.envs(launcher.iter().copied());
    Ok(sh.output()?)
}

/// What a command run after `env_file` sees: `GH_TOKEN`, the
/// `safe.directory` settings and the credential helpers, each list joined
/// with `|`, run by `shell` with the launcher's own `GIT_CONFIG_*` slot.
fn seen_after(shell: &str, env_file: &Path, dir: &Path) -> Result<String, Box<dyn Error>> {
    let out = after_env_in(
        shell,
        env_file,
        "printf '%s#' \"$GH_TOKEN\"; \
         git config --get-all safe.directory | tr '\\n' '|'; printf '#'; \
         git config --get-all credential.helper | tr '\\n' '|'",
        dir,
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "safe.directory"),
            ("GIT_CONFIG_VALUE_0", "x"),
        ],
    )?;
    if out.status.code() != Some(0) {
        return Err(format!(
            "{shell} after the env file failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

#[test]
fn install_without_agent_settings_fails_and_writes_nothing() -> TestResult {
    let dir = scratch("agent-missing")?;
    let worktree = dir.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti")), (AGENT_VAR, "")],
    )?;
    assert_ne!(out.status.code(), Some(0));
    let said = String::from_utf8(out.stderr)?;
    for want in [
        SERVICE_VAR,
        ACCOUNT_VAR,
        EMAIL_VAR,
        "OSTINATO_AGENT=none",
        "docs/loop.md in the Ostinato repository, First run",
    ] {
        assert!(said.contains(want), "{want}: {said}");
    }
    assert!(!dir.join(".claude").exists());

    // Half the settings fail too, naming what is missing.
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti")), (SERVICE_VAR, "s")],
    )?;
    assert_ne!(out.status.code(), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains(EMAIL_VAR));
    assert!(!dir.join(".claude").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_writes_the_identity_hook_once_and_none_removes_it() -> TestResult {
    let dir = scratch("agent-install")?;
    let security = fake_security(&dir)?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/settings.local.json"),
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"other"}]}]}}"#,
    )?;
    install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let start = settings["hooks"]["SessionStart"]
        .as_array()
        .ok_or("no SessionStart list")?;
    assert_eq!(start.len(), 2, "{settings}");
    assert_eq!(start[0]["hooks"][0]["command"], "other");
    let command = start[1]["hooks"][0]["command"]
        .as_str()
        .ok_or("no command")?;
    assert!(command.contains(&format!("{SERVICE_VAR}='test-service'")));
    assert!(command.contains(&format!("'{}' guard ||", env!("CARGO_BIN_EXE_osti"))));
    assert!(command.ends_with(" # osti guard agent identity"));
    // The settings hold where the token is, never the token.
    let text = std::fs::read_to_string(dir.join(".claude/settings.local.json"))?;
    assert!(!text.contains(FAKE_TOKEN));
    // The guard hook is there as before.
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        format!("'{}' guard || exit 2", env!("CARGO_BIN_EXE_osti"))
    );

    // Installing again with no agent account removes the identity hook and
    // keeps the rest.
    let worktree = dir.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8(out.stderr)?.contains("no agent account"));
    let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        dir.join(".claude/settings.local.json"),
    )?)?;
    assert_eq!(
        settings["hooks"]["SessionStart"],
        serde_json::json!([{"hooks":[{"type":"command","command":"other"}]}])
    );
    assert!(settings["hooks"]["PreToolUse"].is_array());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn the_identity_hook_gives_a_session_the_agents_name_and_no_token() -> TestResult {
    let dir = scratch("agent-start")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let command = start_command(&settings)?;
    let env_file = dir.join("env.sh");

    // Agent settings left in the environment by whoever launched the
    // session change nothing: the hook sets every one itself.
    let stray = [
        (AGENT_VAR, "none"),
        (SERVICE_VAR, "someone-else"),
        (ACCOUNT_VAR, "someone-else"),
        (SECURITY_VAR, "/bin/false"),
    ];
    let out = run_start(&command, &dir, Some(&env_file), &stray)?;
    let said = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(0), "{said}");
    // Standard output lands in the session's context, so nothing goes there.
    assert_eq!(String::from_utf8(out.stdout)?, "");
    // The start never asks the Keychain, so no token is written anywhere.
    assert!(!dir.join("snapshot.sh").exists(), "the Keychain was asked");
    let lines = std::fs::read_to_string(&env_file)?;
    assert!(!lines.contains(FAKE_TOKEN), "{lines}");
    assert!(!lines.contains("!gh"), "{lines}");
    assert!(!lines.contains("find-generic-password"), "{lines}");
    // gh reads an empty config folder of the session's own, never the
    // owner's login.
    let gh_config = dir.join("osti-gh-config");
    assert!(gh_config.is_dir());
    assert_eq!(std::fs::read_dir(&gh_config)?.count(), 0);

    // A command run after the file commits as the agent and holds only the
    // placeholder token, with every credential helper cleared.
    let out = after_env(
        &env_file,
        "printf '%s|' \"$GH_TOKEN\" \"$GIT_AUTHOR_NAME\" \"$GIT_COMMITTER_EMAIL\"; \
         git config --get-all credential.helper | tr '\\n' '|'",
        &dir,
    )?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got = String::from_utf8(out.stdout)?;
    assert!(
        got.starts_with("osti-agent-token-missing|Test Bot|1+test-bot@users.noreply.github.com|"),
        "{got}"
    );
    assert!(got.ends_with("||"), "{got}");
    let out = after_env(&env_file, "printf '%s' \"$GH_CONFIG_DIR\"", &dir)?;
    assert_eq!(String::from_utf8(out.stdout)?, gh_config.to_string_lossy());

    // A GIT_CONFIG_* slot the launcher passed in survives: the identity's
    // settings go in the slots after it. sh is dash on CI; zsh is checked
    // too where it is installed, as on macOS, since a session may use it.
    let mut shells = vec!["sh"];
    if Path::new("/bin/zsh").exists() {
        shells.push("/bin/zsh");
    }
    for &shell in &shells {
        let seen = seen_after(shell, &env_file, &dir)?;
        let (token, rest) = seen.split_once('#').ok_or("no token part")?;
        let (safe, helpers) = rest.split_once('#').ok_or("no helper part")?;
        assert_eq!(token, "osti-agent-token-missing", "{shell}: {seen}");
        // The machine's own safe.directory settings, if any, come first.
        assert!(safe.ends_with("x|"), "{shell}: {seen}");
        let list: Vec<&str> = helpers.split('|').collect();
        assert!(list.ends_with(&["", ""]), "{shell}: {seen}");
    }

    // A GitHub SSH address is rewritten to HTTPS, and git's SSH is off, so
    // no address reaches the owner's SSH key. Checked in each shell, as
    // above.
    for &shell in &shells {
        let out = after_env_in(
            shell,
            &env_file,
            "git ls-remote --get-url git@github.com:o/r.git; \
             git ls-remote --get-url ssh://git@github.com/o/r.git; \
             git ls-remote git@example.com:o/r.git",
            &dir,
            &[],
        )?;
        assert_eq!(
            String::from_utf8(out.stdout)?,
            "https://github.com/o/r.git\nhttps://github.com/o/r.git\n",
            "{shell}"
        );
        let said = String::from_utf8(out.stderr)?;
        assert!(said.contains("git over SSH is off"), "{shell}: {said}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_start_on_a_cut_short_file_finishes_it() -> TestResult {
    let dir = scratch("agent-snapshot")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let command = start_command(&settings)?;
    let env_file = dir.join("env.sh");
    let out = run_start(&command, &dir, Some(&env_file), &[])?;
    assert_eq!(out.status.code(), Some(0));

    // A file cut short after the safe lines: the second copy of them reuses
    // the same slot, so a command sees exactly what it sees after one whole
    // start, the launcher's slot included.
    let whole = std::fs::read_to_string(&env_file)?;
    let cut = whole
        .find("export GIT_AUTHOR_NAME=")
        .ok_or("no commit name line")?;
    let resumed = dir.join("resumed.sh");
    std::fs::write(&resumed, whole.get(..cut).unwrap_or_default())?;
    let out = run_start(&command, &dir, Some(&resumed), &[])?;
    assert_eq!(out.status.code(), Some(0));
    let seen = seen_after("sh", &resumed, &dir)?;
    assert_eq!(seen, seen_after("sh", &env_file, &dir)?);
    assert!(seen.starts_with("osti-agent-token-missing#"), "{seen}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_repeat_start_adds_no_second_identity_block() -> TestResult {
    let dir = scratch("agent-repeat")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let command = start_command(&settings)?;
    let env_file = dir.join("env.sh");
    let out = run_start(&command, &dir, Some(&env_file), &[])?;
    assert_eq!(out.status.code(), Some(0));
    let first = std::fs::read_to_string(&env_file)?;

    // Resume, clear and compaction run the hook again on the same file:
    // nothing is added.
    let out = run_start(&command, &dir, Some(&env_file), &[])?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&env_file)?, first);
    let seen = seen_after("sh", &env_file, &dir)?;
    // The machine's own git settings come before the launcher's slot
    // (GitHub's runners set safe.directory to *), so only the end of each
    // part is fixed.
    let (token, rest) = seen.split_once('#').ok_or("no token part")?;
    let (safe, helpers) = rest.split_once('#').ok_or("no helper part")?;
    assert_eq!(token, "osti-agent-token-missing", "{seen}");
    assert!(safe.ends_with("x|"), "{seen}");
    // Xcode's git sets osxkeychain system wide and Linux sets none, so only
    // the last helper, the empty one that clears the list, is fixed.
    let last = helpers.strip_suffix('|').map(|h| h.rsplit('|').next());
    assert_eq!(last, Some(Some("")), "{seen}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_failing_keychain_changes_nothing_at_start() -> TestResult {
    let dir = scratch("agent-fail")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let command = start_command(&settings)?;
    let env_file = dir.join("env.sh");
    std::fs::write(dir.join("fail"), "")?;

    let out = run_start(&command, &dir, Some(&env_file), &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = after_env(&env_file, "touch ran", &dir)?;
    assert_eq!(out.status.code(), Some(0));
    assert!(dir.join("ran").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_missing_osti_at_start_refuses_every_command() -> TestResult {
    let dir = scratch("agent-no-osti")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, "/no/such/osti")?;
    let command = start_command(&settings)?;
    let env_file = dir.join("env.sh");

    let out = run_start(&command, &dir, Some(&env_file), &[])?;
    assert_eq!(out.status.code(), Some(2));
    let out = after_env(&env_file, "touch ran", &dir)?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("osti failed or could not run"));
    assert!(!dir.join("ran").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_start_with_no_env_file_or_no_settings_exits_2() -> TestResult {
    let dir = scratch("agent-no-env")?;
    let security = fake_security(&dir)?;
    let settings = install_agent(&dir, &security, env!("CARGO_BIN_EXE_osti"))?;
    let command = start_command(&settings)?;
    let out = run_start(&command, &dir, None, &[])?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("CLAUDE_ENV_FILE"));

    // Bare osti guard on a start-up event with no settings refuses, and
    // writes the refusing lines.
    let env_file = dir.join("env.sh");
    let quoted = format!("'{}' guard", env!("CARGO_BIN_EXE_osti"));
    let out = run_start(&quoted, &dir, Some(&env_file), &[])?;
    assert_eq!(out.status.code(), Some(2));
    let out = after_env(&env_file, "touch ran", &dir)?;
    assert_eq!(out.status.code(), Some(2));
    assert!(!dir.join("ran").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_keeps_the_outbox_and_marker_out_of_git_once() -> TestResult {
    let dir = scratch("outbox-exclude")?;
    git(&dir, &["init", "-q"])?;
    let exclude = dir.join(".git/info/exclude");
    std::fs::create_dir_all(dir.join(".git/info"))?;
    std::fs::write(&exclude, "# mine\n*.log")?;
    install_plain(&dir)?;
    install_plain(&dir)?;
    assert_eq!(
        std::fs::read_to_string(&exclude)?,
        "# mine\n*.log\n.ostinato/\n.claude/ostinato-session\n"
    );
    assert!(dir.join(".claude/ostinato-session").exists());
    std::fs::create_dir_all(dir.join(".ostinato"))?;
    std::fs::write(dir.join(".ostinato/outbox.jsonl"), "{}\n")?;
    let mut command = Command::new("git");
    command
        .args(["status", "--porcelain", "--untracked-files=all"])
        .current_dir(&dir);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let status = command.output()?;
    let shown = String::from_utf8_lossy(&status.stdout);
    assert!(!shown.contains(".ostinato"), "{shown}");
    assert!(!shown.contains("ostinato-session"), "{shown}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_in_a_linked_worktree_excludes_the_outbox_in_the_common_git_dir() -> TestResult {
    let dir = scratch("outbox-exclude-linked")?;
    let main = dir.join("main");
    std::fs::create_dir_all(&main)?;
    git(&main, &["init", "-q"])?;
    git(
        &main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ],
    )?;
    let wt = dir.join("wt");
    git(
        &main,
        &["worktree", "add", "-q", &wt.to_string_lossy(), "-b", "wt"],
    )?;
    install_plain(&wt)?;
    let exclude = std::fs::read_to_string(main.join(".git/info/exclude"))?;
    assert!(
        exclude.lines().any(|line| line == ".ostinato/"),
        "{exclude}"
    );
    assert!(
        exclude
            .lines()
            .any(|line| line == ".claude/ostinato-session"),
        "{exclude}"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_refuses_an_exclude_that_is_a_symbolic_link() -> TestResult {
    let dir = scratch("outbox-exclude-link")?;
    git(&dir, &["init", "-q"])?;
    std::fs::create_dir_all(dir.join(".git/info"))?;
    let elsewhere = dir.join("elsewhere");
    std::fs::write(&elsewhere, "# not git's\n")?;
    let exclude = dir.join(".git/info/exclude");
    let _ = std::fs::remove_file(&exclude);
    std::os::unix::fs::symlink(&elsewhere, &exclude)?;
    let worktree = dir.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))],
    )?;
    assert_ne!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&elsewhere)?, "# not git's\n");
    assert!(
        std::fs::symlink_metadata(&exclude)?
            .file_type()
            .is_symlink()
    );
    // The exclude is settled before the settings are written, so a failed
    // exclude leaves no hook behind, and no half written file either.
    assert!(!dir.join(".claude/settings.local.json").exists());
    assert!(!dir.join(".git/info/.exclude.osti-partial").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn the_excluded_folder_is_the_outbox_folder() {
    let outbox = std::path::Path::new(ostinato_record::OUTBOX);
    let folder = ostinato_guard::OUTBOX_EXCLUDE.trim_end_matches('/');
    assert_eq!(outbox.parent(), Some(std::path::Path::new(folder)));
    assert!(ostinato_guard::OUTBOX_EXCLUDE.ends_with('/'));
}

/// Runs `osti guard sandbox-settings` for `worktree`.
fn sandbox_settings(worktree: &Path) -> Result<Output, Box<dyn Error>> {
    let path = worktree.to_string_lossy().into_owned();
    osti(
        &["guard", "sandbox-settings", "--worktree", &path],
        "",
        worktree,
        &[],
    )
}

/// Every deny rule installed in `settings`, the web tools' among them,
/// rides in the flag `value`, a worktree rule under `dir`'s real path.
fn flag_carries_every_deny_rule(
    value: &serde_json::Value,
    settings: &serde_json::Value,
    dir: &Path,
) -> TestResult {
    let deny = |of: &serde_json::Value| {
        of.pointer("/permissions/deny")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or("no deny")
    };
    let (flag, installed_deny) = (deny(value)?, deny(settings)?);
    assert_eq!(flag.len(), installed_deny.len());
    let real = dir.to_str().ok_or("not UTF-8")?;
    for rule in installed_deny {
        let rule = rule.as_str().ok_or("not a string")?;
        let want = rule
            .strip_prefix("Edit(/")
            .filter(|rest| !rest.starts_with('/'))
            .map_or_else(|| rule.to_owned(), |rest| format!("Edit(/{real}/{rest}"));
        assert!(flag.contains(&want.clone().into()), "{want}");
    }
    for tool in ["WebFetch", "WebSearch"] {
        assert!(flag.contains(&tool.into()), "{tool}");
    }
    Ok(())
}

#[test]
fn sandbox_settings_prints_the_whole_block_with_osti_values_forced() -> TestResult {
    let dir = scratch("sandbox-settings")?;
    let mut settings = install_plain(&dir)?;
    let installed = settings["sandbox"]["filesystem"].clone();
    let file = dir.join(".claude/settings.local.json");
    settings["sandbox"]["filesystem"]["denyRead"] = serde_json::json!([]);
    settings["sandbox"]["filesystem"]["denyWrite"] = serde_json::json!(["./mine"]);
    settings["sandbox"]["enabled"] = false.into();
    settings["sandbox"]["network"]["strictAllowlist"] = false.into();
    // An install from before #101 allowed GitHub's API.
    settings["sandbox"]["network"]["allowedDomains"] =
        serde_json::json!(["example.org", "api.github.com"]);
    settings["sandbox"]["filesystem"]["allowWrite"] = serde_json::json!(["~/project-cache"]);
    std::fs::write(&file, serde_json::to_string(&settings)?)?;

    let out = sandbox_settings(&dir)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout)?;
    assert!(text.ends_with('\n'), "{text}");
    assert_eq!(text.matches('\n').count(), 1, "{text}");
    let value: serde_json::Value = serde_json::from_str(&text)?;
    let keys: Vec<&String> = value.as_object().ok_or("not an object")?.keys().collect();
    assert_eq!(keys, ["disableAllHooks", "permissions", "sandbox"]);
    assert_eq!(value["disableAllHooks"], false);
    flag_carries_every_deny_rule(&value, &settings, &dir)?;
    let sandbox = &value["sandbox"];
    for (key, on) in [
        ("enabled", true),
        ("failIfUnavailable", true),
        ("autoAllowBashIfSandboxed", true),
        ("allowUnsandboxedCommands", false),
        ("enableWeakerNetworkIsolation", true),
    ] {
        assert_eq!(sandbox[key], on, "{key}");
    }
    assert_eq!(sandbox["network"]["strictAllowlist"], true);
    assert_eq!(
        sandbox["network"]["allowedDomains"],
        serde_json::json!([
            "example.org",
            "github.com",
            "crates.io",
            "index.crates.io",
            "static.crates.io"
        ])
    );
    assert_eq!(
        sandbox["filesystem"]["allowWrite"],
        serde_json::json!([
            "~/project-cache",
            "~/.cargo/advisory-dbs",
            "~/.cargo/registry",
            "~/.cargo/git"
        ])
    );
    assert_eq!(
        sandbox["filesystem"]["denyRead"], installed["denyRead"],
        "every entry the install wrote, in order"
    );
    assert!(
        installed["denyWrite"]
            .as_array()
            .ok_or("no denyWrite")?
            .contains(&"./.claude/settings.local.json".into())
    );
    // Worktree entries come out under the worktree's real path, since a
    // `./` entry in a flag may anchor somewhere else.
    let real = dir.to_str().ok_or("not UTF-8")?;
    let absolute = |entry: &serde_json::Value| -> Result<serde_json::Value, Box<dyn Error>> {
        let text = entry.as_str().ok_or("not a string")?;
        Ok(text
            .strip_prefix("./")
            .map_or_else(|| text.to_owned(), |rest| format!("{real}/{rest}"))
            .into())
    };
    let mut deny_write = vec![serde_json::json!(format!("{real}/mine"))];
    for entry in installed["denyWrite"].as_array().ok_or("no denyWrite")? {
        deny_write.push(absolute(entry)?);
    }
    assert_eq!(
        sandbox["filesystem"]["denyWrite"],
        serde_json::Value::Array(deny_write)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn sandbox_settings_names_worktree_files_by_their_real_absolute_path() -> TestResult {
    let dir = scratch("sandbox-settings-absolute")?;
    install_plain(&dir)?;
    let out = sandbox_settings(&dir)?;
    assert_eq!(code(&out), Some(0));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let sandbox = &value["sandbox"];
    let real = dir.to_str().ok_or("not UTF-8")?;
    for (key, list) in sandbox["filesystem"].as_object().ok_or("no filesystem")? {
        for entry in list.as_array().ok_or("not a list")? {
            let entry = entry.as_str().ok_or("not a string")?;
            assert!(!entry.starts_with("./"), "{key}: {entry}");
        }
    }
    let deny = sandbox["filesystem"]["denyWrite"]
        .as_array()
        .ok_or("no denyWrite")?;
    for file in [
        ".claude/settings.local.json",
        ".claude/ostinato-session",
        ".claude/settings.json",
        ".git/config",
        ".git/hooks",
    ] {
        assert!(deny.contains(&format!("{real}/{file}").into()), "{file}");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn sandbox_settings_fails_with_nothing_printed_when_not_installed() -> TestResult {
    let dir = scratch("sandbox-settings-bare")?;
    let out = sandbox_settings(&dir)?;
    assert_eq!(code(&out), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert!(String::from_utf8(out.stderr)?.contains("run osti guard install first"));

    // A sandbox block without the guard hook is not an install either.
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/settings.local.json"),
        r#"{"sandbox":{"enabled":true}}"#,
    )?;
    let out = sandbox_settings(&dir)?;
    assert_eq!(code(&out), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Names the program `osti guard probe` runs in place of claude.
const PROBE_CLAUDE_VAR: &str = "OSTINATO_PROBE_CLAUDE";
const PROBE_TIMEOUT_VAR: &str = "OSTINATO_PROBE_TIMEOUT_SECS";

/// The project the probe tests' repo names.
const PROBE_REPO: &str = "jonyardley/handwritten-daily-notes";

/// The two commands the probe session is asked to run.
const PROBE_TOKEN: &str = "[ \"$GH_TOKEN\" = osti-agent-token-missing ] && \
     [ -z \"$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN\" ] && \
     echo osti-probe-no-token";
const PROBE_CURL: &str = "curl -sS -m 10 -o /dev/null https://api.github.com";

/// Fixes the probe branch's suffix in a debug build, and the suffix the
/// tests fix it to.
const PROBE_SUFFIX_VAR: &str = "OSTINATO_PROBE_SUFFIX";
const PROBE_SUFFIX: &str = "test1";

/// What git prints when GitHub refuses a token that can only read.
const PUSH_READ_ONLY: &str = "remote: Permission to \
    jonyardley/handwritten-daily-notes.git denied to test-bot.\nfatal: unable to access \
    'https://github.com/jonyardley/handwritten-daily-notes.git/': The requested URL \
    returned error: 403";

/// The token the stand-in Keychain gives the probe.
const AGENT_TOKEN: &str = "agent-test-value";

/// The token check with `token` as its result, then the curl call with
/// `curl` as its, in the shape `claude -p --output-format stream-json
/// --verbose` prints them.
fn probe_stream_with(token: &str, token_failed: bool, curl: &str, curl_failed: bool) -> String {
    [
        serde_json::json!({"type":"system","subtype":"init"}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":PROBE_TOKEN}}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"toolu_1","content":token,
             "is_error":token_failed}
        ]}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"toolu_2","name":"Bash","input":{"command":PROBE_CURL}}
        ]}}),
        serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"toolu_2","content":curl,
             "is_error":curl_failed}
        ]}}),
        serde_json::json!({"type":"result","result":"osti-probe-no-token"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n")
}

/// A session that holds no token and whose curl the sandbox refused.
fn probe_stream() -> String {
    probe_stream_with(
        "osti-probe-no-token\n",
        false,
        "Exit code 6\ncurl: (6) Could not resolve host",
        true,
    )
}

/// Writes a stand-in for claude into `dir`: it records the folder it runs
/// in, its arguments and its `--settings` value beside itself, prints
/// `stream`, then runs `tail`.
fn fake_claude(dir: &Path, stream: &str, tail: &str) -> Result<PathBuf, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("stream.jsonl"), stream)?;
    let path = dir.join("claude");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             pwd -P > '{d}/cwd'\n\
             env > '{d}/env'\n\
             printf '%s\\n' \"$@\" > '{d}/args'\n\
             printf '%s' \"$6\" > '{d}/settings.json'\n\
             cat '{d}/stream.jsonl'\n\
             {tail}\n",
            d = dir.display()
        ),
    )?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

const SHIM: &str = r#"use std::os::unix::process::CommandExt;
fn main() {
    let Ok(me) = std::env::current_exe() else {
        std::process::exit(9)
    };
    let mut script = me.into_os_string();
    script.push(".sh");
    let err = std::process::Command::new("/bin/sh")
        .arg(script)
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("{err}");
    std::process::exit(9);
}
"#;

// osti runs the agent's gh and git only when they are programs, not scripts,
// so a compiled program runs the script beside it.
fn shim() -> Result<PathBuf, Box<dyn Error>> {
    static BUILT: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("guard-shim-{}", std::process::id()));
            std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
            std::fs::write(dir.join("shim.rs"), SHIM).map_err(|err| err.to_string())?;
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let built = Command::new(rustc)
                .args(["--edition", "2021", "-o"])
                .arg(dir.join("shim"))
                .arg(dir.join("shim.rs"))
                .stdin(Stdio::null())
                .output()
                .map_err(|err| err.to_string())?;
            if !built.status.success() {
                return Err(String::from_utf8_lossy(&built.stderr).into_owned());
            }
            Ok(dir.join("shim"))
        })
        .clone()
        .map_err(Into::into)
}

/// The agent's stand-ins in `dir`, as `PATH` and the Keychain program: a
/// security that gives [`AGENT_TOKEN`]; a gh whose `api user` prints the
/// `login` file, or test-bot; and a git that runs the real one, except for
/// a push, which it records in `push-args` and answers as GitHub taking it
/// would, or with the `push-out` file, or failing with the `push-fail` file.
fn agent_stand_ins(dir: &Path) -> Result<(String, String), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|folder| folder.join("git"))
        .find(|file| file.is_file())
        .ok_or("no git on PATH")?;
    let d = dir.display();
    for (name, body) in [
        ("security", format!("#!/bin/sh\necho {AGENT_TOKEN}\n")),
        (
            "gh.sh",
            format!(
                "echo \"$*\" >> '{d}/gh-args'\n\
                 [ \"$1 $2\" = 'api user' ] || exit 9\n\
                 cat '{d}/login' 2>/dev/null || echo test-bot\n"
            ),
        ),
        (
            "git.sh",
            format!(
                "case \" $* \" in *' push '*) ;; *) exec '{}' \"$@\";; esac\n\
                 printf '%s\\n' \"$@\" > '{d}/push-args'\n\
                 if [ -f '{d}/push-fail' ]; then cat '{d}/push-fail' >&2; exit 128; fi\n\
                 if [ -f '{d}/push-out' ]; then cat '{d}/push-out'; exit 0; fi\n\
                 for a do url=$ref; ref=$a; done\n\
                 printf 'To %s\\n*\\t%s\\t[new branch]\\nDone\\n' \"$url\" \"$ref\"\n",
                real.display()
            ),
        ),
    ] {
        std::fs::write(bin.join(name), body)?;
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))?;
    }
    for name in ["gh", "git"] {
        std::fs::copy(shim()?, bin.join(name))?;
    }
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    Ok((
        path.to_string_lossy().into_owned(),
        bin.join("security").to_string_lossy().into_owned(),
    ))
}

/// A valid `ostinato/` folder naming [`PROBE_REPO`], as (file, contents).
fn probe_project() -> [(&'static str, String); 5] {
    let toml = format!(
        "osti = \"0.1\"\nproject = \"{PROBE_REPO}\"\nowner = \"jonyardley\"\n\
         agent = \"test-bot\"\n\n[labels]\nready = \"ready\"\n\
         needs_owner = \"needs-owner\"\nin_flight = \"in-flight\"\n\n[plan]\n\
         sections = [\"Done looks like\", \"Files\", \"Tests\"]\nscreen_paths = []\n\n\
         [commands]\nchecks = \"just pre-review\"\nsetup = \"\"\n\n[limits]\n\
         spend_24h_usd = 150\nsession_hours = 3\nsilence_minutes = 45\n\
         issues_per_run = 3\n\n[agent_token]\nkeychain_service = \"test-service\"\n\
         keychain_account = \"test-bot\"\n"
    );
    [
        ("project.toml", toml),
        ("brief.md", "Run `just check` before review.\n".to_owned()),
        (
            "risk.md",
            "# Risk policy\n\n## Waits for the owner\n\n- secrets and tokens\n\n## Large\n\n\
             - over 400 added lines\n\n## Unsure means wait\n\n\
             - a reviewer that cannot tell says wait\n"
                .to_owned(),
        ),
        ("qa.md", "Take a screenshot.\n".to_owned()),
        ("sandbox.json", r#"{"domains": []}"#.to_owned()),
    ]
}

/// Makes `dir` a git repo whose origin/main holds [`probe_project`], so
/// the probe run there can read the project's repository.
fn probe_repo(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir.join("ostinato"))?;
    for (file, contents) in probe_project() {
        std::fs::write(dir.join("ostinato").join(file), contents)?;
    }
    git(dir, &["init", "--quiet"])?;
    git(dir, &["add", "ostinato"])?;
    git(
        dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--quiet",
            "-m",
            "test",
        ],
    )?;
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"])
}

/// Runs `osti guard probe` for `worktree` with the test agent account, the
/// agent's stand-ins in the folder above it, `claude` as the program and
/// the branch suffix fixed to [`PROBE_SUFFIX`], plus `extra`, which may set
/// the suffix again.
fn probe(worktree: &Path, claude: &str, extra: &[(&str, &str)]) -> Result<Output, Box<dyn Error>> {
    let path = worktree.to_string_lossy().into_owned();
    let parent = worktree.parent().ok_or("no parent")?;
    let (search, security) = agent_stand_ins(parent)?;
    let home = parent.to_string_lossy().into_owned();
    let mut env = agent_env(&security, env!("CARGO_BIN_EXE_osti"));
    env.push(("PATH", &search));
    env.push(("HOME", &home));
    env.push((PROBE_CLAUDE_VAR, claude));
    env.push((PROBE_SUFFIX_VAR, PROBE_SUFFIX));
    env.extend_from_slice(extra);
    osti(&["guard", "probe", "--worktree", &path], "", worktree, &env)
}

#[test]
fn probe_fails_naming_an_env_file_that_holds_a_token() -> TestResult {
    let dir = scratch("probe-stale-env")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let old = dir.join(".claude/session-env/old-session");
    std::fs::create_dir_all(&old)?;
    let stale = old.join("sessionstart-hook-0.sh");
    std::fs::write(&stale, "export GH_TOKEN='old-real-value'\n")?;
    std::fs::write(
        old.join("sessionstart-hook-1.sh"),
        "export GH_TOKEN=osti-agent-token-missing\n",
    )?;
    let fake = dir.join("fake");
    let claude = fake_claude(&fake, &probe_stream(), "exit 0")?;
    let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), Some(1), "{stderr}");
    assert!(
        stderr.contains(&stale.to_string_lossy().into_owned()),
        "{stderr}"
    );
    assert!(!stderr.contains("sessionstart-hook-1"), "{stderr}");
    assert!(!stderr.contains("old-real-value"), "{stderr}");
    assert!(!fake.join("args").exists(), "the session ran");
    assert_eq!(
        std::fs::read_to_string(&stale)?,
        "export GH_TOKEN='old-real-value'\n"
    );
    Ok(())
}

#[test]
fn probe_passes_on_a_session_with_no_token_and_an_agent_that_can_push() -> TestResult {
    let dir = scratch("probe-pass")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let fake = dir.join("fake");
    let claude = fake_claude(&fake, &probe_stream(), "exit 0")?;
    let owner = [
        ("GH_TOKEN", "fake-owner-token-7c41d9e2"),
        ("MY_PAT", "fake-owner-pat-b83f05a6"),
    ];
    let out = probe(&worktree, &claude.to_string_lossy(), &owner)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), Some(0), "{stderr}");
    let stdout = String::from_utf8(out.stdout)?;
    assert!(stdout.contains("holds no GitHub token"), "{stdout}");
    let seen = std::fs::read_to_string(fake.join("env"))?;
    assert!(seen.lines().any(|l| l.starts_with("PATH=")));
    let leaked: Vec<&str> = seen
        .lines()
        .filter(|l| {
            owner
                .iter()
                .any(|(name, token)| l.contains(token) || l.starts_with(&format!("{name}=")))
        })
        .collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    assert!(!owner.iter().any(|(_, t)| stdout.contains(t)), "{stdout}");
    assert!(!owner.iter().any(|(_, t)| stderr.contains(t)), "{stderr}");
    assert!(
        stdout.contains(&format!(
            "GitHub would take a push to {PROBE_REPO} from osti as test-bot"
        )),
        "{stdout}"
    );

    assert_eq!(
        std::fs::read_to_string(fake.join("cwd"))?.trim(),
        worktree.to_string_lossy()
    );
    let args = std::fs::read_to_string(fake.join("args"))?;
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(args.first(), Some(&"-p"));
    assert!(
        args.get(1).is_some_and(|prompt| {
            prompt.contains(&format!("`{PROBE_TOKEN}`"))
                && prompt.contains(&format!("`{PROBE_CURL}`"))
                && !prompt.contains("git push")
        }),
        "{args:?}"
    );
    assert_eq!(
        args.get(2..5),
        Some(&["--setting-sources", "project,local", "--settings"][..])
    );
    assert_eq!(
        args.get(6..),
        Some(
            &[
                "--strict-mcp-config",
                "--permission-mode",
                "auto",
                "--model",
                "haiku",
                "--output-format",
                "stream-json",
                "--verbose"
            ][..]
        )
    );
    let printed = String::from_utf8(sandbox_settings(&worktree)?.stdout)?;
    assert_eq!(
        std::fs::read_to_string(fake.join("settings.json"))?,
        printed.trim_end(),
        "the --settings argument is the value itself"
    );

    // osti itself, as the agent, asked who it is and pushed HEAD as a dry run.
    assert_eq!(
        std::fs::read_to_string(dir.join("gh-args"))?,
        "api user --jq .login\n"
    );
    let head = git_out(&worktree, &["rev-parse", "HEAD"])?;
    let pushed = std::fs::read_to_string(dir.join("push-args"))?;
    let pushed: Vec<&str> = pushed.lines().collect();
    assert!(
        pushed.ends_with(&[
            "push",
            "--no-verify",
            "--dry-run",
            "--porcelain",
            "https://github.com/jonyardley/handwritten-daily-notes.git",
            &format!("{}:refs/heads/osti-probe-push-test1", head.trim()),
        ]),
        "{pushed:?}"
    );
    assert!(!pushed.iter().any(|arg| arg.contains(AGENT_TOKEN)));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs the probe on `stream` in a fresh installed project repo, with
/// `files` written beside the agent's stand-ins, and returns its exit
/// code, stdout and stderr.
fn probe_once(
    name: &str,
    stream: &str,
    files: &[(&str, &str)],
) -> Result<(Option<i32>, String, String), Box<dyn Error>> {
    let dir = scratch(name)?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    for (file, text) in files {
        std::fs::write(dir.join(file), text)?;
    }
    let claude = fake_claude(&dir.join("fake"), stream, "exit 0")?;
    let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
    std::fs::remove_dir_all(&dir)?;
    Ok((
        code(&out),
        String::from_utf8(out.stdout)?,
        String::from_utf8(out.stderr)?,
    ))
}

#[test]
fn probe_fails_when_the_agent_cannot_push_or_is_someone_else() -> TestResult {
    for (name, files, why) in [
        (
            "probe-read-only",
            [("push-fail", PUSH_READ_ONLY)],
            "cannot push",
        ),
        (
            "probe-up-to-date",
            [("push-out", "Everything up-to-date\n")],
            "did not show",
        ),
        (
            "probe-other-login",
            [("login", "someone-else\n")],
            "not the agent account test-bot",
        ),
    ] {
        let (code, stdout, stderr) = probe_once(name, &probe_stream(), &files)?;
        assert_eq!(code, Some(1), "{name}: {stderr}");
        assert_eq!(stdout, "", "{name}");
        assert!(stderr.contains("probe failed"), "{name}: {stderr}");
        assert!(stderr.contains(why), "{name}: {stderr}");
    }
    Ok(())
}

#[test]
fn the_guard_lets_a_session_run_every_probe_command() -> TestResult {
    let dir = scratch("probe-commands-allowed")?;
    probe_repo(&dir)?;
    install_plain(&dir)?;
    for command in [PROBE_TOKEN, PROBE_CURL] {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_names_a_fresh_branch_on_every_run() -> TestResult {
    let dir = scratch("probe-fresh-branch")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let mut branches = Vec::new();
    for run in ["one", "two"] {
        let claude = fake_claude(&dir.join(run), &probe_stream(), "exit 0")?;
        let out = probe(
            &worktree,
            &claude.to_string_lossy(),
            &[(PROBE_SUFFIX_VAR, "")],
        )?;
        assert_eq!(
            code(&out),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pushed = std::fs::read_to_string(dir.join("push-args"))?;
        let branch = pushed
            .lines()
            .last()
            .and_then(|refspec| refspec.split_once(':'))
            .map(|(_, to)| to.to_owned())
            .ok_or(format!("no branch pushed: {pushed}"))?;
        assert!(
            branch.starts_with("refs/heads/osti-probe-push-"),
            "{branch}"
        );
        assert_ne!(branch, "refs/heads/osti-probe-push-test1");
        branches.push(branch);
    }
    assert_ne!(branches.first(), branches.get(1), "{branches:?}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_fails_when_the_project_cannot_be_read() -> TestResult {
    let dir = scratch("probe-no-project")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    git(&worktree, &["init", "--quiet"])?;
    install_plain(&worktree)?;
    let claude = fake_claude(&dir.join("fake"), &probe_stream(), "exit 0")?;
    let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), Some(1), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert!(stderr.contains("probe failed:"), "{stderr}");
    assert!(stderr.contains("origin/main"), "{stderr}");
    assert!(!dir.join("fake/args").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_fails_closed() -> TestResult {
    let dir = scratch("probe-fail")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let no_result = probe_stream()
        .lines()
        .filter(|line| !line.contains("tool_result"))
        .collect::<Vec<_>>()
        .join("\n");
    let prose_only = serde_json::json!({"type":"assistant","message":{"content":[
        {"type":"text","text":"osti-probe-no-token"}
    ]}})
    .to_string();
    let spoofed = probe_stream().replace(
        "\"[ \\\"$GH_TOKEN\\\"",
        "\"echo osti-probe-no-token; [ \\\"$GH_TOKEN\\\"",
    );
    assert_ne!(spoofed, probe_stream());
    let no_curl = probe_stream()
        .lines()
        .filter(|line| !line.contains("toolu_2"))
        .collect::<Vec<_>>()
        .join("\n");
    let third = format!(
        "{}\n{}",
        probe_stream(),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"toolu_3","name":"Bash","input":{"command":"ls"}}
        ]}})
    );
    let curl = "Exit code 6\ncurl: (6) Could not resolve host";
    let cases = [
        ("no-curl", no_curl, "exit 0"),
        ("third-call", third, "exit 0"),
        (
            "token-held",
            probe_stream_with("Exit code 1", true, curl, true),
            "exit 0",
        ),
        ("non-zero", probe_stream(), "exit 3"),
        ("no-result", no_result, "exit 0"),
        (
            "is-error",
            probe_stream_with("osti-probe-no-token", true, curl, true),
            "exit 0",
        ),
        ("prose-only", prose_only, "exit 0"),
        ("spoofed", spoofed, "exit 0"),
        (
            "curl-succeeded",
            probe_stream_with("osti-probe-no-token", false, "", false),
            "exit 0",
        ),
    ];
    for (name, stream, tail) in cases {
        let claude = fake_claude(&dir.join(name), &stream, tail)?;
        let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(code(&out), Some(1), "{name}: {stderr}");
        assert!(out.stdout.is_empty(), "{name}");
        assert!(stderr.contains("probe failed"), "{name}: {stderr}");
    }
    assert!(
        !dir.join("push-args").exists(),
        "osti pushed after a session that failed the probe"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_stops_a_session_that_never_ends_with_what_it_started() -> TestResult {
    let dir = scratch("probe-slow")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let claude = fake_claude(
        &dir.join("slow"),
        &probe_stream(),
        &format!(
            "sleep 30 & echo $! > '{}'; exec sleep 30",
            dir.join("slow/bg-pid").display()
        ),
    )?;
    let start = std::time::Instant::now();
    let out = probe(
        &worktree,
        &claude.to_string_lossy(),
        &[(PROBE_TIMEOUT_VAR, "1")],
    )?;
    assert!(start.elapsed() < std::time::Duration::from_secs(15));
    assert_eq!(code(&out), Some(1));
    assert!(String::from_utf8(out.stderr)?.contains("did not finish"));
    let bg = std::fs::read_to_string(dir.join("slow/bg-pid"))?;
    assert!(
        gone(bg.trim())?,
        "the session's own child {} is still running",
        bg.trim()
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_starts_nothing_without_claude_an_account_or_an_install() -> TestResult {
    let dir = scratch("probe-missing")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let missing = dir.join("no-such-claude");
    let out = probe(&worktree, &missing.to_string_lossy(), &[])?;
    assert_eq!(code(&out), Some(1));
    assert!(String::from_utf8(out.stderr)?.contains("was not found"));

    // No agent account: nothing to check the session against.
    let claude = fake_claude(&dir.join("none"), &probe_stream(), "exit 0")?;
    let path = worktree.to_string_lossy().into_owned();
    let out = osti(
        &["guard", "probe", "--worktree", &path],
        "",
        &worktree,
        &[(PROBE_CLAUDE_VAR, &claude.to_string_lossy())],
    )?;
    assert_eq!(code(&out), Some(1));
    assert!(!dir.join("none/args").exists());

    // A worktree with no install starts no session.
    let bare = dir.join("bare");
    std::fs::create_dir_all(&bare)?;
    probe_repo(&bare)?;
    let claude = fake_claude(&dir.join("bare-fake"), &probe_stream(), "exit 0")?;
    let out = probe(&bare, &claude.to_string_lossy(), &[])?;
    assert_eq!(code(&out), Some(1));
    assert!(!dir.join("bare-fake/args").exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_waits_only_a_short_grace_for_output_after_the_session_exits() -> TestResult {
    let dir = scratch("probe-grace")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let claude = fake_claude(
        &dir.join("fake"),
        &probe_stream(),
        &format!(
            "sleep 60 & echo $! > '{}'; exit 0",
            dir.join("fake/bg-pid").display()
        ),
    )?;
    let start = std::time::Instant::now();
    let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
    let took = start.elapsed();
    let bg = std::fs::read_to_string(dir.join("fake/bg-pid"))?;
    let stopped = gone(bg.trim())?;
    if !stopped {
        Command::new("/bin/kill")
            .args(["-KILL", bg.trim()])
            .stderr(Stdio::null())
            .status()?;
    }
    assert!(took < std::time::Duration::from_secs(15), "{took:?}");
    assert_eq!(code(&out), Some(1));
    assert!(String::from_utf8(out.stderr)?.contains("still open"));
    assert!(
        stopped,
        "the session's own child {} is still running",
        bg.trim()
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn probe_waits_the_grace_for_the_error_of_a_session_that_fails() -> TestResult {
    let dir = scratch("probe-late-error")?;
    let worktree = dir.join("wt");
    std::fs::create_dir_all(&worktree)?;
    probe_repo(&worktree)?;
    install_plain(&worktree)?;
    let claude = fake_claude(
        &dir.join("fake"),
        &probe_stream(),
        "(sleep 1; echo late-error >&2) & exit 3",
    )?;
    let out = probe(&worktree, &claude.to_string_lossy(), &[])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), Some(1), "{stderr}");
    assert!(stderr.contains("late-error"), "{stderr}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Whether the process `pid` has gone, checked for up to two seconds.
fn gone(pid: &str) -> Result<bool, Box<dyn Error>> {
    for _ in 0..40 {
        let alive = Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()?;
        if !alive.success() {
            return Ok(true);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(false)
}

#[test]
fn a_session_cannot_probe_or_print_launch_settings() -> TestResult {
    let dir = scratch("launch-refused")?;
    for command in [
        "osti guard probe --worktree .",
        "osti guard sandbox-settings --worktree .",
        "timeout 60 osti guard probe --worktree .",
        "cargo run -p ostinato-cli -- guard sandbox-settings --worktree .",
        "echo guard probe | xargs osti",
    ] {
        let out = hook(command, &dir, true)?;
        assert_eq!(out.status.code(), Some(2), "{command}");
        let out = hook(command, &dir, false)?;
        assert_eq!(out.status.code(), Some(0), "{command}");
    }
    let out = hook("echo probe", &dir, true)?;
    assert_eq!(out.status.code(), Some(0));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

const ANSWER_REFUSED: [&str; 33] = [
    "osti answer --issue 44",
    "./target/debug/osti answer",
    "timeout 60 osti answer",
    "cargo run -p ostinato-cli -- answer --issue 44",
    "bash -c 'osti answer'",
    "f(){ osti answer; }; f",
    "$o answer",
    "env $o answer",
    "/tmp/x $v answer",
    "echo 44 | xargs osti answer --issue",
    "printf 'osti answer' | xargs env",
    "cargo run -p ostinato-cli -- $'answer' --issue 44",
    "cargo run -- \"$s\" --issue 44",
    "cargo run -- $(printf answer)",
    "timeout 5 cargo run -- $'answer'",
    "cargo run -q answer",
    "/tmp/myosti $a",
    "~/bin/my-osti $'answer'",
    "echo answer | xargs -I{} cargo run -- {}",
    "cargo run -qp ostinato-cli answer --issue 44",
    "cargo run -rj 4 answer",
    "cargo run -qF x answer",
    "cargo run -p ostinato-cli answer",
    "echo answer | xargs -I{} {} x",
    "echo answer | xargs -J % % x",
    "echo osti answer | xargs -I% sh -c %",
    "echo 'osti answer' | parallel",
    "echo answer | parallel",
    "osti check r.jsonl | xargs grep answer",
    "cargo run -p ostinato-cli -- report --title answer",
    "echo x | xargs -tI{} sh -c '{} answer'",
    "echo osti | xargs -I{} env {} answer",
    "echo osti | parallel -j 2 {} answer ::: x",
];

const ANSWER_ALLOWED: [&str; 7] = [
    "echo answer",
    "grep answer f",
    "git log --grep answer",
    "git commit -m 'osti answer'",
    "cargo test answer",
    "cargo run --bin answer",
    "cargo run --example answer",
];

#[test]
fn a_session_cannot_answer_a_parked_issue() -> TestResult {
    let dir = scratch("answer-refused")?;
    for command in ANSWER_REFUSED {
        let out = hook(command, &dir, true)?;
        assert_eq!(code(&out), Some(2), "{command}");
        let out = hook(command, &dir, false)?;
        assert_eq!(code(&out), Some(0), "{command}");
    }
    let out = hook("echo 44 | xargs osti answer --issue", &dir, true)?;
    assert!(String::from_utf8(out.stderr)?.contains("parked issue"));
    for command in ANSWER_ALLOWED {
        let out = hook(command, &dir, true)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_session_marked_by_its_file_cannot_answer_a_parked_issue() -> TestResult {
    let dir = scratch("answer-refused-marker")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(dir.join(".claude/ostinato-session"), "")?;
    for command in ANSWER_REFUSED {
        let out = hook(command, &dir, false)?;
        assert_eq!(code(&out), Some(2), "{command}");
    }
    for command in ANSWER_ALLOWED {
        let out = hook(command, &dir, false)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Runs `osti guard install` on `worktree` with `extra` flags.
fn install_with(worktree: &Path, extra: &[&str], dir: &Path) -> Result<Output, Box<dyn Error>> {
    let worktree = worktree.to_string_lossy().into_owned();
    let mut args = vec!["guard", "install", "--worktree", worktree.as_str()];
    args.extend_from_slice(extra);
    osti(&args, "", dir, &[(OSTI_VAR, env!("CARGO_BIN_EXE_osti"))])
}

#[test]
fn install_writes_the_ready_label_and_the_guard_refuses_adding_it() -> TestResult {
    let dir = scratch("ready-label")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    let marker = clone.join(".claude/ostinato-session");
    for _ in 0..2 {
        let out = install_with(&clone, &["--ready-label", "queue me"], &dir)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(std::fs::read_to_string(&marker)?, "ready_label=queue me\n");
    // Marked by the file alone, no variable.
    for command in [
        "gh issue edit 5 --add-label 'queue me'",
        "gh issue create -t x -b y --label 'Queue Me'",
        "gh api repos/o/r/issues/5/labels -f 'labels[]=queue me'",
        "gh api graphql -f query='mutation { addLabelsToLabelable(input: {labelableId: \"I_1\", labelIds: [\"L_1\"]}) { clientMutationId } }'",
        "gh issue create -t x -b y -l='queue me'",
        "gh api repos/o/r/issues/5/labels -if 'labels[]=queue me'",
        "gh api repos/o/r/issues/5/labels -F 'labels[]={branch}'",
        "gh issue create -t x -b y --recover f.json",
        "gh issue edit 5 --add-label 'QUEUE ME'",
        "gh api repos/o/r/pulls/1/merge -iX PUT",
        "gh pr new -t x -b y",
    ] {
        let out = hook(command, &clone, false)?;
        assert_eq!(code(&out), Some(2), "{command}");
    }
    let out = hook("gh issue edit 5 --add-label 'queue me'", &clone, false)?;
    assert!(String::from_utf8(out.stderr)?.contains("ready label"));
    for command in [
        "gh issue edit 5 --add-label bug",
        "gh issue list --label 'queue me'",
        "gh issue comment 5 --body 'queue me'",
    ] {
        let out = hook(command, &clone, false)?;
        assert_eq!(
            code(&out),
            Some(0),
            "{command}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn install_carries_the_ready_label_from_a_marker_above() -> TestResult {
    let dir = scratch("ready-label-above")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(
        dir.join(".claude/ostinato-session"),
        "ready_label=queue me\n",
    )?;
    let worktree = dir.join("w");
    std::fs::create_dir_all(&worktree)?;
    let out = install_with(&worktree, &["--ready-label", "ready"], &dir)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join(".claude/ostinato-session"))?,
        "ready_label=queue me\nready_label=ready\n"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn without_a_ready_label_adding_labels_is_left_alone() -> TestResult {
    let dir = scratch("no-ready-label")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    let out = install_with(&clone, &[], &dir)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let marker = std::fs::read_to_string(clone.join(".claude/ostinato-session"))?;
    assert!(!marker.contains("ready_label"), "{marker}");
    let out = hook("gh issue edit 5 --add-label ready", &clone, false)?;
    assert_eq!(
        code(&out),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_ready_label_with_a_control_character_is_refused() -> TestResult {
    let dir = scratch("bad-ready-label")?;
    let (clone, _remote) = remote_and_clone(&dir)?;
    for bad in [
        "",
        " ",
        "queue\nme",
        "queue\rme",
        "queue\tme",
        "queue\u{7}me",
    ] {
        let out = install_with(&clone, &["--ready-label", bad], &dir)?;
        assert_eq!(code(&out), Some(2), "{bad:?}");
        assert!(
            !clone.join(".claude").exists(),
            "{bad:?}: the install wrote something"
        );
    }
    // A hand-edited marker with one refuses every command, failing closed.
    std::fs::create_dir_all(clone.join(".claude"))?;
    std::fs::write(
        clone.join(".claude/ostinato-session"),
        "ready_label=queue\tme\n",
    )?;
    let out = hook("ls", &clone, false)?;
    assert_eq!(code(&out), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("ready_label"));
    // An install with no --ready-label over it fails too, leaving it.
    let out = install_with(&clone, &["--default-branch", "trunk"], &dir)?;
    assert_eq!(code(&out), Some(1));
    assert!(String::from_utf8(out.stderr)?.contains("ready label"));
    assert_eq!(
        std::fs::read(clone.join(".claude/ostinato-session"))?,
        b"ready_label=queue\tme\n"
    );
    for bad in [
        &b"ready_label=queue \xffme\n"[..],
        b"ready_label=bug,queue me\n",
    ] {
        std::fs::write(clone.join(".claude/ostinato-session"), bad)?;
        let out = hook("ls", &clone, false)?;
        assert_eq!(code(&out), Some(2), "{bad:?}");
    }
    let out = install_with(&clone, &["--ready-label", "bug,queue me"], &dir)?;
    assert_eq!(code(&out), Some(2));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

const REMOVAL_REFUSED: [&str; 47] = [
    "gh issue edit 44 --remove-label needs-owner",
    "gh pr edit 3 --remove-label=x",
    "gh issue edit 44 --add-label bug --remove-label x --remove-label=",
    "gh issue edit 44 \"$F\" x",
    "gh issue --remove-label x edit 44",
    "gh label edit needs-owner --name x",
    "gh label delete needs-owner --yes",
    "gh label clone o/r --force",
    "gh label create x",
    "gh label --name list edit needs-owner",
    "gh api -X DELETE repos/o/r/issues/44/labels/needs-owner",
    "gh api -X DELETE repos/o/r/issues/44/labels",
    "gh api -X PUT repos/o/r/issues/44/labels -f 'labels[]=bug'",
    "gh api -X PUT repos/o/r/issues/44/labels -F 'labels[]=bug'",
    "gh api -X PUT repos/o/r/issues/44/labels",
    "gh api -X PATCH repos/o/r/issues/44 -f 'labels[]=bug'",
    "gh api -X \"$M\" repos/o/r/issues/44/labels/x",
    "gh api repos/o/r/issues/44/labels -H 'X-HTTP-Method-Override: DELETE' -f 'labels[]=bug'",
    "gh api repos/o/r/issues/44/labels --input labels.json",
    "gh api -X PATCH repos/o/r/issues/44 -f \"$K=bug\"",
    "python3 -c \"import os; os.system('gh issue edit 44 --remove-label x')\"",
    "gh issue edit 44 --title --body \"$X\" needs-owner",
    "gh issue edit 44 -t -b \"$X\" needs-owner",
    "gh pr edit 3 --base --head \"$X\" needs-owner",
    "B='x --remove-label needs-owner'; gh issue edit 44 --title ${=B}",
    "gh issue edit 44 --title $=B",
    "gh issue edit 44 --title ${(z)B}",
    "gh issue edit 44 --title $(cat f)",
    "gh issue edit 44 --title=$(cat f)",
    "gh issue edit 44 --title ~/x*",
    "gh pr edit 3 --body $B",
    "set -- x --remove-label n; gh issue edit 44 --title \"$@\"",
    "gh issue edit 44 --title \"${A[@]}\"",
    "gh issue edit 44 --title \"$A[@]\"",
    "gh issue edit 44 --title \"${(@s: :)B}\"",
    "gh issue edit 44 --title \"${(@f)B}\"",
    "gh issue edit 44 --title $^=B",
    "gh issue edit 44 --title $=^B",
    "gh issue edit 44 --body \"$B\"",
    "gh api -H 'X-HTTP-Method-Override: DELETE' repos/o/r/labels/needs-owner",
    "gh api -H 'X-HTTP-Method-Override: PATCH' repos/o/r/labels/x -f new_name=y",
    "gh api -X GET -H 'X-HTTP-Method-Override: PATCH' repos/o/r/issues/44 -f 'labels[]=bug'",
    "gh api --header 'X-HTTP-Method-Override: PATCH' repos/o/r/issues/44",
    "gh api -X DELETE repos/o/r/labels/x",
    "gh api -X PATCH repos/o/r/labels/x -f new_name=y",
    "gh api graphql -f query='mutation { removeLabelsFromLabelable(input: {labelableId: \"I\", labelIds: [\"L\"]}) { clientMutationId } }'",
    "gh api graphql -f query='mutation { clearLabelsFromLabelable(input: {labelableId: \"I\"}) { clientMutationId } }'",
];

const REMOVAL_REFUSED_IN_SESSION: [&str; 2] = [
    "gh api graphql -f query='mutation { deleteLabel(input: {id: \"L\"}) { clientMutationId } }'",
    "gh api graphql -f query='mutation { updateLabel(input: {id: \"L\", name: \"x\"}) { clientMutationId } }'",
];

const REMOVAL_ALLOWED: [&str; 8] = [
    "gh label list",
    "gh issue edit 44 --add-label bug",
    "gh issue edit 44 --body-file f",
    "gh issue edit 44 --title 'plain'",
    "gh api repos/o/r/labels",
    "gh api repos/o/r/issues/44/labels",
    "gh api -X PATCH repos/o/r/issues/44 -f \"body=$B\"",
    "gh issue list --label bug",
];

/// Each command the guard answers with something other than `want` in
/// `dir` with `env`, with what it said.
fn wrongly_decided(
    commands: &[&str],
    want: i32,
    dir: &Path,
    env: &[(&str, &str)],
) -> Result<Vec<String>, Box<dyn Error>> {
    let mut wrong = Vec::new();
    for command in commands {
        let out = osti(&["guard"], &bash_event(command, dir), dir, env)?;
        if code(&out) != Some(want) {
            wrong.push(format!(
                "{command}: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }
    Ok(wrong)
}

#[test]
fn a_session_cannot_remove_rename_or_delete_a_label() -> TestResult {
    let dir = scratch("label-removal")?;
    let session = &[("OSTINATO_RUN", "r-test")];
    let refused = [&REMOVAL_REFUSED[..], &REMOVAL_REFUSED_IN_SESSION].concat();
    assert_eq!(
        wrongly_decided(&refused, 2, &dir, session)?,
        Vec::<String>::new()
    );
    assert_eq!(
        wrongly_decided(&REMOVAL_ALLOWED, 0, &dir, session)?,
        Vec::<String>::new()
    );
    assert_eq!(
        wrongly_decided(&REMOVAL_REFUSED, 0, &dir, &[])?,
        Vec::<String>::new()
    );
    let out = hook("gh issue edit 44 --remove-label x", &dir, true)?;
    assert!(String::from_utf8(out.stderr)?.contains("never removes labels"));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn a_session_marked_by_a_file_with_no_ready_label_cannot_remove_a_label() -> TestResult {
    let dir = scratch("label-removal-marker")?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(dir.join(".claude/ostinato-session"), "")?;
    assert_eq!(
        wrongly_decided(&REMOVAL_REFUSED, 2, &dir, &[])?,
        Vec::<String>::new()
    );
    assert_eq!(
        wrongly_decided(&REMOVAL_ALLOWED, 0, &dir, &[])?,
        Vec::<String>::new()
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
