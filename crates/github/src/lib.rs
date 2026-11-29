//! Posts issue notes and changes labels on GitHub through the gh command.
//!
//! Owned by lane A (record and write). Every call goes through a [`Runner`],
//! so tests hand in a fake and never reach GitHub; [`comment`],
//! [`add_label`] and [`remove_label`] use [`GhCli`], the real gh on `PATH`.
//! The loop's draft pull request and its checks read go through
//! [`AgentGh`], gh acting as the agent. Errors are returned, never panics.

use std::ffi::OsString;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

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
    /// gh ran but its answer was not what was asked for.
    #[error("gh's answer could not be read: {0}")]
    Answer(String),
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
    /// What it printed on standard output.
    pub stdout: String,
}

impl Ran {
    /// A run that succeeded.
    #[must_use]
    pub fn ok() -> Self {
        Self::printed("")
    }

    /// A run that succeeded and printed `stdout`.
    #[must_use]
    pub fn printed(stdout: impl Into<String>) -> Self {
        Self {
            failure: None,
            stderr: String::new(),
            stdout: stdout.into(),
        }
    }

    /// A run that failed, with how it exited and what it printed.
    #[must_use]
    pub fn failed(status: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            failure: Some(status.into()),
            stderr: stderr.into(),
            stdout: String::new(),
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
        let mut gh = Command::new("gh");
        gh.env("GH_PROMPT_DISABLED", "1");
        run_command(gh, args, stdin)
    }
}

/// The variables, besides every `GIT_` one, that would make gh act as
/// someone other than the agent, or on another host or repository.
const OWNER_VARIABLES: [&str; 6] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_REPO",
];

/// gh acting as the agent: the agent's token as `GH_TOKEN`, with the
/// owner's tokens, host, repository and every inherited `GIT_` variable
/// removed. The token has no `Debug` or `Display` of its own, so no
/// message or log line can print it.
pub struct AgentGh {
    token: String,
    remove: Vec<OsString>,
}

impl std::fmt::Debug for AgentGh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentGh")
            .field("token", &"hidden")
            .field("remove", &self.remove)
            .finish()
    }
}

impl AgentGh {
    /// gh as the agent with `token`, given the names of the variables the
    /// caller's own environment holds, such as from [`std::env::vars_os`].
    ///
    /// # Errors
    ///
    /// [`GithubError::Invalid`] for an empty token, or one holding white
    /// space or a control character; the message never holds the token.
    pub fn new(
        token: String,
        inherited: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, GithubError> {
        if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(GithubError::Invalid(
                "the agent's token is empty or not one word".to_owned(),
            ));
        }
        let mut remove: Vec<OsString> = OWNER_VARIABLES.iter().map(OsString::from).collect();
        for name in inherited {
            if name.as_encoded_bytes().starts_with(b"GIT_") && !remove.contains(&name) {
                remove.push(name);
            }
        }
        Ok(Self { token, remove })
    }

    /// The gh command with the agent's environment, before its arguments.
    #[must_use]
    pub fn command(&self) -> Command {
        let mut gh = Command::new("gh");
        for name in &self.remove {
            gh.env_remove(name);
        }
        gh.env("GH_TOKEN", &self.token)
            .env("GH_PROMPT_DISABLED", "1");
        gh
    }
}

impl Runner for AgentGh {
    fn run(&self, args: &[&str], stdin: &str) -> std::io::Result<Ran> {
        run_command(self.command(), args, stdin)
    }
}

fn run_command(mut gh: Command, args: &[&str], stdin: &str) -> std::io::Result<Ran> {
    let mut child = gh
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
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
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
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

/// Opens a draft pull request from `head` into `base` as the agent.
///
/// # Errors
///
/// As [`create_draft_pr_with`].
pub fn create_draft_pr(
    gh: &AgentGh,
    repo: &str,
    branches: (&str, &str),
    title: &str,
    body: &str,
) -> Result<IssueRef, GithubError> {
    create_draft_pr_with(gh, repo, branches, title, body)
}

/// Opens a draft pull request in `repo` from the branch `branches.1` into
/// `branches.0` through `runner`, and returns it as gh printed its link.
/// The body goes on standard input, and each value is joined to its flag
/// in one argument, so a title starting with a dash stays a title.
///
/// # Errors
///
/// [`GithubError::Invalid`] for a repo that is not owner/repo, a branch
/// that is empty, starts with a dash or holds white space, or an empty
/// title or body; [`GithubError::Run`] or [`GithubError::Failed`] as for
/// [`comment_with`]; [`GithubError::Answer`] when gh printed no pull
/// request link.
pub fn create_draft_pr_with(
    runner: &impl Runner,
    repo: &str,
    branches: (&str, &str),
    title: &str,
    body: &str,
) -> Result<IssueRef, GithubError> {
    let args = draft_pr_args(repo, branches, title)?;
    if body.trim().is_empty() {
        return Err(GithubError::Invalid(
            "the pull request body is empty".to_owned(),
        ));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let printed = run_for_output(runner, "gh pr create", &args, body)?;
    printed
        .lines()
        .rev()
        .find_map(|line| IssueRef::from_url(line.trim()))
        .ok_or_else(|| GithubError::Answer("gh pr create printed no pull request link".to_owned()))
}

/// The arguments for `gh pr create`, each value joined to its flag.
fn draft_pr_args(
    repo: &str,
    (base, head): (&str, &str),
    title: &str,
) -> Result<Vec<String>, GithubError> {
    IssueRef::new(repo, 1).check()?;
    for branch in [base, head] {
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(GithubError::Invalid(format!(
                "{branch:?} is not a branch: it must not be empty, start with a dash or hold white space"
            )));
        }
    }
    if title.trim().is_empty() || title.chars().any(char::is_control) {
        return Err(GithubError::Invalid(
            "the pull request title must be one line of text".to_owned(),
        ));
    }
    Ok(vec![
        "pr".to_owned(),
        "create".to_owned(),
        "--draft".to_owned(),
        format!("--repo={repo}"),
        format!("--base={base}"),
        format!("--head={head}"),
        format!("--title={title}"),
        "--body-file=-".to_owned(),
    ])
}

/// How a commit's checks stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Checks {
    /// Every check finished and none failed.
    Pass,
    /// At least one check finished and failed, was cancelled or timed out.
    Fail,
    /// None yet, or some still to finish.
    Pending,
}

/// The checks on commit `sha` in `repo`, as the agent.
///
/// # Errors
///
/// As [`commit_checks_with`].
pub fn commit_checks(gh: &AgentGh, repo: &str, sha: &str) -> Result<Checks, GithubError> {
    commit_checks_with(gh, repo, sha)
}

/// The check runs on commit `sha` in `repo` through `runner`, read from
/// `repos/OWNER/REPO/commits/SHA/check-runs`, so a later push to the
/// branch never changes the answer. GitHub gives each check's latest run.
/// Commit statuses, the older API, are not read.
///
/// # Errors
///
/// [`GithubError::Invalid`] for a repo that is not owner/repo or a sha
/// that is not 40 hex digits; [`GithubError::Run`] or
/// [`GithubError::Failed`] as for [`comment_with`]; [`GithubError::Answer`]
/// when gh's answer is not the check runs, or holds more than one page.
pub fn commit_checks_with(
    runner: &impl Runner,
    repo: &str,
    sha: &str,
) -> Result<Checks, GithubError> {
    IssueRef::new(repo, 1).check()?;
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(GithubError::Invalid(format!(
            "{sha:?} is not a commit's full sha"
        )));
    }
    let endpoint = format!("repos/{repo}/commits/{sha}/check-runs?per_page=100");
    let printed = run_for_output(runner, "gh api", &["api", "--method=GET", &endpoint], "")?;
    parse_checks(&printed)
}

fn parse_checks(printed: &str) -> Result<Checks, GithubError> {
    let unreadable = || GithubError::Answer("the check runs were not in the answer".to_owned());
    let answer: Value = serde_json::from_str(printed).map_err(|_| unreadable())?;
    let runs = answer
        .get("check_runs")
        .and_then(Value::as_array)
        .ok_or_else(unreadable)?;
    let total = answer
        .get("total_count")
        .and_then(Value::as_u64)
        .ok_or_else(unreadable)?;
    if total != runs.len() as u64 {
        return Err(GithubError::Answer(format!(
            "{total} check runs, but only {} in one page",
            runs.len()
        )));
    }
    let mut pending = runs.is_empty();
    for run in runs {
        let status = run.get("status").and_then(Value::as_str);
        let conclusion = run.get("conclusion").and_then(Value::as_str);
        match (status, conclusion) {
            (Some("completed"), Some("success" | "neutral" | "skipped")) => {}
            (Some("completed"), _) => return Ok(Checks::Fail),
            _ => pending = true,
        }
    }
    Ok(if pending {
        Checks::Pending
    } else {
        Checks::Pass
    })
}

fn run(runner: &impl Runner, command: &str, args: &[&str], stdin: &str) -> Result<(), GithubError> {
    run_for_output(runner, command, args, stdin).map(drop)
}

fn run_for_output(
    runner: &impl Runner,
    command: &str,
    args: &[&str],
    stdin: &str,
) -> Result<String, GithubError> {
    let ran = runner.run(args, stdin).map_err(GithubError::Run)?;
    match ran.failure {
        None => Ok(ran.stdout),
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

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_draft_joins_each_value_to_its_flag_and_sends_the_body_on_standard_input() {
        let gh = Fake::answering(|| Ok(Ran::printed("https://github.com/o/r/pull/9\n")));
        let pr =
            create_draft_pr_with(&gh, "o/r", ("main", "loop/7"), "-x --merge", "note").unwrap();
        assert_eq!(pr, IssueRef::new("o/r", 9));
        assert_eq!(
            gh.calls(),
            [(
                strings(&[
                    "pr",
                    "create",
                    "--draft",
                    "--repo=o/r",
                    "--base=main",
                    "--head=loop/7",
                    "--title=-x --merge",
                    "--body-file=-",
                ]),
                "note".to_owned()
            )]
        );
    }

    #[test]
    fn a_bad_draft_never_reaches_gh() {
        let gh = Fake::answering(|| Ok(Ran::printed("https://github.com/o/r/pull/9")));
        for (repo, base, head, title, body) in [
            ("o", "main", "loop/7", "t", "b"),
            ("o/r", "-main", "loop/7", "t", "b"),
            ("o/r", "main", "--admin", "t", "b"),
            ("o/r", "main", "", "t", "b"),
            ("o/r", "main", "loop 7", "t", "b"),
            ("o/r", "main", "loop/7", " ", "b"),
            ("o/r", "main", "loop/7", "a\nb", "b"),
            ("o/r", "main", "loop/7", "t", "\n"),
        ] {
            let err = create_draft_pr_with(&gh, repo, (base, head), title, body).unwrap_err();
            assert!(matches!(err, GithubError::Invalid(_)), "{err}");
        }
        assert_eq!(gh.calls(), Vec::new());
    }

    #[test]
    fn a_draft_with_no_link_printed_is_an_error() {
        let gh = Fake::answering(|| Ok(Ran::printed("Creating pull request\n")));
        let err = create_draft_pr_with(&gh, "o/r", ("main", "loop/7"), "t", "b").unwrap_err();
        assert!(matches!(err, GithubError::Answer(_)), "{err}");
    }

    #[test]
    fn checks_are_read_for_the_pinned_commit() {
        let gh = Fake::answering(|| Ok(Ran::printed(r#"{"total_count":0,"check_runs":[]}"#)));
        assert_eq!(
            commit_checks_with(&gh, "o/r", SHA).unwrap(),
            Checks::Pending
        );
        let endpoint = format!("repos/o/r/commits/{SHA}/check-runs?per_page=100");
        assert_eq!(
            gh.calls(),
            [(strings(&["api", "--method=GET", &endpoint]), String::new())]
        );
        for sha in ["main", "-x", &SHA[1..], &format!("{}g", &SHA[1..])] {
            assert!(matches!(
                commit_checks_with(&gh, "o/r", sha),
                Err(GithubError::Invalid(_))
            ));
        }
    }

    fn checks_of(runs: &[(&str, Option<&str>)]) -> Result<Checks, GithubError> {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(status, conclusion)| serde_json::json!({"status": status, "conclusion": conclusion}))
            .collect();
        parse_checks(
            &serde_json::json!({"total_count": runs.len(), "check_runs": runs}).to_string(),
        )
    }

    #[test]
    fn each_check_state_is_read() {
        let done = ("completed", Some("success"));
        assert_eq!(
            checks_of(&[done, ("completed", Some("skipped"))]).unwrap(),
            Checks::Pass
        );
        assert_eq!(checks_of(&[]).unwrap(), Checks::Pending);
        assert_eq!(
            checks_of(&[done, ("in_progress", None)]).unwrap(),
            Checks::Pending
        );
        assert_eq!(
            checks_of(&[done, ("queued", None)]).unwrap(),
            Checks::Pending
        );
        for conclusion in [
            "failure",
            "cancelled",
            "timed_out",
            "action_required",
            "stale",
            "new",
        ] {
            let checks = checks_of(&[("queued", None), ("completed", Some(conclusion))]);
            assert_eq!(checks.unwrap(), Checks::Fail, "{conclusion}");
        }
    }

    #[test]
    fn an_unreadable_or_partial_answer_is_an_error() {
        for printed in [
            "",
            "[]",
            r#"{"check_runs":[]}"#,
            r#"{"total_count":101,"check_runs":[]}"#,
        ] {
            assert!(
                matches!(parse_checks(printed), Err(GithubError::Answer(_))),
                "{printed}"
            );
        }
    }

    #[test]
    fn the_agents_gh_sets_its_token_and_removes_the_owners() {
        let gh = AgentGh::new(
            "agent-test-value".to_owned(),
            ["PATH", "GIT_CONFIG_COUNT", "GIT_DIR", "GH_TOKEN"].map(OsString::from),
        )
        .unwrap();
        let envs: Vec<(String, Option<String>)> = gh
            .command()
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let set: Vec<_> = envs.iter().filter(|(_, value)| value.is_some()).collect();
        assert_eq!(
            set,
            [
                &("GH_PROMPT_DISABLED".to_owned(), Some("1".to_owned())),
                &("GH_TOKEN".to_owned(), Some("agent-test-value".to_owned())),
            ]
        );
        let mut removed: Vec<_> = envs
            .iter()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.as_str())
            .collect();
        removed.sort_unstable();
        assert_eq!(
            removed,
            [
                "GH_ENTERPRISE_TOKEN",
                "GH_HOST",
                "GH_REPO",
                "GITHUB_ENTERPRISE_TOKEN",
                "GITHUB_TOKEN",
                "GIT_CONFIG_COUNT",
                "GIT_DIR",
            ]
        );
        assert!(!format!("{gh:?}").contains("agent-test-value"));
    }

    #[test]
    fn the_agents_gh_refuses_a_missing_token_without_echoing_it() {
        for token in ["", "two words", "line\n"] {
            let err = AgentGh::new(token.to_owned(), []).unwrap_err();
            assert!(matches!(err, GithubError::Invalid(_)));
            if !token.is_empty() {
                assert!(!err.to_string().contains(token.trim()));
                assert!(!format!("{err:?}").contains(token.trim()));
            }
        }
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
