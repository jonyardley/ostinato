//! What the push rule needs to know about a repository, asked of git.
//!
//! Behind a trait so the rules can be tested without a repository. The real
//! one clears every `GIT_` variable before it runs git, so a variable git
//! hands its own hooks (`GIT_DIR`, `GIT_INDEX_FILE` and the like) cannot
//! point the lookup at another repository.

use std::path::Path;
use std::process::{Command, Output};

/// The branch facts a `git push` is checked against.
pub trait Repo {
    /// The branch checked out in `dir`, or `None` when HEAD is detached.
    ///
    /// # Errors
    ///
    /// A message when git cannot say.
    fn current_branch(&self, dir: &Path) -> Result<Option<String>, String>;

    /// The branch a bare `git push` in `dir` would update on its remote,
    /// when git can work it out (`@{push}`).
    fn push_branch(&self, dir: &Path) -> Option<String>;

    /// The default branch of each remote of the repository in `dir`, as
    /// its `refs/remotes/<remote>/HEAD` names it.
    ///
    /// # Errors
    ///
    /// A message when git cannot list the remotes or read one's HEAD.
    fn default_branches(&self, dir: &Path) -> Result<Vec<String>, String>;

    /// The settings in `dir` that change where a push goes, as git reads
    /// them from every config file: each `remote.<name>.push`,
    /// `remote.<name>.mirror` and `push.default`, as (key, value) pairs
    /// with the key in git's lower case form.
    ///
    /// # Errors
    ///
    /// A message when git cannot read its config.
    fn push_config(&self, dir: &Path) -> Result<Vec<(String, String)>, String>;
}

/// The keys `push_config` asks for, as a regular expression over git's
/// lower case key names.
const PUSH_KEYS: &str = r"^(remote\..*\.(push|mirror)|push\.default)$";

/// Asks the git on the PATH.
#[derive(Debug, Clone, Copy, Default)]
pub struct Git;

impl Git {
    fn run(dir: &Path, args: &[&str]) -> Result<Output, String> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(dir)
            .arg("--no-optional-locks")
            .args(args);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        command
            .output()
            .map_err(|err| format!("could not run git: {err}"))
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn failure(args: &[&str], output: &Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim().lines().next().unwrap_or("no message")
        )
    }
}

impl Repo for Git {
    fn current_branch(&self, dir: &Path) -> Result<Option<String>, String> {
        let args = ["symbolic-ref", "--quiet", "--short", "HEAD"];
        let output = Self::run(dir, &args)?;
        match output.status.code() {
            Some(0) => Ok(Some(Self::stdout(&output))),
            Some(1) => Ok(None),
            _ => Err(Self::failure(&args, &output)),
        }
    }

    fn push_branch(&self, dir: &Path) -> Option<String> {
        let output = Self::run(dir, &["rev-parse", "--abbrev-ref", "@{push}"]).ok()?;
        if !output.status.success() {
            return None;
        }
        // origin/feature: the remote's name, then the branch.
        Self::stdout(&output)
            .split_once('/')
            .map(|(_, branch)| branch.to_owned())
    }

    fn default_branches(&self, dir: &Path) -> Result<Vec<String>, String> {
        let output = Self::run(dir, &["remote"])?;
        if !output.status.success() {
            return Err(Self::failure(&["remote"], &output));
        }
        let mut branches = Vec::new();
        for remote in Self::stdout(&output).lines().map(str::trim) {
            if remote.is_empty() {
                continue;
            }
            let head = format!("refs/remotes/{remote}/HEAD");
            let args = ["symbolic-ref", "--quiet", "--short", head.as_str()];
            let found = Self::run(dir, &args)?;
            match found.status.code() {
                Some(0) => {
                    let short = Self::stdout(&found);
                    let prefix = format!("{remote}/");
                    let branch = short.strip_prefix(&prefix).unwrap_or(&short);
                    branches.push(branch.to_owned());
                }
                // No HEAD recorded for this remote.
                Some(1) => {}
                _ => return Err(Self::failure(&args, &found)),
            }
        }
        Ok(branches)
    }

    fn push_config(&self, dir: &Path) -> Result<Vec<(String, String)>, String> {
        let args = ["config", "--get-regexp", PUSH_KEYS];
        let output = Self::run(dir, &args)?;
        match output.status.code() {
            Some(0) => Ok(Self::stdout(&output)
                .lines()
                .map(|line| {
                    let (key, value) = line.split_once(' ').unwrap_or((line, ""));
                    (key.to_ascii_lowercase(), value.trim().to_owned())
                })
                .collect()),
            // None set.
            Some(1) => Ok(Vec::new()),
            _ => Err(Self::failure(&args, &output)),
        }
    }
}
