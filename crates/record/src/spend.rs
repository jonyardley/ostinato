//! What a project's sessions cost in a window, from its `attempt_ended`
//! lines: the figure the loop's 24 hour spend limit reads (docs/loop.md).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;

use crate::store::{Scanned, scan};
use crate::{Event, Line, RecordError, VERSION, round_usd, utc_seconds};

/// What a project's sessions cost in a window.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Spend {
    /// The sum in US dollars at API prices, rounded to four decimal places.
    Usd(f64),
    /// An attempt in the window names sessions but has no `cost_usd`, or
    /// splits its cost without pricing every session, so osti could not
    /// price it in full. The limit counts as reached rather than the
    /// attempt counting as nothing.
    Unpriced {
        /// The attempt's item.
        item: String,
        /// When the attempt ended.
        at: String,
    },
    /// A line osti could not read may have held a cost in the window, so
    /// the limit counts as reached rather than the line counting as
    /// nothing.
    Unread {
        /// Which line, and why osti could not read it.
        what: String,
    },
}

/// [`Spend`] read from a record file, with the lines it had to skip.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpendRead {
    /// The spend in the window.
    pub spend: Spend,
    /// Lines skipped that may have held a cost, with their line numbers
    /// and why each was skipped: malformed lines, lines of a newer version
    /// and torn lines before the last. A reader warns of each.
    pub unread: Vec<(usize, String)>,
}

/// The spend of the `attempt_ended` lines in `lines` at or after `since`,
/// in seconds since 1970. Each session counts once, at its latest figure in
/// `session_costs`, since that is everything it has cost so far. A line with
/// no `session_costs` counts its `cost_usd`, unless every session it names
/// has a figure in a later line's `session_costs`. A line that names
/// sessions but has no `cost_usd`, or whose `session_costs` misses one of
/// its sessions, makes the whole window [`Spend::Unpriced`], unless a later
/// line's `session_costs` prices every session it missed, and an
/// `attempt_ended` stamped with a time osti cannot read makes it
/// [`Spend::Unread`].
#[must_use]
pub fn spend_since(lines: &[Line], since: i64) -> Spend {
    let mut latest: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    let mut unsplit: Vec<(usize, &[String], f64)> = Vec::new();
    let mut pending: Vec<(usize, &String, &String, Vec<&str>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Event::AttemptEnded {
            item,
            cost_usd,
            sessions,
            session_costs,
            ..
        } = &line.event
        else {
            continue;
        };
        let Some(at) = utc_seconds(&line.at) else {
            return Spend::Unread {
                what: format!(
                    "the attempt at {item} is stamped {:?}, a time osti cannot read",
                    line.at
                ),
            };
        };
        if at < since {
            continue;
        }
        let unpriced: Vec<&str> = sessions
            .iter()
            .filter(|session| {
                if session_costs.is_empty() {
                    cost_usd.is_none()
                } else {
                    !session_costs.contains_key(*session)
                }
            })
            .map(String::as_str)
            .collect();
        if !unpriced.is_empty() {
            pending.push((index, item, &line.at, unpriced));
        } else if session_costs.is_empty() {
            unsplit.push((index, sessions, cost_usd.unwrap_or(0.0)));
        }
        for (session, usd) in session_costs {
            latest.insert(session, (index, *usd));
        }
    }
    let split_later =
        |index: usize, session: &str| latest.get(session).is_some_and(|(later, _)| *later > index);
    if let Some((_, item, at, _)) = pending.iter().find(|(index, _, _, unpriced)| {
        !unpriced.iter().all(|session| split_later(*index, session))
    }) {
        return Spend::Unpriced {
            item: (*item).clone(),
            at: (*at).clone(),
        };
    }
    let unsplit_sum: f64 = unsplit
        .iter()
        .filter(|(index, sessions, _)| {
            sessions.is_empty() || !sessions.iter().all(|session| split_later(*index, session))
        })
        .map(|(_, _, usd)| usd)
        .sum();
    let split_sum: f64 = latest.values().map(|(_, usd)| usd).sum();
    Spend::Usd(round_usd(split_sum + unsplit_sum))
}

/// The spend in the `hours` before `now`, in seconds since 1970, from the
/// record at `path`, as [`spend_since`] sums it. No record yet is no spend.
/// A torn last line, which may be a write still under way, is skipped, as
/// is a line of an event this version does not know. A torn line before the
/// last is skipped and listed: a write killed part way, which `append`
/// leaves in the record for good, so it cannot hold the limit. A malformed
/// line or a line of a newer version is skipped and listed, and makes the
/// spend [`Spend::Unread`] unless it is a JSON object whose `at` is before
/// the window.
///
/// # Errors
///
/// [`RecordError::Io`] when the record exists but cannot be read, so the
/// caller stops rather than spend blind.
pub fn read_spend(path: &Path, now: i64, hours: u32) -> Result<SpendRead, RecordError> {
    let since = now - i64::from(hours) * 3600;
    let scanned = match scan(path) {
        Ok(scanned) => scanned,
        Err(RecordError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Ok(SpendRead {
                spend: Spend::Usd(0.0),
                unread: Vec::new(),
            });
        }
        Err(err) => return Err(err),
    };
    let last = scanned.len();
    let mut lines = Vec::new();
    let mut unread = Vec::new();
    let mut held = None;
    for (number, outcome) in scanned {
        let (why, text) = match outcome {
            Scanned::Line(line) => {
                lines.push(line);
                continue;
            }
            Scanned::Skipped { why, text } if newer(&text) => (why, Some(text)),
            Scanned::Torn if number < last => {
                unread.push((number, "torn, a write that did not finish".to_owned()));
                continue;
            }
            Scanned::Skipped { .. } | Scanned::Torn => continue,
            Scanned::Invalid { why, text } => (why, text),
        };
        let before = text
            .as_deref()
            .and_then(stamped)
            .is_some_and(|at| at < since);
        if !before && held.is_none() {
            held = Some(Spend::Unread {
                what: format!("line {number} could not be read: {why}"),
            });
        }
        unread.push((number, why));
    }
    let spend = held.unwrap_or_else(|| spend_since(&lines, since));
    Ok(SpendRead { spend, unread })
}

/// True when `text` is a JSON object whose `v` is newer than this reader.
fn newer(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.get("v").and_then(Value::as_u64))
        .is_some_and(|v| v > u64::from(VERSION))
}

/// The time in `text`'s `at`, in seconds since 1970, when `text` is a JSON
/// object with an `at` osti can read.
fn stamped(text: &str) -> Option<i64> {
    let value = serde_json::from_str::<Value>(text).ok()?;
    utc_seconds(value.get("at")?.as_str()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Parsed, format_utc, parse_line};

    const NOW: i64 = 1_794_578_531;

    fn ended(hours_ago: i64, fields: &str) -> String {
        format!(
            r#"{{"v":1,"at":"{}","run":"r-old","event":"attempt_ended","item":"intrada#9","outcome":"draft"{fields}}}"#,
            format_utc(NOW - hours_ago * 3600)
        )
    }

    fn costs(hours_ago: i64, split: &[(&str, f64)]) -> String {
        let sessions: Vec<String> = split.iter().map(|(id, _)| format!("{id:?}")).collect();
        let costs: Vec<String> = split
            .iter()
            .map(|(id, usd)| format!("{id:?}:{usd}"))
            .collect();
        let total: f64 = split.iter().map(|(_, usd)| usd).sum();
        ended(
            hours_ago,
            &format!(
                r#","cost_usd":{total},"sessions":[{}],"session_costs":{{{}}}"#,
                sessions.join(","),
                costs.join(",")
            ),
        )
    }

    fn lines(texts: &[String]) -> Vec<Line> {
        texts
            .iter()
            .map(|text| match parse_line(text).unwrap() {
                Parsed::Line(line) => line,
                Parsed::Skipped(why) => panic!("{why}"),
            })
            .collect()
    }

    fn day(texts: &[String]) -> Spend {
        spend_since(&lines(texts), NOW - 24 * 3600)
    }

    /// A record file in a fresh folder, removed when dropped.
    struct Temp {
        dir: std::path::PathBuf,
        path: std::path::PathBuf,
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn temp(name: &str, text: Option<&str>) -> Temp {
        let dir =
            std::env::temp_dir().join(format!("ostinato-spend-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("record.jsonl");
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        Temp { dir, path }
    }

    #[test]
    fn each_session_counts_once_at_its_latest_figure() {
        let spend = day(&[
            costs(3, &[("s1", 100.0)]),
            costs(2, &[("s1", 140.0)]),
            costs(1, &[("s2", 10.5)]),
        ]);
        assert_eq!(spend, Spend::Usd(150.5));
    }

    #[test]
    fn lines_before_the_window_are_left_out_and_a_cost_with_no_split_counts() {
        let spend = day(&[
            costs(30, &[("s1", 500.0)]),
            costs(2, &[("s1", 100.0)]),
            costs(1, &[("s2", 40.0)]),
            ended(1, r#","cost_usd":9.25"#),
        ]);
        assert_eq!(spend, Spend::Usd(149.25));
    }

    #[test]
    fn other_events_cost_nothing() {
        let picked = format!(
            r#"{{"v":1,"at":"{}","run":"r","event":"picked","item":"intrada#9","attempt":1}}"#,
            format_utc(NOW)
        );
        assert_eq!(day(&[picked]), Spend::Usd(0.0));
    }

    #[test]
    fn an_attempt_osti_could_not_price_holds_the_limit() {
        let unpriced = Spend::Unpriced {
            item: "intrada#9".to_owned(),
            at: format_utc(NOW - 3600),
        };
        assert_eq!(day(&[ended(1, r#","sessions":["s9"]"#)]), unpriced);
        let partial = ended(1, r#","sessions":["s1","s2"],"session_costs":{"s1":5}"#);
        assert_eq!(day(&[costs(2, &[("s3", 1.0)]), partial]), unpriced);
    }

    #[test]
    fn no_session_to_price_or_an_unpriced_attempt_before_the_window_costs_nothing() {
        let spend = day(&[ended(1, ""), ended(30, r#","sessions":["s9"]"#)]);
        assert_eq!(spend, Spend::Usd(0.0));
    }

    fn unread(name: &str, texts: &[String]) -> SpendRead {
        let temp = temp(name, Some(&(texts.join("\n") + "\n")));
        read_spend(&temp.path, NOW, 24).unwrap()
    }

    #[test]
    fn a_torn_last_line_is_skipped() {
        let text = format!(
            "{}\n{{\"v\":1,\"at\":\"{}\",\"run\":\"r\",\"event\":\"attempt_ended\",\"cost_",
            costs(2, &[("s1", 12.0)]),
            format_utc(NOW)
        );
        let temp = temp("torn", Some(&text));
        let read = read_spend(&temp.path, NOW, 24).unwrap();
        assert_eq!(read.spend, Spend::Usd(12.0));
        assert_eq!(read.unread, Vec::<(usize, String)>::new());
    }

    #[test]
    fn a_malformed_line_holds_the_limit_and_is_listed() {
        let bad_cost = ended(1, r#","cost_usd":"40""#);
        let read = unread("cost", &[costs(2, &[("s1", 12.0)]), bad_cost]);
        assert!(matches!(&read.spend, Spend::Unread { what } if what.contains("line 2")));
        assert_eq!(read.unread.len(), 1);
        assert_eq!(read.unread[0].0, 2);
        let bad_json = r#"{"v":1,"event":"attempt_ended"}"#.to_owned();
        let read = unread("json", &[bad_json, costs(2, &[("s1", 12.0)])]);
        assert!(matches!(read.spend, Spend::Unread { .. }));
    }

    #[test]
    fn a_malformed_line_stamped_before_the_window_costs_nothing() {
        let old = ended(30, r#","cost_usd":"40""#);
        let read = unread("old", &[old, costs(2, &[("s1", 12.0)])]);
        assert_eq!(read.spend, Spend::Usd(12.0));
        assert_eq!(read.unread.len(), 1);
    }

    #[test]
    fn a_newer_version_holds_the_limit_and_an_unknown_event_does_not() {
        let newer = ended(1, r#","cost_usd":3"#).replacen(r#""v":1"#, r#""v":2"#, 1);
        let read = unread("newer", &[newer]);
        assert!(matches!(read.spend, Spend::Unread { .. }));
        assert_eq!(read.unread[0].0, 1);
        let unknown = format!(
            r#"{{"v":1,"at":"{}","run":"r","event":"tuned","cost_usd":3}}"#,
            format_utc(NOW)
        );
        let read = unread("unknown", &[unknown, costs(1, &[("s1", 2.0)])]);
        assert_eq!(read.spend, Spend::Usd(2.0));
        assert_eq!(read.unread, Vec::<(usize, String)>::new());
    }

    #[test]
    fn a_torn_line_before_the_last_is_listed() {
        let torn = format!(
            r#"{{"v":1,"at":"{}","run":"r","event":"attempt_ended","cost_"#,
            format_utc(NOW)
        );
        let read = unread("midtorn", &[torn, costs(1, &[("s1", 2.0)])]);
        assert_eq!(read.spend, Spend::Usd(2.0));
        assert_eq!(read.unread.len(), 1);
        assert_eq!(read.unread[0].0, 1);
    }

    #[test]
    fn an_attempt_stamped_with_a_time_osti_cannot_read_holds_the_limit() {
        let good = ended(1, r#","cost_usd":3"#);
        let bad = good.replacen(&format_utc(NOW - 3600), "yesterday", 1);
        assert!(matches!(unread("at", &[bad]).spend, Spend::Unread { .. }));
        let mut kept = lines(&[good]);
        kept[0].at = "yesterday".to_owned();
        assert!(matches!(
            spend_since(&kept, NOW - 24 * 3600),
            Spend::Unread { .. }
        ));
    }

    #[test]
    fn a_split_that_misses_a_session_holds_the_limit() {
        let partial = ended(
            1,
            r#","cost_usd":12,"sessions":["s1","s2"],"session_costs":{"s1":5}"#,
        );
        assert_eq!(
            day(&[partial]),
            Spend::Unpriced {
                item: "intrada#9".to_owned(),
                at: format_utc(NOW - 3600),
            }
        );
    }

    #[test]
    fn a_later_figure_for_every_unpriced_session_cures_an_earlier_mention() {
        let unpriced = ended(3, r#","sessions":["s9"]"#);
        assert_eq!(
            day(&[unpriced.clone(), costs(1, &[("s9", 4.0)])]),
            Spend::Usd(4.0)
        );
        let partial = ended(3, r#","sessions":["s1","s2"],"session_costs":{"s1":5}"#);
        assert_eq!(
            day(&[partial.clone(), costs(1, &[("s2", 2.0)])]),
            Spend::Usd(7.0)
        );
        let held = Spend::Unpriced {
            item: "intrada#9".to_owned(),
            at: format_utc(NOW - 3 * 3600),
        };
        assert_eq!(day(&[costs(4, &[("s9", 4.0)]), unpriced.clone()]), held);
        assert_eq!(day(&[partial, costs(1, &[("s3", 2.0)])]), held);
        let two = ended(3, r#","sessions":["s8","s9"]"#);
        assert_eq!(day(&[two, costs(1, &[("s9", 4.0)])]), held);
    }

    #[test]
    fn a_cost_with_no_split_is_not_counted_again_when_a_later_line_splits_it() {
        let unsplit = ended(3, r#","cost_usd":12,"sessions":["s1","s2"]"#);
        let later = costs(1, &[("s1", 8.0), ("s2", 6.0)]);
        assert_eq!(day(&[unsplit.clone(), later.clone()]), Spend::Usd(14.0));
        let part = costs(1, &[("s1", 8.0)]);
        assert_eq!(day(&[unsplit.clone(), part]), Spend::Usd(20.0));
        assert_eq!(day(&[later, unsplit]), Spend::Usd(26.0));
    }

    #[test]
    fn the_window_is_the_hours_given() {
        let text = format!(
            "{}\n{}\n",
            costs(5, &[("s1", 7.0)]),
            costs(1, &[("s2", 2.0)])
        );
        let temp = temp("hours", Some(&text));
        assert_eq!(
            read_spend(&temp.path, NOW, 2).unwrap().spend,
            Spend::Usd(2.0)
        );
        assert_eq!(
            read_spend(&temp.path, NOW, 6).unwrap().spend,
            Spend::Usd(9.0)
        );
    }

    #[test]
    fn no_record_yet_is_no_spend() {
        let temp = temp("missing", None);
        assert_eq!(
            read_spend(&temp.path, NOW, 24).unwrap().spend,
            Spend::Usd(0.0)
        );
    }

    #[test]
    fn a_record_that_cannot_be_read_is_an_error() {
        let temp = temp("unreadable", None);
        std::fs::create_dir(&temp.path).unwrap();
        assert!(matches!(
            read_spend(&temp.path, NOW, 24),
            Err(RecordError::Io { .. })
        ));
    }
}
