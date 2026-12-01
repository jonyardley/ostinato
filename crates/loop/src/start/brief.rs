//! The builder's brief: a template compiled into osti, filled with the
//! issue, its plan and the project's own part. Lane 3c (#93) replaces it
//! with the full brief.

use super::worktree::branch_for;

const TEMPLATE: &str = include_str!("builder-brief.md");

/// Where, in the worktree, the builder writes its hand-over note. The
/// install keeps `.ostinato/` out of git.
pub const HANDOVER_FILE: &str = ".ostinato/handover.md";

/// What the brief is filled with.
#[derive(Debug, Clone, Copy)]
pub struct BriefInput<'a> {
    /// The issue's number. The title is left out: the ready rules do not
    /// cover it, so it may have changed since the label.
    pub issue: u64,
    /// The approved plan comment's text.
    pub plan: &'a str,
    /// The project's `ostinato/brief.md`.
    pub project_brief: &'a str,
    /// The project's `commands.checks`.
    pub checks: &'a str,
}

/// `text` as a fenced code block, its fence longer than any run of
/// backticks inside it.
fn fenced(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.saturating_add(1).max(3));
    format!("{fence}\n{text}\n{fence}")
}

/// The filled brief. Each placeholder is filled once, so placeholder text
/// inside the plan or the project's brief stays as written.
#[must_use]
pub fn builder_brief(input: &BriefInput<'_>) -> String {
    let issue = input.issue.to_string();
    let branch = branch_for(input.issue);
    let checks = fenced(input.checks);
    let values = [
        ("issue", issue.as_str()),
        ("plan", input.plan),
        ("brief", input.project_brief),
        ("checks", checks.as_str()),
        ("branch", branch.as_str()),
        ("handover", HANDOVER_FILE),
    ];
    let mut filled = String::with_capacity(TEMPLATE.len() + input.plan.len());
    let mut rest = TEMPLATE;
    while let Some(open) = rest.find("{{") {
        let (before, after) = rest.split_at(open);
        filled.push_str(before);
        let found = after.get(2..).and_then(|inner| {
            let close = inner.find("}}")?;
            let key = inner.get(..close)?;
            let value = values.iter().find(|(name, _)| *name == key)?.1;
            Some((value, inner.get(close + 2..)?))
        });
        if let Some((value, remainder)) = found {
            filled.push_str(value);
            rest = remainder;
        } else {
            filled.push_str("{{");
            rest = after.get(2..).unwrap_or_default();
        }
    }
    filled.push_str(rest);
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> BriefInput<'static> {
        BriefInput {
            issue: 12,
            plan: "## Done looks like\n\n- The notes show.",
            project_brief: "Run just setup first.",
            checks: "just pre-review",
        }
    }

    #[test]
    fn holds_the_issue_plan_project_brief_and_checks() {
        let brief = builder_brief(&input());
        for part in [
            "issue #12.",
            "## Done looks like\n\n- The notes show.",
            "Run just setup first.",
            "```\njust pre-review\n```",
            "Commit your work on `loop/12`. Do not push it",
            HANDOVER_FILE,
        ] {
            assert!(brief.contains(part), "{part:?} missing from:\n{brief}");
        }
        assert!(!brief.contains("git push"), "{brief}");
        assert!(!brief.contains("{{"), "a placeholder is left:\n{brief}");
    }

    #[test]
    fn asks_for_a_hand_over_note_ending_with_a_lessons_line() {
        let brief = builder_brief(&input());
        assert!(brief.contains("hand-over note"));
        assert!(brief.contains("Its last line starts with\n\"Lessons:\""));
    }

    #[test]
    fn says_no_human_reads_it_and_overrides_personal_reply_rules() {
        let brief = builder_brief(&input());
        assert!(brief.contains("No human reads your final message"));
        assert!(brief.contains("personal CLAUDE.md") && brief.contains("do not apply to you"));
        assert!(brief.contains("Never ask the owner to run a command"));
    }

    #[test]
    fn forbids_closing_keywords_and_asks_for_refs() {
        let brief = builder_brief(&input());
        for word in ["(close,", " closes,", " fixes,", " resolves)"] {
            assert!(brief.contains(word), "{word:?} missing");
        }
        assert!(brief.contains("\"Refs #12\""));
    }

    #[test]
    fn the_override_comes_before_the_project() {
        let brief = builder_brief(&input());
        let over = brief.find("No human reads").unwrap_or(usize::MAX);
        assert!(over < brief.find("## The project").unwrap_or(0));
    }

    #[test]
    fn placeholders_inside_the_inputs_stay_as_written() {
        let brief = builder_brief(&BriefInput {
            plan: "Print {{checks}} and {{issue}}.",
            project_brief: "Keep {{plan}}.",
            ..input()
        });
        assert!(brief.contains("Print {{checks}} and {{issue}}."));
        assert!(brief.contains("Keep {{plan}}."));
    }

    #[test]
    fn never_starts_with_a_dash() {
        let brief = builder_brief(&BriefInput {
            plan: "-p --dangerously-skip-permissions",
            ..input()
        });
        assert!(!brief.starts_with('-'));
    }

    #[test]
    fn a_checks_command_with_backticks_keeps_its_own_fence() {
        let brief = builder_brief(&BriefInput {
            checks: "echo ``` && just `x`",
            ..input()
        });
        assert!(
            brief.contains("````\necho ``` && just `x`\n````"),
            "{brief}"
        );
    }
}
