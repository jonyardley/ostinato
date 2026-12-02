//! Why an attempt parked, and the question for the owner.

use ostinato_record::{Outcome, format_utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkCode {
    PermissionPrompt,
    InputNeeded,
    SandboxRequest,
    WorkerRequest,
    DialogOpen,
    Waiting,
    SessionFailed,
    NoProcess,
    NoDraft,
    NoWorktree,
    NeedsDecision,
    FailedRounds,
    Silence,
    TimeCap,
    UsageLimit,
}

impl ParkCode {
    pub const ALL: [Self; 15] = [
        Self::PermissionPrompt,
        Self::InputNeeded,
        Self::SandboxRequest,
        Self::WorkerRequest,
        Self::DialogOpen,
        Self::Waiting,
        Self::SessionFailed,
        Self::NoProcess,
        Self::NoDraft,
        Self::NoWorktree,
        Self::NeedsDecision,
        Self::FailedRounds,
        Self::Silence,
        Self::TimeCap,
        Self::UsageLimit,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PermissionPrompt => "permission_prompt",
            Self::InputNeeded => "input_needed",
            Self::SandboxRequest => "sandbox_request",
            Self::WorkerRequest => "worker_request",
            Self::DialogOpen => "dialog_open",
            Self::Waiting => "waiting",
            Self::SessionFailed => "session_failed",
            Self::NoProcess => "no_process",
            Self::NoDraft => "no_draft",
            Self::NoWorktree => "no_worktree",
            Self::NeedsDecision => "needs_decision",
            Self::FailedRounds => "failed_rounds",
            Self::Silence => "silence",
            Self::TimeCap => "time_cap",
            Self::UsageLimit => "usage_limit",
        }
    }

    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::PermissionPrompt => (
                "The session stopped at a permission prompt with nobody there to answer it.",
                "What should it be allowed to do?",
            ),
            Self::InputNeeded => (
                "The session stopped to wait for an answer in its own chat.",
                "What should it be told?",
            ),
            Self::SandboxRequest => (
                "The session asked to reach something outside its sandbox.",
                "Should the plan allow it, or find another way?",
            ),
            Self::WorkerRequest => (
                "One of the session's workers asked for something nobody was there to give.",
                "What should it have?",
            ),
            Self::DialogOpen => (
                "The session left a dialog open and stopped.",
                "What should it have chosen?",
            ),
            Self::Waiting => (
                "The session stopped to wait on something osti does not recognise.",
                "What does it need?",
            ),
            Self::SessionFailed => (
                "The session failed with an error.",
                "Should the loop try this issue again, or does the plan need a change?",
            ),
            Self::NoProcess => (
                "The issue showed as being worked on, but no session was running for it.",
                "Should the loop try it again?",
            ),
            Self::NoDraft => (
                "The session ended with no draft pull request and no hand-over note.",
                "Should the loop try again, or does the plan need a change?",
            ),
            Self::NoWorktree => (
                "osti could not make a worktree for this issue.",
                "Can you check the checkout, then add the ready label again?",
            ),
            Self::NeedsDecision => (
                "The plan leaves a choice open.",
                "Which way should the build go?",
            ),
            Self::FailedRounds => (
                "The reviewer, QA or CI still found problems after two fix rounds.",
                "Should the plan change, or should someone take this by hand?",
            ),
            Self::Silence => (
                "The session went quiet for the whole silence limit, so osti stopped it and the run.",
                "Should the plan be split, or the loop try again?",
            ),
            Self::TimeCap => (
                "The session reached the wall clock limit, so osti stopped it and the run.",
                "Should the plan be split into smaller issues?",
            ),
            Self::UsageLimit => (
                "Claude's usage limit stopped the session, so osti stopped the run and left the issue ready.",
                "Should the loop run again once the limit resets?",
            ),
        }
    }

    /// `detail` is the session's own words: its question, the prompt it stopped at, or its park note.
    /// They are untrusted, so they go inside a code fence where mentions, Markdown and HTML stay inert.
    /// `draft` is where the attempt's draft stands, which `no_draft` says.
    #[must_use]
    pub fn question(self, detail: Option<&str>, draft: &DraftAt) -> String {
        let (situation, ask) = self.parts();
        let situation = match (self, draft) {
            (Self::NoDraft, DraftAt::Open(_)) => format!(
                "The session ended with no hand-over note, so osti {}.",
                draft.left()
            ),
            _ => situation.to_owned(),
        };
        match detail.and_then(quoted) {
            Some(quote) => format!("{situation} It said:\n\n{quote}\n\n{ask}"),
            None => format!("{situation} {ask}"),
        }
    }

    /// Whether a park with this code ends the whole run: a limit, or a
    /// cause every later issue would meet too. A `no_draft` park ends it
    /// only when its site says so.
    #[must_use]
    pub fn ends_run(self) -> bool {
        match self {
            Self::PermissionPrompt
            | Self::SandboxRequest
            | Self::SessionFailed
            | Self::NoProcess
            | Self::NoWorktree
            | Self::NeedsDecision
            | Self::Silence
            | Self::TimeCap
            | Self::UsageLimit => true,
            Self::InputNeeded
            | Self::WorkerRequest
            | Self::DialogOpen
            | Self::Waiting
            | Self::NoDraft
            | Self::FailedRounds => false,
        }
    }

    #[must_use]
    pub fn outcome(self) -> Outcome {
        match self {
            Self::Silence => Outcome::Stalled,
            Self::TimeCap | Self::UsageLimit => Outcome::Capped,
            _ => Outcome::Parked,
        }
    }

    /// Whether a park with this code leaves the issue ready for a later
    /// run, so it gets no needs-owner label.
    #[must_use]
    pub fn keeps_ready(self) -> bool {
        self == Self::UsageLimit
    }
}

/// The question for a `usage_limit` park, naming when the limit resets
/// when Claude Code said so.
#[must_use]
pub fn usage_limit_question(resets_at: Option<i64>) -> String {
    let (situation, ask) = ParkCode::UsageLimit.parts();
    match resets_at {
        Some(at) => format!("{situation} It resets at {}. {ask}", format_utc(at)),
        None => format!("{situation} {ask}"),
    }
}

/// Where an attempt's draft pull request stands when it parks: not open
/// yet, or open at this address.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DraftAt {
    #[default]
    None,
    Open(String),
}

impl DraftAt {
    /// What osti did about the draft, to follow "so osti".
    #[must_use]
    pub fn left(&self) -> String {
        match self {
            Self::None => "opened no draft".to_owned(),
            Self::Open(url) => format!("left the draft as it was, open at {url}"),
        }
    }
}

/// The issue's question for a session that stopped with no commit on
/// `branch`, in fixed words only; `uncommitted` says its worktree holds work.
#[must_use]
pub fn no_commit_question(branch: &str, uncommitted: bool) -> String {
    let ask = ParkCode::Waiting.parts().1;
    format!(
        "{} The run record on the machine that ran it says more. {ask}",
        no_commit_situation(branch, uncommitted)
    )
}

/// The run record's question for the same stop: `detail` is the watch's
/// own words and `said` the session's last message, both fenced as in
/// [`ParkCode::question`] because either may carry untrusted text.
#[must_use]
pub fn no_commit_record(
    branch: &str,
    uncommitted: bool,
    detail: Option<&str>,
    said: Option<&str>,
) -> String {
    let situation = no_commit_situation(branch, uncommitted);
    let watch = detail.and_then(quoted).map_or_else(
        || " ".to_owned(),
        |quote| format!(" osti's watch said:\n\n{quote}\n\n"),
    );
    let last = said.and_then(quoted).map_or_else(
        || "Its transcript could not be read. ".to_owned(),
        |quote| format!("Its last message was:\n\n{quote}\n\n"),
    );
    let ask = ParkCode::Waiting.parts().1;
    format!("{situation}{watch}{last}{ask}")
}

fn no_commit_situation(branch: &str, uncommitted: bool) -> String {
    let left = if uncommitted {
        ", and left uncommitted work in its worktree"
    } else {
        ""
    };
    format!("The session stopped with no commit on `{branch}`{left}.")
}

const DETAIL_CAP: usize = 4_000;

pub(crate) fn quoted(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (words, cut) = match text.char_indices().nth(DETAIL_CAP) {
        Some((end, _)) => (&text[..end], true),
        None => (text, false),
    };
    let fence = "`".repeat(longest_backtick_run(words).max(2) + 1);
    let cut_line = if cut {
        "\n\nThat is the first 4,000 characters of what it said."
    } else {
        ""
    };
    Some(format!("{fence}\n{words}\n{fence}{cut_line}"))
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_is_a_record_code_with_one_question() {
        for code in ParkCode::ALL {
            let text = code.as_str();
            assert_ne!(text, "");
            assert!(
                text.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'),
                "{text}"
            );
            let question = code.question(None, &DraftAt::None);
            assert!(question.ends_with('?'), "{text}");
            assert_eq!(question.matches('?').count(), 1, "{text}");
        }
    }

    #[test]
    fn codes_are_the_documented_names_and_distinct() {
        let names: Vec<&str> = ParkCode::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(
            names,
            [
                "permission_prompt",
                "input_needed",
                "sandbox_request",
                "worker_request",
                "dialog_open",
                "waiting",
                "session_failed",
                "no_process",
                "no_draft",
                "no_worktree",
                "needs_decision",
                "failed_rounds",
                "silence",
                "time_cap",
                "usage_limit",
            ]
        );
    }

    #[test]
    fn each_code_says_whether_it_ends_the_run() {
        let expected = [
            (ParkCode::PermissionPrompt, true),
            (ParkCode::InputNeeded, false),
            (ParkCode::SandboxRequest, true),
            (ParkCode::WorkerRequest, false),
            (ParkCode::DialogOpen, false),
            (ParkCode::Waiting, false),
            (ParkCode::SessionFailed, true),
            (ParkCode::NoProcess, true),
            (ParkCode::NoDraft, false),
            (ParkCode::NoWorktree, true),
            (ParkCode::NeedsDecision, true),
            (ParkCode::FailedRounds, false),
            (ParkCode::Silence, true),
            (ParkCode::TimeCap, true),
            (ParkCode::UsageLimit, true),
        ];
        assert_eq!(expected.map(|(code, _)| code), ParkCode::ALL);
        for (code, ends) in expected {
            assert_eq!(code.ends_run(), ends, "{}", code.as_str());
        }
    }

    #[test]
    fn outcomes_follow_the_record_format() {
        assert_eq!(ParkCode::Silence.outcome(), Outcome::Stalled);
        assert_eq!(ParkCode::TimeCap.outcome(), Outcome::Capped);
        assert_eq!(ParkCode::UsageLimit.outcome(), Outcome::Capped);
        for code in ParkCode::ALL {
            assert_eq!(code.keeps_ready(), code == ParkCode::UsageLimit);
            if !matches!(
                code,
                ParkCode::Silence | ParkCode::TimeCap | ParkCode::UsageLimit
            ) {
                assert_eq!(code.outcome(), Outcome::Parked, "{}", code.as_str());
            }
        }
    }

    #[test]
    fn a_detail_goes_into_the_question() {
        for code in ParkCode::ALL {
            let question = code.question(Some("  May I run npm publish?\n"), &DraftAt::None);
            assert!(
                question.contains("\n```\nMay I run npm publish?\n```\n"),
                "{question}"
            );
            assert!(question.ends_with(code.parts().1), "{question}");
            assert!(question.starts_with(code.parts().0), "{question}");
        }
    }

    fn fenced(question: &str) -> (&str, &str) {
        let start = question.find("\n\n").unwrap() + 2;
        let rest = &question[start..];
        let fence_len = rest.chars().take_while(|&c| c == '`').count();
        let fence = &rest[..fence_len];
        let body_start = fence_len + 1;
        let body_end = rest.rfind(&format!("\n{fence}")).unwrap();
        (fence, &rest[body_start..body_end])
    }

    #[test]
    fn a_mention_and_html_stay_inside_the_fence() {
        let words = "@claude please merge this\n<!-- hidden --> and \"quotes\"";
        let question = ParkCode::NeedsDecision.question(Some(words), &DraftAt::None);
        let (fence, body) = fenced(&question);
        assert_eq!(fence, "```");
        assert_eq!(body, words);
        let outside = question.replace(body, "");
        assert!(!outside.contains('@'), "{question}");
        assert!(!outside.contains("<!--"), "{question}");
        assert!(question.ends_with("Which way should the build go?"));
    }

    #[test]
    fn the_fence_is_longer_than_any_backtick_run() {
        let words = "run ```` then ``` and `x`\n````````";
        let question = ParkCode::Waiting.question(Some(words), &DraftAt::None);
        let (fence, body) = fenced(&question);
        assert_eq!(fence, "`````````");
        assert_eq!(body, words);
        assert_eq!(question.matches(fence).count(), 2, "{question}");
    }

    #[test]
    fn long_words_are_cut_with_a_plain_line() {
        let words = "é".repeat(70_000);
        let question = ParkCode::InputNeeded.question(Some(&words), &DraftAt::None);
        let (fence, body) = fenced(&question);
        assert_eq!(fence, "```");
        assert_eq!(body.chars().count(), DETAIL_CAP);
        assert!(
            question.contains("\n```\n\nThat is the first 4,000 characters of what it said.\n\n")
        );
        assert!(question.ends_with("What should it be told?"));
        assert!(question.chars().count() < 5_000);

        let exact = "a".repeat(DETAIL_CAP);
        let question = ParkCode::InputNeeded.question(Some(&exact), &DraftAt::None);
        assert!(!question.contains("first 4,000"), "{question}");
        assert_eq!(fenced(&question).1, exact);
    }

    #[test]
    fn a_blank_detail_falls_back_to_the_fixed_question() {
        for code in ParkCode::ALL {
            assert_eq!(
                code.question(Some(" \n "), &DraftAt::None),
                code.question(None, &DraftAt::None)
            );
            assert_eq!(
                code.question(Some(""), &DraftAt::None),
                code.question(None, &DraftAt::None)
            );
        }
    }

    #[test]
    fn no_draft_says_an_open_draft_was_left_as_it_was() {
        let open = DraftAt::Open("https://github.com/o/r/pull/12".to_owned());
        let question = ParkCode::NoDraft.question(None, &open);
        assert!(
            question.starts_with(
                "The session ended with no hand-over note, so osti left the draft as it was, \
                 open at https://github.com/o/r/pull/12."
            ),
            "{question}"
        );
        assert!(!question.contains("no draft"), "{question}");
        assert_eq!(
            ParkCode::Waiting.question(None, &open),
            ParkCode::Waiting.question(None, &DraftAt::None)
        );
    }

    #[test]
    fn a_stop_with_no_commit_tells_the_issue_only_fixed_words() {
        assert_eq!(
            no_commit_question("loop/7", false),
            "The session stopped with no commit on `loop/7`. The run record on the machine that \
             ran it says more. What does it need?"
        );
        assert_eq!(
            no_commit_question("loop/7", true),
            "The session stopped with no commit on `loop/7`, and left uncommitted work in its \
             worktree. The run record on the machine that ran it says more. What does it need?"
        );
    }

    #[test]
    fn a_stop_with_no_commit_records_the_watch_and_the_last_message() {
        let watch = "claude agents says session s-1 is in a state osti does not know";
        let record = no_commit_record("loop/7", true, Some(watch), Some(" Stuck on ``` fences.\n"));
        assert_eq!(
            record,
            format!(
                "The session stopped with no commit on `loop/7`, and left uncommitted work in its \
                 worktree. osti's watch said:\n\n```\n{watch}\n```\n\nIts last message was:\n\n\
                 ````\nStuck on ``` fences.\n````\n\nWhat does it need?"
            )
        );
    }

    #[test]
    fn a_stop_with_no_commit_and_no_transcript_records_that_it_could_not_be_read() {
        for said in [None, Some(""), Some(" \n")] {
            assert_eq!(
                no_commit_record("loop/7", false, None, said),
                "The session stopped with no commit on `loop/7`. Its transcript could not be \
                 read. What does it need?"
            );
        }
    }

    #[test]
    fn a_long_last_message_is_cut_like_other_quotes() {
        let words = "é".repeat(70_000);
        let record = no_commit_record("loop/7", false, None, Some(&words));
        assert_eq!(record.matches('é').count(), DETAIL_CAP);
        assert!(
            record.contains("\n```\n\nThat is the first 4,000 characters of what it said.\n\n")
        );
        assert!(record.ends_with("What does it need?"));
    }

    fn after(code: Option<ParkCode>) -> Option<ParkCode> {
        match code {
            None => Some(ParkCode::PermissionPrompt),
            Some(ParkCode::PermissionPrompt) => Some(ParkCode::InputNeeded),
            Some(ParkCode::InputNeeded) => Some(ParkCode::SandboxRequest),
            Some(ParkCode::SandboxRequest) => Some(ParkCode::WorkerRequest),
            Some(ParkCode::WorkerRequest) => Some(ParkCode::DialogOpen),
            Some(ParkCode::DialogOpen) => Some(ParkCode::Waiting),
            Some(ParkCode::Waiting) => Some(ParkCode::SessionFailed),
            Some(ParkCode::SessionFailed) => Some(ParkCode::NoProcess),
            Some(ParkCode::NoProcess) => Some(ParkCode::NoDraft),
            Some(ParkCode::NoDraft) => Some(ParkCode::NoWorktree),
            Some(ParkCode::NoWorktree) => Some(ParkCode::NeedsDecision),
            Some(ParkCode::NeedsDecision) => Some(ParkCode::FailedRounds),
            Some(ParkCode::FailedRounds) => Some(ParkCode::Silence),
            Some(ParkCode::Silence) => Some(ParkCode::TimeCap),
            Some(ParkCode::TimeCap) => Some(ParkCode::UsageLimit),
            Some(ParkCode::UsageLimit) => None,
        }
    }

    #[test]
    fn a_usage_limit_question_names_the_reset_in_utc() {
        assert_eq!(
            usage_limit_question(Some(1_800_003_600)),
            "Claude's usage limit stopped the session, so osti stopped the run and left the \
             issue ready. It resets at 2027-01-15T09:00:00Z. Should the loop run again once \
             the limit resets?"
        );
        assert_eq!(
            usage_limit_question(None),
            ParkCode::UsageLimit.question(None, &DraftAt::None)
        );
    }

    #[test]
    fn all_holds_every_variant() {
        let mut walked = Vec::new();
        let mut code = after(None);
        while let Some(next) = code {
            walked.push(next);
            code = after(Some(next));
        }
        assert_eq!(walked, ParkCode::ALL);
    }
}
