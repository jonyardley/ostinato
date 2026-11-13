//! The guards an unattended Ostinato session runs before each shell command.
//!
//! Owned by lane C (guards). The foundation declares the public functions as
//! stubs. A guard fails closed: whatever cannot be read or understood is
//! refused, so callers treat an error as a refusal.

use std::path::{Path, PathBuf};

/// What can go wrong deciding or installing a guard.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GuardError {
    /// Lane C has not built the guards yet.
    #[error("{0} is not built yet")]
    NotBuilt(&'static str),
}

/// Whether the session running the command is an Ostinato session, which
/// the loop marks with an environment variable or a marker file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Session {
    /// An unattended Ostinato session: the guards apply.
    Ostinato,
    /// Any other session: everything is allowed.
    Other,
}

/// The guard's answer for one command.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    /// Let the command run.
    Allow,
    /// Refuse it, saying why.
    Refuse(String),
}

/// Works out whether the session in `cwd` is an Ostinato session, from the
/// environment and the marker file the loop writes.
///
/// # Errors
///
/// [`GuardError::NotBuilt`] until lane C builds it.
pub fn detect_session(cwd: &Path) -> Result<Session, GuardError> {
    let _ = cwd;
    Err(GuardError::NotBuilt("guard::detect_session"))
}

/// Decides one `PreToolUse` hook event, given as the JSON Claude Code sends
/// on standard input.
///
/// # Errors
///
/// [`GuardError::NotBuilt`] until lane C builds it.
pub fn evaluate(hook_input: &str, session: Session) -> Result<Decision, GuardError> {
    let _ = (hook_input, session);
    Err(GuardError::NotBuilt("guard::evaluate"))
}

/// Writes the guard hook into `worktree`'s local Claude settings and returns
/// the file it wrote.
///
/// # Errors
///
/// [`GuardError::NotBuilt`] until lane C builds it.
pub fn install(worktree: &Path) -> Result<PathBuf, GuardError> {
    let _ = worktree;
    Err(GuardError::NotBuilt("guard::install"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stubs_say_they_are_not_built() {
        assert!(matches!(
            evaluate("{}", Session::Ostinato),
            Err(GuardError::NotBuilt(_))
        ));
    }
}
