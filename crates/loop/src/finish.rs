//! Finishing an attempt: the draft pull request osti opens as the agent
//! with the builder's hand-over note, waiting for CI on its last commit,
//! and the record's `draft` line (docs/loop.md, "One issue's path", step
//! 10).

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ostinato_github::{AgentGh, Checks, IssueRef};
use ostinato_record::Event;

/// GitHub's closing keywords, which would close the issue on merge.
const CLOSING: [&str; 9] = [
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// Put after a closing keyword's first letter, so GitHub no longer reads
/// it as one while it still looks the same.
const JOINER: char = '\u{200D}';

/// The longest draft body, in characters, kept well under GitHub's 65,536.
pub const BODY_LIMIT: usize = 60_000;

/// The draft's title: the issue's title on one line, then its number,
/// with every closing keyword neutralised.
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

/// The draft's body: the builder's hand-over note quoted line by line, so
/// GitHub wraps it and shows its headings and bullets. Its mentions,
/// links, issue references and HTML are defused so none notifies, links or
/// renders, and every closing keyword is neutralised, since closing the
/// issue is the owner's call. A note that would take the body past
/// [`BODY_LIMIT`] is cut, and a line outside the quote says so.
#[must_use]
pub fn draft_body(note: &str) -> String {
    let total = note.chars().count();
    let whole = body_keeping(note, total, total);
    if whole.chars().count() <= BODY_LIMIT {
        return whole;
    }
    let mut fits = (0, body_keeping(note, 0, total));
    let mut too_long = total;
    while too_long - fits.0 > 1 {
        let keep = fits.0 + (too_long - fits.0) / 2;
        let body = body_keeping(note, keep, total);
        if body.chars().count() <= BODY_LIMIT {
            fits = (keep, body);
        } else {
            too_long = keep;
        }
    }
    fits.1
}

/// The draft body showing the note's first `keep` of its `total`
/// characters, with a line saying so when that is not all of them.
fn body_keeping(note: &str, keep: usize, total: usize) -> String {
    const HEAD: &str = "The builder's hand-over note, with links and mentions turned off:\n\n";
    let kept: String = note.chars().take(keep).collect();
    let kept = kept.replace("\r\n", "\n").replace('\r', "\n");
    let quoted = quote(&defuse(&unclose(&kept)));
    let cut_line = if keep < total {
        format!("\n\nThe note was cut to {keep} of its {total} characters.")
    } else {
        String::new()
    };
    format!("{HEAD}{quoted}{cut_line}")
}

fn quote(text: &str) -> String {
    text.split('\n')
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text that starts a link GitHub would make, and how much of it comes
/// before the joiner that breaks it. A bare email address is broken by
/// the joiner after its `@`.
const LINK_STARTS: [(&str, usize); 7] = [
    ("https:", 5),
    ("http:", 4),
    ("ftp:", 3),
    ("mailto:", 6),
    ("xmpp:", 4),
    ("www.", 3),
    ("gh-", 3),
];

/// The characters [`defuse`] writes as entities, and a backslash, which
/// is written as one too when one of these follows it.
const ENTITY_CHARS: [char; 6] = ['&', '<', '>', '[', ']', '\\'];

/// Escapes `&`, `<`, `>`, `[` and `]` as entities and puts a joiner after
/// `@`, after `#` before a digit and inside every link start, in one pass
/// over the note, so nothing the note holds can undo it. A backslash
/// before an entity would show the entity as text (the Markdown spec,
/// `CommonMark` 0.31, section 2.4), so such a backslash becomes an entity
/// too.
fn defuse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let start = LINK_STARTS.iter().find(|(start, _)| {
            rest.get(..start.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(start))
        });
        if let Some((_, before)) = start
            && let Some((head, tail)) = rest.split_at_checked(*before)
        {
            out.push_str(head);
            out.push(JOINER);
            rest = tail;
            continue;
        }
        let next = rest.get(c.len_utf8()..).unwrap_or_default();
        match c {
            '\\' if next.starts_with(ENTITY_CHARS) => out.push_str("&#92;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            _ => out.push(c),
        }
        rest = next;
        if c == '@' || (c == '#' && rest.starts_with(|next: char| next.is_ascii_digit())) {
            out.push(JOINER);
        }
    }
    out
}

/// Puts a zero-width joiner after the first letter of every closing
/// keyword that stands as a whole word, whatever follows it, so `Fixes:#5`,
/// `Fixes (#5)`, `` Fixes `#5` `` and `[#3](...)` after one never close
/// an issue.
fn unclose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut after_word = false;
    while let Some(c) = rest.chars().next() {
        if !after_word && let Some(len) = closing_keyword(rest) {
            let (keyword, tail) = rest.split_at(len);
            let mut letters = keyword.chars();
            out.extend(letters.next());
            out.push(JOINER);
            out.push_str(letters.as_str());
            rest = tail;
            after_word = true;
            continue;
        }
        out.push(c);
        after_word = is_word(c);
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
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
                    .is_some_and(is_word)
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

/// One commit on the builder's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Its sha.
    pub sha: String,
    /// Its whole message.
    pub message: String,
}

/// The commits whose messages hold a closing keyword followed, past any
/// spaces, line breaks or markup, by an issue reference. A squash
/// merge copies them into the merged commit, which would close the issue,
/// so the loop parks before opening the draft when any are found.
#[must_use]
pub fn closing_commits(commits: &[Commit]) -> Vec<&Commit> {
    commits
        .iter()
        .filter(|commit| closes_an_issue(&commit.message))
        .collect()
}

fn closes_an_issue(message: &str) -> bool {
    let mut after_word = false;
    for (at, c) in message.char_indices() {
        let rest = message.get(at..).unwrap_or_default();
        if !after_word && let Some(len) = closing_keyword(rest) {
            let tail = rest.get(len..).unwrap_or_default();
            let reference = tail.trim_start_matches(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        ':' | '*' | '_' | '[' | '(' | '`' | '~' | '"' | '\'' | '<' | '>'
                    )
            });
            if is_reference(reference) {
                return true;
            }
        }
        after_word = is_word(c);
    }
    false
}

/// The record's `draft` line for issue `issue` of `project` (owner/repo).
/// Keys are the repo's name, `#` and the number, as docs/record-format.md
/// defines them; the owner is in the link.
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
    /// Every required check passed.
    Passed,
    /// A check failed.
    Failed,
    /// Checks were still pending when the limit was reached.
    TimedOut,
    /// The base branch requires no checks the agent can read, so nothing
    /// can say the commit passed; the issue parks.
    NoRequiredChecks,
}

/// How many poll errors in a row the wait rides out; the next one ends it.
pub const POLL_ERRORS_TOLERATED: u32 = 3;

/// Why the wait for CI ended without an answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WaitError<E> {
    /// The poll interval was zero, which would poll without pause.
    #[error("the CI poll interval must be more than zero")]
    ZeroInterval,
    /// Polling failed more than [`POLL_ERRORS_TOLERATED`] times in a row;
    /// this is the last error.
    #[error("reading CI failed several times in a row: {0}")]
    Poll(E),
}

/// Polls the pinned commit's checks every `every` until they pass or
/// fail, or `limit` has gone by. It always polls once, and polls once more
/// at the limit itself, so a check that finishes just in time counts. Up
/// to [`POLL_ERRORS_TOLERATED`] errors in a row are ridden out.
///
/// # Errors
///
/// [`WaitError::ZeroInterval`] for a zero `every`, before any poll;
/// [`WaitError::Poll`] with the last error once one more than
/// [`POLL_ERRORS_TOLERATED`] polls in a row have failed. The caller
/// decides whether that parks the issue.
pub fn wait_for_ci<E>(
    clock: &impl Clock,
    limit: Duration,
    every: Duration,
    mut poll: impl FnMut() -> Result<Checks, E>,
) -> Result<CiResult, WaitError<E>> {
    if every.is_zero() {
        return Err(WaitError::ZeroInterval);
    }
    let start = clock.elapsed();
    let mut errors = 0;
    loop {
        match poll() {
            Ok(Checks::Pass) => return Ok(CiResult::Passed),
            Ok(Checks::Fail) => return Ok(CiResult::Failed),
            Ok(Checks::NoRequiredChecks) => return Ok(CiResult::NoRequiredChecks),
            Ok(_) => errors = 0,
            Err(err) => {
                errors += 1;
                if errors > POLL_ERRORS_TOLERATED {
                    return Err(WaitError::Poll(err));
                }
            }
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

/// gh as the agent for the draft and the checks read, run from `workdir`
/// (never a session's worktree): the token from the project's Keychain
/// item, read with `security` (normally `/usr/bin/security`) as the guard
/// reads it, waiting at most `wait`.
///
/// # Errors
///
/// [`TokenError`] when the token cannot be read, or is missing or empty.
pub fn agent_gh(
    security: &Path,
    (service, account): (&str, &str),
    wait: Duration,
    workdir: &Path,
) -> Result<AgentGh, TokenError> {
    let item = format!("service {service}, account {account}");
    let output = run_security(security, service, account, wait)
        .map_err(|err| TokenError::Run(item.clone(), err))?
        .ok_or_else(|| TokenError::NoAnswer(item.clone()))?;
    let token = token_from(output, &item)?;
    AgentGh::new(token, workdir).map_err(|_| TokenError::NoToken(item))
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
/// answer within `wait`.
fn run_security(
    security: &Path,
    service: &str,
    account: &str,
    wait: Duration,
) -> std::io::Result<Option<Output>> {
    let mut command = Command::new(security);
    command.args(["find-generic-password", "-s", service, "-a", account, "-w"]);
    run_within(command, wait)
}

/// Runs `command` with its output drained as it comes, so a full pipe
/// never stalls it, or `None` when it has not finished within `wait`. It
/// is killed and reaped when it overruns or its state cannot be read.
fn run_within(mut command: Command, wait: Duration) -> std::io::Result<Option<Output>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let deadline = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                stop(&mut child);
                return Ok(None);
            }
            Err(err) => {
                stop(&mut child);
                return Err(err);
            }
        }
    };
    Ok(Some(Output {
        status,
        stdout: drained(stdout)?,
        stderr: drained(stderr)?,
    }))
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<std::io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut read = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut read)?;
        }
        Ok(read)
    })
}

fn drained(reader: JoinHandle<std::io::Result<Vec<u8>>>) -> std::io::Result<Vec<u8>> {
    reader
        .join()
        .map_err(|_| std::io::Error::other("reading the Keychain lookup's output failed"))?
}

fn stop(child: &mut Child) {
    child.kill().ok();
    child.wait().ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::os::unix::process::ExitStatusExt;

    /// Whether `text` still holds a closing keyword GitHub would read.
    fn holds_a_keyword(text: &str) -> bool {
        let mut after_word = false;
        text.char_indices().any(|(at, c)| {
            let found =
                !after_word && closing_keyword(text.get(at..).unwrap_or_default()).is_some();
            after_word = is_word(c);
            found
        })
    }

    #[test]
    fn the_title_names_the_issue_on_one_line() {
        assert_eq!(
            draft_title(7, "Add  the\nready label"),
            "Add the ready label (#7)"
        );
        assert_eq!(draft_title(7, " \n"), "Build for #7");
        assert_eq!(
            draft_title(7, "Fixes #3 crash"),
            "F\u{200D}ixes #3 crash (#7)"
        );
    }

    #[test]
    fn every_closing_keyword_is_neutralised_whatever_follows_it() {
        for text in [
            "Fixes:#5",
            "Fixes *#5*",
            "fixes [#5]",
            "Fixes (#5)",
            "Fixes `#5`",
            "Closes [#3](https://github.com/o/r/issues/3)",
            "RESOLVED https://github.com/o/r/issues/2",
            "closes GH-4; fixed o/r#3",
            "close, closes, closed, fix, fixes, fixed, resolve, resolves, resolved",
            "Fix#5 and (fix)",
            "Fixes\n#5",
            "\u{e9}fixes #3",
        ] {
            let neutral = unclose(text);
            assert!(!holds_a_keyword(&neutral), "{text} became {neutral}");
            assert_eq!(neutral.replace(JOINER, ""), text);
        }
        let plain = "Unclosed #7, prefix#3, enclosed #2, fixture #1, prefixes.";
        assert_eq!(unclose(plain), plain);
    }

    #[test]
    fn the_note_is_quoted_line_by_line_so_it_wraps() {
        let note = "# Heading\n\n- a bullet\nplain words";
        let body = draft_body(note);
        let (_, quoted) = body.split_once("\n\n").unwrap();
        let lines: Vec<&str> = quoted.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert!(lines.iter().all(|line| line.starts_with("> ")));
        assert_eq!(lines[1], "> ");
        let unquoted: Vec<&str> = lines.iter().map(|line| &line[2..]).collect();
        assert_eq!(unquoted.join("\n").replace(JOINER, ""), note);
    }

    fn decode(text: &str) -> String {
        text.replace(JOINER, "")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&#91;", "[")
            .replace("&#93;", "]")
            .replace("&#92;", "\\")
            .replace("&amp;", "&")
    }

    /// The note as GitHub shows it: a backslash before ASCII punctuation
    /// shows that character, and an entity shows its character unless a
    /// backslash comes before it (the Markdown spec, `CommonMark` 0.31,
    /// sections 2.4 and 2.5).
    fn render(text: &str) -> String {
        let entities = [
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&#91;", '['),
            ("&#93;", ']'),
            ("&#92;", '\\'),
            ("&amp;", '&'),
        ];
        let mut out = String::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            if c == '\\'
                && let Some(next) = rest.chars().next()
                && next.is_ascii_punctuation()
            {
                out.push(next);
                rest = &rest[1..];
                continue;
            }
            if c == '&'
                && let Some((entity, shown)) = entities
                    .iter()
                    .find(|(entity, _)| rest.starts_with(&entity[1..]))
            {
                out.push(*shown);
                rest = &rest[entity.len() - 1..];
                continue;
            }
            out.push(c);
        }
        out.replace(JOINER, "")
    }

    #[test]
    fn mentions_links_references_and_html_are_defused() {
        let live = [
            "@claude",
            "https://example.com",
            "http://example.com",
            "www.example.com",
            "[a](https://example.com)",
            "#12",
            "o/r#3",
            "GH-4",
            "<img src=x onerror=y>",
            "ftp://example.com",
            "FTP://example.com",
            "mailto:a@example.com",
            "xmpp:a@example.com",
            "a@example.com",
        ];
        let note = format!("{} &lt; \\[x\\] &amp;", live.join(" and "));
        let body = draft_body(&note);
        for text in live {
            assert!(!body.contains(text), "{text} is live in {body}");
        }
        let inside = body
            .strip_prefix("The builder's hand-over note, with links and mentions turned off:\n\n> ")
            .unwrap();
        assert!(!inside.contains(['<', '>', '[', ']']), "{inside}");
        assert_eq!(decode(inside), note);
    }

    #[test]
    fn a_backslash_before_an_escaped_character_shows_as_written() {
        let note = "\\[x\\] \\<b\\> \\&amp; \\\\[y] a\\b \\";
        let body = draft_body(note);
        let inside = body.split_once("\n\n> ").unwrap().1;
        assert_eq!(render(inside), note, "{inside}");
        assert_eq!(decode(inside), note);
    }

    #[test]
    fn no_line_ending_or_fence_can_end_the_quote() {
        let note = "one\r\ntwo\rthree\n```\n~~~~\n````````\n\nfour\r\r";
        let body = draft_body(note);
        assert!(!body.contains('\r'));
        let (_, quoted) = body.split_once("\n\n").unwrap();
        assert!(
            quoted.split('\n').all(|line| line.starts_with("> ")),
            "{quoted}"
        );
        assert_eq!(quoted.split('\n').count(), 10);
    }

    #[test]
    fn the_comment_opens_with_a_line_saying_links_and_mentions_are_off() {
        let body = draft_body("Done.");
        assert!(body.starts_with(
            "The builder's hand-over note, with links and mentions turned off:\n\n> "
        ));
        assert!(draft_body("").starts_with(
            "The builder's hand-over note, with links and mentions turned off:\n\n> "
        ));
    }

    #[test]
    fn closing_keywords_in_the_note_are_still_neutralised() {
        let body = draft_body("Fixes #7");
        assert!(!holds_a_keyword(&body));
        assert!(holds_a_keyword("Fixes #7"));
    }

    #[test]
    fn a_long_note_is_cut_with_a_line_saying_so_and_stays_within_the_limit() {
        for (note, total) in [
            ("a".repeat(70_000), 70_000),
            ("`".repeat(70_000), 70_000),
            ("a\n".repeat(30_000), 60_000),
            ("&".repeat(20_000), 20_000),
        ] {
            let body = draft_body(&note);
            let length = body.chars().count();
            assert!(length <= BODY_LIMIT, "{total}");
            assert!(length > BODY_LIMIT - 100, "{total} filled {length}");
            assert!(body.contains("\n\nThe note was cut to "));
            assert!(body.ends_with(&format!(" of its {total} characters.")));
            let last = body.lines().last().unwrap();
            assert!(last.starts_with("The note was cut"));
            let before = body.rsplit_once("\n\nThe note was cut").unwrap().0;
            assert!(before.lines().skip(2).all(|line| line.starts_with("> ")));
        }
        let crlf = draft_body(&"a\r\n".repeat(30_000));
        assert!(crlf.ends_with(" of its 90000 characters."), "{crlf}");
        let short = draft_body("short");
        assert!(!short.contains("was cut"));
    }

    fn commit(sha: &str, message: &str) -> Commit {
        Commit {
            sha: sha.to_owned(),
            message: message.to_owned(),
        }
    }

    #[test]
    fn commits_that_would_close_an_issue_are_found() {
        let closing = [
            "Fixes #5",
            "Add the label\n\nfixes: #5",
            "Fixes *#5*",
            "Closes [#3](https://github.com/o/r/issues/3)",
            "resolved o/r#3",
            "Fixes `GH-4`",
            "close https://github.com/o/r/issues/2",
            "Fixes\n#5",
            "Fixes\n\n  #5",
            "\u{e9}fixes #3",
        ];
        let harmless = [
            "Fix typo",
            "Fix the #1 cause of flakes later",
            "Prefix #5 handling",
            "Fixes\nthe flaky test, see #5",
            "Add a fixture for #5",
        ];
        let commits: Vec<Commit> = closing
            .iter()
            .chain(&harmless)
            .enumerate()
            .map(|(at, message)| commit(&at.to_string(), message))
            .collect();
        let found: Vec<&str> = closing_commits(&commits)
            .into_iter()
            .map(|commit| commit.message.as_str())
            .collect();
        assert_eq!(found, closing);
    }

    #[test]
    fn the_draft_line_names_the_issue_and_the_pull_request_by_repo_name() {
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

    /// Waits 60 seconds at most, polling every 5, answering from `answers`
    /// then pending; gives the result and the times polled at.
    fn wait(
        answers: &[Result<Checks, &'static str>],
    ) -> (Result<CiResult, WaitError<&'static str>>, Vec<u64>) {
        let clock = Counting(Cell::new(Duration::from_secs(100)));
        let polled = RefCell::new(Vec::new());
        let mut answers = answers.iter().copied();
        let result = wait_for_ci(
            &clock,
            Duration::from_secs(60),
            Duration::from_secs(5),
            || {
                polled.borrow_mut().push(clock.elapsed().as_secs() - 100);
                answers.next().unwrap_or(Ok(Checks::Pending))
            },
        );
        (result, polled.into_inner())
    }

    #[test]
    fn ci_passes_fails_or_parks_on_the_poll_that_sees_it() {
        assert_eq!(wait(&[Ok(Checks::Pass)]), (Ok(CiResult::Passed), vec![0]));
        assert_eq!(
            wait(&[Ok(Checks::Pending), Ok(Checks::Fail)]),
            (Ok(CiResult::Failed), vec![0, 5])
        );
        assert_eq!(
            wait(&[Ok(Checks::NoRequiredChecks)]),
            (Ok(CiResult::NoRequiredChecks), vec![0])
        );
    }

    #[test]
    fn ci_is_polled_at_its_limit_and_times_out_past_it() {
        let clock = Counting(Cell::new(Duration::ZERO));
        let polled = RefCell::new(Vec::new());
        let result = wait_for_ci(
            &clock,
            Duration::from_secs(60),
            Duration::from_secs(25),
            || {
                polled.borrow_mut().push(clock.elapsed().as_secs());
                Ok::<_, ()>(Checks::Pending)
            },
        );
        assert_eq!(result, Ok(CiResult::TimedOut));
        assert_eq!(polled.into_inner(), [0, 25, 50, 60]);
    }

    #[test]
    fn three_poll_errors_in_a_row_are_ridden_out_and_the_fourth_ends_the_wait() {
        let gh = Err("gh failed");
        assert_eq!(
            wait(&[gh, gh, gh, Ok(Checks::Pass)]),
            (Ok(CiResult::Passed), vec![0, 5, 10, 15])
        );
        assert_eq!(
            wait(&[gh, gh, gh, gh]),
            (Err(WaitError::Poll("gh failed")), vec![0, 5, 10, 15])
        );
        assert_eq!(
            wait(&[
                gh,
                gh,
                gh,
                Ok(Checks::Pending),
                gh,
                gh,
                gh,
                Ok(Checks::Fail)
            ])
            .0,
            Ok(CiResult::Failed)
        );
    }

    #[test]
    fn a_zero_poll_interval_is_refused_before_any_poll() {
        let clock = Counting(Cell::new(Duration::ZERO));
        let polls = Cell::new(0);
        let result = wait_for_ci(&clock, Duration::from_secs(60), Duration::ZERO, || {
            polls.set(polls.get() + 1);
            Ok::<_, ()>(Checks::Pending)
        });
        assert_eq!(result, Err(WaitError::ZeroInterval));
        assert_eq!(polls.get(), 0);
    }

    const TOKEN: &str = "agent-test-value";

    fn answer(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn workdir() -> std::path::PathBuf {
        std::env::temp_dir()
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
            &workdir(),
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
            &workdir(),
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
            &workdir(),
        );
        assert!(matches!(missing, Err(TokenError::Run(..))));
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_child_that_prints_more_than_a_pipe_holds_still_finishes() {
        let started = Instant::now();
        let output = run_within(
            shell("head -c 300000 /dev/zero; head -c 300000 /dev/zero >&2"),
            Duration::from_secs(20),
        )
        .unwrap()
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 300_000);
        assert_eq!(output.stderr.len(), 300_000);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_child_past_its_wait_is_stopped() {
        let started = Instant::now();
        let output = run_within(shell("exec sleep 30"), Duration::from_millis(200)).unwrap();
        assert!(output.is_none());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_read_token_makes_the_agents_gh_without_printing_it() {
        let gh = AgentGh::new(token_from(answer(0, TOKEN, ""), "i").unwrap(), workdir()).unwrap();
        assert!(!format!("{gh:?}").contains(TOKEN));
    }
}
