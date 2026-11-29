//! The issue's worktree: `.claude/worktrees/<repo>-<N>` in the project's
//! checkout, on a new branch `loop/<N>` from origin/main.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

/// Why the worktree could not be made; `osti loop` parks with
/// `no_worktree`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorktreeError {
    /// git could not be run.
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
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

    /// Makes the worktree with `git` (the program, `git` outside the
    /// tests), from origin/main as the checkout last fetched it.
    ///
    /// # Errors
    ///
    /// [`WorktreeError`] when git cannot run or fails, for example because
    /// the folder or the branch is already there.
    pub fn make(&self, git: &OsStr) -> Result<(), WorktreeError> {
        let mut command = Command::new(git);
        command
            .arg("-C")
            .arg(&self.checkout)
            .args(["worktree", "add", "--no-track", "-b", &self.branch])
            .arg(&self.path)
            .arg("origin/main");
        // A hook's GIT_DIR would aim git elsewhere, as crates/guard/src/git.rs says.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command.output().map_err(WorktreeError::Spawn)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(WorktreeError::Failed {
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            })
        }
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
        worktree.make(OsStr::new("git")).unwrap();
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
        worktree.make(OsStr::new("git")).unwrap();
        let err = worktree.make(OsStr::new("git")).unwrap_err();
        assert!(matches!(err, WorktreeError::Failed { .. }), "{err:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_origin_main_fails() {
        let dir = checkout("no-main");
        git(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let err = Worktree::for_issue(&dir, "o/repo", 9)
            .make(OsStr::new("git"))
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
            .make(OsStr::new("/nonexistent/osti-test-git"))
            .unwrap_err();
        assert!(matches!(err, WorktreeError::Spawn(_)), "{err:?}");
    }
}
