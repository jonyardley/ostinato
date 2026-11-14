//! Runs as a reader sees them: each `run_started` line starts one, and it
//! ends at its own `run_ended` line or, when it never wrote one, at the next
//! `run_started` for the same project (docs/record-format.md, "Runs that
//! never end").

use crate::{Event, Line};

/// One run in a record: one `run_started` line and how the run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Run {
    /// The run's name, from its lines' `run` field.
    pub run: String,
    /// The project its `run_started` line names, as `owner/repo`.
    pub project: String,
    /// The line number of its `run_started` line, counting from 1.
    pub line: usize,
    /// When it started.
    pub started_at: String,
    /// When its last line was written: the last thing it is known to
    /// have done. Lines carrying the run's name after a later
    /// `run_started` with the same name belong to that later run.
    pub last_at: String,
    /// How it ended, if it has.
    pub end: RunEnd,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunEnd {
    /// It wrote its own `run_ended` line.
    Ended {
        /// The `run_ended` line's number.
        line: usize,
        /// When it ended.
        at: String,
        /// How many attempts it made, when the loop said.
        attempts: Option<u32>,
    },
    /// It never wrote `run_ended`, and a later `run_started` for the same
    /// project closed it: it ended, outcome unknown. It most likely
    /// crashed or was killed.
    Closed {
        /// The later `run_started` line's number.
        line: usize,
        /// The later run's name.
        by: String,
        /// When the later run started.
        at: String,
    },
    /// It has no `run_ended` and no later `run_started` for its project:
    /// still running, or stopped with no run after it yet. Only the
    /// newest run of a project can be here.
    Running,
}

/// The runs in `lines`, each given with its line number, in the order
/// their `run_started` lines come. A `run_started` with a name used before
/// starts a new run. A `run_ended` ends the latest run of its name that
/// started before it, even one a later run has already closed, since a run
/// that ends late was not lost; a `run_ended` with no such run is ignored.
pub(crate) fn runs<'a>(lines: impl IntoIterator<Item = (usize, &'a Line)>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (number, line) in lines {
        let latest = runs.iter().rposition(|run| run.run == line.run);
        match &line.event {
            Event::RunStarted { project, .. } => {
                // One run at a time per project: a run still going when
                // another starts is closed here, and shows as closed until
                // its own `run_ended` comes.
                for earlier in &mut runs {
                    if earlier.end == RunEnd::Running
                        && earlier.project.eq_ignore_ascii_case(project)
                    {
                        earlier.end = RunEnd::Closed {
                            line: number,
                            by: line.run.clone(),
                            at: line.at.clone(),
                        };
                    }
                }
                runs.push(Run {
                    run: line.run.clone(),
                    project: project.clone(),
                    line: number,
                    started_at: line.at.clone(),
                    last_at: line.at.clone(),
                    end: RunEnd::Running,
                });
            }
            Event::RunEnded { attempts } => {
                if let Some(run) = latest.and_then(|index| runs.get_mut(index)) {
                    run.last_at.clone_from(&line.at);
                    if !matches!(run.end, RunEnd::Ended { .. }) {
                        run.end = RunEnd::Ended {
                            line: number,
                            at: line.at.clone(),
                            attempts: *attempts,
                        };
                    }
                }
            }
            _ => {
                if let Some(run) = latest.and_then(|index| runs.get_mut(index)) {
                    run.last_at.clone_from(&line.at);
                }
            }
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(run: &str, project: &str, at: &str) -> Line {
        Line::new(
            at,
            run,
            Event::RunStarted {
                project: project.to_owned(),
                caps: Vec::new(),
            },
        )
    }

    fn ended(run: &str, at: &str) -> Line {
        Line::new(at, run, Event::RunEnded { attempts: Some(1) })
    }

    fn stage(run: &str, at: &str) -> Line {
        Line::new(
            at,
            run,
            Event::Stage {
                item: "a#1".to_owned(),
                url: None,
                stage: "built".to_owned(),
                attempt: Some(1),
                sessions: Vec::new(),
            },
        )
    }

    fn of(lines: &[Line]) -> Vec<Run> {
        runs(
            lines
                .iter()
                .enumerate()
                .map(|(index, line)| (index + 1, line)),
        )
    }

    #[test]
    fn a_run_with_its_own_end_has_ended() {
        let found = of(&[
            started("r-1", "o/r", "2026-11-13T10:00:00Z"),
            stage("r-1", "2026-11-13T10:05:00Z"),
            ended("r-1", "2026-11-13T10:10:00Z"),
        ]);
        assert_eq!(
            found,
            [Run {
                run: "r-1".to_owned(),
                project: "o/r".to_owned(),
                line: 1,
                started_at: "2026-11-13T10:00:00Z".to_owned(),
                last_at: "2026-11-13T10:10:00Z".to_owned(),
                end: RunEnd::Ended {
                    line: 3,
                    at: "2026-11-13T10:10:00Z".to_owned(),
                    attempts: Some(1),
                },
            }]
        );
    }

    #[test]
    fn a_later_start_closes_a_run_that_never_ended_and_the_newest_runs_on() {
        let found = of(&[
            started("r-1", "o/r", "2026-11-13T10:00:00Z"),
            stage("r-1", "2026-11-13T10:05:00Z"),
            started("r-2", "O/R", "2026-11-13T11:00:00Z"),
            stage("r-2", "2026-11-13T11:05:00Z"),
        ]);
        assert_eq!(found.len(), 2);
        let first = found.first().unwrap();
        assert_eq!(first.last_at, "2026-11-13T10:05:00Z");
        assert_eq!(
            first.end,
            RunEnd::Closed {
                line: 3,
                by: "r-2".to_owned(),
                at: "2026-11-13T11:00:00Z".to_owned(),
            }
        );
        let second = found.get(1).unwrap();
        assert_eq!(second.end, RunEnd::Running);
        assert_eq!(second.last_at, "2026-11-13T11:05:00Z");
    }

    #[test]
    fn a_start_for_another_project_closes_nothing() {
        let found = of(&[
            started("r-1", "o/one", "2026-11-13T10:00:00Z"),
            started("r-2", "o/two", "2026-11-13T11:00:00Z"),
        ]);
        assert!(found.iter().all(|run| run.end == RunEnd::Running));
    }

    #[test]
    fn a_run_that_ends_after_a_later_start_has_ended() {
        let found = of(&[
            started("r-1", "o/r", "2026-11-13T10:00:00Z"),
            started("r-2", "o/r", "2026-11-13T11:00:00Z"),
            ended("r-1", "2026-11-13T11:30:00Z"),
        ]);
        assert!(matches!(
            found.first().map(|run| &run.end),
            Some(RunEnd::Ended { line: 3, .. })
        ));
        assert_eq!(found.get(1).map(|run| &run.end), Some(&RunEnd::Running));
    }

    #[test]
    fn a_name_used_again_starts_a_new_run_and_an_end_belongs_to_the_latest() {
        let found = of(&[
            started("r-1", "o/r", "2026-11-13T10:00:00Z"),
            started("r-1", "o/r", "2026-11-14T10:00:00Z"),
            ended("r-1", "2026-11-14T10:30:00Z"),
        ]);
        assert_eq!(
            found.first().map(|run| &run.end),
            Some(&RunEnd::Closed {
                line: 2,
                by: "r-1".to_owned(),
                at: "2026-11-14T10:00:00Z".to_owned(),
            })
        );
        assert_eq!(
            found.first().map(|run| run.last_at.as_str()),
            Some("2026-11-13T10:00:00Z")
        );
        assert!(matches!(
            found.get(1).map(|run| &run.end),
            Some(RunEnd::Ended { line: 3, .. })
        ));
    }

    #[test]
    fn an_end_with_no_start_and_a_second_end_change_nothing() {
        let found = of(&[
            ended("r-0", "2026-11-13T09:00:00Z"),
            started("r-1", "o/r", "2026-11-13T10:00:00Z"),
            ended("r-1", "2026-11-13T10:10:00Z"),
            ended("r-1", "2026-11-13T10:20:00Z"),
        ]);
        assert_eq!(found.len(), 1);
        let run = found.first().unwrap();
        assert!(matches!(run.end, RunEnd::Ended { line: 3, .. }));
        assert_eq!(run.last_at, "2026-11-13T10:20:00Z");
    }
}
