//! Watching one session against its reported state, its times and the limits.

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
pub enum HandOver {
    Written,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Working,
    Waiting(WaitingOn),
    Finished,
    Failed,
    NoProcess,
    Unknown,
}

/// Seconds since 1970 of the latest write to the transcript, its subagents' transcripts or its background output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatestWrite(i64);

impl LatestWrite {
    #[must_use]
    pub fn across(transcript: Option<i64>, subagents: &[i64], background: &[i64]) -> Option<Self> {
        transcript
            .into_iter()
            .chain(subagents.iter().copied())
            .chain(background.iter().copied())
            .max()
            .map(Self)
    }

    #[must_use]
    pub fn seconds(self) -> i64 {
        self.0
    }
}

/// Seconds since 1970. With no write yet, silence counts from the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimes {
    pub started: i64,
    pub latest_write: Option<LatestWrite>,
    pub now: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Running,
    Finished,
    Park(ParkCode),
}

#[must_use]
pub fn decide(
    state: SessionState,
    hand_over: HandOver,
    times: SessionTimes,
    limits: &Limits,
) -> Verdict {
    match state {
        SessionState::Finished => match hand_over {
            HandOver::Written => Verdict::Finished,
            HandOver::Missing => Verdict::Park(ParkCode::NoDraft),
        },
        SessionState::Failed => Verdict::Park(ParkCode::SessionFailed),
        SessionState::NoProcess => Verdict::Park(ParkCode::NoProcess),
        SessionState::Unknown => Verdict::Park(ParkCode::Waiting),
        SessionState::Waiting(on) => Verdict::Park(match on {
            WaitingOn::Permission => ParkCode::PermissionPrompt,
            WaitingOn::Input => ParkCode::InputNeeded,
            WaitingOn::Sandbox => ParkCode::SandboxRequest,
            WaitingOn::Worker => ParkCode::WorkerRequest,
            WaitingOn::Dialog => ParkCode::DialogOpen,
            WaitingOn::Unknown => ParkCode::Waiting,
        }),
        SessionState::Working => working(times, limits),
    }
}

fn working(times: SessionTimes, limits: &Limits) -> Verdict {
    if times.now < times.started {
        return Verdict::Park(ParkCode::SessionFailed);
    }
    let last = times
        .latest_write
        .map_or(times.started, LatestWrite::seconds)
        .max(times.started)
        .min(times.now);
    if times.now.saturating_sub(times.started) >= limits.session_seconds() {
        Verdict::Park(ParkCode::TimeCap)
    } else if times.now.saturating_sub(last) >= limits.silence_seconds() {
        Verdict::Park(ParkCode::Silence)
    } else {
        Verdict::Running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_800_000_000;
    const HOURS_3: i64 = 3 * 3600;
    const MIN_45: i64 = 45 * 60;

    fn at(write: i64) -> Option<LatestWrite> {
        LatestWrite::across(Some(write), &[], &[])
    }

    fn working(latest_write: Option<LatestWrite>, now: i64) -> Verdict {
        decide(
            SessionState::Working,
            HandOver::Missing,
            SessionTimes {
                started: START,
                latest_write,
                now,
            },
            &Limits::default(),
        )
    }

    #[test]
    fn a_fresh_working_session_runs() {
        assert_eq!(working(at(START + 10), START + 20), Verdict::Running);
    }

    #[test]
    fn silence_one_second_short_of_the_limit_runs() {
        assert_eq!(
            working(at(START + 60), START + 60 + MIN_45 - 1),
            Verdict::Running
        );
    }

    #[test]
    fn silence_reaching_the_limit_parks() {
        assert_eq!(
            working(at(START + 60), START + 60 + MIN_45),
            Verdict::Park(ParkCode::Silence)
        );
    }

    #[test]
    fn with_no_write_yet_silence_counts_from_the_start() {
        assert_eq!(working(None, START + MIN_45 - 1), Verdict::Running);
        assert_eq!(
            working(None, START + MIN_45),
            Verdict::Park(ParkCode::Silence)
        );
    }

    #[test]
    fn a_write_before_the_start_counts_as_the_start() {
        assert_eq!(
            working(at(START - 3600), START + MIN_45 - 1),
            Verdict::Running
        );
    }

    #[test]
    fn the_latest_write_is_taken_across_every_output() {
        assert_eq!(LatestWrite::across(None, &[], &[]), None);
        let latest = LatestWrite::across(Some(START), &[START + 5, START + 2], &[START + 9]);
        assert_eq!(latest.map(LatestWrite::seconds), Some(START + 9));
        let only_background = LatestWrite::across(None, &[], &[START + 3]);
        assert_eq!(only_background.map(LatestWrite::seconds), Some(START + 3));
        let quiet_transcript = LatestWrite::across(Some(START), &[START + MIN_45], &[]);
        assert_eq!(
            working(quiet_transcript, START + MIN_45 + 60),
            Verdict::Running
        );
    }

    #[test]
    fn wall_clock_one_second_short_of_the_limit_runs() {
        assert_eq!(
            working(at(START + HOURS_3 - 1), START + HOURS_3 - 1),
            Verdict::Running
        );
    }

    #[test]
    fn wall_clock_reaching_the_limit_parks() {
        assert_eq!(
            working(at(START + HOURS_3), START + HOURS_3),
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
    fn a_clock_behind_the_start_parks_as_failed() {
        assert_eq!(
            working(at(START + 100), START - 100),
            Verdict::Park(ParkCode::SessionFailed)
        );
        assert_eq!(
            working(None, i64::MIN),
            Verdict::Park(ParkCode::SessionFailed)
        );
    }

    #[test]
    fn a_write_after_now_counts_as_now_and_the_wall_clock_still_stops() {
        assert_eq!(
            working(at(START + HOURS_3 * 10), START + 60),
            Verdict::Running
        );
        assert_eq!(
            working(at(i64::MAX), START + HOURS_3),
            Verdict::Park(ParkCode::TimeCap)
        );
    }

    #[test]
    fn reported_states_come_before_the_clock() {
        let late = SessionTimes {
            started: START,
            latest_write: None,
            now: START + HOURS_3 * 10,
        };
        let limits = Limits::default();
        for (state, verdict) in [
            (SessionState::Failed, Verdict::Park(ParkCode::SessionFailed)),
            (SessionState::NoProcess, Verdict::Park(ParkCode::NoProcess)),
            (SessionState::Unknown, Verdict::Park(ParkCode::Waiting)),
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
            for hand_over in [HandOver::Written, HandOver::Missing] {
                assert_eq!(
                    decide(state, hand_over, late, &limits),
                    verdict,
                    "{state:?}"
                );
            }
        }
    }

    #[test]
    fn an_unknown_state_parks_with_waiting() {
        let times = SessionTimes {
            started: START,
            latest_write: at(START + 10),
            now: START + 20,
        };
        assert_eq!(
            decide(
                SessionState::Unknown,
                HandOver::Written,
                times,
                &Limits::default()
            ),
            Verdict::Park(ParkCode::Waiting)
        );
    }

    #[test]
    fn a_finish_counts_only_with_a_hand_over_note() {
        let late = SessionTimes {
            started: START,
            latest_write: None,
            now: START + HOURS_3 * 10,
        };
        let limits = Limits::default();
        assert_eq!(
            decide(SessionState::Finished, HandOver::Written, late, &limits),
            Verdict::Finished
        );
        assert_eq!(
            decide(SessionState::Finished, HandOver::Missing, late, &limits),
            Verdict::Park(ParkCode::NoDraft)
        );
    }

    #[test]
    fn the_project_limits_are_used() {
        let limits = Limits {
            silence_minutes: 1,
            ..Limits::default()
        };
        let times = SessionTimes {
            started: START,
            latest_write: None,
            now: START + 60,
        };
        assert_eq!(
            decide(SessionState::Working, HandOver::Missing, times, &limits),
            Verdict::Park(ParkCode::Silence)
        );
    }
}
