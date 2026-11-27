//! A project's `ostinato/` folder: reading it from origin/main and checking
//! it. docs/project-file.md is the format.
//!
//! Owned by lane 2 (project file). Until then the foundation's stub is all
//! there is.

/// What can go wrong reading or checking the folder.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    /// Lane 2 has not built it yet.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// Where the folder is read from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckOptions {
    /// Read the working tree rather than origin/main.
    pub working_tree: bool,
}

/// Checks the project's `ostinato/` folder.
///
/// # Errors
///
/// [`ProjectError::NotBuilt`] until lane 2 builds it.
pub fn check(options: &CheckOptions) -> Result<(), ProjectError> {
    let _ = options;
    Err(ProjectError::NotBuilt("osti project check"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_says_it_is_not_built() {
        assert!(matches!(
            check(&CheckOptions::default()),
            Err(ProjectError::NotBuilt(_))
        ));
    }
}
