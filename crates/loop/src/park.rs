//! Why an attempt parked, as docs/loop.md's park codes, and the one question for the owner.

use ostinato_record::Outcome;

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
}

impl ParkCode {
    pub const ALL: [Self; 14] = [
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
        }
    }

    #[must_use]
    pub fn question(self) -> &'static str {
        match self {
            Self::PermissionPrompt => {
                "The session stopped at a permission prompt with nobody there to answer it. What should it be allowed to do?"
            }
            Self::InputNeeded => {
                "The session stopped to wait for an answer in its own chat. What should it be told?"
            }
            Self::SandboxRequest => {
                "The session asked to reach something outside its sandbox. Should the plan allow it, or find another way?"
            }
            Self::WorkerRequest => {
                "One of the session's workers asked for something nobody was there to give. What should it have?"
            }
            Self::DialogOpen => {
                "The session left a dialog open and stopped. What should it have chosen?"
            }
            Self::Waiting => {
                "The session stopped to wait on something osti does not recognise. What does it need?"
            }
            Self::SessionFailed => {
                "The session failed with an error. Should the loop try this issue again, or does the plan need a change?"
            }
            Self::NoProcess => {
                "The issue showed as being worked on, but no session was running for it. Should the loop try it again?"
            }
            Self::NoDraft => {
                "The session ended with no draft pull request and no hand-over note. Should the loop try again, or does the plan need a change?"
            }
            Self::NoWorktree => {
                "osti could not make a worktree for this issue. Can you check the checkout, then add the ready label again?"
            }
            Self::NeedsDecision => "The plan leaves a choice open. Which way should the build go?",
            Self::FailedRounds => {
                "The reviewer, QA or CI still found problems after two fix rounds. Should the plan change, or should someone take this by hand?"
            }
            Self::Silence => {
                "The session went quiet for longer than the silence limit, so osti stopped it and the run. Should the plan be split, or the loop try again?"
            }
            Self::TimeCap => {
                "The session reached the wall clock limit, so osti stopped it and the run. Should the plan be split into smaller issues?"
            }
        }
    }

    #[must_use]
    pub fn stops_run(self) -> bool {
        matches!(self, Self::Silence | Self::TimeCap)
    }

    #[must_use]
    pub fn outcome(self) -> Outcome {
        match self {
            Self::Silence => Outcome::Stalled,
            Self::TimeCap => Outcome::Capped,
            _ => Outcome::Parked,
        }
    }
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
            let question = code.question();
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
            ]
        );
    }

    #[test]
    fn only_silence_and_time_cap_stop_the_run() {
        for code in ParkCode::ALL {
            let limit = matches!(code, ParkCode::Silence | ParkCode::TimeCap);
            assert_eq!(code.stops_run(), limit, "{}", code.as_str());
        }
    }

    #[test]
    fn outcomes_follow_the_record_format() {
        assert_eq!(ParkCode::Silence.outcome(), Outcome::Stalled);
        assert_eq!(ParkCode::TimeCap.outcome(), Outcome::Capped);
        for code in ParkCode::ALL {
            if !code.stops_run() {
                assert_eq!(code.outcome(), Outcome::Parked, "{}", code.as_str());
            }
        }
    }
}
