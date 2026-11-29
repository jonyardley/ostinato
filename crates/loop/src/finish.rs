//! Finishing an attempt: the draft pull request osti opens as the agent
//! with the builder's hand-over note, waiting for CI on its last commit,
//! and the record's `draft` line (docs/loop.md, "One issue's path", step
//! 10).

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use ostinato_github::{AgentGh, Checks, IssueRef};
use ostinato_record::Event;

/// GitHub's closing keywords, which would close the issue on merge.
const CLOSING: [&str; 9] = [
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// The draft's title: the issue's title on one line, then its number.
#[must_use]
pub fn draft_title(issue: u64, issue_title: &str) -> String {
    let title: String = issue_title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    let title = if title.is_empty() {
        format!("Build for #{issue}")
    } else {
        format!("{title} (#{issue})")
    };
    unclose(&title)
}

/// The draft's body: the hand-over note, with any closing keyword before
/// an issue reference broken, so merging never closes an issue. Closing
/// the issue is the owner's call.
#[must_use]
pub fn draft_body(note: &str) -> String {
    unclose(note)
}

/// Puts `issue ` between a closing keyword and the reference after it, so
/// `Fixes #3` reads `Fixes issue #3`, which GitHub does not act on.
fn unclose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut after_word = false;
    while let Some(c) = rest.chars().next() {
        if !after_word && let Some(len) = closing_keyword(rest) {
            let (keyword, tail) = rest.split_at(len);
            let after_colon = tail.strip_prefix(':').unwrap_or(tail);
            let reference = after_colon.trim_start();
            let (gap, _) = tail.split_at(tail.len() - reference.len());
            out.push_str(keyword);
            out.push_str(gap);
            if reference.len() < after_colon.len() && is_reference(reference) {
                out.push_str("issue ");
            }
            rest = reference;
            after_word = false;
            continue;
        }
        out.push(c);
        after_word = c.is_alphanumeric() || c == '_';
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    out
}

/// The length of the closing keyword `text` starts with, when it is a
/// whole word.
fn closing_keyword(text: &str) -> Option<usize> {
    CLOSING
        .iter()
        .filter(|keyword| {
            text.get(..keyword.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(keyword))
                && !text
                    .get(keyword.len()..)
                    .and_then(|tail| tail.chars().next())
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .map(|keyword| keyword.len())
        .max()
}

/// Whether `text` starts with an issue reference GitHub would close:
/// `#3`, `GH-3`, `owner/repo#3` or a github.com link.
fn is_reference(text: &str) -> bool {
    let word = text.split_whitespace().next().unwrap_or_default();
    let lower = word.to_ascii_lowercase();
    let numbered = |after: &str| after.starts_with(|c: char| c.is_ascii_digit());
    lower.strip_prefix('#').is_some_and(numbered)
        || lower.strip_prefix("gh-").is_some_and(numbered)
        || lower.contains("github.com/")
        || lower
            .split_once('#')
            .is_some_and(|(repo, number)| repo.contains('/') && numbered(number))
}

/// The record's `draft` line for issue `issue` of `project` (owner/repo).
#[must_use]
pub fn draft_event(
    project: &str,
    issue: u64,
    pr: &IssueRef,
    attempt: u32,
    sessions: Vec<String>,
) -> Event {
    let name = |repo: &str| {
        repo.rsplit_once('/')
            .map_or(repo, |(_, name)| name)
            .to_owned()
    };
    Event::Draft {
        item: format!("{}#{issue}", name(project)),
        url: Some(format!("https://github.com/{project}/issues/{issue}")),
        pr: format!("{}#{}", name(&pr.repo), pr.number),
        attempt: Some(attempt),
        sessions,
    }
}

/// Time for the CI wait: how long since it started, and a pause. Tests
/// hand in a clock that only counts.
pub trait Clock {
    /// Time since the clock started.
    fn elapsed(&self) -> Duration;
    /// Waits for `pause`.
    fn sleep(&self, pause: Duration);
}

/// The real clock, started when made.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock(Instant);

impl SystemClock {
    /// A clock starting now.
    #[must_use]
    pub fn start() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, pause: Duration) {
        std::thread::sleep(pause);
    }
}

/// How the wait for CI ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CiResult {
    /// Every check passed.
    Passed,
    /// A check failed.
    Failed,
    /// Checks were still pending when the limit was reached.
    TimedOut,
}

/// Polls the pinned commit's checks every `every` until they pass or
/// fail, or `limit` has gone by. It always polls once, and polls once more
/// at the limit itself, so a check that finishes just in time counts.
///
/// # Errors
///
/// The first error `poll` gives, such as gh failing; the caller decides
/// whether that parks the issue.
pub fn wait_for_ci<E>(
    clock: &impl Clock,
    limit: Duration,
    every: Duration,
    mut poll: impl FnMut() -> Result<Checks, E>,
) -> Result<CiResult, E> {
    let start = clock.elapsed();
    loop {
        match poll()? {
            Checks::Pass => return Ok(CiResult::Passed),
            Checks::Fail => return Ok(CiResult::Failed),
            _ => {}
        }
        let waited = clock.elapsed().saturating_sub(start);
        if waited >= limit {
            return Ok(CiResult::TimedOut);
        }
        clock.sleep(every.min(limit.saturating_sub(waited)));
    }
}

/// Why the agent's token could not be read. No message holds the token.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TokenError {
    /// The Keychain program could not be run.
    #[error("could not run the Keychain lookup ({0}): {1}")]
    Run(String, #[source] std::io::Error),
    /// It gave no answer in time, as when a Keychain prompt waits.
    #[error(
        "the Keychain lookup ({0}) gave no answer in time; it may be waiting for someone to allow it"
    )]
    NoAnswer(String),
    /// It failed, with what it said on standard error.
    #[error("the Keychain lookup ({0}) failed ({1}): {2}")]
    Failed(String, ExitStatus, String),
    /// It gave no token, or not one line of text.
    #[error("the Keychain lookup ({0}) gave no token")]
    NoToken(String),
}

/// gh as the agent for the draft and the checks read: the token from the
/// project's Keychain item, read with `security` (normally
/// `/usr/bin/security`) as the guard reads it, waiting at most `wait`.
/// `inherited` names this process's variables, so every `GIT_` one is
/// removed.
///
/// # Errors
///
/// [`TokenError`] when the token cannot be read, or is missing or empty.
pub fn agent_gh(
    security: &Path,
    (service, account): (&str, &str),
    wait: Duration,
    inherited: impl IntoIterator<Item = OsString>,
) -> Result<AgentGh, TokenError> {
    let item = format!("service {service}, account {account}");
    let output = run_security(security, service, account, wait)
        .map_err(|err| TokenError::Run(item.clone(), err))?
        .ok_or_else(|| TokenError::NoAnswer(item.clone()))?;
    let token = token_from(output, &item)?;
    AgentGh::new(token, inherited).map_err(|_| TokenError::NoToken(item))
}

/// The token from security's answer, refusing a failure, an empty answer,
/// or one that is not one line of text.
fn token_from(output: Output, item: &str) -> Result<String, TokenError> {
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(TokenError::Failed(item.to_owned(), output.status, said));
    }
    let no_token = || TokenError::NoToken(item.to_owned());
    let token = String::from_utf8(output.stdout).map_err(|_| no_token())?;
    let token = token.trim();
    if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(no_token());
    }
    Ok(token.to_owned())
}

/// Runs `security find-generic-password`, or `None` when it gives no
/// answer within `wait`, in which case it is stopped.
fn run_security(
    security: &Path,
    service: &str,
    account: &str,
    wait: Duration,
) -> std::io::Result<Option<Output>> {
    let mut child = Command::new(security)
        .args(["find-generic-password", "-s", service, "-a", account, "-w"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + wait;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            child.kill().ok();
            child.wait().ok();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn the_title_names_the_issue_on_one_line() {
        assert_eq!(
            draft_title(7, "Add  the\nready label"),
            "Add the ready label (#7)"
        );
        assert_eq!(draft_title(7, " \n"), "Build for #7");
        assert_eq!(
            draft_title(7, "Fixes #3 crash"),
            "Fixes issue #3 crash (#7)"
        );
    }

    #[test]
    fn the_body_is_the_note_with_no_closing_keyword_left_working() {
        let note = "Built it.\nCloses #7, fixes: o/r#3 and RESOLVED https://github.com/o/r/issues/2.\nFixed the bug; closes GH-4.";
        assert_eq!(
            draft_body(note),
            "Built it.\nCloses issue #7, fixes: issue o/r#3 and RESOLVED issue https://github.com/o/r/issues/2.\nFixed the bug; closes issue GH-4."
        );
        let plain = "Unclosed #7, prefix#3, closes the gap, enclosed #2.";
        assert_eq!(draft_body(plain), plain);
    }

    #[test]
    fn the_draft_line_names_the_issue_and_the_pull_request() {
        let pr = IssueRef::new("jonyardley/intrada", 2848);
        let event = draft_event("jonyardley/intrada", 2806, &pr, 1, vec!["s1".to_owned()]);
        assert_eq!(
            event,
            Event::Draft {
                item: "intrada#2806".to_owned(),
                url: Some("https://github.com/jonyardley/intrada/issues/2806".to_owned()),
                pr: "intrada#2848".to_owned(),
                attempt: Some(1),
                sessions: vec!["s1".to_owned()],
            }
        );
    }

    struct Counting(Cell<Duration>);

    impl Clock for Counting {
        fn elapsed(&self) -> Duration {
            self.0.get()
        }

        fn sleep(&self, pause: Duration) {
            self.0.set(self.0.get() + pause);
        }
    }

    /// Waits 60 seconds at most, polling every 25, answering from `answers`
    /// then pending; gives the result and the times polled at.
    fn wait(answers: &[Checks]) -> (CiResult, Vec<u64>) {
        let clock = Counting(Cell::new(Duration::from_secs(100)));
        let polled = RefCell::new(Vec::new());
        let mut answers = answers.iter().copied();
        let result = wait_for_ci(
            &clock,
            Duration::from_secs(60),
            Duration::from_secs(25),
            || {
                polled.borrow_mut().push(clock.elapsed().as_secs() - 100);
                Ok::<_, ()>(answers.next().unwrap_or(Checks::Pending))
            },
        )
        .unwrap();
        (result, polled.into_inner())
    }

    #[test]
    fn ci_passes_or_fails_on_the_poll_that_sees_it() {
        assert_eq!(wait(&[Checks::Pass]), (CiResult::Passed, vec![0]));
        assert_eq!(
            wait(&[Checks::Pending, Checks::Fail]),
            (CiResult::Failed, vec![0, 25])
        );
    }

    #[test]
    fn ci_is_polled_at_its_limit_and_times_out_past_it() {
        let pending = [Checks::Pending; 3];
        assert_eq!(wait(&pending), (CiResult::TimedOut, vec![0, 25, 50, 60]));
        let at_limit = [
            Checks::Pending,
            Checks::Pending,
            Checks::Pending,
            Checks::Pass,
        ];
        assert_eq!(wait(&at_limit), (CiResult::Passed, vec![0, 25, 50, 60]));
    }

    #[test]
    fn a_poll_error_ends_the_wait() {
        let clock = Counting(Cell::new(Duration::ZERO));
        let result = wait_for_ci(
            &clock,
            Duration::from_secs(60),
            Duration::from_secs(1),
            || Err::<Checks, _>("gh failed"),
        );
        assert_eq!(result, Err("gh failed"));
    }

    const TOKEN: &str = "agent-test-value";

    fn answer(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn the_token_is_one_line_of_securitys_answer() {
        assert_eq!(
            token_from(answer(0, "agent-test-value\n", ""), "i").unwrap(),
            TOKEN
        );
    }

    #[test]
    fn a_missing_or_failed_token_is_refused_without_the_token_in_the_error() {
        for output in [
            answer(0, "", ""),
            answer(0, " \n", ""),
            answer(0, "agent-test-value\nagent-test-value", ""),
            answer(
                44,
                TOKEN,
                "The specified item could not be found in the keychain.",
            ),
        ] {
            let err = token_from(output, "service s, account a").unwrap_err();
            assert!(!err.to_string().contains(TOKEN), "{err}");
            assert!(!format!("{err:?}").contains(TOKEN), "{err:?}");
        }
    }

    #[test]
    fn security_is_asked_for_the_item_and_its_password() {
        let gh = agent_gh(
            Path::new("/bin/echo"),
            ("svc", "acct"),
            Duration::from_secs(5),
            [],
        )
        .unwrap_err();
        assert!(matches!(gh, TokenError::NoToken(_)), "{gh}");
        let item = "service svc, account acct".to_owned();
        let echoed = run_security(
            Path::new("/bin/echo"),
            "svc",
            "acct",
            Duration::from_secs(5),
        )
        .unwrap()
        .unwrap();
        assert_eq!(echoed.stdout, b"find-generic-password -s svc -a acct -w\n");
        let failed = agent_gh(
            Path::new("/usr/bin/false"),
            ("svc", "acct"),
            Duration::from_secs(5),
            [],
        )
        .unwrap_err();
        assert!(
            failed
                .to_string()
                .starts_with(&format!("the Keychain lookup ({item}) failed"))
        );
        let missing = agent_gh(
            Path::new("/no/such/security"),
            ("svc", "acct"),
            Duration::from_secs(5),
            [],
        );
        assert!(matches!(missing, Err(TokenError::Run(..))));
    }

    #[test]
    fn a_read_token_makes_the_agents_gh() {
        let gh = AgentGh::new(token_from(answer(0, TOKEN, ""), "i").unwrap(), []).unwrap();
        assert!(
            gh.command().get_envs().any(
                |(name, value)| name == "GH_TOKEN" && value.is_some_and(|value| value == TOKEN)
            )
        );
    }
}
