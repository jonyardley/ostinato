//! What a project's sessions cost in a window, from its `attempt_ended`
//! lines: the figure the loop's 24 hour spend limit reads (docs/loop.md).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;

use crate::{Event, Line, RecordError, read, round_usd, utc_seconds};

/// What a project's sessions cost in a window.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Spend {
    /// The sum in US dollars at API prices, rounded to four decimal places.
    Usd(f64),
    /// An attempt in the window names sessions but has no `cost_usd`, so
    /// osti could not price it in full. The limit counts as reached rather
    /// than the attempt counting as nothing.
    Unpriced {
        /// The attempt's item.
        item: String,
        /// When the attempt ended.
        at: String,
    },
}

/// [`Spend`] read from a record file, with the lines it had to skip.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SpendRead {
    /// The spend in the window.
    pub spend: Spend,
    /// Lines that break the format and were skipped, with their line
    /// numbers and what is wrong with each. A reader warns of each, since
    /// one may have held a cost.
    pub malformed: Vec<(usize, String)>,
}

/// The spend of the `attempt_ended` lines in `lines` at or after `since`,
/// in seconds since 1970. Each session counts once, at its latest figure in
/// `session_costs`, since that is everything it has cost so far. A line with
/// no `session_costs` counts its `cost_usd`. A line that names sessions but
/// has no `cost_usd` makes the whole window [`Spend::Unpriced`].
#[must_use]
pub fn spend_since(lines: &[Line], since: i64) -> Spend {
    let mut latest: BTreeMap<&str, f64> = BTreeMap::new();
    let mut unsplit = 0.0;
    for line in lines {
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
        if utc_seconds(&line.at).is_none_or(|at| at < since) {
            continue;
        }
        if !sessions.is_empty() && cost_usd.is_none() {
            return Spend::Unpriced {
                item: item.clone(),
                at: line.at.clone(),
            };
        }
        if session_costs.is_empty() {
            unsplit += cost_usd.unwrap_or(0.0);
        }
        for (session, usd) in session_costs {
            latest.insert(session, *usd);
        }
    }
    Spend::Usd(round_usd(latest.values().sum::<f64>() + unsplit))
}

/// The spend in the `hours` before `now`, in seconds since 1970, from the
/// record at `path`, as [`spend_since`] sums it. No record yet is no spend.
/// Torn lines are skipped; malformed ones are skipped and listed.
///
/// # Errors
///
/// [`RecordError::Io`] when the record exists but cannot be read, so the
/// caller stops rather than spend blind.
pub fn read_spend(path: &Path, now: i64, hours: u32) -> Result<SpendRead, RecordError> {
    let since = now - i64::from(hours) * 3600;
    match read(path) {
        Ok(record) => Ok(SpendRead {
            spend: spend_since(&record.lines, since),
            malformed: record.malformed,
        }),
        Err(RecordError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            Ok(SpendRead {
                spend: Spend::Usd(0.0),
                malformed: Vec::new(),
            })
        }
        Err(err) => Err(err),
    }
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

    fn temp(name: &str, text: Option<&str>) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ostinato-spend-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("record.jsonl");
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        path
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

    #[test]
    fn a_torn_line_is_skipped_and_a_malformed_one_listed() {
        let text = format!(
            "{}\n{{\"v\":1,\"event\":\"attempt_ended\"}}\n{}\n{{\"v\":1,\"at\":\"{}\",\"run\":\"r\",\"event\":\"attempt_ended\",\"cost_",
            costs(2, &[("s1", 12.0)]),
            ended(1, r#","cost_usd":3"#),
            format_utc(NOW)
        );
        let path = temp("torn", Some(&text));
        let read = read_spend(&path, NOW, 24).unwrap();
        assert_eq!(read.spend, Spend::Usd(15.0));
        assert_eq!(read.malformed.len(), 1);
        assert_eq!(read.malformed[0].0, 2);
    }

    #[test]
    fn the_window_is_the_hours_given() {
        let text = format!(
            "{}\n{}\n",
            costs(5, &[("s1", 7.0)]),
            costs(1, &[("s2", 2.0)])
        );
        let path = temp("hours", Some(&text));
        assert_eq!(read_spend(&path, NOW, 2).unwrap().spend, Spend::Usd(2.0));
        assert_eq!(read_spend(&path, NOW, 6).unwrap().spend, Spend::Usd(9.0));
    }

    #[test]
    fn no_record_yet_is_no_spend() {
        let path = temp("missing", None);
        assert_eq!(read_spend(&path, NOW, 24).unwrap().spend, Spend::Usd(0.0));
    }

    #[test]
    fn a_record_that_cannot_be_read_is_an_error() {
        let path = temp("unreadable", None);
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(
            read_spend(&path, NOW, 24),
            Err(RecordError::Io { .. })
        ));
    }
}
