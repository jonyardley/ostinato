//! The spend limit, checked before each session.

use ostinato_record::{RecordError, Spend, SpendRead};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SpendRefusal {
    #[error("the loop's sessions cost ${usd} in the last 24 hours, at or past the ${limit} limit")]
    Reached { usd: f64, limit: f64 },
    #[error(
        "the attempt at {item} that ended at {at} could not be priced, so the spend limit counts as reached"
    )]
    Unpriced { item: String, at: String },
    #[error("{what}, and it may hold a cost, so the spend limit counts as reached")]
    Unread { what: String },
    #[error(
        "the spend figure is not a number, so osti cannot read it and the spend limit counts as reached"
    )]
    NotANumber,
    #[error("osti does not know this kind of spend, so the spend limit counts as reached")]
    Unknown,
    #[error("the run record could not be read ({0}), so the spend limit counts as reached")]
    Record(String),
}

/// # Errors
///
/// Why no session may start.
pub fn check_spend(spend: &Spend, limit: f64) -> Result<f64, SpendRefusal> {
    match spend {
        Spend::Usd(usd) if usd.is_nan() => Err(SpendRefusal::NotANumber),
        Spend::Usd(usd) if *usd < limit => Ok(*usd),
        Spend::Usd(usd) => Err(SpendRefusal::Reached { usd: *usd, limit }),
        Spend::Unpriced { item, at } => Err(SpendRefusal::Unpriced {
            item: item.clone(),
            at: at.clone(),
        }),
        Spend::Unread { what } => Err(SpendRefusal::Unread { what: what.clone() }),
        _ => Err(SpendRefusal::Unknown),
    }
}

/// # Errors
///
/// As [`check_spend`], or when the record could not be read.
pub fn spend_gate(read: &Result<SpendRead, RecordError>, limit: f64) -> Result<f64, SpendRefusal> {
    match read {
        Ok(read) => check_spend(&read.spend, limit),
        Err(error) => Err(SpendRefusal::Record(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ostinato_record::read_spend;

    use super::*;

    #[test]
    fn a_priced_figure_under_the_limit_starts() {
        assert_eq!(check_spend(&Spend::Usd(0.0), 150.0), Ok(0.0));
        assert_eq!(check_spend(&Spend::Usd(149.9999), 150.0), Ok(149.9999));
    }

    #[test]
    fn a_figure_at_or_past_the_limit_refuses() {
        for usd in [150.0, 150.0001, 900.0, f64::INFINITY] {
            assert_eq!(
                check_spend(&Spend::Usd(usd), 150.0),
                Err(SpendRefusal::Reached { usd, limit: 150.0 })
            );
        }
    }

    #[test]
    fn a_figure_that_is_not_a_number_refuses_as_unreadable() {
        let refusal = check_spend(&Spend::Usd(f64::NAN), 150.0).unwrap_err();
        assert_eq!(refusal, SpendRefusal::NotANumber);
        assert!(refusal.to_string().contains("cannot read"));
    }

    #[test]
    fn an_unpriced_attempt_refuses_with_its_item() {
        let refusal = check_spend(
            &Spend::Unpriced {
                item: "hdn#12".to_owned(),
                at: "2026-11-29T10:00:00Z".to_owned(),
            },
            150.0,
        )
        .unwrap_err();
        assert!(refusal.to_string().contains("hdn#12"));
    }

    #[test]
    fn an_unread_line_refuses_with_why() {
        let refusal = check_spend(
            &Spend::Unread {
                what: "line 4 is not JSON".to_owned(),
            },
            150.0,
        )
        .unwrap_err();
        assert!(refusal.to_string().starts_with("line 4 is not JSON"));
    }

    #[test]
    fn a_record_that_cannot_be_read_refuses() {
        let read = Err(RecordError::Invalid("bad project name".to_owned()));
        let refusal = spend_gate(&read, 150.0).unwrap_err();
        assert!(refusal.to_string().contains("bad project name"));
    }

    #[test]
    fn no_record_yet_is_no_spend_and_starts() {
        let read = read_spend(Path::new("/nonexistent/ostinato/no-record"), 0, 24);
        assert_eq!(spend_gate(&read, 150.0), Ok(0.0));
    }

    #[test]
    fn every_refusal_says_the_limit_counts_as_reached() {
        for refusal in [
            SpendRefusal::Unpriced {
                item: "a#1".to_owned(),
                at: "t".to_owned(),
            },
            SpendRefusal::Unread {
                what: "w".to_owned(),
            },
            SpendRefusal::NotANumber,
            SpendRefusal::Unknown,
            SpendRefusal::Record("r".to_owned()),
        ] {
            assert!(refusal.to_string().contains("counts as reached"));
        }
    }
}
