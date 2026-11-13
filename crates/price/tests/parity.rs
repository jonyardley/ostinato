//! Parity with the owner's usage report. The fixtures under
//! fixtures/transcripts/agreed are priced by this crate and by the report's
//! own code, and the two must agree to the cent (in fact to a millionth of a
//! dollar), per session and per model.
//!
//! The report is read only and never edited. Its command line prints whole
//! dollars, so the test loads the script as a module with Python and calls
//! its `scan` function, which is the code the report prices with, on the
//! fixtures folder alone. Bytecode writing is switched off so nothing is
//! created next to the script, and `-I` keeps the environment out.
//!
//! The report lives outside the repo, so the test skips, saying so, when
//! python3 or the script is missing (CI, for one). Set
//! `OSTINATO_USAGE_REPORT` to point at the script elsewhere.
//!
//! Only models whose prices the report and the price table agree on are in
//! `agreed`. The report prices by family prefix and predates the current
//! price page, so for newer models (Opus 5.5 and later, Haiku 5.5) it is
//! the report that is out of date; those are checked by hand in pricing.rs.

use ostinato_price::{SessionQuery, price_session};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

const SESSIONS: [&str; 2] = [
    "11111111-1111-4111-8111-111111111111",
    "22222222-2222-4222-8222-222222222222",
];

/// Loads the report as a module without writing bytecode, runs its `scan`
/// over every transcript under the folder, and prints the cost per session
/// and per model as JSON.
const HARNESS: &str = r#"
import importlib.util, json, sys
from datetime import datetime, timezone
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("usage_report", sys.argv[1])
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)
since = datetime(2000, 1, 1, tzinfo=timezone.utc)
rows, sessions = report.scan(sys.argv[2], since)
models = {}
for (agent, model, effort), v in rows.items():
    models[model] = models.get(model, 0.0) + v["cost"]
print(json.dumps({
    "sessions": {sid: s["main"] + s["sub"] for sid, s in sessions.items()},
    "models": models,
}))
"#;

#[derive(Deserialize)]
struct ReportCosts {
    sessions: BTreeMap<String, f64>,
    models: BTreeMap<String, f64>,
}

/// Says something on the real standard error, which the test harness does not
/// capture, so a skip shows in a normal run and in CI.
fn note(message: &str) -> TestResult {
    writeln!(std::io::stderr(), "{message}")?;
    Ok(())
}

/// The report's name for a model: no `claude-` and no dated suffix.
fn report_name(model: &str) -> String {
    let short = model.replace("claude-", "");
    short.split("-2025").next().unwrap_or(&short).to_owned()
}

fn script_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OSTINATO_USAGE_REPORT") {
        return Some(PathBuf::from(path));
    }
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".claude/hooks/usage-report.py"))
}

/// The report's costs for the folder, or the reason the test must skip.
fn report_costs(folder: &Path) -> Result<Result<ReportCosts, String>, Box<dyn Error>> {
    let Some(script) = script_path().filter(|path| path.is_file()) else {
        return Ok(Err("the usage report script was not found".to_owned()));
    };
    let output = match Command::new("python3")
        .args(["-B", "-I", "-c", HARNESS])
        .arg(&script)
        .arg(folder)
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Err("python3 is not installed".to_owned()));
        }
        Err(e) => return Err(e.into()),
    };
    if !output.status.success() {
        return Err(format!(
            "the usage report failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(Ok(serde_json::from_slice(&output.stdout)?))
}

#[test]
fn prices_agree_with_the_usage_report_to_the_cent() -> TestResult {
    let folder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/transcripts/agreed");
    let report = match report_costs(&folder)? {
        Ok(report) => report,
        Err(reason) => {
            note(&format!("SKIPPED parity with the usage report: {reason}."))?;
            return Ok(());
        }
    };
    note("parity: ran against the usage report's own scan")?;

    let mut ours_by_model: BTreeMap<String, f64> = BTreeMap::new();
    for session in SESSIONS {
        let cost = price_session(&SessionQuery::new(session).with_projects_dir(&folder))?;
        assert!(
            cost.unknown_models.is_empty(),
            "{session} has an unknown model"
        );
        let theirs = report
            .sessions
            .get(session)
            .ok_or_else(|| format!("the report did not price {session}"))?;
        assert!(
            (cost.total_usd - theirs).abs() < 1e-6,
            "{session}: ours {} theirs {theirs}",
            cost.total_usd
        );
        assert_eq!(
            (cost.total_usd * 100.0).round(),
            (theirs * 100.0).round(),
            "{session} differs to the cent"
        );
        for row in &cost.models {
            *ours_by_model.entry(report_name(&row.model)).or_default() += row.cost_usd;
        }
    }
    assert_eq!(report.sessions.len(), SESSIONS.len());
    assert_eq!(
        ours_by_model.keys().collect::<Vec<_>>(),
        report.models.keys().collect::<Vec<_>>()
    );
    for (model, ours) in &ours_by_model {
        let theirs = report.models.get(model).ok_or("model missing")?;
        assert!(
            (ours - theirs).abs() < 1e-6,
            "{model}: ours {ours} theirs {theirs}"
        );
    }
    Ok(())
}
