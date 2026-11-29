//! Watching one session: whether it runs on, finished, or parks, from its state, its times and the limits.

use crate::limits::Limits;
use crate::park::ParkCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitingOn {
    Permission,
    Input,
    Sandbox,
    Worker,
    Dialog,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Working,
    Waiting(WaitingOn),
    Finished,
    Failed,
    NoProcess,
}

/// Seconds since 1970. With no transcript write yet, silence counts from the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimes {
    pub started: i64,
    pub last_write: Option<i64>,
    pub now: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Running,
    Finished,
    Park(ParkCode),
}

#[must_use]
pub fn decide(state: SessionState, times: SessionTimes, limits: &Limits) -> Verdict {
    match state {
        SessionState::Finished => Verdict::Finished,
        SessionState::Failed => Verdict::Park(ParkCode::SessionFailed),
        SessionState::NoProcess => Verdict::Park(ParkCode::NoProcess),
        SessionState::Waiting(on) => Verdict::Park(match on {
            WaitingOn::Permission => ParkCode::PermissionPrompt,
            WaitingOn::Input => ParkCode::InputNeeded,
            WaitingOn::Sandbox => ParkCode::SandboxRequest,
            WaitingOn::Worker => ParkCode::WorkerRequest,
            WaitingOn::Dialog => ParkCode::DialogOpen,
            WaitingOn::Unknown => ParkCode::Waiting,
        }),
        SessionState::Working => {
            let last = times
                .last_write
                .map_or(times.started, |write| write.max(times.started));
            if times.now.saturating_sub(times.started) > limits.session_seconds() {
                Verdict::Park(ParkCode::TimeCap)
            } else if times.now.saturating_sub(last) > limits.silence_seconds() {
                Verdict::Park(ParkCode::Silence)
            } else {
                Verdict::Running
            }
        }
    }
}

/// What a finished builder leaves: a hand-over note, or a park with `no_draft`.
#[must_use]
pub fn after_finish(has_handover: bool) -> Verdict {
    if has_handover {
        Verdict::Finished
    } else {
        Verdict::Park(ParkCode::NoDraft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_800_000_000;
    const HOURS_3: i64 = 3 * 3600;
    const MIN_45: i64 = 45 * 60;

    fn working(last_write: Option<i64>, now: i64) -> Verdict {
        decide(
            SessionState::Working,
            SessionTimes {
                started: START,
                last_write,
                now,
            },
            &Limits::default(),
        )
    }

    #[test]
    fn a_fresh_working_session_runs() {
        assert_eq!(working(Some(START + 10), START + 20), Verdict::Running);
    }

    #[test]
    fn silence_exactly_at_the_limit_still_runs() {
        assert_eq!(
            working(Some(START + 60), START + 60 + MIN_45),
            Verdict::Running
        );
    }

    #[test]
    fn silence_one_second_past_the_limit_parks() {
        assert_eq!(
            working(Some(START + 60), START + 60 + MIN_45 + 1),
            Verdict::Park(ParkCode::Silence)
        );
    }

    #[test]
    fn with_no_write_yet_silence_counts_from_the_start() {
        assert_eq!(working(None, START + MIN_45), Verdict::Running);
        assert_eq!(
            working(None, START + MIN_45 + 1),
            Verdict::Park(ParkCode::Silence)
        );
    }

    #[test]
    fn a_write_before_the_start_counts_as_the_start() {
        assert_eq!(
            working(Some(START - 3600), START + MIN_45),
            Verdict::Running
        );
    }

    #[test]
    fn wall_clock_exactly_at_the_limit_still_runs() {
        assert_eq!(
            working(Some(START + HOURS_3), START + HOURS_3),
            Verdict::Running
        );
    }

    #[test]
    fn wall_clock_one_second_past_the_limit_parks() {
        assert_eq!(
            working(Some(START + HOURS_3), START + HOURS_3 + 1),
            Verdict::Park(ParkCode::TimeCap)
        );
    }

    #[test]
    fn past_both_limits_the_wall_clock_wins() {
        assert_eq!(
            working(None, START + HOURS_3 + 1),
            Verdict::Park(ParkCode::TimeCap)
        );
    }

    #[test]
    fn a_clock_behind_the_session_runs() {
        assert_eq!(working(Some(START + 100), START - 100), Verdict::Running);
        assert_eq!(working(None, i64::MIN), Verdict::Running);
    }

    #[test]
    fn reported_states_come_before_the_clock() {
        let late = SessionTimes {
            started: START,
            last_write: None,
            now: START + HOURS_3 * 10,
        };
        let limits = Limits::default();
        for (state, verdict) in [
            (SessionState::Finished, Verdict::Finished),
            (SessionState::Failed, Verdict::Park(ParkCode::SessionFailed)),
            (SessionState::NoProcess, Verdict::Park(ParkCode::NoProcess)),
            (
                SessionState::Waiting(WaitingOn::Permission),
                Verdict::Park(ParkCode::PermissionPrompt),
            ),
            (
                SessionState::Waiting(WaitingOn::Input),
                Verdict::Park(ParkCode::InputNeeded),
            ),
            (
                SessionState::Waiting(WaitingOn::Sandbox),
                Verdict::Park(ParkCode::SandboxRequest),
            ),
            (
                SessionState::Waiting(WaitingOn::Worker),
                Verdict::Park(ParkCode::WorkerRequest),
            ),
            (
                SessionState::Waiting(WaitingOn::Dialog),
                Verdict::Park(ParkCode::DialogOpen),
            ),
            (
                SessionState::Waiting(WaitingOn::Unknown),
                Verdict::Park(ParkCode::Waiting),
            ),
        ] {
            assert_eq!(decide(state, late, &limits), verdict, "{state:?}");
        }
    }

    #[test]
    fn the_project_limits_are_used() {
        let limits = Limits {
            silence_minutes: 1,
            ..Limits::default()
        };
        let times = SessionTimes {
            started: START,
            last_write: None,
            now: START + 61,
        };
        assert_eq!(
            decide(SessionState::Working, times, &limits),
            Verdict::Park(ParkCode::Silence)
        );
    }

    #[test]
    fn a_finish_without_a_hand_over_note_parks_with_no_draft() {
        assert_eq!(after_finish(true), Verdict::Finished);
        assert_eq!(after_finish(false), Verdict::Park(ParkCode::NoDraft));
    }
}
