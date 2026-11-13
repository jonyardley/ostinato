//! UTC timestamps as the record writes them: `2026-11-13T14:02:11Z`, with
//! fractions of a second allowed when reading. Std only, so the record has
//! no clock crate to keep up to date.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::RecordError;

/// The time now, in UTC, to the second, as the record writes it.
///
/// # Errors
///
/// [`RecordError::Clock`] when the system clock is set before 1970.
pub fn now_utc() -> Result<String, RecordError> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| RecordError::Clock)?;
    let seconds = i64::try_from(since.as_secs()).map_err(|_| RecordError::Clock)?;
    Ok(format_utc(seconds))
}

/// Writes `seconds` since 1970 as a UTC timestamp.
#[must_use]
pub fn format_utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let in_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    )
}

/// Seconds since 1970 for a UTC timestamp such as `2026-11-13T14:02:11Z`,
/// or `None` when it is not one. A fraction of a second is allowed and
/// dropped. Only `Z` is accepted as the zone, since the record is in UTC.
#[must_use]
pub fn utc_seconds(at: &str) -> Option<i64> {
    let rest = at.strip_suffix('Z')?;
    let (date, time) = rest.split_once('T')?;
    let mut date_parts = date.split('-');
    let year = number(date_parts.next()?, 4)?;
    let month = number(date_parts.next()?, 2)?;
    let day = number(date_parts.next()?, 2)?;
    if date_parts.next().is_some() {
        return None;
    }
    let (clock, fraction) = match time.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (time, None),
    };
    if let Some(fraction) = fraction
        && (fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let mut clock_parts = clock.split(':');
    let hour = number(clock_parts.next()?, 2)?;
    let minute = number(clock_parts.next()?, 2)?;
    let second = number(clock_parts.next()?, 2)?;
    if clock_parts.next().is_some() {
        return None;
    }
    let valid = (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    valid.then(|| days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// `text` as a number when it is exactly `width` ASCII digits.
fn number(text: &str, width: usize) -> Option<i64> {
    if text.len() != width || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a date in the proleptic Gregorian calendar,
/// after Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date for a count of days since 1970-01-01, the inverse of
/// [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_times_round_trip() {
        for (text, seconds) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2026-11-13T14:02:11Z", 1_794_578_531),
            ("1969-12-31T23:59:59Z", -1),
        ] {
            assert_eq!(utc_seconds(text), Some(seconds), "{text}");
            assert_eq!(format_utc(seconds), text);
        }
    }

    #[test]
    fn every_day_for_a_few_centuries_round_trips() {
        let mut seconds = -100 * 365 * 86_400;
        while seconds < 400 * 365 * 86_400 {
            let text = format_utc(seconds);
            assert_eq!(utc_seconds(&text), Some(seconds), "{text}");
            seconds += 86_400 + 3_607;
        }
    }

    #[test]
    fn fractions_are_allowed_and_dropped() {
        assert_eq!(utc_seconds("1970-01-01T00:00:01.250Z"), Some(1));
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "",
            "2026-11-13",
            "2026-11-13T14:02:11",
            "2026-11-13T14:02:11+00:00",
            "2026-11-13 14:02:11Z",
            "2026-13-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-11-31T00:00:00Z",
            "2026-11-13T24:00:00Z",
            "2026-11-13T14:60:00Z",
            "2026-11-13T14:02:60Z",
            "2026-11-13T14:02:11.Z",
            "2026-11-13T14:02:11.x1Z",
            "26-11-13T14:02:11Z",
            "2026-1-13T14:02:11Z",
            "2026-11-13T14:02:11:00Z",
            "+026-11-13T14:02:11Z",
        ] {
            assert_eq!(utc_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn now_is_a_valid_time() {
        let now = now_utc().unwrap();
        assert!(utc_seconds(&now).is_some(), "{now}");
    }
}
