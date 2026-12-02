//! Checking the builder's hand-over note has the lines the builder's brief
//! asks for, before osti opens a draft from it.

use crate::park::{DraftAt, quoted};
use crate::ready::{closes, heading, opens};

/// A line the hand-over note must have, or must not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoteLine {
    /// A line starting "Checks:" that says what the checks command printed.
    Checks,
    /// A "Checks:" line saying the checks did not run.
    ChecksNotRun,
    /// A last line starting "Lessons:".
    Lessons,
}

impl NoteLine {
    /// How the owner is told the line is missing.
    #[must_use]
    pub const fn missing(self) -> &'static str {
        match self {
            Self::Checks => "no \"Checks:\" line saying what the checks command printed",
            Self::ChecksNotRun => "a \"Checks:\" line saying the checks did not run",
            Self::Lessons => "no last line starting with \"Lessons:\"",
        }
    }
}

/// What `line` says after `name`, written plain, after a list marker, or
/// in bold as `**Name:**` or `**Name**:`; `None` when it is not that line
/// or says nothing.
fn said<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let line = line.trim();
    let line = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .unwrap_or(line)
        .trim_start();
    let rest = [
        format!("{name}:"),
        format!("**{name}:**"),
        format!("**{name}**:"),
    ]
    .iter()
    .find_map(|label| line.strip_prefix(label.as_str()))?
    .trim();
    (!rest.is_empty()).then_some(rest)
}

const NOT_RUN: [&str; 4] = ["skipped", "not run", "none", "n/a"];

/// Whether a Checks value says the checks did not run: one of [`NOT_RUN`]
/// alone, or a value that starts with "skipped" or "not run" as words.
fn did_not_run(value: &str) -> bool {
    let value = value.trim_end_matches(['.', '!']).trim().to_lowercase();
    NOT_RUN.contains(&value.as_str())
        || ["skipped", "not run"].iter().any(|word| {
            value
                .strip_prefix(word)
                .and_then(|rest| rest.chars().next())
                .is_some_and(|next| !next.is_alphanumeric())
        })
}

/// The lines `note` lacks: a "Checks:" line with something after the
/// label that does not say the checks did not run, and a last non-blank
/// line starting "Lessons:" with something after it.
#[must_use]
pub fn missing_lines(note: &str) -> Vec<NoteLine> {
    let mut missing = Vec::new();
    let checks: Vec<&str> = note
        .lines()
        .filter_map(|line| said(line, "Checks"))
        .collect();
    if checks.is_empty() {
        missing.push(NoteLine::Checks);
    } else if checks.iter().all(|value| did_not_run(value)) {
        missing.push(NoteLine::ChecksNotRun);
    }
    let last = note.lines().rev().find(|line| !line.trim().is_empty());
    if last.and_then(|line| said(line, "Lessons")).is_none() {
        missing.push(NoteLine::Lessons);
    }
    missing
}

/// The question the owner is asked when `note` lacks `missing`, with the
/// note's own words fenced so the owner sees what the builder said.
#[must_use]
pub fn unfinished_question(missing: &[NoteLine], note: &str, draft: &DraftAt) -> String {
    let lacks: Vec<&str> = missing.iter().map(|line| line.missing()).collect();
    let words = quoted(note).map_or_else(
        || " ".to_owned(),
        |quote| format!(" The note said:\n\n{quote}\n\n"),
    );
    format!(
        "The builder's hand-over note has {}, so osti treats the build as unfinished and \
         {}.{words}Should the loop try again, or does the plan need a change?",
        lacks.join(" and "),
        draft.left()
    )
}

/// What QA is told to run when the note has no "How to run it" part.
pub const NO_RUN: &str = "The hand-over note does not say how to run it.";

/// The note's "How to run it" part: the lines under a heading of that name
/// up to the next Markdown heading outside a code fence, or the rest of a
/// line labelled with it and the lines after it up to a blank one, stopping
/// at a "Checks:" or "Lessons:" line outside a fence; `None` when the note
/// has no such part or it is empty.
#[must_use]
pub fn run_part(note: &str) -> Option<String> {
    let mut lines = note.lines();
    let (headed, first) = lines.by_ref().find_map(run_label)?;
    let mut part = vec![first];
    let mut fence: Option<(char, usize)> = None;
    for line in lines {
        if let Some((mark, len)) = fence {
            if closes(line, mark, len) {
                fence = None;
            }
            part.push(line);
            continue;
        }
        let ends = if headed {
            heading(line).is_some()
        } else {
            line.trim().is_empty()
        };
        if ends || said(line, "Checks").is_some() || said(line, "Lessons").is_some() {
            break;
        }
        fence = opens(line);
        part.push(line);
    }
    let part = part.join("\n").trim().to_owned();
    (!part.is_empty()).then_some(part)
}

/// Whether `line` is a heading, and what follows its "How to run it"
/// label, written plain, as a heading, after a list marker or in bold.
fn run_label(line: &str) -> Option<(bool, &str)> {
    const LABEL: &str = "how to run it";
    let line = line.trim();
    let text = line.trim_start_matches(['#', '-', '*', ' ']);
    let head = text.get(..LABEL.len())?;
    if !head.eq_ignore_ascii_case(LABEL) {
        return None;
    }
    let rest = text.get(LABEL.len()..)?.trim_start_matches([':', '*']);
    Some((line.starts_with('#'), rest.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_part_is_read_under_its_heading_or_after_its_label() {
        let headed = "Built it.\n\n## How to run it\n\n```\njust run\n```\n\nThen open it.\n\
                      ## Riskiest spot\nThe parser.\nChecks: ok\nLessons: none";
        assert_eq!(
            run_part(headed).as_deref(),
            Some("```\njust run\n```\n\nThen open it.")
        );
        let labelled = "- **How to run it:** `just run`\n  then open it\n\nChecks: ok";
        assert_eq!(
            run_part(labelled).as_deref(),
            Some("`just run`\n  then open it")
        );
        let last = "### how to run it\njust run\nChecks: ok\nLessons: none";
        assert_eq!(run_part(last).as_deref(), Some("just run"));
        let fenced = "## How to run it\n\n```sh\n# start the server\njust run\n```\n\
                      #hashtag stays\n## Riskiest spot\nThe parser.";
        assert_eq!(
            run_part(fenced).as_deref(),
            Some("```sh\n# start the server\njust run\n```\n#hashtag stays")
        );
        for none in [
            "Built it.\nChecks: ok",
            "## How to run it\n\n## Next",
            "How to run:",
        ] {
            assert_eq!(run_part(none), None, "{none}");
        }
    }

    const FULL: &str = "Built it.\n\nChecks: test result: ok. 3 passed\nLessons: none\n";

    #[test]
    fn a_full_note_lacks_nothing() {
        assert_eq!(missing_lines(FULL), []);
        assert_eq!(missing_lines(&FULL.replace('\n', "\r\n")), []);
        assert_eq!(
            missing_lines("  Checks: ok\nLessons: keep it small\n\n  \n"),
            []
        );
    }

    #[test]
    fn a_note_with_no_checks_line_lacks_it() {
        assert_eq!(
            missing_lines("Built it.\nLessons: none"),
            [NoteLine::Checks]
        );
        assert_eq!(missing_lines("Checks:\nLessons: none"), [NoteLine::Checks]);
        assert_eq!(
            missing_lines("The Checks: passed\nLessons: none"),
            [NoteLine::Checks]
        );
    }

    #[test]
    fn a_note_whose_last_line_is_not_lessons_lacks_it() {
        assert_eq!(missing_lines("Checks: ok"), [NoteLine::Lessons]);
        assert_eq!(
            missing_lines("Lessons: none\nChecks: ok"),
            [NoteLine::Lessons]
        );
        assert_eq!(
            missing_lines("Checks: ok\nLessons:   "),
            [NoteLine::Lessons]
        );
    }

    #[test]
    fn an_empty_note_lacks_both() {
        assert_eq!(missing_lines(""), [NoteLine::Checks, NoteLine::Lessons]);
    }

    #[test]
    fn list_markers_and_bold_labels_count() {
        for note in [
            "- Checks: ok\n- Lessons: none",
            "* Checks: ok\n* Lessons: none",
            "**Checks:** ok\n**Lessons:** none",
            "**Checks**: ok\n**Lessons**: none",
            "- **Checks:** ok\n* **Lessons**: none",
        ] {
            assert_eq!(missing_lines(note), [], "{note}");
        }
        assert_eq!(
            missing_lines("- **Checks:**\nLessons: none"),
            [NoteLine::Checks]
        );
        assert_eq!(
            missing_lines("Checks: ok\n**Lessons:**  "),
            [NoteLine::Lessons]
        );
        assert_eq!(
            missing_lines("+ Checks: ok\nLessons: none"),
            [NoteLine::Checks]
        );
    }

    #[test]
    fn a_checks_line_saying_they_did_not_run_is_refused() {
        for value in [
            "skipped",
            "Skipped.",
            "NOT RUN",
            "none",
            "N/A",
            "skipped, no time",
            "not run: the build broke",
        ] {
            let note = format!("Checks: {value}\nLessons: none");
            assert_eq!(missing_lines(&note), [NoteLine::ChecksNotRun], "{note}");
        }
        for value in ["none failed, 12 passed", "skippedness ok", "ok, 3 skipped"] {
            let note = format!("Checks: {value}\nLessons: none");
            assert_eq!(missing_lines(&note), [], "{note}");
        }
        assert_eq!(
            missing_lines("Checks: skipped\nChecks: test result: ok\nLessons: none"),
            []
        );
        assert_eq!(
            missing_lines("- **Checks:** n/a"),
            [NoteLine::ChecksNotRun, NoteLine::Lessons]
        );
    }

    #[test]
    fn the_question_names_each_missing_line() {
        let both = unfinished_question(&[NoteLine::Checks, NoteLine::Lessons], "", &DraftAt::None);
        assert!(both.contains(NoteLine::Checks.missing()), "{both}");
        assert!(both.contains(NoteLine::Lessons.missing()), "{both}");
        assert!(both.ends_with('?'), "{both}");
        assert!(!both.contains("The note said"), "{both}");
        let one = unfinished_question(&[NoteLine::Lessons], "", &DraftAt::None);
        assert!(!one.contains("Checks:"), "{one}");
        let not_run =
            unfinished_question(&[NoteLine::ChecksNotRun], "Checks: skipped", &DraftAt::None);
        assert!(
            not_run.contains("saying the checks did not run"),
            "{not_run}"
        );
    }

    #[test]
    fn the_question_quotes_the_note() {
        let note = "I need a sign-in key for @someone's store.\nLessons: none";
        let asked = unfinished_question(&[NoteLine::Checks], note, &DraftAt::None);
        assert!(
            asked.contains(&format!("The note said:\n\n```\n{note}\n```\n\nShould")),
            "{asked}"
        );
        assert!(asked.ends_with('?'), "{asked}");
        let long = "é".repeat(9_000);
        let asked = unfinished_question(&[NoteLine::Checks], &long, &DraftAt::None);
        assert!(
            asked.contains("That is the first 4,000 characters"),
            "{asked}"
        );
        assert!(asked.chars().count() < 5_000, "{}", asked.chars().count());
    }
}
