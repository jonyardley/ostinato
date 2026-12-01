//! The reviewer's and QA's verdicts, read from each one's last message, and
//! the questions osti parks with when a checker does not come back clean.

use crate::park::{ParkCode, quoted};

/// A checker session osti starts after the builder, on the builder's last
/// commit: the reviewer, then QA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checker {
    Reviewer,
    Qa,
}

impl Checker {
    /// Its name inside a sentence.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reviewer => "the reviewer",
            Self::Qa => "QA",
        }
    }

    /// Its name at the start of a sentence.
    #[must_use]
    pub const fn subject(self) -> &'static str {
        match self {
            Self::Reviewer => "The reviewer",
            Self::Qa => "QA",
        }
    }

    /// The `stage` line's name once its session finishes.
    #[must_use]
    pub const fn stage(self) -> &'static str {
        match self {
            Self::Reviewer => "reviewed",
            Self::Qa => "qa",
        }
    }
}

/// What a checker's last message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// The reviewer said only "No findings.", or every line QA wrote passed.
    Clean,
    /// The reviewer's findings, or QA's report with a "Fail:" line.
    Found(String),
    /// A message osti cannot read as a verdict, or none at all.
    Unreadable(Option<String>),
}

/// Reads `checker`'s verdict from its last message `said`.
#[must_use]
pub fn read_verdict(checker: Checker, said: Option<&str>) -> Checked {
    let Some(text) = said.map(str::trim).filter(|text| !text.is_empty()) else {
        return Checked::Unreadable(None);
    };
    let found = || Checked::Found(text.to_owned());
    match checker {
        Checker::Reviewer if matches!(text, "No findings." | "No findings") => Checked::Clean,
        Checker::Reviewer => found(),
        Checker::Qa => {
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            if lines.iter().any(|line| line.starts_with("Fail:")) {
                found()
            } else if lines.iter().all(|line| line.starts_with("Pass:")) {
                Checked::Clean
            } else {
                Checked::Unreadable(Some(text.to_owned()))
            }
        }
    }
}

const ASK: &str = "Should the loop try again, or does the plan need a change?";

/// The park code and question for a verdict that is not clean, with the
/// checker's own words fenced; `None` when it is clean. Findings park
/// with `failed_rounds` until the fix rounds (#71) exist.
#[must_use]
pub fn verdict_question(checker: Checker, verdict: &Checked) -> Option<(ParkCode, String)> {
    let said = |text: &str| {
        quoted(text).map_or_else(
            || " ".to_owned(),
            |quote| format!(" It said:\n\n{quote}\n\n"),
        )
    };
    let subject = checker.subject();
    match verdict {
        Checked::Clean => None,
        Checked::Found(text) => {
            let what = match checker {
                Checker::Reviewer => "found problems",
                Checker::Qa => "failed a \"Done looks like\" line",
            };
            Some((
                ParkCode::FailedRounds,
                format!(
                    "{subject} {what}, and the loop has no fix round yet, so osti opened no \
                     draft.{}Should the plan change, or should someone take this by hand?",
                    said(text)
                ),
            ))
        }
        Checked::Unreadable(Some(text)) => Some((
            ParkCode::NoDraft,
            format!(
                "{subject} ended with a message osti cannot read as a verdict, so osti opened \
                 no draft.{}{ASK}",
                said(text)
            ),
        )),
        Checked::Unreadable(None) => Some((
            ParkCode::NoDraft,
            format!(
                "osti could not read the last message of {}, so it opened no draft. {ASK}",
                checker.name()
            ),
        )),
    }
}

/// The question for a session that changed the builder's work: `who`
/// did `what`, so osti could not tell what the checkers checked.
#[must_use]
pub fn changed_question(who: &str, what: &str) -> String {
    format!(
        "{who} {what}, so osti cannot be sure the reviewer and QA checked what would ship, and \
         opened no draft. {ASK}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviewer_is_clean_only_with_no_findings() {
        for clean in ["No findings.", "  No findings\n", "No findings"] {
            assert_eq!(read_verdict(Checker::Reviewer, Some(clean)), Checked::Clean);
        }
        for found in ["No findings!", "no findings.", "No findings.\nBut one nit."] {
            assert_eq!(
                read_verdict(Checker::Reviewer, Some(found)),
                Checked::Found(found.trim().to_owned()),
                "{found}"
            );
        }
        assert_eq!(
            read_verdict(Checker::Reviewer, Some("  ")),
            Checked::Unreadable(None)
        );
        assert_eq!(
            read_verdict(Checker::Reviewer, None),
            Checked::Unreadable(None)
        );
    }

    #[test]
    fn qa_is_clean_only_when_every_line_passes() {
        let clean = "Pass: the notes show.\n\n  Pass: the list sorts.\n";
        assert_eq!(read_verdict(Checker::Qa, Some(clean)), Checked::Clean);
        let failed = "Pass: the notes show.\nFail: the list does not sort.";
        assert_eq!(
            read_verdict(Checker::Qa, Some(failed)),
            Checked::Found(failed.to_owned())
        );
        for unread in [
            "All good.",
            "Pass: the notes show.\nI also looked round.",
            "Blocked: it needs a sign-in.",
            "- Pass: the notes show.",
        ] {
            assert_eq!(
                read_verdict(Checker::Qa, Some(unread)),
                Checked::Unreadable(Some(unread.to_owned())),
                "{unread}"
            );
        }
        assert_eq!(read_verdict(Checker::Qa, None), Checked::Unreadable(None));
    }

    #[test]
    fn findings_park_with_failed_rounds_and_the_words_fenced() {
        let found = Checked::Found("src/a.rs:3 drops the error".to_owned());
        let (code, asked) = verdict_question(Checker::Reviewer, &found).unwrap();
        assert_eq!(code, ParkCode::FailedRounds);
        assert!(asked.starts_with("The reviewer found problems, and the loop has no fix round"));
        assert!(asked.contains("\n\n```\nsrc/a.rs:3 drops the error\n```\n\n"));
        let (code, asked) =
            verdict_question(Checker::Qa, &Checked::Unreadable(Some("Hmm".to_owned()))).unwrap();
        assert_eq!(code, ParkCode::NoDraft);
        assert!(asked.contains("```\nHmm\n```"), "{asked}");
        let (_, asked) = verdict_question(Checker::Qa, &Checked::Unreadable(None)).unwrap();
        assert!(asked.starts_with("osti could not read the last message of QA"));
        assert_eq!(verdict_question(Checker::Qa, &Checked::Clean), None);
    }
}
