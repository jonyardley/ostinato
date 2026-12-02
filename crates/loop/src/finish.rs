//! Finishing an attempt: the draft pull request osti opens as the agent
//! with the builder's hand-over note, waiting for CI on its last commit,
//! and the record's `draft` line (docs/loop.md, "One issue's path", step
//! 10).

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ostinato_github::{AgentGh, Checks, IssueRef, Pinned};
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
    draft_body_with(note, "")
}

/// [`draft_body`] with `tail`, osti's own text, after the note, the note
/// cut to leave room for it.
#[must_use]
pub fn draft_body_with(note: &str, tail: &str) -> String {
    let total = note.chars().count();
    let with_tail = |note: &str, keep: usize, total: usize| {
        let body = body_keeping(note, keep, total);
        if tail.is_empty() {
            body
        } else {
            format!("{body}\n\n{tail}")
        }
    };
    let whole = with_tail(note, total, total);
    if whole.chars().count() <= BODY_LIMIT {
        return whole;
    }
    let mut fits = (0, with_tail(note, 0, total));
    let mut too_long = total;
    while too_long - fits.0 > 1 {
        let keep = fits.0 + (too_long - fits.0) / 2;
        let body = with_tail(note, keep, total);
        if body.chars().count() <= BODY_LIMIT {
            fits = (keep, body);
        } else {
            too_long = keep;
        }
    }
    fits.1
}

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

/// `text` quoted line by line, its mentions, links, references, HTML and
/// closing keywords defused as the draft's note is.
#[must_use]
pub fn defused(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    quote(&defuse(&unclose(&text)))
}

fn quote(text: &str) -> String {
    text.split('\n')
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// cmark-gfm finds a scheme by stepping back over ASCII letters only, so a digit or
// any other character before it does not stop the link (extensions/autolink.c).
const LINK_STARTS: [(&str, usize); 6] = [
    ("https:", 5),
    ("http:", 4),
    ("ftp:", 3),
    ("mailto:", 6),
    ("xmpp:", 4),
    ("gh-", 3),
];

const ENTITY_CHARS: [char; 6] = ['&', '<', '>', '[', ']', '\\'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Text,
    Code,
    Fence(usize),
}

/// Leaves the note's code as written, since nothing links or renders in
/// code, and defuses the rest with [`escape`]. Code is only trusted where
/// GitHub is sure to read it as code; anywhere the reading is in doubt the
/// text is escaped, which is always safe. An `@` in code still takes a
/// joiner, because an agent's trigger reads the raw text. A backslash
/// before an entity would show the entity as text (the Markdown spec,
/// `CommonMark` 0.31, section 2.4), so [`escape`] writes such a backslash
/// as an entity too.
fn defuse(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let kinds = kinds(&lines);
    let prose = |at: usize| {
        kinds.get(at) == Some(&Line::Text) && lines.get(at).is_some_and(|line| !is_blank(line))
    };
    let mut spans = Vec::with_capacity(lines.len());
    let mut at = 0;
    while at < lines.len() {
        let end = (at..lines.len())
            .find(|&next| !prose(next))
            .unwrap_or(lines.len());
        if end == at {
            spans.push(false);
            at += 1;
            continue;
        }
        // Spans can cross lines (CommonMark 0.31, 6.1), so each line must pair its own.
        let paired = lines
            .get(at..end)
            .is_some_and(|run| run.iter().all(|line| code_spans(line).is_some()));
        spans.extend(std::iter::repeat_n(paired, end - at));
        at = end;
    }
    lines
        .iter()
        .zip(kinds)
        .zip(spans)
        .map(|((line, kind), spans)| match kind {
            Line::Code => code(line),
            Line::Fence(run) => {
                let fence = line.get(..run).unwrap_or(line);
                format!("{fence}text")
            }
            Line::Text => text_line(line, spans),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// An indented fence line's meaning depends on its container (CommonMark 0.31, 4.5).
fn kinds(lines: &[&str]) -> Vec<Line> {
    let mut kinds = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut unsure = false;
    let mut nested = false;
    let mut indented_may_start = true;
    for line in lines {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut indented = false;
        let kind = if unsure {
            Line::Text
        } else if let Some((c, len)) = fence {
            if closes(line, c, len) {
                fence = None;
            } else if closes(trimmed, c, len) {
                unsure = true;
            }
            if unsure { Line::Text } else { Line::Code }
        } else if let Some((c, len)) = opens(line) {
            fence = Some((c, len));
            Line::Fence(len)
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            unsure = true;
            Line::Text
        } else if !nested && indented_may_start && line.starts_with("    ") && !is_blank(line) {
            indented = true;
            Line::Code
        } else {
            nested |= trimmed.starts_with(['>', '-', '+', '*'])
                || trimmed.starts_with(|c: char| c.is_ascii_digit());
            Line::Text
        };
        indented_may_start = is_blank(line) || indented;
        kinds.push(kind);
    }
    kinds
}

fn opens(line: &str) -> Option<(char, usize)> {
    let c = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = line.len() - line.trim_start_matches(c).len();
    let info = line.get(run..).unwrap_or_default();
    (run >= 3 && !(c == '`' && info.contains('`'))).then_some((c, run))
}

fn closes(line: &str, c: char, len: usize) -> bool {
    let run = line.len() - line.trim_start_matches(c).len();
    run >= len
        && line
            .get(run..)
            .is_some_and(|rest| rest.trim_matches([' ', '\t']).is_empty())
}

fn is_blank(line: &str) -> bool {
    line.trim_matches([' ', '\t']).is_empty()
}

fn code(text: &str) -> String {
    text.replace('@', &format!("@{JOINER}"))
}

// A `|` splits a table cell even inside a code span (GFM 0.29, 4.10).
fn code_spans(line: &str) -> Option<Vec<(usize, usize)>> {
    if line.contains("\\`") {
        return None;
    }
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(found) = line.get(at..)?.find('`') {
        let start = at + found;
        let run = backticks(line.get(start..)?);
        let mut look = start + run;
        let end = loop {
            let close = look + line.get(look..)?.find('`')?;
            let len = backticks(line.get(close..)?);
            if len == run {
                break close + len;
            }
            look = close + len;
        };
        if line.get(start..end)?.contains('|') {
            return None;
        }
        spans.push((start, end));
        at = end;
    }
    Some(spans)
}

fn backticks(text: &str) -> usize {
    text.len() - text.trim_start_matches('`').len()
}

// A task box cannot link: with every other `[` escaped, no reference can be defined.
fn text_line(line: &str, spans: bool) -> String {
    let lead = line.len() - line.trim_start_matches([' ', '\t', '>']).len();
    let (lead, rest) = line.split_at_checked(lead).unwrap_or(("", line));
    let (lead_box, rest) = rest.split_at_checked(task_box(rest)).unwrap_or(("", rest));
    let mut out = format!("{lead}{lead_box}");
    let mut prev = out.chars().last();
    let mut done = 0;
    let found = if spans { code_spans(rest) } else { None };
    for (start, end) in found.unwrap_or_default() {
        let before = rest.get(done..start).unwrap_or_default();
        let span = rest.get(start..end).unwrap_or_default();
        out.push_str(&escape(before, prev));
        out.push_str(&code(span));
        prev = Some('`');
        done = end;
    }
    out.push_str(&escape(rest.get(done..).unwrap_or_default(), prev));
    out
}

fn task_box(text: &str) -> usize {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let marker = if text.starts_with(['-', '+', '*']) {
        1
    } else if (1..=9).contains(&digits)
        && text
            .get(digits..)
            .is_some_and(|rest| rest.starts_with(['.', ')']))
    {
        digits + 1
    } else {
        return 0;
    };
    let after = text.get(marker..).unwrap_or_default();
    let gap = after.len() - after.trim_start_matches([' ', '\t']).len();
    let tail = after.get(gap..).unwrap_or_default();
    let ticked = ["[ ]", "[x]", "[X]"].iter().any(|task| {
        tail.strip_prefix(task)
            .is_some_and(|rest| rest.starts_with([' ', '\t']))
    });
    if gap > 0 && ticked {
        marker + gap + 3
    } else {
        0
    }
}

fn starts_with_ignoring_case(text: &str, start: &str) -> bool {
    text.get(..start.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(start))
}

// GitHub links a bare www. only at a word boundary (GFM 0.29, 6.9).
fn joiner_at(rest: &str, prev: Option<char>) -> Option<usize> {
    if starts_with_ignoring_case(rest, "www.") {
        return (!prev.is_some_and(|c| c.is_ascii_alphabetic())).then_some(3);
    }
    LINK_STARTS
        .iter()
        .find(|(start, _)| {
            starts_with_ignoring_case(rest, start)
                && (*start != "gh-"
                    || rest
                        .get(start.len()..)
                        .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit())))
        })
        .map(|(_, before)| *before)
}

fn escape(text: &str, mut prev: Option<char>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(before) = joiner_at(rest, prev)
            && let Some((head, tail)) = rest.split_at_checked(before)
        {
            out.push_str(head);
            out.push(JOINER);
            prev = head.chars().last();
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
        prev = Some(c);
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

/// The pinned `gh` as the agent for the draft and the checks read, run
/// from `workdir` (never a session's worktree): the token from the project's Keychain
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
    (gh, workdir): (&Pinned, &Path),
) -> Result<AgentGh, TokenError> {
    let item = format!("service {service}, account {account}");
    let output = run_security(security, service, account, wait)
        .map_err(|err| TokenError::Run(item.clone(), err))?
        .ok_or_else(|| TokenError::NoAnswer(item.clone()))?;
    let token = token_from(output, &item)?;
    AgentGh::new(token, gh, workdir).map_err(|_| TokenError::NoToken(item))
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

    // Entities and escapes decode outside code only (CommonMark 0.31, 2.4, 2.5, 6.1).
    fn render(quoted: &str) -> String {
        let mut fence: Option<String> = None;
        let mut indented_ok = true;
        let mut lines = Vec::new();
        for line in quoted.split('\n') {
            let line = line.strip_prefix("> ").unwrap();
            let shown = if let Some(open) = &fence {
                let end = line.trim_end();
                let c = open.chars().next().unwrap();
                if end.starts_with(open.as_str()) && end.trim_start_matches(c).is_empty() {
                    fence = None;
                }
                line.to_owned()
            } else if line.starts_with("```") || line.starts_with("~~~") {
                let c = line.chars().next().unwrap();
                let run = line.len() - line.trim_start_matches(c).len();
                fence = Some(line[..run].to_owned());
                format!("{}{}", &line[..run], render_inline(&line[run..]))
            } else if indented_ok && line.starts_with("    ") {
                line.to_owned()
            } else {
                render_inline(line)
            };
            indented_ok = line.trim().is_empty() || (indented_ok && line.starts_with("    "));
            lines.push(shown);
        }
        lines.join("\n").replace(JOINER, "")
    }

    fn render_inline(text: &str) -> String {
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
            if c == '`' {
                let run = rest.len() - rest.trim_start_matches('`').len();
                let after = &rest[run..];
                let mut at = 0;
                let close = loop {
                    let Some(found) = after[at..].find('`') else {
                        break None;
                    };
                    let start = at + found;
                    let len = after[start..].len() - after[start..].trim_start_matches('`').len();
                    if len == run {
                        break Some(start);
                    }
                    at = start + len;
                };
                let shown = close.map_or(run, |close| run + close + run);
                out.push_str(&rest[..shown]);
                rest = &rest[shown..];
                continue;
            }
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
        out
    }

    const PAYLOAD: &str = "<img src=x onerror=y> [a](https://example.com)";

    #[test]
    fn code_spans_and_blocks_show_as_written() {
        let note = "Use `Vec<String>` and ``a ` b``, not `&amp;`.\n\
                    Run `git log gh-1 https://example.com/a`.\n\
                    \n\
                    ```rust\n\
                    let a = &b[0] <c> https://example.com;\n\
                    ```\n\
                    ~~~\n\
                    ``` <d>\n\
                    ~~~\n\
                    \n\
                    \x20   indented <x> & [y] www.example.com\n\
                    \n\
                    After [z].";
        let body = draft_body(note);
        let quoted = body.split_once("\n\n").unwrap().1;
        for raw in [
            "`Vec<String>`",
            "``a ` b``",
            "`&amp;`",
            "`git log gh-1 https://example.com/a`",
            "> let a = &b[0] <c> https://example.com;",
            "> ``` <d>",
            ">     indented <x> & [y] www.example.com",
        ] {
            assert!(quoted.contains(raw), "{raw} is not as written in {quoted}");
        }
        assert!(quoted.contains("After &#91;z&#93;."), "{quoted}");
        assert!(quoted.contains("> ```text\n> let a"), "{quoted}");
        assert!(quoted.contains("> ~~~text\n> ``` <d>"), "{quoted}");
        let as_text = note
            .replacen("```rust", "```text", 1)
            .replacen("~~~", "~~~text", 1);
        assert_eq!(render(quoted), as_text);
    }

    #[test]
    fn every_kept_fence_renders_as_text_whatever_its_info_string() {
        for opener in [
            "```mermaid",
            "``` mermaid",
            "```   MerMaid",
            "~~~\tmermaid",
            "```geojson",
            "~~~ math x",
            "````stl",
        ] {
            let body = draft_body(&format!("{opener}\ngraph TD\n{}", &opener[..3]));
            let quoted = body.split_once("\n\n").unwrap().1;
            let first = quoted.split('\n').next().unwrap();
            let fence = opener
                .chars()
                .take_while(|c| matches!(c, '`' | '~'))
                .count();
            assert_eq!(first, format!("> {}text", &opener[..fence]), "{opener:?}");
        }
    }

    #[test]
    fn the_note_cannot_break_out_of_code_to_reach_live_text() {
        for note in [
            "```\ncode\n  ```\nP",
            "```\ncode\n\t```\nP",
            "```\ncode\n   ```   \nP",
            " ```\ncode\n```\nP",
            "\t```\ncode\n```\nP",
            "````\n```\n````\nP",
            "~~~\n```\n~~~\nP",
            "```js `x`\nP\n```",
            "- ```\n  code\nP",
            "- ```\n  code\n  ```\nP",
            "> ```\n> P",
            "> ```\nP",
            "``a` P",
            "`a`` P",
            "``a` P `",
            "x `\n`P`",
            "> x `\n`P`",
            "- x `\n- `P`",
            "\\`P`",
            "\\\\`P`",
            "| a | b |\n| - | - |\n| `x|` `P` |",
            "para\n    P",
            "- a\n\n    P",
            "> a\n\n    P",
            "</code>P",
            "`a` </code>P",
            "`a`\n</code>P",
        ] {
            let note = note.replace('P', PAYLOAD);
            let body = draft_body(&note);
            assert!(!body.contains("<img"), "{note:?} broke out: {body}");
            assert!(!body.contains("[a]"), "{note:?} broke out: {body}");
            assert!(!body.contains("</code>"), "{note:?} broke out: {body}");
        }
    }

    #[test]
    fn an_unclosed_fence_ends_with_the_quote_and_the_cut_line_stays_outside() {
        let body = draft_body(&format!("```\n{}", "<b>\n".repeat(20_000)));
        let (quoted, cut) = body.rsplit_once("\n\n").unwrap();
        assert!(cut.starts_with("The note was cut"), "{cut}");
        assert!(quoted.lines().skip(2).all(|line| line.starts_with("> ")));
        assert!(body.chars().count() <= BODY_LIMIT);
    }

    #[test]
    fn task_lists_and_the_notes_own_quotes_render() {
        let note = "- [ ] todo\n\
                    - [x] done\n\
                    * [X] also\n\
                    1. [ ] numbered\n\
                    > quoted\n\
                    > > nested\n\
                    - [x](https://example.com)\n\
                    - [x]: https://example.com\n\
                    [ ] not a list\n\
                    a > b";
        let body = draft_body(note);
        let quoted = body.split_once("\n\n").unwrap().1;
        let lines: Vec<&str> = quoted.split('\n').collect();
        assert_eq!(
            lines[..6],
            [
                "> - [ ] todo",
                "> - [x] done",
                "> * [X] also",
                "> 1. [ ] numbered",
                "> > quoted",
                "> > > nested",
            ]
        );
        assert!(!quoted.contains("[x]("), "{quoted}");
        assert!(!quoted.contains("[x]:"), "{quoted}");
        assert!(quoted.contains("> &#91; &#93; not a list"), "{quoted}");
        assert!(quoted.contains("> a &gt; b"), "{quoted}");
        assert_eq!(render(quoted), note);
    }

    #[test]
    fn only_www_keeps_its_word_boundary_rule() {
        let body = draft_body("high-level, xwww.y, (https://example.com), xhttps://a and gh-4");
        assert!(body.contains("high-level, xwww.y, "), "{body}");
        assert!(body.contains("(https\u{200D}://"), "{body}");
        assert!(body.contains("xhttps\u{200D}://"), "{body}");
        assert!(body.contains("gh-\u{200D}4"), "{body}");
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
            "1https://example.com",
            "\u{e9}https://example.com",
            "\u{e9}GH-5",
            "1www.x.com",
            "\u{e9}www.x.com",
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
        let quoted = body.split_once("\n\n").unwrap().1;
        assert_eq!(render(quoted), note, "{quoted}");
        assert_eq!(decode(&quoted[2..]), note);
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

    fn env_gh() -> Pinned {
        Pinned::find("env", Some(std::ffi::OsStr::new("/usr/bin"))).unwrap()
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
            (&env_gh(), &workdir()),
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
            (&env_gh(), &workdir()),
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
            (&env_gh(), &workdir()),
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
        let gh = AgentGh::new(
            token_from(answer(0, TOKEN, ""), "i").unwrap(),
            &env_gh(),
            workdir(),
        )
        .unwrap();
        assert!(!format!("{gh:?}").contains(TOKEN));
    }
}
