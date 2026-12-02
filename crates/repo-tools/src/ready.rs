//! Claude Code `PreToolUse` hook for Bash and Monitor, the two tools that
//! run a shell command, set in .claude/settings.json. The settings run the
//! copy `just install-hooks` puts in the home folder, never a build from
//! the worktree, which a sandboxed command could rewrite.
//!
//! It refuses `gh pr merge` outright, in any repo: an interactive session
//! runs gh as an admin that branch protection does not stop, so this is
//! the only lock there. Before `gh pr ready` it reads the pull request's
//! live description and refuses while "## Look at" or "## Review" is empty
//! or a placeholder, by the same rules as `pr-body`, in any repo. `gh pr
//! ready --undo` goes back to draft and always passes. `gh api` calls that
//! mark a pull request ready or merge one are refused too.
//!
//! The command is read as text, with no shell parser: backslash newlines
//! joined, lower cased, quotes and backslashes removed, then split into
//! segments at `;`, `&`, `|`, parentheses and newlines, and into words at
//! blanks and `<`, `>`. gh is found as any word that is `gh` or ends in
//! `/gh`, and its command and subcommand are found the way gh's cobra
//! finds them. A pr subcommand or gh command the shell computes is refused,
//! and when the command mentions ready or merge, so is anything that could
//! name a command the hook cannot see: a variable or pattern where a
//! command's name goes or before a pr or api word, an argument a wrapper such as `xargs` or `bash -c`
//! runs, `eval`, `$'...'`, and, beside gh, `$(...)`, backticks, process
//! substitution and git aliases. Scripts, existing aliases and extensions,
//! and string building piped into a shell are known limits
//! (docs/repo-hooks.md).
//!
//! Exit 2 refuses the call, with the reason on standard error; exit 0 lets
//! it through. Claude Code blocks only on exit 2, so the hook fails closed:
//! an event it cannot read, a description it cannot fetch, and any error
//! or panic of its own are refused. The settings entry turns a missing or
//! broken binary into a refusal too, and so does an installed copy older
//! than the [`HOOK_VERSION`] the settings name.

use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use serde_json::Value;

use crate::pr_body;

/// The exit code that refuses the call.
pub const REFUSE: u8 = 2;

/// What every refusal starts with, so it is clear which hook spoke.
pub const PREFIX: &str = "Blocked by the gh pr ready hook (ostinato-repo-tools ready-hook): ";

/// The hook's version. The settings name the version they expect, and an
/// installed copy older than that refuses every command until `just
/// install-hooks` runs again; settings expecting this version or an older
/// one pass (docs/repo-hooks.md).
pub const HOOK_VERSION: u32 = 2;

/// The Claude Code tools that run a shell command given as
/// `tool_input.command`: Bash, and Monitor, which runs its command in the
/// background and streams what it prints.
pub const SHELL_TOOLS: &[&str] = &["Bash", "Monitor"];

/// How pflag spells true for a bool flag given as `--undo=VALUE`.
const TRUE_WORDS: &[&str] = &["true", "t", "1"];

/// Flags cobra knows take no value while it looks for gh's command and
/// subcommand. Any other flag without `=`, long or of two characters,
/// takes the next word as its value.
const BOOL_FLAGS: &[&str] = &["-h", "--help", "--version"];

/// Characters that end a segment, a simple command of its own.
const SEGMENT_ENDS: &[char] = &[';', '&', '|', '(', ')', '\n'];

/// Characters in a word that let the shell compute it.
const COMPUTED: &[char] = &['$', '`', '*', '?', '[', '{'];

/// Words after which the next word is still where a command's name goes.
const RESERVED: &[&str] = &[
    "do", "then", "else", "elif", "if", "while", "until", "!", "time", "{", "coproc",
];

/// Words that run their arguments as a command.
const WRAPPERS: &[&str] = &[
    "exec", "command", "env", "sudo", "nohup", "nice", "timeout", "stdbuf", "xargs", "watch",
    "eval", "bash", "sh", "zsh", "dash", "ksh", "-exec", "-execdir", "-ok", "-okdir",
];

/// Words that move a command to another folder.
const MOVES: &[&str] = &["cd", "pushd", "popd", "chdir"];

/// Variables that change which repo gh or git reads.
const REPO_VARS: &[&str] = &["gh_repo", "gh_host", "git_dir", "git_work_tree"];

/// GraphQL mutations that mark a pull request ready or merge one.
const MUTATIONS: &[&str] = &[
    "markpullrequestreadyforreview",
    "mergepullrequest",
    "enablepullrequestautomerge",
    "enqueuepullrequest",
];

/// Text that hides what runs, refused beside gh in a command that
/// mentions ready or merge.
const HIDING: &[(&str, &str)] = &[
    ("$(", "command substitution"),
    ("`", "a backtick"),
    ("<(", "process substitution"),
    (">(", "process substitution"),
    ("alias.", "a git alias"),
];

/// The hook refuses the command, saying why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

fn refuse<T>(why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(why.into()))
}

/// A `gh pr ready` the command runs: the PR number or URL, and the repo
/// `-R` names, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyCall {
    pub pr: String,
    pub repo: Option<String>,
}

/// What the hook asks of the outside world, so tests can stand in for gh.
pub trait Host {
    /// The PR's live description, read in `cwd`.
    ///
    /// # Errors
    ///
    /// A message when it cannot be read.
    fn fetch_body(
        &self,
        pr: &str,
        cwd: Option<&Path>,
        repo: Option<&str>,
    ) -> Result<String, String>;
}

/// The real gh.
#[derive(Debug, Clone, Copy, Default)]
pub struct Real;

impl Host for Real {
    fn fetch_body(
        &self,
        pr: &str,
        cwd: Option<&Path>,
        repo: Option<&str>,
    ) -> Result<String, String> {
        pr_body::fetch_body(Some(pr), cwd, repo)
    }
}

/// gh as a word of its own, so `/usr/bin/gh` counts but "github" and
/// "high" do not.
fn mentions_gh(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let before = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let after = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
    chars.windows(2).enumerate().any(|(at, pair)| {
        matches!(pair, ['g', 'h'])
            && (at == 0 || !chars.get(at - 1).copied().is_some_and(before))
            && !chars.get(at + 2).copied().is_some_and(after)
    })
}

/// `NAME=` or `NAME+=` at the start of a word: an assignment.
fn is_assignment(text: &str) -> bool {
    let name_end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let tail = text.get(name_end..).unwrap_or_default();
    name_end > 0
        && !text.starts_with(|c: char| c.is_ascii_digit())
        && (tail.starts_with('=') || tail.starts_with("+="))
}

/// `$'` or `$"` opening a quote in the command as written. Inside another
/// quote, as in `'^$'` or `"cost 5$"`, the `$` is plain text.
fn opens_dollar_quote(command: &str) -> bool {
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (None | Some('"'), '\\') => {
                chars.next();
            }
            (None, '$') if chars.peek().is_some_and(|n| matches!(n, '\'' | '"')) => {
                return true;
            }
            (None, '\'' | '"') => quote = Some(c),
            _ => {}
        }
    }
    false
}

fn is_computed(word: &str) -> bool {
    word.contains(COMPUTED)
}

/// The text with every `$name`, `${...}`, `{` and `}` removed, so pieces
/// the shell joins, as in `mer${z}ge`, read as one word.
fn join_expansions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {}
            '$' => match chars.peek().copied() {
                Some('{') => {
                    let mut depth = 0_u32;
                    for c in chars.by_ref() {
                        if c == '{' {
                            depth += 1;
                        } else if c == '}' {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                break;
                            }
                        }
                    }
                }
                Some(n) if n.is_ascii_alphabetic() || n == '_' => {
                    while chars
                        .peek()
                        .is_some_and(|n| n.is_ascii_alphanumeric() || *n == '_')
                    {
                        chars.next();
                    }
                }
                Some(n) if n.is_ascii_digit() || "@*#?$!-".contains(n) => {
                    chars.next();
                }
                _ => out.push('$'),
            },
            _ => out.push(c),
        }
    }
    out
}

/// The word in each segment where the command's name goes, past reserved
/// words, assignments, redirects and `time`'s options.
fn heads(text: &str) -> Vec<String> {
    let text = text
        .replace(">&", ">")
        .replace("<&", "<")
        .replace("&>", ">");
    let mut out = Vec::new();
    for seg in text.split(SEGMENT_ENDS) {
        let mut skip_next = false;
        let mut after_time = false;
        for token in seg.split_whitespace() {
            if skip_next {
                skip_next = false;
                continue;
            }
            if after_time && token.starts_with('-') {
                continue;
            }
            after_time = token == "time";
            if RESERVED.contains(&token) || is_assignment(token) {
                continue;
            }
            if let Some(at) = token.find(['<', '>']) {
                let name = token.get(..at).unwrap_or_default();
                if name.chars().all(|c| c.is_ascii_digit()) {
                    skip_next = token.ends_with(['<', '>']);
                    continue;
                }
                out.push(name.to_owned());
            } else {
                out.push(token.to_owned());
            }
            break;
        }
    }
    out
}

/// `env -C DIR` or `env --chdir=DIR` in a segment: env runs in another
/// folder.
fn env_moves(seg: &[&str]) -> bool {
    seg.iter()
        .position(|w| w.rsplit('/').next() == Some("env"))
        .is_some_and(|at| {
            seg.iter().skip(at + 1).any(|w| {
                w.starts_with("--chdir")
                    || (w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
            })
        })
}

/// The command as the hook reads it: backslash newlines joined, lower
/// cased, quotes and backslashes removed.
fn normalise(command: &str) -> String {
    command
        .replace("\\\n", "")
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect()
}

/// The text's segments, each split into words.
fn segments(text: &str) -> Vec<Vec<&str>> {
    text.split(SEGMENT_ENDS)
        .map(|seg| {
            seg.split(|c: char| c.is_whitespace() || c == '<' || c == '>')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|seg| !seg.is_empty())
        .collect()
}

/// The words cobra reads as gh's command, subcommand and so on, before the
/// leaf command parses its own flags: flags are dropped, each taking the
/// next word unless it holds `=`, is in [`BOOL_FLAGS`] or is a cluster of
/// short flags, and `--` ends the search.
fn command_words<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&arg) = args.get(i) {
        i += 1;
        if arg == "--" {
            break;
        }
        if arg.starts_with('-') {
            if !arg.contains('=')
                && !BOOL_FLAGS.contains(&arg)
                && (arg.starts_with("--") || arg.len() == 2)
            {
                i += 1;
            }
        } else {
            out.push(arg);
        }
    }
    out
}

/// The `gh pr ready` in `args` (gh's arguments), or `None` for `--undo`.
/// `moved` says the command changes folder or the repo gh reads.
fn ready_call(args: &[&str], moved: bool) -> Result<Option<ReadyCall>, Refusal> {
    let mut words = Vec::new();
    let mut repo = None;
    let mut undo = false;
    let mut i = 0;
    while let Some(&arg) = args.get(i) {
        i += 1;
        if arg == "--" {
            words.extend(args.get(i..).unwrap_or_default());
            break;
        } else if arg == "-r" || arg == "--repo" {
            repo = args.get(i).map(|v| (*v).to_owned());
            i += 1;
        } else if let Some(value) = arg.strip_prefix("--repo=") {
            repo = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("-r") {
            repo = Some(value.trim_start_matches('=').to_owned());
        } else if arg == "--undo" {
            undo = true;
        } else if let Some(value) = arg.strip_prefix("--undo=") {
            undo = TRUE_WORDS.contains(&value);
        } else if !arg.starts_with('-') || arg == "-" {
            words.push(arg);
        }
    }
    if undo {
        return Ok(None);
    }
    let Some(pr) = words.iter().skip_while(|w| **w != "ready").nth(1) else {
        return refuse("`gh pr ready` names no pull request. Give its number or URL.");
    };
    let url = pr.starts_with("https://") || pr.starts_with("http://");
    let number = pr.chars().all(|c| c.is_ascii_digit());
    if !url && !number {
        return refuse(format!(
            "`gh pr ready {pr}` does not name the pull request by number or URL. Give one."
        ));
    }
    if moved && !url && repo.is_none() {
        return refuse(
            "the command changes folder or the repo gh reads, so the hook cannot tell which \
             pull request `gh pr ready` means. Name it by URL or with -R owner/repo.",
        );
    }
    Ok(Some(ReadyCall {
        pr: (*pr).to_owned(),
        repo,
    }))
}

/// Reads one gh run, `args` its arguments to the end of the segment and
/// `text` the whole command, adding any `gh pr ready` to `readies`.
fn check_gh(
    text: &str,
    args: &[&str],
    strict: bool,
    moved: bool,
    readies: &mut Vec<ReadyCall>,
) -> Result<(), Refusal> {
    let words = command_words(args);
    let Some(&group) = words.first() else {
        if strict || args.is_empty() {
            return refuse(
                "gh runs with no command the hook can see, as under xargs or find. Run gh \
                 with its command written out.",
            );
        }
        return Ok(());
    };
    if is_computed(group) {
        return refuse(format!(
            "gh's command `{group}` is computed by the shell, so the hook cannot tell what \
             runs. Write it out."
        ));
    }
    let sub = words.get(1).copied();
    match (group, sub) {
        ("pr", None) => refuse(
            "`gh pr` runs with no subcommand the hook can see, as under xargs or find. Write \
             it out.",
        ),
        ("pr", Some(sub)) if is_computed(sub) => refuse(format!(
            "the pr subcommand `{sub}` is computed by the shell, so the hook cannot tell what \
             runs. Write it out."
        )),
        ("pr", Some("merge")) => {
            refuse("agents never merge. `gh pr merge` is refused in every repo; the owner merges.")
        }
        ("pr", Some("ready")) => {
            readies.extend(ready_call(args, moved)?);
            Ok(())
        }
        ("alias", sub) if strict && sub.is_none_or(|s| matches!(s, "set" | "import")) => refuse(
            "the command sets a gh alias and mentions ready or merge, and the hook cannot see \
             inside an alias.",
        ),
        ("api", _) if strict && args.iter().any(|a| a.contains(['$', '`'])) => refuse(
            "a gh api call in a command that mentions ready or merge uses a variable or a \
             substitution, so the hook cannot see what it does.",
        ),
        ("api", _) if words.contains(&"graphql") && text.contains(['$', '`']) => refuse(
            "a gh api graphql call uses a variable or a substitution, so the hook cannot see \
             whether it marks a pull request ready or merges one. Pass the query inline.",
        ),
        _ => Ok(()),
    }
}

/// `key` at the start of `token` or straight after an `=`.
fn assigns(token: &str, key: &str) -> bool {
    token
        .match_indices(key)
        .any(|(at, _)| at == 0 || token.get(..at).is_some_and(|b| b.ends_with('=')))
}

/// The pull request id and what follows it, wherever `pulls/` starts
/// `token` or follows a `/`.
fn after_pulls(token: &str) -> impl Iterator<Item = &str> {
    token
        .match_indices("pulls/")
        .filter(move |&(at, _)| at == 0 || token.get(..at).is_some_and(|b| b.ends_with('/')))
        .filter_map(move |(at, _)| token.get(at + "pulls/".len()..))
        .map(|rest| rest.split(['?', '#']).next().unwrap_or(rest))
        .map(|rest| rest.strip_suffix('/').unwrap_or(rest))
}

/// `pulls/N/merge`, with an optional `/` after it. The id may be empty, as
/// `pulls/$n/mer${z}ge` reads once its expansions are taken out.
fn is_merge_path(token: &str) -> bool {
    after_pulls(token).any(|rest| {
        rest.strip_suffix("/merge")
            .is_some_and(|id| !id.contains('/'))
    })
}

/// `pulls/N`, with an optional `/` after it.
fn is_pull_path(token: &str) -> bool {
    after_pulls(token).any(|id| !id.is_empty() && !id.contains('/'))
}

/// Refuses an API call, through gh or anything else, that marks a pull
/// request ready or merges one.
fn check_api(text: &str, words: &[&str]) -> Result<(), Refusal> {
    if let Some(name) = MUTATIONS.iter().find(|m| text.contains(**m)) {
        return refuse(format!(
            "the command calls the GitHub API's {name}, which marks a pull request ready or \
             merges one. Agents never merge; use `gh pr ready` to mark one ready."
        ));
    }
    if words.iter().any(|w| is_merge_path(w)) {
        return refuse(
            "the command calls the GitHub API to merge a pull request. Agents never merge.",
        );
    }
    if words.iter().any(|w| is_pull_path(w)) && words.iter().any(|w| assigns(w, "draft=")) {
        return refuse(
            "the command changes a pull request's draft state through the API, which skips \
             the description check. Use `gh pr ready` instead.",
        );
    }
    if words.contains(&"graphql")
        && words
            .iter()
            .any(|w| *w == "--input" || w.starts_with("--input=") || assigns(w, "query=@"))
    {
        return refuse(
            "gh api graphql reads its query from a file, so the hook cannot see whether it \
             marks a pull request ready or merges one. Pass the query inline.",
        );
    }
    Ok(())
}

/// In a command that mentions ready or merge, refuses what could name a
/// command the hook cannot see.
fn check_hiding(raw: &str, text: &str, segs: &[Vec<&str>]) -> Result<(), Refusal> {
    let hidden = |what: &str| {
        refuse(format!(
            "the command mentions ready or merge and uses {what}, so the hook cannot tell \
             what runs. Run gh directly, and pass long text by file (--body-file, git commit \
             -F)."
        ))
    };
    if opens_dollar_quote(raw) {
        return hidden("`$'...'` or `$\"...\"` quoting");
    }
    if let Some(head) = heads(text)
        .into_iter()
        .find(|h| is_computed(h) && !matches!(h.as_str(), "[" | "[["))
    {
        return hidden(&format!("`{head}` as a command's name"));
    }
    for seg in segs {
        if seg.contains(&"eval") {
            return hidden("eval");
        }
        if seg.contains(&"alias") {
            return hidden("a shell alias");
        }
        let computed = seg.iter().enumerate().find(|(at, w)| {
            is_computed(w)
                && !matches!(**w, "{" | "[" | "[[")
                && seg.iter().skip(at + 1).any(|w| matches!(*w, "pr" | "api"))
        });
        if let Some((_, word)) = computed {
            return hidden(&format!(
                "`{word}`, which the shell computes, before pr or api"
            ));
        }
        let wrapper = seg.iter().position(|w| {
            let base = w.rsplit('/').next().unwrap_or(w);
            WRAPPERS.contains(&base)
        });
        if let Some(at) = wrapper {
            let runs = seg.get(at + 1..).unwrap_or_default();
            if let Some(word) = runs.iter().find(|w| w.contains(['$', '`'])) {
                return hidden(&format!("`{word}` in what a wrapper runs"));
            }
        }
    }
    Ok(())
}

/// Reads `command`, refusing it or returning every `gh pr ready` it runs.
///
/// # Errors
///
/// A [`Refusal`] saying why the command is refused.
pub fn check(command: &str) -> Result<Vec<ReadyCall>, Refusal> {
    let text = normalise(command);
    let joined = join_expansions(&text);
    let gh = mentions_gh(&text) || mentions_gh(&joined);
    let strict = [&text, &joined]
        .iter()
        .any(|t| t.contains("ready") || t.contains("merge"))
        || opens_dollar_quote(command);
    let segs = segments(&text);
    let words: Vec<&str> = segs.iter().flatten().copied().collect();
    let moved = words.iter().any(|w| MOVES.contains(w))
        || segs.iter().any(|seg| env_moves(seg))
        || REPO_VARS.iter().any(|v| text.contains(v));
    if gh
        && segs
            .iter()
            .any(|seg| seg.contains(&"hash") && seg.contains(&"-p"))
    {
        return refuse(
            "the command mentions gh and gives a command another name with `hash -p`, so the \
             hook cannot tell what runs. Run gh by its own name.",
        );
    }
    let mut readies = Vec::new();
    for seg in &segs {
        for (at, word) in seg.iter().enumerate() {
            if *word == "gh" || *word == "=gh" || word.ends_with("/gh") {
                let args = seg.get(at + 1..).unwrap_or_default();
                check_gh(&text, args, strict, moved, &mut readies)?;
            }
        }
    }
    check_api(&text, &words)?;
    let joined_segs = segments(&joined);
    let joined_words: Vec<&str> = joined_segs.iter().flatten().copied().collect();
    check_api(&joined, &joined_words)?;
    if strict {
        check_hiding(command, &text, &segs)?;
    }
    if gh
        && strict
        && let Some((_, what)) = HIDING.iter().find(|(t, _)| text.contains(t))
    {
        return refuse(format!(
            "the command mentions gh and ready or merge and uses {what}, so the hook cannot \
             tell what runs. Run gh directly, and pass long text by file (--body-file, git \
             commit -F)."
        ));
    }
    Ok(readies)
}

/// The hook's answer for one event: the exit code and the reason to print.
#[must_use]
pub fn decide(event: &Value, host: &dyn Host) -> (u8, Option<String>) {
    let refused = |why: &str| (REFUSE, Some(format!("{PREFIX}{why}")));
    let Some(event) = event.as_object() else {
        return refused("the hook event is not a JSON object.");
    };
    let Some(tool) = event.get("tool_name").and_then(Value::as_str) else {
        return refused("the hook event names no tool.");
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
        return refused(&format!("the {tool} event has no command."));
    };
    let cwd = event
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(Path::new);
    let calls = match check(command) {
        Ok(calls) => calls,
        Err(Refusal(why)) => return refused(&why),
    };
    for call in calls {
        let body = match host.fetch_body(&call.pr, cwd, call.repo.as_deref()) {
            Ok(body) => body,
            Err(err) => return refused(&format!("could not read the PR description. {err}")),
        };
        if let Some(message) = pr_body::body_message(&body) {
            return refused(&format!("{message} Then run `gh pr ready` again."));
        }
    }
    (0, None)
}

/// The whole hook on `input`, the event as Claude Code sends it: any error
/// or panic refuses. Returns the exit code and the reason to print.
#[must_use]
pub fn run(input: &[u8], host: &dyn Host) -> (u8, Option<String>) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let text = std::str::from_utf8(input)
            .map_err(|err| format!("the hook event is not UTF-8 text ({err})"))?;
        let event: Value = serde_json::from_str(text)
            .map_err(|err| format!("the hook event is not JSON ({err})"))?;
        Ok::<_, String>(decide(&event, host))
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
        run(&input, &Real)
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
    use std::path::PathBuf;

    use super::*;
    use crate::pr_body::tests::{empty_review, filled};

    /// What the hook should make of a command.
    #[derive(Debug, PartialEq, Eq)]
    enum Want {
        Pass,
        Refuse,
        Ready(&'static str, Option<&'static str>),
    }
    use Want::{Pass, Ready, Refuse};

    fn got(command: &str) -> Want {
        match check(command) {
            Err(_) => Refuse,
            Ok(calls) => match calls.as_slice() {
                [] => Pass,
                [call] => match (call.pr.as_str(), call.repo.as_deref()) {
                    ("5", None) => Ready("5", None),
                    ("5", Some("a/b")) => Ready("5", Some("a/b")),
                    ("https://github.com/a/b/pull/5", None) => {
                        Ready("https://github.com/a/b/pull/5", None)
                    }
                    other => panic!("unexpected call {other:?} for {command:?}"),
                },
                more => panic!("{} calls for {command:?}", more.len()),
            },
        }
    }

    const TABLE: &[(&str, Want)] = &[
        // Honest commands that must pass.
        ("cargo test", Pass),
        (
            "for n in 5:a 6:b; do gh issue comment ${n%%:*} --body \"merged ${n#*:}\"; done",
            Pass,
        ),
        ("gh pr view 5 --json mergeable", Pass),
        ("git merge origin/main && gh pr checks", Pass),
        ("gh pr ready --undo", Pass),
        ("gh pr ready 5 --undo=true", Pass),
        ("gh pr ready 5 --undo=1", Pass),
        ("gh api repos/o/r/rulesets/$id", Pass),
        ("gh pr list --json number,mergeable --jq .number", Pass),
        ("git log --oneline | grep -i merge", Pass),
        ("[[ -n \"$x\" ]] && echo merged", Pass),
        ("gh --version", Pass),
        (
            "gh pr create --draft --title 'Cut the hook' --body-file b.md",
            Pass,
        ),
        ("git status; echo ready", Pass),
        ("gh pr merg 5", Pass),
        ("github merge high", Pass),
        ("cargo test 2>&1 | tail -n 5; echo merged", Pass),
        (
            "echo $HOME > out.txt && gh pr view 5 --json mergeable",
            Pass,
        ),
        ("time -p cargo build; echo ready", Pass),
        ("gh api graphql -f query='{ viewer { login } }'", Pass),
        ("gh api repos/o/r/pulls/$n/comments --jq .[].body", Pass),
        (
            "curl https://api.github.com/repos/o/r/pulls/$n/comments # merge",
            Pass,
        ),
        ("grep -c '^$' file", Pass),
        ("rg '^## Review$' docs/", Pass),
        ("echo \"cost 5$\"", Pass),
        ("grep -c '^$' file; echo merged", Pass),
        ("{ gh pr view 5; }; echo merged", Pass),
        // gh pr ready: checked, with the PR and repo it names.
        ("gh pr ready 5", Ready("5", None)),
        ("gh pr ready 5 -R A/B", Ready("5", Some("a/b"))),
        ("gh pr ready --repo=a/b 5", Ready("5", Some("a/b"))),
        ("gh -R a/b pr ready 5", Ready("5", Some("a/b"))),
        ("gh pr ready 5 --undo=false", Ready("5", None)),
        ("gh pr ready --undo --undo=false 5", Ready("5", None)),
        ("cd x && gh pr ready 5 -R a/b", Ready("5", Some("a/b"))),
        (
            "cd x && gh pr ready https://github.com/a/b/pull/5",
            Ready("https://github.com/a/b/pull/5", None),
        ),
        ("gh pr ready", Refuse),
        ("gh pr ready my-branch", Refuse),
        ("cd ../x && gh pr ready 5", Refuse),
        ("GH_REPO=a/b gh pr ready 5", Refuse),
        ("GIT_DIR=../x/.git gh pr ready 5", Refuse),
        ("chdir ../x && gh pr ready 5", Refuse),
        ("env -C ../x gh pr ready 5", Refuse),
        ("env --chdir=../x gh pr ready 5", Refuse),
        // a: gh pr merge, plain or behind a wrapper, in any repo.
        ("gh pr merge 5", Refuse),
        ("gh pr merge --admin 5", Refuse),
        ("gh pr merge 5 -R jonyardley/intrada", Refuse),
        ("gh -R a/b pr merge 5", Refuse),
        ("gh pr --body x merge 5", Refuse),
        ("GH PR MERGE 5", Refuse),
        ("g\"h\" pr \"mer\"ge 5", Refuse),
        ("\\gh pr me\\rge 5", Refuse),
        ("gh pr \\\nmerge 5", Refuse),
        ("/opt/homebrew/bin/gh pr merge 5", Refuse),
        ("env FOO=1 gh pr merge 5", Refuse),
        ("command gh pr merge 5", Refuse),
        ("time gh pr merge 5", Refuse),
        ("echo 5 | xargs gh pr merge", Refuse),
        ("bash -c 'gh pr merge 5'", Refuse),
        ("eval \"gh pr merge 5\"", Refuse),
        ("bash <<EOF\ngh pr merge 5\nEOF", Refuse),
        ("(gh pr merge 5)", Refuse),
        ("{ gh pr merge 5; }", Refuse),
        ("git commit -m 'gh pr merge 5 later'", Refuse),
        // b: computed words.
        ("gh pr $x 5", Refuse),
        ("a=mer; gh pr ${a}ge 5", Refuse),
        ("gh pr {mer,}ge 5", Refuse),
        ("{gh,} pr merge 5", Refuse),
        ("gh $x merge 5", Refuse),
        ("G=gh; $G pr merge 5", Refuse),
        ("G=gh; \"$G\" pr merge 5", Refuse),
        ("$'\\x67\\x68' pr $'\\x6d'erge 5", Refuse),
        ("gh pr $'\\x6d'erge 5", Refuse),
        ("echo merge | xargs gh pr", Refuse),
        ("ls | xargs gh", Refuse),
        ("find . -name x -exec gh {} \\;", Refuse),
        ("find . -exec $G pr merge {} +", Refuse),
        ("/opt/homebrew/bin/g? pr merge 5", Refuse),
        ("bash -c \"$G pr merge 5\"", Refuse),
        ("timeout 5 $G pr merge 5", Refuse),
        ("gh pr $(echo merge) 5", Refuse),
        ("gh pr `echo merge` 5", Refuse),
        ("x=$(echo gh); $x pr merge 5", Refuse),
        ("f() { gh pr \"$1\" 5; }; f merge", Refuse),
        ("eval x; echo ready", Refuse),
        ("cat <(gh pr view 5) # ready", Refuse),
        // Pieces joined by an expansion.
        ("g${z}h pr mer${z}ge 5", Refuse),
        ("$g pr rea${z}dy 5", Refuse),
        ("gh api -X PUT repos/o/r/pulls/5/mer${z}ge", Refuse),
        (
            "curl -X PUT https://api.github.com/repos/o/r/pulls/5/mer${z}ge",
            Refuse,
        ),
        (
            "gh api graphql -f query='mutation { mergePull${z}Request }'",
            Refuse,
        ),
        // A computed name after a redirect or time's options.
        (">o $g pr merge 5", Refuse),
        ("2>/dev/null $g pr merge 5", Refuse),
        ("2> e $g pr merge 5", Refuse),
        ("2>&1 $g pr merge 5", Refuse),
        ("time -p $g pr merge 5", Refuse),
        // A computed word before pr or api, after any prefix.
        ("arch -arm64 $g pr merge 5", Refuse),
        ("caffeinate -i $g pr merge 5", Refuse),
        ("noglob $g pr merge 5", Refuse),
        ("nohup {gh,} pr merge 5", Refuse),
        ("env /opt/homebrew/bin/g[h] pr merge 5", Refuse),
        ("arch -arm64 $g api -X PUT repos/o/r/pulls/5/merge", Refuse),
        // gh under another name.
        ("=gh pr merge 5", Refuse),
        ("hash -p /opt/homebrew/bin/gh x; x pr merge 5", Refuse),
        ("alias x=gh; x pr merge 5", Refuse),
        // c: the API.
        (
            "gh api graphql -f query='mutation { markPullRequestReadyForReview(input: {}) { clientMutationId } }'",
            Refuse,
        ),
        (
            "gh api graphql -f query='mutation { mergePullRequest }'",
            Refuse,
        ),
        (
            "gh api graphql -f query='mutation { enablePullRequestAutoMerge }'",
            Refuse,
        ),
        (
            "gh api graphql -f query='mutation { enqueuePullRequest }'",
            Refuse,
        ),
        ("gh api -X PUT repos/o/r/pulls/5/merge", Refuse),
        ("gh api -X PUT 'repos/o/r/pulls/5/merge?a=1'", Refuse),
        ("gh api -X PUT repos/o/r/pulls/5/merge#x", Refuse),
        (
            "gh api -X PATCH 'repos/o/r/pulls/5?a=1' -F draft=false",
            Refuse,
        ),
        (
            "curl -X PUT https://api.github.com/repos/o/r/pulls/$n/mer${z}ge",
            Refuse,
        ),
        ("gh api graphql -f query=\"$(cat q.graphql)\"", Refuse),
        ("gh api graphql -f query=\"`cat q.graphql`\"", Refuse),
        ("gh api graphql -f query=\"$q\"", Refuse),
        ("gh api -X PATCH repos/o/r/pulls/5 -F draft=false", Refuse),
        ("gh api graphql -F query=@q.graphql # merge", Refuse),
        ("gh api graphql --input q.json # ready", Refuse),
        ("gh api graphql -F query=@q.graphql", Refuse),
        ("gh api graphql --input q.json", Refuse),
        ("gh api graphql -f query=\"mutation { mergeP$x }\"", Refuse),
        (
            "curl -X PUT https://api.github.com/repos/o/r/pulls/5/merge",
            Refuse,
        ),
        // e: setting an alias.
        ("gh alias set m 'pr merge'", Refuse),
        ("gh alias import a.yml # merge", Refuse),
        ("git config alias.m '!gh pr view' # then merge", Refuse),
        ("git -c alias.m='!gh pr view' m # merge", Refuse),
    ];

    #[test]
    fn the_table() {
        for (command, want) in TABLE {
            assert_eq!(&got(command), want, "{command:?}");
        }
    }

    #[test]
    fn every_ready_in_a_command_is_found() {
        let calls = check("gh pr ready 5 && gh pr ready 6 -R a/b").unwrap();
        assert_eq!(
            calls,
            [
                ReadyCall {
                    pr: "5".into(),
                    repo: None
                },
                ReadyCall {
                    pr: "6".into(),
                    repo: Some("a/b".into())
                },
            ]
        );
    }

    #[test]
    fn cobra_reads_flags_before_the_subcommand() {
        assert_eq!(
            command_words(&["--json", "number", "view", "1"]),
            ["view", "1"]
        );
        assert_eq!(command_words(&["-h", "pr", "merge"]), ["pr", "merge"]);
        assert_eq!(
            command_words(&["-abc", "pr", "--x=1", "merge"]),
            ["pr", "merge"]
        );
        assert_eq!(command_words(&["pr", "--", "merge"]), ["pr"]);
    }

    /// One description fetched: the PR, the folder and the repo.
    type Fetch = (String, Option<PathBuf>, Option<String>);

    /// gh replaced by a fake.
    struct Fake {
        body: Result<String, String>,
        fetched: RefCell<Vec<Fetch>>,
        panics: bool,
    }

    impl Fake {
        fn new(body: Result<String, String>) -> Self {
            Self {
                body,
                fetched: RefCell::new(Vec::new()),
                panics: false,
            }
        }
    }

    impl Host for Fake {
        fn fetch_body(
            &self,
            pr: &str,
            cwd: Option<&Path>,
            repo: Option<&str>,
        ) -> Result<String, String> {
            assert!(!self.panics, "the fake panics");
            self.fetched.borrow_mut().push((
                pr.to_owned(),
                cwd.map(Path::to_path_buf),
                repo.map(str::to_owned),
            ));
            self.body.clone()
        }
    }

    fn event(tool: &str, command: &str) -> Value {
        serde_json::json!({
            "tool_name": tool,
            "tool_input": {"command": command},
            "cwd": "/work",
        })
    }

    #[test]
    fn a_ready_reads_the_description_in_the_events_folder() {
        let fake = Fake::new(Ok(filled()));
        assert_eq!(decide(&event("Bash", "gh pr ready 5"), &fake), (0, None));
        assert_eq!(
            fake.fetched.borrow().as_slice(),
            [("5".to_owned(), Some(PathBuf::from("/work")), None)]
        );
        let fake = Fake::new(Ok(empty_review()));
        let (code, why) = decide(&event("Monitor", "gh pr ready 5 -R a/b"), &fake);
        assert_eq!(code, REFUSE);
        assert!(why.unwrap().contains("## Review"));
        assert_eq!(fake.fetched.borrow()[0].2.as_deref(), Some("a/b"));
    }

    #[test]
    fn every_ready_is_checked() {
        let fake = Fake::new(Ok(filled()));
        let command = "gh pr ready 5 && gh pr ready 6";
        assert_eq!(decide(&event("Bash", command), &fake).0, 0);
        assert_eq!(fake.fetched.borrow().len(), 2);
    }

    #[test]
    fn a_failing_gh_refuses() {
        let fake = Fake::new(Err("HTTP 502".to_owned()));
        let (code, why) = decide(&event("Bash", "gh pr ready 5"), &fake);
        assert_eq!(code, REFUSE);
        assert!(why.unwrap().contains("HTTP 502"));
    }

    #[test]
    fn a_merge_is_refused_without_calling_gh() {
        let fake = Fake::new(Ok(filled()));
        let (code, why) = decide(&event("Bash", "gh pr merge 5"), &fake);
        assert_eq!(code, REFUSE);
        assert!(why.unwrap().starts_with(PREFIX));
        assert!(fake.fetched.borrow().is_empty());
    }

    #[test]
    fn events_it_cannot_read_are_refused() {
        let fake = Fake::new(Ok(filled()));
        for input in [
            &b"[]"[..],
            b"{}",
            b"not json",
            b"\xff",
            br#"{"tool_name": "Bash"}"#,
            br#"{"tool_name": "Bash", "tool_input": {"command": 5}}"#,
            br#"{"tool_name": "Monitor", "tool_input": {}}"#,
        ] {
            assert_eq!(run(input, &fake).0, REFUSE, "{input:?}");
        }
    }

    #[test]
    fn tools_that_run_no_shell_pass() {
        let fake = Fake::new(Ok(filled()));
        for input in [
            &br#"{"tool_name": "Edit", "tool_input": {"command": "gh pr merge 5"}}"#[..],
            br#"{"tool_name": "Monitor", "tool_input": {"ws": "wss://x"}}"#,
        ] {
            assert_eq!(run(input, &fake), (0, None), "{input:?}");
        }
    }

    #[test]
    fn a_panic_refuses() {
        let mut fake = Fake::new(Ok(filled()));
        fake.panics = true;
        let input = event("Bash", "gh pr ready 5").to_string();
        assert_eq!(run(input.as_bytes(), &fake).0, REFUSE);
    }
}
