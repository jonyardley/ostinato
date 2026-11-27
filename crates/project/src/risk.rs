//! The risk policy's headings and whether each has a list under it.

/// The headings risk.md must have, each with a list.
pub(crate) const HEADINGS: [&str; 3] = ["Waits for the owner", "Large", "Unsure means wait"];

/// Each markdown heading in `text`, in order, with whether a list item
/// follows it before the next heading. Fenced code is skipped.
pub(crate) fn headings(text: &str) -> Vec<(String, bool)> {
    let mut found: Vec<(String, bool)> = Vec::new();
    let mut open: Option<(char, usize)> = None;
    for raw in text.lines() {
        let indented = indent(raw) >= 4;
        let line = raw.trim();
        let marker = if indented { None } else { fence(line) };
        match (open, marker) {
            (None, Some((mark, count, _))) => {
                open = Some((mark, count));
                continue;
            }
            (Some((mark, count)), Some((closing, length, bare)))
                if closing == mark && length >= count && bare =>
            {
                open = None;
                continue;
            }
            (Some(_), _) => continue,
            (None, None) => {}
        }
        if indented {
            continue;
        }
        if let Some(title) = heading(line) {
            found.push((title.to_owned(), false));
        } else if is_item(line)
            && let Some(last) = found.last_mut()
        {
            last.1 = true;
        }
    }
    found
}

/// The line's leading columns, a tab reaching the next multiple of four.
fn indent(line: &str) -> usize {
    let mut columns = 0;
    for c in line.chars() {
        match c {
            ' ' => columns += 1,
            '\t' => columns += 4 - columns % 4,
            _ => break,
        }
    }
    columns
}

/// A fence's marker, its length, and whether nothing follows it.
fn fence(line: &str) -> Option<(char, usize, bool)> {
    let mark = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let rest = line.trim_start_matches(mark);
    let count = line.len() - rest.len();
    (count >= 3).then(|| (mark, count, rest.trim().is_empty()))
}

fn heading(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim())
}

fn is_item(line: &str) -> bool {
    if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return !rest.trim().is_empty();
    }
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < line.len()
        && rest
            .strip_prefix(". ")
            .or_else(|| rest.strip_prefix(") "))
            .is_some_and(|item| !item.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_headings_at_any_level_with_their_lists() {
        let text = "# Risk\n\n## Waits for the owner\n\n- secrets\n### Large ###\n1. 400 lines\n#### Unsure means wait\n";
        assert_eq!(
            headings(text),
            vec![
                ("Risk".to_owned(), false),
                ("Waits for the owner".to_owned(), true),
                ("Large".to_owned(), true),
                ("Unsure means wait".to_owned(), false),
            ]
        );
    }

    #[test]
    fn a_heading_straight_after_another_has_no_list() {
        let found = headings("## Large\n## Unsure means wait\n* wait\n");
        assert_eq!(found[0], ("Large".to_owned(), false));
        assert_eq!(found[1], ("Unsure means wait".to_owned(), true));
    }

    #[test]
    fn not_headings_or_items() {
        let found =
            headings("#hashtag\n```\n# in code\n- in code\n```\n## Large\n-\n-x\n12 items\n");
        assert_eq!(found, vec![("Large".to_owned(), false)]);
    }

    #[test]
    fn a_fence_closes_only_on_its_own_marker() {
        let text = "```\n~~~\n# in code\n``\n````\n## Large\n- item\n~~~~\n## in tildes\n~~~~ not a close\n~~~\n# still in tildes\n";
        assert_eq!(headings(text), vec![("Large".to_owned(), true)]);
    }

    #[test]
    fn indented_lines_are_not_headings_or_items() {
        let found =
            headings("## Large\n    - code\n    # code\n\t# tabbed\n   ## Unsure means wait\n");
        assert_eq!(
            found,
            vec![
                ("Large".to_owned(), false),
                ("Unsure means wait".to_owned(), false),
            ]
        );
    }
}
