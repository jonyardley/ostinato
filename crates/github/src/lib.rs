//! Posts issue notes and changes labels on GitHub through the gh command.
//!
//! Owned by lane A (record and write). Every call goes through a [`Runner`],
//! so tests hand in a fake and never reach GitHub; [`comment`],
//! [`add_label`] and [`remove_label`] use [`GhCli`], the real gh on `PATH`.
//! Errors are returned, never panics.

use std::io::Write;
use std::process::{Command, Stdio};

/// What can go wrong talking to GitHub.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GithubError {
    /// The issue, label or note was refused before gh ran; the text says
    /// why.
    #[error("{0}")]
    Invalid(String),
    /// gh could not be started, or its input or output failed.
    #[error("could not run gh: {0}")]
    Run(#[source] std::io::Error),
    /// gh ran and failed.
    #[error("{command} failed ({status}): {stderr}")]
    Failed {
        /// What was asked of gh, such as `gh issue comment`.
        command: String,
        /// How gh exited, such as `exit 1`.
        status: String,
        /// What gh printed on standard error, trimmed.
        stderr: String,
    },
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

    /// The issue or pull request a github.com link points at, such as
    /// `https://github.com/jonyardley/intrada/issues/2806`, or `None` when
    /// the link is not one. [`IssueRef::from_link`] tells a link elsewhere
    /// apart from a GitHub link that names no issue.
    #[must_use]
    pub fn from_url(url: &str) -> Option<Self> {
        Self::from_link(url).ok().flatten()
    }

    /// The issue or pull request a link points at: `Ok(None)` when it is
    /// not a GitHub link at all, and an error when it is a link to
    /// github.com (or www.github.com) that does not name an issue or pull
    /// request, such as a discussion, a repo's front page or a pull
    /// request's files, so a note never goes to some other issue by
    /// mistake.
    ///
    /// # Errors
    ///
    /// [`GithubError::Invalid`] for a GitHub link that is not
    /// `/owner/repo/issues/N` or `/owner/repo/pull/N`, with an optional
    /// trailing slash, query or fragment.
    pub fn from_link(url: &str) -> Result<Option<Self>, GithubError> {
        let lower = url.to_ascii_lowercase();
        let Some(after_scheme) = ["https://", "http://"]
            .into_iter()
            .find(|scheme| lower.starts_with(scheme))
            .and_then(|scheme| url.get(scheme.len()..))
        else {
            return Ok(None);
        };
        let (host, path) = after_scheme
            .find(['/', '?', '#'])
            .map_or((after_scheme, ""), |at| after_scheme.split_at(at));
        // Any user name and port are not part of the host.
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        let host = host.split_once(':').map_or(host, |(host, _)| host);
        let host = host.to_ascii_lowercase();
        if host != "github.com" && host != "www.github.com" {
            return Ok(None);
        }
        Self::from_path(path).map(Some).ok_or_else(|| {
            GithubError::Invalid(format!(
                "{url:?} is a GitHub link but not to an issue or pull request, so the note has nowhere to go: give the issue's link, or no note"
            ))
        })
    }

    /// The issue a github.com link's path names, from its leading slash.
    fn from_path(path: &str) -> Option<Self> {
        let path = path.strip_prefix('/')?.split(['#', '?']).next()?;
        let mut parts = path.split('/');
        let owner = parts.next()?;
        let repo = parts.next()?;
        let kind = parts.next()?;
        let number = parts.next()?;
        let rest_is_empty = parts.next().is_none_or(str::is_empty) && parts.next().is_none();
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let issue = Self::new(format!("{owner}/{repo}"), number.parse().ok()?);
        (matches!(kind, "issues" | "pull") && rest_is_empty && issue.check().is_ok())
            .then_some(issue)
    }

    /// Checks the issue is one gh can be asked about: the repo is
    /// `owner/repo`, each letters, digits, dots, dashes and underscores and
    /// not starting with a dash, and the number is from 1. Every call to gh
    /// checks this first; a caller that writes something before calling
    /// can check it sooner.
    ///
    /// # Errors
    ///
    /// [`GithubError::Invalid`] saying what is wrong.
    pub fn check(&self) -> Result<(), GithubError> {
        let part = |text: &str| {
            !text.is_empty()
                && text != "."
                && text != ".."
                && !text.starts_with('-')
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        };
        match self.repo.split_once('/') {
            Some((owner, repo)) if part(owner) && part(repo) && self.number > 0 => Ok(()),
            _ => Err(GithubError::Invalid(format!(
                "{}#{} is not an issue: the repo must be owner/repo and the number from 1",
                self.repo, self.number
            ))),
        }
    }
}

/// How one run of gh went.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ran {
    /// How it exited, such as `exit 1`, when it failed; `None` when it
    /// succeeded.
    pub failure: Option<String>,
    /// What it printed on standard error.
    pub stderr: String,
}

impl Ran {
    /// A run that succeeded.
    #[must_use]
    pub fn ok() -> Self {
        Self {
            failure: None,
            stderr: String::new(),
        }
    }

    /// A run that failed, with how it exited and what it printed.
    #[must_use]
    pub fn failed(status: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            failure: Some(status.into()),
            stderr: stderr.into(),
        }
    }
}

/// Runs gh with some arguments and some standard input. [`GhCli`] runs the
/// real one; tests hand in a fake.
pub trait Runner {
    /// Runs gh with `args`, writing `stdin` to its standard input.
    ///
    /// # Errors
    ///
    /// Any error starting gh or talking to it.
    fn run(&self, args: &[&str], stdin: &str) -> std::io::Result<Ran>;
}

/// The gh command on `PATH`, with its prompts switched off.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct GhCli;

impl Runner for GhCli {
    fn run(&self, args: &[&str], stdin: &str) -> std::io::Result<Ran> {
        let mut child = Command::new("gh")
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        // Write standard input on its own thread while waiting, so a gh that
        // prints a lot before reading cannot block both sides.
        let (output, written) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || match input {
                Some(mut pipe) => pipe.write_all(stdin.as_bytes()),
                None => Ok(()),
            });
            let output = child.wait_with_output();
            let written = writer
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("writing to gh failed")));
            (output, written)
        });
        let output = output?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            let status = output.status.code().map_or_else(
                || "killed by a signal".to_owned(),
                |code| format!("exit {code}"),
            );
            return Ok(Ran::failed(status, stderr));
        }
        written?;
        Ok(Ran {
            failure: None,
            stderr,
        })
    }
}

/// Posts `body` as a comment on the issue through the real gh.
///
/// # Errors
///
/// As [`comment_with`].
pub fn comment(issue: &IssueRef, body: &str) -> Result<(), GithubError> {
    comment_with(&GhCli, issue, body)
}

/// Adds `label` to the issue through the real gh.
///
/// # Errors
///
/// As [`add_label_with`].
pub fn add_label(issue: &IssueRef, label: &str) -> Result<(), GithubError> {
    add_label_with(&GhCli, issue, label)
}

/// Removes `label` from the issue through the real gh.
///
/// # Errors
///
/// As [`remove_label_with`].
pub fn remove_label(issue: &IssueRef, label: &str) -> Result<(), GithubError> {
    remove_label_with(&GhCli, issue, label)
}

/// Posts `body` as a comment on the issue through `runner`. The body goes
/// on standard input, so its length and its characters never matter.
///
/// # Errors
///
/// [`GithubError::Invalid`] for an issue that is not owner/repo and a
/// number, or an empty body; [`GithubError::Run`] when gh cannot be run;
/// [`GithubError::Failed`] when gh fails.
pub fn comment_with(runner: &impl Runner, issue: &IssueRef, body: &str) -> Result<(), GithubError> {
    issue.check()?;
    if body.trim().is_empty() {
        return Err(GithubError::Invalid("the note is empty".to_owned()));
    }
    let number = issue.number.to_string();
    run(
        runner,
        "gh issue comment",
        &[
            "issue",
            "comment",
            &number,
            "--repo",
            &issue.repo,
            "--body-file",
            "-",
        ],
        body,
    )
}

/// Adds `label` to the issue through `runner`.
///
/// # Errors
///
/// As [`comment_with`], with an empty label or one holding a comma refused.
pub fn add_label_with(
    runner: &impl Runner,
    issue: &IssueRef,
    label: &str,
) -> Result<(), GithubError> {
    edit_label(runner, issue, "--add-label", label)
}

/// Removes `label` from the issue through `runner`.
///
/// # Errors
///
/// As [`comment_with`], with an empty label or one holding a comma refused.
pub fn remove_label_with(
    runner: &impl Runner,
    issue: &IssueRef,
    label: &str,
) -> Result<(), GithubError> {
    edit_label(runner, issue, "--remove-label", label)
}

/// `gh issue edit` with one label flag. gh splits a label list on commas,
/// so a label holding one is refused rather than sent as two.
fn edit_label(
    runner: &impl Runner,
    issue: &IssueRef,
    flag: &str,
    label: &str,
) -> Result<(), GithubError> {
    issue.check()?;
    if label.trim().is_empty() || label.contains(',') {
        return Err(GithubError::Invalid(format!(
            "{label:?} is not a label: it must not be empty or hold a comma"
        )));
    }
    let number = issue.number.to_string();
    let option = format!("{flag}={label}");
    run(
        runner,
        "gh issue edit",
        &["issue", "edit", &number, "--repo", &issue.repo, &option],
        "",
    )
}

fn run(runner: &impl Runner, command: &str, args: &[&str], stdin: &str) -> Result<(), GithubError> {
    let ran = runner.run(args, stdin).map_err(GithubError::Run)?;
    match ran.failure {
        None => Ok(()),
        Some(status) => Err(GithubError::Failed {
            command: command.to_owned(),
            status,
            stderr: ran.stderr.trim().to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    type Call = (Vec<String>, String);

    /// A gh that remembers what it was asked and answers as told.
    struct Fake {
        calls: RefCell<Vec<Call>>,
        answer: fn() -> std::io::Result<Ran>,
    }

    impl Fake {
        fn answering(answer: fn() -> std::io::Result<Ran>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answer,
            }
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.borrow().clone()
        }
    }

    impl Runner for Fake {
        fn run(&self, args: &[&str], stdin: &str) -> std::io::Result<Ran> {
            self.calls
                .borrow_mut()
                .push((strings(args), stdin.to_owned()));
            (self.answer)()
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_comment_sends_its_body_on_standard_input() {
        let gh = Fake::answering(|| Ok(Ran::ok()));
        let issue = IssueRef::new("jonyardley/intrada", 2806);
        let body = "**Ostinato: built**\n\nIt's \"done\"; `$(rm -rf /)` stays text.";
        comment_with(&gh, &issue, body).unwrap();
        assert_eq!(
            gh.calls(),
            [(
                strings(&[
                    "issue",
                    "comment",
                    "2806",
                    "--repo",
                    "jonyardley/intrada",
                    "--body-file",
                    "-"
                ]),
                body.to_owned()
            )]
        );
    }

    #[test]
    fn labels_are_added_and_removed() {
        let gh = Fake::answering(|| Ok(Ran::ok()));
        let issue = IssueRef::new("o/r", 7);
        add_label_with(&gh, &issue, "needs-owner").unwrap();
        remove_label_with(&gh, &issue, "in-flight").unwrap();
        let args: Vec<Vec<String>> = gh.calls().into_iter().map(|call| call.0).collect();
        assert_eq!(
            args,
            [
                strings(&[
                    "issue",
                    "edit",
                    "7",
                    "--repo",
                    "o/r",
                    "--add-label=needs-owner"
                ]),
                strings(&[
                    "issue",
                    "edit",
                    "7",
                    "--repo",
                    "o/r",
                    "--remove-label=in-flight"
                ]),
            ]
        );
    }

    #[test]
    fn a_failing_gh_is_an_error_with_its_message() {
        let gh = Fake::answering(|| Ok(Ran::failed("exit 1", "HTTP 404: Not Found\n")));
        let err = comment_with(&gh, &IssueRef::new("o/r", 1), "hi").unwrap_err();
        assert_eq!(
            err.to_string(),
            "gh issue comment failed (exit 1): HTTP 404: Not Found"
        );
        let err = add_label_with(&gh, &IssueRef::new("o/r", 1), "x").unwrap_err();
        assert!(matches!(err, GithubError::Failed { .. }));
    }

    #[test]
    fn a_gh_that_will_not_start_is_an_error() {
        let gh = Fake::answering(|| Err(std::io::Error::from(std::io::ErrorKind::NotFound)));
        let err = remove_label_with(&gh, &IssueRef::new("o/r", 1), "x").unwrap_err();
        assert!(matches!(err, GithubError::Run(_)), "{err}");
    }

    #[test]
    fn bad_requests_never_reach_gh() {
        let gh = Fake::answering(|| Ok(Ran::ok()));
        for issue in [
            IssueRef::new("intrada", 1),
            IssueRef::new("o/r", 0),
            IssueRef::new("o/r/x", 1),
            IssueRef::new("-o/r", 1),
            IssueRef::new("../r", 1),
            IssueRef::new("o r/x", 1),
        ] {
            assert!(
                matches!(
                    comment_with(&gh, &issue, "hi"),
                    Err(GithubError::Invalid(_))
                ),
                "{issue:?}"
            );
        }
        let issue = IssueRef::new("o/r", 1);
        assert!(matches!(
            comment_with(&gh, &issue, " \n"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            add_label_with(&gh, &issue, ""),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            add_label_with(&gh, &issue, "a,b"),
            Err(GithubError::Invalid(_))
        ));
        assert_eq!(gh.calls(), Vec::new());
    }

    #[test]
    fn issue_links_are_read() {
        for (url, repo, number) in [
            (
                "https://github.com/jonyardley/intrada/issues/2806",
                "jonyardley/intrada",
                2806,
            ),
            ("https://github.com/o/r/pull/12", "o/r", 12),
            ("https://github.com/o/r/issues/3#issuecomment-1", "o/r", 3),
            ("https://github.com/o/r/issues/3?x=1", "o/r", 3),
            ("http://github.com/o/r.js/issues/4/", "o/r.js", 4),
        ] {
            assert_eq!(
                IssueRef::from_url(url),
                Some(IssueRef::new(repo, number)),
                "{url}"
            );
        }
        for url in [
            "https://gitlab.com/o/r/issues/1",
            "https://github.com/o/r",
            "https://github.com/o/r/issues",
            "https://github.com/o/r/issues/x",
            "https://github.com/o/r/discussions/1",
            "https://github.com/o/r/issues/0",
            "https://github.com/o/r/issues/1/files",
            "https://github.com/../r/issues/1",
        ] {
            assert_eq!(IssueRef::from_url(url), None, "{url}");
        }
    }

    #[test]
    fn a_github_link_to_no_issue_is_refused_not_ignored() {
        for (url, repo, number) in [
            ("https://www.github.com/o/r/pull/12", "o/r", 12),
            ("HTTPS://GitHub.com/o/r/issues/5", "o/r", 5),
            ("https://github.com/o/r/issues/5/", "o/r", 5),
            ("https://github.com:443/o/r/pull/6", "o/r", 6),
        ] {
            assert_eq!(
                IssueRef::from_link(url).unwrap(),
                Some(IssueRef::new(repo, number)),
                "{url}"
            );
        }
        for url in [
            "https://gitlab.com/o/r/issues/1",
            "https://example.com/t/2806",
            "https://github.com.example.com/o/r/issues/1",
            "ftp://github.com/o/r/issues/1",
        ] {
            assert_eq!(IssueRef::from_link(url).unwrap(), None, "{url}");
        }
        for url in [
            "https://github.com",
            "https://github.com/",
            "https://github.com/o/r",
            "https://www.github.com/o/r/discussions/1",
            "https://github.com/o/r/pull/7/files",
            "https://github.com/o/r/issues/+7",
            "https://github.com/o/r/issues/0",
            "https://github.com/-o/r/issues/1",
            "https://github.com/o/r/issues/1//",
            "https://github.com?x=/o/r/issues/1",
            "https://someone@github.com/o/r/discussions/1",
            "https://GITHUB.COM:443/o/r",
        ] {
            assert!(
                matches!(IssueRef::from_link(url), Err(GithubError::Invalid(_))),
                "{url}"
            );
        }
    }
}
