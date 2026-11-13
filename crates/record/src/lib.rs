//! The Ostinato run record: one JSON object per line, one file per project.
//!
//! Owned by lane A (record and write). docs/record-format.md is the format,
//! version 1; this crate reads and writes it. Lines are typed as [`Line`]
//! and [`Event`], appended under a file lock with [`append`], read back with
//! [`read`] (which skips torn lines, unknown events and newer versions) and
//! checked line by line with [`check`].

mod line;
mod store;
mod time;

use std::path::PathBuf;

pub use line::{
    Event, KNOWN_FIELDS, Line, LineError, Outcome, Parsed, VERSION, is_field_name, parse_line,
    round_usd,
};
pub use store::{CheckReport, append, check, read, record_path, records_dir};
pub use time::{format_utc, now_utc, utc_seconds};

/// What can go wrong reading or writing a record.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecordError {
    /// A line or a project name does not match the format; the text says
    /// how.
    #[error("{0}")]
    Invalid(String),
    /// A line in a record file does not match the format.
    #[error("{}, line {line}: {message}", path.display())]
    Malformed {
        /// The record file.
        path: PathBuf,
        /// The line's number, counting from 1.
        line: usize,
        /// What is wrong with it.
        message: String,
    },
    /// A record file could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The record file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// Neither `$OSTINATO_HOME` nor a home folder is set, so there is
    /// nowhere to keep records.
    #[error("cannot find the records folder: set OSTINATO_HOME or HOME")]
    NoHome,
    /// The system clock is set before 1970.
    #[error("the system clock is set before 1970")]
    Clock,
}
