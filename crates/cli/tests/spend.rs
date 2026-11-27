//! `osti spend`, through the built osti. Owned by loop lane 6 (#67). Until
//! that lane builds it, the test here checks it says it is not built yet;
//! the lane replaces the test with its real ones.

use std::error::Error;
use std::process::{Command, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn spend_is_not_built_yet() -> TestResult {
    let out = Command::new(env!("CARGO_BIN_EXE_osti"))
        .args(["spend", "--project", "jonyardley/intrada", "--hours", "24"])
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .stdin(Stdio::null())
        .output()?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("not built yet"), "{stderr}");
    Ok(())
}
