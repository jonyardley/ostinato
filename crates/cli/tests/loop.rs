//! `osti loop` and `osti loop stop`, through the built osti. Owned by loop
//! lanes 3a and 3b. Until a lane builds a command, its test here checks it
//! says it is not built yet; that lane replaces the test with its real ones.

use std::error::Error;
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

/// Runs osti with `args`, with the loop's own variables cleared.
fn osti(args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_osti"))
        .args(args)
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .stdin(Stdio::null())
        .output()?)
}

/// Checks a stub command exits 1 and says it is not built yet.
fn not_built(args: &[&str]) -> TestResult {
    let out = osti(args)?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(stderr.contains("not built yet"), "{args:?}: {stderr}");
    Ok(())
}

#[test]
fn loop_is_not_built_yet() -> TestResult {
    not_built(&["loop"])
}

#[test]
fn loop_stop_is_not_built_yet() -> TestResult {
    not_built(&["loop", "stop"])
}

#[test]
fn loop_issue_is_not_built_yet() -> TestResult {
    not_built(&["loop", "--issue", "64"])
}
