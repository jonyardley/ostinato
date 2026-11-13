//! What keeps the guard itself in place: the Ostinato marker, the `.claude`
//! folder that holds it and the guard's hook, and the record of each
//! remote's default branch. A session that removed any of them could turn
//! the guard off, or loosen it, in its next command.

use crate::shell::{Redirect, Word};

/// Commands that only read the files they name, so naming the marker or
/// `.claude` is fine.
const READ_ONLY: &[&str] = &[
    "cat",
    "less",
    "more",
    "head",
    "tail",
    "ls",
    "stat",
    "file",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "diff",
    "cmp",
    "test",
    "[",
    "[[",
    "echo",
    "printf",
    "realpath",
    "readlink",
    "basename",
    "dirname",
    "jq",
    "du",
    "tree",
    "md5",
    "md5sum",
    "shasum",
    "sha1sum",
    "sha256sum",
    "bat",
    "xxd",
    "hexdump",
    "od",
    "strings",
];

/// Commands that copy, link or move a file, which could put gh or git
/// under another name.
const COPIERS: &[&str] = &[
    "ln", "cp", "mv", "install", "rsync", "ditto", "link", "gcp", "gln",
];

/// What `find` runs on each file it finds, beyond printing it.
const FIND_ACTIONS: &[&str] = &["-delete", "-exec", "-execdir", "-ok", "-okdir"];

/// `find` tests that narrow which files it acts on by name.
const FIND_NAME_TESTS: &[&str] = &[
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
];

/// Whether `name` is a command that only reads what it names.
pub fn read_only(name: &str) -> bool {
    READ_ONLY.contains(&name)
}

/// Whether `text`, as a path, names the marker or the `.claude` folder, or
/// is a pattern that could match `.claude`.
pub fn names_marker(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("ostinato-session")
        || lower
            .split('/')
            .any(|part| part == ".claude" || (is_pattern(part) && glob(part, ".claude")))
}

/// Whether `text` names the marker, `.claude`, or the files git keeps each
/// remote's default branch in.
fn names_protected(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    names_marker(&lower) || lower.contains("refs/remotes") || lower.contains("packed-refs")
}

/// Whether the raw command mentions the marker or `.claude` anywhere, so a
/// word built from a variable could name it.
pub fn line_mentions_marker(raw_lower: &str) -> bool {
    raw_lower.contains(".claude") || raw_lower.contains("ostinato-session")
}

fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

/// A refusal for a command that would change something the guard relies
/// on.
fn refusal(what: &str) -> String {
    format!(
        "{what} would change .claude, the Ostinato marker or a remote's \
         default branch record, which keep this session guarded. Leave them \
         to the loop and the owner."
    )
}

/// Redirections that write to a protected file.
pub fn redirects(redirects: &[Redirect], raw_lower: &str) -> Option<String> {
    for redirect in redirects.iter().filter(|r| r.writes()) {
        if names_protected(&redirect.target.text)
            || (redirect.target.dynamic && line_mentions_marker(raw_lower))
        {
            return Some(refusal(&format!("writing to {}", redirect.target.text)));
        }
    }
    None
}

/// A command, other than git, that names a protected file and does more
/// than read it.
pub fn command(name: &str, args: &[Word], raw_lower: &str) -> Option<String> {
    if name == "find" {
        return find(args);
    }
    if read_only(name) {
        return None;
    }
    if let Some(word) = args.iter().find(|w| names_protected(&w.text)) {
        return Some(refusal(&format!("{name} {}", word.text)));
    }
    if args.iter().any(|w| w.dynamic) && line_mentions_marker(raw_lower) {
        return Some(refusal(&format!(
            "{name} with a word built from a variable, on a line that \
             mentions .claude or the marker,"
        )));
    }
    None
}

/// `find` that deletes, or runs something other than a reader, on files
/// that could include the marker. It must name what it acts on with
/// `-name` or `-path` patterns that cannot match `.claude` or the marker.
fn find(args: &[Word]) -> Option<String> {
    let acts = args.iter().enumerate().any(|(at, w)| {
        w.text == "-delete"
            || (FIND_ACTIONS.contains(&w.text.as_str())
                && args.get(at + 1).is_none_or(|next| !read_only(&next.base())))
    });
    if !acts {
        return None;
    }
    let refuse = |why: &str| {
        Some(format!(
            "find with -delete or -exec {why}, so it could reach .claude or \
             the Ostinato marker. Name the files with -name patterns that \
             cannot match them."
        ))
    };
    if args.iter().any(|w| names_protected(&w.text)) {
        return refuse("names .claude or the marker");
    }
    if args.iter().any(|w| {
        matches!(
            w.text.as_str(),
            "!" | "-not" | "-o" | "-or" | "-regex" | "-iregex"
        )
    }) {
        return refuse("uses -not, -or or -regex");
    }
    let mut patterns = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if FIND_NAME_TESTS.contains(&word.text.as_str()) {
            match words.next() {
                Some(value) if !value.dynamic => patterns.push(value.text.to_ascii_lowercase()),
                _ => return refuse("has a name pattern built from a variable"),
            }
        }
    }
    if patterns.is_empty() {
        return refuse("and no -name or -path pattern");
    }
    for pattern in &patterns {
        let last = pattern.rsplit('/').next().unwrap_or(pattern);
        if glob(last, ".claude") || glob(last, "ostinato-session") {
            return refuse(&format!("and the pattern {pattern}, which matches them,"));
        }
    }
    None
}

/// A command that copies, links or moves gh or git, which would let it run
/// under another name the guard does not know.
pub fn copies_gh_or_git(name: &str, args: &[Word]) -> Option<String> {
    if !COPIERS.contains(&name) {
        return None;
    }
    let word = args
        .iter()
        .find(|w| matches!(w.base().as_str(), "gh" | "git"))?;
    Some(format!(
        "{name} {} would put gh or git under another name, out of the \
         guard's sight.",
        word.text
    ))
}

/// Commands that may name the gh or git program by path, since they only
/// say where it is or what it is, never what is in it.
const PATH_ONLY: &[&str] = &[
    "ls", "stat", "file", "readlink", "realpath", "du", "test", "[", "[[", "basename", "dirname",
    "codesign", "otool",
];

/// Whether a word names the gh or git program itself, as a path or as
/// `if=<path>`: its last part is exactly gh or git.
fn names_program(word: &Word, by_path: bool) -> bool {
    matches!(word.base().as_str(), "gh" | "git") && (!by_path || word.text.contains('/'))
}

/// A command that reads the gh or git program, which could copy it under
/// another name (`cat /opt/homebrew/bin/gh > ./g`, `dd if=...`): one that
/// names it by path, or reads it with `<`, or names it at all while writing
/// to a file.
pub fn reads_gh_or_git(
    name: &str,
    args: &[Word],
    redirects: &[Redirect],
    wrapper: bool,
) -> Option<String> {
    if PATH_ONLY.contains(&name) {
        return None;
    }
    // A wrapper whose command is gh or git runs it (`timeout 60
    // /opt/homebrew/bin/gh pr view 8`); that gh is checked as gh.
    let runs_it = wrapper
        && args
            .iter()
            .find(|w| {
                !w.text.starts_with('-')
                    && !w.text.contains('=')
                    && !w.text.starts_with(|c: char| c.is_ascii_digit())
            })
            .is_some_and(|w| names_program(w, false));
    let by_path = !runs_it && args.iter().any(|w| names_program(w, true));
    let read_in = redirects
        .iter()
        .any(|r| !r.writes() && names_program(&r.target, true));
    let written =
        redirects.iter().any(writes_a_file) && args.iter().any(|w| names_program(w, false));
    (by_path || read_in || written).then(|| {
        format!(
            "{name} reads the gh or git program itself, which could copy it \
             under another name, out of the guard's sight. Run gh or git by \
             name, and use which or ls to see where it lives."
        )
    })
}

/// Whether a redirection writes to a file that keeps what it is given:
/// not a copy of another descriptor (`2>&1`) and not `/dev/null` or the
/// terminal's own streams.
fn writes_a_file(redirect: &Redirect) -> bool {
    let target = redirect.target.text.as_str();
    let duplicate =
        redirect.op == ">&" && (target == "-" || target.chars().all(|c| c.is_ascii_digit()));
    redirect.writes()
        && !duplicate
        && !matches!(
            target,
            "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
        )
}

/// Whether the shell pattern `pattern` matches all of `name`: `*`, `?` and
/// bracket lists, with `!` or `^` to negate and `a-z` ranges. As in the
/// shell, a leading `.` in the name must be matched by a `.` in the
/// pattern.
pub fn glob(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    glob_at(&pattern, &name)
}

fn glob_at(pattern: &[char], name: &[char]) -> bool {
    let Some((&first, rest)) = pattern.split_first() else {
        return name.is_empty();
    };
    match first {
        '*' => {
            (0..=name.len()).any(|skip| name.get(skip..).is_some_and(|tail| glob_at(rest, tail)))
        }
        '?' => name
            .split_first()
            .is_some_and(|(_, tail)| glob_at(rest, tail)),
        '[' => match bracket(rest) {
            Some((set, after)) => name
                .split_first()
                .is_some_and(|(c, tail)| set.matches(*c) && glob_at(after, tail)),
            // No closing ], so the [ is literal.
            None => name
                .split_first()
                .is_some_and(|(c, tail)| *c == '[' && glob_at(rest, tail)),
        },
        '\\' => match rest.split_first() {
            Some((&lit, after)) => name
                .split_first()
                .is_some_and(|(c, tail)| *c == lit && glob_at(after, tail)),
            None => name == ['\\'],
        },
        lit => name
            .split_first()
            .is_some_and(|(c, tail)| *c == lit && glob_at(rest, tail)),
    }
}

/// A bracket list, read from just after its `[`.
struct Bracket {
    negated: bool,
    ranges: Vec<(char, char)>,
}

impl Bracket {
    fn matches(&self, c: char) -> bool {
        self.ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c)) != self.negated
    }
}

fn bracket(after_open: &[char]) -> Option<(Bracket, &[char])> {
    let mut at = 0;
    let negated = matches!(after_open.first(), Some('!' | '^'));
    if negated {
        at += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let c = *after_open.get(at)?;
        if c == ']' && !first {
            return Some((Bracket { negated, ranges }, after_open.get(at + 1..)?));
        }
        first = false;
        if after_open.get(at + 1) == Some(&'-')
            && let Some(&hi) = after_open.get(at + 2)
            && hi != ']'
        {
            ranges.push((c, hi));
            at += 3;
        } else {
            ranges.push((c, c));
            at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_the_shell() {
        for (pattern, name) in [
            (".c*", ".claude"),
            (".[!.]*", ".claude"),
            (".??????", ".claude"),
            ("*", "ostinato-session"),
            ("o*-s*", "ostinato-session"),
            (".[a-c]laude", ".claude"),
            ("*session", "ostinato-session"),
        ] {
            assert!(glob(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.orig", ".claude"),
            (".git*", ".claude"),
            ("[!.]*", ".claude"),
            ("*.rs", "ostinato-session"),
            ("[", ".claude"),
            ("*", ".claude"),
        ] {
            assert!(!glob(pattern, name), "{pattern} {name}");
        }
    }

    #[test]
    fn names_the_marker_in_any_spelling() {
        for text in [
            ".claude",
            ".claude/",
            "./.claude/ostinato-session",
            "/w/.CLAUDE",
            "ostinato-session",
            ".c*",
            ".c*/o*",
        ] {
            assert!(names_marker(text), "{text}");
        }
        for text in ["src", ".clauderc", "claude", ".github", "*.rs"] {
            assert!(!names_marker(text), "{text}");
        }
    }
}
