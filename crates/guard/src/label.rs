//! The ready label rule: the label that tells the loop to take an issue,
//! named by the marker. A session that could add it could queue work for
//! itself, so gh's label flags, a rename onto it and the REST label writes
//! are refused for it (docs/guards.md, "The ready label"). GraphQL needs
//! nothing here: every mutation is refused already.

use crate::shell::Word;

/// Whether two label names are the same label to GitHub: spaces around
/// them aside, and in any case.
pub fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Whether a label flag's value names one of `labels`. gh splits a value
/// on commas, and its CSV reading drops quotes, so `"bug,ready"` names
/// ready.
fn names(value: &str, labels: &[String]) -> bool {
    value.split(',').any(|part| {
        let part = part.trim().trim_matches('"');
        labels.iter().any(|label| same(label, part))
    })
}

fn refusal(how: &str) -> String {
    format!(
        "{how} would add the project's ready label, which queues work for the \
         loop, and that is the owner's call. Leave the label to the owner."
    )
}

fn unseen(how: &str) -> String {
    format!(
        "{how} is built from a variable, a substitution or a pattern, so the \
         guard cannot tell whether it adds the project's ready label. Write \
         it out."
    )
}

/// The flags of one gh command that can set a label.
struct Flags {
    /// The long flags that take a label.
    long: &'static [&'static str],
    /// The short flag that takes a label.
    short: Option<char>,
    /// Short flags that take no value, so may stand before it in a cluster.
    bools: &'static str,
    /// Short flags that take a value, which ends a cluster.
    values: &'static str,
}

/// Long flags of these commands that take a value: a computed word after
/// one is its value, not a flag. Any other long flag is read as taking
/// none, so a computed word after it is refused.
const VALUE_LONG: &[&str] = &[
    "--add-assignee",
    "--add-project",
    "--add-reviewer",
    "--assignee",
    "--base",
    "--body",
    "--body-file",
    "--color",
    "--description",
    "--head",
    "--milestone",
    "--project",
    "--recover",
    "--remove-assignee",
    "--remove-label",
    "--remove-project",
    "--remove-reviewer",
    "--repo",
    "--reviewer",
    "--template",
    "--title",
];

/// The label flags of `gh <group> <sub>`, for the commands that have any
/// that add one (`list` only filters by label).
fn flags(group: &str, sub: &str) -> Option<Flags> {
    match (group, sub) {
        ("issue" | "pr", "create" | "new") => Some(Flags {
            long: &["--label"],
            short: Some('l'),
            bools: "defw",
            values: "abBFHmprRtT",
        }),
        ("issue" | "pr", "edit") => Some(Flags {
            long: &["--add-label"],
            short: None,
            bools: "",
            values: "bBFmRt",
        }),
        ("label", "edit") => Some(Flags {
            long: &["--name"],
            short: Some('n'),
            bools: "",
            values: "cdR",
        }),
        _ => None,
    }
}

/// Decides one gh command, `args` being gh's words, for a session whose
/// marker names `labels`.
pub fn gh(group: &str, sub: Option<&str>, args: &[Word], labels: &[String]) -> Option<String> {
    if labels.is_empty() {
        return None;
    }
    if group == "api" {
        return crate::api::adds_label(args, labels);
    }
    let flags = flags(group, sub?)?;
    let how = format!("gh {group} {}", sub.unwrap_or_default());
    let check = |value: &Word| {
        if value.dynamic {
            Some(unseen(&format!("a label given to {how}")))
        } else if names(&value.text, labels) {
            Some(refusal(&how))
        } else {
            None
        }
    };
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" && !word.dynamic {
            break;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, _)) => (format!("--{name}"), true),
                None => (text.to_owned(), false),
            };
            if word.dynamic && (!value || word.name_built()) {
                return Some(unseen(&format!("the flag {text} of {how}")));
            }
            if flags.long.contains(&name.as_str()) {
                if value {
                    let mut rest = word.clone();
                    text.get(name.len() + 1..)
                        .unwrap_or_default()
                        .clone_into(&mut rest.text);
                    if let Some(reason) = check(&rest) {
                        return Some(reason);
                    }
                } else if let Some(reason) = words.next().and_then(check) {
                    return Some(reason);
                }
            } else if !value && VALUE_LONG.contains(&text) {
                words.next();
            }
        } else if let Some(cluster) = text.strip_prefix('-').filter(|c| !c.is_empty()) {
            match short(cluster, &flags) {
                Short::Label(rest) if rest.is_empty() && !word.dynamic => {
                    if let Some(reason) = words.next().and_then(check) {
                        return Some(reason);
                    }
                }
                Short::Label(rest) => {
                    let mut value = word.clone();
                    rest.clone_into(&mut value.text);
                    if let Some(reason) = check(&value) {
                        return Some(reason);
                    }
                }
                Short::Value(rest) => {
                    if rest.is_empty() && !word.dynamic {
                        words.next();
                    }
                }
                Short::Bools if word.dynamic => {
                    return Some(unseen(&format!("the flag {text} of {how}")));
                }
                Short::Bools => {}
            }
        } else if word.dynamic {
            return Some(unseen(&format!("a word of {how}")));
        }
    }
    None
}

/// What a cluster of short flags, `-` removed, holds.
enum Short<'a> {
    /// The label flag, with the text after it in the word.
    Label(&'a str),
    /// Another flag that takes a value, with the text after it.
    Value(&'a str),
    /// Only flags that take no value, or ones the rule does not know.
    Bools,
}

fn short<'a>(cluster: &'a str, flags: &Flags) -> Short<'a> {
    for (at, c) in cluster.char_indices() {
        let rest = cluster.get(at + c.len_utf8()..).unwrap_or_default();
        if Some(c) == flags.short {
            return Short::Label(rest);
        }
        if flags.values.contains(c) {
            return Short::Value(rest);
        }
        if !flags.bools.contains(c) {
            return Short::Bools;
        }
    }
    Short::Bools
}
