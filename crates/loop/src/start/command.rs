//! The command line that starts a builder session. Built here, run by
//! `osti loop`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// A program, its arguments and the folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionCommand {
    /// The program, found on the PATH.
    pub program: OsString,
    /// Its arguments, in order.
    pub args: Vec<OsString>,
    /// The working directory: the issue's worktree.
    pub dir: PathBuf,
}

/// `claude --bg --settings <value> --setting-sources project,local
/// --permission-mode auto <brief>`, run in `worktree`, where `value` is the
/// checked sandbox value.
#[must_use]
pub fn builder_command(settings_value: &str, brief: &str, worktree: &Path) -> SessionCommand {
    let args = [
        "--bg",
        "--settings",
        settings_value,
        "--setting-sources",
        "project,local",
        "--permission-mode",
        "auto",
        brief,
    ]
    .iter()
    .map(OsString::from)
    .collect();
    SessionCommand {
        program: OsString::from("claude"),
        args,
        dir: worktree.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_claude_in_the_background_with_the_value_and_the_brief() {
        let command = builder_command("{\"sandbox\":{}}", "Build it.", Path::new("/w/repo-7"));
        let args: Vec<OsString> = [
            "--bg",
            "--settings",
            "{\"sandbox\":{}}",
            "--setting-sources",
            "project,local",
            "--permission-mode",
            "auto",
            "Build it.",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(
            command,
            SessionCommand {
                program: OsString::from("claude"),
                args,
                dir: PathBuf::from("/w/repo-7"),
            }
        );
    }
}
