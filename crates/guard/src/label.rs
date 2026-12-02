//! The ready label rule: the label that tells the loop to take an issue,
//! named by the marker. A session that could add it could queue work for
//! itself, so gh's label flags, a rename onto it and the REST label writes
//! are refused for it (docs/guards.md, "The ready label"). GraphQL needs
//! nothing here: every mutation is refused already.

use crate::shell::Word;

/// Whether two label names are the same label to GitHub: spaces around
/// them aside, and in any case.
pub fn same(a: &str, b: &str) -> bool {
    fold(a.trim()) == fold(b.trim())
}

/// `text` in lower case, with each character that case folds to an ASCII
/// letter (the long s, the Kelvin sign) read as that letter. gh and GitHub
/// may compare names with Go's `EqualFold`, so a name that only folds to
/// the ready label counts as it; folding more than Go only refuses more.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let lower: String = c.to_lowercase().collect();
        let upper = c.to_uppercase().collect::<String>().to_lowercase();
        if lower.is_ascii() || !upper.is_ascii() {
            out.push_str(&lower);
        } else {
            out.push_str(&upper);
        }
    }
    out
}

/// Whether a label flag's value names one of `labels`. gh splits a value
/// on commas, and its CSV reading drops quotes, so `"bug,ready"` names
/// ready. A ready label holds no comma, so quoting cannot hide one.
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

fn outside(how: &str) -> String {
    format!(
        "{how} has no value written after it, or a {{}} that find, xargs or \
         parallel fills in, so the guard cannot tell whether it adds the \
         project's ready label. Write the label out."
    )
}

/// Short flags of `gh issue create` and `gh pr create` that take no value
/// (draft, editor, fill, web), so may stand before another in a cluster.
/// The draft rule reads `-d` clusters with the same letters.
pub const CREATE_BOOLS: &str = "defw";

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
            bools: CREATE_BOOLS,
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

/// Whether gh's words, up to a written `--`, hold `--recover`.
fn recovers(args: &[Word]) -> bool {
    args.iter()
        .take_while(|w| w.text != "--" || w.dynamic)
        .any(|w| w.text == "--recover" || w.text.starts_with("--recover="))
}

/// Refuses any gh command that could take a label off an issue or a pull
/// request, or rename or delete one, whatever the marker names: the ready
/// rules accept a removal by the owner, and a session acting as the owner
/// could requeue a parked issue that way (#167, docs/guards.md, "Label
/// removals").
fn removes(group: &str, sub: Option<&str>, args: &[Word]) -> Option<String> {
    let refusal = |how: &str| {
        Some(format!(
            "{how} could take a label off an issue or rename or delete one, \
             which could requeue a parked issue. An Ostinato session never \
             removes labels; leave that to the owner."
        ))
    };
    match (group, sub) {
        ("api", _) => crate::api::removes_label(args),
        ("label", Some(sub)) if sub != "list" => refusal(&format!("gh label {sub}")),
        ("issue" | "pr", _) => {
            let mut value_next = false;
            for word in args {
                let text = word.text.as_str();
                if text == "--" && !word.dynamic {
                    break;
                }
                if text == "--remove-label" || text.starts_with("--remove-label=") {
                    return refusal(&format!("gh {group} --remove-label"));
                }
                let value = std::mem::take(&mut value_next);
                if sub == Some("edit") && word.split {
                    return Some(format!(
                        "the word {} of gh {group} edit is computed or a \
                         pattern outside double quotes, so the shell may split \
                         it into a --remove-label flag. Put it in double quotes.",
                        if text.is_empty() {
                            "(a computed word)"
                        } else {
                            text
                        }
                    ));
                }
                if sub != Some("edit") || !word.dynamic || value {
                    value_next = !value
                        && !word.dynamic
                        && (VALUE_LONG.contains(&text)
                            || text == "--add-label"
                            || matches!(text.strip_prefix('-'), Some(c) if c.len() == 1 && "bBFmRt".contains(c)));
                    continue;
                }
                if text.starts_with("--") && text.contains('=') && !word.name_built() {
                    continue;
                }
                return Some(format!(
                    "the word {} of gh {group} edit is built from a variable \
                     or a substitution, so the guard cannot tell whether it \
                     removes a label. Write it out.",
                    if text.is_empty() {
                        "(a computed word)"
                    } else {
                        text
                    }
                ));
            }
            None
        }
        _ => None,
    }
}

/// Decides one gh command, `args` being gh's words, for a session whose
/// marker names `labels`.
pub fn gh(group: &str, sub: Option<&str>, args: &[Word], labels: &[String]) -> Option<String> {
    if let Some(reason) = removes(group, sub, args) {
        return Some(reason);
    }
    if labels.is_empty() {
        return None;
    }
    if group == "api" {
        return crate::api::adds_label(args, labels);
    }
    let sub = sub?;
    if matches!(group, "issue" | "pr") && matches!(sub, "create" | "new") && recovers(args) {
        return Some(format!(
            "gh {group} {sub} --recover reads the title, body and labels from \
             a file the guard cannot see, so it could add the project's ready \
             label. Write the fields out."
        ));
    }
    let flags = flags(group, sub)?;
    let how = format!("gh {group} {sub}");
    let check = |value: &Word| {
        if value.text.contains("{}") {
            Some(outside(&format!("a label given to {how}")))
        } else if value.dynamic {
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
                let reason = if value {
                    let mut rest = word.clone();
                    text.get(name.len() + 1..)
                        .unwrap_or_default()
                        .clone_into(&mut rest.text);
                    check(&rest)
                } else {
                    match words.next() {
                        Some(next) => check(next),
                        None => Some(outside(&format!("the flag {text} of {how}"))),
                    }
                };
                if reason.is_some() {
                    return reason;
                }
            } else if !value && VALUE_LONG.contains(&text) {
                words.next();
            }
        } else if let Some(cluster) = text.strip_prefix('-').filter(|c| !c.is_empty()) {
            match short(cluster, &flags) {
                Short::Label(None) if !word.dynamic => {
                    let reason = match words.next() {
                        Some(next) => check(next),
                        None => Some(outside(&format!("the flag {text} of {how}"))),
                    };
                    if reason.is_some() {
                        return reason;
                    }
                }
                Short::Label(rest) => {
                    let mut value = word.clone();
                    rest.unwrap_or_default().clone_into(&mut value.text);
                    if let Some(reason) = check(&value) {
                        return Some(reason);
                    }
                }
                Short::Value(rest) => {
                    if rest.is_none() && !word.dynamic {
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
    /// The label flag, with its value when the word holds one.
    Label(Option<&'a str>),
    /// Another flag that takes a value, with its value when the word holds
    /// one.
    Value(Option<&'a str>),
    /// Only flags that take no value, or ones the rule does not know.
    Bools,
}

/// The value a cluster holds after a flag that takes one, `rest` being
/// the text after the flag's letter: pflag drops one `=` there when text
/// follows it (`parseSingleShortArg`), so `-l=x` gives `x` and `-l=`
/// gives `=`.
pub fn inline(rest: &str) -> Option<&str> {
    match rest.strip_prefix('=') {
        Some(value) if !value.is_empty() => Some(value),
        _ if rest.is_empty() => None,
        _ => Some(rest),
    }
}

fn short<'a>(cluster: &'a str, flags: &Flags) -> Short<'a> {
    for (at, c) in cluster.char_indices() {
        let rest = cluster.get(at + c.len_utf8()..).unwrap_or_default();
        if Some(c) == flags.short {
            return Short::Label(inline(rest));
        }
        if flags.values.contains(c) {
            return Short::Value(inline(rest));
        }
        if !flags.bools.contains(c) {
            return Short::Bools;
        }
    }
    Short::Bools
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Word {
        let mut w = Word::default();
        w.text = text.to_owned();
        w
    }

    #[test]
    fn names_that_only_fold_to_the_ready_label_count_as_it() {
        assert!(same("status ready", "\u{17f}tatus ready"));
        assert!(same("kanban", "\u{212a}anban"));
        assert!(same("Queue Me", " queue me "));
        assert!(!same("status ready", "status-ready"));
    }

    #[test]
    fn a_label_flag_with_no_value_or_one_filled_in_from_outside_is_refused() {
        let labels = vec!["queue me".to_owned()];
        for args in [
            &["issue", "edit", "5", "--add-label"][..],
            &["issue", "edit", "5", "--add-label", "{}"],
            &["issue", "edit", "5", "--add-label={}"],
            &["issue", "create", "-t", "x", "-l"],
            &["issue", "create", "-t", "x", "-l", "a,{}"],
            &["label", "edit", "bug", "-n"],
        ] {
            let words: Vec<Word> = args.iter().map(|t| word(t)).collect();
            let (group, rest) = (args[0], &words[..]);
            assert!(
                gh(group, Some(args[1]), rest, &labels).is_some(),
                "{args:?}"
            );
        }
        let words: Vec<Word> = ["issue", "edit", "5", "--add-label", "bug"]
            .iter()
            .map(|t| word(t))
            .collect();
        assert!(gh("issue", Some("edit"), &words, &labels).is_none());
    }
}
