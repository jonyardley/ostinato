//! Prices one Claude Code session from its saved transcript, subagents
//! included, at API prices.
//!
//! Owned by lane B (pricing). Lane A's write command calls [`price_session`]
//! when an attempt ends, so its signature is frozen; the `#[non_exhaustive]`
//! types may gain fields but never lose them.
//!
//! The prices are data in `prices.json`, which records the page they came
//! from and the date they were read. A model with no row in it is reported
//! in [`SessionCost::unknown_models`], never priced by guesswork.

mod table;
mod transcript;

pub use table::PriceTable;

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What can go wrong pricing a session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PriceError {
    /// Kept so callers that match on it still compile; pricing is built, so
    /// this is never returned now.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
    /// The session id is empty or could name a path rather than a session.
    #[error("{0:?} is not a session id")]
    InvalidSessionId(String),
    /// No transcript folder was given and neither `CLAUDE_CONFIG_DIR` nor
    /// `HOME` is set, so there is nowhere to look.
    #[error("no transcripts folder: set HOME or CLAUDE_CONFIG_DIR, or pass a projects folder")]
    NoProjectsDir,
    /// No transcript for the session exists under the folders searched.
    #[error("no transcript found for session {session_id} under {searched}")]
    SessionNotFound {
        /// The session looked for.
        session_id: String,
        /// The folders searched, joined with commas.
        searched: String,
    },
    /// The session's main transcript could not be read, or a transcripts
    /// folder could not be listed and the session was not found elsewhere.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The file or folder that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The bundled price table is not valid, which a test guards against.
    #[error("the bundled price table is invalid: {0}")]
    Table(#[from] serde_json::Error),
}

/// Which session to price, and where to look for its transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionQuery {
    /// The Claude Code session id.
    pub session_id: String,
    /// The session's working directory, a hint: its project folder is
    /// searched first, and every project folder is searched when the
    /// session is not there.
    pub cwd: Option<PathBuf>,
    /// The transcripts folder; `None` means `~/.claude/projects`. Tests point
    /// it at `fixtures/transcripts`.
    pub projects_dir: Option<PathBuf>,
}

impl SessionQuery {
    /// A query for one session, searching every project under
    /// `~/.claude/projects`.
    #[must_use]
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            cwd: None,
            projects_dir: None,
        }
    }

    /// Gives the session's working directory as a hint: the project folder
    /// for `cwd` is searched first, and the search widens to every project
    /// folder when the session is not there.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Looks for transcripts under `dir` in place of `~/.claude/projects`.
    #[must_use]
    pub fn with_projects_dir(mut self, dir: &Path) -> Self {
        self.projects_dir = Some(dir.to_path_buf());
        self
    }
}

/// Tokens and cost for one model within a session.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ModelCost {
    /// The model id as the transcript names it.
    pub model: String,
    /// Uncached input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Tokens read from the prompt cache.
    pub cache_read_tokens: u64,
    /// Tokens written to the five minute prompt cache.
    pub cache_write_5m_tokens: u64,
    /// Tokens written to the one hour prompt cache.
    pub cache_write_1h_tokens: u64,
    /// The cost in US dollars at API prices, to the millionth of a dollar.
    pub cost_usd: f64,
}

/// The price of one session and its subagents.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[non_exhaustive]
pub struct SessionCost {
    /// The session priced.
    pub session_id: String,
    /// One row per model the session or its subagents used, in model id
    /// order.
    pub models: Vec<ModelCost>,
    /// Models with no price in the table: their tokens are counted in
    /// `models` but cost nothing in `total_usd`. Reported, never guessed.
    pub unknown_models: Vec<String>,
    /// The total in US dollars at API prices, to the millionth of a dollar:
    /// a weight, never a bill.
    pub total_usd: f64,
    /// Transcript lines that were not valid JSON, or assistant lines whose
    /// message or usage had the wrong shape (a negative or quoted token
    /// count, say); they are skipped and counted here. A live session's
    /// transcript can end in a half written line, so one malformed line
    /// while the session runs is expected.
    pub malformed_lines: u64,
    /// Subagent transcripts, and folders under the session's subagents
    /// folder, that could not be read; their usage is left out of the
    /// total. A main transcript that cannot be read is an error instead.
    pub unreadable_files: u64,
    /// The page the price table was read from.
    pub price_table_source: String,
    /// The date the price table was read, as `YYYY-MM-DD`.
    pub price_table_read_on: String,
}

/// Rounds dollars to the millionth, so sums of fractions print cleanly. Adding
/// zero turns a negative zero into zero, which `--cost-usd` would refuse.
fn round_to_micros(dollars: f64) -> f64 {
    (dollars * 1e6).round() / 1e6 + 0.0
}

/// The running totals while a session's transcripts are read.
#[derive(Default)]
struct Tally {
    rows: BTreeMap<String, ModelCost>,
    unknown: BTreeSet<String>,
    malformed_lines: u64,
}

impl Tally {
    fn add(&mut self, usage: transcript::FileUsage, table: &PriceTable) {
        self.malformed_lines += usage.malformed_lines;
        for request in usage.requests {
            let row = self
                .rows
                .entry(request.model.clone())
                .or_insert_with(|| ModelCost {
                    model: request.model.clone(),
                    ..ModelCost::default()
                });
            let counts = &request.counts;
            row.input_tokens += u64::from(counts.input);
            row.output_tokens += u64::from(counts.output);
            row.cache_read_tokens += u64::from(counts.cache_read);
            row.cache_write_5m_tokens += u64::from(counts.cache_write_5m);
            row.cache_write_1h_tokens += u64::from(counts.cache_write_1h);
            match table.cost(&request.model, counts) {
                Some(dollars) => row.cost_usd += dollars,
                None => {
                    self.unknown.insert(request.model);
                }
            }
        }
    }
}

/// The folders to search: the query's own, or the defaults from the
/// environment.
fn roots_for(query: &SessionQuery) -> Result<Vec<PathBuf>, PriceError> {
    if let Some(dir) = &query.projects_dir {
        return Ok(vec![dir.clone()]);
    }
    let roots = transcript::default_roots(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("HOME"),
    );
    if roots.is_empty() {
        return Err(PriceError::NoProjectsDir);
    }
    Ok(roots)
}

/// Prices one session from its transcript and its subagents' transcripts.
///
/// Finds `<project>/<session>.jsonl` and every transcript under
/// `<project>/<session>/subagents/` in the project folders of
/// `~/.claude/projects` (or the query's projects folder), starting with the
/// folder for the query's working directory and widening when the session is
/// not there. Project folders that cannot be read are skipped. Each request
/// is counted once however many lines it spans, and priced at the table's
/// rates for its model; its cache writes are split between the five minute
/// and one hour tiers. Each model's cost is rounded to the millionth of a
/// dollar, and the total is the sum of those rounded rows.
///
/// # Errors
///
/// [`PriceError::InvalidSessionId`] when the id could name a path,
/// [`PriceError::NoProjectsDir`] when there is nowhere to look,
/// [`PriceError::SessionNotFound`] when no transcript exists, and
/// [`PriceError::Io`] when the main transcript cannot be read, or a
/// transcripts folder cannot be listed and the session is not found
/// elsewhere. Malformed lines and unreadable subagent transcripts are not an
/// error: they are skipped and counted in `malformed_lines` and
/// `unreadable_files`.
pub fn price_session(query: &SessionQuery) -> Result<SessionCost, PriceError> {
    if !transcript::is_plain_name(&query.session_id) {
        return Err(PriceError::InvalidSessionId(query.session_id.clone()));
    }
    let table = PriceTable::bundled()?;
    let roots = roots_for(query)?;
    let found = transcript::find_transcripts(&roots, &query.session_id, query.cwd.as_deref())?;
    if found.main.is_empty() && found.subagents.is_empty() {
        let searched = roots
            .iter()
            .map(|root| root.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(PriceError::SessionNotFound {
            session_id: query.session_id.clone(),
            searched,
        });
    }

    let mut tally = Tally::default();
    for file in &found.main {
        tally.add(transcript::read_usage(file)?, &table);
    }
    let mut unreadable_files = found.unreadable;
    for file in &found.subagents {
        match transcript::read_usage(file) {
            Ok(usage) => tally.add(usage, &table),
            Err(_) => unreadable_files += 1,
        }
    }

    let models: Vec<ModelCost> = tally
        .rows
        .into_values()
        .map(|mut row| {
            row.cost_usd = round_to_micros(row.cost_usd);
            row
        })
        .collect();
    let total = models.iter().fold(0.0, |sum, row| sum + row.cost_usd);
    Ok(SessionCost {
        session_id: query.session_id.clone(),
        models,
        unknown_models: tally.unknown.into_iter().collect(),
        total_usd: round_to_micros(total),
        malformed_lines: tally.malformed_lines,
        unreadable_files,
        price_table_source: table.source_url().to_owned(),
        price_table_read_on: table.read_on().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_that_could_name_a_path_is_refused() {
        for bad in ["", "..", "../other", "a/b"] {
            let query = SessionQuery::new(bad).with_projects_dir(Path::new("/nonexistent"));
            assert!(
                matches!(price_session(&query), Err(PriceError::InvalidSessionId(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_missing_projects_folder_means_no_such_session() {
        let query = SessionQuery::new("s-1").with_projects_dir(Path::new("/nonexistent/projects"));
        assert!(matches!(
            price_session(&query),
            Err(PriceError::SessionNotFound { .. })
        ));
    }

    #[test]
    fn rounding_keeps_whole_millionths() {
        assert!((round_to_micros(0.300_000_000_000_000_04) - 0.3).abs() < f64::EPSILON);
        assert!((round_to_micros(1.234_567_4) - 1.234_567).abs() < f64::EPSILON);
    }

    #[test]
    fn rounding_never_gives_negative_zero() {
        assert!(round_to_micros(-0.0).is_sign_positive());
        assert!(round_to_micros(-0.000_000_1).is_sign_positive());
        assert!(round_to_micros(std::iter::empty::<f64>().sum()).is_sign_positive());
    }
}
