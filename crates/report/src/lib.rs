//! The weekly report: trends across every project's run records.
//!
//! Owned by lane F (weekly report), which starts after a few weeks of
//! records. Until then the foundation's stub is all there is.

use std::path::PathBuf;

/// What can go wrong building the report.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReportError {
    /// Lane F has not built the report yet.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// What the report covers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReportOptions {
    /// The records folder; `None` means the kit's usual one.
    pub records_dir: Option<PathBuf>,
    /// The first day covered, as `YYYY-MM-DD`; `None` means seven days ago.
    pub since: Option<String>,
}

/// Builds the weekly report and returns the page.
///
/// # Errors
///
/// [`ReportError::NotBuilt`] until lane F builds it.
pub fn build(options: &ReportOptions) -> Result<String, ReportError> {
    let _ = options;
    Err(ReportError::NotBuilt("report::build"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_says_it_is_not_built() {
        assert!(matches!(
            build(&ReportOptions::default()),
            Err(ReportError::NotBuilt(_))
        ));
    }
}
