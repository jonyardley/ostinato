//! `osti project check`, through the built osti. Owned by loop lane 2
//! (project file). Until it is built, the test here checks it says it is
//! not built yet; lane 2 replaces the test with its real ones.

use std::error::Error;
use std::process::{Command, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn project_check_is_not_built_yet() -> TestResult {
    for args in [
        &["project", "check"][..],
        &["project", "check", "--working-tree"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_osti"))
            .args(args)
            .env_remove("OSTINATO_PROJECT")
            .env_remove("OSTINATO_RUN")
            .stdin(Stdio::null())
            .output()?;
        let stderr = String::from_utf8(out.stderr)?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("not built yet"), "{args:?}: {stderr}");
    }
    Ok(())
}
