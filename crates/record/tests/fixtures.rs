//! The hand written records in fixtures/records: every one parses, and the
//! six weekly measures can be computed from them.
//!
//! The measures are worked out here, in the test, only to show the record
//! holds what they need; the weekly report (lane F) owns the real ones.
//! Merges are not in the record (the weekly report reads them from
//! GitHub), so each test hands in the merges GitHub would report.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::PathBuf;

use ostinato_record::{Event, Line, Outcome, check, read, utc_seconds};

type TestResult = Result<(), Box<dyn Error>>;

/// Every fixture, by file name.
const FIXTURES: [&str; 4] = [
    "intrada-2806.jsonl",
    "parked-then-picked.jsonl",
    "standing-team.jsonl",
    "torn-last-line.jsonl",
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/records")
        .join(name)
}

/// Seconds since 1970 for a line's time.
fn seconds(at: &str) -> Result<i64, String> {
    utc_seconds(at).ok_or_else(|| format!("not a UTC time: {at}"))
}

/// The six weekly measures for some lines.
#[derive(Debug, PartialEq)]
struct Measures {
    /// Attempts that ended in a draft, and attempts that ended.
    draft_rate: (usize, usize),
    /// How many times each park reason came up.
    park_reasons: BTreeMap<String, usize>,
    /// Everything the attempts cost, in cents, over the changes merged;
    /// `None` when nothing merged.
    cost_per_merged_change_cents: Option<i64>,
    /// Seconds the work waited on the owner: from each park to the item's
    /// next pick, and from each merged pull request's last draft line to
    /// its merge.
    waiting_on_owner: i64,
    /// Items picked again after they reached a draft.
    rework_after_draft: usize,
    /// Seconds from start to end of each run that ended.
    run_lengths: BTreeMap<String, i64>,
}

/// Works the measures out from `lines`, with `merged` holding each merged
/// pull request's key and merge time, as GitHub would give them.
fn measures(lines: &[Line], merged: &[(&str, &str)]) -> Result<Measures, String> {
    let merged: BTreeMap<&str, i64> = merged
        .iter()
        .map(|(pr, at)| seconds(at).map(|at| (*pr, at)))
        .collect::<Result<_, _>>()?;
    let mut ended = 0;
    let mut drafts = 0;
    let mut park_reasons = BTreeMap::new();
    let mut cost = 0.0;
    let mut parked_at: BTreeMap<&str, i64> = BTreeMap::new();
    let mut last_draft: BTreeMap<&str, i64> = BTreeMap::new();
    let mut drafted: BTreeSet<&str> = BTreeSet::new();
    let mut reworked: BTreeSet<&str> = BTreeSet::new();
    let mut waiting = 0;
    let mut started: BTreeMap<&str, i64> = BTreeMap::new();
    let mut run_lengths = BTreeMap::new();
    for line in lines {
        let at = seconds(&line.at)?;
        match &line.event {
            Event::RunStarted { .. } => {
                started.insert(&line.run, at);
            }
            Event::RunEnded { .. } => {
                let start = started
                    .get(line.run.as_str())
                    .ok_or("a run ended before it started")?;
                run_lengths.insert(line.run.clone(), at - start);
            }
            Event::Picked { item, .. } => {
                if let Some(parked) = parked_at.remove(item.as_str()) {
                    waiting += at - parked;
                }
                if drafted.contains(item.as_str()) {
                    reworked.insert(item);
                }
            }
            Event::Parked { item, reason, .. } => {
                parked_at.insert(item, at);
                *park_reasons.entry(reason.clone()).or_insert(0) += 1;
            }
            Event::Draft { item, pr, .. } => {
                drafted.insert(item);
                last_draft.insert(pr, at);
            }
            Event::AttemptEnded {
                outcome, cost_usd, ..
            } => {
                ended += 1;
                if *outcome == Outcome::Draft {
                    drafts += 1;
                }
                cost += cost_usd.unwrap_or(0.0);
            }
            _ => {}
        }
    }
    for (pr, merged_at) in &merged {
        let drafted_at = last_draft
            .get(pr)
            .ok_or("a merged pull request was never drafted")?;
        waiting += merged_at - drafted_at;
    }
    let merged_count = i64::try_from(merged.len()).map_err(|err| err.to_string())?;
    let cents: i64 = format!("{:.0}", cost * 100.0)
        .parse()
        .map_err(|err: std::num::ParseIntError| err.to_string())?;
    Ok(Measures {
        draft_rate: (drafts, ended),
        park_reasons,
        cost_per_merged_change_cents: (merged_count > 0).then(|| cents / merged_count),
        waiting_on_owner: waiting,
        rework_after_draft: reworked.len(),
        run_lengths,
    })
}

fn reasons(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
    pairs
        .iter()
        .map(|(reason, count)| ((*reason).to_owned(), *count))
        .collect()
}

fn runs(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
    pairs
        .iter()
        .map(|(run, length)| ((*run).to_owned(), *length))
        .collect()
}

#[test]
fn every_fixture_parses_and_checks_clean() -> TestResult {
    let on_disk: BTreeSet<String> = std::fs::read_dir(fixture(""))?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    let listed: BTreeSet<String> = FIXTURES.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(on_disk, listed, "every fixture is listed here");
    for name in FIXTURES {
        let lines = read(&fixture(name))?;
        assert!(lines.len() >= 3, "{name}");
        let report = check(&fixture(name))?;
        assert!(report.is_clean(), "{name}: {report:?}");
        assert_eq!(report.lines, lines.len(), "{name}");
    }
    Ok(())
}

#[test]
fn the_torn_fixture_ends_in_a_torn_line() -> TestResult {
    let report = check(&fixture("torn-last-line.jsonl"))?;
    assert_eq!(report.torn, [4]);
    assert_eq!(read(&fixture("torn-last-line.jsonl"))?.len(), 3);
    Ok(())
}

#[test]
fn the_standing_team_keeps_its_own_fields_and_skips_its_own_event() -> TestResult {
    let report = check(&fixture("standing-team.jsonl"))?;
    assert_eq!(report.skipped.len(), 1);
    assert!(
        report
            .skipped
            .iter()
            .all(|(line, why)| *line == 2 && why.contains("board_synced"))
    );
    let lines = read(&fixture("standing-team.jsonl"))?;
    let seats: BTreeSet<&str> = lines
        .iter()
        .filter_map(|line| line.extra.get("seat").and_then(|seat| seat.as_str()))
        .collect();
    assert_eq!(
        seats,
        BTreeSet::from(["dev", "pm", "qa", "retro", "review"])
    );
    // A standing session, the criteria writer, works on several attempts.
    let pm = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
    let attempts_with_pm = lines
        .iter()
        .filter(|line| match &line.event {
            Event::AttemptEnded { sessions, .. } => sessions.iter().any(|s| s == pm),
            _ => false,
        })
        .count();
    assert_eq!(attempts_with_pm, 3);
    Ok(())
}

#[test]
fn measures_for_intrada_2806() -> TestResult {
    let lines = read(&fixture("intrada-2806.jsonl"))?;
    assert_eq!(
        measures(&lines, &[])?,
        Measures {
            draft_rate: (1, 1),
            park_reasons: reasons(&[]),
            cost_per_merged_change_cents: None,
            waiting_on_owner: 0,
            rework_after_draft: 0,
            run_lengths: runs(&[("r-1422", 17 * 60 + 36)]),
        }
    );
    // Once the owner merges the draft, it counts.
    let merged = measures(&lines, &[("intrada#2848", "2026-11-13T18:00:00Z")])?;
    assert_eq!(merged.cost_per_merged_change_cents, Some(1142));
    assert_eq!(merged.waiting_on_owner, 3 * 3600 + 20 * 60 + 12);
    Ok(())
}

#[test]
fn measures_for_a_parked_attempt_picked_again() -> TestResult {
    let lines = read(&fixture("parked-then-picked.jsonl"))?;
    let merges = [
        ("notes-app#50", "2026-11-11T12:00:00Z"),
        ("notes-app#51", "2026-11-11T15:00:00Z"),
    ];
    assert_eq!(
        measures(&lines, &merges)?,
        Measures {
            draft_rate: (3, 4),
            park_reasons: reasons(&[("permission_prompt", 1)]),
            // 6.10 + 14.25 + 9.80 + 4.05 over two merges.
            cost_per_merged_change_cents: Some(1710),
            // Parked overnight, then each draft to its merge.
            waiting_on_owner: (22 * 3600 + 29 * 60 + 5)
                + (2 * 3600 + 15 * 60)
                + (5 * 3600 + 50 * 60),
            rework_after_draft: 1,
            run_lengths: runs(&[("r-1110", 3600 + 35 * 60 + 30), ("r-1111", 3600 + 46 * 60)]),
        }
    );
    Ok(())
}

#[test]
fn measures_for_a_standing_team() -> TestResult {
    let lines = read(&fixture("standing-team.jsonl"))?;
    let merges = [
        ("inbox-demo#110", "2026-11-11T11:00:00Z"),
        ("inbox-demo#111", "2026-11-11T12:30:00Z"),
    ];
    assert_eq!(
        measures(&lines, &merges)?,
        Measures {
            draft_rate: (3, 4),
            park_reasons: reasons(&[("needs_decision", 1)]),
            // 21.60 + 12.30 + 17.75 + 8.45 over two merges.
            cost_per_merged_change_cents: Some(3005),
            // Parked 10:50 to picked again 13:30, then two 20 minute merges.
            waiting_on_owner: 2 * 3600 + 40 * 60 + 2 * 20 * 60,
            rework_after_draft: 0,
            run_lengths: runs(&[("team-1111", 9 * 3600)]),
        }
    );
    Ok(())
}

#[test]
fn measures_for_a_torn_record() -> TestResult {
    let lines = read(&fixture("torn-last-line.jsonl"))?;
    assert_eq!(
        measures(&lines, &[])?,
        Measures {
            draft_rate: (0, 0),
            park_reasons: reasons(&[]),
            cost_per_merged_change_cents: None,
            waiting_on_owner: 0,
            rework_after_draft: 0,
            run_lengths: runs(&[]),
        }
    );
    Ok(())
}
