//! Fails when code steps around the workspace lints.
//!
//! Two ways round them that clippy itself does not catch:
//!
//! - a lint attribute that allows or expects a lint, in any Rust file,
//!   written directly or through `cfg_attr` (clippy's `allow_attributes`
//!   lint catches only the plain allow form);
//! - a crate whose Cargo.toml does not take the workspace lints, with
//!   exactly `[lints]` and `workspace = true`, which silently drops every
//!   denial.
//!
//! Looks at tracked files and at untracked ones git would pick up, like
//! scripts/check-jsonl.sh. Run by `just check` and so by CI and the
//! pre-commit hook. Exit 0 passes, 1 fails with each problem on standard
//! error.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::process;

/// How long each git call may take.
const GIT_LIMIT: Duration = Duration::from_secs(60);

/// Whitespace as Rust's lexer reads it between the tokens of an attribute:
/// Unicode whitespace, and the two direction marks it also skips.
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{200E}' || c == '\u{200F}'
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

struct Scan<'a> {
    src: &'a [char],
}

impl Scan<'_> {
    fn at(&self, i: usize) -> Option<char> {
        self.src.get(i).copied()
    }

    fn skip_space(&self, mut i: usize) -> usize {
        while self.at(i).is_some_and(is_space) {
            i += 1;
        }
        i
    }

    fn word_at(&self, i: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(n, c)| self.at(i + n) == Some(c))
    }

    /// The index past `allow(` or `expect(` at `i`, spaces allowed before
    /// the bracket.
    fn lint_call(&self, i: usize) -> Option<usize> {
        let word = ["allow", "expect"]
            .into_iter()
            .find(|w| self.word_at(i, w))?;
        let after = self.skip_space(i + word.len());
        (self.at(after) == Some('(')).then_some(after + 1)
    }

    /// Where an escape that starts with the `#` at `i` ends: an attribute,
    /// inner or outer, that calls allow or expect, directly or inside
    /// `cfg_attr`, with any spacing.
    fn escape_at(&self, i: usize) -> Option<usize> {
        let mut j = self.skip_space(i + 1);
        if self.at(j) == Some('!') {
            j += 1;
        }
        j = self.skip_space(j);
        if self.at(j) != Some('[') {
            return None;
        }
        j = self.skip_space(j + 1);
        if let Some(end) = self.lint_call(j) {
            return Some(end);
        }
        if !self.word_at(j, "cfg_attr") {
            return None;
        }
        j = self.skip_space(j + "cfg_attr".len());
        if self.at(j) != Some('(') {
            return None;
        }
        j += 1;
        while let Some(c) = self.at(j) {
            if c == ']' {
                return None;
            }
            let starts_word = j == 0 || !self.at(j - 1).is_some_and(is_word_char);
            if starts_word && let Some(end) = self.lint_call(j) {
                return Some(end);
            }
            j += 1;
        }
        None
    }
}

/// The line numbers where `text` allows or expects a lint.
#[must_use]
pub fn lint_escapes(text: &str) -> Vec<usize> {
    let src: Vec<char> = text.chars().collect();
    let scan = Scan { src: &src };
    let mut found = Vec::new();
    let mut i = 0;
    while i < src.len() {
        if src.get(i) == Some(&'#')
            && let Some(end) = scan.escape_at(i)
        {
            let line = src
                .get(..i)
                .unwrap_or_default()
                .iter()
                .filter(|c| **c == '\n')
                .count();
            found.push(line + 1);
            i = end;
        } else {
            i += 1;
        }
    }
    found
}

/// A table heading, `[name]` or `[[name]]`, with an optional comment after
/// it: the name, quotes and spacing trimmed.
fn heading(line: &str) -> Option<String> {
    let line = line.trim_start();
    let (inner, rest) = if let Some(body) = line.strip_prefix("[[") {
        body.split_once("]]")?
    } else {
        line.strip_prefix('[')?.split_once(']')?
    };
    if inner.is_empty() || inner.contains(']') {
        return None;
    }
    let rest = rest.trim_start();
    if !(rest.is_empty() || rest.starts_with('#')) {
        return None;
    }
    Some(inner.trim().trim_matches('"').to_owned())
}

/// A `key = value` line: the key as written, and the value with any
/// comment and spacing gone.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || "_.\"'-".contains(c)))
        .unwrap_or(line.len());
    if end == 0 {
        return None;
    }
    let (name, rest) = line.split_at(end);
    let value = rest.trim_start().strip_prefix('=')?.trim_start();
    let value = value.split('#').next().unwrap_or_default().trim_end();
    Some((name, value))
}

/// True when the Cargo.toml has a `[lints]` table holding only `workspace =
/// true`, and no other lints table or dotted lints key.
#[must_use]
pub fn takes_workspace_lints(manifest: &str) -> bool {
    let mut section: Option<String> = None;
    let mut found = false;
    for line in manifest.split('\n') {
        if let Some(name) = heading(line) {
            if name.starts_with("lints.") {
                return false;
            }
            section = Some(name);
            continue;
        }
        let Some((name, value)) = key_value(line) else {
            continue;
        };
        match section.as_deref() {
            None if name.starts_with("lints") => return false,
            Some("lints") => {
                if name != "workspace" || value != "true" {
                    return false;
                }
                found = true;
            }
            _ => {}
        }
    }
    found
}

fn git(root: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.args(args);
    if let Some(root) = root {
        command.current_dir(root);
    }
    let out = process::run(&mut command, GIT_LIMIT)?;
    if out.code != Some(0) {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            out.stderr.trim()
        ));
    }
    Ok(out.stdout)
}

/// The tracked and untracked files matching `pattern`. Listed with `-z`,
/// so a path with spaces or letters beyond ASCII comes back as it is,
/// rather than quoted and then missed.
fn files(root: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let out = git(
        Some(root),
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            pattern,
        ],
    )?;
    Ok(out
        .split('\0')
        .filter(|line| !line.is_empty() && root.join(line).exists())
        .map(PathBuf::from)
        .collect())
}

/// Every lint escape and every crate that drops the workspace lints, in
/// the repo at `root`, as messages.
///
/// # Errors
///
/// A message when git cannot list the files.
pub fn problems(root: &Path) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    for path in files(root, "*.rs")? {
        match std::fs::read_to_string(root.join(&path)) {
            Ok(text) => {
                for line in lint_escapes(&text) {
                    problems.push(format!(
                        "{}:{line}: a lint attribute that allows or expects a lint. Fix the code instead.",
                        path.display()
                    ));
                }
            }
            Err(err) => problems.push(format!("{}: could not read it: {err}", path.display())),
        }
    }
    for path in files(root, "*Cargo.toml")? {
        if path == Path::new("Cargo.toml") {
            continue; // the workspace itself, which declares the lints
        }
        match std::fs::read_to_string(root.join(&path)) {
            Ok(text) if takes_workspace_lints(&text) => {}
            Ok(_) => problems.push(format!(
                "{}: needs exactly `[lints]` with `workspace = true`, so the workspace lints apply.",
                path.display()
            )),
            Err(err) => problems.push(format!("{}: could not read it: {err}", path.display())),
        }
    }
    Ok(problems)
}

/// `check-lints`: checks the repo the current folder sits in. Returns the
/// exit code.
#[must_use]
pub fn main() -> u8 {
    let found = git(None, &["rev-parse", "--show-toplevel"])
        .map(|root| PathBuf::from(root.trim()))
        .and_then(|root| problems(&root));
    match found {
        Ok(problems) if problems.is_empty() => 0,
        Ok(problems) => {
            for problem in problems {
                eprintln!("check-lints: {problem}");
            }
            1
        }
        Err(err) => {
            eprintln!("check-lints: {err}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The attribute names spelt in capitals, so this file holds no real
    /// lint escape for the check to find in itself.
    fn rust(text: &str) -> String {
        text.replace("ALLOW", "allow").replace("EXPECT", "expect")
    }

    #[test]
    fn lint_escapes_are_found() {
        for text in [
            "#[ALLOW(clippy::unwrap_used)]\nfn f() {}",
            "#![ALLOW(dead_code)]",
            "#[EXPECT(clippy::panic)]",
            "#![EXPECT(unused)]",
            "# [ ALLOW (dead_code)]",
            "#[cfg_attr(test, ALLOW(clippy::unwrap_used))]",
            "#[cfg_attr(\n    test,\n    EXPECT(dead_code)\n)]",
        ] {
            assert!(!lint_escapes(&rust(text)).is_empty(), "{text}");
        }
    }

    #[test]
    fn clean_code_passes() {
        for text in [
            "#[derive(Debug)]\nstruct S;",
            "#[must_use]\nfn f() {}",
            "#[cfg_attr(test, derive(Debug))]",
            "let allowed = true;",
            "#[deny(clippy::unwrap_used)]",
            "#[cfg_attr(test, disallowed(x))]",
            "#[cfg_attr(test, derive(Debug))] fn ALLOW() {}",
        ] {
            assert_eq!(lint_escapes(&rust(text)), Vec::<usize>::new(), "{text}");
        }
    }

    #[test]
    fn line_numbers() {
        assert_eq!(lint_escapes(&rust("a\nb\n#[ALLOW(x)]\n")), [3]);
        assert_eq!(lint_escapes(&rust("#[ALLOW(x)]\n#![EXPECT(y)]")), [1, 2]);
    }

    #[test]
    fn crate_manifests() {
        let good = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n";
        assert!(takes_workspace_lints(good));
        for bad in [
            "[package]\nname = \"x\"\n",
            "[lints]\nworkspace = false\n",
            "[lints.clippy]\nunwrap_used = \"allow\"\n",
            "[lints]\nworkspace = true\n\n[lints.rust]\nunsafe_code = \"allow\"\n",
            "[lints]\nworkspace = true\nclippy = {}\n",
            "lints.workspace = true\n[package]\nname = \"x\"\n",
        ] {
            assert!(!takes_workspace_lints(bad), "{bad}");
        }
    }

    #[test]
    fn array_tables_and_comments_are_headings() {
        assert!(takes_workspace_lints(
            "[package]\nname = \"x\"\n\n[lints] # the workspace's\nworkspace = true # always\n\n[[bin]]\nname = \"x\"\n"
        ));
        assert!(takes_workspace_lints(
            "[[bin]]\nname = \"x\"\npath = \"src/main.rs\"\n\n[lints]\nworkspace = true\n"
        ));
    }
}
