//! Claude Code `PreToolUse` hook for Bash and Monitor, the two tools that
//! run a shell command, set in .claude/settings.json. The settings run the
//! copy `just install-hooks` puts in the home folder, never a build from
//! the worktree, which a sandboxed command could rewrite.
//!
//! Before an agent's `gh pr ready` on an Ostinato pull request, it reads
//! the PR's live description and refuses the call while "## Look at" or
//! "## Review" is empty or a placeholder, by the same rules as `pr-body`.
//! CI skips that check on drafts, so this is where an unfinished
//! description is caught. `gh pr ready --undo` goes back to draft and
//! always passes. Pull requests in other repos are left alone.
//!
//! Exit 2 refuses the call, with the reason on standard error; exit 0 lets
//! it through. Claude Code blocks only on exit 2, so the hook fails closed:
//! an event it cannot read, a command it cannot follow, a repo it cannot
//! work out or a description it cannot fetch is refused, and so is any
//! error or panic of its own. The settings entry turns a missing or broken
//! binary into a refusal too, and so does an installed copy older than
//! the [`HOOK_VERSION`] the settings name.
//!
//! How a command is read. A command that mentions a gh word, expands
//! anything or holds a pattern is read by the guard crate's shell reader
//! ([`ostinato_guard::parse`]), the same one `osti guard` uses, so the two
//! cannot drift apart; one it cannot follow is refused. Whether it
//! mentions gh, and ready or merge, is read from its text and from the
//! words the reader finds, expansions left out, so `g$()h` counts as gh.
//! Ready or merge only in values gh reads as data (`--json`, `--jq`,
//! `-q`, `--template`, `-t`), in a line that expands nothing and runs
//! only gh and commands that just read and print, does not count, and nor does a pattern word that is only an
//! argument of a plain command in a line that never mentions gh or names a
//! command by a variable.
//! Every `gh pr ready` in it is checked, not only the first. When the
//! command mentions gh and ready or merge, anything that could hide what
//! runs is refused rather than guessed at: command substitution,
//! backticks, subshells, process substitution, a heredoc that expands,
//! the common places bash reads arithmetic (`((`, `[[`, `$[`, subscripts,
//! `${v:x}`, `${!y}`, `declare` and its kin), which can run a
//! substitution a variable holds,
//! except in text bash reads literally and that the command given it only
//! ever reads as data: single-quoted arguments of echo, grep, egrep,
//! fgrep, osti or jq, the single-quoted value of gh's `--jq`, `-q`,
//! `--template` or `-t` under a built-in gh command such as `pr` or `api`,
//! and the body of a quoted heredoc (`<<'EOF'`, `<<"EOF"`, `<<\EOF`) fed
//! to cat, jq, grep or such a gh command. Single-quoted text anywhere
//! else, such as `printf -v 'a[x]'`, `PS4='${v:x}'` or `gh pr comment
//! --body '((x))'`, and a quoted heredoc fed to anything else, is still
//! refused. Also refused:
//! bash's `$"..."` quoting, text holding `$(` or a backtick, a wrapper
//! such as `bash -c`, `eval`, `let`, `xargs`, `env` or `sudo`, gh given as
//! an argument to anything, a shell function, and a command name built
//! from a variable or a pattern. `gh api` calls
//! that mark a pull request ready or merge one are refused outright, since
//! which pull request cannot be told from the call. A `case` statement in
//! a command the hook reads is refused too, as it was before the reader
//! learnt to follow one.

use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ostinato_guard::{HEADERS, LEADING_RESERVED, Word, is_wrapper, parse};
use serde_json::Value;

use crate::pr_body;
use crate::process;

/// The exit code that refuses the call.
pub const REFUSE: u8 = 2;

/// What every refusal starts with, so it is clear which hook spoke.
pub const PREFIX: &str = "Blocked by the gh pr ready hook (ostinato-repo-tools ready-hook): ";

/// The hook's version. The settings name the version they expect, and an
/// installed copy older than that refuses every command until `just
/// install-hooks` runs again; settings expecting this version or an older
/// one pass. A rule change raises this first, and only once that has merged
/// and been installed does a later pull request raise the settings' number,
/// so no worktree expects a version its installed copy lacks
/// (docs/repo-hooks.md).
pub const HOOK_VERSION: u32 = 1;

/// The repo this hook guards, as owner and name.
const THIS_REPO: (&str, &str) = ("jonyardley", "ostinato");

/// The Claude Code tools that run a shell command given as
/// `tool_input.command`: Bash, and Monitor, which runs its command in the
/// background and streams what it prints.
pub const SHELL_TOOLS: &[&str] = &["Bash", "Monitor"];

/// How pflag spells true for a bool flag given as `--undo=VALUE`.
const TRUE_WORDS: &[&str] = &["true", "t", "1"];

/// Separators after which a command runs in a subshell.
const SUBSHELL_SEPS: &[&str] = &["|", "|&", "&"];

/// How long git may take to list a folder's remotes.
const GIT_LIMIT: Duration = Duration::from_secs(10);

/// The hook refuses the command, saying why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    fn new(why: impl Into<String>) -> Self {
        Self(why.into())
    }
}

/// A value read from the command, such as the repo `-R` names, and whether
/// the shell computes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Given {
    text: String,
    dynamic: bool,
}

/// A `gh pr ready` the command runs: which PR, the repo it names if it
/// names one, the directory it runs in, and any `GH_REPO` the command or
/// the environment sets (`?` for one the hook cannot read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyCall {
    pub pr: Option<String>,
    pub repo: Option<String>,
    pub cwd: Option<PathBuf>,
    pub env_repos: Vec<String>,
}

/// What the hook asks of the outside world, so tests can stand in for gh
/// and git.
pub trait Host {
    /// The PR's live description.
    ///
    /// # Errors
    ///
    /// A message when it cannot be read.
    fn fetch_body(
        &self,
        pr: Option<&str>,
        cwd: Option<&Path>,
        repo: Option<&str>,
    ) -> Result<String, String>;

    /// The URLs of the git remotes in `cwd`.
    ///
    /// # Errors
    ///
    /// A message when git cannot say.
    fn remote_urls(&self, cwd: &Path) -> Result<Vec<String>, String>;
}

/// The real gh and git.
#[derive(Debug, Clone, Copy, Default)]
pub struct Real;

impl Host for Real {
    fn fetch_body(
        &self,
        pr: Option<&str>,
        cwd: Option<&Path>,
        repo: Option<&str>,
    ) -> Result<String, String> {
        pr_body::fetch_body(pr, cwd, repo)
    }

    fn remote_urls(&self, cwd: &Path) -> Result<Vec<String>, String> {
        let mut command = Command::new("git");
        command.arg("-C").arg(cwd).args(["remote", "-v"]);
        let out = process::run(&mut command, GIT_LIMIT)?;
        if out.code != Some(0) {
            let stderr = out.stderr.trim();
            return Err(if stderr.is_empty() {
                format!("git exited {:?}", out.code)
            } else {
                stderr.to_owned()
            });
        }
        Ok(out
            .stdout
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1))
            .map(str::to_owned)
            .collect())
    }
}

/// gh as a word of its own, once quotes and backslashes are gone, so
/// `g"h"` and `\gh` count but "github" and "high" do not.
fn mentions_gh(plain: &str) -> bool {
    let chars: Vec<char> = plain.chars().collect();
    let before = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let after = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
    chars.windows(2).enumerate().any(|(at, pair)| {
        matches!(pair, [g, h] if g.eq_ignore_ascii_case(&'g') && h.eq_ignore_ascii_case(&'h'))
            && (at == 0 || !chars.get(at - 1).copied().is_some_and(before))
            && !chars.get(at + 2).copied().is_some_and(after)
    })
}

/// `NAME=` or `NAME+=` at the start of a word: an assignment.
fn is_assignment(text: &str) -> bool {
    let mut chars = text.chars();
    if !chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        return false;
    }
    let rest: &str = chars.as_str();
    let name_end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let tail = rest.get(name_end..).unwrap_or_default();
    tail.starts_with('=') || tail.starts_with("+=")
}

/// gh's arguments split into positional words, flag words, and the value
/// of `-R` or `--repo` in any of its spellings.
fn gh_args(words: &[Word]) -> (Vec<&Word>, Vec<&Word>, Option<Given>) {
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    let mut repo = None;
    let mut only_positional = false;
    let mut i = 0;
    while let Some(word) = words.get(i) {
        let text = word.text.as_str();
        if only_positional || !text.starts_with('-') || text == "-" {
            positional.push(word);
        } else if text == "--" {
            only_positional = true;
        } else if text == "-R" || text == "--repo" {
            flags.push(word);
            repo = Some(match words.get(i + 1) {
                Some(value) => {
                    i += 1;
                    Given {
                        text: value.text.clone(),
                        dynamic: value.dynamic,
                    }
                }
                None => Given {
                    text: String::new(),
                    dynamic: true,
                },
            });
        } else if let Some(value) = text.strip_prefix("--repo=") {
            flags.push(word);
            repo = Some(Given {
                text: value.to_owned(),
                dynamic: word.dynamic,
            });
        } else if let Some(value) = text.strip_prefix("-R") {
            flags.push(word);
            repo = Some(Given {
                text: value.trim_start_matches('=').to_owned(),
                dynamic: word.dynamic,
            });
        } else {
            flags.push(word);
        }
        i += 1;
    }
    (positional, flags, repo)
}

fn is_undo(flags: &[&Word]) -> bool {
    let mut undo = false;
    for flag in flags {
        if flag.text == "--undo" {
            undo = true;
        } else if let Some(value) = flag.text.strip_prefix("--undo=") {
            undo = TRUE_WORDS.contains(&value.to_lowercase().as_str());
        }
    }
    undo
}

/// Every index where `needle` starts in `text`, overlapping or not.
fn starts(text: &str, needle: &str) -> Vec<usize> {
    text.match_indices(needle).map(|(at, _)| at).collect()
}

/// `key` at the start of `token` or straight after an `=`.
fn assigns(token: &str, key: &str) -> bool {
    starts(token, key)
        .into_iter()
        .any(|at| at == 0 || token.get(..at).is_some_and(|b| b.ends_with('=')))
}

/// What follows `pulls/` at the start of `token` or after a `/`, for each
/// place it does.
fn after_pulls(token: &str) -> Vec<&str> {
    starts(token, "pulls/")
        .into_iter()
        .filter(|&at| at == 0 || token.get(..at).is_some_and(|b| b.ends_with('/')))
        .filter_map(|at| token.get(at + "pulls/".len()..))
        .collect()
}

/// `pulls/N/merge`, with an optional `/` after it.
fn is_merge_path(token: &str) -> bool {
    after_pulls(token).into_iter().any(|rest| {
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        rest.strip_suffix("/merge")
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
    })
}

/// `pulls/N`, with an optional `/` after it.
fn is_pull_path(token: &str) -> bool {
    after_pulls(token).into_iter().any(|rest| {
        let id = rest.strip_suffix('/').unwrap_or(rest);
        !id.is_empty() && !id.contains('/')
    })
}

/// Refuses a gh api call that marks a pull request ready or merges one,
/// or whose GraphQL query the hook cannot see.
fn check_api(words: &[Word], strict: bool) -> Result<(), Refusal> {
    let lowered: Vec<String> = words.iter().map(|w| w.text.to_lowercase()).collect();
    let joined = lowered.join(" ");
    if joined.contains("markpullrequestreadyforreview") {
        return Err(Refusal::new(
            "gh api marks a pull request ready, which skips the description check. \
             Use `gh pr ready` instead.",
        ));
    }
    if [
        "mergepullrequest",
        "enablepullrequestautomerge",
        "enqueuepullrequest",
    ]
    .iter()
    .any(|name| joined.contains(name))
        || lowered.iter().any(|t| is_merge_path(t))
    {
        return Err(Refusal::new(
            "gh api merges a pull request. Agents never merge.",
        ));
    }
    if lowered.iter().any(|t| is_pull_path(t)) && lowered.iter().any(|t| assigns(t, "draft=")) {
        return Err(Refusal::new(
            "gh api changes a pull request's draft state, which skips the description check. \
             Use `gh pr ready` instead.",
        ));
    }
    if lowered.iter().any(|t| t == "graphql")
        && lowered
            .iter()
            .any(|t| t == "--input" || t.starts_with("--input=") || assigns(t, "query=@"))
    {
        return Err(Refusal::new(
            "gh api graphql reads its query from a file, so the hook cannot see whether it \
             marks a pull request ready. Pass the query inline.",
        ));
    }
    if strict && words.iter().any(|w| w.dynamic) {
        return Err(Refusal::new(
            "a gh api call in a command that mentions ready or merge uses a variable or a \
             substitution, so the hook cannot see what it does.",
        ));
    }
    Ok(())
}

/// The command's first word after any leading reserved words and
/// assignments, and the `GH_REPO=` among those assignments.
fn head_of(words: &[Word]) -> (usize, Option<Given>) {
    let mut i = 0;
    let mut prefix_repo = None;
    while let Some(word) = words.get(i) {
        let text = word.text.as_str();
        if LEADING_RESERVED.contains(&text) {
            i += 1;
        } else if is_assignment(text) {
            if let Some(value) = text.strip_prefix("GH_REPO=") {
                prefix_repo = Some(Given {
                    text: value.to_owned(),
                    dynamic: word.dynamic,
                });
            }
            i += 1;
        } else {
            break;
        }
    }
    (i, prefix_repo)
}

/// `~` and `~/...` with the home folder in place.
fn expand_home(target: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    match (home, target) {
        (Some(home), "~") => home,
        (Some(home), _) if target.starts_with("~/") => {
            format!("{home}{}", target.get(1..).unwrap_or_default())
        }
        _ => target.to_owned(),
    }
}

/// What the whole command says, which every simple command in it is read
/// against.
struct Context {
    /// The command mentions gh as a word.
    gh: bool,
    /// The command mentions ready or merge.
    strict: bool,
    /// Every `GH_REPO` the command or the environment sets.
    env_repos: Vec<String>,
}

/// Ready or merge in lower cased text.
fn mentions_ready_or_merge(lower: &str) -> bool {
    lower.contains("ready") || lower.contains("merge")
}

/// The command with every variable and parameter expansion (`$x`, `${x}`,
/// `$@`, `$1`) removed, and then quotes, backslashes, `$`, backticks and
/// parentheses, so `g$()h`, `g${x}h`, `re$@ady` and g and h around two
/// backticks read as gh and ready. A second, rougher look at what the command spells, for the
/// places the reader yields no words, such as inside `((...))`.
fn squashed(command: &str) -> String {
    let chars: Vec<char> = command.replace("\\\n", "").chars().collect();
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '$' {
            match chars.get(i + 1) {
                Some('{') => {
                    let close = chars
                        .get(i + 2..)
                        .and_then(|rest| rest.iter().position(|&ch| ch == '}'));
                    i = close.map_or(chars.len(), |at| i + 2 + at + 1);
                    continue;
                }
                Some(&next) if next.is_ascii_alphabetic() || next == '_' => {
                    i += 1;
                    while chars
                        .get(i)
                        .is_some_and(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    {
                        i += 1;
                    }
                    continue;
                }
                Some(&next) if next.is_ascii_digit() || "@*#?$!-".contains(next) => {
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        if !"\"'\\$`()".contains(c) {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Characters that make a shell pattern or a brace list, either of which
/// can spell a word the hook looks for, as `/opt/homebrew/bin/g?` can.
const PATTERN_CHARS: &[char] = &['*', '?', '[', '{'];

/// The command read, or `None` when it cannot run gh and so is not read at
/// all.
///
/// Whether the command mentions gh, and ready or merge, is read three
/// ways and any one counts: the text with quotes and backslashes removed,
/// the [`squashed`] text, and the words the reader finds, whose text
/// leaves expansions out, so `g$()h` reads as gh. ANSI-C quoting (`$'`)
/// can spell anything, so a command with one counts as mentioning ready,
/// and so does a pattern word, such as `rea?y`, unless [`inert_pattern`]
/// says it cannot name gh or what gh runs. Ready or merge only in values
/// gh reads as data ([`only_gh_data_mentions`]) does not count.
fn read(command: &str) -> Result<Option<(ostinato_guard::Parsed, bool, bool)>, Refusal> {
    let plain: String = command
        .replace("\\\n", "")
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    let squashed = squashed(command);
    let plain_lower = plain.to_lowercase();
    let squashed_lower = squashed.to_lowercase();
    let mut gh = mentions_gh(&plain) || mentions_gh(&squashed);
    let mut strict = mentions_ready_or_merge(&plain_lower)
        || mentions_ready_or_merge(&squashed_lower)
        || command.contains("$'");
    let expands = command.contains('$') || command.contains('`');
    let patterns = command.contains(PATTERN_CHARS);
    if !(gh || expands || patterns) {
        return Ok(None);
    }
    // The reader refuses a quote, backslash or backtick inside `((` or
    // `$((`; on a line already known to mention gh and ready or merge,
    // the text checks run first on the command as written, so when the
    // reader then fails the reason names the arithmetic. When the reader
    // succeeds, [`hidden`] checks again, letting through only literal text
    // whose commands match the ones the reader found.
    let early = if gh && strict {
        hidden_text(command, command, None).err()
    } else {
        None
    };
    // A command that expands anything or holds a pattern is always read,
    // since either can hide gh or ready; one the reader cannot follow is
    // refused.
    let parsed = parse(command).map_err(|err| {
        early.unwrap_or_else(|| {
            Refusal::new(format!(
                "could not read the command ({err}), and it could run gh."
            ))
        })
    })?;
    for word in parsed.commands.iter().flat_map(|cmd| &cmd.words) {
        gh = gh || mentions_gh(&word.text);
        strict = strict || mentions_ready_or_merge(&word.text.to_lowercase());
    }
    if strict
        && !expands
        && !command.contains("$'")
        && only_gh_data_mentions(&plain_lower, &squashed_lower, &parsed)
    {
        strict = false;
    }
    // A pattern word can spell ready, as `rea?y` does, so one counts as a
    // mention unless it is [`inert_pattern`]. That still refuses some
    // honest lines, such as a `for` loop over `*.rs` that runs a command
    // named by a variable; the hook leans strict.
    let computed_head = parsed.commands.iter().any(|cmd| {
        let (at, _) = head_of(&cmd.words);
        cmd.words.get(at).is_some_and(|w| w.dynamic)
    });
    strict = strict
        || parsed.commands.iter().any(|cmd| {
            cmd.words.iter().enumerate().any(|(at, w)| {
                w.dynamic
                    && w.text.contains(PATTERN_CHARS)
                    && (gh || computed_head || !inert_pattern(&cmd.words, at))
            })
        });
    if !(gh || (strict && (expands || patterns))) {
        return Ok(None);
    }
    // The guard's reader follows `case`; the Python hook this replaced
    // could not, and refused any command with one. Kept refused.
    if parsed.commands.iter().any(|cmd| {
        let (at, _) = head_of(&cmd.words);
        cmd.words
            .get(at)
            .is_some_and(|w| w.text == "case" && !w.dynamic)
    }) {
        return Err(Refusal::new(
            "could not read the command (a case statement, which this hook does not \
             follow), and it could run gh.",
        ));
    }
    if gh && strict {
        hidden(command, &parsed)?;
    }
    Ok(Some((parsed, gh, strict)))
}

/// How many times ready or merge stands in lower cased text.
fn ready_or_merge_count(lower: &str) -> usize {
    lower.matches("ready").count() + lower.matches("merge").count()
}

/// Commands that only read and print, and never run their arguments or
/// their input. A line whose ready or merge is only gh data may run these
/// beside gh and still be read loosely ([`only_gh_data_mentions`]). sort
/// is left out, since `--compress-program` runs a program on its input.
const READ_ONLY: &[&str] = &[
    "cat", "echo", "jq", "grep", "egrep", "fgrep", "head", "tail", "wc", "uniq", "cut", "tr",
    "column", "ls", "pwd", "true",
];

/// Whether argument `word` of gh, with `before` gh's arguments ahead of
/// it, is a value gh reads only as data ([`gh_flag_value`]): a list of
/// JSON fields (`--json`, except under `gh workflow run`, where it takes
/// no value), a jq filter, a Go template or a title, holding no `$`, so the
/// [`squashed`] text cannot drop any of its letters.
fn gh_data_value(before: &Before, word: &Word) -> bool {
    !word.dynamic
        && !word.text.contains('$')
        && gh_flag_value(before, &word.text, !before.gh_workflow_run())
}

/// Whether every ready or merge in a command that expands nothing stands
/// in a value gh reads only as data ([`gh_data_value`]), so that the
/// command mentions ready or merge only as data and need not be read
/// strictly. jq and Go templates do not run shell, so such a value cannot
/// itself hide a command. The conditions rule out only what in the same
/// line could run that value or gh's output: the reader found nothing
/// indirect, such as a subshell or a function; no word is computed, so no
/// substitution; every command is plain gh under a command
/// [`Before::gh_data_command`] accepts, or one in [`READ_ONLY`], named
/// without a path, so no wrapper, `awk`, `git`, `read`, declaring builtin
/// or gh alias runs; no gh appears as an argument; and the text holds no
/// `((` or `[[`, which read a value as arithmetic. They do not catch a
/// value written to a file and run later, by this line or another, nor
/// string building that main already lets through, such as `printf`
/// piped to `xargs` and a command named by a variable.
///
/// Every word the reader finds, assignments included, must hold ready or
/// merge only in those values, and the lower cased text, with quotes and
/// backslashes removed (`plain_lower`) or [`squashed`] (`squashed_lower`),
/// no more often than those values do. Both only remove characters, none
/// of them a letter, from what a literal value's word holds, so neither
/// can hold fewer mentions there than the value, and a mention anywhere
/// else, such as in a heredoc body where the reader finds no words, makes
/// the count larger.
fn only_gh_data_mentions(
    plain_lower: &str,
    squashed_lower: &str,
    parsed: &ostinato_guard::Parsed,
) -> bool {
    if !parsed.indirect.is_empty() || plain_lower.contains("((") || plain_lower.contains("[[") {
        return false;
    }
    let mut data = 0;
    for cmd in &parsed.commands {
        if cmd.words.iter().any(|w| w.dynamic) {
            return false;
        }
        let (head, _) = head_of(&cmd.words);
        let name = cmd.words.get(head).map(|w| w.text.as_str());
        let gh = name == Some("gh");
        if name.is_some_and(|n| !gh && !READ_ONLY.contains(&n)) {
            return false;
        }
        let mut before = Before::default();
        for (at, word) in cmd.words.iter().enumerate() {
            let mentions = ready_or_merge_count(&word.text.to_lowercase());
            if at > head {
                if word.base() == "gh" {
                    return false;
                }
                if gh && gh_data_value(&before, word) {
                    data += mentions;
                } else if mentions > 0 {
                    return false;
                }
                before.push(Some(word.text.as_str()));
            } else if mentions > 0 {
                return false;
            }
        }
        if gh && !before.gh_data_command() {
            return false;
        }
    }
    data > 0
        && ready_or_merge_count(plain_lower) <= data
        && ready_or_merge_count(squashed_lower) <= data
}

/// Whether the pattern word at `at` in `words` cannot name gh or what gh
/// runs: an argument of a command named plainly that is not gh, git, a
/// wrapper, a declaring builtin, `function` or a word such as `for` or
/// `case` whose list feeds a variable. The caller counts it anyway in a
/// command that mentions gh or names a command by a variable.
fn inert_pattern(words: &[Word], at: usize) -> bool {
    let (head, _) = head_of(words);
    let Some(name) = words.get(head).filter(|w| !w.dynamic) else {
        return false;
    };
    let name = name.base();
    at > head
        && plain(&name)
        && !is_wrapper(&name)
        && !HEADERS.contains(&name.as_str())
        && !DECLARERS.contains(&name.as_str())
        && !matches!(name.as_str(), "gh" | "git" | "function")
}

/// In a command that mentions gh and ready or merge, refuses what could
/// run a command the reader does not see.
fn hidden(command: &str, parsed: &ostinato_guard::Parsed) -> Result<(), Refusal> {
    let refuse = |what: &str| Err(hidden_refusal(what));
    let text = literal_blanked(command, parsed);
    let words = marked(parsed);
    hidden_text(command, &text, Some(&words))?;
    if let Some(what) = parsed.indirect.first() {
        return refuse(what);
    }
    hidden_words(command, &text, parsed, &words)
}

fn hidden_refusal(what: &str) -> Refusal {
    Refusal::new(format!(
        "the command mentions gh and ready or merge and uses {what}, so the hook cannot \
         tell what runs. Run gh directly, and pass long text by file (--body-file, git \
         commit -F)."
    ))
}

/// The part of [`hidden`] that reads only the command's text. Run before
/// the command is read as well, on the command as written, with `words`
/// `None`. Once it is read, `text` is the command with its literal text
/// blanked ([`literal_blanked`]) and `words` its words, [`marked`].
fn hidden_text(command: &str, text: &str, words: Option<&[(&Word, bool)]>) -> Result<(), Refusal> {
    let refuse = |what: &str| Err(hidden_refusal(what));
    // bash runs a substitution held in a variable that arithmetic reads,
    // as in `x='a[$(cmd)]'; (( x ))`, and `[[` reads variables as
    // arithmetic too, as in `[[ x -eq 1 ]]`. The guard's reader refuses a
    // quote, backslash or backtick inside `((` or `$((`, where bash and
    // zsh read differently (zsh runs `((echo ')'; cmd; echo '('))` as
    // nested subshells), but these are refused here by name first. The
    // guard refuses the same shapes near its own rules.
    if live(command, text, words, |t| t.contains("((")) {
        return refuse("`((`, which runs arithmetic or nested subshells");
    }
    if live(command, text, words, |t| t.contains("[[")) {
        return refuse("`[[`, whose tests can read a variable as arithmetic");
    }
    // bash's locale quoting, `$"..."`. The guard's reader marks such a
    // word as computed, so a command named by one is refused below anyway;
    // this refuses it first, by name. Matched anywhere, a safe superset of
    // where bash reads it.
    if command.contains("$\"") {
        return refuse("bash's `$\"...\"` quoting");
    }
    Ok(())
}

/// The part of [`hidden`] that reads the words the reader found. `text` is
/// the command with its literal text blanked ([`literal_blanked`]), and
/// `words` its words, [`marked`].
fn hidden_words(
    command: &str,
    text: &str,
    parsed: &ostinato_guard::Parsed,
    words: &[(&Word, bool)],
) -> Result<(), Refusal> {
    let refuse = |what: &str| Err(hidden_refusal(what));
    // Text that holds a substitution runs it if arithmetic or an array
    // subscript later reads it, as in `x='a[$(cmd)]'; echo ${a[x]}`.
    if parsed
        .commands
        .iter()
        .flat_map(|cmd| &cmd.words)
        .any(|w| w.text.contains("$(") || w.text.contains('`'))
    {
        return refuse("text holding `$(` or a backtick, which arithmetic can run");
    }
    // A substitution can be split across variables, as in `x='a[$';
    // y='(cmd)]'`, which no one word shows, and joined later, so where it
    // could run is refused instead: the common places bash reads arithmetic
    // other than `((` and `[[` above. Tried on bash 3.2 and 5.3, these run
    // a substitution a variable's value holds: `$[...]`; an array subscript
    // in a word, as in `a[x]=1`, `printf -v a[x]`, `test -v a[x]` and
    // `b=([x]=1)`; and in an expansion, `${a[x]}`, a substring offset
    // `${v:x}` and indirection `${!y}`. `declare -i` and its kin evaluate
    // on assignment, and `let` is refused as a wrapper. Refusing every `$`
    // in text instead would not do: the split text is single quoted, and
    // can be built without a literal `$`.
    //
    // Literal text is let through: single-quoted text only ever read as
    // data ([`data_arg`]), and the bodies of quoted heredocs fed to a
    // command that only reads them as data ([`literal_blanked`]).
    if live(command, text, Some(words), |t| t.contains("$[")) {
        return refuse("bash's `$[...]` arithmetic");
    }
    if live(command, text, Some(words), |t| {
        arithmetic_expansion(t).is_some()
    }) {
        let body = arithmetic_expansion(text)
            .or_else(|| arithmetic_expansion(command))
            .unwrap_or_default();
        return refuse(&format!(
            "`${{{body}}}`, an expansion whose subscript, offset or indirection is read as \
             arithmetic"
        ));
    }
    // A `[` in a word is let through only when every such word is single
    // quoted data ([`data_arg`]): no `[` is left in the blanked text but
    // those of lone `[` words, such as the test command, outside those
    // arguments.
    let subscript = |t: &str| t.contains('[') && !matches!(t, "[" | "]");
    let lone = words
        .iter()
        .filter(|(w, data)| w.text == "[" && !data)
        .count();
    if words.iter().any(|(w, _)| subscript(&w.text))
        && (words.iter().any(|(w, data)| !data && subscript(&w.text))
            || text.matches('[').count() > lone)
    {
        return refuse("a `[` in a word, which bash can read as an array subscript");
    }
    if let Some(name) = parsed.commands.iter().find_map(|cmd| {
        let (at, _) = head_of(&cmd.words);
        cmd.words
            .get(at)
            .map(Word::base)
            .filter(|name| DECLARERS.contains(&name.as_str()))
    }) {
        return refuse(&format!(
            "{name}, which can make a variable read its value as arithmetic"
        ));
    }
    Ok(())
}

/// Builtins that can give a variable an attribute, such as `-i` (its
/// value read as arithmetic on assignment) or `-n` (a reference to a name
/// that may hold a subscript).
const DECLARERS: &[&str] = &["declare", "typeset", "local", "readonly", "export"];

/// The body of the first `${...}` in `command` that bash reads partly as
/// arithmetic: one holding `[` (a subscript) or `:` (a substring offset,
/// or a default value, refused with it), or starting with `!`
/// (indirection).
fn arithmetic_expansion(command: &str) -> Option<&str> {
    command.match_indices("${").find_map(|(at, _)| {
        let body = command.get(at + 2..)?.split('}').next()?;
        (body.contains(['[', ':']) || body.starts_with('!')).then_some(body)
    })
}

/// Commands that never read one of their arguments as a variable's name or
/// as shell, so single-quoted text among them is only ever data. Like the
/// guard's own list in crates/guard/src/rules.rs, which that crate keeps to
/// itself, less git and gh, which can run text as shell (`git -c
/// alias.x='!...'`, `gh alias set --shell`), and rg, whose `--pre` runs a
/// program; gh is in [`GH_DATA_FLAGS`].
const NAME_BLIND: &[&str] = &["echo", "grep", "egrep", "fgrep", "osti", "jq"];

/// Built-in gh commands that never run their arguments or their input as
/// shell. An alias, an extension or any other name after gh is not one.
const GH_DATA_COMMANDS: &[&str] = &[
    "api", "cache", "issue", "label", "pr", "project", "release", "repo", "run", "search",
    "workflow",
];

/// gh flags whose value, under a command in [`GH_DATA_COMMANDS`], is a jq
/// filter, a Go template or a title, all only ever data.
const GH_DATA_FLAGS: &[&str] = &["--jq", "-q", "--template", "-t"];

/// Commands that only ever read a heredoc fed to them as data, gh only
/// under a command in [`GH_DATA_COMMANDS`].
const HEREDOC_READERS: &[&str] = &["cat", "jq", "grep", "gh"];

/// Where a word stops: blanks and the shell's operator characters.
const WORD_STOP: &[char] = &[' ', '\t', '\r', '\n', ';', '&', '|', '<', '>', '(', ')'];

/// Redirection operators, longest first, as the guard's reader lists them.
const REDIRECTS: &[&str] = &[
    "&>>", "&>", "<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|", "<(", ">(", "<", ">",
];

/// What [`data_arg`] needs of a command's arguments before a word, each
/// pushed as its text, or `None` when the shell computes it: how many,
/// the first, the second and the last (`None` when computed), whether any
/// is computed, and whether one is `--`.
#[derive(Default)]
struct Before {
    count: usize,
    first: Option<String>,
    second: Option<String>,
    last: Option<String>,
    computed: bool,
    dashes: bool,
}

impl Before {
    fn push(&mut self, arg: Option<&str>) {
        self.count += 1;
        self.computed |= arg.is_none();
        self.dashes |= arg == Some("--");
        let arg = arg.map(str::to_owned);
        if self.count == 1 {
            self.first.clone_from(&arg);
        } else if self.count == 2 {
            self.second.clone_from(&arg);
        }
        self.last = arg;
    }

    /// Whether gh's arguments so far name a command in
    /// [`GH_DATA_COMMANDS`]: `api`, or another such command whose second
    /// argument is a plain subcommand word, not a flag (`gh pr -b --jq
    /// merge 5` runs `pr merge 5`) and not ready or merge.
    fn gh_data_command(&self) -> bool {
        match self.first.as_deref() {
            Some("api") => true,
            Some(sub) if GH_DATA_COMMANDS.contains(&sub) => {
                self.second.as_deref().is_some_and(|word| {
                    plain(word)
                        && !word.starts_with('-')
                        && !mentions_ready_or_merge(&word.to_lowercase())
                })
            }
            _ => false,
        }
    }

    /// Whether gh's arguments so far are `workflow run`.
    fn gh_workflow_run(&self) -> bool {
        self.first.as_deref() == Some("workflow") && self.second.as_deref() == Some("run")
    }
}

/// Whether argument `word` of gh, with `before` gh's arguments ahead of
/// it, is the value of a flag in [`GH_DATA_FLAGS`], or of `--json` when
/// `json` is set, written apart or joined with `=`, under a command
/// [`Before::gh_data_command`] accepts, with nothing before it computed and
/// no `--` before it.
fn gh_flag_value(before: &Before, word: &str, json: bool) -> bool {
    if before.computed || before.dashes || !before.gh_data_command() {
        return false;
    }
    let listed = |flag: &str| GH_DATA_FLAGS.contains(&flag) || (json && flag == "--json");
    let flag = before.last.as_deref().filter(|_| before.count > 1);
    flag.is_some_and(listed)
        || word
            .split_once('=')
            .is_some_and(|(flag, _)| flag.starts_with("--") && listed(flag))
}

/// Whether an argument `word` of the command named `name` (lowercased, as
/// [`Word::base`] gives it) is only ever data to it, so that bash reading
/// its single-quoted text literally leaves nothing to run. Every argument
/// of a command in [`NAME_BLIND`] is; for gh, only the value of a flag in
/// [`GH_DATA_FLAGS`] ([`gh_flag_value`]).
fn data_arg(name: &str, before: &Before, word: &str) -> bool {
    NAME_BLIND.contains(&name) || (name == "gh" && gh_flag_value(before, word, false))
}

/// Whether a heredoc fed to the command named `name` (lowercased), with
/// `before` its arguments ahead of the heredoc, is only ever read as data.
fn reads_heredoc_as_data(name: &str, before: &Before) -> bool {
    HEREDOC_READERS.contains(&name) && (name != "gh" || before.gh_data_command())
}

/// The reader's words, each with whether it is an argument, not computed,
/// of a command whose name is not computed, that is only ever data to that
/// command ([`data_arg`]). The command's name is found once per command.
fn marked(parsed: &ostinato_guard::Parsed) -> Vec<(&Word, bool)> {
    let mut out = Vec::new();
    for cmd in &parsed.commands {
        let (head, _) = head_of(&cmd.words);
        let name = cmd.words.get(head).filter(|h| !h.dynamic).map(Word::base);
        let mut before = Before::default();
        for (at, word) in cmd.words.iter().enumerate() {
            let data = at > head
                && !word.dynamic
                && name
                    .as_deref()
                    .is_some_and(|n| data_arg(n, &before, &word.text));
            if at > head {
                before.push((!word.dynamic).then_some(word.text.as_str()));
            }
            out.push((word, data));
        }
    }
    out
}

/// Whether `holds` finds something in text bash can read: in `text`, the
/// command with its literal text blanked, or, once the command is read, in
/// a word of `words` ([`marked`]) that is not only data, when the command
/// itself holds it. Before the command is read (`words` is `None`), only
/// `text` counts; the check runs again once it is.
fn live(
    command: &str,
    text: &str,
    words: Option<&[(&Word, bool)]>,
    holds: impl Fn(&str) -> bool,
) -> bool {
    holds(text)
        || (holds(command)
            && words.is_some_and(|ws| ws.iter().any(|(w, data)| !data && holds(&w.text))))
}

/// A command name as written, when it is plain: letters, digits and
/// `_./-` only, with nothing for the shell to remove or expand.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c))
}

/// `command` with the text bash reads literally, and that the command given
/// it only ever reads as data, blanked out: single-quoted text in an
/// argument [`data_arg`] lets through, and the body of a heredoc whose end
/// word is quoted (`<<'EOF'`, `<<"EOF"`, `<<\EOF`) fed to a command
/// [`reads_heredoc_as_data`] lets through. The command itself comes back
/// when [`Literal`] cannot follow it, or when the commands it found are not
/// the ones the reader found.
fn literal_blanked(command: &str, parsed: &ostinato_guard::Parsed) -> String {
    let src: Vec<char> = command.chars().collect();
    let mut scan = Literal {
        src: &src,
        out: src.clone(),
        i: 0,
        heads: Vec::new(),
        cmd: None,
        heredocs: Vec::new(),
    };
    if scan.run().is_none() {
        return command.to_owned();
    }
    let theirs: Vec<Option<String>> = parsed
        .commands
        .iter()
        .filter_map(|cmd| {
            let (at, _) = head_of(&cmd.words);
            cmd.words
                .get(at)
                .map(|w| (!w.dynamic && plain(&w.text)).then(|| w.text.clone()))
        })
        .collect();
    if theirs != scan.heads {
        return command.to_owned();
    }
    scan.out.into_iter().collect()
}

/// A word's text as the shell reads it, when it is only plain characters
/// and single quotes, with nothing to expand or remove but those quotes.
fn literal_text(raw: &str) -> Option<String> {
    (!raw.contains(['$', '`', '"', '\\', '*', '?', '[', '{', '~'])).then(|| raw.replace('\'', ""))
}

/// A heredoc waiting for its body: the end word, whether leading tabs are
/// stripped (`<<-`), and whether its body is blanked: its end word was
/// quoted and the command it feeds only reads it as data.
struct Pending {
    delim: String,
    strip_tabs: bool,
    blank: bool,
}

/// The command [`Literal`] is reading, once its name is read.
struct Current {
    /// Its name, lowercased as [`Word::base`] gives it, when plain.
    name: Option<String>,
    /// Its arguments so far, each as [`literal_text`] gives it.
    args: Before,
}

/// A quote-aware pass over a command for [`literal_blanked`]. It follows
/// quotes, escapes, `$'...'`, comments, operators, redirections and
/// heredocs as bash does, and gives up (`None`) on anything else that
/// could change how the rest is read: a substitution, a backtick, `${`, a
/// parenthesis outside quotes, an unclosed quote, a heredoc that never
/// ends, or `{`, `}` or `!` where a command's name goes. Each of those is
/// refused by another check anyway, or is read with nothing blanked.
struct Literal<'a> {
    src: &'a [char],
    /// The command with literal text blanked so far.
    out: Vec<char>,
    i: usize,
    /// The name of each simple command, when plain, else `None`, in the
    /// order found, to set against what the reader found.
    heads: Vec<Option<String>>,
    cmd: Option<Current>,
    heredocs: Vec<Pending>,
}

impl Literal<'_> {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.src.get(self.i + ahead).copied()
    }

    fn blank(&mut self, from: usize, to: usize) {
        for c in self.out.get_mut(from..to).unwrap_or_default() {
            if *c != '\n' {
                *c = ' ';
            }
        }
    }

    fn run(&mut self) -> Option<()> {
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' => self.i += 1,
                // A parenthesis opens a subshell or arithmetic. A carriage
                // return outside quotes is a plain character to bash and
                // zsh, but a blank to the guard's reader, so a `#` after
                // one is a comment only to the reader. Neither is followed.
                '(' | ')' | '\r' => return None,
                '\n' => {
                    self.cmd = None;
                    self.i += 1;
                    self.read_heredocs()?;
                }
                '\\' if self.peek(1) == Some('\n') => self.i += 2,
                '#' => {
                    while self.peek(0).is_some_and(|ch| ch != '\n') {
                        self.i += 1;
                    }
                }
                ';' | '|' => {
                    self.cmd = None;
                    self.i += 1;
                }
                '&' if self.peek(1) != Some('>') => {
                    self.cmd = None;
                    self.i += 1;
                }
                '<' | '>' | '&' => self.redirect()?,
                _ => self.word()?,
            }
        }
        self.heredocs.is_empty().then_some(())
    }

    /// One word: the command's name, an assignment or reserved word before
    /// it, or an argument, whose single-quoted text is blanked when
    /// [`data_arg`] lets it through.
    fn word(&mut self) -> Option<()> {
        let start = self.i;
        // Only the start of the word is needed for `--jq=` and the like; a
        // quote in it means the word is not blanked.
        let ahead: String = self.src.get(start..)?.iter().take(16).collect();
        let blank = self.cmd.as_ref().is_some_and(|cmd| {
            cmd.name
                .as_deref()
                .is_some_and(|name| data_arg(name, &cmd.args, &ahead))
        });
        self.read_word(blank)?;
        let raw: String = self.src.get(start..self.i)?.iter().collect();
        if matches!(self.peek(0), Some('<' | '>')) && raw.chars().all(|c| c.is_ascii_digit()) {
            // A file descriptor, as in 2>.
            return Some(());
        }
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.args.push(literal_text(&raw).as_deref());
            return Some(());
        }
        if matches!(raw.as_str(), "{" | "}" | "!") {
            // Reserved words the reader skips where a command's name goes,
            // but not plain ones here; rather than follow them, nothing in
            // the command is blanked.
            return None;
        }
        if (plain(&raw) && LEADING_RESERVED.contains(&raw.as_str())) || is_assignment(&raw) {
            return Some(());
        }
        let name = plain(&raw).then_some(raw);
        self.cmd = Some(Current {
            name: name.as_deref().map(|n| {
                n.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            }),
            args: Before::default(),
        });
        self.heads.push(name);
        Some(())
    }

    /// Reads up to where a word stops, blanking single-quoted text in it
    /// when `blank` is set.
    fn read_word(&mut self, blank: bool) -> Option<()> {
        while let Some(c) = self.peek(0) {
            if WORD_STOP.contains(&c) {
                break;
            }
            match c {
                '\'' => {
                    let open = self.i;
                    let close =
                        open + 1 + self.src.get(open + 1..)?.iter().position(|&q| q == '\'')?;
                    if blank {
                        self.blank(open + 1, close);
                    }
                    self.i = close + 1;
                }
                '"' => {
                    self.i += 1;
                    self.double()?;
                }
                '`' => return None,
                '$' => match self.peek(1) {
                    // bash reads `$$'\'` as `$$` and a quoted backslash,
                    // zsh as `$` and ANSI-C quoting, so `$$` is not followed.
                    Some('(' | '{' | '$') => return None,
                    Some('\'') => {
                        self.i += 2;
                        self.ansi()?;
                    }
                    Some('"') => {
                        self.i += 2;
                        self.double()?;
                    }
                    _ => self.i += 1,
                },
                '\\' => {
                    self.peek(1)?;
                    self.i += 2;
                }
                _ => self.i += 1,
            }
        }
        Some(())
    }

    /// The rest of a double-quoted string, after its opening quote.
    fn double(&mut self) -> Option<()> {
        loop {
            match self.peek(0)? {
                '"' => {
                    self.i += 1;
                    return Some(());
                }
                '\\' => self.i += 2,
                '`' => return None,
                '$' if matches!(self.peek(1), Some('(' | '{')) => return None,
                _ => self.i += 1,
            }
        }
    }

    /// The rest of an ANSI-C string (`$'...'`), after its opening quote.
    /// Its text can spell anything, so it is never blanked.
    fn ansi(&mut self) -> Option<()> {
        loop {
            match self.peek(0)? {
                '\'' => {
                    self.i += 1;
                    return Some(());
                }
                '\\' => self.i += 2,
                _ => self.i += 1,
            }
        }
    }

    /// A redirection and its target, which is never blanked. A heredoc is
    /// queued until the line ends; only a plain end word wholly quoted one
    /// way is followed. An unquoted heredoc gives up, so nothing in the
    /// command is blanked: bash joins a backslash and newline in its body,
    /// so it can end later than this pass would think. A quoted heredoc's body is blanked only
    /// when the command it feeds, already named by then, only reads it as
    /// data ([`reads_heredoc_as_data`]); fed to bash, `source`, an unknown
    /// command or one not yet named, it is read as it stands.
    fn redirect(&mut self) -> Option<()> {
        let op = REDIRECTS
            .iter()
            .copied()
            .find(|op| op.chars().enumerate().all(|(n, c)| self.peek(n) == Some(c)))?;
        if op == "<(" || op == ">(" {
            return None;
        }
        self.i += op.chars().count();
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.i += 1;
        }
        if self
            .peek(0)
            .is_none_or(|c| c == '#' || WORD_STOP.contains(&c))
        {
            return None;
        }
        let start = self.i;
        self.read_word(false)?;
        if op == "<<" || op == "<<-" {
            let raw: String = self.src.get(start..self.i)?.iter().collect();
            let delim = raw
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .or_else(|| raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
                .or_else(|| raw.strip_prefix('\\'))
                .unwrap_or(&raw);
            if !plain(delim) || delim == raw {
                return None;
            }
            let data = self.cmd.as_ref().is_some_and(|cmd| {
                cmd.name
                    .as_deref()
                    .is_some_and(|name| reads_heredoc_as_data(name, &cmd.args))
            });
            self.heredocs.push(Pending {
                delim: delim.to_owned(),
                strip_tabs: op == "<<-",
                blank: data,
            });
        }
        Some(())
    }

    /// The bodies of the heredocs opened on the line just read, blanked
    /// when [`Pending`] says so. One that never ends gives up.
    fn read_heredocs(&mut self) -> Option<()> {
        for doc in std::mem::take(&mut self.heredocs) {
            loop {
                if self.i >= self.src.len() {
                    return None;
                }
                let end = self
                    .src
                    .get(self.i..)?
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(self.src.len(), |at| self.i + at);
                let line: String = self.src.get(self.i..end)?.iter().collect();
                let compared = if doc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                let done = compared == doc.delim;
                if doc.blank && !done {
                    self.blank(self.i, end);
                }
                self.i = (end + 1).min(self.src.len());
                if done {
                    break;
                }
            }
        }
        Some(())
    }
}

/// Every `GH_REPO` the command sets (`?` for one it computes), then the
/// one the hook was given.
fn env_repos(parsed: &ostinato_guard::Parsed, env_gh_repo: Option<&str>) -> Vec<String> {
    let mut found = Vec::new();
    for word in parsed.commands.iter().flat_map(|cmd| &cmd.words) {
        let value = word
            .text
            .strip_prefix("GH_REPO=")
            .or_else(|| word.text.strip_prefix("GH_REPO+="));
        if let Some(value) = value {
            found.push(if word.dynamic {
                "?".to_owned()
            } else {
                value.to_owned()
            });
        }
    }
    if let Some(repo) = env_gh_repo.filter(|r| !r.is_empty()) {
        found.push(repo.to_owned());
    }
    found
}

/// Every `gh pr ready` the command runs, in order. `env_gh_repo` is the
/// `GH_REPO` the hook itself was given, if any.
///
/// # Errors
///
/// A [`Refusal`] when the command could run one, or mark ready or merge
/// another way, in a way the hook cannot check.
pub fn ready_calls(
    command: &str,
    cwd: Option<&Path>,
    env_gh_repo: Option<&str>,
) -> Result<Vec<ReadyCall>, Refusal> {
    let Some((parsed, gh, strict)) = read(command)? else {
        return Ok(Vec::new());
    };
    let context = Context {
        gh,
        strict,
        env_repos: env_repos(&parsed, env_gh_repo),
    };
    let mut calls = Vec::new();
    let mut place: Option<PathBuf> = cwd.map(Path::to_path_buf);
    let mut prev_sep = String::new();
    for cmd in &parsed.commands {
        let piped = cmd.nested
            || SUBSHELL_SEPS.contains(&cmd.sep.as_str())
            || prev_sep == "|"
            || prev_sep == "|&";
        if !cmd.nested {
            prev_sep.clone_from(&cmd.sep);
        }
        if let Some(call) = simple(&context, &cmd.words, piped, &mut place)? {
            calls.push(call);
        }
    }
    Ok(calls)
}

/// One simple command: the `gh pr ready` it runs, if any. Follows `cd` in
/// `place`.
fn simple(
    context: &Context,
    words: &[Word],
    piped: bool,
    place: &mut Option<PathBuf>,
) -> Result<Option<ReadyCall>, Refusal> {
    let Context { gh, strict, .. } = *context;
    let (at, prefix_repo) = head_of(words);
    let Some(head) = words.get(at) else {
        return Ok(None);
    };
    let args = words.get(at + 1..).unwrap_or_default();
    let shown = if head.text.is_empty() {
        "a computed command"
    } else {
        head.text.as_str()
    };
    if strict && gh && args.iter().any(|w| w.base() == "gh") {
        return Err(Refusal::new(format!(
            "gh is an argument of {shown} in a command that mentions ready or merge, so the \
             hook cannot tell whether it runs. Run gh directly."
        )));
    }
    if head.text == "function" && !head.dynamic {
        if strict {
            return Err(Refusal::new(
                "the command defines a shell function and mentions ready or merge, so the hook \
                 cannot tell what runs.",
            ));
        }
        return Ok(None);
    }
    if HEADERS.contains(&head.text.as_str()) {
        return Ok(None);
    }
    if head.dynamic {
        // A computed name whose text left over is gh, as `g$()h` is, runs gh.
        if strict || head.base() == "gh" {
            let name = if head.text.is_empty() {
                "(computed)"
            } else {
                head.text.as_str()
            };
            return Err(Refusal::new(format!(
                "the command name {name} is built from a variable, a substitution or a \
                 pattern, and the command mentions ready or merge."
            )));
        }
        return Ok(None);
    }
    let name = head.base();
    if is_wrapper(&name) {
        if strict && gh {
            return Err(Refusal::new(format!(
                "the command runs something through {} and mentions gh and ready or merge, so \
                 the hook cannot tell what runs. Run gh directly.",
                head.text
            )));
        }
        // A computed argument can name gh, as `xargs /opt/homebrew/bin/g?`
        // or `xargs $TOOL` does.
        if strict && let Some(arg) = args.iter().find(|w| w.dynamic) {
            let what = if arg.text.contains(PATTERN_CHARS) {
                "a pattern"
            } else {
                "a variable or a substitution"
            };
            return Err(Refusal::new(format!(
                "the command runs something through {} with {what} for an argument and \
                 mentions ready or merge, so the hook cannot tell what runs. Spell the \
                 command out.",
                head.text
            )));
        }
        return Ok(None);
    }
    if name == "git" && strict && args.iter().any(|w| w.text.contains("alias.")) {
        return Err(Refusal::new(
            "the command sets a git alias and mentions ready or merge.",
        ));
    }
    if matches!(name.as_str(), "cd" | "pushd" | "popd") {
        if !piped {
            // Piped, it runs in a subshell and the directory does not carry.
            *place = change_dir(&name, args, place.take());
        }
        return Ok(None);
    }
    if name != "gh" {
        return Ok(None);
    }
    gh_ready(context, args, prefix_repo, place.as_ref())
}

/// Where a `cd`, `pushd` or `popd` leaves the shell, `None` when the hook
/// cannot tell.
fn change_dir(name: &str, args: &[Word], from: Option<PathBuf>) -> Option<PathBuf> {
    match args {
        [target] if name == "cd" && !target.dynamic => {
            let target = expand_home(&target.text);
            if target == "-" {
                None
            } else if target.starts_with('/') {
                Some(PathBuf::from(target))
            } else {
                from.map(|p| p.join(target))
            }
        }
        _ => None,
    }
}

/// The `gh pr ready` a gh command runs, if it is one, given gh's
/// arguments.
fn gh_ready(
    context: &Context,
    args: &[Word],
    prefix_repo: Option<Given>,
    place: Option<&PathBuf>,
) -> Result<Option<ReadyCall>, Refusal> {
    let (positional, flags, repo) = gh_args(args);
    let Some(group) = positional.first() else {
        return Ok(None);
    };
    let sub = positional.get(1);
    if group.dynamic || sub.is_some_and(|s| s.dynamic) {
        return Err(Refusal::new(
            "a gh subcommand is built from a variable, a substitution or a pattern, so the hook \
             cannot tell what it runs.",
        ));
    }
    let group_name = group.text.to_lowercase();
    if group_name == "api" {
        check_api(args, context.strict)?;
        return Ok(None);
    }
    if group_name == "alias" && context.strict {
        return Err(Refusal::new(
            "the command sets a gh alias and mentions ready or merge.",
        ));
    }
    if group_name != "pr" || sub.is_none_or(|s| s.text.to_lowercase() != "ready") {
        return Ok(None);
    }
    if args.iter().any(|w| w.dynamic) || prefix_repo.as_ref().is_some_and(|r| r.dynamic) {
        return Err(Refusal::new(
            "this `gh pr ready` has a word built from a variable or a substitution, so the hook \
             cannot tell which pull request.",
        ));
    }
    if is_undo(&flags) {
        return Ok(None);
    }
    Ok(Some(ReadyCall {
        pr: positional.get(2).map(|w| w.text.clone()),
        repo: repo.or(prefix_repo).map(|r| r.text),
        cwd: place.cloned(),
        env_repos: context.env_repos.clone(),
    }))
}

/// `scheme://` at the start, as `[A-Za-z][A-Za-z0-9+.-]*://`, removed.
fn drop_scheme(text: &str) -> &str {
    let mut chars = text.char_indices();
    if !chars.next().is_some_and(|(_, c)| c.is_ascii_alphabetic()) {
        return text;
    }
    for (at, c) in chars {
        if c.is_ascii_alphanumeric() || "+.-".contains(c) {
            continue;
        }
        return match text.get(at..) {
            Some(rest) if rest.starts_with("://") => rest.get(3..).unwrap_or_default(),
            _ => text,
        };
    }
    text
}

/// `user@` at the start, as `[^/@]+@`, removed.
fn drop_user(text: &str) -> &str {
    match text.find(['/', '@']) {
        Some(at) if at > 0 && text.get(at..).is_some_and(|r| r.starts_with('@')) => {
            text.get(at + 1..).unwrap_or_default()
        }
        _ => text,
    }
}

/// An scp style remote, `user@host:path` with no port, as `host/path`.
fn scp_form(text: &str) -> Option<String> {
    let at = text.find(['/', '@', ':'])?;
    if at == 0 || !text.get(at..)?.starts_with('@') {
        return None;
    }
    let after = text.get(at + 1..)?;
    let colon = after.find(['/', ':'])?;
    if colon == 0 || !after.get(colon..)?.starts_with(':') {
        return None;
    }
    let host = after.get(..colon)?;
    let path = after.get(colon + 1..)?;
    let digits = path
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(path.len());
    if digits > 0 && path.get(digits..).is_some_and(|r| r.starts_with('/')) {
        return None; // a port, as in host:22/path
    }
    if path.contains('\n') {
        return None;
    }
    Some(format!("{host}/{path}"))
}

/// Owner and repo from OWNER/REPO, HOST/OWNER/REPO, a URL or an scp style
/// remote, the way gh reads them: scheme, user, trailing slash and .git
/// dropped. `None` when it cannot.
#[must_use]
pub fn parse_repo(spec: &str) -> Option<(String, String)> {
    let text = drop_scheme(spec.trim());
    let text = scp_form(text).unwrap_or_else(|| text.to_owned());
    let mut text = drop_user(&text).trim_end_matches('/').to_owned();
    if text.to_lowercase().ends_with(".git") {
        text.truncate(text.len() - ".git".len());
        text = text.trim_end_matches('/').to_owned();
    }
    let parts: Vec<&str> = text.split('/').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    match parts.as_slice() {
        [owner, repo] | [_, owner, repo] => Some(((*owner).to_owned(), (*repo).to_owned())),
        _ => None,
    }
}

/// Owner and repo from a pull request URL; `None` when it is not one.
#[must_use]
pub fn parse_pr_url(url: &str) -> Option<(String, String)> {
    let text = drop_user(drop_scheme(url.trim()));
    let parts: Vec<&str> = text.split('/').collect();
    match parts.as_slice() {
        [host, owner, repo, kind, _, ..]
            if matches!(kind.to_lowercase().as_str(), "pull" | "pulls")
                && !host.is_empty()
                && !owner.is_empty()
                && !repo.is_empty() =>
        {
            Some(((*owner).to_owned(), (*repo).to_owned()))
        }
        _ => None,
    }
}

/// True when the repo is Ostinato, or could not be read.
#[must_use]
pub fn ours(found: Option<&(String, String)>) -> bool {
    found.is_none_or(|(owner, repo)| {
        owner.to_lowercase() == THIS_REPO.0 && repo.to_lowercase() == THIS_REPO.1
    })
}

fn is_http(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// True when the call readies an Ostinato PR, or might. A URL or a repo
/// named with -R, --repo or a `GH_REPO` prefix decides it; otherwise the
/// directory's git remotes do, along with any `GH_REPO` the command or the
/// environment sets.
///
/// # Errors
///
/// A [`Refusal`] when the directory's repo cannot be worked out.
pub fn is_ours(call: &ReadyCall, host: &dyn Host) -> Result<bool, Refusal> {
    if let Some(pr) = call.pr.as_deref().filter(|pr| is_http(pr)) {
        if ours(parse_pr_url(pr).as_ref()) {
            return Ok(true);
        }
        return Ok(call
            .repo
            .as_deref()
            .is_some_and(|repo| ours(parse_repo(repo).as_ref())));
    }
    if let Some(repo) = &call.repo {
        return Ok(ours(parse_repo(repo).as_ref()));
    }
    if call
        .env_repos
        .iter()
        .any(|r| r == "?" || ours(parse_repo(r).as_ref()))
    {
        return Ok(true);
    }
    let Some(cwd) = call.cwd.as_deref().filter(|c| !c.as_os_str().is_empty()) else {
        return Err(Refusal::new(
            "could not tell which repo this `gh pr ready` is for: no working directory. Name \
             it with -R owner/repo.",
        ));
    };
    let urls = host.remote_urls(cwd).map_err(|err| {
        Refusal::new(format!(
            "could not tell which repo this `gh pr ready` is for ({err}). Name it with -R \
             owner/repo."
        ))
    })?;
    if urls.is_empty() {
        return Err(Refusal::new(
            "could not tell which repo this `gh pr ready` is for: the directory has no git \
             remote. Name it with -R owner/repo.",
        ));
    }
    Ok(urls.iter().any(|url| ours(parse_repo(url).as_ref())))
}

/// The hook's answer for one event: the exit code and the reason to print.
#[must_use]
pub fn decide(event: &Value, host: &dyn Host, env_gh_repo: Option<&str>) -> (u8, Option<String>) {
    let refuse = |why: &str| (REFUSE, Some(format!("{PREFIX}{why}")));
    let Some(event) = event.as_object() else {
        return refuse("the hook event is not a JSON object.");
    };
    let Some(tool) = event.get("tool_name").and_then(Value::as_str) else {
        return refuse("the hook event names no tool.");
    };
    if !SHELL_TOOLS.contains(&tool) {
        return (0, None);
    }
    let input = event.get("tool_input").and_then(Value::as_object);
    let Some(command) = input
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
    else {
        // A Monitor that watches a WebSocket runs no shell command.
        if tool == "Monitor"
            && input.is_some_and(|input| input.contains_key("ws") && !input.contains_key("command"))
        {
            return (0, None);
        }
        return refuse(&format!("the {tool} event has no command."));
    };
    let cwd = event
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(Path::new);
    let calls = match ready_calls(command, cwd, env_gh_repo) {
        Ok(calls) => calls,
        Err(Refusal(why)) => return refuse(&why),
    };
    for call in calls {
        match is_ours(&call, host) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(Refusal(why)) => return refuse(&why),
        }
        let body = match host.fetch_body(
            call.pr.as_deref(),
            call.cwd.as_deref(),
            call.repo.as_deref(),
        ) {
            Ok(body) => body,
            Err(err) => return refuse(&format!("could not read the PR description. {err}")),
        };
        if let Some(message) = pr_body::body_message(&body) {
            return refuse(&format!("{message} Then run `gh pr ready` again."));
        }
    }
    (0, None)
}

/// The whole hook on `input`, the event as Claude Code sends it: any error
/// or panic refuses. Returns the exit code and the reason to print.
#[must_use]
pub fn run(input: &[u8], host: &dyn Host, env_gh_repo: Option<&str>) -> (u8, Option<String>) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let text = std::str::from_utf8(input)
            .map_err(|err| format!("the hook event is not UTF-8 text ({err})"))?;
        let event: Value = serde_json::from_str(text)
            .map_err(|err| format!("the hook event is not JSON ({err})"))?;
        Ok::<_, String>(decide(&event, host, env_gh_repo))
    }));
    match outcome {
        Ok(Ok(answer)) => answer,
        Ok(Err(why)) => (
            REFUSE,
            Some(format!("{PREFIX}{why}, so the command is refused.")),
        ),
        Err(_) => (
            REFUSE,
            Some(format!(
                "{PREFIX}the hook failed, so the command is refused."
            )),
        ),
    }
}

/// [`main`], once the installed copy is at least the version the settings
/// expect.
#[must_use]
pub fn main_expecting(expected: &str) -> u8 {
    match expected.parse::<u32>() {
        Ok(expected) if expected <= HOOK_VERSION => main(),
        _ => {
            writeln!(
                std::io::stderr(),
                "{PREFIX}the installed hook is version {HOOK_VERSION}, but the settings expect version {expected}, so every command is refused. Run `just install-hooks` in a terminal, outside the sandbox, from the main checkout on a main that has the newer hook."
            )
            .ok();
            REFUSE
        }
    }
}

/// `ready-hook`: reads the event on standard input, decides, prints any
/// reason on standard error. Returns the exit code, 0 or 2 and nothing
/// else.
#[must_use]
pub fn main() -> u8 {
    let outcome = catch_unwind(|| {
        let mut input = Vec::new();
        if let Err(err) = std::io::stdin().read_to_end(&mut input) {
            return (
                REFUSE,
                Some(format!(
                    "{PREFIX}could not read the hook event ({err}), so the command is refused."
                )),
            );
        }
        let env_gh_repo = std::env::var("GH_REPO").ok();
        run(&input, &Real, env_gh_repo.as_deref())
    });
    let (code, reason) = outcome.unwrap_or_else(|_| {
        (
            REFUSE,
            Some(format!(
                "{PREFIX}the hook failed, so the command is refused."
            )),
        )
    });
    if let Some(reason) = reason {
        // A closed standard error must not change the answer.
        writeln!(std::io::stderr(), "{reason}").ok();
    }
    if code == 0 { 0 } else { REFUSE }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;
    use crate::pr_body::tests::{empty_review, filled};

    const OURS: &[&str] = &["https://github.com/jonyardley/ostinato.git"];
    const INTRADA: &[&str] = &["git@github.com:jonyardley/intrada.git"];

    /// One description fetched: the PR, the folder and the repo.
    type Fetch = (Option<String>, Option<PathBuf>, Option<String>);

    enum Remotes {
        List(Vec<String>),
        Fail(String),
        ByDir(HashMap<PathBuf, Vec<String>>),
    }

    /// gh and git replaced by fakes.
    struct Fake {
        bodies: HashMap<String, String>,
        body: String,
        error: Option<String>,
        remotes: Remotes,
        fetched: RefCell<Vec<Fetch>>,
        panics: bool,
    }

    impl Fake {
        fn new(body: &str) -> Self {
            Self {
                bodies: HashMap::new(),
                body: body.to_owned(),
                error: None,
                remotes: Remotes::List(list(OURS)),
                fetched: RefCell::new(Vec::new()),
                panics: false,
            }
        }

        fn remotes(mut self, urls: &[&str]) -> Self {
            self.remotes = Remotes::List(list(urls));
            self
        }
    }

    impl Host for Fake {
        fn fetch_body(
            &self,
            pr: Option<&str>,
            cwd: Option<&Path>,
            repo: Option<&str>,
        ) -> Result<String, String> {
            self.fetched.borrow_mut().push((
                pr.map(str::to_owned),
                cwd.map(Path::to_path_buf),
                repo.map(str::to_owned),
            ));
            if let Some(err) = &self.error {
                return Err(err.clone());
            }
            if let Some(body) = pr.and_then(|pr| self.bodies.get(pr)) {
                return Ok(body.clone());
            }
            Ok(self.body.clone())
        }

        fn remote_urls(&self, cwd: &Path) -> Result<Vec<String>, String> {
            assert!(!self.panics, "a fault inside the hook");
            match &self.remotes {
                Remotes::List(urls) => Ok(urls.clone()),
                Remotes::Fail(err) => Err(err.clone()),
                Remotes::ByDir(map) => Ok(map[cwd].clone()),
            }
        }
    }

    fn list(urls: &[&str]) -> Vec<String> {
        urls.iter().map(|u| (*u).to_owned()).collect()
    }

    fn bash(command: &str) -> Value {
        serde_json::json!({"tool_name": "Bash", "tool_input": {"command": command}, "cwd": "/work/ostinato"})
    }

    fn code(event: &Value, host: &Fake) -> u8 {
        decide(event, host, None).0
    }

    fn refused(command: &str, host: &Fake) -> bool {
        code(&bash(command), host) == 2
    }

    fn passed(command: &str, host: &Fake) -> bool {
        code(&bash(command), host) == 0
    }

    // What must still pass.

    #[test]
    fn other_commands_pass() {
        let host = Fake::new(&empty_review());
        for command in [
            "cargo test",
            "ls -la",
            "echo it's high time",
            "git log --oneline | head",
            "cat <<'EOF'\nit's already done, ready or not\nEOF",
            "echo the merge is ready",
        ] {
            assert!(passed(command, &host), "{command}");
        }
        assert_eq!(
            code(&serde_json::json!({"tool_name": "Edit"}), &Fake::new("")),
            0
        );
    }

    #[test]
    fn gh_look_alikes_pass() {
        let host = Fake::new(&empty_review());
        for command in [
            "gh pr view 5",
            "gh pr view 5 --json body",
            "gh pr list --state open",
            "gh pr checks 5 --watch",
            "gh pr create --draft --title x --body-file body.md",
            "gh pr merge --help >/dev/null; echo done",
            "gh issue view 1",
            "gh pr view 5 --json isDraft --jq .isDraft | grep -q ready",
            "gh api repos/{owner}/{repo}/pulls/5 --jq .mergeable",
            "git commit -m \"then; gh pr ready 12\"",
            "git commit -F msg.txt && gh pr view 5",
        ] {
            assert!(passed(command, &host), "{command}");
        }
    }

    #[test]
    fn ready_on_another_repo_passes() {
        let host = Fake::new("");
        for command in [
            "gh pr ready 3 -R jonyardley/intrada",
            "gh pr ready 3 --repo=jonyardley/intrada",
            "gh pr ready 3 -Rjonyardley/intrada",
            "GH_REPO=jonyardley/intrada gh pr ready 3",
            "gh pr ready https://github.com/jonyardley/intrada/pull/3",
            "gh pr ready 3 -R https://github.com/jonyardley/intrada.git/",
        ] {
            assert!(passed(command, &host), "{command}");
        }
    }

    #[test]
    fn ready_in_another_repos_directory_passes() {
        assert!(passed(
            "gh pr ready 3",
            &Fake::new(&empty_review()).remotes(INTRADA)
        ));
        let mut host = Fake::new(&empty_review());
        host.remotes = Remotes::ByDir(HashMap::from([(
            PathBuf::from("/work/intrada"),
            list(INTRADA),
        )]));
        assert!(passed("cd /work/intrada && gh pr ready 3", &host));
    }

    #[test]
    fn ready_with_filled_body_passes() {
        let host = Fake::new(&filled());
        assert_eq!(code(&bash("gh pr ready 12"), &host), 0);
        assert_eq!(code(&bash("gh pr ready 12\ngh pr view 12"), &host), 0);
    }

    #[test]
    fn lone_quoted_heredoc_fed_as_data_passes() {
        let host = Fake::new(&filled());
        for command in [
            "gh pr comment 12 --body-file - <<'EOF'\n- [x] done ((soon))\nEOF\ngh pr ready 12",
            "cat <<'EOF'\n- [x] done ((soon))\nEOF\ngh pr ready 12",
        ] {
            assert!(passed(command, &host), "{command}");
        }
    }

    #[test]
    fn undo_passes() {
        let host = Fake::new("");
        assert!(passed("gh pr ready 12 --undo", &host));
        assert!(passed("gh pr ready 12 --undo=true", &host));
    }

    // Refusals by the description check.

    #[test]
    fn ready_with_empty_review_is_refused() {
        let host = Fake::new(&empty_review());
        for command in [
            "gh pr ready 12",
            "cd x && gh pr ready",
            "gh -R jonyardley/ostinato pr ready 1",
            "gh pr ready 5 --undo=false",
            "gh pr ready 5 2>/dev/null",
            "gh 2>/dev/null pr ready 5",
            "/opt/homebrew/bin/gh pr ready 5",
            "g\"h\" pr re\\ady 5",
            "if true; then gh pr ready 5; fi",
            "time gh pr ready 5",
            "gh pr \\\n  ready 5",
            "gh \\\n  pr ready 5",
            "\\\n  gh pr ready 5",
            "g\\\nh pr ready 5",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn every_ready_call_is_checked() {
        let mut host = Fake::new(&filled());
        host.bodies = HashMap::from([
            ("3".to_owned(), String::new()),
            ("5".to_owned(), empty_review()),
        ]);
        assert_eq!(
            code(
                &bash("gh pr ready 3 -R jonyardley/intrada && gh pr ready 5"),
                &host
            ),
            2
        );
        let host = Fake::new(&empty_review());
        assert!(refused("gh pr ready 4 --undo; gh pr ready 5", &host));
        assert!(refused("gh pr view 5 --json body\ngh pr ready 5", &host));
        let host = Fake::new(&filled());
        assert_eq!(code(&bash("gh pr ready 1; gh pr ready 2"), &host), 0);
        let prs: Vec<Option<String>> = host.fetched.borrow().iter().map(|f| f.0.clone()).collect();
        assert_eq!(prs, [Some("1".to_owned()), Some("2".to_owned())]);
    }

    #[test]
    fn repo_spellings_count_as_ours() {
        let host = Fake::new(&empty_review());
        for repo in [
            "jonyardley/ostinato",
            "JonYardley/Ostinato",
            "github.com/jonyardley/ostinato",
            "https://github.com/jonyardley/ostinato",
            "https://github.com/jonyardley/ostinato/",
            "https://github.com/jonyardley/ostinato.git",
            "git@github.com:jonyardley/ostinato.git",
            "ssh://git@github.com/jonyardley/ostinato.git",
            "someone/ostinato/extra/parts",
            "ostinato",
            "",
        ] {
            assert!(
                refused(&format!("gh pr ready 5 -R '{repo}'"), &host),
                "{repo}"
            );
        }
        assert!(refused(
            "gh pr ready https://GitHub.com/JonYardley/Ostinato/pull/5/",
            &host
        ));
        assert!(refused("gh pr ready https://example.com/not-a-pr", &host));
    }

    #[test]
    fn lookalike_repo_names_are_not_ours() {
        assert!(!ours(parse_repo("evil/ostinato").as_ref()));
        assert!(!ours(parse_repo("jonyardley/ostinato-x").as_ref()));
    }

    #[test]
    fn repo_spellings_are_read_like_gh() {
        let pair = |o: &str, r: &str| Some((o.to_owned(), r.to_owned()));
        assert_eq!(parse_repo("git@github.com:a/b.git"), pair("a", "b"));
        assert_eq!(parse_repo("ssh://git@github.com/a/b.git/"), pair("a", "b"));
        assert_eq!(parse_repo("git@host:22/a/b"), pair("a", "b"));
        assert_eq!(parse_repo("a/b"), pair("a", "b"));
        assert_eq!(parse_repo("h/a/b"), pair("a", "b"));
        assert_eq!(parse_repo("a"), None);
        assert_eq!(parse_repo("a//b"), None);
        assert_eq!(
            parse_pr_url("https://github.com/a/b/pull/5"),
            pair("a", "b")
        );
        assert_eq!(parse_pr_url("https://github.com/a/b/issues/5"), None);
    }

    #[test]
    fn repo_from_the_directory() {
        let body = empty_review();
        assert!(refused("gh pr ready 5", &Fake::new(&body).remotes(OURS)));
        let both: Vec<&str> = INTRADA.iter().chain(OURS).copied().collect();
        assert!(refused("gh pr ready 5", &Fake::new(&body).remotes(&both)));
        assert!(refused(
            "gh pr ready 5",
            &Fake::new(&body).remotes(&["/some/local/path"])
        ));
        assert!(refused("gh pr ready 5", &Fake::new(&body).remotes(&[])));
        let mut failing = Fake::new(&body);
        failing.remotes = Remotes::Fail("not a repo".to_owned());
        assert!(refused("gh pr ready 5", &failing));
        assert!(refused(
            "cd $DIR && gh pr ready 5",
            &Fake::new(&body).remotes(INTRADA)
        ));
        let no_cwd =
            serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "gh pr ready 5"}});
        assert_eq!(code(&no_cwd, &Fake::new("").remotes(INTRADA)), 2);
    }

    #[test]
    fn gh_repo_in_the_command_or_environment_counts() {
        assert!(refused(
            "export GH_REPO=jonyardley/ostinato; gh pr ready 5",
            &Fake::new(&empty_review()).remotes(INTRADA)
        ));
        let host = Fake::new("").remotes(INTRADA);
        assert_eq!(
            decide(&bash("gh pr ready 5"), &host, Some("jonyardley/ostinato")).0,
            2
        );
        // And without it, the same call in Intrada's folder passes.
        assert_eq!(decide(&bash("gh pr ready 5"), &host, None).0, 0);
    }

    #[test]
    fn unreadable_description_is_refused() {
        let mut host = Fake::new(&filled());
        host.error = Some("offline".to_owned());
        assert_eq!(code(&bash("gh pr ready 12"), &host), 2);
    }

    // Refusals because the hook cannot tell what runs.

    #[test]
    fn wrappers_are_refused() {
        let host = Fake::new(&filled());
        for command in [
            "bash -c 'gh pr ready 5'",
            "sh -c 'gh pr ready 5'",
            "zsh -c 'gh pr ready 5'",
            "eval 'gh pr ready 5'",
            "eval gh pr ready 5",
            "echo 5 | xargs gh pr ready",
            "echo 5 | xargs -I{} gh pr ready {}",
            "env gh pr ready 5",
            "env GH_REPO=jonyardley/intrada gh pr ready 5",
            "sudo gh pr ready 5",
            "command gh pr ready 5",
            "exec gh pr ready 5",
            "nohup gh pr ready 5",
            "timeout 30 gh pr ready 5",
            "python3 -c \"import os; os.system('gh pr ready 5')\"",
            "python3.12 -c \"import os; os.system('gh pr ready 5')\"",
            "echo 'gh pr ready 5' | sh",
            "bash <<'EOF'\ngh pr ready 5\nEOF",
            "find . -name x -exec gh pr ready 5 \\;",
            "alias r='gh pr ready'",
            "git -c alias.r='!gh pr ready 5' r",
            "function f { gh pr ready 5; }; f",
            "time -p gh pr ready 5",
            "noglob gh pr ready 5",
            "nocorrect gh pr ready 5",
            "let x; gh pr ready 5",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn substitutions_and_subshells_are_refused() {
        let host = Fake::new(&filled());
        for command in [
            "echo $(gh pr ready 5)",
            "echo \"$(gh pr ready 5)\"",
            "echo `gh pr ready 5`",
            "(gh pr ready 5)",
            "(cd /work/intrada; gh pr ready 5)",
            "f() { gh pr ready 5; }; f",
            "cat <(gh pr ready 5)",
            "x=$(gh pr ready 5)",
            "gh pr ready $(echo 5)",
            "cat <<EOF\n$(gh pr ready 5)\nEOF",
            "echo ${X:-$(gh pr ready 5)}",
            "echo ${X:-`gh pr ready 5`}",
            "git commit -m \"$(cat <<'EOF'\nfix gh pr ready\nEOF\n)\"",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn variables_and_patterns_in_the_gh_position_are_refused() {
        let host = Fake::new(&filled());
        for command in [
            "GH=gh; $GH pr ready 5",
            "${GH} pr ready 5",
            "X=g; ${X}h pr ready 5",
            "gh pr $SUB 5",
            "gh $GROUP ready 5",
            "gh pr rea? 5",
            "gh pr {ready,view} 5",
            "gh pr ready $PR",
            "gh pr ready 5 -R $REPO",
            "gh pr ready 5 $FLAGS",
            "=gh pr ready 5",
            "$'\\x67h' pr ready 5",
            "gh pr $'\\x72eady' 5",
            "for n in 5; do gh pr ready $n; done",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn gh_api_ready_and_merge_are_refused() {
        let host = Fake::new(&filled());
        for command in [
            "gh api graphql -f query='mutation { markPullRequestReadyForReview(\
             input: {pullRequestId: \"PR_x\"}) { clientMutationId } }'",
            "gh api graphql -F query=@ready.graphql",
            "gh api graphql --input q.json",
            "gh api -X PUT repos/jonyardley/ostinato/pulls/5/merge",
            "gh api --method PUT repos/{owner}/{repo}/pulls/5/merge",
            "gh api repos/jonyardley/intrada/pulls/3/merge -X PUT",
            "gh api graphql -f query='mutation { mergePullRequest(input: {}) { x } }'",
            "gh api graphql -f query='mutation { enablePullRequestAutoMerge(input: {}) { x } }'",
            "gh api -X PATCH repos/jonyardley/ostinato/pulls/5 -F draft=false",
            "Q='markPullRequestReadyForReview'; gh api graphql -f query=\"$Q\"",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn unreadable_commands_are_refused() {
        let host = Fake::new(&filled());
        for command in [
            "gh pr ready 12 'oops",
            "gh pr view 5 \"oops",
            "echo `gh pr view 5",
            "case x in a) gh pr ready 5;; esac",
            "echo ) gh",
            "X=$(echo ready 'oops",
        ] {
            assert!(refused(command, &host), "{command}");
        }
    }

    #[test]
    fn a_case_statement_stays_refused() {
        // The guard's reader follows this case, which the Python reader
        // could not; the hook still refuses it, by its own rule.
        let command = "case x in a) gh pr ready 5;; esac";
        assert!(parse(command).is_ok());
        let (code, reason) = decide(&bash(command), &Fake::new(&filled()), None);
        assert_eq!(code, 2);
        assert!(reason.unwrap().contains("a case statement"));
        // A command that cannot run gh is not read, so a case in it passes.
        assert!(passed("case $x in a) echo a;; esac", &Fake::new("")));
    }

    #[test]
    fn the_guards_reader_limits_depth() {
        let host = Fake::new(&filled());
        let deep = format!(
            "echo {}x{}; gh pr view 5",
            "$(".repeat(ostinato_guard::MAX_DEPTH + 1),
            ")".repeat(ostinato_guard::MAX_DEPTH + 1)
        );
        assert!(refused(&deep, &host));
    }

    #[test]
    fn unclosed_quote_without_gh_passes() {
        let command = "cat <<EOF\nit's already done\nEOF\necho it's";
        assert!(passed(command, &Fake::new("")));
    }

    /// The reason the hook gives for `command`, with a filled description,
    /// so only a refusal for what the command hides can come back.
    fn reason(command: &str) -> String {
        let (code, reason) = decide(&bash(command), &Fake::new(&filled()), None);
        assert_eq!(code, 2, "{command}");
        reason.unwrap()
    }

    #[test]
    fn arithmetic_and_test_brackets_are_refused() {
        // zsh runs `((cmd))` as nested subshells, and bash runs a
        // substitution a variable holds when arithmetic or `[[` reads it.
        // The guard's reader refuses a quote inside `((`, but the hook
        // refuses these by name first, so the reason names `((` or `[[`.
        for command in [
            "((echo ')'; gh pr ready 14; echo '('))",
            "echo $((echo ')'; gh pr ready 14; echo '('))",
            "((echo ')'; g$()h pr re$()ady 14; echo '('))",
            "((echo ')'; g${x}h pr re${y}ady 14; echo '('))",
            "x='a[$(gh pr ready 5)]'; (( x ))",
            "x='a[$(gh pr ready 5)]'; echo $(( x ))",
            "x='a[$(gh pr ready 5)]'; [[ x -eq 1 ]]",
            "for ((i=0;i<1;i++)); do gh pr ready 5; done",
        ] {
            let why = reason(command);
            assert!(
                why.contains("`((`") || why.contains("`[[`"),
                "{command}: {why}"
            );
        }
        for command in [
            "x='a[$(gh pr ready 5)]'; let x",
            "x='a[$(gh pr ready 5)]'; echo ${a[x]}",
        ] {
            assert!(reason(command).contains("text holding"), "{command}");
        }
        // Split across variables, no one word holds `$(`; the subscript or
        // `$[` that would join and run it is refused instead.
        for command in [
            "x='a[$'; y='(gh pr ready 5)]'; echo ${a[$x$y]}",
            "p='a[$'; q='(gh pr ready 5)]'; x=$p$q; echo ${a[x]}",
            "p='a[$'; q='(gh pr ready 5)]'; x=$p$q; echo $[x]",
            "p='a[$'; q='(gh pr ready 5)]'; x=$p$q; a[x]=1",
            "p='a[$'; q='(gh pr ready 5)]'; x=$p$q; printf -v 'a[x]' 1",
            "p='a[$'; q='(gh pr ready 5)]'; x=$p$q; test -v 'a[x]'",
        ] {
            let why = reason(command);
            assert!(
                why.contains("subscript") || why.contains("arithmetic"),
                "{command}: {why}"
            );
        }
        // With no `[` in any word, as when ANSI-C quoting spells it, every
        // other place bash evaluates arithmetic is refused by its own rule.
        let split = "p=a; o=$'\\x5b\\x24'; q='(gh pr ready 5)]'; x=$p$o$q;";
        for (tail, says) in [
            ("echo $[x]", "`$[...]`"),
            ("echo ${v:x}", "`${v:x}`"),
            ("set -- a; echo ${1:x}", "`${1:x}`"),
            ("y=a; echo ${!y}", "`${!y}`"),
            ("echo ${a[x]}", "`${a[x]}`"),
            ("declare -i z=x", "declare"),
            ("typeset -i z=x", "typeset"),
            ("local -i z=x", "local"),
            ("export -n z", "export"),
            ("let x", "let"),
            ("(( x ))", "`((`"),
            ("[[ x -eq 1 ]]", "`[[`"),
        ] {
            let command = format!("{split} {tail}");
            let why = reason(&command);
            assert!(why.contains(says), "{command}: {why}");
        }
        // Without gh and ready or merge, arithmetic and `[[` pass.
        let host = Fake::new(&empty_review());
        for command in [
            "echo $((1+2))",
            "for ((i=0;i<3;i++)); do echo $i; done",
            "[[ -n $HOME ]] && echo yes",
            "(( 1 )) && gh pr view 5",
        ] {
            assert!(passed(command, &host), "{command}");
        }
    }

    #[test]
    fn literal_text_is_not_read_as_arithmetic() {
        // Single-quoted arguments of a command that never reads a word as a
        // variable's name, and the bodies of quoted heredocs, are text bash
        // never reads as arithmetic.
        let host = Fake::new(&empty_review());
        for command in [
            "gh project item-list 3 --owner jonyardley --format json | jq '.items[] | select(.status==\"Ready\")'",
            "gh pr comment 5 --body-file - <<'EOF'\n- [x] ready ((soon))\nEOF",
            "gh pr comment 5 --body-file - <<\"EOF\"\n- [x] ready ((soon)) [[a]] $[1] ${a[1]} ${!b} ${c:1}\nEOF",
            "gh pr comment 5 --body-file - <<\\EOF\n- [x] ready ((soon))\nEOF",
            "gh pr comment 5 --body-file - <<-'EOF'\n\t- [x] ready ((soon))\n\tEOF\necho done",
            "cat > body.md <<'EOF'\n## Review\n- [x] it's ready ((soon))\nEOF\ngh pr edit 5 --body-file body.md",
            "gh pr view 5 --json body --jq '.body' | grep -c '((ready))'",
            "[ -n x ] && gh pr list --jq '.[] | select(.title | test(\"ready\"))'",
            "gh pr list --jq '.[0].title' 2>/dev/null | grep -i merge",
            "gh pr list -q '.[] | select(.isDraft) | .title' | grep -c ready",
            "gh api repos/o/r/pulls --jq='.[] | .title' | grep ready",
            "gh pr list --json title --template '{{range .}}[{{.title}}]{{end}}' # ready",
            "jq -r '.items[]' <<'EOF'\n{\"items\": [\"ready ((soon))\"]}\nEOF\ngh pr view 5",
            "grep -c ready <<'EOF'\nready ((soon)) [[a]]\nEOF\ngh pr view 5",
        ] {
            assert!(passed(command, &host), "{command}");
        }
        // The same characters unquoted, double quoted, in an unquoted
        // heredoc, or single quoted for a command that can read a word as
        // a variable's name or run it, are still refused.
        let split = "p=a; o=$'\\x5b\\x24'; q='(gh pr ready 5)]'; x=$p$o$q;";
        for command in [
            // gh reads only the value of `--jq`, `-q`, `--template` or `-t`
            // as data; a body is single quoted text too, but not let through.
            "gh pr comment 5 --body 'it is [[ready]] $[1] ${a[x]}' # don't",
            "gh pr list --jq .[0] | grep ready",
            "gh pr list --jq \".[0]\" | grep ready",
            "gh pr comment 5 --body \"((ready))\"",
            "gh pr comment 5 --body \"[[ready]]\"",
            "gh pr comment 5 --body ready $[1]",
            "gh pr comment 5 --body-file - <<EOF\n- [x] ready ((soon))\nEOF",
            "gh pr comment 5 --body-file - <<EOF\n$[x] ready\nEOF",
            "gh pr comment 5 --body-file - <<'EOF'\nready\nEOF\necho $[x]",
            "gh pr comment 5 --body 'a[x]' \"b[y]\" ready",
            "x='a[y]'; gh pr ready 5",
            "printf -v 'a[x]' 1; gh pr ready 5",
            "trap '(( x ))' EXIT; gh pr ready 5",
            "PS4='${v:x}'; set -x; gh pr ready 5",
            "read 'a[x]' <<< 1; gh pr ready 5",
            "gh pr comment 5 --body 'a[$(gh pr ready 5)]'",
            "gh pr comment 5 --body '$(echo)' ready",
            &format!("{split} PS4='${{v:x}}'; set -x; true"),
            &format!("{split} PS4='$[x]'; set -x; true"),
            &format!("{split} trap '(( x ))' EXIT"),
            &format!("{split} read 'a[x]' <<< 1"),
            // Quotes paired as bash pairs them, so live text is not taken
            // for quoted text.
            "echo \\'; echo $[x]; echo \\'; gh pr ready 5",
            "echo \"'\"; echo $[x]; echo \"'\"; gh pr ready 5",
            "echo $'\\''; echo $[x]; echo $'\\''; gh pr ready 5",
            "echo hi # don't\necho $[x]\necho 'ok'; gh pr ready 5",
            "echo a#'b' $[x] 'c'; gh pr ready 5",
            "cat <<'EOF'\nEOF2\nEOF\necho $[x]; gh pr ready 5",
            "cat <<'EOF' 'a\nb'\nEOF\necho $[x]; gh pr ready 5",
            // An unquoted heredoc's body joins a backslash and newline, so
            // it ends later than it seems; nothing in the command is
            // blanked, and the text after it is read as it stands.
            "p=a; o=$'\\x5b\\x24'; q='(gh pr ready 5)]'; x=$p$o$q\ncat <<B\nx\\\nB\ncat <<'Q'\nB\n(( x ))\nQ",
            "p=a; o=$'\\x5b\\x24'; q='(gh pr ready 5)]'; x=$p$o$q\ncat <<B\nx\\\nB\ncat <<'Q'\nB\necho $[x]\nQ",
            &format!("{split} echo a \r#'\necho x'; (( x )); z='y\\'"),
            &format!("{split} echo $$'\\' 'A'; (( x )); y='B\\'"),
            // A quoted heredoc that never ends is not followed, so its body
            // is read as it stands; an unclosed quote is refused.
            "gh pr comment 5 --body-file - <<'EOF'\n- [x] ready ((soon))",
            "gh pr list --jq '.[] | grep ready",
        ] {
            reason(command);
        }
    }

    /// `command` with its literal text blanked, as [`hidden`] reads it.
    fn blanked(command: &str) -> String {
        literal_blanked(command, &parse(command).unwrap())
    }

    #[test]
    fn text_that_can_run_as_shell_is_not_blanked() {
        // git and gh can run single-quoted text as shell, gh only reads the
        // value of `--jq`, `-q`, `--template` or `-t` as data, and bash,
        // source and the like run a heredoc's body: none of it is blanked,
        // so the arithmetic in it stays in sight. Many of these are refused
        // by another rule as well, so the blanked text is checked directly.
        for command in [
            "git -c alias.x='!f() { (( y )); }; f' x; gh pr view 5 # ready",
            "git -c core.pager='(( y ))' log; gh pr view 5 # ready",
            "git log --grep '(( y ))'; gh pr view 5 # ready",
            "gh alias set x --shell '(( y ))'; gh pr view 5 # ready",
            "gh alias set x --jq '(( y ))'; gh pr view 5 # ready",
            "gh extension exec x --jq '(( y ))' # ready",
            "gh ext exec x --jq '(( y ))' # ready",
            "gh x --jq '(( y ))' # ready",
            "gh -R o/r pr list --jq '(( y ))' # ready",
            "gh pr view 5 -- --jq '(( y ))' # ready",
            "gh pr comment 5 --body '(( y ))' # ready",
            "bash <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "sh -s <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "zsh <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "eval <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "source /dev/stdin <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            ". /dev/stdin <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "xargs <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "python3 - <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "<<'EOF' cat\n(( y ))\nEOF\ngh pr view 5 # ready",
            "gh alias set x - <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "gh <<'EOF' pr comment 5 --body-file -\n(( y ))\nEOF\n# ready",
            // `{`, `}` and `!` where a command's name goes are not followed,
            // so nothing in the command is blanked.
            "{ jq '(( y ))' x.json; } && gh pr view 5 # ready",
            "! grep -q '(( y ))' x && gh pr view 5 # ready",
        ] {
            assert!(blanked(command).contains("(( y ))"), "{command}");
            assert!(reason(command).contains("`((`"), "{command}");
        }
        // The same shapes with a command that only reads them as data.
        for command in [
            "gh pr list --jq '(( y ))' # ready",
            "jq '(( y ))' x.json && gh pr view 5 # ready",
            "cat <<'EOF'\n(( y ))\nEOF\ngh pr view 5 # ready",
            "gh pr comment 5 --body-file - <<'EOF'\n(( y ))\nEOF\n# ready",
            "gh pr comment 5 --body-file - <<'EOF'\n- [x] done ((soon))\nEOF\n# ready",
            "cat <<'EOF'\n- [x] done ((soon))\nEOF\ngh pr view 5 # ready",
        ] {
            assert!(!blanked(command).contains("(( y ))"), "{command}");
        }
        // A `[` in a single-quoted argument of git or gh's `--body` is
        // still read as a possible subscript.
        for command in [
            "git log --grep 'a[x]'; gh pr view 5 # ready",
            "gh pr comment 5 --body 'a[x]' # ready",
        ] {
            assert!(reason(command).contains("`[`"), "{command}");
        }
    }

    #[test]
    fn expansions_that_hide_gh_or_ready_are_read_through() {
        for command in [
            "g$()h pr re$()ady 14",
            "g``h pr re``ady 14",
            "g${x}h pr re${y}ady 14",
            "g$@h pr re$@ady 14",
            "g$()h pr $'\\x72eady' 14",
            "$GH pr $'\\x72eady' 14",
            "g$()h pr view 14",
            "/opt/homebrew/bin/g? pr ready 14",
            "/opt/homebrew/bin/g? pr rea?y 14",
            "echo 14 | xargs /opt/homebrew/bin/g? pr ready",
            "x=$(echo 'g'h); $x pr re$()ady 5",
            // A wrapper with a computed argument, which can be gh.
            "T=$(printf '\\x67h'); echo pr ready 14 | xargs $T",
            // A pattern anywhere can spell ready, not only in the name.
            "T=$(printf '\\x67h'); $T pr rea?y 14",
        ] {
            reason(command);
        }
        // A command that expands anything is read, so one the reader cannot
        // follow is refused.
        reason("g$()h pr view 5 'oops");
        // Honest commands with expansions or patterns still pass.
        let host = Fake::new(&empty_review());
        for command in [
            "echo $HOME",
            "awk '{print $1}' file",
            "IFS=$'\\n'; for f in $(ls); do echo $f; done",
            "ls *.md | xargs grep -l ready",
            "case $x in a) echo a;; esac",
            "gh pr view $(git branch --show-current) --json files --jq '.files[].path'",
            "gh pr list --state merged | awk '{print $1}'",
            "for f in *.md; do grep -l ready \"$f\"; done",
            "git log --merges --format='%h %s' | head",
            "echo \"merged ${COUNT} PRs\"",
            "gh pr view 14 --json mergeable --jq .mergeable",
            "for f in crates/*/Cargo.toml; do echo $f; done",
            // Once an accepted false refusal: the `[` is single quoted, in
            // an argument of gh, which never reads one as a variable's name.
            "gh pr checks 14 --json name,bucket --jq '.[] | .name' | grep -i ready",
        ] {
            assert!(passed(command, &host), "{command}");
        }
        // Accepted false refusals: honest lines refused because the hook
        // leans strict. The first runs a wrapper with a computed argument
        // in a line that mentions merge; the second has a pattern word,
        // which counts as mentioning ready, and a computed command name.
        for command in [
            "find \"$d\" -name '*.rs' | xargs grep -l merge",
            "for f in *.rs; do \"$TOOL\" \"$f\"; done",
        ] {
            assert!(!passed(command, &host), "{command}");
        }
    }

    #[test]
    fn gh_data_values_and_plain_globs_do_not_count_as_ready_or_merge() {
        let host = Fake::new(&empty_review());
        // Refused before #45: merge or ready only in a value of gh's
        // `--json`, `--jq`, `-q`, `--template` or `-t`, which gh reads as
        // data, or a pattern only in an argument of a plain command, in a
        // line that never mentions gh.
        for command in [
            "gh pr list --json number,mergeable --jq \".[] | select(.mergeable == \\\"MERGEABLE\\\") | .number\"",
            "gh pr view 5 --json reviewDecision,mergeable --jq \"[.reviewDecision, .mergeable] | @tsv\"",
            "gh pr view 5 --json=mergeStateStatus --jq=\".statusCheckRollup[].state\"",
            "gh api repos/jonyardley/ostinato/pulls --jq \".[] | [.number, .mergeable_state] | @tsv\"",
            "gh pr list -q \".[].title\" --json title,mergedAt",
            "gh pr list --json number --template \"{{range .}}{{.number}} merged{{end}}\"",
            "ls *foo*; find \"$d\" -name x",
            "ls crates/*/src; find \"$dir\" -name x -print",
            "gh pr view 5 --json number,mergeable | jq -r .number",
            "gh pr list --json number,mergeable | grep -c MERGEABLE",
            "N=5; gh pr view 5 --json mergeStateStatus --jq .mergeStateStatus | head -1",
        ] {
            assert!(passed(command, &host), "{command}");
        }
        // A known limit: string building that runs gh by a variable is not
        // caught. `printf %s%s rea dy | xargs $TOOL pr` already passed on
        // main; a pattern feeding xargs passes the same way.
        assert!(passed("ls rea?y | xargs $TOOL pr", &host));
        // Still refused: a real mention outside those values, a value that
        // can reach something that runs it, and patterns that can name gh
        // or its subcommand.
        let host = Fake::new(&filled());
        for command in [
            "gh api user --jq '\"ready\"' | xargs gh pr",
            "gh api user --jq '\"gh pr ready 5\"' | bash",
            "gh api user --jq '\"gh pr ready 5\"' | python3 -c 'import sys'",
            "gh pr view 5 --json mergeable; $(gh api user --jq '\"gh pr ready 5\"')",
            "gh pr view 5 --json mergeable; x='a[$(gh pr ready 5)]'; (( x ))",
            "gh pr view 5 --json mergeable --jq \".[]\"; gh pr merge 5; (( x ))",
            "gh pr view 5 -- --json mergeable; (( x ))",
            "gh -R o/r pr view 5 --json mergeable; (( x ))",
            "gh pr view 5 --json \"$F\" --jq mergeable; (( x ))",
            "gh pr view 5 --json mergeable --jq \"$F\"; (( x ))",
            "gh pr view 5 --json mergeable; f() { :; }; (( x ))",
            "gh api repos/o/r/pulls/5/mer?e -X PUT",
            "/opt/homebrew/bin/g? pr rea?y 5",
            "for f in /opt/homebrew/bin/g?; do \"$f\" pr view 5; done",
            "ls rea?y; $TOOL pr 5",
            "ls rea?y; echo 5 | xargs gh pr",
            "for f in *.rs; do \"$TOOL\" \"$f\"; done",
            // Output reaching something that runs it.
            "gh api user --jq '\"a[\\u0024(gh pr ready 5)]\"' > f; read x < f; (( x ))",
            "gh api user --jq '\"a[\\u0024(gh pr ready 5)]\"' > f; read x < f; [[ x -eq 1 ]]",
            // gh flag parsing.
            "gh pr view 5 --json mergeable; gh pr -b --jq merge 5; (( x ))",
            "gh pr view 5 --json mergeable; gh pr --template --jq ready 5; (( x ))",
            "gh workflow run x --json merge; (( x ))",
            // An assignment, `$'` or a heredoc body beside a data mention.
            "gh pr view 5 --json mergeable; X=ready; (( x ))",
            "gh pr view 5 --json mergeable; x=$'\\x72eady'; (( x ))",
            "gh pr view 5 --json mergeable; cat <<EOF\nmerge\nEOF\n(( x ))",
        ] {
            assert!(refused(command, &host), "{command}");
        }
        // Read strictly, so that every check the hook makes on a line that
        // mentions ready or merge runs: a command beside the data that can
        // run gh's output, gh's flags read as gh reads them, an
        // assignment, `$'` and a heredoc body.
        for command in [
            "gh api user --jq '\"gh pr ready 5\"' | awk 'BEGIN{getline l; system(l)}'",
            "gh api user --jq '\"gh pr ready 5\"' | git -c alias.x='!sh' x",
            "gh api user --jq '\"gh pr ready 5\"' | gh alias set --shell x -",
            "gh pr view 5 --json mergeable; declare -i x=y",
            "gh pr view 5 --json mergeable; read x < f",
            "gh pr view 5 --json mergeable | /tmp/cat",
            "gh pr view 5 --json mergeable; gh pr -b --jq merge 5",
            "gh pr view 5 --json mergeable; gh pr --template --jq ready 5",
            "gh workflow run x --json merge",
            "gh workflow run x --json=merge",
            "gh pr view 5 --json mergeable; X=ready",
            "gh pr view 5 --json mergeable; echo $'\\x72eady'",
            "gh pr view 5 --json mergeable; cat <<'EOF'\nmerge\nEOF",
            "gh pr view 5 --json mergeable | awk 1",
            "gh pr view 5 --json mergeable | sort",
        ] {
            assert!(
                matches!(read(command), Ok(Some((_, true, true))) | Err(_)),
                "{command}"
            );
        }
        for command in [
            "gh pr view 5 --json number,mergeable | jq -r .number",
            "gh api repos/o/r/pulls --jq \".[].mergeable_state\"",
        ] {
            assert!(
                matches!(read(command), Ok(Some((_, true, false)))),
                "{command}"
            );
        }
    }

    #[test]
    fn locale_quoting_is_refused() {
        for command in [
            "$\"gh\" pr ready 14",
            "gh pr $\"ready\" 14",
            "echo \"'\"; $\"gh\" pr ready 14; echo \"'\"",
        ] {
            assert!(reason(command).contains("$\"...\""), "{command}");
        }
    }

    #[test]
    fn monitor_commands_are_checked_like_bash() {
        let monitor = |command: &str| serde_json::json!({"tool_name": "Monitor", "tool_input": {"command": command, "description": "x"}, "cwd": "/work/ostinato"});
        assert_eq!(
            code(&monitor("gh pr ready 5"), &Fake::new(&empty_review())),
            2
        );
        assert_eq!(code(&monitor("gh pr ready 5"), &Fake::new(&filled())), 0);
        assert_eq!(
            code(&monitor("echo $(gh pr ready 5)"), &Fake::new(&filled())),
            2
        );
        assert_eq!(code(&monitor("tail -f log"), &Fake::new("")), 0);
        // A WebSocket monitor runs no shell; one with neither is refused.
        let ws =
            serde_json::json!({"tool_name": "Monitor", "tool_input": {"ws": {"url": "wss://x"}}});
        assert_eq!(code(&ws, &Fake::new("")), 0);
        let neither =
            serde_json::json!({"tool_name": "Monitor", "tool_input": {"description": "x"}});
        assert_eq!(code(&neither, &Fake::new("")), 2);
        let both =
            serde_json::json!({"tool_name": "Monitor", "tool_input": {"ws": {}, "command": 5}});
        assert_eq!(code(&both, &Fake::new("")), 2);
    }

    // Inputs the hook cannot read.

    #[test]
    fn odd_events_are_refused() {
        let host = Fake::new(&filled());
        for event in [
            serde_json::json!({}),
            serde_json::json!([]),
            Value::Null,
            serde_json::json!("gh pr ready 5"),
            serde_json::json!(3),
            serde_json::json!({"tool_name": 7}),
            serde_json::json!({"tool_name": "Bash"}),
            serde_json::json!({"tool_name": "Bash", "tool_input": []}),
            serde_json::json!({"tool_name": "Bash", "tool_input": {"command": 5}}),
        ] {
            assert_eq!(code(&event, &host), 2, "{event}");
        }
    }

    #[test]
    fn errors_inside_the_hook_are_refused() {
        let mut host = Fake::new(&filled());
        host.panics = true;
        let input = bash("gh pr ready 5").to_string();
        let (code, reason) = run(input.as_bytes(), &host, None);
        assert_eq!(code, 2);
        assert!(reason.unwrap().starts_with(PREFIX));
        for bad in [&b""[..], b"not json", b"\xff\xfe"] {
            assert_eq!(run(bad, &host, None).0, 2);
        }
    }
}
