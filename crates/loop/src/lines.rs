use std::collections::BTreeMap;

use ostinato_record::{Event, Line, Outcome, format_utc, round_usd};
use serde_json::{Map, Value};

use crate::limits::Limits;
use crate::park::{DraftAt, ParkCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp<'a> {
    pub at: i64,
    pub run: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttemptRef<'a> {
    pub item: &'a str,
    pub url: Option<&'a str>,
    pub attempt: u32,
    pub sessions: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    SpendCap,
    IssuesCap,
    Park(ParkCode),
}

impl Stop {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SpendCap => "spend_cap",
            Self::IssuesCap => "issues_cap",
            Self::Park(code) => code.as_str(),
        }
    }

    #[must_use]
    pub fn after_park(code: ParkCode) -> Option<Self> {
        code.stops_run().then_some(Self::Park(code))
    }
}

fn unique(sessions: &[String]) -> Vec<String> {
    let mut seen = Vec::with_capacity(sessions.len());
    for session in sessions {
        if !seen.contains(session) {
            seen.push(session.clone());
        }
    }
    seen
}

fn amount(usd: f64) -> Option<f64> {
    let usd = round_usd(usd);
    (usd.is_finite() && !usd.is_sign_negative()).then_some(usd)
}

fn line(stamp: Stamp<'_>, event: Event) -> Line {
    Line::new(format_utc(stamp.at), stamp.run, event)
}

#[must_use]
pub fn run_started(stamp: Stamp<'_>, project: &str, limits: &Limits) -> Line {
    line(
        stamp,
        Event::RunStarted {
            project: project.to_owned(),
            caps: limits.caps(),
        },
    )
}

#[must_use]
pub fn picked(stamp: Stamp<'_>, attempt: AttemptRef<'_>) -> Line {
    line(
        stamp,
        Event::Picked {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            attempt: attempt.attempt,
        },
    )
}

#[must_use]
pub fn parked(
    stamp: Stamp<'_>,
    attempt: AttemptRef<'_>,
    code: ParkCode,
    detail: Option<&str>,
) -> Line {
    line(
        stamp,
        Event::Parked {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            reason: code.as_str().to_owned(),
            question: code.question(detail, &DraftAt::None),
            attempt: Some(attempt.attempt),
            sessions: unique(attempt.sessions),
        },
    )
}

/// A `stage` line: `name` finished, by the sessions in `attempt`.
#[must_use]
pub fn stage(stamp: Stamp<'_>, attempt: AttemptRef<'_>, name: &str) -> Line {
    line(
        stamp,
        Event::Stage {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            stage: name.to_owned(),
            attempt: Some(attempt.attempt),
            sessions: unique(attempt.sessions),
        },
    )
}

#[must_use]
pub fn attempt_ended(
    stamp: Stamp<'_>,
    attempt: AttemptRef<'_>,
    outcome: Outcome,
    priced: &BTreeMap<String, f64>,
) -> Line {
    let sessions = unique(attempt.sessions);
    let session_costs: BTreeMap<String, f64> = sessions
        .iter()
        .filter_map(|session| {
            priced
                .get(session)
                .and_then(|usd| amount(*usd))
                .map(|usd| (session.clone(), usd))
        })
        .collect();
    let whole = !session_costs.is_empty() && session_costs.len() == sessions.len();
    let cost_usd = whole
        .then(|| amount(session_costs.values().sum()))
        .flatten();
    line(
        stamp,
        Event::AttemptEnded {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            outcome,
            cost_usd,
            attempt: Some(attempt.attempt),
            sessions,
            session_costs,
        },
    )
}

#[must_use]
pub fn park_lines(
    stamp: Stamp<'_>,
    attempt: AttemptRef<'_>,
    code: ParkCode,
    detail: Option<&str>,
    priced: &BTreeMap<String, f64>,
) -> (Vec<Line>, Option<Stop>) {
    (
        vec![
            parked(stamp, attempt, code, detail),
            attempt_ended(stamp, attempt, code.outcome(), priced),
        ],
        Stop::after_park(code),
    )
}

#[must_use]
pub fn run_ended(stamp: Stamp<'_>, attempts: u32, stopped: Option<Stop>) -> Line {
    let mut extra = Map::new();
    if let Some(stop) = stopped {
        extra.insert("stopped".to_owned(), Value::from(stop.as_str()));
    }
    line(
        stamp,
        Event::RunEnded {
            attempts: Some(attempts),
        },
    )
    .with_extra(extra)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ostinato_record::{RunEnd, append, check, read};
    use serde_json::json;

    use super::*;

    const STAMP: Stamp<'static> = Stamp {
        at: 1_800_000_000,
        run: "r-1",
    };
    const ONE: &str = "9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11";
    const TWO: &str = "0c3d7e55-41aa-4f0b-9d2e-6b1a8c9f2d40";

    fn json(line: &Line) -> Value {
        serde_json::from_str(&line.to_json().unwrap()).unwrap()
    }

    fn sessions() -> Vec<String> {
        vec![ONE.to_owned(), TWO.to_owned()]
    }

    fn attempt(sessions: &[String]) -> AttemptRef<'_> {
        AttemptRef {
            item: "hdn#12",
            url: Some("https://github.com/jonyardley/hdn/issues/12"),
            attempt: 1,
            sessions,
        }
    }

    fn priced() -> BTreeMap<String, f64> {
        BTreeMap::from([(ONE.to_owned(), 4.123_456), (TWO.to_owned(), 0.5)])
    }

    fn record_of(lines: &[Line]) -> PathBuf {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ostinato-loop-lines-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("jonyardley__hdn.jsonl");
        for line in lines {
            append(&path, line).unwrap();
        }
        path
    }

    fn reads_back(lines: &[Line]) {
        let path = record_of(lines);
        let record = read(&path).unwrap();
        assert_eq!(record.malformed, []);
        assert_eq!(record.lines, lines);
        let report = check(&path).unwrap();
        assert!(report.is_clean(), "{:?}", report.problems);
        assert_eq!(report.lines, lines.len());
        assert_eq!(report.skipped, []);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stage_line_names_its_stage_and_its_sessions_once() {
        let twice = vec![ONE.to_owned(), ONE.to_owned()];
        let line = stage(STAMP, attempt(&twice), "reviewed");
        let value = json(&line);
        assert_eq!(value["event"], "stage");
        assert_eq!(value["stage"], "reviewed");
        assert_eq!(value["attempt"], 1);
        assert_eq!(value["sessions"], json!([ONE]));
        reads_back(&[line]);
    }

    #[test]
    fn run_started_maps_the_limits_onto_the_record_caps() {
        let limits = Limits {
            spend_24h_usd: 80.5,
            session_hours: 2,
            silence_minutes: 20,
            issues_per_run: 5,
        };
        let line = run_started(STAMP, "jonyardley/hdn", &limits);
        let value = json(&line);
        assert_eq!(value["event"], "run_started");
        assert_eq!(value["at"], "2027-01-15T08:00:00Z");
        assert_eq!(
            value["caps"],
            json!({"issues":5,"session_hours":2,"silence_min":20,"spend_24h_usd":80.5})
        );
        reads_back(&[line]);
    }

    #[test]
    fn picked_names_the_attempt() {
        let sessions = sessions();
        let line = picked(STAMP, attempt(&sessions));
        let value = json(&line);
        assert_eq!(value["event"], "picked");
        assert_eq!(value["item"], "hdn#12");
        assert_eq!(value["attempt"], 1);
        reads_back(&[line]);
    }

    #[test]
    fn every_park_code_builds_lines_the_record_keeps() {
        let sessions = sessions();
        for code in ParkCode::ALL {
            for detail in [None, Some("May I run `npm publish`?\n@claude <b>yes</b>")] {
                let (lines, stop) = park_lines(STAMP, attempt(&sessions), code, detail, &priced());
                let [parked, ended] = lines.as_slice() else {
                    panic!("two lines for {}", code.as_str());
                };
                let parked = json(parked);
                assert_eq!(parked["event"], "parked");
                assert_eq!(parked["reason"], code.as_str());
                assert_eq!(parked["question"], code.question(detail, &DraftAt::None));
                assert_eq!(parked["sessions"], json!([ONE, TWO]));
                let ended = json(ended);
                assert_eq!(ended["event"], "attempt_ended");
                assert_eq!(ended["outcome"], code.outcome().as_str());
                assert_eq!(stop.is_some(), code.stops_run(), "{}", code.as_str());
                reads_back(&lines);
            }
        }
    }

    #[test]
    fn a_priced_attempt_writes_costs_that_add_up() {
        let sessions = sessions();
        let line = attempt_ended(STAMP, attempt(&sessions), Outcome::Draft, &priced());
        let value = json(&line);
        assert_eq!(value["cost_usd"], 4.6235);
        assert_eq!(value["session_costs"], json!({ONE: 4.1235, TWO: 0.5}));
        reads_back(&[line]);
    }

    #[test]
    fn a_partly_priced_attempt_leaves_the_total_out() {
        let sessions = sessions();
        let mut priced = priced();
        priced.remove(TWO);
        priced.insert("not-in-this-attempt".to_owned(), 9.0);
        let line = attempt_ended(STAMP, attempt(&sessions), Outcome::Failed, &priced);
        let value = json(&line);
        assert!(value.get("cost_usd").is_none());
        assert_eq!(value["session_costs"], json!({ONE: 4.1235}));
        reads_back(&[line]);
    }

    #[test]
    fn an_unpriced_or_sessionless_attempt_leaves_every_cost_out() {
        let sessions = sessions();
        let nan = BTreeMap::from([(ONE.to_owned(), f64::NAN), (TWO.to_owned(), -1.0)]);
        for (sessions, priced) in [
            (&sessions[..], BTreeMap::new()),
            (&sessions[..], nan),
            (&[][..], priced()),
        ] {
            let line = attempt_ended(STAMP, attempt(sessions), Outcome::Cancelled, &priced);
            let value = json(&line);
            assert!(value.get("cost_usd").is_none());
            assert!(value.get("session_costs").is_none());
            reads_back(&[line]);
        }
    }

    #[test]
    fn only_stopping_parks_stop_the_run_with_their_code() {
        for code in ParkCode::ALL {
            let stop = Stop::after_park(code);
            assert_eq!(stop.is_some(), code.stops_run(), "{}", code.as_str());
            if let Some(stop) = stop {
                assert_eq!(stop.as_str(), code.as_str());
            }
        }
    }

    #[test]
    fn costs_that_round_to_negative_zero_or_infinity_are_left_out() {
        let sessions = sessions();
        let odd = BTreeMap::from([(ONE.to_owned(), -0.0), (TWO.to_owned(), 1.0e305)]);
        let line = attempt_ended(STAMP, attempt(&sessions), Outcome::Draft, &odd);
        let value = json(&line);
        assert!(value.get("cost_usd").is_none());
        assert!(value.get("session_costs").is_none());
        reads_back(&[line]);
        let tiny = BTreeMap::from([(ONE.to_owned(), -0.000_01), (TWO.to_owned(), 0.5)]);
        let line = attempt_ended(STAMP, attempt(&sessions), Outcome::Draft, &tiny);
        let value = json(&line);
        assert!(value.get("cost_usd").is_none());
        assert_eq!(value["session_costs"], json!({TWO: 0.5}));
        reads_back(&[line]);
    }

    #[test]
    fn a_total_that_rounds_to_infinity_is_left_out() {
        let sessions = sessions();
        let huge = BTreeMap::from([(ONE.to_owned(), 1.0e304), (TWO.to_owned(), 1.0e304)]);
        let line = attempt_ended(STAMP, attempt(&sessions), Outcome::Draft, &huge);
        let value = json(&line);
        assert!(value.get("cost_usd").is_none());
        assert_eq!(value["session_costs"][ONE], 1.0e304);
        let path = record_of(&[line]);
        let report = check(&path).unwrap();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert!(report.is_clean(), "{:?}", report.problems);
        assert_eq!(report.lines, 1);
    }

    #[test]
    fn repeated_sessions_are_written_once_and_still_priced() {
        let repeated = vec![ONE.to_owned(), TWO.to_owned(), ONE.to_owned()];
        let (lines, _) = park_lines(
            STAMP,
            attempt(&repeated),
            ParkCode::NeedsDecision,
            None,
            &priced(),
        );
        for line in &lines {
            assert_eq!(json(line)["sessions"], json!([ONE, TWO]));
        }
        assert_eq!(json(&lines[1])["cost_usd"], 4.6235);
        reads_back(&lines);
    }

    #[test]
    fn run_ended_says_why_it_stopped() {
        for stop in [
            Stop::SpendCap,
            Stop::IssuesCap,
            Stop::Park(ParkCode::Silence),
            Stop::Park(ParkCode::TimeCap),
        ] {
            let line = run_ended(STAMP, 2, Some(stop));
            let value = json(&line);
            assert_eq!(value["event"], "run_ended");
            assert_eq!(value["stopped"], stop.as_str());
            assert_eq!(value["attempts"], 2);
            reads_back(&[line]);
        }
        let line = run_ended(STAMP, 0, None);
        assert!(json(&line).get("stopped").is_none());
        reads_back(&[line]);
    }

    #[test]
    fn a_whole_run_reads_back_as_one_ended_run() {
        let sessions = sessions();
        let at = |offset| Stamp {
            at: STAMP.at + offset,
            run: STAMP.run,
        };
        let mut lines = vec![
            run_started(at(0), "jonyardley/hdn", &Limits::default()),
            picked(at(1), attempt(&sessions)),
        ];
        let (parks, stop) = park_lines(
            at(2),
            attempt(&sessions),
            ParkCode::Silence,
            None,
            &priced(),
        );
        lines.extend(parks);
        lines.push(run_ended(at(3), 1, stop));
        reads_back(&lines);
        let path = record_of(&lines);
        let runs = read(&path).unwrap().runs();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let [run] = runs.as_slice() else {
            panic!("one run, not {runs:?}");
        };
        assert_eq!(run.project, "jonyardley/hdn");
        assert!(matches!(
            run.end,
            RunEnd::Ended {
                attempts: Some(1),
                ..
            }
        ));
    }
}
