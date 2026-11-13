//! Prices one Claude Code session from its saved transcript, subagents
//! included, at API prices.
//!
//! Owned by lane B (pricing). The foundation declares [`price_session`] with
//! its final signature, because lane A's write command calls it when an
//! attempt ends. Lane B fills in the body and may add fields to the
//! `#[non_exhaustive]` types; it must not change the function's signature or
//! remove the fields below.

use std::path::{Path, PathBuf};

/// What can go wrong pricing a session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PriceError {
    /// Lane B has not built pricing yet. Callers that can do without a cost,
    /// such as `osti write attempt-ended`, leave the cost out on this error
    /// and on every other.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// Which session to price, and where to look for its transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionQuery {
    /// The Claude Code session id.
    pub session_id: String,
    /// The session's working directory, which narrows the search to one
    /// project folder when given.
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

    /// Narrows the search to the project folder for `cwd`.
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
#[derive(Debug, Clone, Default, PartialEq)]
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
    /// The cost in US dollars at API prices.
    pub cost_usd: f64,
}

/// The price of one session and its subagents.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct SessionCost {
    /// The session priced.
    pub session_id: String,
    /// One row per model the session or its subagents used.
    pub models: Vec<ModelCost>,
    /// Models with no price in the table: their tokens are counted in
    /// `models` but cost nothing in `total_usd`. Reported, never guessed.
    pub unknown_models: Vec<String>,
    /// The total in US dollars at API prices: a weight, never a bill.
    pub total_usd: f64,
}

/// Prices one session from its transcript and its subagents' transcripts.
///
/// # Errors
///
/// [`PriceError::NotBuilt`] until lane B builds it.
pub fn price_session(query: &SessionQuery) -> Result<SessionCost, PriceError> {
    let _ = query;
    Err(PriceError::NotBuilt("price::price_session"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_says_it_is_not_built() {
        let query = SessionQuery::new("s-1").with_cwd("/tmp");
        assert!(matches!(
            price_session(&query),
            Err(PriceError::NotBuilt(_))
        ));
    }
}
