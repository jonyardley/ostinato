//! Whether an issue is ready to build, by every rule in docs/loop.md,
//! "Ready", and what osti says on an issue that is not.

use serde_json::Value;

use crate::trust::{self, IssueFacts, Untrusted};

/// The project settings the rules read.
#[derive(Debug, Clone, Copy)]
pub struct Rules<'a> {
    pub owner: &'a str,
    pub agent: &'a str,
    pub ready: &'a str,
    pub needs_owner: &'a str,
    pub sections: &'a [String],
    pub screen_paths: &'a [String],
}

impl<'a> Rules<'a> {
    #[must_use]
    pub fn of(settings: &'a ostinato_project::Settings) -> Self {
        Self {
            owner: &settings.owner,
            agent: &settings.agent,
            ready: &settings.labels.ready,
            needs_owner: &settings.labels.needs_owner,
            sections: &settings.plan.sections,
            screen_paths: &settings.plan.screen_paths,
        }
    }
}

/// What the rules read beyond [`IssueFacts`]: the issues that block this
/// one, as `#N` or `owner/repo#N` with whether each is open, the comments,
/// oldest first, the changes to labels and blockers, and the issue's
/// merged loop pull requests, as `#N`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extra {
    pub blockers: Vec<(String, bool)>,
    pub comments: Vec<(Option<String>, String)>,
    pub changes: Vec<Change>,
    pub merged: Vec<String>,
}

/// A label removed, or a blocker unlinked, by whom and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub what: Changed,
    pub by: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changed {
    Unlabelled(String),
    Unlinked(String),
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotReady {
    #[error("{0}")]
    Untrusted(Untrusted),
    #[error("its plan has no {0} section")]
    NoSection(String),
    #[error("its plan's {0} section has nothing under it")]
    EmptySection(String),
    #[error(
        "it changes a screen (its Files section names a path matching {0}), so its plan needs \
         a Design section linking the chosen mockup"
    )]
    NoDesign(String),
    #[error("it is blocked by {0}, still open")]
    Blocked(String),
    #[error("its loop pull request {0} already merged, so its work is done")]
    Merged(String),
    #[error(
        "its body is loop lessons osti filed from an agent's retro, not a plan; the owner \
         should write a new issue from it"
    )]
    RetroLessons,
    #[error("it carries the {0} label, so it waits for the owner")]
    NeedsOwner(String),
    #[error("{what} by {by} after the {label} label was added, and only the owner may do that")]
    ChangedBy {
        what: String,
        by: String,
        label: String,
    },
}

/// What osti does on the issue about the rules it fails.
#[derive(Debug, PartialEq, Eq)]
pub enum Tell {
    /// Closed or not labelled: not asked for, so nothing to say.
    Silent,
    /// The agent's newest comment already says the same.
    AlreadySaid,
    Post(String),
}

/// Every rule the issue fails; none when it is ready.
#[must_use]
pub fn check(facts: &IssueFacts, plan: &str, extra: &Extra, rules: &Rules<'_>) -> Vec<NotReady> {
    let mut failed: Vec<NotReady> = trust::failures(facts, rules.owner, rules.agent, rules.ready)
        .into_iter()
        .map(NotReady::Untrusted)
        .collect();
    if crate::retro::is_lessons(plan) {
        failed.push(NotReady::RetroLessons);
    }
    let sections = sections(plan);
    let section = |name: &str| sections.iter().find(|found| same(&found.title, name));
    for name in rules.sections {
        match section(name) {
            None => failed.push(NotReady::NoSection(name.clone())),
            Some(found) if !found.filled => {
                failed.push(NotReady::EmptySection(name.clone()));
            }
            Some(_) => {}
        }
    }
    let files = section("Files").map_or("", |found| found.body.as_str());
    let screen = paths(files)
        .iter()
        .find_map(|path| rules.screen_paths.iter().find(|glob| matches(glob, path)));
    let linked = section("Design").is_some_and(|found| linked(&found.body));
    if let Some(glob) = screen
        && !linked
    {
        failed.push(NotReady::NoDesign(glob.clone()));
    }
    let open: Vec<&str> = extra
        .blockers
        .iter()
        .filter(|(_, open)| *open)
        .map(|(key, _)| key.as_str())
        .collect();
    if !open.is_empty() {
        failed.push(NotReady::Blocked(open.join(", ")));
    }
    if !extra.merged.is_empty() {
        failed.push(NotReady::Merged(extra.merged.join(", ")));
    }
    if facts
        .labels
        .iter()
        .any(|name| same(name, rules.needs_owner))
    {
        failed.push(NotReady::NeedsOwner(rules.needs_owner.to_owned()));
    }
    let labelled = labelled_at(facts, rules.ready);
    for change in &extra.changes {
        let by_owner = change.by.as_deref().is_some_and(|by| same(by, rules.owner));
        if change.at.as_str() <= labelled || by_owner {
            continue;
        }
        let what = match &change.what {
            Changed::Unlabelled(name) if same(name, rules.needs_owner) => {
                format!("the {name} label was removed")
            }
            Changed::Unlabelled(_) => continue,
            Changed::Unlinked(key) => format!("blocker {key} was unlinked"),
        };
        failed.push(NotReady::ChangedBy {
            what,
            by: change
                .by
                .clone()
                .unwrap_or_else(|| "someone GitHub does not name".to_owned()),
            label: rules.ready.to_owned(),
        });
    }
    failed
}

/// What osti prints for issue `issue` failing `failed`.
#[must_use]
pub fn said(issue: u64, failed: &[NotReady]) -> String {
    let untrusted = failed
        .iter()
        .any(|f| matches!(f, NotReady::Untrusted(_) | NotReady::ChangedBy { .. }));
    let list: Vec<String> = failed.iter().map(ToString::to_string).collect();
    if untrusted {
        format!(
            "#{issue} is not trusted to brief the builder: {}",
            list.join("; ")
        )
    } else {
        format!("#{issue} is not ready: {}", list.join("; "))
    }
}

/// Whether to comment, and with what: once per list of failures, plan
/// edit and ready label.
#[must_use]
pub fn tell(facts: &IssueFacts, failed: &[NotReady], extra: &Extra, rules: &Rules<'_>) -> Tell {
    let unasked = failed.iter().any(|f| {
        matches!(
            f,
            NotReady::Untrusted(Untrusted::Closed | Untrusted::NotLabelled(_))
        )
    });
    if unasked || failed.is_empty() {
        return Tell::Silent;
    }
    let mark = format!("{MARK}{:016x} -->", fingerprint(facts, failed, rules.ready));
    let newest = extra.comments.iter().rev().find(|(by, body)| {
        by.as_deref().is_some_and(|by| same(by, rules.agent)) && body.contains(MARK)
    });
    if newest.is_some_and(|(_, body)| body.contains(&mark)) {
        return Tell::AlreadySaid;
    }
    let list: Vec<String> = failed.iter().map(|f| format!("- {f}")).collect();
    Tell::Post(format!(
        "osti did not start this issue, because it is not ready:\n\n{}\n\nosti says this \
         once, and again only when the plan or the {} label changes.\n\n{mark}",
        list.join("\n"),
        rules.ready
    ))
}

const MARK: &str = "<!-- osti not-ready ";

/// The newest time anyone added the ready label, or none.
fn labelled_at<'a>(facts: &'a IssueFacts, ready: &str) -> &'a str {
    facts
        .labelled
        .iter()
        .filter(|e| e.label.as_deref().is_some_and(|name| same(name, ready)))
        .filter_map(|e| e.at.as_deref())
        .max()
        .unwrap_or_default()
}

/// FNV-1a over the failures, the body's last edit and the newest ready
/// label, so it stays the same across Rust versions, unlike std's hasher.
fn fingerprint(facts: &IssueFacts, failed: &[NotReady], ready: &str) -> u64 {
    let edited = std::iter::once(facts.written.at.as_str())
        .chain(facts.edits.iter().map(|e| e.at.as_str()))
        .chain(facts.edited_at.as_deref())
        .max()
        .unwrap_or_default();
    let labelled = labelled_at(facts, ready);
    let mut text: Vec<String> = failed.iter().map(ToString::to_string).collect();
    text.extend([edited.to_owned(), labelled.to_owned()]);
    text.join("\n")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, b| {
            (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Reads the blockers and comments from GitHub's answer for an issue in `repo`.
///
/// # Errors
///
/// Text saying what the answer lacks, or that GitHub gave only part of
/// the blockers.
pub fn extra(json: &str, repo: &str) -> Result<Extra, String> {
    let all: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let issue = all
        .pointer("/data/repository/issue")
        .ok_or("GitHub's answer has no issue")?;
    let list = |path: &str| {
        issue
            .pointer(path)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("GitHub's answer has no {path}"))
    };
    let text = |v: &Value, path: &str| {
        v.pointer(path)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("GitHub's answer has no {path}"))
    };
    let whole = |path: &str, what: &str| -> Result<&Vec<Value>, String> {
        let nodes = list(&format!("{path}/nodes"))?;
        let total = issue
            .pointer(&format!("{path}/totalCount"))
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("GitHub's answer has no {path}/totalCount"))?;
        if u64::try_from(nodes.len()).map_err(|err| err.to_string())? < total {
            return Err(format!(
                "GitHub gave {} of the issue's {total} {what}; the rest cannot be checked",
                nodes.len()
            ));
        }
        Ok(nodes)
    };
    let key = |node: &Value| -> Result<String, String> {
        let number = node
            .pointer("/number")
            .and_then(Value::as_u64)
            .ok_or("GitHub's answer has no /number for a blocker")?;
        let from = text(node, "/repository/nameWithOwner")?;
        Ok(if same(&from, repo) {
            format!("#{number}")
        } else {
            format!("{from}#{number}")
        })
    };
    let change = |node: &Value, what: Changed| -> Result<Change, String> {
        Ok(Change {
            what,
            by: text(node, "/actor/login").ok(),
            at: text(node, "/createdAt")?,
        })
    };
    let mut blockers = Vec::new();
    let mut changes = Vec::new();
    for node in whole("/blockedBy", "blockers")? {
        let key = key(node)?;
        let open = text(node, "/state")? == "OPEN";
        blockers.push((key, open));
    }
    for node in whole("/changes", "label removals and blocker unlinks")? {
        let what = match node.pointer("/__typename").and_then(Value::as_str) {
            Some("UnlabeledEvent") => Changed::Unlabelled(text(node, "/label/name")?),
            Some("BlockedByRemovedEvent") => Changed::Unlinked(
                match node.pointer("/blockingIssue").filter(|n| n.is_object()) {
                    Some(blocker) => key(blocker)?,
                    None => "an issue GitHub does not show".to_owned(),
                },
            ),
            Some(other) => return Err(format!("GitHub gave a {other} among the changes")),
            None => return Err("GitHub gave a change with no __typename".into()),
        };
        changes.push(change(node, what)?);
    }
    let comments = list("/comments/nodes")?
        .iter()
        .map(|c| Ok((text(c, "/author/login").ok(), text(c, "/body")?)))
        .collect::<Result<_, String>>()?;
    Ok(Extra {
        blockers,
        comments,
        changes,
        merged: Vec::new(),
    })
}

/// How many top-level list items the plan's "Done looks like" section
/// holds: its `-`, `*`, `+` or numbered items at the least indent there,
/// so a nested item is part of the one above it.
#[must_use]
pub fn done_lines(plan: &str) -> usize {
    let sections = sections(plan);
    let Some(done) = sections
        .iter()
        .find(|found| same(&found.title, "Done looks like"))
    else {
        return 0;
    };
    let items: Vec<usize> = done
        .body
        .lines()
        .filter(|line| list_item(line))
        .map(indent)
        .collect();
    let Some(top) = items.iter().min() else {
        return 0;
    };
    items.iter().filter(|at| *at == top).count()
}

/// Whether `line` starts a Markdown list item.
fn list_item(line: &str) -> bool {
    let text = line.trim_start();
    let spaced = |rest: &str| rest.is_empty() || rest.starts_with([' ', '\t']);
    if let Some(rest) = text.strip_prefix(['-', '*', '+']) {
        return spaced(rest);
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    (1..=9).contains(&digits)
        && text
            .get(digits..)
            .and_then(|rest| rest.strip_prefix(['.', ')']))
            .is_some_and(spaced)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// A plan heading's title, the text under it down to the next heading
/// at its level or above (without the headings between, fence lines and
/// HTML comments), and whether that text holds anything.
struct Section {
    title: String,
    body: String,
    filled: bool,
}

enum Line {
    Heading(usize, String),
    Fence,
    Text(String),
}

fn sections(plan: &str) -> Vec<Section> {
    let lines = read(plan);
    let heads: Vec<(usize, usize, &str)> = lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| match line {
            Line::Heading(level, title) => Some((at, *level, title.as_str())),
            _ => None,
        })
        .collect();
    heads
        .iter()
        .enumerate()
        .map(|(i, &(at, level, title))| {
            let end = heads
                .iter()
                .skip(i.saturating_add(1))
                .find(|(_, deeper, _)| *deeper <= level)
                .map_or(lines.len(), |(end, _, _)| *end);
            let body = lines
                .iter()
                .take(end)
                .skip(at.saturating_add(1))
                .filter_map(|line| match line {
                    Line::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            Section {
                title: title.to_owned(),
                filled: !body.trim().is_empty(),
                body,
            }
        })
        .collect()
}

/// Each line of the plan as the rules read it: fenced code is text,
/// never a heading, and HTML comments are left out.
fn read(plan: &str) -> Vec<Line> {
    let mut fence: Option<(char, usize)> = None;
    let mut comment = false;
    let mut out = Vec::new();
    for line in plan.lines() {
        if let Some((mark, len)) = fence {
            if closes(line, mark, len) {
                fence = None;
                out.push(Line::Fence);
            } else {
                out.push(Line::Text(line.to_owned()));
            }
            continue;
        }
        if !comment && let Some(open) = opens(line) {
            fence = Some(open);
            out.push(Line::Fence);
            continue;
        }
        let (text, inside) = uncommented(line, comment);
        comment = inside;
        out.push(match heading(&text) {
            Some((level, title)) => Line::Heading(level, title.to_owned()),
            None => Line::Text(text),
        });
    }
    out
}

/// The line without its HTML comments, and whether a comment is still open
/// at its end. A `<!--` inside an inline code span opens nothing.
fn uncommented(line: &str, mut inside: bool) -> (String, bool) {
    let mut out = String::new();
    let mut rest = line;
    while !rest.is_empty() {
        if inside {
            let Some(at) = rest.find("-->") else {
                return (out, true);
            };
            rest = rest.get(at.saturating_add(3)..).unwrap_or_default();
            inside = false;
        } else if rest.starts_with("<!--") {
            rest = rest.get(4..).unwrap_or_default();
            inside = true;
        } else if rest.starts_with('`') {
            let span = code_span(rest);
            out.push_str(rest.get(..span).unwrap_or_default());
            rest = rest.get(span..).unwrap_or_default();
        } else {
            let next = rest
                .char_indices()
                .skip(1)
                .find(|&(_, c)| matches!(c, '`' | '<'))
                .map_or(rest.len(), |(at, _)| at);
            out.push_str(rest.get(..next).unwrap_or_default());
            rest = rest.get(next..).unwrap_or_default();
        }
    }
    (out, inside)
}

/// How many bytes the backtick run at the start of `text` covers: the whole
/// code span when a run of the same length closes it on this line, else the
/// run alone.
fn code_span(text: &str) -> usize {
    let open = text.bytes().take_while(|&b| b == b'`').count();
    let mut at = open;
    while let Some(found) = text.get(at..).and_then(|rest| rest.find('`')) {
        let start = at.saturating_add(found);
        let run = text
            .get(start..)
            .map_or(0, |rest| rest.bytes().take_while(|&b| b == b'`').count());
        at = start.saturating_add(run);
        if run == open {
            return at;
        }
    }
    open
}

/// How far the line is indented, a tab counting to the next multiple of four.
fn indent(line: &str) -> usize {
    let mut width = 0usize;
    for c in line.chars() {
        match c {
            ' ' => width = width.saturating_add(1),
            '\t' => width = width.saturating_add(4).saturating_sub(width % 4),
            _ => break,
        }
    }
    width
}

/// The fence character and length a line opens a fenced block with.
pub(crate) fn opens(line: &str) -> Option<(char, usize)> {
    if indent(line) >= 4 {
        return None;
    }
    let trimmed = line.trim_start();
    let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = trimmed.chars().take_while(|&c| c == mark).count();
    let info = trimmed.get(len..).unwrap_or_default();
    (len >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, len))
}

pub(crate) fn closes(line: &str, mark: char, len: usize) -> bool {
    let trimmed = line.trim();
    indent(line) < 4 && trimmed.chars().count() >= len && trimmed.chars().all(|c| c == mark)
}

/// A Markdown heading's level and title; setext headings are not read.
pub(crate) fn heading(line: &str) -> Option<(usize, &str)> {
    if indent(line) >= 4 {
        return None;
    }
    let line = line.trim_start();
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = line.get(level..)?;
    let spaced = rest.is_empty() || rest.starts_with([' ', '\t']);
    (1..=6).contains(&level).then_some(())?;
    spaced.then(|| (level, rest.trim().trim_end_matches('#').trim()))
}

/// Whether the text holds a web link: http:// or https:// and more.
fn linked(text: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        text.match_indices(scheme).any(|(at, _)| {
            text.get(at.saturating_add(scheme.len())..)
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| !c.is_whitespace())
        })
    })
}

/// The words in the Files section that could be paths, without the
/// Markdown and punctuation around them, a link's text, or a `:line` or
/// `#anchor` after them.
fn paths(files: &str) -> Vec<String> {
    files
        .replace("](", " ")
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|word| {
            let word = word.trim_matches(|c: char| "`*\"'()[]<>;:".contains(c));
            word.split(['#', ':'])
                .next()
                .unwrap_or_default()
                .trim_end_matches('.')
                .to_owned()
        })
        .filter(|word| word.len() > 1)
        .collect()
}

/// Whether `path` matches `glob`: `**` any run of characters, `*` and `?`
/// any within one folder. `dir/**` also matches `dir` itself.
fn matches(glob: &str, path: &str) -> bool {
    fn from(glob: &[u8], path: &[u8]) -> bool {
        match glob {
            [] => path.is_empty(),
            [b'*', b'*', b'/', rest @ ..] => {
                from(rest, path)
                    || (0..path.len()).any(|i| {
                        path.get(i) == Some(&b'/')
                            && path.get(i + 1..).is_some_and(|tail| from(rest, tail))
                    })
            }
            [b'*', b'*', rest @ ..] => {
                (0..=path.len()).any(|i| path.get(i..).is_some_and(|tail| from(rest, tail)))
            }
            [b'*', rest @ ..] => {
                for i in 0..=path.len() {
                    if path.get(i..).is_some_and(|tail| from(rest, tail)) {
                        return true;
                    }
                    if path.get(i) == Some(&b'/') {
                        return false;
                    }
                }
                false
            }
            [b'?', rest @ ..] => match path {
                [c, tail @ ..] => *c != b'/' && from(rest, tail),
                [] => false,
            },
            [c, rest @ ..] => match path {
                [p, tail @ ..] => p == c && from(rest, tail),
                [] => false,
            },
        }
    }
    let path = path.trim_start_matches("./");
    from(glob.as_bytes(), path.as_bytes()) || from(glob.as_bytes(), format!("{path}/").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::{Act, Labelled};

    const NONE: [&str; 0] = [];

    const PLAN: &str = "## Done looks like\n\n- It works.\n\n## Files\n\n- `crates/x/src/lib.rs`\n\n\
                        ## Tests\n\nOne per rule.\n";

    fn facts() -> IssueFacts {
        IssueFacts {
            open: true,
            written: Act {
                by: Some("owner".into()),
                at: "2026-11-27T09:00:00Z".into(),
            },
            edited_at: None,
            edits: Vec::new(),
            renamed: Vec::new(),
            labels: vec!["ready".into()],
            labelled: vec![label("owner", "12:00")],
        }
    }

    fn label(by: &str, at: &str) -> Labelled {
        Labelled {
            label: Some("ready".into()),
            by: Some(by.into()),
            at: Some(format!("2026-11-27T{at}:00Z")),
        }
    }

    fn with<T>(f: impl FnOnce(&Rules<'_>) -> T) -> T {
        let sections = ["Done looks like", "Files", "Tests"].map(String::from);
        let screens = ["widget/**", "setup/*.swift"].map(String::from);
        f(&Rules {
            owner: "owner",
            agent: "agent",
            ready: "ready",
            needs_owner: "needs-owner",
            sections: &sections,
            screen_paths: &screens,
        })
    }

    fn failed(facts: &IssueFacts, plan: &str, extra: &Extra) -> Vec<String> {
        with(|rules| check(facts, plan, extra, rules))
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn files(paths: &str, design: &str) -> String {
        PLAN.replace("- `crates/x/src/lib.rs`", paths) + design
    }

    #[test]
    fn a_trusted_plan_with_every_section_and_no_open_blocker_is_ready() {
        let mut agent = facts();
        agent.written.by = Some("Agent".into());
        let mut edited = facts();
        edited.edited_at = Some("2026-11-27T11:00:00Z".into());
        let closed = Extra {
            blockers: vec![("#2700".into(), false)],
            ..Extra::default()
        };
        for f in [facts(), agent, edited] {
            assert_eq!(failed(&f, PLAN, &closed), NONE, "{f:?}");
        }
        let nested = PLAN.replace("One per rule.", "### Unit\n\nOne per rule.");
        assert_eq!(failed(&facts(), &nested, &Extra::default()), NONE);
        let plain = "## done LOOKS like ##\n\nyes\n## Files\nx\n## Tests\ny";
        assert_eq!(failed(&facts(), plain, &Extra::default()), NONE);
    }

    #[test]
    fn a_missing_or_empty_section_is_named() {
        let empty = PLAN.replace("One per rule.\n", "");
        let fenced = PLAN.replace("## Tests\n\nOne per rule.", "```\n## Tests\n```");
        let only_heading = PLAN.replace("One per rule.", "### Later\n");
        for (plan, want) in [
            (
                PLAN.replace("## Tests", "Tests"),
                "its plan has no Tests section",
            ),
            (empty, "its plan's Tests section has nothing under it"),
            (fenced, "its plan has no Tests section"),
            (
                only_heading,
                "its plan's Tests section has nothing under it",
            ),
        ] {
            assert_eq!(failed(&facts(), &plan, &Extra::default()), [want], "{plan}");
        }
    }

    #[test]
    fn a_retro_lessons_issue_is_refused_as_a_plan() {
        let body = format!(
            "\n {}\n\n{PLAN}",
            crate::retro::lessons_lead("jonyardley/hdn", 7)
        );
        assert_eq!(
            failed(&facts(), &body, &Extra::default()),
            [
                "its body is loop lessons osti filed from an agent's retro, not a plan; the owner \
                 should write a new issue from it"
            ]
        );
        let quoted = format!("{PLAN}\n{}", crate::retro::lessons_lead("a/b", 1));
        assert_eq!(failed(&facts(), &quoted, &Extra::default()), NONE);
    }

    #[test]
    fn a_screen_plan_needs_a_design_section_with_a_link() {
        let screen = "it changes a screen (its Files section names a path matching widget/**), so \
                      its plan needs a Design section linking the chosen mockup";
        let none = Extra::default();
        for design in ["", "\n## Design\n\nApproved on 2 Nov, canvas to follow.\n"] {
            let plan = files("- `widget/Today.swift`", design);
            assert_eq!(failed(&facts(), &plan, &none), [screen], "{design}");
        }
        let linked = files(
            "- widget/Today.swift,",
            "\n## Design\n\nhttps://claude.ai/design/p/abc\n",
        );
        assert_eq!(failed(&facts(), &linked, &none), NONE);
        for other in [
            "- setup/deep/Form.swift",
            "- docs/widget/x.md",
            "- `crates/x`",
        ] {
            assert_eq!(failed(&facts(), &files(other, ""), &none), NONE, "{other}");
        }
        let outside = PLAN.replace("One per rule.", "Not widget/Today.swift.");
        assert_eq!(failed(&facts(), &outside, &none), NONE);
        assert_eq!(failed(&facts(), &files("**widget**", ""), &none), [screen]);
    }

    #[test]
    fn an_open_blocker_or_the_needs_owner_label_is_not_ready() {
        let blocked = Extra {
            blockers: vec![
                ("#2810".into(), true),
                ("#2700".into(), false),
                ("other/repo#3".into(), true),
            ],
            ..Extra::default()
        };
        assert_eq!(
            failed(&facts(), PLAN, &blocked),
            ["it is blocked by #2810, other/repo#3, still open"]
        );
        let mut parked = facts();
        parked.labels.push("Needs-Owner".into());
        assert_eq!(
            failed(&parked, PLAN, &Extra::default()),
            ["it carries the needs-owner label, so it waits for the owner"]
        );
    }

    #[test]
    fn every_failure_is_listed_and_said_together() {
        let mut f = facts();
        f.edited_at = Some("2026-11-27T13:00:00Z".into());
        f.labelled.push(label("agent", "14:00"));
        let blocked = Extra {
            blockers: vec![("#2810".into(), true)],
            ..Extra::default()
        };
        let all = with(|rules| check(&f, "## Files\n\nx", &blocked, rules));
        assert_eq!(
            said(7, &all),
            "#7 is not trusted to brief the builder: the ready label was last added by agent, \
             and only the owner's label counts; its plan has no Done looks like section; its \
             plan has no Tests section; it is blocked by #2810, still open"
        );
        assert_eq!(
            said(7, &all[3..]),
            "#7 is not ready: it is blocked by #2810, still open"
        );
    }

    fn told(f: &IssueFacts, comments: &[(&str, &str)]) -> Tell {
        let extra = Extra {
            blockers: vec![("#2810".into(), true)],
            comments: comments
                .iter()
                .map(|(by, body)| {
                    (
                        (!by.is_empty()).then(|| (*by).to_owned()),
                        (*body).to_owned(),
                    )
                })
                .collect(),
            ..Extra::default()
        };
        with(|rules| tell(f, &check(f, PLAN, &extra, rules), &extra, rules))
    }

    #[test]
    fn the_comment_is_said_once_until_the_plan_or_label_changes() {
        let Tell::Post(first) = told(&facts(), &[]) else {
            panic!("no comment")
        };
        assert!(
            first.contains("- it is blocked by #2810, still open\n"),
            "{first}"
        );
        assert!(first.ends_with(" -->"), "{first}");
        assert_eq!(told(&facts(), &[("agent", &first)]), Tell::AlreadySaid);
        assert_eq!(
            told(&facts(), &[("agent", &first), ("owner", "Soon.")]),
            Tell::AlreadySaid
        );
        for forged in ["stranger", "", "owner"] {
            assert_eq!(
                told(&facts(), &[(forged, &first)]),
                Tell::Post(first.clone())
            );
        }
        assert_eq!(
            told(&facts(), &[("agent", &first), ("agent", "Parked.")]),
            Tell::AlreadySaid
        );
        let older = "<!-- osti not-ready 0000000000000000 -->";
        assert_eq!(
            told(&facts(), &[("agent", &first), ("agent", older)]),
            Tell::Post(first.clone())
        );
        let mut relabelled = facts();
        relabelled.labelled.push(label("owner", "15:00"));
        let mut edited = facts();
        edited.edited_at = Some("2026-11-27T10:00:00Z".into());
        for changed in [relabelled, edited] {
            let again = told(&changed, &[("agent", &first)]);
            assert!(
                matches!(&again, Tell::Post(text) if *text != first),
                "{again:?}"
            );
        }
    }

    #[test]
    fn a_closed_or_unlabelled_issue_gets_no_comment() {
        let mut closed = facts();
        closed.open = false;
        let mut unlabelled = facts();
        unlabelled.labels.clear();
        for f in [closed, unlabelled] {
            assert_eq!(told(&f, &[]), Tell::Silent);
        }
        let ready = facts();
        let none = with(|rules| tell(&ready, &[], &Extra::default(), rules));
        assert_eq!(none, Tell::Silent);
    }

    #[test]
    fn globs_match_within_or_across_folders() {
        for (glob, path, want) in [
            ("widget/**", "widget/a/b.swift", true),
            ("widget/**", "widget", true),
            ("widget/**", "widgets/a", false),
            ("**/View.swift", "View.swift", true),
            ("**/View.swift", "a/b/View.swift", true),
            ("**/View.swift", "a/bView.swift", false),
            ("setup/*.swift", "setup/A.swift", true),
            ("setup/*.swift", "setup/a/A.swift", false),
            ("a?c", "abc", true),
            ("a?c", "a/c", false),
            ("ios/**/Views/*", "./ios/App/Views/Today.swift", true),
        ] {
            assert_eq!(matches(glob, path), want, "{glob} {path}");
        }
    }

    const UNCHANGED: &str = r#""changes":{"totalCount":0,"nodes":[]},"#;

    fn answer(blocked: &str) -> String {
        answer_with(blocked, UNCHANGED)
    }

    fn answer_with(blocked: &str, changes: &str) -> String {
        let comments = r#""comments":{"nodes":[{"author":null,"body":"Hi"},{"author":{"login":"agent"},"body":"Yes"}]}"#;
        format!(r#"{{"data":{{"repository":{{"issue":{{{blocked}{changes}{comments}}}}}}}}}"#)
    }

    fn node(n: u64, state: &str, repo: &str) -> String {
        format!(r#"{{"number":{n},"state":"{state}","repository":{{"nameWithOwner":"{repo}"}}}}"#)
    }

    const NO_BLOCKERS: &str = r#""blockedBy":{"totalCount":0,"nodes":[]},"#;

    #[test]
    fn reads_blockers_and_comments_and_refuses_a_missing_or_partial_list() {
        let two = format!(
            r#""blockedBy":{{"totalCount":2,"nodes":[{},{}]}},"#,
            node(5, "OPEN", "Owner/Repo"),
            node(6, "CLOSED", "other/repo")
        );
        assert_eq!(
            extra(&answer(&two), "owner/repo"),
            Ok(Extra {
                blockers: vec![("#5".into(), true), ("other/repo#6".into(), false)],
                comments: vec![(None, "Hi".into()), (Some("agent".into()), "Yes".into())],
                changes: Vec::new(),
                merged: Vec::new(),
            })
        );
        let partial = format!(
            r#""blockedBy":{{"totalCount":3,"nodes":[{}]}},"#,
            node(5, "OPEN", "o/r")
        );
        for (blocked, changes, why) in [
            ("", UNCHANGED, "GitHub's answer has no /blockedBy/nodes"),
            (
                r#""blockedBy":null,"#,
                UNCHANGED,
                "GitHub's answer has no /blockedBy/nodes",
            ),
            (
                partial.as_str(),
                UNCHANGED,
                "GitHub gave 1 of the issue's 3 blockers",
            ),
            (NO_BLOCKERS, "", "GitHub's answer has no /changes/nodes"),
            (
                NO_BLOCKERS,
                r#""changes":{"totalCount":101,"nodes":[]},"#,
                "GitHub gave 0 of the issue's 101 label removals and blocker unlinks",
            ),
            (
                NO_BLOCKERS,
                r#""changes":{"totalCount":1,"nodes":[{"__typename":"ClosedEvent"}]},"#,
                "GitHub gave a ClosedEvent among the changes",
            ),
        ] {
            let got = extra(&answer_with(blocked, changes), "o/r");
            assert!(got.as_ref().is_err_and(|e| e.contains(why)), "{got:?}");
        }
    }

    fn change(what: Changed, by: &str, at: &str) -> Change {
        Change {
            what,
            by: (!by.is_empty()).then(|| by.to_owned()),
            at: format!("2026-11-27T{at}:00Z"),
        }
    }

    #[test]
    fn reads_label_removals_and_unlinked_blockers() {
        let changes = r#""changes":{"totalCount":3,"nodes":[
            {"__typename":"UnlabeledEvent","createdAt":"2026-11-27T13:00:00Z","actor":{"login":"agent"},"label":{"name":"needs-owner"}},
            {"__typename":"BlockedByRemovedEvent","createdAt":"2026-11-27T14:00:00Z","actor":null,"blockingIssue":{"number":9,"repository":{"nameWithOwner":"o/r"}}},
            {"__typename":"BlockedByRemovedEvent","createdAt":"2026-11-27T15:00:00Z","actor":{"login":"owner"},"blockingIssue":null}
        ]},"#;
        assert_eq!(
            extra(&answer_with(NO_BLOCKERS, changes), "o/r").map(|e| e.changes),
            Ok(vec![
                change(Changed::Unlabelled("needs-owner".into()), "agent", "13:00"),
                change(Changed::Unlinked("#9".into()), "", "14:00"),
                change(
                    Changed::Unlinked("an issue GitHub does not show".into()),
                    "owner",
                    "15:00"
                ),
            ])
        );
    }

    fn changed(changes: Vec<Change>) -> Vec<String> {
        failed(
            &facts(),
            PLAN,
            &Extra {
                changes,
                ..Extra::default()
            },
        )
    }

    #[test]
    fn a_label_or_blocker_change_after_the_label_counts_only_from_the_owner() {
        let unlabel = || Changed::Unlabelled("Needs-Owner".into());
        for fine in [
            change(unlabel(), "owner", "13:00"),
            change(unlabel(), "agent", "11:00"),
            change(Changed::Unlabelled("bug".into()), "agent", "13:00"),
            change(Changed::Unlinked("#9".into()), "Owner", "13:00"),
        ] {
            assert_eq!(changed(vec![fine.clone()]), NONE, "{fine:?}");
        }
        let after = "after the ready label was added, and only the owner may do that";
        for (bad, want) in [
            (
                change(unlabel(), "agent", "13:00"),
                "the Needs-Owner label was removed by agent",
            ),
            (
                change(Changed::Unlinked("#9".into()), "triager", "12:01"),
                "blocker #9 was unlinked by triager",
            ),
            (
                change(Changed::Unlinked("o/r#9".into()), "", "13:00"),
                "blocker o/r#9 was unlinked by someone GitHub does not name",
            ),
        ] {
            assert_eq!(changed(vec![bad]), [format!("{want} {after}")]);
        }
        let extra = Extra {
            changes: vec![change(unlabel(), "agent", "13:00")],
            ..Extra::default()
        };
        let all = with(|rules| check(&facts(), PLAN, &extra, rules));
        assert!(said(7, &all).starts_with("#7 is not trusted"), "{all:?}");
    }

    #[test]
    fn comments_and_fences_are_not_content() {
        let tests = "its plan's Tests section has nothing under it";
        for (filler, want) in [
            ("<!-- What tests? -->", vec![tests]),
            ("<!--\nWhat tests?\n## Tests\n-->", vec![tests]),
            ("```\n```", vec![tests]),
            ("~~~~\n~~~~", vec![tests]),
            ("<!-- note --> One per rule.", vec![]),
            ("```\ncargo test\n```", vec![]),
        ] {
            let plan = PLAN.replace("One per rule.", filler);
            assert_eq!(failed(&facts(), &plan, &Extra::default()), want, "{plan}");
        }
        let hidden = PLAN.replace(
            "## Tests\n\nOne per rule.",
            "<!--\n## Tests\nOne per rule.\n-->",
        );
        assert_eq!(
            failed(&facts(), &hidden, &Extra::default()),
            ["its plan has no Tests section"]
        );
    }

    #[test]
    fn a_comment_mark_inside_a_code_span_hides_nothing() {
        for line in [
            "Use `<!--` to hide text.",
            "Use ``a `<!--` b`` to hide text.",
            "Close with `-->` and open with `` <!-- ``.",
        ] {
            let plan = format!("{line}\n\n{PLAN}");
            assert_eq!(failed(&facts(), &plan, &Extra::default()), NONE, "{plan}");
        }
        let unclosed = PLAN.replace("## Files", "Use `<!-- here\n\n## Files");
        assert_eq!(
            failed(&facts(), &unclosed, &Extra::default()),
            [
                "its plan has no Files section",
                "its plan has no Tests section"
            ]
        );
    }

    #[test]
    fn a_fence_closes_only_on_its_own_mark_and_indented_lines_are_not_headings() {
        let tests = "## Tests\n\nOne per rule.";
        for plan in [
            PLAN.replace(tests, "~~~\n```\n## Tests\nOne per rule.\n~~~"),
            PLAN.replace(tests, "````\n```\n## Tests\nOne per rule.\n````"),
            PLAN.replace("## Tests", "    ## Tests"),
            PLAN.replace("## Tests", "\t## Tests"),
        ] {
            assert_eq!(
                failed(&facts(), &plan, &Extra::default()),
                ["its plan has no Tests section"],
                "{plan}"
            );
        }
        for plan in [
            PLAN.replace("## Tests", "~~~\nx\n~~~~\n## Tests"),
            PLAN.replace("## Tests", "   ## Tests"),
        ] {
            assert_eq!(failed(&facts(), &plan, &Extra::default()), NONE, "{plan}");
        }
    }

    const SCREEN: &str = "it changes a screen (its Files section names a path matching \
                          widget/**), so its plan needs a Design section linking the chosen mockup";

    #[test]
    fn links_and_line_numbers_in_files_still_name_the_path() {
        for listed in [
            "- [Today](widget/Today.swift)",
            "- [The today screen](./widget/Today.swift)",
            "- widget/x.swift:12",
            "- `widget/x.swift:12-20`",
            "- widget/x.swift#L12",
        ] {
            let plan = files(listed, "");
            assert_eq!(
                failed(&facts(), &plan, &Extra::default()),
                [SCREEN],
                "{listed}"
            );
        }
    }

    #[test]
    fn a_design_link_needs_something_after_the_scheme() {
        for (design, want) in [
            ("https://", vec![SCREEN]),
            ("See http:// later", vec![SCREEN]),
            ("http://x", vec![]),
            ("[mockup](https://claude.ai/design/p/abc)", vec![]),
        ] {
            let plan = files(
                "- widget/Today.swift",
                &format!("\n## Design\n\n{design}\n"),
            );
            assert_eq!(failed(&facts(), &plan, &Extra::default()), want, "{design}");
        }
    }

    #[test]
    fn done_lines_counts_the_top_level_items_of_its_section() {
        let plan = "## Done looks like\n\n- The notes show.\n  - nested, part of the first\n\
                    * The list sorts.\n+ It saves.\n1. It loads.\n2) It quits.\n---\n-not an item\n\
                    <!-- - hidden -->\n\n## Files\n\n- `src/a.rs`\n";
        assert_eq!(done_lines(plan), 5);
        assert_eq!(done_lines("## done LOOKS like\n\n  - one\n  - two\n"), 2);
        assert_eq!(done_lines("## Files\n\n- one\n"), 0);
        assert_eq!(done_lines("## Done looks like\n\nIt works.\n"), 0);
    }
}
