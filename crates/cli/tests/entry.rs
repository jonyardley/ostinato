//! main.rs's own promises, checked through the built osti: the guard hook
//! exits 2 on every failure, and `osti check --file` works inside a loop
//! session. Owned by the foundation; each lane adds its own file here.
//!
//! The pattern for helpers in these files: a helper returns a `Result` and
//! the tests use `?`. Clippy treats only `#[test]` functions and
//! `#[cfg(test)]` modules as tests, so a helper that unwrapped would fail
//! the lints, and no lint may be allowed.

use std::error::Error;
use std::io::{ErrorKind, Write};
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

/// Runs osti with `args` and `stdin`, with `env` set and the loop's own
/// variables cleared.
fn osti(args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Result<Output, Box<dyn Error>> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_osti"));
    command
        .args(args)
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let written = child
        .stdin
        .take()
        .ok_or("osti has no standard input")?
        .write_all(stdin.as_bytes());
    // osti may exit before reading its input (a bad flag, say), closing the
    // pipe; its exit code is what the tests check, so that is not an error.
    match written {
        Err(err) if err.kind() != ErrorKind::BrokenPipe => return Err(err.into()),
        _ => {}
    }
    Ok(child.wait_with_output()?)
}

#[test]
fn guard_hook_refuses_with_exit_2() -> TestResult {
    let bash = r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    for stdin in ["{}", "", "not json", bash] {
        let out = osti(&["guard"], stdin, &[])?;
        assert_eq!(out.status.code(), Some(2), "stdin {stdin:?}");
        assert!(String::from_utf8(out.stderr)?.contains("refused"));
    }
    Ok(())
}

#[test]
fn guard_with_a_bad_flag_still_refuses() -> TestResult {
    let out = osti(&["guard", "--no-such-flag"], "{}", &[])?;
    assert_eq!(out.status.code(), Some(2));
    Ok(())
}

#[test]
fn other_errors_exit_1() -> TestResult {
    let out = osti(&["check", "--file", "no-such-dir/record.jsonl"], "", &[])?;
    assert_eq!(out.status.code(), Some(1));
    Ok(())
}

#[test]
fn check_file_wins_over_the_loops_project() -> TestResult {
    let out = osti(
        &["check", "--file", "record.jsonl"],
        "",
        &[("OSTINATO_PROJECT", "jonyardley/intrada")],
    )?;
    let stderr = String::from_utf8(out.stderr)?;
    assert!(!stderr.contains("cannot be used with"), "{stderr}");
    // check's own error for the missing record file, not clap's usage
    // error (exit 2).
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    Ok(())
}

/// Checks clap refuses `args` as a usage error (exit 2) saying `says`.
fn refused_at_parse(args: &[&str], says: &str) -> TestResult {
    let out = osti(args, "", &[])?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
    assert!(stderr.contains(says), "{args:?}: {stderr}");
    Ok(())
}

#[test]
fn an_empty_ready_label_is_refused_at_parse() -> TestResult {
    refused_at_parse(
        &[
            "guard",
            "install",
            "--worktree",
            "/nonexistent/osti-worktree",
            "--ready-label",
            "",
        ],
        "the ready label is empty",
    )
}

#[test]
fn a_project_not_owner_slash_repo_is_refused_at_parse() -> TestResult {
    for project in ["intrada", "/intrada", "jonyardley/", "a/b/c", ""] {
        refused_at_parse(
            &["spend", "--project", project, "--hours", "24"],
            "expected OWNER/REPO",
        )?;
    }
    Ok(())
}

#[test]
fn write_help_names_the_events_that_post_a_note() -> TestResult {
    for args in [&["--help"][..], &["write", "--help"][..]] {
        let output = osti(args, "", &[])?;
        let help = String::from_utf8(output.stdout)?;
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            help.contains("picked, stage, draft, parked and attempt ended"),
            "osti {args:?} does not name the events that post a note: {help}"
        );
    }
    Ok(())
}
