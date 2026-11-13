//! The Ostinato run record: one JSON object per line, one file per project.
//!
//! Owned by lane A (record and write). The foundation declares the public
//! functions as stubs so the command line and the other lanes can be built
//! against them; every stub returns [`RecordError::NotBuilt`] until lane A
//! fills it in. The format itself is written up in docs/record-format.md.

use std::path::{Path, PathBuf};

/// What can go wrong reading or writing a record.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecordError {
    /// The function is declared but lane A has not built it yet.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// How an attempt at one item ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// A draft pull request was opened.
    Draft,
    /// The attempt stopped to ask the owner something.
    Parked,
    /// The session went quiet past its silence cap.
    Stalled,
    /// The session hit a time or spend cap.
    Capped,
    /// The attempt failed for another reason.
    Failed,
    /// Someone stopped the attempt.
    Cancelled,
}

/// One event in a run. Lane A settles the fields and how they are written;
/// these variants follow the event list in the build plan.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// A loop started a run on a project.
    RunStarted {
        /// The project, as owner/repo.
        project: String,
        /// The run's caps, by name, such as `issues` or `spend_24h_usd`.
        caps: Vec<(String, f64)>,
    },
    /// The loop picked an item to work on.
    Picked {
        /// A host neutral key such as `intrada#2806`.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// Which attempt at this item, counting from 1.
        attempt: u32,
    },
    /// A session finished a stage of its work on an item.
    Stage {
        /// The item's key.
        item: String,
        /// The stage's name; free text, such as `brief` or `built`.
        stage: String,
    },
    /// A session opened a draft pull request for an item.
    Draft {
        /// The item's key.
        item: String,
        /// The pull request, as a key such as `intrada#2848`.
        pr: String,
    },
    /// The attempt stopped with a question for the owner.
    Parked {
        /// The item's key.
        item: String,
        /// A short reason code.
        reason: String,
        /// The question for the owner.
        question: String,
    },
    /// An attempt at an item ended.
    AttemptEnded {
        /// The item's key.
        item: String,
        /// How it ended.
        outcome: Outcome,
        /// What it cost at API prices, when known.
        cost_usd: Option<f64>,
        /// The Claude Code sessions the attempt ran.
        sessions: Vec<String>,
    },
    /// The run ended.
    RunEnded {
        /// How many attempts the run made, when the loop says.
        attempts: Option<u32>,
    },
}

/// One line of a record: the fields every line has, and its event.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Line {
    /// The format version.
    pub v: u32,
    /// When it happened, as a UTC timestamp.
    pub at: String,
    /// The run it belongs to.
    pub run: String,
    /// What happened.
    pub event: Event,
}

/// What [`check`] found in a record file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckReport {
    /// Lines that parsed.
    pub lines: usize,
    /// Problems, one per line that did not, with its line number.
    pub problems: Vec<(usize, String)>,
}

/// The folder that holds every project's record: `$OSTINATO_HOME`, or
/// `~/.local/state/ostinato/records/`.
///
/// # Errors
///
/// [`RecordError::NotBuilt`] until lane A builds it.
pub fn records_dir() -> Result<PathBuf, RecordError> {
    Err(RecordError::NotBuilt("record::records_dir"))
}

/// The record file for a project (`owner/repo`) inside `dir`, named
/// `owner__repo.jsonl`.
///
/// # Errors
///
/// [`RecordError::NotBuilt`] until lane A builds it.
pub fn record_path(dir: &Path, project: &str) -> Result<PathBuf, RecordError> {
    let _ = (dir, project);
    Err(RecordError::NotBuilt("record::record_path"))
}

/// Appends one line to the record at `path`, atomically and under a file
/// lock.
///
/// # Errors
///
/// [`RecordError::NotBuilt`] until lane A builds it.
pub fn append(path: &Path, line: &Line) -> Result<(), RecordError> {
    let _ = (path, line);
    Err(RecordError::NotBuilt("record::append"))
}

/// Reads every line of the record at `path`, tolerating a torn last line and
/// skipping events it does not know.
///
/// # Errors
///
/// [`RecordError::NotBuilt`] until lane A builds it.
pub fn read(path: &Path) -> Result<Vec<Line>, RecordError> {
    let _ = path;
    Err(RecordError::NotBuilt("record::read"))
}

/// Checks the record at `path` against the format, line by line, for
/// `osti check`.
///
/// # Errors
///
/// [`RecordError::NotBuilt`] until lane A builds it.
pub fn check(path: &Path) -> Result<CheckReport, RecordError> {
    let _ = path;
    Err(RecordError::NotBuilt("record::check"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stubs_say_they_are_not_built() {
        assert!(matches!(records_dir(), Err(RecordError::NotBuilt(_))));
        assert!(matches!(
            read(Path::new("x.jsonl")),
            Err(RecordError::NotBuilt(_))
        ));
    }
}
