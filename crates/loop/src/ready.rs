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
/// one, as `#N` or `owner/repo#N` with whether each is open, and the
/// comments, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extra {
    pub blockers: Vec<(String, bool)>,
    pub comments: Vec<(Option<String>, String)>,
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
    #[error("it carries the {0} label, so it waits for the owner")]
    NeedsOwner(String),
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
    let sections = sections(plan);
    let section = |name: &str| sections.iter().find(|(title, _)| same(title, name));
    for name in rules.sections {
        match section(name) {
            None => failed.push(NotReady::NoSection(name.clone())),
            Some((_, body)) if body.trim().is_empty() => {
                failed.push(NotReady::EmptySection(name.clone()));
            }
            Some(_) => {}
        }
    }
    let files = section("Files").map_or("", |(_, body)| body.as_str());
    let screen =
        paths(files).find_map(|path| rules.screen_paths.iter().find(|glob| matches(glob, path)));
    let linked = section("Design")
        .is_some_and(|(_, body)| body.contains("https://") || body.contains("http://"));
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
    if facts
        .labels
        .iter()
        .any(|name| same(name, rules.needs_owner))
    {
        failed.push(NotReady::NeedsOwner(rules.needs_owner.to_owned()));
    }
    failed
}

/// What osti prints for issue `issue` failing `failed`.
#[must_use]
pub fn said(issue: u64, failed: &[NotReady]) -> String {
    let untrusted = failed.iter().any(|f| matches!(f, NotReady::Untrusted(_)));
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
    let mark = format!(
        "<!-- osti not-ready {:016x} -->",
        fingerprint(facts, failed, rules.ready)
    );
    let newest = extra
        .comments
        .iter()
        .rev()
        .find(|(by, _)| by.as_deref().is_some_and(|by| same(by, rules.agent)));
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

/// FNV-1a over the failures, the body's last edit and the newest ready
/// label, so it stays the same across Rust versions, unlike std's hasher.
fn fingerprint(facts: &IssueFacts, failed: &[NotReady], ready: &str) -> u64 {
    let edited = std::iter::once(facts.written.at.as_str())
        .chain(facts.edits.iter().map(|e| e.at.as_str()))
        .chain(facts.edited_at.as_deref())
        .max()
        .unwrap_or_default();
    let labelled = facts
        .labelled
        .iter()
        .filter(|e| e.label.as_deref().is_some_and(|name| same(name, ready)))
        .filter_map(|e| e.at.as_deref())
        .max()
        .unwrap_or_default();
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
    let nodes = list("/blockedBy/nodes")?;
    let total = issue
        .pointer("/blockedBy/totalCount")
        .and_then(Value::as_u64)
        .ok_or("GitHub's answer has no /blockedBy/totalCount")?;
    if u64::try_from(nodes.len()).map_err(|err| err.to_string())? < total {
        return Err(format!(
            "GitHub gave {} of the issue's {total} blockers; the rest cannot be checked",
            nodes.len()
        ));
    }
    let mut blockers = Vec::new();
    for node in nodes {
        let number = node
            .pointer("/number")
            .and_then(Value::as_u64)
            .ok_or("GitHub's answer has no /number for a blocker")?;
        let from = text(node, "/repository/nameWithOwner")?;
        let key = if same(&from, repo) {
            format!("#{number}")
        } else {
            format!("{from}#{number}")
        };
        blockers.push((key, text(node, "/state")? == "OPEN"));
    }
    let comments = list("/comments/nodes")?
        .iter()
        .map(|c| Ok((text(c, "/author/login").ok(), text(c, "/body")?)))
        .collect::<Result<_, String>>()?;
    Ok(Extra { blockers, comments })
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Each heading's title and the text under it, down to the next heading
/// at its level or above, without the headings between; fenced code is
/// never a heading.
fn sections(plan: &str) -> Vec<(String, String)> {
    let mut headings = Vec::new();
    let mut fenced = false;
    for (at, line) in plan.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        }
        headings.push(
            (!fenced)
                .then(|| heading(trimmed))
                .flatten()
                .map(|h| (at, h)),
        );
    }
    let lines: Vec<&str> = plan.lines().collect();
    let found: Vec<(usize, (usize, &str))> = headings.into_iter().flatten().collect();
    found
        .iter()
        .enumerate()
        .map(|(i, &(at, (level, title)))| {
            let end = found
                .iter()
                .skip(i.saturating_add(1))
                .find(|(_, (deeper, _))| *deeper <= level)
                .map_or(lines.len(), |(end, _)| *end);
            let body = lines
                .iter()
                .enumerate()
                .take(end)
                .skip(at.saturating_add(1))
                .filter(|(n, _)| !found.iter().any(|(h, _)| h == n))
                .map(|(_, line)| *line)
                .collect::<Vec<_>>()
                .join("\n");
            (title.to_owned(), body)
        })
        .collect()
}

/// A Markdown heading's level and title.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = line.get(level..)?;
    let spaced = rest.is_empty() || rest.starts_with([' ', '\t']);
    (1..=6).contains(&level).then_some(())?;
    spaced.then(|| (level, rest.trim().trim_end_matches('#').trim()))
}

/// The words in the Files section that could be paths, without the
/// Markdown and punctuation around them.
fn paths(files: &str) -> impl Iterator<Item = &str> {
    files
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|word| {
            word.trim_matches(|c: char| "`*\"'()[]<>;:".contains(c))
                .trim_end_matches('.')
        })
        .filter(|word| word.len() > 1)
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
            comments: Vec::new(),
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
            comments: Vec::new(),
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
            comments: Vec::new(),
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

    fn answer(blocked: &str) -> String {
        let comments = r#""comments":{"nodes":[{"author":null,"body":"Hi"},{"author":{"login":"agent"},"body":"Yes"}]}"#;
        format!(r#"{{"data":{{"repository":{{"issue":{{{blocked}{comments}}}}}}}}}"#)
    }

    fn node(n: u64, state: &str, repo: &str) -> String {
        format!(r#"{{"number":{n},"state":"{state}","repository":{{"nameWithOwner":"{repo}"}}}}"#)
    }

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
            })
        );
        let partial = format!(
            r#""blockedBy":{{"totalCount":3,"nodes":[{}]}},"#,
            node(5, "OPEN", "o/r")
        );
        for (blocked, why) in [
            ("", "GitHub's answer has no /blockedBy/nodes"),
            (
                r#""blockedBy":null,"#,
                "GitHub's answer has no /blockedBy/nodes",
            ),
            (partial.as_str(), "GitHub gave 1 of the issue's 3 blockers"),
        ] {
            let got = extra(&answer(blocked), "o/r");
            assert!(got.as_ref().is_err_and(|e| e.contains(why)), "{got:?}");
        }
    }
}
