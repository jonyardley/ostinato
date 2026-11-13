//! `osti price`, run through the built binary against the hand written
//! transcripts. Every run names a fixtures folder, so the real
//! ~/.claude/projects is never read.

use std::error::Error;
use std::process::{Command, Output};

type TestResult = Result<(), Box<dyn Error>>;

const ALPHA: &str = "11111111-1111-4111-8111-111111111111";

fn osti_price(session: &str, folder: &str) -> Result<Output, Box<dyn Error>> {
    let projects = format!(
        "{}/../../fixtures/transcripts/{folder}",
        env!("CARGO_MANIFEST_DIR")
    );
    Ok(Command::new(env!("CARGO_BIN_EXE_osti"))
        .args(["price", "--session", session, "--projects-dir", &projects])
        .output()?)
}

#[test]
fn prints_the_session_price_as_json() -> TestResult {
    let out = osti_price(ALPHA, "agreed")?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(json["session_id"], ALPHA);
    assert_eq!(json["total_usd"], 0.41789);
    assert_eq!(json["models"].as_array().map(Vec::len), Some(3));
    assert_eq!(json["models"][1]["model"], "claude-opus-4-7");
    assert_eq!(json["models"][1]["cache_write_1h_tokens"], 15_000);
    assert_eq!(json["unknown_models"], serde_json::json!([]));
    assert_eq!(json["malformed_lines"], 1);
    assert!(
        json["price_table_source"]
            .as_str()
            .is_some_and(|s| s.starts_with("https://"))
    );
    Ok(())
}

#[test]
fn reports_an_unknown_model_in_the_json() -> TestResult {
    let out = osti_price("33333333-3333-4333-8333-333333333333", "current")?;
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(
        json["unknown_models"],
        serde_json::json!(["claude-unreleased-9"])
    );
    Ok(())
}

#[test]
fn a_session_with_no_transcript_exits_1_with_the_cause() -> TestResult {
    let out = osti_price("99999999-9999-4999-8999-999999999999", "agreed")?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, Vec::<u8>::new());
    assert!(String::from_utf8(out.stderr)?.contains("no transcript found"));
    Ok(())
}

#[test]
fn a_session_with_nothing_priced_prints_a_total_cost_usd_accepts() -> TestResult {
    let out = osti_price("55555555-5555-4555-8555-555555555555", "current")?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout)?;
    assert!(stdout.contains("\"total_usd\": 0.0"), "{stdout}");
    assert!(!stdout.contains("-0.0"), "{stdout}");
    let json: serde_json::Value = serde_json::from_str(&stdout)?;
    assert_eq!(json["malformed_lines"], 2);
    assert_eq!(json["unreadable_files"], 0);
    Ok(())
}
