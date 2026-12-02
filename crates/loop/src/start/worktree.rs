//! The issue's worktree: `.claude/worktrees/<repo>-<N>` in the project's
//! checkout, on a new branch `loop/<N>` from a base the caller names.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use crate::verdict::Checker;

/// Why the worktree could not be made; `osti loop` parks with
/// `no_worktree`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorktreeError {
    /// git could not be run.
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    /// The worktree's folder is already there, as a parked attempt leaves
    /// it; reusing it is #94.
    #[error("the worktree folder {0} is already there")]
    FolderExists(PathBuf),
    /// The branch is already there, as a parked attempt leaves it.
    #[error("the branch {0} is already there")]
    BranchExists(String),
    /// The base starts with a dash, so git would read it as an option.
    #[error("the base {0:?} starts with a dash")]
    BadBase(String),
    /// git ran and failed.
    #[error("git worktree add failed ({status}): {stderr}")]
    Failed {
        /// git's exit status.
        status: ExitStatus,
        /// What git said.
        stderr: String,
    },
}

/// The branch issue `issue` is built on.
#[must_use]
pub fn branch_for(issue: u64) -> String {
    format!("loop/{issue}")
}

/// One issue's worktree, named but not yet made.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Worktree {
    /// The project's checkout.
    pub checkout: PathBuf,
    /// The worktree's folder.
    pub path: PathBuf,
    /// Its branch.
    pub branch: String,
}

impl Worktree {
    /// The worktree for issue `issue` of `project` (owner/repo) in
    /// `checkout`.
    #[must_use]
    pub fn for_issue(checkout: &Path, project: &str, issue: u64) -> Self {
        let repo = project.rsplit_once('/').map_or(project, |(_, repo)| repo);
        Self {
            checkout: checkout.to_path_buf(),
            path: checkout
                .join(".claude")
                .join("worktrees")
                .join(format!("{repo}-{issue}")),
            branch: branch_for(issue),
        }
    }

    /// The folder beside the worktree where `checker` runs in a fresh
    /// clone of the builder's last commit, a different one for each.
    #[must_use]
    pub fn check_path(&self, checker: Checker) -> PathBuf {
        let mut path = self.path.clone().into_os_string();
        path.push("-check-");
        path.push(checker.folder());
        PathBuf::from(path)
    }

    /// Makes the worktree with `git` (the program, `git` outside the
    /// tests), from `base`, such as `origin/main` just after a fetch.
    ///
    /// # Errors
    ///
    /// [`WorktreeError`] when the folder or the branch is already there,
    /// when `base` starts with a dash, or when git cannot run or fails.
    pub fn make(&self, git: &OsStr, base: &str) -> Result<(), WorktreeError> {
        if base.starts_with('-') {
            return Err(WorktreeError::BadBase(base.to_owned()));
        }
        if std::fs::symlink_metadata(&self.path).is_ok() {
            return Err(WorktreeError::FolderExists(self.path.clone()));
        }
        let branch_ref = format!("refs/heads/{}", self.branch);
        let found = self
            .git(git)
            .args(["show-ref", "--verify", "--quiet", &branch_ref])
            .output()
            .map_err(WorktreeError::Spawn)?;
        match found.status.code() {
            Some(0) => return Err(WorktreeError::BranchExists(self.branch.clone())),
            Some(1) => {}
            _ => return Err(failed(&found)),
        }
        let output = self
            .git(git)
            .args(["worktree", "add", "--no-track", "-b", &self.branch])
            .arg(&self.path)
            .arg(base)
            .output()
            .map_err(WorktreeError::Spawn)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(failed(&output))
        }
    }

    /// git, run in the checkout with every `GIT_` variable cleared: a
    /// hook's `GIT_DIR` would aim it elsewhere, as crates/guard/src/git.rs
    /// says.
    fn git(&self, git: &OsStr) -> Command {
        let mut command = Command::new(git);
        command.arg("-C").arg(&self.checkout);
        for (key, _) in std::env::vars_os() {
            if is_git_variable(&key) {
                command.env_remove(key);
            }
        }
        command
    }
}

/// Whether `name` is one of git's own variables, which can aim git at
/// another repository or index.
pub(super) fn is_git_variable(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with("GIT_")
}

fn failed(output: &std::process::Output) -> WorktreeError {
    WorktreeError::Failed {
        status: output.status,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn git(dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.arg("-C").arg(dir).args(args);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let out = command.output().unwrap();
        let none_found = args.first() == Some(&"config") && out.status.code() == Some(1);
        assert!(out.status.success() || none_found, "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn checkout(name: &str) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "osti-loop-worktree-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        git(&dir, &["init", "-q", "-b", "trunk"]);
        git(
            &dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        git(
            &dir,
            &["remote", "add", "origin", "https://example.com/o/repo.git"],
        );
        git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        dir
    }

    #[test]
    fn names_the_folder_after_the_repo_and_the_branch_after_the_issue() {
        let worktree = Worktree::for_issue(Path::new("/src/hdn"), "jonyardley/hdn-app", 42);
        assert_eq!(
            worktree,
            Worktree {
                checkout: PathBuf::from("/src/hdn"),
                path: PathBuf::from("/src/hdn/.claude/worktrees/hdn-app-42"),
                branch: "loop/42".to_owned(),
            }
        );
        assert_eq!(
            worktree.check_path(Checker::Reviewer),
            PathBuf::from("/src/hdn/.claude/worktrees/hdn-app-42-check-review")
        );
        assert_eq!(
            worktree.check_path(Checker::Qa),
            PathBuf::from("/src/hdn/.claude/worktrees/hdn-app-42-check-qa")
        );
    }

    #[test]
    fn makes_the_worktree_on_its_branch_from_origin_main() {
        let dir = checkout("make");
        let main = git(&dir, &["rev-parse", "origin/main"]);
        git(
            &dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "local only",
            ],
        );
        let worktree = Worktree::for_issue(&dir, "o/repo", 7);
        worktree.make(OsStr::new("git"), "origin/main").unwrap();
        assert_eq!(git(&worktree.path, &["rev-parse", "HEAD"]), main);
        assert_eq!(git(&worktree.path, &["branch", "--show-current"]), "loop/7");
        assert_eq!(
            git(&worktree.path, &["config", "--get-regexp", "^branch\\."]),
            ""
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_make_for_the_same_issue_fails() {
        let dir = checkout("again");
        let worktree = Worktree::for_issue(&dir, "o/repo", 8);
        worktree.make(OsStr::new("git"), "origin/main").unwrap();
        let err = worktree.make(OsStr::new("git"), "origin/main").unwrap_err();
        assert!(matches!(err, WorktreeError::FolderExists(_)), "{err:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_branch_left_by_a_parked_attempt_is_named() {
        let dir = checkout("branch");
        let worktree = Worktree::for_issue(&dir, "o/repo", 10);
        worktree.make(OsStr::new("git"), "origin/main").unwrap();
        git(
            &dir,
            &[
                "worktree",
                "remove",
                "--force",
                worktree.path.to_str().unwrap(),
            ],
        );
        let err = worktree.make(OsStr::new("git"), "origin/main").unwrap_err();
        assert!(
            matches!(&err, WorktreeError::BranchExists(branch) if branch == "loop/10"),
            "{err:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn makes_the_worktree_from_the_base_it_is_given() {
        let dir = checkout("base");
        git(&dir, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
        let trunk = git(&dir, &["rev-parse", "origin/trunk"]);
        git(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let worktree = Worktree::for_issue(&dir, "o/repo", 11);
        worktree.make(OsStr::new("git"), "origin/trunk").unwrap();
        assert_eq!(git(&worktree.path, &["rev-parse", "HEAD"]), trunk);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_base_that_starts_with_a_dash_is_refused() {
        let err = Worktree::for_issue(Path::new("/nowhere"), "o/repo", 1)
            .make(OsStr::new("git"), "--orphan")
            .unwrap_err();
        assert!(matches!(err, WorktreeError::BadBase(_)), "{err:?}");
    }

    #[test]
    fn no_origin_main_fails() {
        let dir = checkout("no-main");
        git(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let err = Worktree::for_issue(&dir, "o/repo", 9)
            .make(OsStr::new("git"), "origin/main")
            .unwrap_err();
        match err {
            WorktreeError::Failed { stderr, .. } => assert_ne!(stderr, ""),
            other => panic!("expected Failed, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_git_that_cannot_run_fails() {
        let err = Worktree::for_issue(Path::new("/nowhere"), "o/repo", 1)
            .make(OsStr::new("/nonexistent/osti-test-git"), "origin/main")
            .unwrap_err();
        assert!(matches!(err, WorktreeError::Spawn(_)), "{err:?}");
    }
}
