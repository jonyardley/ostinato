//! The hand written records in fixtures/records: every one parses, the six
//! weekly measures can be computed from them, runs that never ended are
//! closed, and a malformed line is skipped with a warning.
//!
//! The measures are worked out here, in the test, only to show the record
//! holds what they need; the weekly report (lane F) owns the real ones.
//! Merges are not in the record (the weekly report reads them from
//! GitHub), so each test hands in the merges GitHub would report.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::PathBuf;

use ostinato_record::{Event, Line, Outcome, RunEnd, check, read, utc_seconds};

type TestResult = Result<(), Box<dyn Error>>;

/// Every fixture that checks clean, by file name.
const FIXTURES: [&str; 5] = [
    "crashed-run.jsonl",
    "intrada-2806.jsonl",
    "parked-then-picked.jsonl",
    "standing-team.jsonl",
    "torn-last-line.jsonl",
];

/// Fixtures that break the format on purpose, by file name.
const BROKEN: [&str; 1] = ["malformed-line.jsonl"];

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
    /// `None` when nothing merged. A session shared by several attempts is
    /// counted once, split by [`Attribution`].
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

/// The record's rule for sharing a session's cost across the attempts that
/// name it (docs/record-format.md, under `attempt_ended`): each attempt is
/// given the increase in the session's running total since the last
/// `attempt_ended` line that named it, the first gets its whole figure, and
/// a figure lower than the last is given nothing and becomes the new base.
#[derive(Default)]
struct Attribution {
    /// Each session's latest running total, in file order.
    latest: BTreeMap<String, f64>,
}

impl Attribution {
    /// What one `attempt_ended` line's attempt cost: its share of each
    /// session in `session_costs`, or `cost_usd` on a line without them.
    fn attempt(&mut self, cost_usd: Option<f64>, session_costs: &BTreeMap<String, f64>) -> f64 {
        if session_costs.is_empty() {
            return cost_usd.unwrap_or(0.0);
        }
        session_costs
            .iter()
            .map(
                |(session, figure)| match self.latest.insert(session.clone(), *figure) {
                    None => *figure,
                    Some(before) => (figure - before).max(0.0),
                },
            )
            .sum()
    }

    /// Total spend: each session once, at its latest figure.
    fn total(&self) -> f64 {
        self.latest.values().sum()
    }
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
    let mut attribution = Attribution::default();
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
                outcome,
                cost_usd,
                session_costs,
                ..
            } => {
                ended += 1;
                if *outcome == Outcome::Draft {
                    drafts += 1;
                }
                cost += attribution.attempt(*cost_usd, session_costs);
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
    let listed: BTreeSet<String> = FIXTURES
        .iter()
        .chain(&BROKEN)
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(on_disk, listed, "every fixture is listed here");
    for name in FIXTURES {
        let record = read(&fixture(name))?;
        assert_eq!(record.malformed, [], "{name}");
        let lines = record.lines;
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
    assert_eq!(read(&fixture("torn-last-line.jsonl"))?.lines.len(), 3);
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
    let lines = read(&fixture("standing-team.jsonl"))?.lines;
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
    let lines = read(&fixture("intrada-2806.jsonl"))?.lines;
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
    let lines = read(&fixture("parked-then-picked.jsonl"))?.lines;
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
    let lines = read(&fixture("standing-team.jsonl"))?.lines;
    let merges = [
        ("inbox-demo#110", "2026-11-11T11:00:00Z"),
        ("inbox-demo#111", "2026-11-11T12:30:00Z"),
    ];
    assert_eq!(
        measures(&lines, &merges)?,
        Measures {
            draft_rate: (3, 4),
            park_reasons: reasons(&[("needs_decision", 1)]),
            // 21.60 + 9.90 + 14.30 + 8.45 over two merges: the criteria
            // writer and retro sessions are counted once, not on every
            // attempt (the lines' cost_usd add up to 60.10).
            cost_per_merged_change_cents: Some(2712),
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
    let lines = read(&fixture("torn-last-line.jsonl"))?.lines;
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

#[test]
fn shared_sessions_are_counted_once_in_total_spend() -> TestResult {
    let lines = read(&fixture("standing-team.jsonl"))?.lines;
    let mut attribution = Attribution::default();
    let mut attempts = Vec::new();
    let mut summed_cost_usd = 0.0;
    for line in &lines {
        if let Event::AttemptEnded {
            cost_usd,
            session_costs,
            ..
        } = &line.event
        {
            summed_cost_usd += cost_usd.ok_or("every attempt here has a cost")?;
            attempts.push(attribution.attempt(*cost_usd, session_costs));
        }
    }
    let cents = |usd: f64| (usd * 100.0).round();
    // The criteria writer reaches 3.30 over three attempts and retro 1.50
    // over two; each is counted once, at its latest figure.
    assert_eq!(attribution.latest.len(), 11);
    assert_eq!(
        attribution
            .latest
            .get("0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d"),
        Some(&3.3)
    );
    assert_eq!(
        attribution
            .latest
            .get("6a7b8c9d-0e1f-40c1-a2d3-5e6f7a8b9c0d"),
        Some(&1.5)
    );
    assert_eq!(cents(attribution.total()), 5425.0);
    // Summing cost_usd counts the criteria writer's 2.40 and 2.55 and
    // retro's 0.90 again.
    assert_eq!(cents(summed_cost_usd), 6010.0);
    assert_eq!(cents(summed_cost_usd - attribution.total()), 585.0);
    // The attempts' shares add up to total spend.
    let shares: Vec<f64> = attempts.iter().map(|usd| cents(*usd)).collect();
    assert_eq!(shares, [2160.0, 990.0, 1430.0, 845.0]);
    Ok(())
}

#[test]
fn a_lower_figure_is_given_nothing_and_becomes_the_base() {
    let mut attribution = Attribution::default();
    let costs = |figure: f64| BTreeMap::from([("s".to_owned(), figure)]);
    assert_eq!(attribution.attempt(None, &costs(5.0)), 5.0);
    assert_eq!(attribution.attempt(None, &costs(4.0)), 0.0);
    assert_eq!(attribution.attempt(None, &costs(4.5)), 0.5);
    assert_eq!(attribution.total(), 4.5);
}

#[test]
fn measures_for_a_crashed_run_count_the_new_park_reasons() -> TestResult {
    let lines = read(&fixture("crashed-run.jsonl"))?.lines;
    assert_eq!(
        measures(&lines, &[])?,
        Measures {
            draft_rate: (0, 8),
            park_reasons: reasons(&[
                ("dialog_open", 1),
                ("failed_rounds", 1),
                ("input_needed", 1),
                ("no_process", 1),
                ("no_worktree", 1),
                ("sandbox_request", 1),
                ("usage_limit", 1),
                ("worker_request", 1),
            ]),
            cost_per_merged_change_cents: None,
            // Only recipes#7 is picked again after a park: from 09:00:40
            // on the 12th to 10:25:20 on the 13th.
            waiting_on_owner: 24 * 3600 + 3600 + 24 * 60 + 40,
            rework_after_draft: 0,
            // Only the run that wrote run_ended has a length here.
            run_lengths: runs(&[("r-1113", 3600 + 20 * 60 + 10)]),
        }
    );
    Ok(())
}

#[test]
fn a_crashed_run_is_closed_by_the_next_and_the_newest_runs_on() -> TestResult {
    let runs = read(&fixture("crashed-run.jsonl"))?.runs();
    let found: Vec<(&str, usize, &str, &RunEnd)> = runs
        .iter()
        .map(|run| (run.run.as_str(), run.line, run.last_at.as_str(), &run.end))
        .collect();
    let [crashed, ended, running] = found.as_slice() else {
        return Err(format!("three runs, not {found:?}").into());
    };
    assert_eq!(
        (crashed.0, crashed.1, crashed.2),
        ("r-1112", 1, "2026-11-12T09:12:30Z")
    );
    assert!(
        matches!(crashed.3, RunEnd::Closed { line: 7, by, at } if by == "r-1113" && at == "2026-11-12T14:00:00Z"),
        "{crashed:?}"
    );
    assert_eq!((ended.0, ended.1), ("r-1113", 7));
    assert!(
        matches!(
            ended.3,
            RunEnd::Ended {
                line: 17,
                attempts: Some(3),
                ..
            }
        ),
        "{ended:?}"
    );
    assert_eq!((running.0, running.1), ("r-1114", 18));
    assert_eq!(running.3, &RunEnd::Running);
    assert_eq!(check(&fixture("crashed-run.jsonl"))?.runs, runs);
    Ok(())
}

#[test]
fn every_run_in_the_other_fixtures_ended_but_the_torn_one() -> TestResult {
    for name in FIXTURES.iter().chain(&BROKEN) {
        let runs = read(&fixture(name))?.runs();
        assert!(!runs.is_empty(), "{name}");
        let open = runs
            .iter()
            .filter(|run| !matches!(run.end, RunEnd::Ended { .. }))
            .count();
        let expected = match *name {
            "crashed-run.jsonl" => 2,
            "torn-last-line.jsonl" => 1,
            _ => 0,
        };
        assert_eq!(open, expected, "{name}: {runs:?}");
    }
    Ok(())
}

#[test]
fn a_malformed_line_is_skipped_with_a_warning_and_the_rest_is_read() -> TestResult {
    let record = read(&fixture("malformed-line.jsonl"))?;
    assert_eq!(record.malformed, [(3, "missing stage".to_owned())]);
    let events: Vec<&str> = record.lines.iter().map(|line| line.event.name()).collect();
    assert_eq!(
        events,
        [
            "run_started",
            "picked",
            "draft",
            "attempt_ended",
            "run_ended"
        ]
    );
    assert!(matches!(
        record.runs().as_slice(),
        [run] if matches!(run.end, RunEnd::Ended { line: 6, .. })
    ));
    let report = check(&fixture("malformed-line.jsonl"))?;
    assert_eq!(report.problems, record.malformed);
    assert_eq!(report.lines, 5);
    Ok(())
}
