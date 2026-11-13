//! Posts issue notes and changes labels on GitHub through the gh command.
//!
//! Owned by lane A (record and write). The foundation declares the public
//! functions as stubs. Errors are returned, never panics.

/// What can go wrong talking to GitHub.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GithubError {
    /// Lane A has not built this yet.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// One GitHub issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IssueRef {
    /// The repository, as owner/repo.
    pub repo: String,
    /// The issue or pull request number.
    pub number: u64,
}

impl IssueRef {
    /// An issue in `repo` (owner/repo).
    #[must_use]
    pub fn new(repo: impl Into<String>, number: u64) -> Self {
        Self {
            repo: repo.into(),
            number,
        }
    }
}

/// Posts `body` as a comment on the issue.
///
/// # Errors
///
/// [`GithubError::NotBuilt`] until lane A builds it.
pub fn comment(issue: &IssueRef, body: &str) -> Result<(), GithubError> {
    let _ = (issue, body);
    Err(GithubError::NotBuilt("github::comment"))
}

/// Adds `label` to the issue.
///
/// # Errors
///
/// [`GithubError::NotBuilt`] until lane A builds it.
pub fn add_label(issue: &IssueRef, label: &str) -> Result<(), GithubError> {
    let _ = (issue, label);
    Err(GithubError::NotBuilt("github::add_label"))
}

/// Removes `label` from the issue.
///
/// # Errors
///
/// [`GithubError::NotBuilt`] until lane A builds it.
pub fn remove_label(issue: &IssueRef, label: &str) -> Result<(), GithubError> {
    let _ = (issue, label);
    Err(GithubError::NotBuilt("github::remove_label"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stubs_say_they_are_not_built() {
        let issue = IssueRef::new("jonyardley/ostinato", 1);
        assert!(matches!(
            comment(&issue, "hello"),
            Err(GithubError::NotBuilt(_))
        ));
    }
}
