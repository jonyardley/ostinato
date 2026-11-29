//! The command line that starts a builder session. Built here, run by
//! `osti loop`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::sandbox::SandboxValue;
use super::worktree::is_git_variable;

/// The variables a builder session must not inherit from the owner's
/// shell: the agent settings the install reads, the Keychain program, the
/// owner's GitHub tokens, which gh would otherwise use, and gh's choice of
/// repository and host. Every `GIT_` variable is removed as well.
const SESSION_REMOVE: [&str; 12] = [
    "OSTINATO_AGENT",
    "OSTINATO_AGENT_KEYCHAIN_SERVICE",
    "OSTINATO_AGENT_KEYCHAIN_ACCOUNT",
    "OSTINATO_AGENT_NAME",
    "OSTINATO_AGENT_EMAIL",
    "OSTINATO_GUARD_SECURITY",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_REPO",
    "GH_HOST",
];

/// [`SESSION_REMOVE`], then every `GIT_` variable in `inherited`, so a
/// `GIT_DIR` or `GIT_INDEX_FILE` in the owner's shell cannot aim the
/// builder's commits at another repository.
fn session_remove(inherited: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    SESSION_REMOVE
        .iter()
        .map(OsString::from)
        .chain(inherited.into_iter().filter(|name| is_git_variable(name)))
        .collect()
}

/// A program, its arguments, its environment and the folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionCommand {
    /// The program's name; `session::start` runs the absolute path it is given.
    pub program: OsString,
    /// Its arguments, in order.
    pub args: Vec<OsString>,
    /// The working directory: the issue's worktree.
    pub dir: PathBuf,
    /// The variables, and their values, to set.
    pub env: Vec<(OsString, OsString)>,
    /// The variables to remove from the inherited environment.
    pub env_remove: Vec<OsString>,
}

/// `claude --bg --settings <value> --setting-sources project,local
/// --permission-mode auto <brief>`, run in `worktree` with `OSTINATO_RUN`
/// set to `run` (docs/guards.md, "Which signal to rely on") and the
/// owner's agent settings, GitHub tokens, gh repository and host, and git
/// variables removed.
#[must_use]
pub fn builder_command(
    sandbox: &SandboxValue,
    brief: &str,
    worktree: &Path,
    run: &str,
) -> SessionCommand {
    let args = [
        "--bg",
        "--settings",
        sandbox.as_str(),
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
        env: vec![(OsString::from("OSTINATO_RUN"), OsString::from(run))],
        env_remove: session_remove(std::env::vars_os().map(|(name, _)| name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::sandbox_value;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn value() -> SandboxValue {
        sandbox_value(ExitStatus::from_raw(0), b"{\"sandbox\":{}}").unwrap()
    }

    #[test]
    fn starts_claude_in_the_background_with_the_value_and_the_brief() {
        let command = builder_command(&value(), "Build it.", Path::new("/w/repo-7"), "run-1");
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
        assert_eq!(command.program, OsString::from("claude"));
        assert_eq!(command.args, args);
        assert_eq!(command.dir, PathBuf::from("/w/repo-7"));
    }

    #[test]
    fn sets_the_run_and_removes_the_owners_agent_settings_and_tokens() {
        let command = builder_command(&value(), "Build it.", Path::new("/w"), "run-1");
        assert_eq!(
            command.env,
            vec![(OsString::from("OSTINATO_RUN"), OsString::from("run-1"))]
        );
        for name in [
            "OSTINATO_AGENT",
            "OSTINATO_GUARD_SECURITY",
            "OSTINATO_AGENT_EMAIL",
            "GH_TOKEN",
            "GITHUB_TOKEN",
        ] {
            assert!(
                command.env_remove.contains(&OsString::from(name)),
                "{name} is not removed"
            );
        }
        assert!(!command.env_remove.contains(&OsString::from("OSTINATO_RUN")));
    }

    #[test]
    fn removes_every_git_variable_and_ghs_repository_and_host() {
        let inherited = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "HOME",
            "PATH",
        ]
        .map(OsString::from);
        let removed = session_remove(inherited);
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GH_REPO",
            "GH_HOST",
            "GH_TOKEN",
        ] {
            assert!(
                removed.contains(&OsString::from(name)),
                "{name} is not removed"
            );
        }
        assert!(!removed.contains(&OsString::from("HOME")));
        assert!(!removed.contains(&OsString::from("PATH")));
    }
}
