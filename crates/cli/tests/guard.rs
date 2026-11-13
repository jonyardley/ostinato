//! `osti guard` and `osti guard install`, through the built osti. Owned by
//! lane C (guards).
//!
//! Each run clears the variables that mark a session (`OSTINATO_RUN`,
//! `CLAUDE_PROJECT_DIR`) and runs in a folder under the system's temporary
//! folder, away from any marker file above the repo, so a guarded session
//! running `just check` gets the same results.

use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

/// A fresh, empty folder of its own for one test.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("osti-guard-test-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir.canonicalize()?)
}

/// Runs osti with `args` and `stdin` in `dir`, with `env` set and the
/// session markers cleared.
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
    child
        .stdin
        .take()
        .ok_or("osti has no standard input")?
        .write_all(stdin.as_bytes())?;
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
    child
        .stdin
        .take()
        .ok_or("osti has no standard input")?
        .write_all(&[0xff, 0xfe, b'{'])?;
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
        r#"{"permissions":{"allow":["Bash(ls)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"other"}]}]}}"#,
    )?;
    let worktree = dir.to_string_lossy().into_owned();
    for _ in 0..2 {
        let out = osti(
            &["guard", "install", "--worktree", &worktree],
            "",
            &dir,
            &[],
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
    let pre = settings["hooks"]["PreToolUse"]
        .as_array()
        .ok_or("no PreToolUse list")?;
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["hooks"][0]["command"], "other");
    assert_eq!(pre[1]["matcher"], "Bash");
    let command = pre[1]["hooks"][0]["command"].as_str().ok_or("no command")?;
    assert_eq!(
        command,
        format!("'{}' guard || exit 2", env!("CARGO_BIN_EXE_osti"))
    );

    // The written hook, run by sh as Claude Code runs it, refuses in a
    // session and allows outside one.
    for (session, code) in [(true, 2), (false, 0)] {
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
        child
            .stdin
            .take()
            .ok_or("sh has no standard input")?
            .write_all(bash_event("gh pr merge 12", &dir).as_bytes())?;
        assert_eq!(child.wait()?.code(), Some(code), "session {session}");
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
    let out = osti(
        &["guard", "install", "--worktree", &worktree],
        "",
        &dir,
        &[],
    )?;
    assert_ne!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&file)?, "{ not json");

    let missing = dir.join("no-such-worktree").to_string_lossy().into_owned();
    let out = osti(&["guard", "install", "--worktree", &missing], "", &dir, &[])?;
    assert_ne!(out.status.code(), Some(0));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
