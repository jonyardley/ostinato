//! Checking the builder's hand-over note has the lines the builder's brief
//! asks for, before osti opens a draft from it.

/// A line the hand-over note must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoteLine {
    /// A line starting "Checks:" that says what the checks command printed.
    Checks,
    /// A last line starting "Lessons:".
    Lessons,
}

impl NoteLine {
    /// How the owner is told the line is missing.
    #[must_use]
    pub const fn missing(self) -> &'static str {
        match self {
            Self::Checks => "no \"Checks:\" line saying what the checks command printed",
            Self::Lessons => "no last line starting with \"Lessons:\"",
        }
    }
}

fn says(line: &str, label: &str) -> bool {
    line.trim()
        .strip_prefix(label)
        .is_some_and(|rest| !rest.trim().is_empty())
}

/// The lines `note` lacks: a "Checks:" line with something after the
/// label, and a last non-blank line starting "Lessons:" with something
/// after it.
#[must_use]
pub fn missing_lines(note: &str) -> Vec<NoteLine> {
    let mut missing = Vec::new();
    if !note.lines().any(|line| says(line, "Checks:")) {
        missing.push(NoteLine::Checks);
    }
    let last = note.lines().rev().find(|line| !line.trim().is_empty());
    if !last.is_some_and(|line| says(line, "Lessons:")) {
        missing.push(NoteLine::Lessons);
    }
    missing
}

/// The question the owner is asked when the note lacks `missing`.
#[must_use]
pub fn unfinished_question(missing: &[NoteLine]) -> String {
    let said: Vec<&str> = missing.iter().map(|line| line.missing()).collect();
    format!(
        "The builder's hand-over note has {}, so osti treats the build as unfinished and \
         opened no draft. Should the loop try again, or does the plan need a change?",
        said.join(" and ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_question_names_each_missing_line() {
        let both = unfinished_question(&[NoteLine::Checks, NoteLine::Lessons]);
        assert!(both.contains(NoteLine::Checks.missing()), "{both}");
        assert!(both.contains(NoteLine::Lessons.missing()), "{both}");
        assert!(both.ends_with('?'), "{both}");
        let one = unfinished_question(&[NoteLine::Lessons]);
        assert!(!one.contains("Checks:"), "{one}");
    }
}
