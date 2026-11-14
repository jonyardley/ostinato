//! Checks that a pull request's description fills in "## Look at" and
//! "## Review".
//!
//! "Look at" says what a reviewer should check by hand; "Review" records
//! the code review before the owner's. A section counts as filled only when
//! it has at least one content line: a line that is not a sub-heading, a
//! code fence, punctuation alone, or a placeholder. A placeholder is a line
//! such as "Pending.", "TBD" or "Review pending", or any line that starts
//! with pending, not run, to be done, tbd or todo, so "Pending review by
//! Opus" and "Not run yet" hold a section's place without filling it. HTML
//! comments and the Claude Code attribution footer are ignored, and
//! headings inside code fences do not end a section. The same shape as the
//! Cockpit's PR description check.
//!
//! Three ways to run it: in CI, it reads the event GitHub hands the job
//! (`GITHUB_EVENT_PATH`); by hand, `ostinato-repo-tools pr-body [PR]` (or
//! `just pr-body`) checks the live description; and the ready hook calls
//! [`body_message`] before `gh pr ready`. Exit 0 passes, 1 fails with the
//! reason on standard error.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::process;

/// The sections every description must fill in.
pub const REQUIRED: [&str; 2] = ["Look at", "Review"];

/// Words that hold a section's place until the real text arrives, as their
/// letters only, so "To do", "to-do" and "T.B.D." all match. Matched
/// against whole lines, so real text that mentions one still counts.
const PLACEHOLDERS: &[&str] = &[
    "pending",
    "tbd",
    "tbc",
    "todo",
    "wip",
    "reviewpending",
    "pendingreview",
    "notyet",
    "notrun",
    "notrunyet",
    "tobedone",
];

/// The start of the Claude Code attribution footer.
const FOOTER: &str = "🤖 Generated with [Claude Code](";

/// How long gh may take to hand over a description.
const GH_LIMIT: Duration = Duration::from_secs(20);

fn is_footer(line: &str) -> bool {
    line.strip_prefix(FOOTER)
        .is_some_and(|rest| rest.trim_end().ends_with(')'))
}

fn is_fence(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("```") || line.starts_with("~~~")
}

/// One to six `#` and then a space: a Markdown heading.
fn is_sub_heading(line: &str) -> bool {
    let line = line.trim_start();
    let hashes = line.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes) && line.chars().nth(hashes).is_some_and(char::is_whitespace)
}

/// HTML comments removed, `<!--` to the next `-->`; an unclosed one stays.
fn strip_comments(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(open) = rest.find("<!--") {
        let after = rest.get(open + 4..).unwrap_or_default();
        let Some(close) = after.find("-->") else {
            break;
        };
        out.push_str(rest.get(..open).unwrap_or_default());
        rest = after.get(close + 3..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

fn letters(line: &str) -> String {
    line.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Leading list markers, quotes, emphasis and numbering removed.
fn strip_leading_markup(line: &str) -> &str {
    line.trim_start_matches(|c: char| {
        c.is_whitespace() || c.is_numeric() || "-*+>#.()[]_`~|:".contains(c)
    })
}

/// Whether `text` opens with `words`, separated by whitespace, and the last
/// ends a word.
fn opens_with(text: &str, words: &[&str]) -> bool {
    let mut rest = text;
    for (at, word) in words.iter().enumerate() {
        if at > 0 {
            let trimmed = rest.trim_start();
            if trimmed.len() == rest.len() {
                return false;
            }
            rest = trimmed;
        }
        match rest.strip_prefix(word) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    !rest.starts_with(is_word_char)
}

/// A line that opens with pending, not run, to be done, tbd or todo is a
/// placeholder whatever follows, so "Pending: high level code review" does
/// not count as a review.
fn opens_with_placeholder(line: &str) -> bool {
    let text = strip_leading_markup(line).to_lowercase();
    [
        &["pending"][..],
        &["not", "run"],
        &["to", "be", "done"],
        &["tbd"],
        &["todo"],
        &["to-do"],
    ]
    .iter()
    .any(|words| opens_with(&text, words))
}

/// True when the line only holds a section's place.
#[must_use]
pub fn is_placeholder_line(line: &str) -> bool {
    PLACEHOLDERS.contains(&letters(line).as_str()) || opens_with_placeholder(line)
}

/// True when the line says something: not a fence, punctuation alone or a
/// placeholder, and outside a code fence not a sub-heading either.
#[must_use]
pub fn is_content_line(line: &str, fenced: bool) -> bool {
    if is_fence(line) || (!fenced && is_sub_heading(line)) {
        return false;
    }
    if !line.chars().any(char::is_alphanumeric) {
        return false;
    }
    !is_placeholder_line(line)
}

/// True when a section's text has at least one content line.
#[must_use]
pub fn is_filled(text: &str) -> bool {
    let mut fenced = false;
    for line in text.split('\n') {
        if is_fence(line) {
            fenced = !fenced;
        } else if is_content_line(line, fenced) {
            return true;
        }
    }
    false
}

/// The body's lines with comments and the footer gone, each flagged when
/// it is a real "## " heading rather than one inside a fence.
fn lines(body: &str) -> Vec<(String, bool)> {
    let mut fenced = false;
    let mut out = Vec::new();
    for text in strip_comments(body).split('\n') {
        if is_footer(text) {
            continue;
        }
        if is_fence(text) {
            fenced = !fenced;
        }
        out.push((text.to_owned(), !fenced && text.starts_with("## ")));
    }
    out
}

/// The required sections that are absent, empty or only placeholders.
#[must_use]
pub fn missing_sections(body: &str) -> Vec<&'static str> {
    let lines = lines(body);
    let mut missing = Vec::new();
    for name in REQUIRED {
        let heading = format!("## {name}");
        let Some(at) = lines
            .iter()
            .position(|(text, real)| *real && text.trim() == heading)
        else {
            missing.push(name);
            continue;
        };
        let rest = lines.get(at + 1..).unwrap_or_default();
        let end = rest
            .iter()
            .position(|(_, real)| *real)
            .unwrap_or(rest.len());
        let text = rest
            .get(..end)
            .unwrap_or_default()
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !is_filled(&text) {
            missing.push(name);
        }
    }
    missing
}

/// The message to fail with, or `None` to pass.
#[must_use]
pub fn body_message(body: &str) -> Option<String> {
    let missing = missing_sections(body);
    if missing.is_empty() {
        return None;
    }
    let names = missing
        .iter()
        .map(|m| format!("\"## {m}\""))
        .collect::<Vec<_>>()
        .join(" and ");
    let noun = if missing.len() == 1 {
        "section"
    } else {
        "sections"
    };
    Some(format!(
        "pr-body: fill in the PR description's {names} {noun}."
    ))
}

/// The same for a `pull_request` event; an odd payload fails cleanly.
#[must_use]
pub fn check_event(event: &Value) -> Option<String> {
    let body = event
        .get("pull_request")
        .and_then(|pr| pr.get("body"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    body_message(body)
}

/// The PR's live description through gh, capped at 20 seconds so a stalled
/// gh fails here. An empty `pr` or `repo` is left out, as gh's own default.
///
/// # Errors
///
/// A message when gh cannot run, times out or fails.
pub fn fetch_body(
    pr: Option<&str>,
    cwd: Option<&Path>,
    repo: Option<&str>,
) -> Result<String, String> {
    let mut command = Command::new("gh");
    command.args(["pr", "view"]);
    if let Some(pr) = pr.filter(|p| !p.is_empty()) {
        command.arg(pr);
    }
    if let Some(repo) = repo.filter(|r| !r.is_empty()) {
        command.args(["-R", repo]);
    }
    command.args(["--json", "body", "--jq", ".body"]);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let out = process::run(&mut command, GH_LIMIT)?;
    if out.code != Some(0) {
        let stderr = out.stderr.trim();
        return Err(if stderr.is_empty() {
            match out.code {
                Some(code) => format!("gh exited {code}"),
                None => "gh was ended by a signal".to_owned(),
            }
        } else {
            stderr.to_owned()
        });
    }
    Ok(out.stdout)
}

/// `pr-body [PR]`: checks the event CI hands over in `GITHUB_EVENT_PATH`,
/// or else the live description of `pr` (the current branch's when none).
/// Returns the exit code.
#[must_use]
pub fn main(pr: Option<&str>) -> u8 {
    let event_path = std::env::var_os("GITHUB_EVENT_PATH").filter(|p| !p.is_empty());
    let message = if let Some(path) = &event_path {
        let event = std::fs::read_to_string(path)
            .map_err(|err| err.to_string())
            .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|err| err.to_string()));
        match event {
            Ok(event) => check_event(&event),
            Err(err) => {
                eprintln!(
                    "pr-body: could not read the event at {}. {err}",
                    Path::new(path).display()
                );
                return 1;
            }
        }
    } else {
        match fetch_body(pr, None, None) {
            Ok(body) => body_message(&body),
            Err(err) => {
                eprintln!("pr-body: could not read the PR description. {err}");
                return 1;
            }
        }
    };
    if let Some(message) = message {
        eprintln!("{message}");
        return 1;
    }
    if event_path.is_none() {
        println!("pr-body: both required sections are filled in.");
    }
    0
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const FOOTER_LINE: &str = "🤖 Generated with [Claude Code](https://claude.com/claude-code)";

    pub fn filled() -> String {
        format!(
            "## What changed\n\nStubs.\n\n## Look at\n\nThe help text of osti write.\n\n\
             ## Review\n\nCode review high by a fresh Opus agent: two findings, both fixed.\n\n\
             {FOOTER_LINE}\n"
        )
    }

    pub fn empty_review() -> String {
        filled().replace(
            "Code review high by a fresh Opus agent: two findings, both fixed.",
            "pending: high level code review by a fresh Opus agent",
        )
    }

    fn section(text: &str) -> String {
        format!("## Look at\n\n{text}\n\n## Review\n\nNo findings.\n")
    }

    #[test]
    fn filled_sections_pass() {
        assert_eq!(body_message(&filled()), None);
    }

    #[test]
    fn missing_section_fails() {
        let body = filled().replace("## Look at", "## Notes");
        assert_eq!(missing_sections(&body), ["Look at"]);
    }

    #[test]
    fn comment_only_section_fails() {
        let body = "## Look at\n\n<!-- Required. -->\n\n## Review\n\nNo findings.\n";
        assert_eq!(missing_sections(body), ["Look at"]);
    }

    #[test]
    fn placeholders_fail() {
        for word in [
            "Pending.",
            "- **TBD**",
            "> to-do",
            "(wip)",
            "Review pending",
        ] {
            assert_eq!(missing_sections(&section(word)), ["Look at"], "{word}");
        }
    }

    #[test]
    fn pending_text_is_not_filled() {
        for text in [
            "pending: high level code review by a fresh Opus agent",
            "Pending review by Opus",
            "Not run yet",
            "To be done",
            "TODO: write this",
            "TBD once CI is green",
            "- [ ] Pending",
            "1. pending",
            "**Not run** until the lane lands",
            "-",
            "...",
            "---",
            "### A sub-heading\n\n```\n```",
            "Pending.\n\n- TBD\n\n...",
        ] {
            assert_eq!(missing_sections(&section(text)), ["Look at"], "{text}");
        }
    }

    #[test]
    fn this_prs_own_old_review_text_fails() {
        assert_eq!(missing_sections(&empty_review()), ["Review"]);
    }

    #[test]
    fn real_text_passes() {
        for text in [
            "No findings.",
            "Nothing to run by hand.",
            "Run `osti write --help` and read the flags.",
            "The review found one pending question, answered in the comments.",
            "To do this by hand, run osti write --help.",
            "Pending.\n\nCode review high: no findings.",
            "```\ncargo run -q -- guard\n```",
        ] {
            assert_eq!(
                missing_sections(&section(text)),
                Vec::<&str>::new(),
                "{text}"
            );
        }
    }

    #[test]
    fn footer_alone_is_empty() {
        let body = format!("## Look at\n\nThe help text.\n\n## Review\n\n{FOOTER_LINE}\n");
        assert_eq!(missing_sections(&body), ["Review"]);
    }

    #[test]
    fn fenced_heading_does_not_end_a_section() {
        let body = "## Look at\n\n```\n## Review\n```\n";
        assert_eq!(missing_sections(body), ["Review"]);
    }

    #[test]
    fn odd_event_fails_cleanly() {
        assert!(check_event(&Value::Null).is_some());
        assert!(check_event(&serde_json::json!({"pull_request": {"body": null}})).is_some());
        assert_eq!(
            check_event(&serde_json::json!({"pull_request": {"body": filled()}})),
            None
        );
    }

    #[test]
    fn windows_line_endings_still_count() {
        let body = filled().replace('\n', "\r\n");
        assert_eq!(body_message(&body), None);
    }

    #[test]
    fn both_missing_names_both() {
        assert_eq!(
            body_message("nothing here").as_deref(),
            Some(
                "pr-body: fill in the PR description's \"## Look at\" and \"## Review\" sections."
            )
        );
    }
}
