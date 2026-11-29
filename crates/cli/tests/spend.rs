//! `osti spend`, through the built osti. Owned by loop lane 6 (#67).
//!
//! Runs osti with a fresh temporary `OSTINATO_HOME` and `HOME`, writing
//! lines stamped relative to the real clock, since osti spend reads from now.

use std::error::Error;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use ostinato_record::format_utc;

type TestResult = Result<(), Box<dyn Error>>;

/// A temporary home and records folder, removed when dropped.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root =
            std::env::temp_dir().join(format!("ostinato-spend-{}-{name}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root)?;
        }
        std::fs::create_dir_all(root.join("home"))?;
        std::fs::create_dir_all(root.join("records"))?;
        Ok(Self { root })
    }

    fn record(&self, lines: &[String]) -> Result<(), Box<dyn Error>> {
        let text = lines.join("\n") + "\n";
        std::fs::write(self.root.join("records/example__tools.jsonl"), text)?;
        Ok(())
    }

    fn spend(&self) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(env!("CARGO_BIN_EXE_osti"))
            .args(["spend", "--project", "Example/Tools", "--hours", "24"])
            .env_remove("OSTINATO_PROJECT")
            .env_remove("OSTINATO_RUN")
            .env("HOME", self.root.join("home"))
            .env("OSTINATO_HOME", self.root.join("records"))
            .stdin(Stdio::null())
            .output()?)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// An `attempt_ended` line `hours_ago` hours back with `fields` added.
fn ended(hours_ago: u64, fields: &str) -> Result<String, Box<dyn Error>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let at = format_utc(i64::try_from(now - hours_ago * 3600)?);
    Ok(format!(
        r#"{{"v":1,"at":"{at}","run":"r-1","event":"attempt_ended","item":"tools#7","outcome":"draft"{fields}}}"#
    ))
}

#[test]
fn prints_the_spend_in_the_window() -> TestResult {
    let sandbox = Sandbox::new("sum")?;
    sandbox.record(&[
        ended(30, r#","cost_usd":500"#)?,
        ended(
            3,
            r#","cost_usd":100,"sessions":["s1"],"session_costs":{"s1":100}"#,
        )?,
        ended(
            2,
            r#","cost_usd":140,"sessions":["s1"],"session_costs":{"s1":140}"#,
        )?,
        ended(
            1,
            r#","cost_usd":10.5,"sessions":["s2"],"session_costs":{"s2":10.5}"#,
        )?,
    ])?;
    let out = sandbox.spend()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout)?, "150.5\n");
    Ok(())
}

#[test]
fn no_record_yet_prints_nothing_spent() -> TestResult {
    let out = Sandbox::new("none")?.spend()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout)?, "0\n");
    Ok(())
}

#[test]
fn an_unpriced_attempt_prints_no_figure_and_fails() -> TestResult {
    let sandbox = Sandbox::new("unpriced")?;
    sandbox.record(&[ended(1, r#","sessions":["s9"]"#)?])?;
    let out = sandbox.spend()?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert_eq!(String::from_utf8(out.stdout)?, "");
    assert!(
        stderr.contains("tools#7") && stderr.contains("could not be priced"),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn a_malformed_line_in_the_window_prints_no_figure_and_is_named() -> TestResult {
    let sandbox = Sandbox::new("malformed")?;
    sandbox.record(&[
        ended(1, r#","cost_usd":"40""#)?,
        ended(1, r#","cost_usd":2.5"#)?,
    ])?;
    let out = sandbox.spend()?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert_eq!(String::from_utf8(out.stdout)?, "");
    assert!(
        stderr.contains("skipped line 1") && stderr.contains("line 1 could not be read"),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn a_malformed_line_before_the_window_is_named_in_a_warning() -> TestResult {
    let sandbox = Sandbox::new("old-malformed")?;
    sandbox.record(&[
        ended(30, r#","cost_usd":"40""#)?,
        ended(1, r#","cost_usd":2.5"#)?,
    ])?;
    let out = sandbox.spend()?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert_eq!(String::from_utf8(out.stdout)?, "2.5\n");
    assert!(stderr.contains("line 1"), "{stderr}");
    Ok(())
}
