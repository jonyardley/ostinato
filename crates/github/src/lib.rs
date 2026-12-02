//! Posts issue notes and changes labels on GitHub through the gh command.
//!
//! Owned by lane A (record and write). Every call goes through a [`Runner`],
//! so tests hand in a fake and never reach GitHub; [`comment`],
//! [`add_label`] and [`remove_label`] use [`GhCli`], the real gh on `PATH`.
//! The loop's draft pull request and its checks read go through
//! [`AgentGh`], gh acting as the agent. Errors are returned, never panics.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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

/// The only variables gh as the agent inherits: what it needs to find
/// itself, its home and temporary folders, the locale, certificates and
/// proxies. Every other one, tokens, `GH_HOST`, `GH_REPO`, `GH_CONFIG_DIR`
/// and every `GIT_` one included, is left behind.
const AGENT_VARIABLES: [&str; 16] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
];

/// gh acting as the agent: started from an empty environment with only
/// [`AGENT_VARIABLES`] copied in, the agent's token as `GH_TOKEN`, and a
/// new private working folder for each call. The token has no
/// `Debug` or `Display` of its own, and the command holding it is never
/// handed out, so no message or log line can print it.
pub struct AgentGh {
    token: String,
    workdir: PathBuf,
    program: PathBuf,
}

/// A program found once on `PATH` and held by its real absolute path, so
/// a later change to `PATH` or a link cannot swap it, and checked to be a
/// program rather than a script in front of one, as `osti loop` checks
/// claude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinned(PathBuf);

impl Pinned {
    /// The first `name` in `path`'s absolute folders that is an executable
    /// file, by its real path.
    ///
    /// # Errors
    ///
    /// [`GithubError::Invalid`] when none is found, or the one found cannot
    /// be read or starts with `#!`.
    pub fn find(name: &str, path: Option<&OsStr>) -> Result<Self, GithubError> {
        use std::os::unix::fs::PermissionsExt;
        let found = std::env::split_paths(path.unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|file| {
                std::fs::metadata(file)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
            .ok_or_else(|| GithubError::Invalid(format!("{name} was not found on PATH")))?;
        let real = std::fs::canonicalize(&found).map_err(|err| {
            GithubError::Invalid(format!("could not read {}: {err}", found.display()))
        })?;
        let mut first = Vec::with_capacity(2);
        std::fs::File::open(&real)
            .and_then(|file| file.take(2).read_to_end(&mut first))
            .map_err(|err| {
                GithubError::Invalid(format!("could not read {}: {err}", real.display()))
            })?;
        if first == b"#!" {
            return Err(GithubError::Invalid(format!(
                "{} is a script, not the {name} program",
                real.display()
            )));
        }
        Ok(Self(real))
    }

    /// The program's real absolute path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::fmt::Debug for AgentGh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentGh")
            .field("token", &"hidden")
            .field("workdir", &self.workdir)
            .field("program", &self.program)
            .finish()
    }
}

impl AgentGh {
    /// gh as the agent with `token`, each call run from its own new folder
    /// under `workdir`, such as the temporary folder, that only osti can
    /// enter and that is removed after.
    ///
    /// # Errors
    ///
    /// [`GithubError::Invalid`] for an empty token, or one holding white
    /// space or a control character, or a working folder that is not an
    /// absolute path; the message never holds the token.
    pub fn new(
        token: String,
        gh: &Pinned,
        workdir: impl Into<PathBuf>,
    ) -> Result<Self, GithubError> {
        if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(GithubError::Invalid(
                "the agent's token is empty or not one word".to_owned(),
            ));
        }
        let workdir = workdir.into();
        if !workdir.is_absolute() {
            return Err(GithubError::Invalid(format!(
                "gh as the agent needs an absolute working folder, not {}",
                workdir.display()
            )));
        }
        Ok(Self {
            token,
            workdir,
            program: gh.path().to_path_buf(),
        })
    }

    /// `program` from an empty environment with only [`AGENT_VARIABLES`]
    /// and gh's prompts off.
    fn agent_env(program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.env_clear();
        for name in AGENT_VARIABLES {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("GH_PROMPT_DISABLED", "1");
        command
    }

    /// The pinned `git` in `dir`, reading no config but its own repository's
    /// and these settings: no global or system file, https only, no proxy,
    /// tags and submodules left alone, no hook, git's SSH off and every
    /// credential helper cleared but the agent's gh, which alone reads the
    /// token, from the file `token`.
    fn git(&self, git: &Pinned, dir: &Path, token: &Path) -> Command {
        let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"));
        let helper = format!(
            "credential.helper=!GH_TOKEN=\"$(/bin/cat {})\" {} auth git-credential",
            quote(token),
            quote(&self.program)
        );
        let mut command = Self::agent_env(git.path());
        command.current_dir(dir);
        for setting in [
            "protocol.allow=never",
            "protocol.https.allow=always",
            "http.proxy=",
            "http.sslVerify=true",
            "push.followTags=false",
            "push.recurseSubmodules=no",
            "core.hooksPath=/dev/null",
            "core.askPass=",
            "credential.helper=",
            &helper,
        ] {
            command.args(["-c", setting]);
        }
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", "false");
        command
    }

    /// Pushes the commit `sha`, whose objects are in `objects`, to
    /// `refs/heads/<branch>` at `url`, as the agent, through [`Self::git`]
    /// from a new bare repository in a folder only osti can enter, which
    /// borrows `objects` and none of the checkout's config. It never
    /// forces, so GitHub refuses a push that would rewrite the branch.
    ///
    /// # Errors
    ///
    /// When the folder cannot be made or git cannot be started or its
    /// output read. A push git refused comes back as a [`Ran`] with its
    /// failure.
    pub fn push(
        &self,
        git: &Pinned,
        objects: &Path,
        url: &str,
        target: (&str, &str),
    ) -> std::io::Result<Ran> {
        self.send(git, objects, url, target, &["--quiet"])
    }

    /// [`Self::push`] as a dry run with `--porcelain` output, which GitHub
    /// answers only once it has checked the token may push, so nothing is
    /// sent and no branch is made (#132).
    ///
    /// # Errors
    ///
    /// As [`Self::push`].
    pub fn dry_run_push(
        &self,
        git: &Pinned,
        objects: &Path,
        url: &str,
        target: (&str, &str),
    ) -> std::io::Result<Ran> {
        self.send(git, objects, url, target, &["--dry-run", "--porcelain"])
    }

    fn send(
        &self,
        git: &Pinned,
        objects: &Path,
        url: &str,
        (sha, branch): (&str, &str),
        flags: &[&str],
    ) -> std::io::Result<Ran> {
        use std::os::unix::fs::OpenOptionsExt;
        let private = Private::new(&self.workdir)?;
        let token = private.0.join("token");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)?
            .write_all(self.token.as_bytes())?;
        let bare = private.0.join("push.git");
        let mut init = self.git(git, &private.0, &token);
        init.args(["init", "--quiet", "--bare", "--template="])
            .arg(&bare);
        let made = run_command(init, &[], "")?;
        if made.failure.is_some() {
            return Ok(made);
        }
        let mut alternates = objects.as_os_str().as_encoded_bytes().to_vec();
        alternates.push(b'\n');
        std::fs::write(bare.join("objects/info/alternates"), alternates)?;
        let mut push = self.git(git, &bare, &token);
        push.args(["push", "--no-verify"])
            .args(flags)
            .arg(url)
            .arg(format!("{sha}:refs/heads/{branch}"));
        run_command(push, &[], "")
    }
}

/// A folder only osti can enter, made new under a parent and removed with
/// all it holds when dropped. Making it fails rather than reuse a name
/// someone else made first.
struct Private(PathBuf);

impl Private {
    fn new(parent: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static MADE: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = parent.join(format!(
            "osti-agent-{}-{}-{nanos}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Runner for AgentGh {
    fn run(&self, args: &[&str], stdin: &str) -> std::io::Result<Ran> {
        let private = Private::new(&self.workdir)?;
        let mut gh = Self::agent_env(&self.program);
        gh.env("GH_TOKEN", &self.token).current_dir(&private.0);
        run_command(gh, args, stdin)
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
        return Ok(Ran {
            failure: Some(status),
            stderr,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        });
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

/// Closes the issue through `runner`, with `comment` posted as it closes.
///
/// # Errors
///
/// As [`comment_with`].
pub fn close_with(
    runner: &impl Runner,
    issue: &IssueRef,
    comment: &str,
) -> Result<(), GithubError> {
    issue.check()?;
    if comment.trim().is_empty() {
        return Err(GithubError::Invalid("the note is empty".to_owned()));
    }
    let number = issue.number.to_string();
    run(
        runner,
        "gh issue close",
        &[
            "issue",
            "close",
            &number,
            "--repo",
            &issue.repo,
            "--comment",
            comment,
        ],
        "",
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

/// The two branches of a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Branches<'a> {
    /// The branch the pull request merges into, such as `main`.
    pub base: &'a str,
    /// The branch holding the work, such as `loop/7`.
    pub head: &'a str,
}

/// A draft pull request as opened: where it is, and the commit its head
/// branch was at, which the checks read is pinned to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DraftPr {
    /// The pull request.
    pub pr: IssueRef,
    /// The full sha of its head commit when it was opened, or why it
    /// could not be read once the pull request was open.
    pub head_sha: Result<String, String>,
}

/// Opens a draft pull request from `branches.head` into `branches.base`
/// as the agent.
///
/// # Errors
///
/// As [`create_draft_pr_with`].
pub fn create_draft_pr(
    gh: &AgentGh,
    repo: &str,
    branches: Branches<'_>,
    title: &str,
    body: &str,
) -> Result<DraftPr, GithubError> {
    create_draft_pr_with(gh, repo, branches, title, body)
}

/// Opens a draft pull request in `repo` from `branches.head` into
/// `branches.base` through `runner`, then reads its head commit; once
/// the pull request is open, a head that cannot be read is kept as the
/// reason in [`DraftPr::head_sha`], so its number is never lost. The body
/// goes on standard input, and each value is joined to its flag in one
/// argument, so a title starting with a dash stays a title.
///
/// # Errors
///
/// [`GithubError::Invalid`] for a repo that is not owner/repo, a branch
/// that is empty, starts with a dash or holds white space, or an empty
/// title or body; [`GithubError::Run`] or [`GithubError::Failed`] as for
/// [`comment_with`] for `gh pr create`; [`GithubError::Answer`] when gh
/// printed no pull request link or a link to another repo.
pub fn create_draft_pr_with(
    runner: &impl Runner,
    repo: &str,
    branches: Branches<'_>,
    title: &str,
    body: &str,
) -> Result<DraftPr, GithubError> {
    let args = draft_pr_args(repo, branches, title)?;
    if body.trim().is_empty() {
        return Err(GithubError::Invalid(
            "the pull request body is empty".to_owned(),
        ));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let printed = run_for_output(runner, "gh pr create", &args, body)?;
    let pr = printed
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| line.contains("/pull/"))
        .find_map(IssueRef::from_url)
        .ok_or_else(|| {
            GithubError::Answer("gh pr create printed no pull request link".to_owned())
        })?;
    if !pr.repo.eq_ignore_ascii_case(repo) {
        return Err(GithubError::Answer(format!(
            "gh pr create printed a link to {}#{}, not to {repo}",
            pr.repo, pr.number
        )));
    }
    let head_sha = pr_head_with(runner, repo, pr.number)
        .map(|head| head.sha)
        .map_err(|err| err.to_string());
    Ok(DraftPr { pr, head_sha })
}

/// A pull request's head commit and how many commits GitHub says it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrHead {
    /// The full sha of its head commit.
    pub sha: String,
    /// The number of commits it holds.
    pub commits: u64,
}

/// One commit of a pull request as GitHub holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrCommit {
    /// Its full sha.
    pub sha: String,
    /// Its whole message.
    pub message: String,
}

/// Pull request `number`'s head commit and commit count in `repo`,
/// through `runner`.
///
/// # Errors
///
/// [`GithubError::Invalid`] for a repo that is not owner/repo;
/// [`GithubError::Run`] or [`GithubError::Failed`] as for
/// [`comment_with`]; [`GithubError::Answer`] when the head sha is not 40
/// hex digits or the count is missing.
pub fn pr_head_with(runner: &impl Runner, repo: &str, number: u64) -> Result<PrHead, GithubError> {
    IssueRef::new(repo, number).check()?;
    let endpoint = format!("repos/{repo}/pulls/{number}");
    let printed = run_for_output(runner, "gh api", &["api", "--method=GET", &endpoint], "")?;
    let answer: Value = serde_json::from_str(&printed)
        .map_err(|_| GithubError::Answer("the pull request was not in the answer".to_owned()))?;
    let sha = answer
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .filter(|sha| is_sha(sha))
        .ok_or_else(|| {
            GithubError::Answer("the pull request's head sha was not in the answer".to_owned())
        })?
        .to_owned();
    let commits = answer
        .get("commits")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            GithubError::Answer("the pull request's commit count was not in the answer".to_owned())
        })?;
    Ok(PrHead { sha, commits })
}

/// GitHub lists at most this many commits of a pull request.
const PR_COMMITS_LISTED: u64 = 250;
const PR_COMMITS_PAGE: usize = 100;

/// Every commit of pull request `number` in `repo`, oldest first, read
/// page by page through `runner`.
///
/// # Errors
///
/// As [`pr_head_with`], and [`GithubError::Answer`] for a commit without
/// a 40 hex digit sha or a message, or a list that may be cut short:
/// GitHub lists at most 250.
pub fn pr_commits_with(
    runner: &impl Runner,
    repo: &str,
    number: u64,
) -> Result<Vec<PrCommit>, GithubError> {
    IssueRef::new(repo, number).check()?;
    let mut commits = Vec::new();
    for page in 1.. {
        let endpoint =
            format!("repos/{repo}/pulls/{number}/commits?per_page={PR_COMMITS_PAGE}&page={page}");
        let printed = run_for_output(runner, "gh api", &["api", "--method=GET", &endpoint], "")?;
        let answer: Value = serde_json::from_str(&printed).map_err(|_| {
            GithubError::Answer("the pull request's commits were not in the answer".to_owned())
        })?;
        let listed = answer.as_array().ok_or_else(|| {
            GithubError::Answer("the pull request's commits were not in the answer".to_owned())
        })?;
        for commit in listed {
            let sha = commit
                .get("sha")
                .and_then(Value::as_str)
                .filter(|sha| is_sha(sha));
            let message = commit.pointer("/commit/message").and_then(Value::as_str);
            let (Some(sha), Some(message)) = (sha, message) else {
                return Err(GithubError::Answer(
                    "a pull request commit had no full sha or message".to_owned(),
                ));
            };
            commits.push(PrCommit {
                sha: sha.to_owned(),
                message: message.to_owned(),
            });
        }
        if u64::try_from(commits.len()).unwrap_or(u64::MAX) >= PR_COMMITS_LISTED {
            return Err(GithubError::Answer(format!(
                "the pull request lists {PR_COMMITS_LISTED} commits or more, so the list may be cut short"
            )));
        }
        if listed.len() < PR_COMMITS_PAGE {
            break;
        }
    }
    Ok(commits)
}

/// The arguments for `gh pr create`, each value joined to its flag.
fn draft_pr_args(
    repo: &str,
    Branches { base, head }: Branches<'_>,
    title: &str,
) -> Result<Vec<String>, GithubError> {
    IssueRef::new(repo, 1).check()?;
    check_branch(base)?;
    check_branch(head)?;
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

fn check_branch(branch: &str) -> Result<(), GithubError> {
    if branch.is_empty()
        || branch.starts_with('-')
        || branch.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(GithubError::Invalid(format!(
            "{branch:?} is not a branch: it must not be empty, start with a dash or hold white space"
        )));
    }
    Ok(())
}

fn is_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// How a commit's checks stand against its base branch's required checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Checks {
    /// Every required check has a successful run or status on the commit,
    /// and nothing on it failed. On a draft, a required check that was
    /// only skipped is set aside, and at least one other must succeed, so
    /// a draft can pass while a main CI job skipped, as GitHub's merge does.
    Pass,
    /// A check run or status failed, was cancelled or timed out, a
    /// required check was only neutral, or only skipped when the pull
    /// request is not a draft. On a draft, every required check skipped.
    Fail,
    /// A required check has no result yet, or is still to finish.
    Pending,
    /// The base branch's rulesets and protection require no checks, so
    /// nothing can say the commit passed.
    NoRequiredChecks,
}

/// The checks on commit `sha` in `repo`, against `base`'s required
/// checks, as the agent, for a pull request that is a `draft` or not.
///
/// # Errors
///
/// As [`commit_checks_with`].
pub fn commit_checks(
    gh: &AgentGh,
    repo: &str,
    base: &str,
    sha: &str,
    draft: bool,
) -> Result<Checks, GithubError> {
    commit_checks_with(gh, repo, base, sha, draft)
}

/// The checks on commit `sha` in `repo` through `runner`. The required
/// check names come from `base`'s rulesets
/// (`repos/OWNER/REPO/rules/branches/BASE`) and its classic protection,
/// read from the branch (`repos/OWNER/REPO/branches/BASE`), each with the
/// app it is pinned to; the results from the commit's check runs and its
/// commit statuses, both pinned to `sha`, so a later push never changes
/// the answer. Any read that fails leaves the required checks unknown and
/// is an error. On a `draft`, a required check that only skipped is set
/// aside, since workflows such as pr-body skip on drafts.
///
/// # Errors
///
/// [`GithubError::Invalid`] for a repo that is not owner/repo, a base
/// that is not a plain branch name, or a sha that is not 40 hex digits;
/// [`GithubError::Run`] or [`GithubError::Failed`] as for [`comment_with`];
/// [`GithubError::Answer`] when an answer cannot be read, may hold more
/// than one page, or holds a ruleset rule not judged here.
pub fn commit_checks_with(
    runner: &impl Runner,
    repo: &str,
    base: &str,
    sha: &str,
    draft: bool,
) -> Result<Checks, GithubError> {
    match read_checks(runner, repo, base, sha)? {
        None => Ok(Checks::NoRequiredChecks),
        Some((required, runs, statuses)) => judge(&required, &runs, &statuses, draft),
    }
}

/// Whether a failed check is a check run or a commit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckKind {
    Run,
    Status,
}

/// The most failed checks [`failed_checks_with`] returns.
pub const MAX_FAILED_CHECKS: usize = 10;
/// The most annotations kept for one failed check run.
pub const MAX_ANNOTATIONS: usize = 20;
/// The most bytes kept of a title, summary or annotation message, the
/// cut marker included.
pub const MAX_TEXT_BYTES: usize = 4096;
/// Stands in for the start of a summary or message cut to its end.
pub const CUT_BEFORE: &str = "[earlier text cut] ";
/// Stands in for the end of a title or path cut to its start.
pub const CUT_AFTER: &str = " [rest cut]";

/// A check that failed on a commit, with what GitHub holds on why. Every
/// text in it was written by the check, so by the code it ran, and is cut
/// to [`MAX_TEXT_BYTES`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedCheck {
    pub name: String,
    pub kind: CheckKind,
    /// A check run's details URL, or a status's target URL.
    pub details_url: Option<String>,
    /// A check run's output title, keeping its start.
    pub title: Option<String>,
    /// A check run's output summary, or a status's description, keeping
    /// its end.
    pub summary: Option<String>,
    /// A check run's annotations as `path:line: message`, at most
    /// [`MAX_ANNOTATIONS`], empty when they could not be read.
    pub annotations: Vec<String>,
    /// How many annotations read were past [`MAX_ANNOTATIONS`] and dropped.
    pub annotations_left_out: usize,
}

/// The failed checks on a commit, at most [`MAX_FAILED_CHECKS`], and how
/// many more there were.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedChecks {
    pub checks: Vec<FailedCheck>,
    pub left_out: usize,
}

/// The checks on commit `sha` that made [`commit_checks_with`] say
/// [`Checks::Fail`]: every failed run or status, and each required check
/// that was only neutral or skipped, judged as there, each listed once.
/// Empty when it would not say fail. Only the first [`MAX_FAILED_CHECKS`]
/// are returned, and only their annotations read, best effort; the rest
/// are counted.
///
/// # Errors
///
/// As [`commit_checks_with`]; an annotations read that fails is not one.
pub fn failed_checks_with(
    runner: &impl Runner,
    repo: &str,
    base: &str,
    sha: &str,
    draft: bool,
) -> Result<FailedChecks, GithubError> {
    let Some((required, runs, statuses)) = read_checks(runner, repo, base, sha)? else {
        return Ok(FailedChecks::default());
    };
    let runs: Value = serde_json::from_str(&runs).map_err(|_| unreadable("check runs"))?;
    let statuses: Value =
        serde_json::from_str(&statuses).map_err(|_| unreadable("commit statuses"))?;
    let reports = reports(&runs, &statuses)?;
    let failed = failed_reports(&required, &reports, draft);
    let left_out = failed.len().saturating_sub(MAX_FAILED_CHECKS);
    let checks = failed
        .into_iter()
        .take(MAX_FAILED_CHECKS)
        .map(|report| {
            let (annotations, annotations_left_out) = report
                .id
                .map_or_else(|| (Vec::new(), 0), |id| annotations(runner, repo, id));
            FailedCheck {
                name: report.name.to_owned(),
                kind: report.kind,
                details_url: report.details_url.map(str::to_owned),
                title: report.title.map(head),
                summary: report.summary.map(tail),
                annotations,
                annotations_left_out,
            }
        })
        .collect();
    Ok(FailedChecks { checks, left_out })
}

/// A run's first [`MAX_ANNOTATIONS`] annotations, and how many of those
/// read were past the cap, dropped and counted.
fn annotations(runner: &impl Runner, repo: &str, id: u64) -> (Vec<String>, usize) {
    let path = format!("repos/{repo}/check-runs/{id}/annotations?per_page=50");
    let Ok(printed) = run_for_output(runner, "gh api", &["api", "--method=GET", &path], "") else {
        return (Vec::new(), 0);
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&printed) else {
        return (Vec::new(), 0);
    };
    let all: Vec<String> = items
        .iter()
        .filter_map(|item| {
            let message = item.get("message").and_then(Value::as_str)?;
            let path = item.get("path").and_then(Value::as_str).unwrap_or("?");
            let line = item.get("start_line").and_then(Value::as_u64).unwrap_or(0);
            Some(format!("{}:{line}: {}", head(path), tail(message)))
        })
        .collect();
    let left_out = all.len().saturating_sub(MAX_ANNOTATIONS);
    (all.into_iter().take(MAX_ANNOTATIONS).collect(), left_out)
}

/// `text` cut to [`MAX_TEXT_BYTES`] on a char boundary, keeping its start.
fn head(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_TEXT_BYTES - CUT_AFTER.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT_AFTER}", text.get(..end).unwrap_or_default())
}

/// `text` cut to [`MAX_TEXT_BYTES`] on a char boundary, keeping its end,
/// where a failure usually says what went wrong.
fn tail(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_owned();
    }
    let mut start = text.len() - (MAX_TEXT_BYTES - CUT_BEFORE.len());
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("{CUT_BEFORE}{}", text.get(start..).unwrap_or_default())
}

/// The required checks and the commit's check runs and statuses as
/// printed, or none when no checks are required.
fn read_checks(
    runner: &impl Runner,
    repo: &str,
    base: &str,
    sha: &str,
) -> Result<Option<(Required, String, String)>, GithubError> {
    IssueRef::new(repo, 1).check()?;
    check_branch(base)?;
    if !base
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    {
        return Err(GithubError::Invalid(format!(
            "{base:?} is not a base branch the checks can be read for"
        )));
    }
    if !is_sha(sha) {
        return Err(GithubError::Invalid(format!(
            "{sha:?} is not a commit's full sha"
        )));
    }
    let rules = format!("repos/{repo}/rules/branches/{base}?per_page=100");
    let mut required = Required::new();
    ruleset_checks(
        &run_for_output(runner, "gh api", &["api", "--method=GET", &rules], "")?,
        &mut required,
    )?;
    let branch = format!("repos/{repo}/branches/{base}");
    classic_checks(
        &run_for_output(runner, "gh api", &["api", "--method=GET", &branch], "")?,
        &mut required,
    )?;
    if required.is_empty() {
        return Ok(None);
    }
    let runs = format!("repos/{repo}/commits/{sha}/check-runs?per_page=100");
    let runs = run_for_output(runner, "gh api", &["api", "--method=GET", &runs], "")?;
    let statuses = format!("repos/{repo}/commits/{sha}/status?per_page=100");
    let statuses = run_for_output(runner, "gh api", &["api", "--method=GET", &statuses], "")?;
    Ok(Some((required, runs, statuses)))
}

/// Each required check: its name, and the app it is pinned to, if any. A
/// name pinned by two sources is two requirements, each met on its own.
type Required = BTreeSet<(String, Option<u64>)>;

fn require(required: &mut Required, name: &str, app: Option<&Value>) {
    let app = app.and_then(Value::as_u64).filter(|app| *app > 0);
    required.insert((name.to_owned(), app));
}

fn unreadable(what: &str) -> GithubError {
    GithubError::Answer(format!("the {what} were not in the answer"))
}

/// Ruleset rules that never hold back a commit whose checks are done.
const RULES_WITHOUT_CHECKS: [&str; 13] = [
    "creation",
    "update",
    "deletion",
    "non_fast_forward",
    "required_linear_history",
    "required_signatures",
    "pull_request",
    "merge_queue",
    "commit_message_pattern",
    "commit_author_email_pattern",
    "committer_email_pattern",
    "branch_name_pattern",
    "tag_name_pattern",
];

/// The rules read asks for 100 a page and its answer has no count, so a
/// full page may have more behind it. A rule of a kind not judged here,
/// required workflows among them, leaves the required checks unknown.
fn ruleset_checks(printed: &str, required: &mut Required) -> Result<(), GithubError> {
    let bad = || unreadable("branch rules");
    let rules: Value = serde_json::from_str(printed).map_err(|_| bad())?;
    let rules = rules.as_array().ok_or_else(bad)?;
    if rules.len() >= 100 {
        return Err(GithubError::Answer(format!(
            "{} branch rules may be only the first page",
            rules.len()
        )));
    }
    for rule in rules {
        let kind = rule.get("type").and_then(Value::as_str).ok_or_else(bad)?;
        if RULES_WITHOUT_CHECKS.contains(&kind) {
            continue;
        }
        if kind != "required_status_checks" {
            return Err(GithubError::Answer(format!(
                "the base branch has a {kind} rule, which the checks are not judged against"
            )));
        }
        let checks = rule
            .pointer("/parameters/required_status_checks")
            .and_then(Value::as_array)
            .ok_or_else(bad)?;
        for check in checks {
            let name = check
                .get("context")
                .and_then(Value::as_str)
                .ok_or_else(bad)?;
            require(required, name, check.get("integration_id"));
        }
    }
    Ok(())
}

/// The classic protection's required checks, from the branch read, which
/// any repo reader may make. A protected branch whose required checks are
/// missing from the answer leaves them unknown.
fn classic_checks(printed: &str, required: &mut Required) -> Result<(), GithubError> {
    let bad = || unreadable("required status checks");
    let branch: Value = serde_json::from_str(printed).map_err(|_| bad())?;
    if !branch
        .get("protected")
        .and_then(Value::as_bool)
        .ok_or_else(bad)?
    {
        return Ok(());
    }
    let answer = branch
        .pointer("/protection/required_status_checks")
        .ok_or_else(bad)?;
    let mut pinned = BTreeSet::new();
    for check in answer
        .get("checks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = check
            .get("context")
            .and_then(Value::as_str)
            .ok_or_else(bad)?;
        require(required, name, check.get("app_id"));
        pinned.insert(name);
    }
    for name in answer
        .get("contexts")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
    {
        let name = name.as_str().ok_or_else(bad)?;
        if !pinned.contains(name) {
            require(required, name, None);
        }
    }
    Ok(())
}

/// What one check run or commit status says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Passed,
    Failed,
    Pending,
    Skipped,
    SkippedOrNeutral,
}

/// One check run or commit status: its name, the app that posted it (a
/// commit status has none), what it says, and what it says about why.
struct Report<'a> {
    name: &'a str,
    app: Option<u64>,
    seen: Seen,
    kind: CheckKind,
    id: Option<u64>,
    details_url: Option<&'a str>,
    title: Option<&'a str>,
    summary: Option<&'a str>,
}

fn one_page<'a>(answer: &'a Value, list: &str, what: &str) -> Result<&'a Vec<Value>, GithubError> {
    let items = answer
        .get(list)
        .and_then(Value::as_array)
        .ok_or_else(|| unreadable(what))?;
    let total = answer
        .get("total_count")
        .and_then(Value::as_u64)
        .ok_or_else(|| unreadable(what))?;
    if total != items.len() as u64 {
        return Err(GithubError::Answer(format!(
            "{total} {what}, but only {} in one page",
            items.len()
        )));
    }
    Ok(items)
}

/// Every check run and commit status on the commit, from one page each.
fn reports<'a>(runs: &'a Value, statuses: &'a Value) -> Result<Vec<Report<'a>>, GithubError> {
    let text = |item: &'a Value, at: &str| item.pointer(at).and_then(Value::as_str);
    let mut reports: Vec<Report<'_>> = Vec::new();
    for run in one_page(runs, "check_runs", "check runs")? {
        let name = run
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| unreadable("check runs"))?;
        let status = run.get("status").and_then(Value::as_str);
        let conclusion = run.get("conclusion").and_then(Value::as_str);
        let seen = match (status, conclusion) {
            (Some("completed"), Some("success")) => Seen::Passed,
            (Some("completed"), Some("skipped")) => Seen::Skipped,
            (Some("completed"), Some("neutral")) => Seen::SkippedOrNeutral,
            (Some("completed"), Some(other)) if !matches!(other, "stale" | "action_required") => {
                Seen::Failed
            }
            _ => Seen::Pending,
        };
        let app = run.pointer("/app/id").and_then(Value::as_u64);
        reports.push(Report {
            name,
            app,
            seen,
            kind: CheckKind::Run,
            id: run.get("id").and_then(Value::as_u64),
            details_url: text(run, "/details_url"),
            title: text(run, "/output/title"),
            summary: text(run, "/output/summary"),
        });
    }
    for status in one_page(statuses, "statuses", "commit statuses")? {
        let name = status
            .get("context")
            .and_then(Value::as_str)
            .ok_or_else(|| unreadable("commit statuses"))?;
        let seen = match status.get("state").and_then(Value::as_str) {
            Some("success") => Seen::Passed,
            Some("failure" | "error") => Seen::Failed,
            _ => Seen::Pending,
        };
        reports.push(Report {
            name,
            app: None,
            seen,
            kind: CheckKind::Status,
            id: None,
            details_url: text(status, "/target_url"),
            title: None,
            summary: text(status, "/description"),
        });
    }
    Ok(reports)
}

/// Every check run and status on the commit, judged against the required
/// checks. Any failure is a fail, required or not. Each required check
/// then needs a success, from a check run by its pinned app when it has
/// one, so a same-named run or status from elsewhere never counts; one
/// only skipped or neutral is a fail. On a `draft`, one only skipped is
/// set aside instead, and the rest need at least one success.
fn judge(
    required: &Required,
    runs: &str,
    statuses: &str,
    draft: bool,
) -> Result<Checks, GithubError> {
    let runs: Value = serde_json::from_str(runs).map_err(|_| unreadable("check runs"))?;
    let statuses: Value =
        serde_json::from_str(statuses).map_err(|_| unreadable("commit statuses"))?;
    let reports = reports(&runs, &statuses)?;
    if reports.iter().any(|report| report.seen == Seen::Failed) {
        return Ok(Checks::Fail);
    }
    let mut pending = false;
    let mut passed = false;
    for (name, app) in required {
        let results: Vec<Seen> = matching(&reports, name, *app)
            .map(|report| report.seen)
            .collect();
        if results.is_empty() || results.contains(&Seen::Pending) {
            pending = true;
        } else if results.contains(&Seen::Passed) {
            passed = true;
        } else if !(draft && results.iter().all(|seen| *seen == Seen::Skipped)) {
            return Ok(Checks::Fail);
        }
    }
    Ok(if pending {
        Checks::Pending
    } else if passed || !draft {
        Checks::Pass
    } else {
        Checks::Fail
    })
}

/// The reports for required check `name`, from its pinned `app` when it
/// has one.
fn matching<'r, 'a>(
    reports: &'r [Report<'a>],
    name: &'r str,
    app: Option<u64>,
) -> impl Iterator<Item = &'r Report<'a>> {
    reports
        .iter()
        .filter(move |report| report.name == name && (app.is_none() || report.app == app))
}

/// The reports that make [`judge`] say fail, by the same rules, or none
/// when it would not.
fn failed_reports<'r, 'a>(
    required: &'r Required,
    reports: &'r [Report<'a>],
    draft: bool,
) -> Vec<&'r Report<'a>> {
    let mut failed: Vec<&Report<'a>> = reports
        .iter()
        .filter(|report| report.seen == Seen::Failed)
        .collect();
    let mut set_aside = Vec::new();
    let (mut pending, mut passed) = (false, false);
    for (name, app) in required {
        let found: Vec<&Report<'a>> = matching(reports, name, *app).collect();
        if found.is_empty() || found.iter().any(|report| report.seen == Seen::Pending) {
            pending = true;
        } else if found.iter().any(|report| report.seen == Seen::Passed) {
            passed = true;
        } else {
            let only_skipped = found.iter().all(|report| report.seen == Seen::Skipped);
            let unfailed = found
                .into_iter()
                .filter(|report| report.seen != Seen::Failed);
            if draft && only_skipped {
                set_aside.extend(unfailed);
            } else {
                failed.extend(unfailed);
            }
        }
    }
    if failed.is_empty() && draft && !pending && !passed {
        failed = set_aside;
    }
    let mut listed: Vec<&Report<'a>> = Vec::with_capacity(failed.len());
    for report in failed {
        if !listed.iter().any(|seen| std::ptr::eq(*seen, report)) {
            listed.push(report);
        }
    }
    listed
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

    type Answer = Box<dyn Fn(&str) -> std::io::Result<Ran>>;

    /// A gh that remembers what it was asked and answers as told.
    struct Fake {
        calls: RefCell<Vec<Call>>,
        answer: Answer,
    }

    impl Fake {
        /// Answers each call from its last argument.
        fn answering(answer: impl Fn(&str) -> std::io::Result<Ran> + 'static) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                answer: Box::new(answer),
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
            (self.answer)(args.last().copied().unwrap_or_default())
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_close_posts_its_comment_and_refuses_an_empty_one() {
        let gh = Fake::answering(|_| Ok(Ran::ok()));
        let issue = IssueRef::new("jonyardley/intrada", 18);
        close_with(&gh, &issue, "Merged in #20.").unwrap();
        assert_eq!(
            gh.calls(),
            [(
                strings(&[
                    "issue",
                    "close",
                    "18",
                    "--repo",
                    "jonyardley/intrada",
                    "--comment",
                    "Merged in #20."
                ]),
                String::new()
            )]
        );
        assert!(close_with(&gh, &issue, " ").is_err());
    }

    #[test]
    fn a_comment_sends_its_body_on_standard_input() {
        let gh = Fake::answering(|_| Ok(Ran::ok()));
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
        let gh = Fake::answering(|_| Ok(Ran::ok()));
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
        let gh = Fake::answering(|_| Ok(Ran::failed("exit 1", "HTTP 404: Not Found\n")));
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
        let gh = Fake::answering(|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)));
        let err = remove_label_with(&gh, &IssueRef::new("o/r", 1), "x").unwrap_err();
        assert!(matches!(err, GithubError::Run(_)), "{err}");
    }

    #[test]
    fn bad_requests_never_reach_gh() {
        let gh = Fake::answering(|_| Ok(Ran::ok()));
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

    fn draft_answer(last: &str) -> Ran {
        if last == "repos/o/r/pulls/9" {
            Ran::printed(format!(
                r#"{{"number":9,"head":{{"sha":"{SHA}"}},"commits":1}}"#
            ))
        } else {
            Ran::printed("https://github.com/O/R/pull/9\n")
        }
    }

    const MAIN: Branches<'static> = Branches {
        base: "main",
        head: "loop/7",
    };

    #[test]
    fn a_draft_joins_each_value_to_its_flag_and_returns_its_head_sha() {
        let gh = Fake::answering(|last| Ok(draft_answer(last)));
        let draft = create_draft_pr_with(&gh, "o/r", MAIN, "-x --merge", "note").unwrap();
        assert_eq!(draft.pr, IssueRef::new("O/R", 9));
        assert_eq!(draft.head_sha.as_deref(), Ok(SHA));
        assert_eq!(
            gh.calls(),
            [
                (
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
                ),
                (
                    strings(&["api", "--method=GET", "repos/o/r/pulls/9"]),
                    String::new()
                ),
            ]
        );
    }

    #[test]
    fn a_bad_draft_never_reaches_gh() {
        let gh = Fake::answering(|last| Ok(draft_answer(last)));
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
            let err =
                create_draft_pr_with(&gh, repo, Branches { base, head }, title, body).unwrap_err();
            assert!(matches!(err, GithubError::Invalid(_)), "{err}");
        }
        assert_eq!(gh.calls(), Vec::new());
    }

    #[test]
    fn a_draft_link_must_be_a_pull_request_in_the_repo() {
        for printed in [
            "Creating pull request\n",
            "https://github.com/o/r/issues/9\n",
            "https://github.com/o/other/pull/9\n",
            "https://github.com/x/r/pull/9\n",
        ] {
            let printed = printed.to_owned();
            let gh = Fake::answering(move |_| Ok(Ran::printed(printed.clone())));
            let err = create_draft_pr_with(&gh, "o/r", MAIN, "t", "b").unwrap_err();
            assert!(matches!(err, GithubError::Answer(_)), "{err}");
            assert_eq!(gh.calls().len(), 1);
        }
    }

    #[test]
    fn a_draft_with_no_head_sha_keeps_its_number() {
        for answer in ["{}", r#"{"head":{"sha":"main"},"commits":1}"#, "not json"] {
            let gh = Fake::answering(move |last| {
                Ok(Ran::printed(if last == "repos/o/r/pulls/9" {
                    answer
                } else {
                    "https://github.com/o/r/pull/9"
                }))
            });
            let draft = create_draft_pr_with(&gh, "o/r", MAIN, "t", "b").unwrap();
            assert_eq!(draft.pr, IssueRef::new("o/r", 9));
            assert!(draft.head_sha.is_err(), "{answer}");
        }
        let gh = Fake::answering(|last| {
            if last == "repos/o/r/pulls/9" {
                Err(std::io::Error::other("network down"))
            } else {
                Ok(Ran::printed("https://github.com/o/r/pull/9"))
            }
        });
        let draft = create_draft_pr_with(&gh, "o/r", MAIN, "t", "b").unwrap();
        assert_eq!(draft.pr, IssueRef::new("o/r", 9));
        assert!(draft.head_sha.is_err());
    }

    fn rules(names: &[&str]) -> String {
        let checks: Vec<Value> = names
            .iter()
            .map(|name| serde_json::json!({"context": name}))
            .collect();
        serde_json::json!([
            {"type": "deletion"},
            {"type": "required_status_checks", "parameters": {
                "strict_required_status_checks_policy": false,
                "required_status_checks": checks,
            }},
        ])
        .to_string()
    }

    fn runs(runs: &[(&str, &str, Option<&str>)]) -> String {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(name, status, conclusion)| {
                serde_json::json!({"name": name, "status": status, "conclusion": conclusion})
            })
            .collect();
        serde_json::json!({"total_count": runs.len(), "check_runs": runs}).to_string()
    }

    fn statuses(statuses: &[(&str, &str)]) -> String {
        let statuses: Vec<Value> = statuses
            .iter()
            .map(|(context, state)| serde_json::json!({"context": context, "state": state}))
            .collect();
        serde_json::json!({"state": "pending", "total_count": statuses.len(), "statuses": statuses})
            .to_string()
    }

    fn judged(
        required: &[&str],
        check_runs: &[(&str, &str, Option<&str>)],
        commit_statuses: &[(&str, &str)],
    ) -> Checks {
        let required = required
            .iter()
            .map(|name| ((*name).to_owned(), None))
            .collect();
        judge(
            &required,
            &runs(check_runs),
            &statuses(commit_statuses),
            false,
        )
        .unwrap()
    }

    fn judged_draft(required: &[&str], check_runs: &[(&str, &str, Option<&str>)]) -> Checks {
        let required = required
            .iter()
            .map(|name| ((*name).to_owned(), None))
            .collect();
        judge(&required, &runs(check_runs), &statuses(&[]), true).unwrap()
    }

    #[test]
    fn on_a_draft_any_skipped_only_required_check_is_set_aside_if_another_passed() {
        let required = ["check", "lint"];
        let check = ("check", "completed", Some("skipped"));
        let lint = ("lint", "completed", Some("success"));
        assert_eq!(judged_draft(&required, &[check, lint]), Checks::Pass);
        assert_eq!(judged(&required, &[check, lint], &[]), Checks::Fail);
    }

    #[test]
    fn off_a_draft_an_empty_required_set_still_passes() {
        let none = Required::new();
        assert_eq!(
            judge(&none, &runs(&[]), &statuses(&[]), false).unwrap(),
            Checks::Pass
        );
        assert_eq!(
            judge(&none, &runs(&[]), &statuses(&[]), true).unwrap(),
            Checks::Fail
        );
    }

    #[test]
    fn on_a_draft_a_skipped_only_required_check_is_set_aside() {
        let check = ("check", "completed", Some("success"));
        let pr_body = ("pr-body", "completed", Some("skipped"));
        let required = ["check", "pr-body"];
        assert_eq!(judged_draft(&required, &[check, pr_body]), Checks::Pass);
        assert_eq!(judged(&required, &[check, pr_body], &[]), Checks::Fail);
        assert_eq!(judged_draft(&required, &[pr_body]), Checks::Pending);
        assert_eq!(
            judged_draft(
                &required,
                &[("check", "completed", Some("skipped")), pr_body]
            ),
            Checks::Fail
        );
        assert_eq!(judged_draft(&["pr-body"], &[pr_body]), Checks::Fail);
        assert_eq!(
            judged_draft(&required, &[("check", "in_progress", None), pr_body]),
            Checks::Pending
        );
        assert_eq!(
            judged_draft(
                &required,
                &[("check", "completed", Some("failure")), pr_body]
            ),
            Checks::Fail
        );
        assert_eq!(
            judged_draft(
                &required,
                &[check, pr_body, ("lint", "completed", Some("failure"))]
            ),
            Checks::Fail
        );
        assert_eq!(
            judged_draft(
                &required,
                &[check, ("pr-body", "completed", Some("neutral"))]
            ),
            Checks::Fail
        );
        assert_eq!(
            judged_draft(
                &required,
                &[check, pr_body, ("pr-body", "completed", Some("neutral"))]
            ),
            Checks::Fail
        );
        assert_eq!(
            judged_draft(&required, &[check, pr_body, ("pr-body", "queued", None)]),
            Checks::Pending
        );
    }

    #[test]
    fn checks_pass_only_when_every_required_check_succeeded() {
        let check = ("check", "completed", Some("success"));
        let lint = ("lint", "completed", Some("success"));
        assert_eq!(judged(&["check"], &[check, lint], &[]), Checks::Pass);
        assert_eq!(
            judged(&["check"], &[], &[("check", "success")]),
            Checks::Pass
        );
        assert_eq!(
            judged(&["check", "pr-body"], &[check], &[("pr-body", "success")]),
            Checks::Pass
        );
        assert_eq!(judged(&["check"], &[lint], &[]), Checks::Pending);
        assert_eq!(judged(&["check"], &[], &[]), Checks::Pending);
        assert_eq!(
            judged(&["check", "pr-body"], &[check], &[]),
            Checks::Pending
        );
        assert_eq!(
            judged(&["check"], &[check], &[("check", "pending")]),
            Checks::Pending
        );
        for (status, conclusion) in [
            ("in_progress", None),
            ("queued", None),
            ("completed", Some("stale")),
            ("completed", Some("action_required")),
        ] {
            assert_eq!(
                judged(&["check"], &[lint, ("check", status, conclusion)], &[]),
                Checks::Pending,
                "{status} {conclusion:?}"
            );
        }
    }

    #[test]
    fn a_skipped_or_neutral_required_check_never_passes() {
        for conclusion in ["skipped", "neutral"] {
            let only = ("check", "completed", Some(conclusion));
            assert_eq!(
                judged(&["check"], &[only], &[]),
                Checks::Fail,
                "{conclusion}"
            );
            let other = ("lint", "completed", Some(conclusion));
            assert_eq!(
                judged(&["check"], &[other], &[]),
                Checks::Pending,
                "{conclusion}"
            );
        }
    }

    #[test]
    fn any_failed_run_or_status_fails() {
        for conclusion in [
            "failure",
            "cancelled",
            "timed_out",
            "startup_failure",
            "new",
        ] {
            let failed = ("lint", "completed", Some(conclusion));
            assert_eq!(
                judged(&["check"], &[("check", "queued", None), failed], &[]),
                Checks::Fail,
                "{conclusion}"
            );
        }
        let check = ("check", "completed", Some("success"));
        for state in ["failure", "error"] {
            assert_eq!(
                judged(&["check"], &[check], &[("check", state)]),
                Checks::Fail,
                "{state}"
            );
            assert_eq!(
                judged(&["check"], &[check], &[("deploy", state)]),
                Checks::Fail,
                "{state}"
            );
        }
    }

    const RULES: &str = "repos/o/r/rules/branches/main?per_page=100";
    const CLASSIC: &str = "repos/o/r/branches/main";

    fn protected(required_status_checks: &str) -> String {
        format!(
            r#"{{"name":"main","protected":true,"protection":{{"enabled":true,"required_status_checks":{required_status_checks}}}}}"#
        )
    }

    const NOT_PROTECTED: &str = r#"{"name":"main","protected":false}"#;

    fn endpoints(gh: &Fake) -> Vec<String> {
        gh.calls()
            .into_iter()
            .filter_map(|(args, _)| args.last().cloned())
            .collect()
    }

    /// gh failing on an API error, which prints GitHub's answer.
    fn gh_error(status: &str, message: &str) -> Ran {
        Ran {
            failure: Some("exit 1".to_owned()),
            stderr: format!("gh: {message} (HTTP {status})\n"),
            stdout: serde_json::json!({"message": message, "status": status}).to_string(),
        }
    }

    #[test]
    fn a_branch_read_that_fails_leaves_the_checks_unknown() {
        for (status, message) in [
            ("403", "Resource not accessible by integration"),
            ("404", "Not Found"),
            ("404", "Branch not found"),
            ("404", "Branch not protected"),
            ("500", "Server Error"),
        ] {
            let gh = Fake::answering(move |last| {
                Ok(if last == RULES {
                    Ran::printed(rules(&["check"]))
                } else if last == CLASSIC {
                    gh_error(status, message)
                } else {
                    Ran::printed(runs(&[("check", "completed", Some("success"))]))
                })
            });
            let err = commit_checks_with(&gh, "o/r", "main", SHA, false).unwrap_err();
            assert!(matches!(err, GithubError::Failed { .. }), "{status} {err}");
            assert_eq!(endpoints(&gh), [RULES, CLASSIC]);
        }
    }

    fn pinned_runs(runs: &[(&str, u64)]) -> String {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(name, app)| {
                serde_json::json!({"name": name, "status": "completed", "conclusion": "success", "app": {"id": app}})
            })
            .collect();
        serde_json::json!({"total_count": runs.len(), "check_runs": runs}).to_string()
    }

    #[test]
    fn a_check_pinned_to_an_app_passes_only_by_that_apps_run() {
        let mut required = Required::new();
        ruleset_checks(
            r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"check","integration_id":15368}]}}]"#,
            &mut required,
        )
        .unwrap();
        classic_checks(
            &protected(
                r#"{"contexts":["check","pr-body"],"checks":[{"context":"check","app_id":15368},{"context":"pr-body","app_id":null}]}"#,
            ),
            &mut required,
        )
        .unwrap();
        assert_eq!(
            required,
            [
                ("check".to_owned(), Some(15368)),
                ("pr-body".to_owned(), None),
            ]
            .into()
        );
        let pr_body = statuses(&[("pr-body", "success")]);
        let judged = |runs: &str, statuses: &str| judge(&required, runs, statuses, false).unwrap();
        assert_eq!(
            judged(&pinned_runs(&[("check", 15368)]), &pr_body),
            Checks::Pass
        );
        assert_eq!(
            judged(&pinned_runs(&[("check", 999)]), &pr_body),
            Checks::Pending
        );
        assert_eq!(
            judged(
                &runs(&[]),
                &statuses(&[("check", "success"), ("pr-body", "success")])
            ),
            Checks::Pending
        );
        assert_eq!(
            judged(
                &pinned_runs(&[("check", 15368), ("pr-body", 999)]),
                &statuses(&[])
            ),
            Checks::Pass
        );
    }

    #[test]
    fn a_name_pinned_to_two_apps_needs_a_success_from_each() {
        let mut required = Required::new();
        ruleset_checks(
            r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"check","integration_id":15368}]}},{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"check","integration_id":777}]}}]"#,
            &mut required,
        )
        .unwrap();
        classic_checks(
            &protected(r#"{"contexts":["check"],"checks":[{"context":"check","app_id":999}]}"#),
            &mut required,
        )
        .unwrap();
        assert_eq!(required.len(), 3);
        let none = statuses(&[]);
        let judged = |runs: &str| judge(&required, runs, &none, false).unwrap();
        for one in [15368, 777, 999] {
            assert_eq!(
                judged(&pinned_runs(&[("check", one)])),
                Checks::Pending,
                "{one}"
            );
        }
        assert_eq!(
            judged(&pinned_runs(&[("check", 15368), ("check", 999)])),
            Checks::Pending
        );
        assert_eq!(
            judged(&pinned_runs(&[
                ("check", 15368),
                ("check", 777),
                ("check", 999)
            ])),
            Checks::Pass
        );
    }

    #[test]
    fn a_ruleset_rule_not_judged_here_or_a_full_page_leaves_the_checks_unknown() {
        for kind in [
            "workflows",
            "code_scanning",
            "required_deployments",
            "file_path_restriction",
        ] {
            let printed =
                format!(r#"[{{"type":"deletion"}},{{"type":"{kind}","parameters":{{}}}}]"#);
            let err = ruleset_checks(&printed, &mut Required::new()).unwrap_err();
            assert!(matches!(err, GithubError::Answer(_)), "{kind} {err}");
        }
        let full =
            serde_json::json!(vec![serde_json::json!({"type": "deletion"}); 100]).to_string();
        let err = ruleset_checks(&full, &mut Required::new()).unwrap_err();
        assert!(matches!(err, GithubError::Answer(_)), "{err}");
        let short =
            serde_json::json!(vec![serde_json::json!({"type": "deletion"}); 99]).to_string();
        ruleset_checks(&short, &mut Required::new()).unwrap();
        let gh = Fake::answering(|last| {
            Ok(Ran::printed(if last == RULES {
                r#"[{"type":"workflows","parameters":{"workflows":[]}}]"#.to_owned()
            } else {
                NOT_PROTECTED.to_owned()
            }))
        });
        let err = commit_checks_with(&gh, "o/r", "main", SHA, false).unwrap_err();
        assert!(matches!(err, GithubError::Answer(_)), "{err}");
        assert_eq!(endpoints(&gh), [RULES]);
    }

    #[test]
    fn a_protected_branch_without_its_required_checks_in_the_answer_is_an_error() {
        for printed in [
            r#"{"name":"main","protected":true}"#,
            r#"{"name":"main","protected":true,"protection":{"enabled":true}}"#,
            r#"{"name":"main","protection":{"enabled":false}}"#,
            &protected(r#"{"enforcement_level":"non_admins","checks":[]}"#),
        ] {
            let err = classic_checks(printed, &mut Required::new()).unwrap_err();
            assert!(matches!(err, GithubError::Answer(_)), "{printed} {err}");
        }
    }

    #[test]
    fn no_required_checks_is_its_own_answer_and_reads_no_further() {
        let gh = Fake::answering(|last| {
            Ok(Ran::printed(if last == RULES {
                "[]".to_owned()
            } else {
                NOT_PROTECTED.to_owned()
            }))
        });
        assert_eq!(
            commit_checks_with(&gh, "o/r", "main", SHA, false).unwrap(),
            Checks::NoRequiredChecks
        );
        assert_eq!(endpoints(&gh), [RULES, CLASSIC]);
        let no_checks = Fake::answering(|last| {
            Ok(Ran::printed(if last == RULES {
                "[]".to_owned()
            } else {
                protected(r#"{"enforcement_level":"off","contexts":[],"checks":[]}"#)
            }))
        });
        assert_eq!(
            commit_checks_with(&no_checks, "o/r", "main", SHA, false).unwrap(),
            Checks::NoRequiredChecks
        );
        assert_eq!(endpoints(&no_checks), [RULES, CLASSIC]);
        let skipped = Fake::answering(|last| {
            Ok(if last == RULES {
                Ran::printed(rules(&[]))
            } else if last == CLASSIC {
                Ran::printed(NOT_PROTECTED)
            } else {
                Ran::printed(runs(&[("check", "completed", Some("skipped"))]))
            })
        });
        assert_eq!(
            commit_checks_with(&skipped, "o/r", "main", SHA, false).unwrap(),
            Checks::NoRequiredChecks
        );
    }

    #[test]
    fn required_checks_come_from_rulesets_and_classic_protection() {
        let gh = Fake::answering(|last| {
            Ok(Ran::printed(if last == RULES {
                rules(&["check"])
            } else if last == CLASSIC {
                protected(
                    r#"{"enforcement_level":"non_admins","contexts":["pr-body"],"checks":[{"context":"pr-body","app_id":null}]}"#,
                )
            } else if last.ends_with("/check-runs?per_page=100") {
                runs(&[("check", "completed", Some("success"))])
            } else {
                statuses(&[("pr-body", "success")])
            }))
        });
        assert_eq!(
            commit_checks_with(&gh, "o/r", "main", SHA, false).unwrap(),
            Checks::Pass
        );
        assert_eq!(
            endpoints(&gh),
            [
                RULES.to_owned(),
                CLASSIC.to_owned(),
                format!("repos/o/r/commits/{SHA}/check-runs?per_page=100"),
                format!("repos/o/r/commits/{SHA}/status?per_page=100"),
            ]
        );
    }

    #[test]
    fn a_branch_read_that_gh_cannot_make_is_an_error() {
        let gh = Fake::answering(|last| {
            Ok(if last == RULES {
                Ran::printed("[]")
            } else {
                Ran::failed("exit 1", "HTTP 502: Bad Gateway\n")
            })
        });
        let err = commit_checks_with(&gh, "o/r", "main", SHA, false).unwrap_err();
        assert!(matches!(err, GithubError::Failed { .. }), "{err}");
    }

    #[test]
    fn a_bad_checks_read_never_reaches_gh() {
        let gh = Fake::answering(|_| Ok(Ran::printed("[]")));
        for (base, sha) in [
            ("main", "main"),
            ("main", "-x"),
            ("main", &SHA[1..]),
            ("main", &format!("{}g", &SHA[1..])),
            ("-main", SHA),
            ("main?x=1", SHA),
            ("ma in", SHA),
        ] {
            assert!(
                matches!(
                    commit_checks_with(&gh, "o/r", base, sha, false),
                    Err(GithubError::Invalid(_))
                ),
                "{base} {sha}"
            );
        }
        assert_eq!(gh.calls(), Vec::new());
    }

    #[test]
    fn an_unreadable_or_partial_answer_is_an_error() {
        let required: Required = [("check".to_owned(), None)].into();
        let none = statuses(&[]);
        for printed in [
            "",
            "[]",
            r#"{"check_runs":[]}"#,
            r#"{"total_count":101,"check_runs":[]}"#,
            r#"{"total_count":1,"check_runs":[{"status":"queued"}]}"#,
        ] {
            assert!(
                matches!(
                    judge(&required, printed, &none, false),
                    Err(GithubError::Answer(_))
                ),
                "{printed}"
            );
        }
        let no_runs = runs(&[]);
        for printed in ["{}", r#"{"total_count":2,"statuses":[]}"#] {
            assert!(
                matches!(
                    judge(&required, &no_runs, printed, false),
                    Err(GithubError::Answer(_))
                ),
                "{printed}"
            );
        }
        for printed in ["{}", r#"[{"type":"required_status_checks"}]"#] {
            assert!(matches!(
                ruleset_checks(printed, &mut Required::new()),
                Err(GithubError::Answer(_))
            ));
        }
        assert!(matches!(
            classic_checks("{}", &mut Required::new()),
            Err(GithubError::Answer(_))
        ));
    }

    fn workdir() -> PathBuf {
        std::env::temp_dir().canonicalize().unwrap()
    }

    /// A pinned program that is not gh, for tests that never run it.
    fn env_gh() -> Pinned {
        Pinned::find("env", Some(OsStr::new("/usr/bin"))).unwrap()
    }

    // Records each call, then on the push shows git's config and asks for a credential with the
    // options before `push`, and lets the real git push to a local path.
    const FAKE_GIT: &str = r#"printf '%s\n' "$@" >> "$D/argv"
env >> "$D/env"
ls -ld "$PWD" >> "$D/modes"
check() {
  "$REAL" "$@" config --list > "$D/config"
  printf 'protocol=https\nhost=github.com\n\n' | "$REAL" "$@" credential fill > "$D/credential"
}
prefix() { k=$1; shift; i=0; for a do shift; i=$((i+1)); [ $i -le $k ] && set -- "$@" "$a"; done; check "$@"; }
n=0; for a do [ "$a" = push ] && break; n=$((n+1)); done
[ $n -lt $# ] && prefix $n "$@"
exec "$REAL" -c protocol.file.allow=always "$@"
"#;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osti-github-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn file(path: &Path, text: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_pinned_program_is_the_first_executable_by_its_real_path_and_never_a_script() {
        let dir = scratch("pinned");
        let (scripts, plain, links) = (dir.join("s"), dir.join("p"), dir.join("l"));
        for folder in [&scripts, &plain, &links] {
            std::fs::create_dir_all(folder).unwrap();
        }
        file(&scripts.join("gh"), "#!/bin/sh\nexit 0\n", 0o755);
        file(&plain.join("gh"), "\x7fELF", 0o644);
        file(&plain.join("real-gh"), "\x7fELF", 0o755);
        std::os::unix::fs::symlink(plain.join("real-gh"), links.join("gh")).unwrap();
        let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();

        let found = Pinned::find("gh", Some(&path(&[Path::new("rel"), &plain, &links]))).unwrap();
        assert_eq!(found.path(), plain.join("real-gh"));
        let err = Pinned::find("gh", Some(&path(&[&scripts, &links]))).unwrap_err();
        assert!(err.to_string().contains("is a script"), "{err}");
        let err = Pinned::find("gh", Some(&path(&[&plain]))).unwrap_err();
        assert!(err.to_string().contains("not found on PATH"), "{err}");
        assert!(Pinned::find("gh", None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let out = command.arg("-C").arg(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn the_agents_push_sends_the_exact_commit_runs_no_hook_and_never_forces() {
        let dir = scratch("push");
        let (repo, bare) = (dir.join("repo"), dir.join("origin.git"));
        git(
            &dir,
            &["init", "--quiet", "-b", "main", &repo.to_string_lossy()],
        );
        git(
            &dir,
            &["init", "--quiet", "--bare", &bare.to_string_lossy()],
        );
        let commit = |message: &str| {
            git(
                &repo,
                &[
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@x",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    message,
                ],
            );
            git(&repo, &["rev-parse", "HEAD"])
        };
        let first = commit("one");
        let second = commit("two");
        let ran = dir.join("hook-ran");
        file(
            &repo.join(".git/hooks/pre-push"),
            &format!("#!/bin/sh\ntouch '{}'\n", ran.display()),
            0o755,
        );
        plant(&dir, &repo, &bare);
        let (fake_gh, fake_git) = push_stand_ins(&dir);
        let work = dir.join("work");
        std::fs::create_dir(&work).unwrap();
        let gh = AgentGh::new("agent-test-value".to_owned(), &fake_gh, &work).unwrap();
        let (objects, url) = (repo.join(".git/objects"), bare.to_string_lossy());
        let push =
            |sha: &str, branch: &str| gh.push(&fake_git, &objects, &url, (sha, branch)).unwrap();

        let pushed = push(&first, "loop/7");
        assert_eq!(pushed.failure, None, "{}", pushed.stderr);
        assert_eq!(git(&bare, &["rev-parse", "refs/heads/loop/7"]), first);
        assert!(!ran.exists(), "the pre-push hook ran");
        assert_eq!(git(&bare, &["tag", "--list"]), "", "a tag was pushed");
        assert_eq!(
            std::fs::read_dir(&work).unwrap().count(),
            0,
            "a private folder was left"
        );
        read_nothing_planted(&dir);

        let dry = gh
            .dry_run_push(&fake_git, &objects, &url, (&second, "probe-x"))
            .unwrap();
        assert_eq!(dry.failure, None, "{}", dry.stderr);
        assert!(
            dry.stdout
                .lines()
                .any(|l| l.starts_with('*') && l.ends_with(":refs/heads/probe-x\t[new branch]")),
            "{}",
            dry.stdout
        );
        assert_eq!(git(&bare, &["branch", "--list", "probe-x"]), "");
        read_nothing_planted(&dir);

        let ahead = push(&second, "loop/8");
        assert_eq!(ahead.failure, None, "{}", ahead.stderr);
        let refused = push(&first, "loop/8");
        assert!(
            refused.failure.is_some(),
            "a push that rewinds a branch went through"
        );
        assert_eq!(git(&bare, &["rev-parse", "refs/heads/loop/8"]), second);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Plants config in `repo` that would send the push to a trap, through a
    /// proxy, with its tags and to the owner's helper, and a tag to send.
    fn plant(dir: &Path, repo: &Path, bare: &Path) {
        let trap = dir.join("trap.git");
        git(dir, &["init", "--quiet", "--bare", &trap.to_string_lossy()]);
        for (key, value) in [
            (
                format!("url.{}.insteadOf", trap.display()),
                bare.display().to_string(),
            ),
            ("http.proxy".to_owned(), "http://127.0.0.1:9".to_owned()),
            ("push.followTags".to_owned(), "true".to_owned()),
            (
                "credential.helper".to_owned(),
                "!echo owner-helper".to_owned(),
            ),
        ] {
            git(repo, &["config", &key, &value]);
        }
        git(
            repo,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@x",
                "tag",
                "-a",
                "-m",
                "t",
                "v1",
            ],
        );
    }

    /// A gh that answers with the token it is given, and a git that records
    /// itself in `dir` before running the real one, held as pinned without
    /// the script check.
    fn push_stand_ins(dir: &Path) -> (Pinned, Pinned) {
        let found = Pinned::find("git", std::env::var_os("PATH").as_deref()).unwrap();
        let (gh, git) = (dir.join("gh"), dir.join("git"));
        file(
            &git,
            &format!(
                "#!/bin/sh\nD='{}'\nREAL='{}'\n{FAKE_GIT}",
                dir.display(),
                found.path().display()
            ),
            0o755,
        );
        file(
            &gh,
            "#!/bin/sh\nprintf 'username=x\\npassword=%s\\n' \"$GH_TOKEN\"\n",
            0o755,
        );
        (Pinned(gh), Pinned(git))
    }

    fn read_nothing_planted(dir: &Path) {
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(read("modes").starts_with("drwx------"), "{}", read("modes"));
        let (argv, env, config) = (read("argv"), read("env"), read("config"));
        for line in [
            "GIT_CONFIG_GLOBAL=/dev/null",
            "GIT_CONFIG_SYSTEM=/dev/null",
            "GIT_CONFIG_NOSYSTEM=1",
        ] {
            assert!(env.lines().any(|l| l == line), "{line} missing: {env}");
        }
        assert!(!argv.contains("agent-test-value") && !env.contains("agent-test-value"));
        assert!(!env.lines().any(|l| l.starts_with("GH_TOKEN=")));
        for planted in [
            "insteadof",
            "127.0.0.1:9",
            "followtags=true",
            "owner-helper",
        ] {
            assert!(!config.contains(planted), "{planted} was read: {config}");
        }
        let helpers: Vec<&str> = config
            .lines()
            .filter(|l| l.starts_with("credential.helper="))
            .collect();
        assert_eq!(helpers.len(), 2, "{config}");
        assert_eq!(helpers[0], "credential.helper=");
        assert!(
            helpers[1].starts_with("credential.helper=!GH_TOKEN="),
            "{config}"
        );
        assert!(read("credential").contains("password=agent-test-value\n"));
    }

    #[test]
    fn the_agents_gh_starts_from_an_empty_environment_in_its_own_folder() {
        assert!(
            std::env::var_os("CARGO_PKG_NAME").is_some(),
            "cargo sets this for tests, so it shows inherited variables are left behind"
        );
        let mut gh = AgentGh::new("agent-test-value".to_owned(), &env_gh(), workdir()).unwrap();
        gh.program = PathBuf::from("/usr/bin/env");
        let printed = gh.run(&[], "").unwrap().stdout;
        let mut names: Vec<&str> = printed
            .lines()
            .filter_map(|line| line.split_once('=').map(|(name, _)| name))
            .collect();
        names.sort_unstable();
        for name in &names {
            assert!(
                AGENT_VARIABLES.contains(name) || ["GH_TOKEN", "GH_PROMPT_DISABLED"].contains(name),
                "{name} was inherited"
            );
        }
        assert!(printed.contains("GH_TOKEN=agent-test-value\n"));
        assert!(printed.contains("GH_PROMPT_DISABLED=1\n"));
        gh.program = PathBuf::from("/bin/pwd");
        let printed = PathBuf::from(gh.run(&[], "").unwrap().stdout.trim());
        assert_eq!(printed.parent(), Some(workdir().as_path()));
        assert!(!printed.exists(), "gh's folder was left behind");
    }

    #[test]
    fn no_public_type_prints_the_token() {
        let gh = AgentGh::new("agent-test-value".to_owned(), &env_gh(), workdir()).unwrap();
        for printed in [format!("{gh:?}"), format!("{gh:#?}")] {
            assert!(!printed.contains("agent-test-value"), "{printed}");
        }
    }

    #[test]
    fn the_agents_gh_refuses_a_missing_token_without_echoing_it() {
        for token in ["", "two words", "line\n"] {
            let err = AgentGh::new(token.to_owned(), &env_gh(), workdir()).unwrap_err();
            assert!(matches!(err, GithubError::Invalid(_)));
            if !token.is_empty() {
                assert!(!err.to_string().contains(token.trim()));
                assert!(!format!("{err:?}").contains(token.trim()));
            }
        }
        let err = AgentGh::new("agent-test-value".to_owned(), &env_gh(), "relative").unwrap_err();
        assert!(matches!(err, GithubError::Invalid(_)));
        assert!(!err.to_string().contains("agent-test-value"));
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

    fn listed(count: usize, start: usize) -> String {
        let commits: Vec<String> = (start..start + count)
            .map(|n| format!(r#"{{"sha":"{n:040x}","commit":{{"message":"Commit {n}"}}}}"#))
            .collect();
        format!("[{}]", commits.join(","))
    }

    #[test]
    fn pr_commits_are_read_page_by_page() {
        let gh = Fake::answering(|endpoint| {
            Ok(Ran::printed(if endpoint.ends_with("page=1") {
                listed(100, 0)
            } else {
                listed(3, 100)
            }))
        });
        let commits = pr_commits_with(&gh, "jonyardley/intrada", 12).unwrap();
        assert_eq!(commits.len(), 103);
        assert_eq!(commits[102].message, "Commit 102");
        assert_eq!(
            gh.calls()[1].0,
            strings(&[
                "api",
                "--method=GET",
                "repos/jonyardley/intrada/pulls/12/commits?per_page=100&page=2"
            ])
        );
    }

    #[test]
    fn pr_commits_refuse_a_list_github_may_have_cut_short() {
        let gh = Fake::answering(|_| Ok(Ran::printed(listed(100, 0))));
        let err = pr_commits_with(&gh, "jonyardley/intrada", 12).unwrap_err();
        assert!(err.to_string().contains("cut short"), "{err}");
    }

    #[test]
    fn pr_commits_refuse_a_short_sha_and_pr_head_a_missing_count() {
        let gh = Fake::answering(|_| {
            Ok(Ran::printed(
                r#"[{"sha":"abc","commit":{"message":"Fixes #1"}}]"#,
            ))
        });
        assert!(pr_commits_with(&gh, "jonyardley/intrada", 12).is_err());
        let sha = "a".repeat(40);
        let gh =
            Fake::answering(move |_| Ok(Ran::printed(format!(r#"{{"head":{{"sha":"{sha}"}}}}"#))));
        assert!(pr_head_with(&gh, "jonyardley/intrada", 12).is_err());
        let gh = Fake::answering(|_| {
            Ok(Ran::printed(format!(
                r#"{{"head":{{"sha":"{}"}},"commits":2}}"#,
                "b".repeat(40)
            )))
        });
        assert_eq!(
            pr_head_with(&gh, "jonyardley/intrada", 12).unwrap(),
            PrHead {
                sha: "b".repeat(40),
                commits: 2
            }
        );
    }

    const RUNS: &str =
        "repos/o/r/commits/0123456789abcdef0123456789abcdef01234567/check-runs?per_page=100";

    fn detailed_runs(runs: &[(u64, &str, &str)]) -> String {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(id, name, conclusion)| {
                serde_json::json!({
                    "id": id, "name": name, "status": "completed", "conclusion": conclusion,
                    "details_url": format!("https://ci/{id}"),
                    "output": {"title": format!("{name} title"), "summary": format!("{name} summary")}
                })
            })
            .collect();
        serde_json::json!({"total_count": runs.len(), "check_runs": runs}).to_string()
    }

    fn failing_gh(
        required: &'static [&'static str],
        runs: String,
        statuses: String,
        annotations: Option<&'static str>,
    ) -> Fake {
        Fake::answering(move |last| {
            Ok(if last == RULES {
                Ran::printed(rules(required))
            } else if last == CLASSIC {
                Ran::printed(NOT_PROTECTED)
            } else if last == RUNS {
                Ran::printed(runs.clone())
            } else if last.ends_with("/annotations?per_page=50") {
                annotations.map_or_else(|| Ran::failed("1", "forbidden"), Ran::printed)
            } else {
                Ran::printed(statuses.clone())
            })
        })
    }

    #[test]
    fn failed_checks_lists_a_failed_run_with_its_output_and_annotations() {
        let gh = failing_gh(
            &["check"],
            detailed_runs(&[(7, "check", "failure"), (8, "lint", "success")]),
            statuses(&[]),
            Some(r#"[{"path":"src/a.rs","start_line":3,"message":"boom"}]"#),
        );
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false)
            .unwrap()
            .checks;
        assert_eq!(failed.len(), 1);
        let check = &failed[0];
        assert_eq!(check.name, "check");
        assert_eq!(check.kind, CheckKind::Run);
        assert_eq!(check.details_url.as_deref(), Some("https://ci/7"));
        assert_eq!(check.title.as_deref(), Some("check title"));
        assert_eq!(check.summary.as_deref(), Some("check summary"));
        assert_eq!(check.annotations, ["src/a.rs:3: boom"]);
        let annotations = "repos/o/r/check-runs/7/annotations?per_page=50".to_owned();
        assert!(endpoints(&gh).contains(&annotations));
    }

    #[test]
    fn failed_checks_keeps_a_run_whose_annotations_cannot_be_read() {
        for annotations in [None, Some("not json")] {
            let gh = failing_gh(
                &["check"],
                detailed_runs(&[(7, "check", "timed_out")]),
                statuses(&[]),
                annotations,
            );
            let failed = failed_checks_with(&gh, "o/r", "main", SHA, false)
                .unwrap()
                .checks;
            assert_eq!(failed.len(), 1);
            assert_eq!(failed[0].name, "check");
            assert_eq!(failed[0].title.as_deref(), Some("check title"));
            assert_eq!(failed[0].annotations, Vec::<String>::new());
        }
    }

    #[test]
    fn failed_checks_lists_a_failed_status_with_its_link_and_description() {
        let statuses = serde_json::json!({"total_count": 1, "statuses": [{
            "context": "ci/legacy", "state": "error",
            "target_url": "https://legacy/1", "description": "it broke"
        }]})
        .to_string();
        let runs = detailed_runs(&[(7, "check", "success")]);
        let gh = failing_gh(&["check"], runs, statuses, None);
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false)
            .unwrap()
            .checks;
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].name, "ci/legacy");
        assert_eq!(failed[0].kind, CheckKind::Status);
        assert_eq!(failed[0].details_url.as_deref(), Some("https://legacy/1"));
        assert_eq!(failed[0].summary.as_deref(), Some("it broke"));
        let ends = endpoints(&gh);
        assert!(
            ends.iter()
                .all(|end| !end.ends_with("/annotations?per_page=50"))
        );
    }

    #[test]
    fn failed_checks_lists_a_required_check_that_was_only_neutral_or_skipped() {
        for (conclusion, draft, listed) in [
            ("neutral", false, true),
            ("neutral", true, true),
            ("skipped", false, true),
            ("skipped", true, false),
        ] {
            let runs = [
                (7, "check", conclusion),
                (8, "lint", "success"),
                (9, "docs", "skipped"),
            ];
            let gh = failing_gh(
                &["check", "lint"],
                detailed_runs(&runs),
                statuses(&[]),
                Some("[]"),
            );
            let failed = failed_checks_with(&gh, "o/r", "main", SHA, draft)
                .unwrap()
                .checks;
            let names: Vec<&str> = failed.iter().map(|check| check.name.as_str()).collect();
            let want: &[&str] = if listed { &["check"] } else { &[] };
            assert_eq!(names, want, "{conclusion} draft {draft}");
        }
    }

    const CONCLUSIONS: [&str; 5] = ["success", "failure", "neutral", "skipped", "pending"];

    /// Check runs as (name, app, conclusion), "pending" meaning still in
    /// progress.
    fn app_runs(runs: &[(&str, u64, &str)]) -> String {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(name, app, conclusion)| {
                if *conclusion == "pending" {
                    serde_json::json!({"name": name, "app": {"id": app}, "status": "in_progress", "conclusion": null})
                } else {
                    serde_json::json!({"name": name, "app": {"id": app}, "status": "completed", "conclusion": conclusion})
                }
            })
            .collect();
        serde_json::json!({"total_count": runs.len(), "check_runs": runs}).to_string()
    }

    fn assert_equivalent(required: &Required, runs: &str, statuses: &str, draft: bool) {
        let judged = judge(required, runs, statuses, draft).unwrap();
        let runs: Value = serde_json::from_str(runs).unwrap();
        let statuses: Value = serde_json::from_str(statuses).unwrap();
        let reports = reports(&runs, &statuses).unwrap();
        let failed = failed_reports(required, &reports, draft);
        assert_eq!(
            judged == Checks::Fail,
            !failed.is_empty(),
            "{required:?} {runs} {statuses} draft {draft}"
        );
    }

    #[test]
    fn failed_checks_is_empty_exactly_when_judge_does_not_fail() {
        let none = statuses(&[]);
        for draft in [false, true] {
            for pin in [None, Some(5), Some(9)] {
                for check in CONCLUSIONS {
                    let one: Required = [("check".to_owned(), pin)].into();
                    assert_equivalent(&one, &app_runs(&[("check", 5, check)]), &none, draft);
                    for lint in CONCLUSIONS {
                        let two: Required =
                            [("check".to_owned(), pin), ("lint".to_owned(), None)].into();
                        let runs = app_runs(&[("check", 5, check), ("lint", 5, lint)]);
                        assert_equivalent(&two, &runs, &none, draft);
                    }
                }
            }
            for state in ["success", "failure", "error", "pending"] {
                let legacy: Required = [("ci/legacy".to_owned(), None)].into();
                let commit_statuses = statuses(&[("ci/legacy", state)]);
                for check in CONCLUSIONS {
                    let runs = app_runs(&[("check", 5, check)]);
                    assert_equivalent(&legacy, &runs, &commit_statuses, draft);
                }
            }
            let twice: Required =
                [("check".to_owned(), None), ("check".to_owned(), Some(5))].into();
            for first in CONCLUSIONS {
                for second in CONCLUSIONS {
                    let runs = app_runs(&[("check", 5, first), ("check", 9, second)]);
                    assert_equivalent(&twice, &runs, &none, draft);
                }
            }
        }
    }

    #[test]
    fn failed_checks_lists_a_check_required_twice_once() {
        let rules = r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"check","integration_id":5}]}}]"#;
        let classic = protected(r#"{"contexts":["check"],"checks":[]}"#);
        let runs = serde_json::json!({"total_count": 1, "check_runs": [{
            "id": 7, "name": "check", "app": {"id": 5},
            "status": "completed", "conclusion": "neutral"
        }]})
        .to_string();
        let gh = Fake::answering(move |last| {
            Ok(Ran::printed(if last == RULES {
                rules.to_owned()
            } else if last == CLASSIC {
                classic.clone()
            } else if last == RUNS {
                runs.clone()
            } else if last.ends_with("/annotations?per_page=50") {
                "[]".to_owned()
            } else {
                statuses(&[])
            }))
        });
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false).unwrap();
        assert_eq!(failed.checks.len(), 1);
        assert_eq!(failed.checks[0].name, "check");
        let reads = endpoints(&gh)
            .into_iter()
            .filter(|end| end.ends_with("/annotations?per_page=50"))
            .count();
        assert_eq!(reads, 1);
    }

    #[test]
    fn failed_checks_returns_at_most_ten_and_counts_the_rest() {
        let names: Vec<String> = (1..=12).map(|n| format!("c{n}")).collect();
        let failing: Vec<(u64, &str, &str)> = names
            .iter()
            .zip(1..)
            .map(|(name, id)| (id, name.as_str(), "failure"))
            .collect();
        let gh = failing_gh(&["c1"], detailed_runs(&failing), statuses(&[]), Some("[]"));
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false).unwrap();
        assert_eq!(failed.checks.len(), MAX_FAILED_CHECKS);
        assert_eq!(failed.left_out, 2);
        let reads = endpoints(&gh)
            .into_iter()
            .filter(|end| end.ends_with("/annotations?per_page=50"))
            .count();
        assert_eq!(reads, MAX_FAILED_CHECKS);
    }

    #[test]
    fn failed_checks_keeps_twenty_annotations_and_counts_the_rest() {
        let annotations: Vec<Value> = (1..=25)
            .map(|line| serde_json::json!({"path": "a.rs", "start_line": line, "message": "bad"}))
            .collect();
        let annotations: &'static str =
            Box::leak(Value::Array(annotations).to_string().into_boxed_str());
        let gh = failing_gh(
            &["check"],
            detailed_runs(&[(7, "check", "failure")]),
            statuses(&[]),
            Some(annotations),
        );
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false).unwrap();
        let check = &failed.checks[0];
        assert_eq!(check.annotations.len(), MAX_ANNOTATIONS);
        assert_eq!(check.annotations[19], "a.rs:20: bad");
        assert_eq!(check.annotations_left_out, 5);
        assert_eq!(failed.left_out, 0);
    }

    #[test]
    fn failed_checks_cuts_long_text_on_a_char_boundary() {
        let long = format!("starts{}ends", "é".repeat(3000));
        let runs = serde_json::json!({"total_count": 1, "check_runs": [{
            "id": 7, "name": "check", "status": "completed", "conclusion": "failure",
            "output": {"title": long, "summary": long}
        }]})
        .to_string();
        let annotations =
            serde_json::json!([{"path": "a.rs", "start_line": 1, "message": long}]).to_string();
        let annotations: &'static str = Box::leak(annotations.into_boxed_str());
        let gh = failing_gh(&["check"], runs, statuses(&[]), Some(annotations));
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false).unwrap();
        let check = &failed.checks[0];
        let title = check.title.as_deref().unwrap();
        assert!(title.len() <= MAX_TEXT_BYTES, "{}", title.len());
        assert!(title.starts_with("startséé") && title.ends_with(CUT_AFTER));
        let summary = check.summary.as_deref().unwrap();
        assert!(summary.len() <= MAX_TEXT_BYTES, "{}", summary.len());
        assert!(summary.starts_with(CUT_BEFORE) && summary.ends_with("éends"));
        let message = check.annotations[0].strip_prefix("a.rs:1: ").unwrap();
        assert!(message.len() <= MAX_TEXT_BYTES, "{}", message.len());
        assert!(message.starts_with(CUT_BEFORE) && message.ends_with("éends"));
        assert_eq!(head("short"), "short");
        assert_eq!(tail("short"), "short");
    }

    #[test]
    fn failed_checks_with_no_required_checks_reads_no_further() {
        let gh = Fake::answering(|last| {
            Ok(Ran::printed(if last == RULES {
                "[]"
            } else {
                NOT_PROTECTED
            }))
        });
        let failed = failed_checks_with(&gh, "o/r", "main", SHA, false).unwrap();
        assert_eq!(failed, FailedChecks::default());
        assert_eq!(endpoints(&gh), [RULES, CLASSIC]);
    }
}
