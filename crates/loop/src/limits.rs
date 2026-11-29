//! The run's limits from `[limits]`, with docs/loop.md's defaults.

use ostinato_project::Limits as Settings;

pub const DEFAULT_SPEND_24H_USD: f64 = 150.0;
pub const DEFAULT_SESSION_HOURS: u32 = 3;
pub const DEFAULT_SILENCE_MINUTES: u32 = 45;
pub const DEFAULT_ISSUES_PER_RUN: u32 = 3;
pub const SPEND_WINDOW_HOURS: u32 = 24;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub spend_24h_usd: f64,
    pub session_hours: u32,
    pub silence_minutes: u32,
    pub issues_per_run: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("limits.{key} is {value}, which is {problem}")]
pub struct LimitsError {
    pub key: &'static str,
    pub value: String,
    pub problem: LimitProblem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LimitProblem {
    #[error("not a positive limit")]
    NotPositive,
    #[error("too large")]
    TooLarge,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            spend_24h_usd: DEFAULT_SPEND_24H_USD,
            session_hours: DEFAULT_SESSION_HOURS,
            silence_minutes: DEFAULT_SILENCE_MINUTES,
            issues_per_run: DEFAULT_ISSUES_PER_RUN,
        }
    }
}

fn whole(key: &'static str, value: Option<i64>, default: u32) -> Result<u32, LimitsError> {
    match value {
        None => Ok(default),
        Some(given) => {
            let problem = match u32::try_from(given) {
                Ok(limit) if limit > 0 => return Ok(limit),
                Err(_) if given > 0 => LimitProblem::TooLarge,
                Ok(_) | Err(_) => LimitProblem::NotPositive,
            };
            Err(LimitsError {
                key,
                value: given.to_string(),
                problem,
            })
        }
    }
}

impl Limits {
    /// # Errors
    ///
    /// The first limit that is not positive, or too large.
    pub fn from_settings(settings: &Settings) -> Result<Self, LimitsError> {
        let spend_24h_usd = match settings.spend_24h_usd {
            None => DEFAULT_SPEND_24H_USD,
            Some(usd) if usd.is_finite() && usd > 0.0 => usd,
            Some(usd) => {
                return Err(LimitsError {
                    key: "spend_24h_usd",
                    value: usd.to_string(),
                    problem: if usd.is_infinite() && usd > 0.0 {
                        LimitProblem::TooLarge
                    } else {
                        LimitProblem::NotPositive
                    },
                });
            }
        };
        Ok(Self {
            spend_24h_usd,
            session_hours: whole(
                "session_hours",
                settings.session_hours,
                DEFAULT_SESSION_HOURS,
            )?,
            silence_minutes: whole(
                "silence_minutes",
                settings.silence_minutes,
                DEFAULT_SILENCE_MINUTES,
            )?,
            issues_per_run: whole(
                "issues_per_run",
                settings.issues_per_run,
                DEFAULT_ISSUES_PER_RUN,
            )?,
        })
    }

    #[must_use]
    pub fn session_seconds(&self) -> i64 {
        i64::from(self.session_hours) * 3600
    }

    #[must_use]
    pub fn silence_seconds(&self) -> i64 {
        i64::from(self.silence_minutes) * 60
    }

    #[must_use]
    pub fn issues_left(&self, attempts_started: u32) -> bool {
        attempts_started < self.issues_per_run
    }

    /// The `caps` of `run_started`, whose keys differ from `[limits]`.
    #[must_use]
    pub fn caps(&self) -> Vec<(String, f64)> {
        vec![
            ("issues".to_owned(), f64::from(self.issues_per_run)),
            ("session_hours".to_owned(), f64::from(self.session_hours)),
            ("silence_min".to_owned(), f64::from(self.silence_minutes)),
            ("spend_24h_usd".to_owned(), self.spend_24h_usd),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(
        spend: Option<f64>,
        hours: Option<i64>,
        silence: Option<i64>,
        issues: Option<i64>,
    ) -> Settings {
        let mut settings = Settings::default();
        settings.spend_24h_usd = spend;
        settings.session_hours = hours;
        settings.silence_minutes = silence;
        settings.issues_per_run = issues;
        settings
    }

    #[test]
    fn missing_keys_take_the_documented_defaults() {
        let limits = Limits::from_settings(&Settings::default()).unwrap();
        assert_eq!(
            limits,
            Limits {
                spend_24h_usd: 150.0,
                session_hours: 3,
                silence_minutes: 45,
                issues_per_run: 3,
            }
        );
        assert_eq!(limits, Limits::default());
    }

    #[test]
    fn given_keys_override_the_defaults() {
        let limits =
            Limits::from_settings(&settings(Some(20.5), Some(1), Some(10), Some(7))).unwrap();
        assert_eq!(limits.spend_24h_usd, 20.5);
        assert_eq!(limits.session_seconds(), 3600);
        assert_eq!(limits.silence_seconds(), 600);
        assert_eq!(limits.issues_per_run, 7);
    }

    #[test]
    fn a_limit_that_is_not_positive_is_refused_by_name() {
        for (given, key) in [
            (settings(Some(0.0), None, None, None), "spend_24h_usd"),
            (settings(Some(f64::NAN), None, None, None), "spend_24h_usd"),
            (
                settings(Some(f64::INFINITY), None, None, None),
                "spend_24h_usd",
            ),
            (settings(None, Some(0), None, None), "session_hours"),
            (settings(None, None, Some(-5), None), "silence_minutes"),
            (settings(None, None, None, Some(i64::MAX)), "issues_per_run"),
        ] {
            assert_eq!(Limits::from_settings(&given).unwrap_err().key, key);
        }
    }

    #[test]
    fn a_limit_too_large_to_hold_says_so() {
        for (given, key, value) in [
            (
                settings(None, None, None, Some(i64::MAX)),
                "issues_per_run",
                i64::MAX.to_string(),
            ),
            (
                settings(None, Some(i64::from(u32::MAX) + 1), None, None),
                "session_hours",
                (i64::from(u32::MAX) + 1).to_string(),
            ),
            (
                settings(Some(f64::INFINITY), None, None, None),
                "spend_24h_usd",
                "inf".to_owned(),
            ),
        ] {
            let error = Limits::from_settings(&given).unwrap_err();
            assert_eq!(error.problem, LimitProblem::TooLarge, "{key}");
            assert_eq!(
                error.to_string(),
                format!("limits.{key} is {value}, which is too large")
            );
        }
        let negative = Limits::from_settings(&settings(None, None, Some(-5), None)).unwrap_err();
        assert_eq!(negative.problem, LimitProblem::NotPositive);
        assert!(negative.to_string().ends_with("not a positive limit"));
    }

    #[test]
    fn caps_use_the_record_keys() {
        let caps = Limits::default().caps();
        assert_eq!(
            caps,
            vec![
                ("issues".to_owned(), 3.0),
                ("session_hours".to_owned(), 3.0),
                ("silence_min".to_owned(), 45.0),
                ("spend_24h_usd".to_owned(), 150.0),
            ]
        );
    }

    #[test]
    fn issues_run_out_at_the_limit() {
        let limits = Limits::default();
        assert!(limits.issues_left(2));
        assert!(!limits.issues_left(3));
    }
}
