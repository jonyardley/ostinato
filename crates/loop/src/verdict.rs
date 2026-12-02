//! The reviewer's and QA's verdicts, read from each one's last message, and
//! the questions osti parks with when a checker does not come back clean.

use crate::park::{DraftAt, ParkCode, quoted};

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

    /// The end of its clone's folder name, so each checker has its own.
    #[must_use]
    pub const fn folder(self) -> &'static str {
        match self {
            Self::Reviewer => "review",
            Self::Qa => "qa",
        }
    }
}

/// What a checker's last message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// The reviewer said only "No findings.", or QA wrote one "Pass:" line
    /// for each "Done looks like" line and nothing else.
    Clean,
    /// The reviewer's findings, or QA's report with a "Fail:" line.
    Found(String),
    /// QA passed every line it wrote, but wrote `passed` lines where the
    /// plan has `done`.
    Miscounted {
        said: String,
        passed: usize,
        done: usize,
    },
    /// A message osti cannot read as a verdict, or none at all.
    Unreadable(Option<String>),
}

/// Reads `checker`'s verdict from its last message `said`; `done` is how
/// many "Done looks like" lines the plan has, one "Pass:" line each.
#[must_use]
pub fn read_verdict(checker: Checker, said: Option<&str>, done: usize) -> Checked {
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
            } else if !lines.iter().all(|line| line.starts_with("Pass:")) {
                Checked::Unreadable(Some(text.to_owned()))
            } else if lines.len() == done {
                Checked::Clean
            } else {
                Checked::Miscounted {
                    said: text.to_owned(),
                    passed: lines.len(),
                    done,
                }
            }
        }
    }
}

const ASK: &str = "Should the loop try again, or does the plan need a change?";

/// How osti parks a verdict that is not clean: the code, the question the
/// issue is told in fixed words, and the question the run record keeps,
/// which alone quotes the checker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictPark {
    pub code: ParkCode,
    pub told: String,
    pub recorded: String,
}

/// How osti parks when `checker` still found something, `text`, after the
/// second fix round.
#[must_use]
pub fn findings_question(checker: Checker, text: &str, draft: &DraftAt) -> VerdictPark {
    let what = match checker {
        Checker::Reviewer => "found problems",
        Checker::Qa => "failed a \"Done looks like\" line",
    };
    let head = format!(
        "{} {what} after two fix rounds, so osti {}.",
        checker.subject(),
        draft.left()
    );
    let tail = "Should the plan change, or should someone take this by hand?";
    parked(checker, ParkCode::FailedRounds, &head, tail, Some(text))
}

/// How osti parks `checker`'s `verdict`; `None` when it is clean.
#[must_use]
pub fn verdict_question(
    checker: Checker,
    verdict: &Checked,
    draft: &DraftAt,
) -> Option<VerdictPark> {
    let subject = checker.subject();
    let left = draft.left();
    let (code, head, tail, said) = match verdict {
        Checked::Clean => return None,
        Checked::Found(text) => return Some(findings_question(checker, text, draft)),
        Checked::Miscounted { said, passed, done } => (
            ParkCode::NoDraft,
            format!(
                "QA wrote {passed} \"Pass:\" lines where the plan has {done} \"Done looks like\" \
                 lines, so osti {left}."
            ),
            ASK,
            Some(said),
        ),
        Checked::Unreadable(Some(text)) => (
            ParkCode::NoDraft,
            format!(
                "{subject} ended with a message osti cannot read as a verdict, so osti {left}."
            ),
            ASK,
            Some(text),
        ),
        Checked::Unreadable(None) => (
            ParkCode::NoDraft,
            format!(
                "osti could not read the last message of {}, so it {left}.",
                checker.name()
            ),
            ASK,
            None,
        ),
    };
    Some(parked(checker, code, &head, tail, said.map(String::as_str)))
}

/// The park with `code`, told as `head` then `tail`, the record alone
/// quoting what `checker` said.
fn parked(
    checker: Checker,
    code: ParkCode,
    head: &str,
    tail: &str,
    said: Option<&str>,
) -> VerdictPark {
    let told = if said.is_some() {
        format!(
            "{head} The run record on the machine that ran it says what {} said. {tail}",
            checker.name()
        )
    } else {
        format!("{head} {tail}")
    };
    let quote = said.and_then(quoted);
    let recorded = quote.map_or_else(
        || format!("{head} {tail}"),
        |quote| format!("{head} It said:\n\n{quote}\n\n{tail}"),
    );
    VerdictPark {
        code,
        told,
        recorded,
    }
}

/// The question for a session that changed the builder's work: `who`
/// did `what`, so osti could not tell what the checkers checked.
#[must_use]
pub fn changed_question(who: &str, what: &str, draft: &DraftAt) -> String {
    format!(
        "{who} {what}, so osti cannot be sure the reviewer and QA checked what would ship, and \
         {}. {ASK}",
        draft.left()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviewer_is_clean_only_with_no_findings() {
        for clean in ["No findings.", "  No findings\n", "No findings"] {
            assert_eq!(
                read_verdict(Checker::Reviewer, Some(clean), 1),
                Checked::Clean
            );
        }
        for found in ["No findings!", "no findings.", "No findings.\nBut one nit."] {
            assert_eq!(
                read_verdict(Checker::Reviewer, Some(found), 1),
                Checked::Found(found.trim().to_owned()),
                "{found}"
            );
        }
        assert_eq!(
            read_verdict(Checker::Reviewer, Some("  "), 1),
            Checked::Unreadable(None)
        );
        assert_eq!(
            read_verdict(Checker::Reviewer, None, 1),
            Checked::Unreadable(None)
        );
    }

    #[test]
    fn qa_is_clean_only_when_every_line_passes() {
        let clean = "Pass: the notes show.\n\n  Pass: the list sorts.\n";
        assert_eq!(read_verdict(Checker::Qa, Some(clean), 2), Checked::Clean);
        let failed = "Pass: the notes show.\nFail: the list does not sort.";
        assert_eq!(
            read_verdict(Checker::Qa, Some(failed), 2),
            Checked::Found(failed.to_owned())
        );
        for unread in [
            "All good.",
            "Pass: the notes show.\nI also looked round.",
            "Blocked: it needs a sign-in.",
            "- Pass: the notes show.",
        ] {
            assert_eq!(
                read_verdict(Checker::Qa, Some(unread), 1),
                Checked::Unreadable(Some(unread.to_owned())),
                "{unread}"
            );
        }
        assert_eq!(
            read_verdict(Checker::Qa, None, 1),
            Checked::Unreadable(None)
        );
    }

    #[test]
    fn qa_passes_only_with_one_pass_line_per_done_line() {
        let one = "Pass: the notes show.";
        for done in [0, 2, 3] {
            assert_eq!(
                read_verdict(Checker::Qa, Some(one), done),
                Checked::Miscounted {
                    said: one.to_owned(),
                    passed: 1,
                    done
                },
                "{done}"
            );
        }
        let failed = "Fail: the notes do not show.";
        assert_eq!(
            read_verdict(Checker::Qa, Some(failed), 3),
            Checked::Found(failed.to_owned())
        );
        let park = verdict_question(
            Checker::Qa,
            &read_verdict(Checker::Qa, Some(one), 2),
            &DraftAt::None,
        )
        .unwrap();
        assert_eq!(park.code, ParkCode::NoDraft);
        assert!(
            park.told
                .starts_with("QA wrote 1 \"Pass:\" lines where the plan has 2"),
            "{}",
            park.told
        );
    }

    #[test]
    fn the_checker_s_words_go_to_the_record_only() {
        let found = Checked::Found("src/a.rs:3 drops the error @someone".to_owned());
        let park = verdict_question(Checker::Reviewer, &found, &DraftAt::None).unwrap();
        assert_eq!(park.code, ParkCode::FailedRounds);
        assert_eq!(
            park.told,
            "The reviewer found problems after two fix rounds, so osti opened no draft. The run \
             record on the machine that ran it says what the reviewer said. Should the plan \
             change, or should someone take this by hand?"
        );
        assert_eq!(
            findings_question(
                Checker::Reviewer,
                "src/a.rs:3 drops the error @someone",
                &DraftAt::None
            ),
            park
        );
        assert!(
            findings_question(Checker::Qa, "Fail: x", &DraftAt::None)
                .told
                .starts_with("QA failed a \"Done looks like\" line after two fix rounds")
        );
        assert!(
            park.recorded
                .contains("\n\n```\nsrc/a.rs:3 drops the error @someone\n```\n\n"),
            "{}",
            park.recorded
        );
        let park = verdict_question(
            Checker::Qa,
            &Checked::Unreadable(Some("Hmm".to_owned())),
            &DraftAt::None,
        )
        .unwrap();
        assert_eq!(park.code, ParkCode::NoDraft);
        assert!(!park.told.contains("Hmm"), "{}", park.told);
        assert!(park.recorded.contains("```\nHmm\n```"), "{}", park.recorded);
        let park =
            verdict_question(Checker::Qa, &Checked::Unreadable(None), &DraftAt::None).unwrap();
        assert!(
            park.told
                .starts_with("osti could not read the last message of QA")
        );
        assert_eq!(park.told, park.recorded);
        assert_eq!(
            verdict_question(Checker::Qa, &Checked::Clean, &DraftAt::None),
            None
        );
    }
}
