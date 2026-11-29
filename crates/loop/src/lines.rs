//! The record lines the loop writes for each outcome, built but not written.

use std::collections::BTreeMap;

use ostinato_record::{Event, Line, Outcome, format_utc};
use serde_json::{Map, Value};

use crate::limits::Limits;
use crate::park::ParkCode;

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

/// What `osti price` gave each session; a session it could not price is left out, so `usd` is `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttemptCost {
    pub usd: Option<f64>,
    pub sessions: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    SpendCap,
    Silence,
    TimeCap,
}

impl Stop {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SpendCap => "spend_cap",
            Self::Silence => "silence",
            Self::TimeCap => "time_cap",
        }
    }

    #[must_use]
    pub fn after_park(code: ParkCode) -> Option<Self> {
        match code {
            ParkCode::Silence => Some(Self::Silence),
            ParkCode::TimeCap => Some(Self::TimeCap),
            _ => None,
        }
    }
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
pub fn parked(stamp: Stamp<'_>, attempt: AttemptRef<'_>, code: ParkCode) -> Line {
    line(
        stamp,
        Event::Parked {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            reason: code.as_str().to_owned(),
            question: code.question().to_owned(),
            attempt: Some(attempt.attempt),
            sessions: attempt.sessions.to_vec(),
        },
    )
}

#[must_use]
pub fn attempt_ended(
    stamp: Stamp<'_>,
    attempt: AttemptRef<'_>,
    outcome: Outcome,
    cost: AttemptCost,
) -> Line {
    line(
        stamp,
        Event::AttemptEnded {
            item: attempt.item.to_owned(),
            url: attempt.url.map(str::to_owned),
            outcome,
            cost_usd: cost.usd,
            attempt: Some(attempt.attempt),
            sessions: attempt.sessions.to_vec(),
            session_costs: cost.sessions,
        },
    )
}

/// The `parked` and `attempt_ended` lines for a park, and whether the run then stops.
#[must_use]
pub fn park_lines(
    stamp: Stamp<'_>,
    attempt: AttemptRef<'_>,
    code: ParkCode,
    cost: AttemptCost,
) -> (Vec<Line>, Option<Stop>) {
    (
        vec![
            parked(stamp, attempt, code),
            attempt_ended(stamp, attempt, code.outcome(), cost),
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
    use serde_json::json;

    use super::*;

    const STAMP: Stamp<'static> = Stamp {
        at: 1_800_000_000,
        run: "r-1",
    };

    fn json(line: &Line) -> Value {
        serde_json::from_str(&line.to_json().unwrap()).unwrap()
    }

    fn sessions() -> Vec<String> {
        vec!["9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11".to_owned()]
    }

    fn attempt(sessions: &[String]) -> AttemptRef<'_> {
        AttemptRef {
            item: "hdn#12",
            url: Some("https://github.com/jonyardley/hdn/issues/12"),
            attempt: 1,
            sessions,
        }
    }

    fn priced() -> AttemptCost {
        AttemptCost {
            usd: Some(4.5),
            sessions: BTreeMap::from([("9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11".to_owned(), 4.5)]),
        }
    }

    #[test]
    fn run_started_carries_the_caps_under_record_keys() {
        let value = json(&run_started(STAMP, "jonyardley/hdn", &Limits::default()));
        assert_eq!(value["event"], "run_started");
        assert_eq!(value["at"], "2027-01-15T08:00:00Z");
        assert_eq!(
            value["caps"],
            json!({"issues":3,"session_hours":3,"silence_min":45,"spend_24h_usd":150})
        );
    }

    #[test]
    fn picked_names_the_attempt() {
        let value = json(&picked(STAMP, attempt(&sessions())));
        assert_eq!(value["event"], "picked");
        assert_eq!(value["item"], "hdn#12");
        assert_eq!(value["attempt"], 1);
    }

    #[test]
    fn every_park_code_builds_valid_lines() {
        let sessions = sessions();
        for code in ParkCode::ALL {
            let (lines, stop) = park_lines(STAMP, attempt(&sessions), code, priced());
            let [parked, ended] = lines.as_slice() else {
                panic!("two lines for {}", code.as_str());
            };
            let parked = json(parked);
            assert_eq!(parked["event"], "parked");
            assert_eq!(parked["reason"], code.as_str());
            assert_eq!(parked["question"], code.question());
            let ended = json(ended);
            assert_eq!(ended["event"], "attempt_ended");
            assert_eq!(ended["outcome"], code.outcome().as_str());
            assert_eq!(ended["cost_usd"], 4.5);
            assert_eq!(stop.is_some(), code.stops_run(), "{}", code.as_str());
        }
    }

    #[test]
    fn limit_parks_stop_the_run_with_their_code() {
        let sessions = sessions();
        for (code, stop) in [
            (ParkCode::Silence, Stop::Silence),
            (ParkCode::TimeCap, Stop::TimeCap),
        ] {
            let (_, stopped) = park_lines(STAMP, attempt(&sessions), code, priced());
            assert_eq!(stopped, Some(stop));
            let value = json(&run_ended(STAMP, 2, stopped));
            assert_eq!(value["stopped"], code.as_str());
            assert_eq!(value["attempts"], 2);
        }
    }

    #[test]
    fn a_spend_refusal_ends_the_run_with_spend_cap() {
        let value = json(&run_ended(STAMP, 0, Some(Stop::SpendCap)));
        assert_eq!(value["event"], "run_ended");
        assert_eq!(value["stopped"], "spend_cap");
    }

    #[test]
    fn a_run_that_ran_out_of_issues_ends_with_no_stop() {
        let value = json(&run_ended(STAMP, 3, None));
        assert!(value.get("stopped").is_none());
    }

    #[test]
    fn an_unpriced_attempt_leaves_the_cost_out() {
        let sessions = sessions();
        let line = attempt_ended(
            STAMP,
            attempt(&sessions),
            Outcome::Draft,
            AttemptCost::default(),
        );
        let value = json(&line);
        assert!(value.get("cost_usd").is_none());
        assert!(value.get("session_costs").is_none());
    }
}
