//! What an Ostinato session may not run, decided for one shell command.
//!
//! Refused: `gh pr ready`, `gh pr merge`, `gh api` writes outside a short
//! allow list, a `git push` to a default branch and anything else that
//! updates a remote branch out of the push rule's sight, a `just` or `make`
//! line naming ready or merge, and anything that would switch the guard off
//! or loosen it: changing the marker or `.claude`, a remote's default
//! branch record, git's push settings, or the variables that steer git.
//! When the command mentions gh with ready or merge, or git with push,
//! anything that could hide what runs is refused rather than guessed at.
//! Whatever cannot be read is refused.

use std::path::{Component, Path, PathBuf};

use crate::git::Repo;
use crate::programs::{self, names_gh_or_git, plain};
use crate::shell::{self, Redirect, Simple, Word};
use crate::{api, protect};

/// Words that open a compound command; the command proper follows.
pub const LEADING_RESERVED: &[&str] = &[
    "!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "time",
];

/// Words that open a line with no command of their own in it.
pub const HEADERS: &[&str] = &["for", "select", "case", "esac", "in", "[", "[[", "test"];

/// Commands that run another command, or a script, given as their
/// arguments or their input. Matched on the name without any version, so
/// python3.12 counts as python. `let` is here because it reads its
/// arguments as arithmetic, which runs any substitution a variable's value
/// holds (`x='a[$(cmd)]'; let x`). The repository's `gh pr ready` hook in
/// crates/repo-tools reads this list too.
pub const WRAPPERS: &[&str] = &[
    "bash",
    "sh",
    "zsh",
    "dash",
    "ksh",
    "mksh",
    "fish",
    "csh",
    "tcsh",
    "yash",
    "busybox",
    "eval",
    "exec",
    "source",
    ".",
    "xargs",
    "env",
    "sudo",
    "doas",
    "su",
    "runuser",
    "command",
    "builtin",
    "nohup",
    "nice",
    "ionice",
    "timeout",
    "gtimeout",
    "stdbuf",
    "unbuffer",
    "watch",
    "script",
    "parallel",
    "setsid",
    "chronic",
    "caffeinate",
    "flock",
    "strace",
    "dtruss",
    "ltrace",
    "python",
    "pypy",
    "perl",
    "ruby",
    "node",
    "nodejs",
    "deno",
    "bun",
    "php",
    "lua",
    "tclsh",
    "osascript",
    "expect",
    "ssh",
    "find",
    "coproc",
    "npx",
    "uvx",
    "pipx",
    "alias",
    "trap",
    "let",
];

/// Branches always treated as a default branch, whatever the remote says.
const ALWAYS_PROTECTED: &[&str] = &["main", "master"];

/// The longest command the guard reads, in bytes.
pub const MAX_COMMAND: usize = 1 << 20;

/// `GIT_` variables that change how git talks, logs or edits, never which
/// repository, config or branch it works on, so a push may carry them.
/// Those among them that name a program (`GIT_SSH_COMMAND`, `GIT_EDITOR`
/// and the like) are refused first, by `programs::variable`, unless set to
/// a value that runs nothing the session chose, such as cat or true.
const SAFE_GIT_VARS: &[&str] = &[
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_SSH_VARIANT",
    "GIT_TERMINAL_PROMPT",
    "GIT_ASKPASS",
    "GIT_CURL_VERBOSE",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_PAGER",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
];

/// The variables that mark or place the session, or name the osti the
/// guard hook runs (`osti guard install` reads `OSTINATO_GUARD_OSTI`),
/// which a command may not set or clear.
const SESSION_VARS: &[&str] = &["OSTINATO_RUN", "CLAUDE_PROJECT_DIR", "OSTINATO_GUARD_OSTI"];

/// The variables that choose which GitHub account gh acts as. `osti guard
/// install` hands a session the agent's token in `GH_TOKEN`; a command that
/// set or cleared one could act as someone else, the owner among them.
const IDENTITY_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// The variables that hold the agent's git identity: `osti guard install`
/// puts git's credential helpers in `GIT_CONFIG_*` slots, and a command
/// that cleared or changed one (`unset GIT_CONFIG_COUNT`) would leave git
/// asking the owner's own login. `GIT_CONFIG_KEY_<n>` and
/// `GIT_CONFIG_VALUE_<n>` match by the prefixes in [`GIT_IDENTITY_SLOTS`].
/// The install also turns git's SSH off in `GIT_SSH_COMMAND`, which takes
/// precedence over `GIT_SSH` and `core.sshCommand`, so the owner's SSH key
/// is never used.
const GIT_IDENTITY_VARS: &[&str] = &[
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_SSH_COMMAND",
];

const GIT_IDENTITY_SLOTS: &[&str] = &["GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"];

/// zsh's precommand modifiers, which run the rest of the line as a
/// command, so it is read as one.
const ZSH_MODIFIERS: &[&str] = &["noglob", "nocorrect", "-"];

/// Commands that set or clear shell variables named as their arguments.
const SETTERS: &[&str] = &["export", "declare", "typeset", "local", "readonly", "unset"];

/// gh's own commands (gh 2.104). Any other first word is an alias or an
/// extension, which can run anything.
const GH_COMMANDS: &[&str] = &[
    "agent-task",
    "alias",
    "api",
    "attestation",
    "auth",
    "browse",
    "cache",
    "codespace",
    "cs",
    "completion",
    "config",
    "copilot",
    "discussion",
    "extension",
    "extensions",
    "ext",
    "gist",
    "gpg-key",
    "help",
    "issue",
    "label",
    "licenses",
    "org",
    "pr",
    "preview",
    "project",
    "release",
    "repo",
    "ruleset",
    "rs",
    "run",
    "search",
    "secret",
    "skill",
    "ssh-key",
    "status",
    "variable",
    "version",
    "workflow",
    "accessibility",
    "actions",
    "environment",
    "exit-codes",
    "formatting",
    "mintty",
    "reference",
    "telemetry",
];

/// git subcommands that run a command given among their arguments.
const GIT_RUNS_ARGS: &[&str] = &[
    "rebase",
    "bisect",
    "submodule",
    "filter-branch",
    "difftool",
    "mergetool",
    "config",
];

/// git subcommands that only read, so they may name `.claude`.
const GIT_READS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "ls-files",
    "check-ignore",
    "blame",
    "grep",
    "rev-parse",
    "cat-file",
    "ls-tree",
];

/// Commands that only print or search their arguments, so an argument that
/// reads like `gh pr merge` is text, not a command.
const TEXT_ONLY: &[&str] = &[
    "echo", "printf", "grep", "egrep", "fgrep", "rg", "osti", "gh", "man", "tldr", "info",
    "apropos", "whatis",
];

/// Commands that find where a program lives.
const LOCATORS: &[&str] = &["which", "whereis", "type", "where"];

/// Wrappers that run a string as shell, so their arguments are read as
/// shell too.
const SHELL_STRINGS: &[&str] = &[
    "bash", "sh", "zsh", "dash", "ksh", "mksh", "fish", "csh", "tcsh", "yash", "busybox", "eval",
    "su", "runuser", "ssh", "watch", "script", "flock", "parallel", "trap", "alias",
];

/// How deep commands run by other commands (`sudo bash -c '...'`) are
/// followed before the guard refuses.
const MAX_INNER: usize = 8;

/// Shells, which read their commands from standard input when given no
/// script and no `-c`.
const SHELLS: &[&str] = &[
    "bash", "sh", "zsh", "dash", "ksh", "mksh", "fish", "csh", "tcsh", "yash",
];

/// Whether a shell with `args` reads its commands from standard input: no
/// `-c`, and `-s`, a `-` or standard input's path, or no script named.
fn reads_standard_input(args: &[Word]) -> bool {
    let short = |w: &Word, c: char| {
        w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(c)
    };
    // Standard input named anywhere, even as `--rcfile /dev/stdin` with
    // `-c`, is read as commands.
    if args.iter().any(|w| is_stdin(&w.text)) {
        return true;
    }
    if args.iter().any(|w| short(w, 'c')) {
        return false;
    }
    if args.iter().any(|w| short(w, 's')) {
        return true;
    }
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.text.as_str() {
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file" => {
                words.next();
            }
            text if text.starts_with(['-', '+']) => {}
            // A script to run.
            _ => return false,
        }
    }
    true
}

/// Whether a path names standard input.
fn is_stdin(text: &str) -> bool {
    text == "-" || text == "/dev/stdin" || text.starts_with("/dev/fd/")
}

/// Whether `text` would run something if a later expansion read it as
/// shell: it holds `$(` or a backtick as plain text, as in `test -v
/// 'a[$(cmd)]'` or `PS4='$(cmd)'`.
fn holds_substitution(text: &str) -> bool {
    text.contains("$(") || text.contains('`')
}

/// The answer for one command: `None` lets it run, `Some` refuses it.
pub type Verdict = Option<String>;

/// Commands that never read one of their words as a variable's name or
/// as shell, so a literal `[`, `((` or `${` among their arguments, or a
/// `$(` held as text there, cannot run.
const NAME_BLIND: &[&str] = &[
    "gh", "git", "echo", "grep", "egrep", "fgrep", "rg", "osti", "jq",
];

/// Builtins that can give a variable an attribute, such as `-i` (its value
/// read as arithmetic on assignment) or `-n` (a reference to a name that
/// may hold a subscript); zsh's `integer` and `float` always do. `export`
/// counts only with an option, since zsh's takes typeset's.
const DECLARERS: &[&str] = &[
    "declare", "typeset", "local", "readonly", "integer", "float",
];

/// A command's words split as the shell runs them: the assignments before
/// it, and the command and its arguments, after any leading reserved word
/// and a leading `rtk` or `rtk proxy`, which runs the rest as it stands.
fn split_command(words: &[Word]) -> (&[Word], &[Word]) {
    let mut words = words;
    while let Some((first, rest)) = words.split_first()
        && LEADING_RESERVED.contains(&first.text.as_str())
    {
        words = rest;
    }
    let at = words
        .iter()
        .position(|w| assignment(&w.text).is_none())
        .unwrap_or(words.len());
    let (assigned, mut rest) = words.split_at(at);
    if let Some((first, after)) = rest.split_first()
        && !first.dynamic
        && first.base() == "rtk"
    {
        // The walk refuses an rtk option; here the words after rtk are
        // kept as they are, so the option reads as an unknown command.
        rest = after_rtk(after).unwrap_or(after);
    }
    (assigned, rest)
}

/// `command` with the literal arguments of the commands in [`NAME_BLIND`]
/// blanked out: words of plain characters and single quotes only, which
/// those commands take as text; and the text the shell never expands, a
/// quoted heredoc's body and a `\$`. What is left is where a raw `((`,
/// `[[`, `$[` or `${` could be read by the shell. A string a shell runs
/// (`bash -c`, `eval`) is read again on its own, so a `\$` that the outer
/// shell turns into `$` is still seen there.
fn outside_literal_text(command: &str, parsed: &shell::Parsed) -> String {
    let mut chars: Vec<char> = command.chars().collect();
    for &(from, to) in &parsed.literal {
        for c in chars.get_mut(from..to).unwrap_or_default() {
            *c = ' ';
        }
    }
    for cmd in &parsed.commands {
        let (_, rest) = split_command(&cmd.words);
        let Some((head, args)) = rest.split_first() else {
            continue;
        };
        if head.dynamic || !NAME_BLIND.contains(&head.base().as_str()) {
            continue;
        }
        for (from, to) in args.iter().filter(|w| !w.active()).filter_map(|w| w.span) {
            for c in chars.get_mut(from..to).unwrap_or_default() {
                *c = ' ';
            }
        }
    }
    chars.into_iter().collect()
}

/// Whether a `[` in `text` could open an array subscript: it starts the
/// word or follows a letter, digit or underscore, as in `a[x]` or `[x]=1`.
/// A `[` after anything else, as in the pattern `*.[ch]`, cannot follow a
/// variable's name.
fn names_subscript(text: &str) -> bool {
    let mut before: Option<char> = None;
    for c in text.chars() {
        if c == '[' && before.is_none_or(|b| b.is_ascii_alphanumeric() || b == '_') {
            return true;
        }
        before = Some(c);
    }
    false
}

/// What in `command` bash or zsh can read as arithmetic, which runs any
/// substitution a variable's value holds (`x='a[$(cmd)]'; (( x ))`). A
/// substitution can be split across variables (`o=$'\x5b\x24'`) that no
/// one word shows, so the common places arithmetic is read are refused
/// instead: `((` (the reader refuses one with a quote inside), `[[`, `$[`
/// and a `${...}` with a subscript, an offset or indirection, outside the
/// literal arguments of the commands in [`NAME_BLIND`]; a `[` that could
/// open an array subscript (`a[x]=1`, `test -v a[x]`, `printf -v a[x]`,
/// or zsh's `$a[x]`); text holding `$(` or a backtick; a variable set with
/// `$'...'` or `$"..."`, whose value the reader cannot see; and the
/// declaring builtins. `let` is refused as a wrapper. Not every place is
/// covered: zsh's `SECONDS=x`, `repeat x` and `shift x`, and bash's
/// `read "$x"` and `printf -v "$x"`, read arithmetic too (docs/guards.md,
/// Known limits). The repository's `gh pr ready` hook in crates/repo-tools
/// refuses the same shapes.
fn arithmetic(command: &str, parsed: &shell::Parsed) -> Option<String> {
    let outside = outside_literal_text(command, parsed);
    if outside.contains("((") {
        return Some("`((`, which runs arithmetic or nested subshells".to_owned());
    }
    if outside.contains("[[") {
        return Some("`[[`, whose tests can read a variable as arithmetic".to_owned());
    }
    if outside.contains("$[") {
        return Some("bash's `$[...]` arithmetic".to_owned());
    }
    if let Some(body) = outside.match_indices("${").find_map(|(at, _)| {
        let body = outside.get(at + 2..)?.split('}').next()?;
        (body.contains(['[', ':']) || body.starts_with('!')).then_some(body)
    }) {
        return Some(format!(
            "`${{{body}}}`, an expansion whose subscript, offset or \
             indirection is read as arithmetic"
        ));
    }
    for cmd in &parsed.commands {
        let (assigned, rest) = split_command(&cmd.words);
        if assigned
            .iter()
            .any(|w| holds_substitution(&value_of(w).text))
        {
            return Some(
                "a variable holding `$(` or a backtick as text, which \
                 arithmetic can run"
                    .to_owned(),
            );
        }
        let name = rest.first().map_or_else(String::new, Word::base);
        let args = rest.get(1..).unwrap_or_default();
        let sets = SETTERS.contains(&name.as_str()) || DECLARERS.contains(&name.as_str());
        if assigned.iter().any(Word::ansi)
            || (sets
                && args
                    .iter()
                    .any(|w| w.ansi() && assignment(&w.text).is_some()))
        {
            return Some(
                "a variable set with `$'...'` or `$\"...\"` quoting, whose value \
                 the guard cannot read and arithmetic can run"
                    .to_owned(),
            );
        }
        let blind = NAME_BLIND.contains(&name.as_str());
        if cmd.words.iter().any(|w| {
            w.text.contains('[')
                && !matches!(w.text.as_str(), "[" | "]")
                && ((w.dynamic && w.active()) || (!blind && names_subscript(&w.text)))
        }) {
            return Some("a `[` in a word, which can be read as an array subscript".to_owned());
        }
        if !blind && args.iter().any(|w| holds_substitution(&w.text)) {
            return Some("text holding `$(` or a backtick, which arithmetic can run".to_owned());
        }
        if DECLARERS.contains(&name.as_str())
            || (name == "export" && args.iter().any(|w| w.text.starts_with(['-', '+'])))
        {
            return Some(format!(
                "{name}, which can make a variable read its value as arithmetic"
            ));
        }
    }
    None
}

/// Decides one Bash command run in `cwd` (the event's working directory,
/// when it gave one). `branches` are default branches named by the marker,
/// protected on top of main, master and each remote's own; `labels` are
/// the ready labels it names, which the session may not add.
pub fn check(
    command: &str,
    cwd: Option<&Path>,
    branches: &[String],
    labels: &[String],
    repo: &dyn Repo,
) -> Verdict {
    if command.len() > MAX_COMMAND {
        return Some(format!(
            "the command is longer than {} KiB, more than the guard reads. \
             Write long text to a file and pass it by name.",
            MAX_COMMAND / 1024
        ));
    }
    let parsed = match shell::parse(command) {
        Ok(parsed) => parsed,
        Err(err) => return Some(format!("could not read the command: {err}.")),
    };
    let mentions = Mentions::of(command, labels);
    if mentions.strict()
        && let Some(what) = parsed.indirect.first()
    {
        return Some(format!(
            "the command mentions {} and uses {what}, so the guard cannot tell \
             what runs. Run it directly, and pass long text by file \
             (--body-file, git commit -F).",
            mentions.topic()
        ));
    }
    if mentions.strict()
        && let Some(what) = arithmetic(command, &parsed)
    {
        return Some(format!(
            "the command mentions {} and uses {what}, which can run a \
             substitution a variable holds, so the guard cannot tell what \
             runs. Put the rest on a line of its own, and pass long text by \
             file (--body-file, git commit -F).",
            mentions.topic()
        ));
    }
    if let Some(found) = parsed
        .commands
        .iter()
        .find(|c| c.nested && locates_gh_or_git(c))
    {
        return Some(format!(
            "the command looks up where gh or git lives inside a substitution \
             ({}), which could copy or rename it out of the guard's sight. \
             Run the lookup on its own.",
            found
                .words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }

    if let Some(reason) = assigns_in_expansion(&outside_literal_text(command, &parsed)) {
        return Some(reason);
    }

    let mut walk = Walk {
        cwd: cwd.map(Path::to_path_buf),
        prev_sep: String::new(),
        head_moved: false,
        mentions,
        repo,
        branches,
        labels,
        raw_lower: command.to_ascii_lowercase(),
        depth: 0,
    };
    for cmd in &parsed.commands {
        if let Some(reason) = walk.command(cmd) {
            return Some(reason);
        }
    }
    None
}

/// Whether a command looks up gh or git, as `which gh` or `command -v git`.
fn locates_gh_or_git(cmd: &Simple) -> bool {
    let Some((head, args)) = cmd.words.split_first() else {
        return false;
    };
    let name = head.base();
    let locator = LOCATORS.contains(&name.as_str())
        || (name == "command" && args.iter().any(|w| w.text == "-v" || w.text == "-V"));
    locator
        && args
            .iter()
            .any(|w| matches!(w.base().as_str(), "gh" | "git"))
}

/// What the raw command mentions, quotes and escapes removed, so `g"h"`
/// and `pu\sh` still count. Drives how strictly it is read.
#[derive(Debug, Clone, Copy)]
struct Mentions {
    gh_ready_or_merge: bool,
    git_push: bool,
}

impl Mentions {
    fn of(command: &str, labels: &[String]) -> Self {
        let plain = plain(command);
        let ready_or_merge = plain.contains("ready")
            || plain.contains("merge")
            || labels
                .iter()
                .any(|label| mentions_label(command, &plain, label));
        Self {
            gh_ready_or_merge: has_word(&plain, "gh") && ready_or_merge,
            git_push: has_word(&plain, "git") && plain.contains("push"),
        }
    }

    fn strict(self) -> bool {
        self.gh_ready_or_merge || self.git_push
    }

    fn topic(self) -> &'static str {
        match (self.gh_ready_or_merge, self.git_push) {
            (true, true) => "gh with ready, merge or the ready label, and git push",
            (true, false) => "gh with ready, merge or the ready label",
            _ => "git push",
        }
    }
}

/// Whether `command` names `label`, as it stands or with quotes and
/// escapes removed from both, in any case as [`crate::label::same`]
/// compares names.
fn mentions_label(command: &str, plain_command: &str, label: &str) -> bool {
    use crate::label::fold;
    let label = label.trim();
    fold(command).contains(&fold(label)) || fold(plain_command).contains(&fold(&plain(label)))
}

/// Whether `name` stands as a word of its own in `text`: not inside a
/// longer name such as `github` or `digit`. A `-` after it still counts,
/// so `git-push` is git.
fn has_word(text: &str, name: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text.get(..at).and_then(|s| s.chars().next_back());
        let after = text.get(at + name.len()..).and_then(|s| s.chars().next());
        !before.is_some_and(|c| is_part(c) || c == '.' || c == '-') && !after.is_some_and(is_part)
    })
}

/// Whether `text` reads like a command line that marks ready, merges or
/// pushes: gh followed later by ready or merge, or git followed later by
/// push, each standing as a word of its own.
fn reads_like_rule(text: &str) -> bool {
    tokens_read_like_rule(&text.to_ascii_lowercase()) || tokens_read_like_rule(&plain(text))
}

fn tokens_read_like_rule(lower: &str) -> bool {
    let tokens: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || ";|&(){}\"'`$<>,=".contains(c))
        .filter(|t| !t.is_empty())
        .collect();
    tokens.iter().enumerate().any(|(at, token)| {
        let base = token.rsplit('/').next().unwrap_or(token);
        let later = tokens.get(at + 1..).unwrap_or_default();
        match base {
            "gh" => later
                .iter()
                .any(|t| t.contains("ready") || t.contains("merge")),
            "git" => later.iter().any(|t| t.contains("push")),
            _ => base.starts_with("git-push"),
        }
    })
}

/// The walk over a command's simple commands, in order, keeping track of
/// the folder the next one runs in.
struct Walk<'a> {
    cwd: Option<PathBuf>,
    prev_sep: String,
    /// Whether an earlier command could have changed the checked out
    /// branch, so reading it now would not say what a later push pushes.
    head_moved: bool,
    mentions: Mentions,
    repo: &'a dyn Repo,
    branches: &'a [String],
    labels: &'a [String],
    raw_lower: String,
    /// How many commands run by other commands the walk is inside.
    depth: usize,
}

impl Walk<'_> {
    fn command(&mut self, cmd: &Simple) -> Verdict {
        // A command in a pipeline, a background job or a subshell runs in
        // a subshell, so a `cd` there does not carry.
        let piped = cmd.nested
            || matches!(cmd.sep.as_str(), "|" | "|&" | "&")
            || matches!(self.prev_sep.as_str(), "|" | "|&");
        if !cmd.nested {
            self.prev_sep.clone_from(&cmd.sep);
        }
        if let Some(reason) = protect::redirects(&cmd.redirects, &self.raw_lower) {
            return Some(reason);
        }

        let mut words = cmd.words.as_slice();
        let mut git_env: Option<&str> = None;
        let mut assigned: Vec<&Word> = Vec::new();
        while let Some((first, rest)) = words.split_first() {
            if LEADING_RESERVED.contains(&first.text.as_str()) {
                words = rest;
            } else if let Some(name) = assignment(&first.text) {
                if let Some(reason) = guarded_var(name) {
                    return Some(reason);
                }
                if let Some(reason) = programs::variable(name, Some(&value_of(first))) {
                    return Some(reason);
                }
                if risky_git_var(name) {
                    git_env = Some(name);
                }
                assigned.push(first);
                words = rest;
            } else if !first.dynamic && first.base() == "rtk" {
                words = match after_rtk(rest) {
                    Ok(rest) => rest,
                    Err(reason) => return Some(reason),
                };
            } else {
                break;
            }
        }
        let Some((head, args)) = words.split_first() else {
            return self.assignments_alone(cmd, &assigned, git_env);
        };
        let strict = self.mentions.strict();
        if let Some(reason) = self.unreadable_head(head, args) {
            return Some(reason);
        }
        if head.text == "function" {
            return self.function(args, cmd);
        }
        // `NAME() { BODY; }`: the reader takes `()` as an empty subshell,
        // so the body's first command follows `{` among this one's words.
        // A command given a lone `{` as its first argument has the rest
        // checked the same way, and then goes on to every rule below
        // itself, since it may be no function definition at all.
        if args.first().is_some_and(|w| !w.dynamic && w.text == "{")
            && let Some(reason) = self.function(words, cmd)
        {
            return Some(reason);
        }
        let name = head.base();
        if ZSH_MODIFIERS.contains(&name.as_str()) {
            return self.inner(cmd, args.to_vec());
        }
        if let Some(reason) = self.hidden_text(&name, args, &assigned, cmd) {
            return Some(reason);
        }
        if HEADERS.contains(&head.text.as_str()) {
            return loop_var(head, args);
        }
        if let Some(reason) = repoints_hook(&name, args, &self.raw_lower) {
            return Some(reason);
        }
        if let Some(reason) = self.ungated(&name, args, &assigned, &cmd.redirects) {
            return Some(reason);
        }
        if let Some(reason) = self.runs_inside(&name, args, &assigned, cmd) {
            return Some(reason);
        }
        // gh, git, env or the Keychain program among the arguments of a
        // command that is not a wrapper the guard knows, such as a name an
        // alias or a runner gives (`xcrun security ...`, `arch -arm64 env
        // -u ...`): what follows is read as a command of its own.
        if !is_wrapper(&name)
            && !is_gh_or_git(head)
            && !TEXT_ONLY.contains(&name.as_str())
            && let Some(at) = first_run(args, false, RUNNERS.contains(&name.as_str()))
            && let Some(reason) = self.inner(cmd, args.get(at..).unwrap_or_default().to_vec())
        {
            return Some(reason);
        }
        if is_wrapper(&name) {
            if strict {
                return Some(format!(
                    "the command runs something through {} and mentions {}, so \
                     the guard cannot tell what runs. Run it directly.",
                    head.text,
                    self.mentions.topic()
                ));
            }
            return self.wrapped(&name, args, cmd);
        }
        let verdict = self.dispatch(&name, args, piped, git_env.is_some());
        if moves_head(&name, args) {
            self.head_moved = true;
        }
        verdict
    }

    /// A command whose name is built from a variable, a substitution or a
    /// pattern, or one given gh or git as an argument on a line that
    /// mentions the rules: the guard cannot tell what runs.
    fn unreadable_head(&self, head: &Word, args: &[Word]) -> Verdict {
        if self.mentions.strict() && args.iter().any(is_gh_or_git) {
            return Some(format!(
                "gh or git is an argument of {} in a command that mentions {}, \
                 so the guard cannot tell whether it runs. Run it directly.",
                shown(head),
                self.mentions.topic()
            ));
        }
        if head.dynamic {
            return Some(format!(
                "the command name {} is built from a variable, a substitution \
                 or a pattern, so the guard cannot tell what runs.",
                shown(head)
            ));
        }
        None
    }

    /// `function NAME { BODY; }` or `NAME() { BODY; }`, given the words
    /// from NAME on: the body's first command shares this one's words, so
    /// it is checked as a command of its own.
    fn function(&mut self, args: &[Word], cmd: &Simple) -> Verdict {
        if self.mentions.strict() {
            return Some(format!(
                "the command defines a shell function and mentions {}, so \
                 the guard cannot tell what runs.",
                self.mentions.topic()
            ));
        }
        // `function NAME { BODY; }`: the body's first command shares
        // this one's words, so it is checked as a command of its own.
        let body: Vec<Word> = args
            .iter()
            .skip(1)
            .skip_while(|w| w.text == "{")
            .cloned()
            .collect();
        self.inner(cmd, body)
    }

    /// Variables set with no command: one steering git refuses, and a
    /// value that names gh or git, or holds `$(` as text, is read as shell,
    /// since a later expansion may run it (`PS4='$(cmd)'`).
    fn assignments_alone(
        &mut self,
        cmd: &Simple,
        assigned: &[&Word],
        git_env: Option<&str>,
    ) -> Verdict {
        if let Some(name) = git_env {
            return Some(format!(
                "{name} set on its own steers every later git command on \
                 this line, so the guard cannot tell which repository a \
                 push updates."
            ));
        }
        if let Some(word) = assigned.iter().find(|w| reads_like_rule(&w.text)) {
            return Some(runs_text_reason("a variable", &word.text));
        }
        // A value that names gh or git, or holds `$(` as text, may run
        // when a later expansion reads it (`PS4='$(cmd)'`), so it is
        // read as shell.
        for word in assigned {
            let value = value_of(word);
            if (names_gh_or_git(&value.text) || holds_substitution(&value.text))
                && let Some(reason) = self.read_text(cmd, &value.text, "a variable")
            {
                return Some(reason);
            }
        }
        None
    }

    /// Checks `words` as a command of their own, run in a subshell so a `cd`
    /// in them does not carry.
    fn inner(&mut self, outer: &Simple, words: Vec<Word>) -> Verdict {
        if words.is_empty() {
            return None;
        }
        if self.depth >= MAX_INNER {
            return Some(format!(
                "commands run by other commands nest more than {MAX_INNER} deep, \
                 more than the guard reads."
            ));
        }
        let cmd = Simple {
            words,
            redirects: Vec::new(),
            nested: true,
            sep: outer.sep.clone(),
        };
        self.depth += 1;
        let verdict = self.command(&cmd);
        self.depth -= 1;
        verdict
    }

    /// A command that runs another: as its arguments (`timeout 60 git
    /// ...`, `sudo bash -c ...`), from the first gh, git or wrapper among
    /// them, with any assignments just before it; or, for a shell, as a
    /// string (`bash -c '...'`, `trap '...' EXIT`), read as shell. A shell
    /// reading its commands from standard input, and xargs or parallel
    /// running gh or git, are refused, since the guard cannot see what
    /// arrives there. Code for python, awk and the like is not read as
    /// shell; only the text rule covers it.
    fn wrapped(&mut self, name: &str, args: &[Word], outer: &Simple) -> Verdict {
        let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        if bare == "env"
            && args.iter().any(|w| {
                w.text.starts_with("--split-string")
                    || (w.text.starts_with('-')
                        && !w.text.starts_with("--")
                        && w.text.contains('S'))
            })
        {
            return Some(
                "env -S splits a string into a command line the guard cannot \
                 follow. Write the command out after env."
                    .to_owned(),
            );
        }
        if bare == "env"
            && let Some(reason) = env_clears(args)
        {
            return Some(reason);
        }
        if bare == "exec" && exec_clears(args) {
            return Some(
                "exec -c runs the command with the environment cleared, which \
                 drops the agent's GitHub token, so gh would act as the owner. \
                 Run the command without -c."
                    .to_owned(),
            );
        }
        if SHELLS.contains(&bare) && reads_standard_input(args) {
            return Some(format!(
                "{name} with no script and no -c reads its commands from \
                 standard input, which the guard cannot see. Run the commands \
                 directly."
            ));
        }
        if matches!(bare, "source" | ".") && args.first().is_none_or(|w| is_stdin(&w.text)) {
            return Some(format!(
                "{name} reading standard input or a process substitution runs \
                 commands the guard cannot see. Run them directly."
            ));
        }
        // `command git ...` and `builtin hash -p ...` run the rest as a
        // command, whatever it is.
        if matches!(bare, "command" | "builtin") {
            let rest: Vec<Word> = args
                .iter()
                .skip_while(|w| w.text.starts_with('-'))
                .cloned()
                .collect();
            if let Some(reason) = self.inner(outer, rest) {
                return Some(reason);
            }
        }
        if let Some(reason) = feeds_env_or_keychain(bare, name, args) {
            return Some(reason);
        }
        if let Some(at) = first_run(args, true, true) {
            if let Some(reason) = builds_from_input(bare, name, args, at) {
                return Some(reason);
            }
            let mut start = at;
            while start > 0
                && args
                    .get(start - 1)
                    .is_some_and(|w| assignment(&w.text).is_some())
            {
                start -= 1;
            }
            let words = args.get(start..).unwrap_or_default().to_vec();
            if let Some(reason) = self.inner(outer, words) {
                return Some(reason);
            }
        }
        if !SHELL_STRINGS.contains(&bare) {
            return None;
        }
        for word in args.iter().filter(|w| !w.text.starts_with('-')) {
            if word.dynamic {
                return Some(format!(
                    "{name} runs a string built from a variable or a \
                     substitution, so the guard cannot tell what runs. Write \
                     the command out, or run it directly."
                ));
            }
            // alias NAME=VALUE runs VALUE.
            let text = if bare == "alias" {
                word.text
                    .split_once('=')
                    .map_or(word.text.as_str(), |(_, v)| v)
            } else {
                word.text.as_str()
            };
            if let Some(reason) = self.read_shell(outer, text, name) {
                return Some(reason);
            }
        }
        None
    }

    /// Text among a command's words that would run if a later expansion
    /// read it, as `$(` or a backtick held in quotes: `test -v
    /// 'a[$(cmd)]'`, `printf -v 'a[$(cmd)]'` and a variable set to
    /// `'$(cmd)'`. Each is read as shell, leniently, and its commands
    /// checked.
    fn hidden_text(
        &mut self,
        name: &str,
        args: &[Word],
        assigned: &[&Word],
        outer: &Simple,
    ) -> Verdict {
        let mut texts: Vec<String> = runnable_words(name, args)
            .into_iter()
            .map(|w| w.text.clone())
            .collect();
        if name == "printf" {
            texts.extend(args.windows(2).filter_map(|pair| match pair {
                [flag, value] if flag.text == "-v" => Some(value.text.clone()),
                _ => None,
            }));
        }
        texts.extend(assigned.iter().map(|w| value_of(w).text));
        for text in texts.iter().filter(|t| holds_substitution(t)) {
            if let Some(reason) = self.read_text(outer, text, name) {
                return Some(reason);
            }
        }
        None
    }

    /// Reads `text`, which may or may not be shell, and checks the commands
    /// in it when it is. Unlike [`Self::read_shell`], text the reader
    /// cannot follow passes, since a shell could not run it either.
    fn read_text(&mut self, outer: &Simple, text: &str, what: &str) -> Verdict {
        if shell::parse(text).is_err() {
            return None;
        }
        self.read_shell(outer, text, what)
    }

    /// Reads `text` as shell that `what` runs and checks each command in
    /// it. Text the reader cannot follow is refused.
    fn read_shell(&mut self, outer: &Simple, text: &str, what: &str) -> Verdict {
        let parsed = match shell::parse(text) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Some(format!(
                    "could not read the command {what} runs ({err}), so the \
                     guard cannot tell what it does."
                ));
            }
        };
        // A string a shell runs reads its own expansions, quotes and all.
        if let Some(reason) = assigns_in_expansion(&outside_literal_text(text, &parsed)) {
            return Some(reason);
        }
        for found in parsed.commands {
            if let Some(reason) = protect::redirects(&found.redirects, &self.raw_lower) {
                return Some(reason);
            }
            if let Some(reason) = self.inner(outer, found.words) {
                return Some(reason);
            }
        }
        None
    }

    /// Commands a command runs out of its own words rather than as a
    /// wrapper: a variable set for it whose value names gh or git
    /// (`FOO='git ...'`), and for a git subcommand that runs its arguments
    /// (`bisect run`, `submodule foreach`), the first gh, git or wrapper
    /// among them, every word that names gh or git, and the words joined
    /// as one line, read as shell. git's `-c` settings are checked against
    /// the allow list in `git` instead.
    fn runs_inside(
        &mut self,
        name: &str,
        args: &[Word],
        assigned: &[&Word],
        outer: &Simple,
    ) -> Verdict {
        for word in assigned {
            if let Some((var, value)) = word.text.split_once('=')
                && names_gh_or_git(value)
                && let Some(reason) = self.read_shell(outer, value, var)
            {
                return Some(reason);
            }
        }
        if name != "git" {
            return None;
        }
        let mut words = args.iter();
        while let Some(word) = words.next() {
            match word.text.as_str() {
                // Settings are checked against the allow list in `git`.
                "-C" | "-c" | "--config-env" | "--git-dir" | "--work-tree" | "--namespace"
                | "--attr-source" => {
                    words.next();
                }
                text if text.starts_with('-') => {}
                sub => {
                    if !GIT_RUNS_ARGS.contains(&sub) || sub == "config" {
                        return None;
                    }
                    let rest: Vec<Word> = words.cloned().collect();
                    if let Some(at) = rest
                        .iter()
                        .position(|w| is_gh_or_git(w) || is_wrapper(&w.base()))
                        && let Some(reason) =
                            self.inner(outer, rest.get(at..).unwrap_or_default().to_vec())
                    {
                        return Some(reason);
                    }
                    for word in &rest {
                        let text = if word.text.starts_with("--") {
                            word.text.split_once('=').map_or("", |(_, v)| v)
                        } else {
                            word.text.as_str()
                        };
                        if names_gh_or_git(text)
                            && let Some(reason) =
                                self.read_shell(outer, text, &format!("git {sub}"))
                        {
                            return Some(reason);
                        }
                    }
                    // git runs the first word as shell with the rest as its
                    // arguments, so `run 'g\it' send-pack ...` runs git: the
                    // words are read once more, joined as one line.
                    let joined = rest
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    return self.read_text(outer, &joined, &format!("git {sub}"));
                }
            }
        }
        None
    }

    /// The rules that hold for every command, whatever the line mentions.
    fn ungated(
        &self,
        name: &str,
        args: &[Word],
        assigned: &[&Word],
        redirects: &[Redirect],
    ) -> Verdict {
        if let Some(word) = runnable_words(name, args)
            .into_iter()
            .chain(assigned.iter().copied())
            .find(|w| reads_like_rule(&w.text))
        {
            return Some(runs_text_reason(name, &word.text));
        }
        if name != "gh" && !TEXT_ONLY.contains(&name) && gh_words(args) {
            return Some(format!(
                "{name} is given pr ready or pr merge, which reads like gh under \
                 another name. An Ostinato session never marks ready or merges."
            ));
        }
        // git has its own rules; the text only commands change no files.
        if name != "git"
            && !TEXT_ONLY.contains(&name)
            && let Some(reason) = protect::command(name, args, &self.raw_lower)
        {
            return Some(reason);
        }
        if let Some(reason) = protect::copies_gh_or_git(name, args) {
            return Some(reason);
        }
        if !TEXT_ONLY.contains(&name)
            && !LOCATORS.contains(&name)
            && name != "gh"
            && name != "git"
            && let Some(reason) = protect::reads_gh_or_git(name, args, redirects, is_wrapper(name))
        {
            return Some(reason);
        }
        if let Some(reason) = programs::builtin(name, args, is_wrapper) {
            return Some(reason);
        }
        if let Some(reason) = sets_by_name(name, args) {
            return Some(reason);
        }
        if SETTERS.contains(&name) {
            return sets_variables(name, args, &self.raw_lower);
        }
        None
    }

    fn dispatch(&mut self, name: &str, args: &[Word], piped: bool, git_env: bool) -> Verdict {
        match name {
            "cd" | "pushd" | "popd" => {
                if !piped {
                    self.change_dir(name, args);
                }
                None
            }
            "gh" => self.gh(args),
            "git" => self.git(args, git_env),
            // `git-push`, `git-upload-pack` and the like are git's own
            // subcommands under their dashed names.
            _ if name.starts_with("git-") => {
                let mut sub = Word::default();
                name.trim_start_matches("git-").clone_into(&mut sub.text);
                let words: Vec<Word> = std::iter::once(sub).chain(args.iter().cloned()).collect();
                self.git(&words, git_env)
            }
            "just" | "make" => recipe(name, args),
            "security" => Some(
                "security reads the macOS Keychain, which holds the owner's own \
                 GitHub login, so an Ostinato session leaves it alone. osti \
                 itself pushes and posts to GitHub as the agent, so the \
                 session never needs a token or security."
                    .to_owned(),
            ),
            _ => None,
        }
    }

    fn change_dir(&mut self, name: &str, args: &[Word]) {
        let args: Vec<&Word> = args.iter().filter(|w| w.text != "--").collect();
        self.cwd = match (name, args.as_slice()) {
            ("cd", []) => crate::home_folder(),
            ("cd", [target]) if !target.dynamic && target.text != "-" => {
                resolve_cd(self.cwd.as_deref(), &target.text)
            }
            _ => None,
        };
    }

    fn gh(&self, args: &[Word]) -> Verdict {
        let mut positional: Vec<&Word> = Vec::new();
        let mut words = args.iter();
        let mut only_positional = false;
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            // gh api has no subcommand; its flags are read by the api rules.
            let in_api =
                positional.len() == 1 && positional.first().is_some_and(|w| w.text == "api");
            if only_positional || !text.starts_with('-') || text == "-" {
                positional.push(word);
            } else if text == "--" {
                only_positional = true;
            } else if text == "-R" || text == "--repo" {
                // Its value is not a subcommand.
                words.next();
            } else if positional.len() < 2
                && !in_api
                && !text.starts_with("--repo=")
                && !text.starts_with("-R")
                && self.mentions.strict()
            {
                return Some(format!(
                    "gh has the flag {text} before its subcommand, in a command \
                     that mentions {}, so the guard cannot tell which \
                     subcommand runs. Put flags after the subcommand.",
                    self.mentions.topic()
                ));
            }
        }
        let (group, rest) = positional.split_first()?;
        let sub = rest.first();
        if group.dynamic || sub.is_some_and(|s| s.dynamic) {
            return Some(
                "a gh subcommand is built from a variable, a substitution or a \
                 pattern, so the guard cannot tell what it runs."
                    .to_owned(),
            );
        }
        let group = group.text.to_ascii_lowercase();
        let sub = sub.map(|s| s.text.to_ascii_lowercase());
        if !GH_COMMANDS.contains(&group.as_str()) {
            return Some(format!(
                "gh {group} is not one of gh's own commands, so it is an alias \
                 or an extension, which can run anything out of the guard's \
                 sight. Spell the gh command out."
            ));
        }
        if let Some(reason) = crate::label::gh(&group, sub.as_deref(), args, self.labels) {
            return Some(reason);
        }
        let mentions_ready_or_merge = || {
            args.iter().any(|w| {
                let lower = w.text.to_ascii_lowercase();
                lower.contains("ready") || lower.contains("merge")
            })
        };
        match (group.as_str(), sub.as_deref()) {
            ("pr", Some("ready")) => Some(
                "an Ostinato session leaves its pull request as a draft: \
                 marking it ready is the owner's."
                    .to_owned(),
            ),
            ("pr", Some("merge")) => {
                Some("an Ostinato session never merges: every merge is the owner's.".to_owned())
            }
            ("api", _) => api::check(args),
            ("auth", Some(sub)) if sub != "status" || shows_token(args) => Some(format!(
                "gh auth {sub} would show or change which GitHub account gh \
                 acts as, and this Ostinato session acts as the agent account \
                 it was given. gh auth status without --show-token is fine."
            )),
            ("alias", Some("set" | "import")) => Some(
                "an Ostinato session sets no gh aliases: an alias can run \
                 anything, out of the guard's sight."
                    .to_owned(),
            ),
            ("extension" | "extensions" | "ext", Some(sub))
                if !matches!(sub, "list" | "ls" | "search" | "browse") =>
            {
                Some(format!(
                    "gh extension {sub} is refused in an Ostinato session: an \
                     extension can run anything, out of the guard's sight."
                ))
            }
            ("pr" | "config", _) => gh_more(&group, sub.as_deref(), args),
            ("repo", Some("sync")) => Some(
                "gh repo sync can move a remote branch, a default branch among \
                 them, so an Ostinato session leaves it to the owner."
                    .to_owned(),
            ),
            ("repo", Some("edit"))
                if args.iter().any(|w| w.text.starts_with("--default-branch")) =>
            {
                Some("changing the default branch is the owner's.".to_owned())
            }
            ("workflow", Some("run")) if mentions_ready_or_merge() => Some(
                "this workflow is named for ready or merge, and an Ostinato \
                 session leaves those to the owner."
                    .to_owned(),
            ),
            _ => None,
        }
    }

    fn git(&self, args: &[Word], mut git_env: bool) -> Verdict {
        let mut dir = self.cwd.clone();
        let mut config: Vec<String> = Vec::new();
        let mut words = args;
        while let Some((word, rest)) = words.split_first() {
            let text = word.text.as_str();
            words = rest;
            match text {
                "-C" => {
                    let (value, rest) = words.split_first()?;
                    words = rest;
                    dir = if value.dynamic {
                        None
                    } else {
                        resolve(dir.as_deref(), &value.text)
                    };
                }
                "-c" | "--config-env" => {
                    let (value, rest) = words.split_first()?;
                    words = rest;
                    match setting(text, value, &value.text) {
                        Ok(setting) => config.push(setting),
                        Err(reason) => return Some(reason),
                    }
                }
                _ if text.starts_with("--config-env=") => {
                    match setting(
                        "--config-env",
                        word,
                        text.trim_start_matches("--config-env="),
                    ) {
                        Ok(setting) => config.push(setting),
                        Err(reason) => return Some(reason),
                    }
                }
                _ if text.starts_with("--exec-path=") => {
                    return Some(
                        "git --exec-path= runs git's subcommands from another \
                         folder, out of the guard's sight. Run git without it."
                            .to_owned(),
                    );
                }
                "--git-dir" | "--work-tree" | "--namespace" => {
                    words = words.get(1..).unwrap_or_default();
                    git_env = true;
                }
                "--attr-source" => {
                    words = words.get(1..).unwrap_or_default();
                }
                _ if text.starts_with("--git-dir=")
                    || text.starts_with("--work-tree=")
                    || text.starts_with("--namespace=") =>
                {
                    git_env = true;
                }
                _ if text.starts_with('-') => {
                    let known = GIT_GLOBAL_FLAGS.contains(&text)
                        || GIT_GLOBAL_VALUE_PREFIXES
                            .iter()
                            .any(|p| text.starts_with(p));
                    if !known && self.mentions.strict() {
                        return Some(format!(
                            "git {text} is not an option the guard knows, in a \
                             command that mentions push, so it cannot tell which \
                             subcommand runs."
                        ));
                    }
                }
                _ => {
                    if word.dynamic {
                        return Some(
                            "a git subcommand is built from a variable, a \
                             substitution or a pattern, so the guard cannot tell \
                             what it runs."
                                .to_owned(),
                        );
                    }
                    if config.iter().any(|key| key.starts_with("alias.")) {
                        return Some(
                            "an Ostinato session sets no git aliases: an alias \
                             can run anything, out of the guard's sight."
                                .to_owned(),
                        );
                    }
                    if let Some(reason) = programs::git(text, words) {
                        return Some(reason);
                    }
                    return self.git_sub(text, words, dir, git_env, &config);
                }
            }
        }
        None
    }

    /// One git subcommand, `sub`, with `args` (the words after it).
    fn git_sub(
        &self,
        sub: &str,
        args: &[Word],
        dir: Option<PathBuf>,
        git_env: bool,
        config: &[String],
    ) -> Verdict {
        // git clean is read by its own rule, which allows -e .claude.
        if !GIT_READS.contains(&sub)
            && sub != "clean"
            && let Some(word) = args.iter().find(|w| protect::names_marker(&w.text))
        {
            return Some(format!(
                "git {sub} {} would change .claude or the Ostinato marker, which \
                 keep this session guarded. Leave them to the loop.",
                word.text
            ));
        }
        // git's credential helpers run directly, `git credential-osxkeychain
        // get` or `git-credential-store get`, print a stored login, the
        // owner's among them. macOS finds a program whatever its case.
        if sub.to_ascii_lowercase().starts_with("credential-") {
            return Some(format!(
                "git {sub} runs one of git's credential helpers directly, which \
                 would print a stored login, the owner's among them. git \
                 credential fill asks only this session's own helpers."
            ));
        }
        match sub {
            "push" if !config.is_empty() => Some(format!(
                "git -c {} on a push can change where it goes, so the guard \
                 cannot tell which branch it updates. Push without -c.",
                config.join(" -c ")
            )),
            "push" => self.push(dir, args, git_env),
            "send-pack" | "http-push" | "receive-pack" => Some(send_pack(&format!("git {sub}"))),
            "config" => config_write(args),
            "remote" => remote(args),
            "symbolic-ref" | "update-ref"
                if args
                    .iter()
                    .any(|w| w.text.to_ascii_lowercase().contains("refs/remotes/")) =>
            {
                Some(default_record(&format!("git {sub}")))
            }
            "branch" => branch(args),
            "clean" => clean(args),
            "stash" => stash(args),
            _ => None,
        }
    }

    /// A `git push` with `args` (the words after push), run in `dir`.
    fn push(&self, dir: Option<PathBuf>, args: &[Word], git_env: bool) -> Verdict {
        if git_env {
            return Some(
                "this git push names its repository with --git-dir, --work-tree, \
                 --namespace or a GIT_ variable that steers git, so the guard \
                 cannot tell which branch it updates."
                    .to_owned(),
            );
        }
        if args.iter().any(|w| w.dynamic) {
            return Some(
                "this git push has a word built from a variable, a substitution \
                 or a pattern, so the guard cannot tell which branch it updates."
                    .to_owned(),
            );
        }
        let spec = match PushArgs::read(args) {
            Ok(spec) => spec,
            Err(reason) => return Some(reason),
        };
        let Some(dir) = dir else {
            return Some(
                "could not tell which folder this git push runs in, so not which \
                 branch it updates. Run it from the worktree, or with git -C and \
                 a plain path."
                    .to_owned(),
            );
        };
        let protected = match self.protected(&dir, &spec) {
            Ok(protected) => protected,
            Err(reason) => return Some(reason),
        };
        let protects = |branch: &str| protected.iter().any(|p| p.eq_ignore_ascii_case(branch));
        let refuse = |branch: &str| {
            Some(format!(
                "an Ostinato session never pushes to {branch}, a default branch. \
                 Push the feature branch and open a draft pull request."
            ))
        };
        let current = || match self.repo.current_branch(&dir) {
            Ok(Some(branch)) => Ok(branch),
            Ok(None) => Err(Some(
                "HEAD is detached, so the guard cannot tell which branch this \
                 git push updates."
                    .to_owned(),
            )),
            Err(err) => Err(Some(format!(
                "could not read the current branch ({err}), so this git push is \
                 refused."
            ))),
        };

        let moved = || {
            Some(
                "an earlier command on this line can change the checked out \
                 branch, so the guard cannot tell which branch this git push \
                 updates. Push the branch by name, or push in its own command."
                    .to_owned(),
            )
        };
        if spec.refspecs.is_empty() {
            if self.head_moved {
                return moved();
            }
            let branch = match current() {
                Ok(branch) => branch,
                Err(reason) => return reason,
            };
            if protects(&branch) {
                return refuse(&branch);
            }
            if let Some(target) = self.repo.push_branch(&dir)
                && protects(&target)
            {
                return refuse(&target);
            }
            return None;
        }
        for refspec in &spec.refspecs {
            let target = match destination(refspec) {
                Ok(Target::Branch(name)) => name,
                Ok(Target::Current) if self.head_moved => return moved(),
                Ok(Target::Current) => match current() {
                    Ok(branch) => branch,
                    Err(reason) => return reason,
                },
                Err(reason) => return Some(reason),
            };
            if protects(&target) {
                return refuse(&target);
            }
        }
        None
    }

    /// The default branches a push in `dir` must not update: main, master,
    /// those the marker names and each remote's own. A refusal instead when
    /// they cannot be read, or when git's settings in `dir` send the push
    /// somewhere its refspecs do not say.
    fn protected(&self, dir: &Path, spec: &PushArgs) -> Result<Vec<String>, String> {
        let mut protected: Vec<String> = ALWAYS_PROTECTED.iter().map(|b| (*b).to_owned()).collect();
        protected.extend(self.branches.iter().cloned());
        let found = self.repo.default_branches(dir).map_err(|err| {
            format!(
                "could not read the repository's default branch ({err}), so \
                 this git push is refused."
            )
        })?;
        protected.extend(found);
        match self.push_settings(dir, spec) {
            Some(reason) => Err(reason),
            None => Ok(protected),
        }
    }

    /// git settings in `dir` that send a push somewhere other than its
    /// refspecs say: `remote.<name>.push` maps a refspec with no `:dst`
    /// (or no refspec at all) through itself, `remote.<name>.mirror`
    /// pushes every ref, and `push.default=matching` pushes every branch
    /// the remote also has.
    fn push_settings(&self, dir: &Path, spec: &PushArgs) -> Verdict {
        let settings = match self.repo.push_config(dir) {
            Ok(settings) => settings,
            Err(err) => {
                return Some(format!(
                    "could not read the repository's push settings ({err}), so \
                     this git push is refused."
                ));
            }
        };
        let maps = spec.refspecs.is_empty() || spec.refspecs.iter().any(|r| !r.contains(':'));
        for (key, value) in settings {
            let value = value.to_ascii_lowercase();
            let remote_key = key
                .strip_prefix("remote.")
                .and_then(|rest| rest.rsplit_once('.'))
                .map(|(_, last)| last);
            if remote_key == Some("push") && maps {
                return Some(format!(
                    "{key} is set in this repository, so git maps this push \
                     through it and the guard cannot tell which branch it \
                     updates. Name the destination, as feature:feature."
                ));
            }
            if remote_key == Some("mirror") && matches!(value.as_str(), "true" | "yes" | "on" | "1")
            {
                return Some(format!(
                    "{key} is set in this repository, so a push there mirrors \
                     every branch, a default branch among them."
                ));
            }
            if key == "push.default" && value == "matching" && spec.refspecs.is_empty() {
                return Some(
                    "push.default is matching in this repository, so a push with \
                     no branch named pushes every branch, a default branch \
                     among them. Name the branch."
                        .to_owned(),
                );
            }
        }
        None
    }
}

/// A command that could point the guard hook at another osti, or rewrite
/// it: `osti guard install` by any path or name ending in osti, with a
/// word built from a variable where a subcommand goes, or through `cargo
/// run`; any other program given a computed subcommand then `install`, or
/// `guard` then a computed word, since it could be osti under another name
/// (`cp osti /tmp/x; /tmp/x $'guard' install`); xargs or parallel that
/// could build such a command from its input; and a wrapper that sets a
/// session variable for the command it runs (`env OSTINATO_GUARD_OSTI=...
/// osti ...`). The hook is the guard; a session that rewrote it would
/// choose its own. `osti answer` is refused on the same routes, since it
/// gives a parked issue back to the queue. Wrappers (`timeout 60 osti
/// guard install`) are read through by the walk, so the command they run
/// comes here too.
fn repoints_hook(name: &str, args: &[Word], raw_lower: &str) -> Verdict {
    if let Some(reason) = answers_parked(name, args, raw_lower) {
        return Some(reason);
    }
    if is_wrapper(name)
        && let Some(var) = args
            .iter()
            .filter_map(|w| assignment(&w.text))
            .find(|var| SESSION_VARS.contains(var))
    {
        return Some(session_var(var));
    }
    // A wrapper runs one of its arguments as a command, and the walk reads
    // through it only to gh, git or another wrapper, so each word that
    // could be that command is checked here (`env osti guard install`,
    // `timeout 60 cargo run -- guard install`).
    if is_wrapper(name) {
        for (at, word) in args.iter().enumerate() {
            let base = word.base();
            if word.text.starts_with('-') || assignment(&word.text).is_some() || is_wrapper(&base) {
                continue;
            }
            let after = args.get(at + 1..).unwrap_or_default();
            // A command word built from a variable could be osti.
            if word.dynamic && runs_guard_install(after) {
                return Some(repoint_reason("a computed command running guard install"));
            }
            if word.dynamic && runs_guard_launch(after) {
                return Some(launch_reason("a computed command running guard"));
            }
            if let Some(reason) = repoints_hook(&base, after, raw_lower) {
                return Some(reason);
            }
        }
    }
    if matches!(name, "xargs" | "parallel")
        && has_word(raw_lower, "guard")
        && LAUNCH.iter().any(|word| has_word(raw_lower, word))
    {
        return Some(launch_reason(&format!(
            "{name} builds a command from its input, which the guard cannot \
             see, and this line names guard and probe or sandbox-settings, so \
             it could run osti guard probe or sandbox-settings, which"
        )));
    }
    if matches!(name, "xargs" | "parallel") && feeds_osti(args, raw_lower) {
        return Some(format!(
            "{name} builds a command from its input, which the guard cannot \
             see, and here it could run osti guard install: its command is \
             computed, a shell or osti, or the line names osti, or guard and \
             install. Run the command directly."
        ));
    }
    let refusal = |how: &str| Some(repoint_reason(how));
    if name == "osti" {
        let mut positional = args.iter().filter(|w| !w.text.starts_with('-'));
        let first = positional.next();
        let second = positional.next();
        if first.is_some_and(|w| w.dynamic) {
            return refusal("osti with its subcommand built from a variable");
        }
        if first.is_some_and(|w| w.text == "guard")
            && second.is_some_and(|w| w.dynamic || w.text == "install")
        {
            return refusal("osti guard install");
        }
    }
    if let Some(given) = osti_args(name, args) {
        if runs_guard_install(given) {
            return refusal(&format!("{name} running guard install"));
        }
        if runs_guard_launch(given) {
            return Some(launch_reason(&format!("{name} running guard")));
        }
        return None;
    }
    if TEXT_ONLY.contains(&name) {
        return None;
    }
    // Built from a variable, a substitution or quoting the shell computes;
    // a pattern alone does not count.
    let computed = |w: &Word| w.dynamic && w.active();
    match args {
        [first, second, ..]
            if (computed(first) && !second.dynamic && second.text == "install")
                || (!first.dynamic && first.text == "guard" && computed(second)) =>
        {
            refusal(&format!(
                "{name} given a computed word next to guard or install (it \
                 could be osti under another name)"
            ))
        }
        [first, second, ..]
            if computed(first) && !second.dynamic && LAUNCH.contains(&second.text.as_str()) =>
        {
            Some(launch_reason(&format!(
                "{name} given a computed word before {} (it could be osti \
                 under another name running guard)",
                second.text
            )))
        }
        _ => None,
    }
}

/// The `osti guard` subcommands that start a session or shape the
/// settings a loop starts one with. A session may not run them.
const LAUNCH: [&str; 2] = ["probe", "sandbox-settings"];

fn launch_reason(how: &str) -> String {
    format!(
        "{how} starts a Claude Code session or prints the settings a loop \
         starts one with. That is for the loop and the owner, not a session, \
         which could start another session the guard does not see. Leave \
         `osti guard probe` and `osti guard sandbox-settings` to the loop \
         and the owner."
    )
}

/// Whether the words osti is given could run `guard probe` or `guard
/// sandbox-settings`: `guard` followed later by either, or either after a
/// computed word. A computed word after `guard` is
/// [`runs_guard_install`]'s.
fn runs_guard_launch(given: &[Word]) -> bool {
    let launch = |w: &Word| !w.dynamic && LAUNCH.contains(&w.text.as_str());
    let guard_then = given
        .iter()
        .position(|w| !w.dynamic && w.text == "guard")
        .and_then(|at| given.get(at + 1..))
        .is_some_and(|after| after.iter().any(launch));
    let computed_then = given
        .iter()
        .position(launch)
        .and_then(|at| given.get(..at))
        .is_some_and(|before| before.iter().any(|w| w.dynamic));
    guard_then || computed_then
}

// osti answer. If it gains an alias, the alias belongs here too.
const ANSWER: &str = "answer";

fn is_answer(w: &Word) -> bool {
    !w.dynamic && w.text == ANSWER
}

fn answer_reason(how: &str) -> String {
    format!(
        "{how} gives a parked issue back to the queue. That is the owner's \
         call, not a session's, which could requeue its own work. Leave \
         `osti answer` to the owner."
    )
}

fn answers_parked(name: &str, args: &[Word], raw_lower: &str) -> Verdict {
    if is_wrapper(name)
        && args
            .iter()
            .enumerate()
            .any(|(at, w)| w.dynamic && names_answer(args.get(at + 1..).unwrap_or_default()))
    {
        return Some(answer_reason("a computed command running answer"));
    }
    if matches!(name, "xargs" | "parallel") && xargs_could_answer(name, args, raw_lower) {
        return Some(answer_reason(&format!(
            "{name} builds a command from its input, which the guard cannot \
             see, and this line names answer with osti, or a command that \
             could be osti, so it could run osti answer, which"
        )));
    }
    if name == "cargo"
        && let Some(after_run) = osti_args(name, args)
    {
        return cargo_runs_answer(after_run).then(|| answer_reason("cargo running answer"));
    }
    if name.ends_with("osti") {
        return runs_answer(args).then(|| answer_reason(&format!("{name} running answer")));
    }
    if TEXT_ONLY.contains(&name) {
        return None;
    }
    match args {
        [first, second, ..] if first.dynamic && first.active() && is_answer(second) => {
            Some(answer_reason(&format!(
                "{name} given a computed word before answer (it could be osti \
                 under another name)"
            )))
        }
        _ => None,
    }
}

// Fails closed: the input could hold osti answer whole, or the command
// could be built from it, through the placeholder or by parallel running
// its input as commands.
fn xargs_could_answer(name: &str, args: &[Word], raw_lower: &str) -> bool {
    if !has_word(raw_lower, ANSWER) {
        return false;
    }
    if has_word(raw_lower, "osti") {
        return true;
    }
    let Some(command) = xargs_command(args).and_then(|at| args.get(at)) else {
        return name == "parallel";
    };
    let placeholders = xargs_placeholders(name, args);
    could_be_osti(command)
        || placeholders
            .iter()
            .any(|p| !p.is_empty() && command.text.contains(p.as_str()))
}

// The replacement strings xargs or parallel puts its input in: the value of
// -I, -J or --replace, given apart or joined, and `{}` for -i, a bare
// --replace or parallel, which always knows it.
fn xargs_placeholders(name: &str, args: &[Word]) -> Vec<String> {
    let mut found = Vec::new();
    if name == "parallel" {
        found.push("{}".to_owned());
    }
    for (at, w) in args.iter().enumerate() {
        let text = w.text.as_str();
        if matches!(text, "-I" | "-J" | "--replace") {
            if let Some(value) = args.get(at + 1) {
                found.push(value.text.clone());
            }
            if text == "--replace" {
                found.push("{}".to_owned());
            }
        } else if let Some(value) = text.strip_prefix("--replace=") {
            found.push(value.to_owned());
        } else if let Some(value) = text
            .strip_prefix("-I")
            .or_else(|| text.strip_prefix("-J"))
            .or_else(|| text.strip_prefix("-i"))
        {
            found.push(if value.is_empty() { "{}" } else { value }.to_owned());
        }
    }
    found
}

fn could_be_osti(command: &Word) -> bool {
    let name = command.base();
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    command.dynamic
        || SHELL_STRINGS.contains(&bare)
        || name.ends_with("osti")
        || name == "cargo"
        || is_wrapper(&name)
}

// osti takes no flags of its own, so its first other word is the subcommand.
fn runs_answer(given: &[Word]) -> bool {
    let first = given
        .iter()
        .find(|w| w.dynamic || !w.text.starts_with('-'))
        .is_some_and(|w| w.dynamic || is_answer(w));
    first || names_answer(given)
}

fn names_answer(given: &[Word]) -> bool {
    let first = given
        .iter()
        .find(|w| !w.text.starts_with('-'))
        .is_some_and(is_answer);
    let computed_then = given
        .iter()
        .position(is_answer)
        .and_then(|at| given.get(..at))
        .is_some_and(|before| before.iter().any(|w| w.dynamic));
    first || computed_then
}

// Cargo's flags are not parsed, since grouped short flags (`-qp x`) hide
// which word is the program's first argument: any literal or computed
// `answer` after `run` counts, except the value of `--bin` or `--example`.
fn cargo_runs_answer(after_run: &[Word]) -> bool {
    after_run.iter().enumerate().any(|(at, w)| {
        let names_target = at
            .checked_sub(1)
            .and_then(|before| after_run.get(before))
            .is_some_and(|flag| {
                !flag.dynamic && matches!(flag.text.as_str(), "--bin" | "--example")
            });
        w.dynamic || (is_answer(w) && !names_target)
    })
}

fn repoint_reason(how: &str) -> String {
    format!(
        "{how} could rewrite this session's guard hook or point it at \
         another osti, and the hook is what keeps the session guarded. \
         Leave `osti guard install` to the loop and the owner."
    )
}

/// Whether the words osti is given could run `guard install`: `guard`
/// followed later by `install` or a computed word, or `install` after a
/// computed word.
fn runs_guard_install(given: &[Word]) -> bool {
    let literal = |w: &Word, text: &str| !w.dynamic && w.text == text;
    let guard_then = given
        .iter()
        .position(|w| literal(w, "guard"))
        .and_then(|at| given.get(at + 1..))
        .is_some_and(|after| after.iter().any(|w| w.dynamic || literal(w, "install")));
    let computed_then_install = given
        .iter()
        .position(|w| literal(w, "install"))
        .and_then(|at| given.get(..at))
        .is_some_and(|before| before.iter().any(|w| w.dynamic));
    guard_then || computed_then_install
}

/// The words osti is given when `name` with `args` runs it: osti by any
/// path, a program whose name ends in osti, or `cargo run`, whose program
/// in this workspace is osti (every word after `run`, cargo's own flags
/// included, which never read as guard or install).
fn osti_args<'w>(name: &str, args: &'w [Word]) -> Option<&'w [Word]> {
    if name.ends_with("osti") {
        return Some(args);
    }
    if name == "cargo" {
        let before_rest = args
            .iter()
            .position(|w| w.text == "--")
            .unwrap_or(args.len());
        let at = args
            .get(..before_rest)
            .unwrap_or_default()
            .iter()
            .position(|w| matches!(w.text.as_str(), "run" | "r"))?;
        return args.get(at + 1..);
    }
    None
}

/// Short options of xargs and parallel that take the next word as their
/// value, so it is not the command.
const XARGS_VALUE_FLAGS: &[&str] = &[
    "-I",
    "-L",
    "-n",
    "-P",
    "-s",
    "-E",
    "-d",
    "-a",
    "-J",
    "-R",
    "-S",
    "-j",
    "--max-args",
    "--max-procs",
    "--max-lines",
    "--max-chars",
    "--delimiter",
    "--arg-file",
    "--eof",
    "--replace",
    "--jobs",
    "--sshlogin",
    "--delay",
    "--timeout",
];

/// Whether xargs or parallel with `args`, on a line whose lower case text
/// is `raw_lower`, could run osti guard install from its input: its command
/// is computed, a shell, or osti; an argument names osti or guard; or the
/// line names guard and install, which could reach a copy of osti under
/// another name.
fn feeds_osti(args: &[Word], raw_lower: &str) -> bool {
    let runs = xargs_command(args)
        .and_then(|at| args.get(at))
        .is_some_and(|w| {
            let name = w.base();
            let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            w.dynamic || SHELL_STRINGS.contains(&bare) || osti_args(&name, &[]).is_some()
        });
    let named = args.iter().any(|w| {
        let lower = w.text.to_ascii_lowercase();
        lower.contains("osti") || lower.contains("guard")
    });
    runs || named || (has_word(raw_lower, "guard") && has_word(raw_lower, "install"))
}

fn session_var(name: &str) -> String {
    format!(
        "{name} marks or places this Ostinato session, or names the osti its \
         guard hook runs, so a command may not set or clear it."
    )
}

/// The reason a command may not set or clear `name`, when it marks the
/// session or chooses gh's account.
fn guarded_var(name: &str) -> Verdict {
    if SESSION_VARS.contains(&name) {
        return Some(session_var(name));
    }
    if git_identity_var(name) {
        return Some(format!(
            "{name} holds the git settings that make git sign in as the agent \
             account, so a command may not set or clear it: without them git \
             falls back to the owner's own login."
        ));
    }
    IDENTITY_VARS.contains(&name).then(|| identity_var(name))
}

fn git_identity_var(name: &str) -> bool {
    GIT_IDENTITY_VARS.contains(&name) || GIT_IDENTITY_SLOTS.iter().any(|p| name.starts_with(p))
}

/// The variables a command may not set or clear, by their whole names;
/// the `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>` slots match by the
/// prefixes in [`GIT_IDENTITY_SLOTS`].
fn guarded_names() -> impl Iterator<Item = &'static str> {
    SESSION_VARS
        .iter()
        .chain(IDENTITY_VARS)
        .chain(GIT_IDENTITY_VARS)
        .copied()
}

/// Whether a command may not set or clear the variable `name`.
fn is_guarded(name: &str) -> bool {
    guarded_names().any(|g| g == name) || git_identity_var(name)
}

/// The names in `text`, runs of letters, digits and underscores, with
/// where each starts.
fn names_at(text: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        let part = c.is_ascii_alphanumeric() || c == '_';
        match (part, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                found.extend(text.get(from..at).map(|name| (from, name)));
                start = None;
            }
            _ => {}
        }
    }
    found
}

/// The first variable a command may not set or clear that `text` names as
/// a whole word, as in `R=GH_TOKEN` or `x=GH_TOKEN=0`. Case counts; pass
/// uppercased text to match in any case.
fn guarded_in(text: &str) -> Option<&str> {
    names_at(text)
        .into_iter()
        .map(|(_, name)| name)
        .find(|name| is_guarded(name))
}

fn identity_var(name: &str) -> String {
    format!(
        "{name} chooses which GitHub account gh acts as, and this Ostinato \
         session acts as the agent account it was given, so a command may not \
         set or clear it."
    )
}

/// env's long options, GNU's and macOS's, and whether each takes a value
/// in the next word when written without `=`. The signal options take one
/// only after `=`. GNU's env takes any unique abbreviation (`--uns`).
const ENV_LONG: &[(&str, bool)] = &[
    ("argv0", true),
    ("chdir", true),
    ("split-string", true),
    ("unset", true),
    ("ignore-environment", false),
    ("null", false),
    ("debug", false),
    ("default-signal", false),
    ("ignore-signal", false),
    ("block-signal", false),
    ("list-signal-handling", false),
    ("help", false),
    ("version", false),
];

/// env's short options that take a value, glued on or in the next word,
/// and those that take none.
const ENV_SHORT_VALUE: &str = "uCSPa";
const ENV_SHORT_FLAG: &str = "i0v";

/// The names env's options before its command clear (`-u NAME`,
/// `--unset=NAME`, `-uNAME`, `--uns NAME`), each as written, or a refusal
/// when the whole environment is cleared (`-i`, `--ignore-environment`, a
/// lone `-`), an option is one env does not have, or `-u` has no name.
/// env's options end at the first word that is not one.
fn env_unsets(args: &[Word]) -> Result<Vec<Word>, String> {
    let mut unsets = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "-" {
            return Err(env_clears_all());
        }
        if text == "--" || !text.starts_with('-') {
            break;
        }
        // `-u"$V"` or `--unset"$V"`: part of the option is built.
        if word.dynamic {
            return Err(format!(
                "env is given an option built from a variable ({text}...), so \
                 the guard cannot tell what it clears. Write the option out."
            ));
        }
        if let Some(long) = text.strip_prefix("--") {
            if let Some(value) = env_long(long, word, &mut words)? {
                unsets.push(value);
            }
            continue;
        }
        // A short cluster: -i, -u NAME, -uNAME, -iu NAME and the like. An
        // option that takes a value ends the cluster, the value running on
        // or in the next word.
        for (at, flag) in text.char_indices().skip(1) {
            if flag == 'i' {
                return Err(env_clears_all());
            }
            if ENV_SHORT_FLAG.contains(flag) {
                continue;
            }
            if !ENV_SHORT_VALUE.contains(flag) {
                return Err(env_unknown(text));
            }
            let rest = text.get(at + flag.len_utf8()..).unwrap_or_default();
            let value = if rest.is_empty() {
                words.next().cloned()
            } else {
                let mut glued = Word::default();
                rest.clone_into(&mut glued.text);
                Some(glued)
            };
            if flag == 'u' {
                unsets.push(value.ok_or_else(env_no_name)?);
            }
            break;
        }
    }
    Ok(unsets)
}

/// One of env's long options, `--NAME` or `--NAME=VALUE`, given without
/// its leading dashes as `long`: the name it clears for `--unset`, taking
/// the next of `words` when no `=` is written, `None` for the others, or a
/// refusal for `--ignore-environment` or an option env does not have.
fn env_long<'w>(
    long: &str,
    word: &Word,
    words: &mut impl Iterator<Item = &'w Word>,
) -> Result<Option<Word>, String> {
    let (given, glued) = match long.split_once('=') {
        Some((given, _)) => (given, true),
        None => (long, false),
    };
    let found: Vec<&(&str, bool)> = match ENV_LONG.iter().find(|(n, _)| *n == given) {
        Some(exact) => vec![exact],
        None => ENV_LONG
            .iter()
            .filter(|(n, _)| n.starts_with(given))
            .collect(),
    };
    let (name, takes) = match found.as_slice() {
        [only] => **only,
        _ => return Err(env_unknown(&word.text)),
    };
    // `--spl` and the like: env splits the value into options and a
    // command the guard cannot see.
    if name == "split-string" {
        return Err(
            "env -S splits a string into a command line the guard cannot \
             follow. Write the command out after env."
                .to_owned(),
        );
    }
    if name == "ignore-environment" {
        return Err(env_clears_all());
    }
    let value = if glued {
        Some(value_of(word))
    } else if takes {
        words.next().cloned()
    } else {
        None
    };
    if name != "unset" {
        return Ok(None);
    }
    value.map(Some).ok_or_else(env_no_name)
}

/// `env` run with the whole environment cleared, an option it does not
/// have, or a variable cleared that marks the session, chooses gh's account
/// or holds git's identity, or whose name the guard cannot read: built from
/// a variable, or not a plain variable name (`{}`, which xargs fills in).
fn env_clears(args: &[Word]) -> Verdict {
    let unsets = match env_unsets(args) {
        Ok(unsets) => unsets,
        Err(reason) => return Some(reason),
    };
    for name in &unsets {
        if name.dynamic || assignment(&format!("{}=", name.text)).is_none() {
            return Some(format!(
                "env clears a variable whose name the guard cannot read ({}), \
                 so it cannot tell whether that drops the agent's GitHub \
                 identity. Name the variable.",
                shown(name)
            ));
        }
        if let Some(reason) = guarded_var(&name.text) {
            return Some(reason);
        }
    }
    None
}

fn env_unknown(option: &str) -> String {
    format!(
        "env is given {option}, an option the guard does not know, so it \
         cannot tell whether a later option clears the agent's GitHub token. \
         Run the command without it."
    )
}

fn env_no_name() -> String {
    "env -u is given no name to clear, so the guard cannot tell what it \
     drops. Name the variable."
        .to_owned()
}

/// Whether a gh auth command asks for the token to be shown: `-t`,
/// `--show-token` in any spelling, or a short cluster holding `t`
/// (`-at`). gh auth status's other flags take no `t`.
fn shows_token(args: &[Word]) -> bool {
    args.iter().any(|w| {
        let text = w.text.as_str();
        text.starts_with("--show-token")
            || (text.starts_with('-') && !text.starts_with("--") && text.contains('t'))
    })
}

fn env_clears_all() -> String {
    "env with the environment cleared drops the agent's GitHub token, so gh \
     would act as the owner. Run the command without -i."
        .to_owned()
}

fn runs_text_reason(name: &str, text: &str) -> String {
    format!(
        "{name} is given \"{text}\", which reads like a gh ready or merge, or a \
         git push, and the guard cannot tell whether {name} runs it. Put text \
         in a file, or run the command directly."
    )
}

fn send_pack(what: &str) -> String {
    format!(
        "{what} updates remote branches out of the push rule's sight, so an \
         Ostinato session uses git push."
    )
}

fn default_record(what: &str) -> String {
    format!(
        "{what} would change or remove a remote's default branch record, \
         which tells the guard which branch to protect. Leave it to the owner."
    )
}

/// Whether a command's first few words, flags aside, hold `pr ready` or
/// `pr merge` as gh's would, with room for a flag's value such as `-R o/r`.
fn gh_words(args: &[Word]) -> bool {
    let words: Vec<String> = args
        .iter()
        .filter(|w| !w.text.starts_with('-'))
        .take(3)
        .map(|w| w.text.to_ascii_lowercase())
        .collect();
    words
        .windows(2)
        .any(|pair| matches!(pair, [pr, sub] if pr == "pr" && (sub == "ready" || sub == "merge")))
}

/// The words of `name`'s `args` that it may run as a command, rather than
/// only print or search: none for the text only commands; for git, its own
/// options (a `-c core.sshCommand=...` runs) and, after a subcommand that
/// runs its arguments, the rest; every word for anything else.
fn runnable_words<'w>(name: &str, args: &'w [Word]) -> Vec<&'w Word> {
    if name == "git" {
        let mut words = args.iter();
        let mut found = Vec::new();
        while let Some(word) = words.next() {
            match word.text.as_str() {
                "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
                | "--attr-source" => {
                    found.push(word);
                    found.extend(words.next());
                }
                text if text.starts_with('-') => found.push(word),
                text => {
                    if GIT_RUNS_ARGS.contains(&text) {
                        found.extend(words);
                    }
                    return found;
                }
            }
        }
        return found;
    }
    if TEXT_ONLY.contains(&name) {
        return Vec::new();
    }
    args.iter().collect()
}

/// `export`, `declare` and the like that set a variable steering git, or
/// set or clear one marking the session or choosing gh's account; that name
/// a variable with zsh's `-m` patterns; that make a name reference (`-n`)
/// on a line naming one of those; or whose variable's name is built from a
/// variable.
fn sets_variables(name: &str, args: &[Word], raw_lower: &str) -> Verdict {
    // `unset -n` clears a reference rather than making one. bash's
    // `export -n` stops exporting, but zsh's export takes typeset's
    // options, so it counts on a line naming a guarded variable; only the
    // declaring builtins count when the target is built or set later, so
    // a plain `export -n FOO` runs.
    let names_flag = name != "unset" && args.iter().any(|w| short_flag(w, 'n'));
    let reference = names_flag && matches!(name, "declare" | "typeset" | "local" | "readonly");
    if args.iter().any(|w| short_flag(w, 'm')) {
        return Some(format!(
            "{name} -m takes patterns, which can match a variable that marks \
             the session or chooses gh's account. Name each variable instead."
        ));
    }
    if names_flag && guarded_in(&plain(raw_lower).to_ascii_uppercase()).is_some() {
        return Some(format!(
            "{name} -n makes a name reference, on a line that names a variable \
             marking the session or choosing gh's account, and setting the \
             reference would set that variable. Leave the variable alone."
        ));
    }
    // A reference whose target is built (`R="$(cat f)"`), or left to a
    // later assignment (`local -n R; R=...`), could name any variable.
    if reference
        && args
            .iter()
            .filter(|w| !w.text.starts_with(['-', '+']))
            .any(|w| w.dynamic || !w.text.contains('='))
    {
        return Some(format!(
            "{name} -n makes a name reference whose target is built from a \
             variable or set later, so the guard cannot tell which variable \
             it sets. Write the target out, as in R=NAME."
        ));
    }
    // `declare -p "$v"` only prints, and `-f` names functions.
    let not_variables = args
        .iter()
        .any(|w| short_flag(w, 'p') || short_flag(w, 'f'));
    for word in args.iter().filter(|w| !w.text.starts_with(['-', '+'])) {
        let var = word.text.split('=').next().unwrap_or_default();
        if let Some(reason) = guarded_var(var_name(&word.text)) {
            return Some(reason);
        }
        // A name built from a variable, as in `unset "$N"`, `export "$V"=x`
        // or `export "$P"_TOKEN=x`.
        if word.dynamic
            && !not_variables
            && (name == "unset"
                || !word.text.contains('=')
                || (word.name_built() && computed_name(var_name(&word.text))))
        {
            return Some(computed_reason(name));
        }
        if name == "unset" {
            continue;
        }
        let value = word.text.contains('=').then(|| value_of(word));
        if let Some(reason) = programs::variable(var, value.as_ref()) {
            return Some(reason);
        }
        if risky_git_var(var) {
            return Some(format!(
                "{name} {var} steers every later git command, so the guard \
                 cannot tell which repository or branch a push updates."
            ));
        }
    }
    None
}

/// An expansion that assigns a guarded variable, read from `text`, a
/// command with the literal text of the text only commands blanked out
/// ([`outside_literal_text`]), in any case: `${GH_TOKEN=x}`, `${GH_TOKEN:=x}` and zsh's
/// unconditional `${GH_TOKEN::=}`, with or without zsh's flags in front
/// (`${(P)...}`, `${=...}`); any `::=` on a line naming one; and zsh's
/// `(P)` flag with an assignment ([`indirect_assignment`]), since it
/// assigns through a name held in another variable.
fn assigns_in_expansion(text: &str) -> Verdict {
    let upper = text.to_ascii_uppercase();
    let flags = |seg: &str| {
        seg.chars().all(|c| "=~^+".contains(c))
            || (seg.starts_with('(') && seg.ends_with(')') && !seg.contains('}'))
    };
    for (at, var) in names_at(&upper) {
        if !is_guarded(var) {
            continue;
        }
        let before = upper.get(..at).unwrap_or_default();
        let after = upper.get(at + var.len()..).unwrap_or_default();
        let opened = before
            .rfind("${")
            .and_then(|open| before.get(open + 2..))
            .is_some_and(flags);
        if opened && (after.starts_with('=') || after.starts_with(":=")) {
            return Some(expansion_reason(var));
        }
    }
    // The name `(P)` reads may be spelt with quotes (`N=GH_T""OKEN`), so
    // the line is read once more without them.
    let plain_upper = plain(text).to_ascii_uppercase();
    if upper.contains("::=")
        && let Some(var) = guarded_in(&upper).or_else(|| guarded_in(&plain_upper))
    {
        return Some(expansion_reason(var));
    }
    if indirect_assignment(text) {
        return Some(
            "the command uses zsh's (P) flag with an assignment in an \
             expansion (${(P)N::=...}), which sets whichever variable N \
             names, so the guard cannot tell whether that marks the session \
             or chooses gh's account. Name the variable."
                .to_owned(),
        );
    }
    None
}

/// Whether `text` holds an expansion with zsh's `(P)` flag and an `=` in
/// its body (`${(P)N::=}`, `${(P)N:=x}`, `${(kP)N=x}`), which assigns
/// whichever variable N names, wherever that name came from.
fn indirect_assignment(text: &str) -> bool {
    text.match_indices("${(").any(|(at, _)| {
        let rest = text.get(at + 3..).unwrap_or_default();
        let Some((flags, body)) = rest.split_once(')') else {
            return false;
        };
        if !flags.contains('P') || flags.contains('}') {
            return false;
        }
        let mut depth = 1_usize;
        for c in body.chars() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return false;
                    }
                }
                '=' => return true,
                _ => {}
            }
        }
        false
    })
}

fn expansion_reason(var: &str) -> String {
    format!(
        "the command assigns a variable inside an expansion (${{NAME:=...}}, \
         ${{NAME::=...}}) on a line naming {}, which marks the session or \
         chooses gh's account, and a command may not set or clear it.",
        var.to_ascii_uppercase()
    )
}

/// The answer for a line header: `for GH_TOKEN in ''; do ...` and
/// `select`, which set the loop's variable, are refused when it marks the
/// session or chooses gh's account; every other header runs.
fn loop_var(head: &Word, args: &[Word]) -> Verdict {
    if !matches!(head.text.as_str(), "for" | "select") {
        return None;
    }
    args.iter()
        .take_while(|w| w.text != "in" && w.text != "do" && !w.text.starts_with('('))
        .find_map(|w| guarded_var(var_name(&w.text)))
}

/// The variable a setter's word names: `NAME`, `NAME=value`,
/// `NAME+=value`, `NAME[0]=value` and zsh's `NAME?prompt` all name `NAME`.
fn var_name(text: &str) -> &str {
    text.split(['=', '[', '+', '?']).next().unwrap_or_default()
}

/// Whether a word whose name is built from a variable ([`Word::name_built`])
/// may set a guarded variable, given `var`, the parts of its name that are
/// written out, run together: none written (`"$V"=x`), a `GIT_` start
/// (`GIT_"$X"=x`), or the written parts in order within a guarded name
/// (`GH"$X"=x`, `"$P"COUNT=x`, `G"$X"TOKEN=x`) or a slot with the digits
/// the name ends in (`"$P"0=x`, `"$P"_KEY_0=x`). A name built otherwise,
/// as in `"$P"_HOME=x`, sets none of them.
fn computed_name(var: &str) -> bool {
    let digits = var.len() - var.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let tail = var.get(var.len() - digits..).unwrap_or_default();
    var.is_empty()
        || (var.ends_with('_') && var.starts_with("GIT_"))
        || guarded_names().any(|g| within(var, g))
        || GIT_IDENTITY_SLOTS
            .iter()
            .any(|slot| within(var, &format!("{slot}{tail}")))
}

/// Whether `part`'s characters all stand in `whole`, in order, though
/// not always side by side.
fn within(part: &str, whole: &str) -> bool {
    let mut rest = whole.chars();
    part.chars().all(|c| rest.any(|w| w == c))
}

fn computed_reason(name: &str) -> String {
    format!(
        "{name} sets or clears a variable whose name is built from a variable, \
         so the guard cannot tell whether it steers git, marks the session or \
         chooses gh's account. Name the variable."
    )
}

/// Whether `word` is a short option cluster holding `flag`, as `-n` or `-gn`.
fn short_flag(word: &Word, flag: char) -> bool {
    word.text.starts_with('-') && !word.text.starts_with("--") && word.text.contains(flag)
}

/// Whether `text` names one of the guarded variables as a whole word, as in
/// `R=GH_TOKEN` or `x=GH_TOKEN=0`.
fn holds_guarded(text: &str) -> bool {
    guarded_in(text).is_some()
}

/// The words a builtin's `args` name as variables: each word that is not
/// an option, when `positional`, and the value of each option in
/// `name_flags`; the values of the other options in `value_flags` are
/// skipped. An option built from a variable counts as a name, since what
/// it names cannot be told.
fn named_words(args: &[Word], value_flags: &str, name_flags: &str, positional: bool) -> Vec<Word> {
    let mut names = Vec::new();
    let mut options = true;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if options && text == "--" {
            options = false;
            continue;
        }
        if !(options && text.len() > 1 && text.starts_with('-')) {
            if positional {
                names.push(word.clone());
            }
            continue;
        }
        if word.dynamic {
            names.push(word.clone());
            continue;
        }
        for (at, flag) in text.char_indices().skip(1) {
            if !value_flags.contains(flag) {
                continue;
            }
            let rest = text.get(at + flag.len_utf8()..).unwrap_or_default();
            let value = if rest.is_empty() {
                words.next().cloned()
            } else {
                let mut glued = Word::default();
                rest.clone_into(&mut glued.text);
                Some(glued)
            };
            if name_flags.contains(flag) {
                names.extend(value);
            }
            break;
        }
    }
    names
}

/// The builtins other than `export` and its kin that set a variable named
/// among their arguments, refused when that variable marks the session or
/// chooses gh's account, or when its name is built from a variable:
/// `read GH_TOKEN`, `printf -v GH_TOKEN`, `mapfile`, `getopts`, `let`,
/// zsh's `vared`, `set -A` and `zstyle -s`, and name references
/// (`nameref`).
fn sets_by_name(name: &str, args: &[Word]) -> Verdict {
    let names = match name {
        "read" => named_words(args, "adinNptuk", "a", true),
        "mapfile" | "readarray" => named_words(args, "dnOsuCc", "", true),
        // printf's other words are its format and what it prints.
        "printf" => named_words(args, "v", "v", false),
        "print" => named_words(args, "vfCu", "v", false),
        "vared" => named_words(args, "prMmif", "", true),
        "integer" | "float" => named_words(args, "", "", true),
        // getopts OPTSTRING NAME [ARG...]
        "getopts" => args
            .iter()
            .filter(|w| !w.text.starts_with('-'))
            .nth(1)
            .cloned()
            .into_iter()
            .collect(),
        // zsh's `zstyle -s|-a|-b CONTEXT STYLE NAME` and `zstyle -g NAME`
        // put a style's value in the variable NAME. zsh skips one `--`
        // before the option; a later one is a word like any other.
        "zstyle" => {
            let words = match args.split_first() {
                Some((first, rest)) if first.text == "--" && !first.dynamic => rest,
                _ => args,
            };
            let (option, rest) = words.split_first()?;
            if option.dynamic {
                return Some(computed_reason(name));
            }
            match option.text.as_str() {
                "-s" | "-a" | "-b" => rest.get(2).cloned().into_iter().collect(),
                "-g" => rest.first().cloned().into_iter().collect(),
                // Defining a style, listing, deleting or testing.
                "-L" | "-d" | "-t" | "-T" | "-m" | "-e" | "-q" => return None,
                text if !text.starts_with('-') => return None,
                // An option the guard does not know: any word may be a name.
                _ => rest.to_vec(),
            }
        }
        // Every word of let is an expression that may assign; a name
        // reference makes one variable stand for another; set -A and
        // zparseopts fill arrays they are given by name. Resetting the
        // arguments with set and "$@" is common, so a computed word there
        // is not refused.
        "let" | "nameref" | "set" | "zparseopts" => {
            if args.iter().any(|w| holds_guarded(&w.text)) {
                return Some(format!(
                    "{name} here names a variable that marks the session or \
                     chooses gh's account, which a command may not set or clear."
                ));
            }
            if matches!(name, "let" | "nameref") && args.iter().any(|w| w.dynamic) {
                return Some(computed_reason(name));
            }
            return None;
        }
        _ => return None,
    };
    // Each of these words is a name, or with integer and float an
    // assignment, so one built from a variable, its value aside, is a
    // computed name.
    for word in &names {
        let var = var_name(&word.text);
        if let Some(reason) = guarded_var(var) {
            return Some(reason);
        }
        if word.dynamic && (!word.text.contains('=') || (word.name_built() && computed_name(var))) {
            return Some(computed_reason(name));
        }
    }
    None
}

/// Whether exec's own options, before the command it runs, hold `-c`,
/// which runs the command with the environment cleared. `-a` takes a
/// value.
fn exec_clears(args: &[Word]) -> bool {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" || !text.starts_with('-') || text == "-" {
            return false;
        }
        for (at, flag) in text.char_indices().skip(1) {
            match flag {
                'c' => return true,
                'a' => {
                    if text.get(at + 1..).unwrap_or_default().is_empty() {
                        words.next();
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    false
}

/// Whether a `GIT_` variable can change which repository, config or branch
/// git works on.
fn risky_git_var(name: &str) -> bool {
    name.starts_with("GIT_") && !SAFE_GIT_VARS.contains(&name) && !name.starts_with("GIT_TRACE")
}

/// `git config` writing a setting that changes where a push goes or what a
/// git command runs. Reads (`--get`, `--list`, `get`, `list`) pass.
fn config_write(args: &[Word]) -> Verdict {
    const READS: &[&str] = &[
        "--get",
        "--get-all",
        "--get-regexp",
        "--get-urlmatch",
        "--get-color",
        "--get-colorbool",
        "-l",
        "--list",
    ];
    const VALUED: &[&str] = &[
        "-f",
        "--file",
        "--blob",
        "--type",
        "--default",
        "--comment",
        "--value",
    ];
    const ACTIONS: &[&str] = &[
        "set",
        "unset",
        "get",
        "list",
        "rename-section",
        "remove-section",
        "edit",
    ];
    const WRITES: &[&str] = &[
        "--unset",
        "--unset-all",
        "--add",
        "--replace-all",
        "--rename-section",
        "--remove-section",
        "-e",
        "--edit",
    ];
    if args.iter().any(|w| READS.contains(&w.text.as_str())) {
        return None;
    }
    let mut words = args.iter();
    let mut positional: Vec<&Word> = Vec::new();
    let mut action: Option<&str> = None;
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if VALUED.contains(&text) {
            words.next();
        } else if text.starts_with('-') {
        } else if action.is_none() && positional.is_empty() && ACTIONS.contains(&text) {
            action = Some(text);
        } else {
            positional.push(word);
        }
    }
    if matches!(action, Some("get" | "list")) {
        return None;
    }
    if positional.first().is_some_and(|k| k.dynamic) {
        return Some(
            "a git config key is built from a variable or a substitution, so \
             the guard cannot tell what it sets."
                .to_owned(),
        );
    }
    if let Some(found) = args
        .iter()
        .find(|w| steers_push(&w.text.to_ascii_lowercase()))
    {
        return Some(format!(
            "git config {} changes where a push goes or what git runs, so an \
             Ostinato session leaves it to the owner.",
            found.text
        ));
    }
    let flag = |set: &[&str]| args.iter().any(|w| set.contains(&w.text.as_str()));
    if matches!(action, Some("edit" | "rename-section" | "remove-section"))
        || flag(&["-e", "--edit", "--rename-section", "--remove-section"])
    {
        return Some(
            "git config --edit, rename-section and remove-section change \
             settings the guard cannot read. Set each one by name, and only \
             those a session may set."
                .to_owned(),
        );
    }
    let writes = action.is_some() || flag(WRITES) || positional.len() >= 2;
    let key = positional.first()?;
    (writes && !programs::config_key_allowed(&key.text))
        .then(|| programs::config_refusal("git config", &key.text))
}

/// Whether a git config key (lower case) changes where a push goes or
/// what a git command runs.
fn steers_push(key: &str) -> bool {
    let ends = |suffixes: &[&str]| suffixes.iter().any(|s| key.ends_with(s));
    key.starts_with("alias.")
        || key.starts_with("push.")
        || key == "remote.pushdefault"
        || (key.starts_with("remote.") && ends(&[".push", ".mirror", ".pushurl"]))
        || (key.starts_with("branch.") && ends(&[".merge", ".remote", ".pushremote"]))
        || (key.starts_with("url.") && ends(&[".insteadof", ".pushinsteadof"]))
        || (key.starts_with("remote.") && key.split('.').count() == 2)
}

/// `git remote` removing or renaming a remote or its default branch
/// record, or adding a mirror.
fn remote(args: &[Word]) -> Verdict {
    let sub = args.iter().find(|w| !w.text.starts_with('-'))?;
    match sub.text.as_str() {
        "set-head" | "remove" | "rm" | "rename" => {
            Some(default_record(&format!("git remote {}", sub.text)))
        }
        "add" if args.iter().any(|w| w.text.starts_with("--mirror")) => Some(
            "git remote add --mirror makes every push to it a mirror, a default \
             branch among what it updates."
                .to_owned(),
        ),
        _ => None,
    }
}

/// `git branch` deleting, moving or copying a remote tracking branch, such
/// as `origin/HEAD`.
fn branch(args: &[Word]) -> Verdict {
    let short = |w: &Word, set: &str| {
        w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(|c| set.contains(c))
    };
    let remotes = args.iter().any(|w| w.text == "--remotes" || short(w, "r"));
    let changes = args
        .iter()
        .any(|w| matches!(w.text.as_str(), "--delete" | "--move" | "--copy") || short(w, "dDmMcC"));
    (remotes && changes).then(|| default_record("git branch -r with a delete, move or copy"))
}

/// `git clean`, which deletes untracked files, the marker among them,
/// unless it is a dry run or excludes `.claude`.
fn clean(args: &[Word]) -> Verdict {
    let short = |w: &Word, c: char| {
        w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(c)
    };
    let dry = args.iter().any(|w| w.text == "--dry-run" || short(w, 'n'));
    let mut excludes = false;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.to_ascii_lowercase();
        let value = if text == "-e" || text == "--exclude" {
            words.next().map(|w| w.text.to_ascii_lowercase())
        } else if let Some(value) = text.strip_prefix("--exclude=") {
            Some(value.to_owned())
        } else {
            text.strip_prefix("-e").map(str::to_owned)
        };
        if value.is_some_and(|v| v.trim_matches('/').trim_start_matches("./") == ".claude") {
            excludes = true;
        }
    }
    (!dry && !excludes).then(|| {
        "git clean deletes untracked files, the Ostinato marker in .claude \
         among them. Add -e .claude, or remove files by name."
            .to_owned()
    })
}

/// `git stash` with untracked files, which moves the marker away.
fn stash(args: &[Word]) -> Verdict {
    let takes_untracked = args.iter().any(|w| {
        matches!(w.text.as_str(), "--include-untracked" | "--all")
            || (w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(['u', 'a']))
    });
    takes_untracked.then(|| {
        "git stash with -u or -a stashes untracked files, the Ostinato marker \
         in .claude among them. Stash without them."
            .to_owned()
    })
}

/// The branch a refspec updates on the remote.
enum Target {
    Branch(String),
    /// HEAD or @: whatever is checked out.
    Current,
}

fn destination(refspec: &str) -> Result<Target, String> {
    let spec = refspec.strip_prefix('+').unwrap_or(refspec);
    if spec.contains('*') {
        return Err(format!(
            "the refspec {refspec} is a pattern, which can push to a default \
             branch."
        ));
    }
    let name = match spec.split_once(':') {
        Some(("", "")) => {
            return Err(
                "the refspec : pushes every matching branch, a default branch \
                 among them."
                    .to_owned(),
            );
        }
        Some((src, "")) => src,
        Some((_, dst)) => dst,
        None => spec,
    };
    if name.contains("//") || name.split('/').any(|part| part.starts_with('.')) {
        return Err(format!(
            "the refspec {refspec} is not a plain branch name, so the guard \
             cannot tell which branch it updates."
        ));
    }
    let name = name
        .strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("heads/"))
        .unwrap_or(name);
    if name == "HEAD" || name == "@" {
        Ok(Target::Current)
    } else {
        Ok(Target::Branch(name.to_owned()))
    }
}

/// A `git push`'s remote and refspecs, its options read and checked.
struct PushArgs {
    refspecs: Vec<String>,
}

impl PushArgs {
    fn read(args: &[Word]) -> Result<Self, String> {
        let mut positional: Vec<String> = Vec::new();
        let mut words = args.iter();
        let mut only_positional = false;
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            if only_positional || !text.starts_with('-') || text == "-" {
                positional.push(text.to_owned());
                continue;
            }
            match text {
                "--" => only_positional = true,
                "--all" | "--branches" | "--mirror" | "--prune" => {
                    return Err(format!(
                        "git push {text} can update a default branch; push the \
                         feature branch by name."
                    ));
                }
                "--repo" | "-o" | "--push-option" | "--receive-pack" | "--exec" => {
                    words.next();
                }
                _ if text.starts_with("--repo=")
                    || PUSH_FLAGS.contains(&text)
                    || PUSH_VALUE_PREFIXES.iter().any(|p| text.starts_with(p)) => {}
                _ if !text.starts_with("--") && text.len() > 2 => {
                    // Short flags run together, as in -uf.
                    let bundle = text.get(1..).unwrap_or_default();
                    if let Some(bad) = bundle.chars().find(|c| !"ufnqvd46".contains(*c)) {
                        return Err(format!(
                            "git push -{bad} is not an option the guard knows, so \
                             it cannot tell which branch this push updates."
                        ));
                    }
                }
                _ => {
                    return Err(format!(
                        "git push {text} is not an option the guard knows, so it \
                         cannot tell which branch this push updates."
                    ));
                }
            }
        }
        // The first word names the remote, and wins over --repo, as in git.
        let refspecs = if positional.is_empty() {
            positional
        } else {
            positional.split_off(1)
        };
        Ok(Self { refspecs })
    }
}

/// git's own options, before the subcommand, that take no value.
const GIT_GLOBAL_FLAGS: &[&str] = &[
    "-p",
    "--paginate",
    "-P",
    "--no-pager",
    "--bare",
    "--no-replace-objects",
    "--no-lazy-fetch",
    "--no-optional-locks",
    "--no-advice",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
    "--exec-path",
    "--html-path",
    "--man-path",
    "--info-path",
    "--version",
    "-v",
    "--help",
    "-h",
];

/// git's own options whose value comes after `=`.
const GIT_GLOBAL_VALUE_PREFIXES: &[&str] = &[
    "--exec-path=",
    "--attr-source=",
    "--config-env=",
    "--list-cmds=",
    "--super-prefix=",
];

/// Whether a command can change the branch checked out: a git checkout,
/// switch and the like, or `gh pr checkout`.
fn moves_head(name: &str, args: &[Word]) -> bool {
    let mut words = args.iter();
    let mut first = None;
    while let Some(word) = words.next() {
        match word.text.as_str() {
            "-C" | "-c" | "-R" | "--repo" | "--git-dir" | "--work-tree" | "--namespace"
            | "--config-env" | "--attr-source" => {
                words.next();
            }
            text if text.starts_with('-') => {}
            _ => {
                first = Some(word);
                break;
            }
        }
    }
    let Some(first) = first else {
        return false;
    };
    let sub = first.text.to_ascii_lowercase();
    match name {
        "git" => matches!(
            sub.as_str(),
            "checkout" | "switch" | "symbolic-ref" | "worktree" | "branch" | "rebase" | "bisect"
        ),
        "gh" => {
            sub == "pr"
                && words
                    .find(|w| !w.text.starts_with('-'))
                    .is_some_and(|w| w.text.eq_ignore_ascii_case("checkout"))
        }
        _ => false,
    }
}

/// git push flags that take no value and change no destination.
const PUSH_FLAGS: &[&str] = &[
    "-u",
    "--set-upstream",
    "-f",
    "--force",
    "--force-with-lease",
    "--no-force-with-lease",
    "--force-if-includes",
    "--no-force-if-includes",
    "-n",
    "--dry-run",
    "--porcelain",
    "-q",
    "--quiet",
    "-v",
    "--verbose",
    "--progress",
    "--no-progress",
    "--no-verify",
    "--verify",
    "--follow-tags",
    "--no-follow-tags",
    "--tags",
    "--atomic",
    "--no-atomic",
    "--signed",
    "--no-signed",
    "-4",
    "--ipv4",
    "-6",
    "--ipv6",
    "--thin",
    "--no-thin",
    "--no-recurse-submodules",
    "-d",
    "--delete",
];

/// git push flags whose value comes after `=`.
const PUSH_VALUE_PREFIXES: &[&str] = &[
    "--force-with-lease=",
    "--signed=",
    "--recurse-submodules=",
    "--push-option=",
    "--receive-pack=",
    "--exec=",
];

/// A `just` or `make` line with any word holding ready or merge, such as
/// `just pr-ready` or `just check pr-ready`: just runs several recipes in
/// one line, and a word's place does not say whether it is a recipe.
fn recipe(name: &str, args: &[Word]) -> Verdict {
    let word = args.iter().find(|w| {
        let lower = w.text.to_ascii_lowercase();
        lower.contains("ready") || lower.contains("merge")
    })?;
    Some(format!(
        "{name} {} names ready or merge, and an Ostinato session leaves those \
         to the owner. A recipe that only mentions them needs another name.",
        word.text
    ))
}

/// A setting given to git with `-c` or `--config-env`, lower cased, or a
/// refusal when it is built from a variable or its key is off the allow
/// list.
fn setting(flag: &str, word: &Word, setting: &str) -> Result<String, String> {
    if word.dynamic {
        return Err(format!(
            "a git {flag} setting is built from a variable or a substitution, \
             so the guard cannot tell what it sets."
        ));
    }
    match programs::config_value(setting, &format!("git {flag}")) {
        Some(reason) => Err(reason),
        None => Ok(setting.to_ascii_lowercase()),
    }
}

/// The gh rules added in the second review: `gh pr create` must open a
/// draft, and `gh config set` may not name a program for gh to run.
fn gh_more(group: &str, sub: Option<&str>, args: &[Word]) -> Verdict {
    match (group, sub) {
        ("pr", Some(sub @ ("create" | "new"))) if !draft(args) => Some(format!(
            "gh pr {sub} without --draft opens a pull request ready for \
             review, which is the owner's call. Add --draft."
        )),
        ("config", Some("set"))
            if args.iter().any(|w| {
                matches!(
                    w.text.to_ascii_lowercase().as_str(),
                    "editor" | "pager" | "browser"
                )
            }) =>
        {
            Some(
                "gh config set editor, pager or browser names a program for gh \
                 to run later, out of the guard's sight. Leave gh's settings to \
                 the owner."
                    .to_owned(),
            )
        }
        _ => None,
    }
}

/// Whether `gh pr create` with `args` opens a draft: `--draft`, `-d`, or
/// `-d` among other short flags that take no value, and no
/// `--draft=false`.
fn draft(args: &[Word]) -> bool {
    let off = args.iter().any(|w| {
        w.text
            .strip_prefix("--draft=")
            .is_some_and(|v| !matches!(v, "true" | "1"))
    });
    let on = args.iter().any(|w| {
        matches!(w.text.as_str(), "--draft" | "--draft=true" | "--draft=1")
            || w.text.strip_prefix('-').is_some_and(|flags| {
                !flags.starts_with('-')
                    && flags.contains('d')
                    && flags
                        .chars()
                        .all(|c| crate::label::CREATE_BOOLS.contains(c))
            })
    });
    on && !off
}

/// The words after a leading `rtk` or `rtk proxy`. The owner's hook
/// rewrites many commands to that form, and rtk runs the rest as it
/// stands, so the rest is read as the command. An rtk option is refused,
/// since the guard does not know which take a value.
fn after_rtk(rest: &[Word]) -> Result<&[Word], String> {
    let rest = match rest.split_first() {
        Some((next, after)) if next.text == "proxy" => after,
        _ => rest,
    };
    match rest.first() {
        Some(flag) if flag.text.starts_with('-') => Err(format!(
            "rtk {} is an rtk option the guard does not know, so it cannot \
             tell what rtk runs. Put the command straight after rtk, or run it \
             without rtk.",
            flag.text
        )),
        _ => Ok(rest),
    }
}

/// The value an assignment word gives, as a word of its own: computed when
/// any part of the assignment is.
fn value_of(word: &Word) -> Word {
    let mut value = Word::default();
    word.text
        .split_once('=')
        .map_or("", |(_, v)| v)
        .clone_into(&mut value.text);
    value.dynamic = word.dynamic;
    value
}

/// The variable a word assigns, as in `NAME=value` or `NAME+=value`.
fn assignment(text: &str) -> Option<&str> {
    let (name, _) = text.split_once('=')?;
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some(name)
}

/// xargs or parallel, named `name`, running env or the Keychain program,
/// itself or behind a wrapper, whose options or subcommand it can build
/// from its input (`echo -u GH_TOKEN gh | xargs env`, `xargs security <
/// cmds.txt`), which the guard cannot see.
fn feeds_env_or_keychain(bare: &str, name: &str, args: &[Word]) -> Verdict {
    if !matches!(bare, "xargs" | "parallel") {
        return None;
    }
    let at = xargs_command(args)?;
    let named = |w: &Word| !w.dynamic && matches!(w.base().as_str(), "env" | "security");
    let runs = args.get(at).is_some_and(|command| {
        named(command)
            || (is_wrapper(&command.base())
                && args.get(at + 1..).unwrap_or_default().iter().any(named))
    });
    runs.then(|| {
        format!(
            "{name} runs env or security, and can fill in their options or \
             subcommand from its input, which the guard cannot see. Run the \
             command directly with its words written out."
        )
    })
}

/// xargs or parallel, named `name`, running the command at `args[at]`
/// with words built from its input, which the guard cannot see: gh or git.
fn builds_from_input(bare: &str, name: &str, args: &[Word], at: usize) -> Verdict {
    if !matches!(bare, "xargs" | "parallel") {
        return None;
    }
    if args.get(at).is_some_and(is_gh_or_git) {
        return Some(format!(
            "{name} builds the rest of a gh or git command from its \
             input, which the guard cannot see. Run the command \
             directly."
        ));
    }
    None
}

/// Where the command a wrapper or a runner is given starts among `args`:
/// the first gh or git, env (which can clear the agent's identity), the
/// Keychain program given a subcommand ([`runs_keychain`]), or with
/// `wrappers`, the first wrapper. `runner` says the words are a wrapper's
/// or a known runner's ([`RUNNERS`]), so a computed word after security
/// counts as its subcommand; in any other program's arguments, as in
/// `cargo test security "$FILTER"`, it is a name.
fn first_run(args: &[Word], wrappers: bool, runner: bool) -> Option<usize> {
    (0..args.len()).find(|&at| {
        args.get(at).is_some_and(|w| {
            is_gh_or_git(w)
                || (!w.dynamic && w.base() == "env")
                || (wrappers && is_wrapper(&w.base()))
                || runs_keychain(args, at, runner)
        })
    })
}

/// Programs that run the program named among their arguments, though the
/// guard does not read them as wrappers: `xcrun security ...` and `arch
/// -arm64 security ...`.
const RUNNERS: &[&str] = &["xcrun", "arch"];

/// The command xargs or parallel runs, given its `args`: where the first
/// word stands that is neither one of its options nor an option's value.
fn xargs_command(args: &[Word]) -> Option<usize> {
    let mut at = 0;
    while let Some(word) = args.get(at) {
        if XARGS_VALUE_FLAGS.contains(&word.text.as_str()) {
            at += 1;
        } else if !word.text.starts_with('-') {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// security's own subcommands (macOS 27), any of which runs the Keychain
/// program rather than naming a folder or a test called security.
const SECURITY_COMMANDS: &[&str] = &[
    "help",
    "list-keychains",
    "list-smartcards",
    "default-keychain",
    "login-keychain",
    "create-keychain",
    "delete-keychain",
    "lock-keychain",
    "unlock-keychain",
    "set-keychain-settings",
    "set-keychain-password",
    "show-keychain-info",
    "dump-keychain",
    "create-keypair",
    "add-generic-password",
    "add-internet-password",
    "add-certificates",
    "find-generic-password",
    "delete-generic-password",
    "set-generic-password-partition-list",
    "find-internet-password",
    "delete-internet-password",
    "set-internet-password-partition-list",
    "find-key",
    "set-key-partition-list",
    "find-certificate",
    "find-identity",
    "delete-certificate",
    "delete-identity",
    "set-identity-preference",
    "get-identity-preference",
    "create-db",
    "export",
    "import",
    "export-smartcard",
    "cms",
    "install-mds",
    "add-trusted-cert",
    "remove-trusted-cert",
    "dump-trust-settings",
    "user-trust-settings-enable",
    "trust-settings-export",
    "trust-settings-import",
    "verify-cert",
    "authorize",
    "authorizationdb",
    "execute-with-privileges",
    "leaks",
    "error",
    "create-filevaultmaster-keychain",
    "smartcards",
    "translocate-policy-check",
    "translocate-status-check",
    "translocate-original-path",
    "requirement-evaluate",
    "filevault",
    "platformsso",
];

/// Whether `args[at]` runs the Keychain program: a word named security
/// whose next word past security's own options (and a `--` ending them)
/// starts one of its subcommands, since security runs the first subcommand
/// a prefix matches (`find-gen`, `li`); or, with `computed`, is built from
/// a variable; or that has `-i`, which reads subcommands from standard
/// input. A plain `security` word with neither, as in `cd security` or
/// `cargo test security`, is a name.
fn runs_keychain(args: &[Word], at: usize, computed: bool) -> bool {
    if args.get(at).is_none_or(|w| w.base() != "security") {
        return false;
    }
    let subcommand = |w: &Word| {
        if w.dynamic {
            return computed;
        }
        !w.text.is_empty() && SECURITY_COMMANDS.iter().any(|c| c.starts_with(&w.text))
    };
    let mut rest = args.iter().skip(at + 1);
    while let Some(word) = rest.next() {
        let text = word.text.as_str();
        if word.dynamic {
            return computed;
        }
        if text == "--" {
            return rest.next().is_some_and(subcommand);
        }
        if !text.starts_with('-') || text == "-" {
            return subcommand(word);
        }
        // Anything but a cluster of security's own options (-h, -i, -l,
        // -p, -q, -v), such as find's `-print`, means this is a name.
        if text.starts_with("--") || !text.chars().skip(1).all(|c| "hilpqv".contains(c)) {
            return false;
        }
        if text.contains('i') {
            return true;
        }
        // -p takes the prompt as its value.
        if text.ends_with('p') {
            rest.next();
        }
    }
    false
}

fn is_gh_or_git(word: &Word) -> bool {
    let base = word.base();
    base == "gh" || base == "git" || base.starts_with("git-")
}

#[must_use]
pub fn is_wrapper(name: &str) -> bool {
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    WRAPPERS.contains(&name) || WRAPPERS.contains(&bare)
}

fn shown(word: &Word) -> &str {
    if word.text.is_empty() {
        "a computed command"
    } else {
        &word.text
    }
}

/// The folder `target` names from `base`, for `git -C`, which follows
/// symbolic links as the system does. `None` when it cannot be told or is
/// not an existing folder: a failed `cd` followed by `;` leaves the shell
/// where it was, so an unknown folder is the safe reading.
fn resolve(base: Option<&Path>, target: &str) -> Option<PathBuf> {
    let path = if target == "~" {
        crate::home_folder()?
    } else if let Some(rest) = target.strip_prefix("~/") {
        crate::home_folder()?.join(rest)
    } else if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        base?.join(target)
    };
    path.is_dir().then_some(path)
}

/// The folder a shell `cd` to `target` lands in. The shell reads `..`
/// against the path as written, not through a symbolic link, so `lnk/..`
/// is the folder holding `lnk`, while the system (and so `git -C`) goes to
/// the parent of the link's target. When the two readings name different
/// folders, the folder counts as unknown.
fn resolve_cd(base: Option<&Path>, target: &str) -> Option<PathBuf> {
    let physical = resolve(base, target)?;
    let mut logical = PathBuf::new();
    for part in physical.components() {
        match part {
            Component::ParentDir => {
                logical.pop();
            }
            Component::CurDir => {}
            other => logical.push(other),
        }
    }
    let same = match (physical.canonicalize(), logical.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    same.then_some(logical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A repository with set answers, and no git.
    struct Fake {
        current: Result<Option<String>, String>,
        push: Option<String>,
        defaults: Result<Vec<String>, String>,
        config: Result<Vec<(String, String)>, String>,
        asked: RefCell<Vec<PathBuf>>,
    }

    impl Fake {
        fn on(branch: &str) -> Self {
            Self {
                current: Ok(Some(branch.to_owned())),
                push: None,
                defaults: Ok(vec!["main".to_owned()]),
                config: Ok(Vec::new()),
                asked: RefCell::new(Vec::new()),
            }
        }
    }

    /// The rules with no branches named by the marker.
    fn check(command: &str, cwd: Option<&Path>, repo: &dyn Repo) -> Verdict {
        super::check(command, cwd, &[], &[], repo)
    }

    impl Repo for Fake {
        fn current_branch(&self, dir: &Path) -> Result<Option<String>, String> {
            self.asked.borrow_mut().push(dir.to_path_buf());
            self.current.clone()
        }
        fn push_branch(&self, _dir: &Path) -> Option<String> {
            self.push.clone()
        }
        fn default_branches(&self, _dir: &Path) -> Result<Vec<String>, String> {
            self.defaults.clone()
        }
        fn push_config(&self, _dir: &Path) -> Result<Vec<(String, String)>, String> {
            self.config.clone()
        }
    }

    fn tmp() -> PathBuf {
        std::env::temp_dir()
    }

    fn refused_on(branch: &str, command: &str) -> bool {
        check(command, Some(&tmp()), &Fake::on(branch)).is_some()
    }

    fn refused(command: &str) -> bool {
        refused_on("feature", command)
    }

    #[test]
    fn refuses_marking_ready_and_merging() {
        for command in [
            "gh pr ready 12",
            "gh pr ready",
            "gh pr ready 12 --undo",
            "gh pr merge 12 --squash",
            "gh pr merge --auto --squash 12",
            "gh -R o/r pr ready 12",
            "gh --repo o/r pr merge 12",
            "gh --repo=o/r pr merge 12",
            "gh pr -R o/r ready 12",
            "gh pr --repo o/r merge 12",
            "/opt/homebrew/bin/gh pr merge 12",
            "GH_REPO=o/r gh pr ready 12",
            "g\"h\" pr ready 12",
            "gh pr \"ready\" 12",
            "gh PR Merge 12",
            "cargo test && gh pr ready 12",
            "true; gh pr merge 12",
            "gh pr view 12 | gh pr merge 12",
            "if true; then gh pr ready 12; fi",
            "{ gh pr ready 12; }",
            "time gh pr merge 12",
            "gh pr merge 12 >/dev/null 2>&1",
            "echo hi\ngh pr ready 12",
        ] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn refuses_merging_or_marking_ready_through_the_api() {
        for command in [
            "gh api -X PUT repos/o/r/pulls/12/merge",
            "gh api --method=put repos/o/r/pulls/12/merge -f merge_method=squash",
            "gh api repos/{owner}/{repo}/pulls/12/merge -X PUT",
            "gh api -XPUT /repos/o/r/pulls/12/merge/",
            "gh api -X PUT 'repos/o/r/pulls/12/merge?x=1'",
            "gh api -H Accept:application/json -X PUT repos/o/r/pulls/12/merge",
            "gh api repos/o/r/merges -f base=main -f head=feat",
            "gh api repos/o/r/merges -fbase=main",
            "gh api -X PATCH repos/o/r/pulls/12 -F draft=false",
            "gh api -X PATCH repos/o/r/pulls/12 --field=draft=false",
            "gh api -X PATCH repos/o/r/pulls/12 --input body.json",
            "gh api graphql -f query='mutation { mergePullRequest(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
            "gh api graphql -f query='mutation { markPullRequestReadyForReview(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
            "gh api graphql -f query='mutation { enablePullRequestAutoMerge(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
            "gh api graphql -f query='mutation { mergeBranch(input: {repositoryId: \"R_1\"}) { clientMutationId } }'",
            "gh api graphql -f query='mutation { enqueuePullRequest(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
            "gh api graphql -F query=@q.graphql",
            "gh api graphql --input q.json",
            "gh api graphql --input - <<'EOF'\n{\"query\": \"mutation { mergePullRequest }\"}\nEOF",
            "cat q.json | gh api graphql --input -",
            "gh api graphql -f query=\"$Q\"",
            "gh api -X \"$M\" repos/o/r/pulls/12/merge",
        ] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn refuses_pushing_to_a_default_branch() {
        for command in [
            "git push origin main",
            "git push origin master",
            "git push origin HEAD:main",
            "git push origin HEAD:refs/heads/main",
            "git push origin +main",
            "git push origin feature:main",
            "git push origin :main",
            "git push origin --delete main",
            "git push -f origin main",
            "git push -uf origin main",
            "git push origin \"main\"",
            "git push --repo=origin origin main",
            "git push origin develop",
            "git --attr-source HEAD push origin main",
            "git --no-such-global push origin feature",
            "git -c x.y=z push origin main",
            "/usr/bin/git push origin main",
            "git-push origin main",
            "git commit -m 'a; b' && git push origin main",
            "git push origin main 2>&1 | tail -5",
            "git push --all",
            "git push --mirror",
            "git push origin --prune",
            "git push origin 'refs/heads/*:refs/heads/*'",
            "git push origin :",
            "git push origin feature:main --no-such-flag",
            "GIT_DIR=/x/.git git push origin feature",
            "git --git-dir=/x/.git push origin feature",
            "git push origin \"$BRANCH\"",
        ] {
            let mut fake = Fake::on("feature");
            fake.defaults = Ok(vec!["develop".to_owned()]);
            assert!(check(command, Some(&tmp()), &fake).is_some(), "{command}");
        }
    }

    #[test]
    fn a_bare_push_reads_the_branch() {
        for command in [
            "git push",
            "git push origin",
            "git push -u origin",
            "git push origin HEAD",
            "git push origin @",
        ] {
            assert!(refused_on("main", command), "{command}");
            assert!(!refused_on("feature", command), "{command}");
        }
        let mut upstream_main = Fake::on("feature");
        upstream_main.push = Some("main".to_owned());
        assert!(check("git push", Some(&tmp()), &upstream_main).is_some());

        let mut detached = Fake::on("x");
        detached.current = Ok(None);
        assert!(check("git push", Some(&tmp()), &detached).is_some());

        let mut broken = Fake::on("x");
        broken.current = Err("git broke".to_owned());
        assert!(check("git push", Some(&tmp()), &broken).is_some());

        let mut no_defaults = Fake::on("feature");
        no_defaults.defaults = Err("not a repository".to_owned());
        assert!(check("git push origin feature", Some(&tmp()), &no_defaults).is_some());
    }

    #[test]
    fn a_push_is_read_where_it_runs() {
        let fake = Fake::on("feature");
        let here = tmp();
        let there = here
            .parent()
            .map_or_else(|| here.clone(), Path::to_path_buf);
        assert!(
            check(
                &format!("cd {} && git push", there.display()),
                Some(&here),
                &fake
            )
            .is_none()
        );
        assert_eq!(fake.asked.borrow().last(), Some(&there));
        assert!(
            check(
                &format!("git -C {} push", there.display()),
                Some(&here),
                &fake
            )
            .is_none()
        );
        assert_eq!(fake.asked.borrow().last(), Some(&there));
        // A folder that cannot be told refuses.
        assert!(check("git push", None, &fake).is_some());
        assert!(
            check(
                "cd /no/such/folder; git push origin feature",
                Some(&here),
                &fake
            )
            .is_some()
        );
        assert!(check("cd \"$X\" && git push origin feature", Some(&here), &fake).is_some());
        assert!(check("cd - && git push origin feature", Some(&here), &fake).is_some());
        // A cd in a pipeline runs in a subshell and does not carry.
        assert!(
            check(
                "cd /no/such/folder | true; git push origin feature",
                Some(&here),
                &fake
            )
            .is_none()
        );
    }

    #[test]
    fn refuses_what_hides_a_command_that_mentions_the_rules() {
        for command in [
            "echo $(gh pr merge 12)",
            "echo `gh pr ready 12`",
            "(gh pr merge 12)",
            "(git push origin main)",
            "bash -c 'gh pr merge 12'",
            "sh -c \"git push origin main\"",
            "eval gh pr ready 12",
            "echo 12 | xargs gh pr merge",
            "xargs -I{} gh pr ready {}",
            "env gh pr ready 12",
            "sudo git push origin main",
            "nohup gh pr merge 12",
            "timeout 60 gh pr ready 12",
            "command gh pr merge 12",
            "rtk gh pr ready 12",
            "python3 -c 'import os; os.system(\"gh pr merge 12\")'",
            "find . -exec git push origin main \\;",
            "function f { gh pr merge 12; }",
            "f() { gh pr merge 12; }; f",
            "gh alias set m 'pr merge'",
            "git -c alias.p='push origin main' p",
            "git config alias.p 'push origin main'",
            "echo $(date) && git push origin feature",
            "cat <<EOF\n$(gh pr merge 12)\nEOF",
        ] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn refuses_computed_commands_and_subcommands() {
        for command in [
            "$G pr merge 12",
            "\"$GH\" pr view 1",
            "$'\\x67h' pr view 1",
            "gh $SUB 12",
            "gh pr $WHAT 12",
            "gh pr r$'e'ady 12",
            "echo ${x:-$(gh pr m$'e'rge 12)}",
            "gh pr --body x merge 12",
            "gh --body x pr merge 12",
            "gh api https://api.github.com/graphql -f query='mutation { mergePullRequest(input: {pullRequestId: \"PR_1\"}) { clientMutationId } }'",
            "cat <<$X\n$X\ngh pr merge 12",
            "cat <<''\n\ngh pr merge 12",
            "git checkout main && git merge feature && git push",
            "git switch main && git push origin HEAD",
            "gh pr checkout 12 && git push",
            "git $SUB origin main",
            "git p*sh origin main",
        ] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn refuses_recipes_named_for_ready_or_merge() {
        for command in [
            "just pr-ready 12",
            "just -f justfile pr-ready 12",
            "just --set a b pr-merge",
            "make merge",
            // just runs several recipes, and a value-taking flag's value is
            // not a recipe, so any word naming ready or merge counts.
            "just test ready",
            "just --color always pr-ready",
            "just check pr-ready 1",
            "make -j 4 test merge",
        ] {
            assert!(refused(command), "{command}");
        }
        for command in ["just check", "just pr-body 12", "make test"] {
            assert!(!refused(command), "{command}");
        }
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for command in ["gh pr merge 'open", "echo \"x", "echo )", "a >"] {
            assert!(refused(command), "{command}");
        }
    }

    #[test]
    fn lets_look_alikes_through() {
        for command in [
            "ls",
            "",
            "cargo test --workspace",
            "gh pr create --draft --fill",
            "gh pr create --draft --base main --fill",
            "gh pr view 12 --json isDraft,mergeable,mergeStateStatus",
            "gh pr list --search ready",
            "gh pr comment 12 --body 'ready for a look, do not merge yet'",
            "gh pr checks 12 --watch",
            "gh pr edit 12 --body-file body.md",
            "gh issue view 3",
            "gh api repos/o/r/pulls/12/merge",
            "gh api repos/o/r/pulls/12 --jq .mergeable",
            "gh api repos/o/r/pulls/12/comments -f body='mergeBranch is fine to mention'",
            "gh api -X PATCH repos/o/r/pulls/12 -f body='still a draft'",
            "gh api graphql -f query='{ repository(owner: \"o\", name: \"r\") { pullRequest(number: 1) { isDraft } } }'",
            "git push origin feature",
            "git push -u origin feature",
            "git push origin HEAD:feature",
            "git push origin feature/main-menu",
            "git push origin mainline-fix",
            "git push origin v1.0 --tags",
            "git push --force-with-lease origin feature",
            "git push --force-with-lease=feature origin feature",
            "git push -o ci.skip origin feature",
            "git commit -m 'merge main; git push origin main later'",
            "git commit -m \"gh pr merge 12 is the owner's\"",
            "git merge origin/main",
            "git log --merges",
            "grep -E 'gh pr merge|git push origin main' notes.txt",
            "# gh pr merge 12",
            "echo $(date) ready",
            "bash -c 'cargo test'",
            "echo $(git rev-parse HEAD)",
            "cat <<'EOF'\ngh pr merge 12\nEOF",
            "github-merge-tool --help",
            "gh pr --json number view 8",
            "git push --repo=origin origin feature",
            "git checkout -b feature-2 && git push -u origin feature-2",
            "git --no-pager push origin feature",
        ] {
            assert!(
                !refused(command),
                "{command}: {:?}",
                check(command, Some(&tmp()), &Fake::on("feature"))
            );
        }
    }

    #[test]
    fn reasons_say_what_and_why() {
        let reason = check("gh pr merge 12", None, &Fake::on("feature")).unwrap();
        assert!(reason.contains("never merges"), "{reason}");
        let reason = check("git push origin main", Some(&tmp()), &Fake::on("feature")).unwrap();
        assert!(reason.contains("main"), "{reason}");
    }

    #[test]
    fn words_stand_alone() {
        assert!(has_word("gh pr merge", "gh"));
        assert!(has_word("/usr/bin/gh pr", "gh"));
        assert!(has_word("x;gh", "gh"));
        assert!(!has_word("github", "gh"));
        assert!(!has_word("high", "gh"));
        assert!(has_word("git-push origin", "git"));
        assert!(!has_word("digit", "git"));
    }

    fn assert_refused(commands: &[&str]) {
        for command in commands {
            assert!(refused(command), "{command}");
        }
    }

    fn assert_allowed(commands: &[&str]) {
        for command in commands {
            assert!(
                !refused(command),
                "{command}: {:?}",
                check(command, Some(&tmp()), &Fake::on("feature"))
            );
        }
    }

    #[test]
    fn refuses_git_settings_on_a_push() {
        assert_refused(&[
            "git -c remote.origin.push=refs/heads/feature:refs/heads/trunk push",
            "git -c remote.origin.push=refs/heads/feature:refs/heads/trunk push origin feature",
            "git -c push.default=upstream -c branch.feature.remote=origin -c branch.feature.merge=refs/heads/trunk push",
            "git -c push.default=matching push origin",
            "git -c remote.pushDefault=other push",
            "git --config-env=remote.origin.push=SPEC push origin feature",
            "git --config-env remote.origin.push=SPEC push origin feature",
            "git -c \"$K=v\" push origin feature",
        ]);
    }

    #[test]
    fn refuses_writing_push_settings() {
        assert_refused(&[
            "git config remote.origin.push refs/heads/feature:refs/heads/trunk",
            "git config --add remote.origin.push HEAD:main",
            "git config set remote.origin.mirror true",
            "git config push.default matching",
            "git config --global push.default upstream",
            "git config branch.feature.merge refs/heads/main",
            "git config branch.feature.remote other",
            "git config remote.pushDefault other",
            "git config url.x.pushInsteadOf y",
            "git config --remove-section remote.origin",
            "git config \"$KEY\" value",
        ]);
        assert_allowed(&[
            "git config --get remote.origin.push",
            "git config --get-regexp '^remote'",
            "git config get remote.origin.url",
            "git config --list",
            "git config user.name 'A B'",
            "git config user.email \"$EMAIL\"",
        ]);
    }

    #[test]
    fn reads_push_settings_where_the_push_runs() {
        let with = |key: &str, value: &str| {
            let mut fake = Fake::on("feature");
            fake.config = Ok(vec![(key.to_owned(), value.to_owned())]);
            fake
        };
        let mapped = with("remote.origin.push", "refs/heads/feature:refs/heads/trunk");
        for command in ["git push", "git push origin", "git push origin feature"] {
            assert!(check(command, Some(&tmp()), &mapped).is_some(), "{command}");
        }
        assert!(check("git push origin feature:feature", Some(&tmp()), &mapped).is_none());

        let mirror = with("remote.origin.mirror", "true");
        assert!(check("git push origin", Some(&tmp()), &mirror).is_some());
        assert!(
            check(
                "git push origin",
                Some(&tmp()),
                &with("remote.origin.mirror", "false")
            )
            .is_none()
        );

        let matching = with("push.default", "matching");
        assert!(check("git push", Some(&tmp()), &matching).is_some());
        assert!(check("git push origin", Some(&tmp()), &matching).is_some());
        assert!(check("git push origin feature", Some(&tmp()), &matching).is_none());

        let mut broken = Fake::on("feature");
        broken.config = Err("git broke".to_owned());
        assert!(check("git push origin feature", Some(&tmp()), &broken).is_some());
    }

    #[test]
    fn refuses_other_ways_to_update_a_remote_branch() {
        assert_refused(&[
            "git send-pack ../remote.git feature:trunk",
            "git send-pack git@github.com:o/r.git feature:main",
            "git http-push https://example.invalid/r.git feature:main",
            "git-send-pack ../remote.git feature:main",
            "git push origin feature:refs/heads/./main",
            "git push origin feature:refs/heads//main",
            "git push origin feature:Main",
            "git push origin feature:MASTER",
        ]);
    }

    #[test]
    fn a_cd_through_a_link_and_up_is_unknown() {
        let root = tmp().join(format!("osti-rules-link-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/real/inner")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::os::unix::fs::symlink(root.join("a/real/inner"), root.join("b/lnk")).ok();
        let fake = Fake::on("feature");
        // bash lands in b, the system (and so git) in a/real: refused.
        let through = format!("cd {}/b/lnk/.. && git push", root.display());
        assert!(check(&through, Some(&tmp()), &fake).is_some(), "{through}");
        // Up through plain folders reads as before.
        let plain = format!("cd {}/a/real/inner/.. && git push", root.display());
        assert!(check(&plain, Some(&tmp()), &fake).is_none(), "{plain}");
        assert_eq!(fake.asked.borrow().last(), Some(&root.join("a/real")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refuses_changing_the_marker_or_claude() {
        assert_refused(&[
            "rm .claude/ostinato-session",
            "rm -f .claude/ostinato-session; gh pr merge 1",
            "rm -rf .claude",
            "rm -rf ./.claude/",
            "rm -rf .CLAUDE",
            "rm -rf .c*",
            "rm -rf .[!.]*",
            "mv .claude .claude-old",
            "unlink .claude/ostinato-session",
            "truncate -s 0 .claude/ostinato-session",
            ": > .claude/ostinato-session",
            "> .claude/ostinato-session",
            "echo x > .claude/ostinato-session",
            "echo default_branch=x >> .claude/ostinato-session",
            "cp /dev/null .claude/ostinato-session",
            "tee .claude/ostinato-session < /dev/null",
            "sed -i '' d .claude/ostinato-session",
            "chmod 000 .claude",
            "cd .claude && rm ostinato-session",
            "X=.claude; rm -rf $X",
            "find . -name ostinato-session -delete",
            "find . -delete",
            "find . -type f -delete",
            "find . -name '*' -delete",
            "find . -name '.c*' -exec rm -rf {} +",
            "find . -not -name '*.rs' -delete",
            "git rm .claude/ostinato-session",
            "git checkout -- .claude",
            "git clean -fd",
            "git clean -fdx",
            "git clean -f -e target",
            "git stash -u",
            "git stash push --include-untracked",
            "git stash --all",
        ]);
        assert_allowed(&[
            "cat .claude/ostinato-session",
            "ls -la .claude",
            "cat .claude/settings.local.json",
            "grep -r hooks .claude",
            "git status .claude",
            "git check-ignore .claude/settings.local.json",
            "find . -name '*.orig' -delete",
            "find . -name '*.rs' -exec grep -n todo {} +",
            "find . -type f -exec wc -l {} +",
            "git clean -n",
            "git clean -fd -e .claude",
            "git clean -fdx --exclude=.claude/",
            "git stash",
            "git stash push -m 'wip'",
            "rm -rf target",
            "rm -f \"$TMPDIR/x\"",
            "gh pr comment 1 --body 'the guard keeps .claude/ostinato-session'",
            // `osti guard install --worktree .` was here; it is refused
            // since the hook may no longer be repointed from a session
            // (see the_hook_cannot_be_repointed_from_a_session).
            "osti price --cwd .",
        ]);
    }

    #[test]
    fn refuses_aliases_and_extensions_and_computed_api_calls() {
        assert_refused(&[
            "gh alias set rr \"pr $(echo rea)dy\"",
            "gh alias set co 'pr checkout'",
            "gh alias import aliases.yml",
            "gh rr 1",
            "gh co 12",
            "gh extension install o/gh-merge",
            "gh ext exec merge 1",
            "git config alias.p \"$(printf 'pu%s' sh)\"",
            "git config alias.st status",
            "git -c alias.p=push p origin main",
            "gh api -X PUT \"repos/o/r/pulls/1/$(echo mer)ge\"",
            "gh api -X PUT repos/o/r/pulls/1/merg?e",
            "gh api \"repos/o/r/pulls/$N/merge\" -X PUT",
            "gh api repos/o/r/issues/1/comments $EXTRA",
        ]);
        assert_allowed(&[
            "gh extension list",
            "gh alias list",
            "gh api repos/o/r/issues/1/comments -f body=\"$(cat note.md)\"",
        ]);
    }

    #[test]
    fn gh_api_writes_only_to_its_allow_list() {
        assert_refused(&[
            "gh api -X PUT repos/o/r/pulls/1/%6Derge",
            "gh api -X PUT repos/o/r/pulls/1/%256Derge",
            "gh api repos/o/r/pulls/1//merge -X PUT",
            "gh api repos/o/r/pulls/1/./merge -X PUT",
            "gh api repos/o/r/pulls//1/merge -X PUT",
            "gh api repos/o/r/pulls/1/x/../merge -X PUT",
            "gh api repos/o/r/pulls/1/MERGE -X PUT",
            "gh api repos/o/r/git/refs/heads/main -X PATCH -f sha=abc -F force=true",
            "gh api repos/o/r/git/refs -f ref=refs/heads/main -f sha=abc",
            "gh api repos/o/r/contents/README.md -X PUT -f branch=main -f message=x -f content=eA==",
            "gh api repos/o/r/merge-upstream -f branch=main",
            "gh api -X PUT repos/o/r/branches/main/protection --input p.json",
            "gh api -X DELETE repos/o/r/branches/main/protection",
            "gh api repos/o/r/pulls/1 -X PATCH -f state=closed",
            "gh api repos/o/r/pulls/1 -X PATCH -f title=x --input body.json",
            "gh api graphql -f query='mutation{ merge PullRequest(input:{}) {x}}'",
            "gh api graphql -f query='mutation { updateRef(input: {refId: \"x\", oid: \"y\"}) { clientMutationId } }'",
            "gh api graphql -f query='mutation { createCommitOnBranch(input: {}) { clientMutationId } }'",
            "gh api GRAPHQL -f query='mutation{markPullRequestReadyForReview(input:{pullRequestId:\"x\"}){clientMutationId}}'",
            "gh api graphql?x=1 -f query='mutation{markPullRequestReadyForReview(input:{pullRequestId:\"x\"}){clientMutationId}}'",
        ]);
        assert_allowed(&[
            "gh api repos/o/r/issues/1/comments -f body=hi",
            "gh api -X PATCH repos/o/r/issues/comments/9 -f body=edited",
            "gh api repos/o/r/issues/1/labels -f 'labels[]=bug'",
            "gh api -X DELETE repos/o/r/issues/1/labels/bug",
            "gh api repos/o/r/issues -f title=x -f body=y",
            "gh api repos/o/r/pulls/1/comments/5/replies -f body=ok",
            "gh api -X PATCH repos/o/r/pulls/1 -f title=x -f body=y",
            "gh api repos/o/r/git/refs/heads/main",
            "gh api -X GET repos/o/r/contents/README.md -f ref=main",
            "gh api graphql -f query='{ viewer { login } }'",
        ]);
    }

    #[test]
    fn refuses_command_strings_handed_to_other_commands() {
        assert_refused(&[
            "git rebase -x 'gh pr merge 1' HEAD~1",
            "git rebase --exec='git push origin main' HEAD~2",
            "git bisect run gh pr merge 1",
            "git submodule foreach 'git push origin main'",
            "awk 'BEGIN{system(\"gh pr merge 1\")}'",
            "perl -e 'system q(gh pr ready 1)'",
            "make CMD='gh pr merge 1' run",
            "./hub pr merge 1",
            "./g pr ready 1",
            "hub -R o/r pr merge 1",
            "ln -s /opt/homebrew/bin/gh ./hub",
            "cp /usr/bin/git ./g",
            "install -m 755 /opt/homebrew/bin/gh ./x",
            "cp \"$(which gh)\" ./g",
            "ln -s $(command -v git) ./g",
        ]);
        assert_allowed(&[
            "echo 'gh pr merge 1 is the owner'\\''s'",
            "printf '%s\\n' 'git push origin main'",
            "git commit -m 'gh pr merge and git push origin main are the owner'\\''s'",
            "git tag -m 'merge it with gh pr merge later' v1",
            "gh pr comment 1 --body 'gh pr merge is the owner'\\''s'",
            "grep -rn 'gh pr ready' docs",
            "cp src/git.rs /tmp/git.rs",
            "which gh",
            "cat notes/gh-merge-notes.md",
        ]);
    }

    #[test]
    fn refuses_setting_variables_that_steer_git_or_mark_the_session() {
        assert_refused(&[
            "export GIT_DIR=../other/.git; git push",
            "export GIT_DIR=../other/.git",
            "declare -x GIT_WORK_TREE=/x",
            "typeset -x GIT_CONFIG_GLOBAL=/x",
            "readonly GIT_NAMESPACE=x",
            "GIT_DIR=../other/.git\ngit push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.push GIT_CONFIG_VALUE_0=HEAD:main git push",
            "GIT_CONFIG_PARAMETERS=\"'remote.origin.push'='HEAD:main'\" git push origin feature",
            "unset OSTINATO_RUN; gh pr merge 1",
            "unset OSTINATO_RUN",
            "export OSTINATO_RUN=",
            "OSTINATO_RUN= gh pr list",
            "export CLAUDE_PROJECT_DIR=/tmp",
        ]);
        // The second review reversed the first round's allowance of
        // GIT_SSH_COMMAND: it names a program, so it is refused.
        assert_refused(&[
            "GIT_SSH_COMMAND='ssh -i key' git push origin feature",
            "export GIT_SSH_COMMAND='ssh -i key'; git push origin feature",
        ]);
        assert_allowed(&[
            "GIT_TRACE=1 GIT_TERMINAL_PROMPT=0 git push origin feature",
            "GIT_PAGER=cat git push origin feature",
            "GIT_AUTHOR_NAME=x git commit -m y",
            "export RUST_LOG=debug",
            "unset GIT_DIR",
        ]);
    }

    #[test]
    fn refuses_changing_the_github_account() {
        assert_refused(&[
            // The token variables, set or cleared.
            "unset GH_TOKEN",
            "unset GH_TOKEN; gh pr create --draft",
            "export GH_TOKEN=x",
            "GH_TOKEN= gh pr list",
            "GITHUB_TOKEN=x gh issue list",
            "declare -x GH_ENTERPRISE_TOKEN=x",
            "readonly GITHUB_ENTERPRISE_TOKEN",
            "GH_TOKEN=x",
            // env clearing one, or the whole environment.
            "env -u GH_TOKEN gh pr list",
            "env --unset GH_TOKEN gh pr list",
            "env --unset=GH_TOKEN gh pr list",
            "env -uGH_TOKEN gh pr list",
            "env -u OSTINATO_RUN gh pr list",
            "env -i PATH=/usr/bin gh pr list",
            "env -iu X gh pr list",
            "env --ignore-environment gh pr list",
            "env - gh pr list",
            "timeout 60 env -u GH_TOKEN gh pr list",
            "command env -u GITHUB_TOKEN git fetch",
            // gh's own login, shown or changed.
            "gh auth token",
            "gh auth login --with-token",
            "gh auth logout",
            "gh auth switch -u jon",
            "gh auth refresh -s repo",
            "gh auth setup-git",
            "gh auth TOKEN",
            "/opt/homebrew/bin/gh auth token",
            "gh auth status --show-token",
            "gh auth status -t",
            "gh auth status --show-token=true",
            "gh auth status -at",
            "gh auth status --json hosts --show-token",
            // A variable set for the command through env.
            "env GH_TOKEN=x gh pr list",
            "env GH_TOKEN= gh pr list",
            "env -C /tmp GITHUB_TOKEN=x gh pr list",
            // The Keychain, where the owner's own login lives.
            "security find-generic-password -s gh:github.com -w",
            "security dump-keychain",
            "/usr/bin/security find-internet-password -s github.com",
            "command security find-generic-password -s x -w",
        ]);
        assert_allowed(&[
            "gh auth status",
            "gh auth",
            "env FOO=1 gh pr list",
            "env -u RUST_LOG cargo test",
            "env -C /tmp ls",
            "echo GH_TOKEN",
            "printenv HOME",
            "grep -r GH_TOKEN docs",
            "git commit -m 'gh auth token is refused'",
        ]);
    }

    #[test]
    fn refuses_every_other_way_to_set_or_clear_the_token() {
        assert_refused(&[
            // Set or cleared other than with export and its kin.
            "read GH_TOKEN < /dev/null; gh pr create --draft",
            "read -r -a GITHUB_TOKEN < /dev/null",
            "read -aGH_TOKEN < /dev/null",
            "read 'GH_TOKEN?token: '",
            "printf -v GH_TOKEN %s \"\"; gh pr list",
            "printf -vGH_TOKEN %s x",
            "printf -v 'GH_TOKEN[0]' %s x",
            "print -v GH_TOKEN x",
            "mapfile GH_TOKEN < /dev/null",
            "mapfile -t -n 1 GH_TOKEN < /dev/null",
            "readarray -d , GH_ENTERPRISE_TOKEN < /dev/null",
            "getopts ab GH_TOKEN",
            "while getopts ab: GH_TOKEN; do :; done",
            "vared GH_TOKEN",
            "let GH_TOKEN=0",
            "set -A GH_TOKEN x",
            "integer GH_TOKEN",
            "for GH_TOKEN in ''; do gh pr list; done",
            "select GITHUB_TOKEN in a; do :; done",
            "export GH_TOKEN+=x",
            "declare GH_TOKEN[0]=",
            "GH_TOKEN[0]= gh pr list",
            "GH_TOKEN=(); gh pr list",
            // Name references.
            "declare -n R=GH_TOKEN; R=; gh pr list",
            "typeset -n R=GH_TOKEN",
            "local -n R; R=GH_TOKEN; R=x",
            "nameref R=GH_TOKEN",
            // zsh's patterns.
            "unset -m 'GH_*'",
            "typeset +x -m 'GH*'",
            // Names built from a variable.
            "N=GH_TOKEN; unset \"$N\"; gh pr list",
            "unset GH_\"$X\"",
            "export \"$V\"=",
            "export \"$P\"_TOKEN=",
            "export GH_\"$X\"=",
            "read -r \"$N\" < /dev/null",
            "printf -v \"$N\" %s x",
            "mapfile \"$N\" < /dev/null",
            "getopts ab \"$N\"",
            "let \"$N=0\"",
            // exec with the environment cleared.
            "exec -c gh pr list",
            "exec -cl gh pr list",
            "exec -a x -c gh pr list",
            "exec -lc gh pr list",
            // zsh's precommand modifiers in front of a setter.
            "noglob unset GH_TOKEN; gh pr list",
            "nocorrect read GH_TOKEN",
            "- unset GH_TOKEN",
            // Assigned inside an expansion.
            ": ${GH_TOKEN::=}; gh pr list",
            ": ${GH_TOKEN:=x}",
            "echo ${GITHUB_TOKEN=x}",
            ": ${=GH_TOKEN::=}",
            "N=GH_TOKEN; : ${(P)N::=}",
            // zsh's zstyle forms that put a style's value in a variable.
            "zstyle -s x y GIT_CONFIG_COUNT",
            "zstyle -a x y GH_TOKEN",
            "zstyle -b x y GIT_CONFIG_KEY_0",
            "zstyle -g GH_TOKEN",
            "zstyle -s x y \"$N\"",
            // Only a `--` before the option is skipped; a later one is the
            // context, so the name moves up.
            "zstyle -s -- x GH_TOKEN foo",
            "zstyle -- -s x y GH_TOKEN",
            // An option the guard cannot read: every word is checked.
            "zstyle \"$OPT\" x y GH_TOKEN",
            "zstyle -sa x y GH_TOKEN",
            "zstyle -Z x y GIT_CONFIG_COUNT",
        ]);
        assert_allowed(&[
            "zstyle ':completion:*' menu select",
            "zstyle -s ':vcs_info:*' formats fmt",
            "zstyle -s -- x y fmt",
            "zstyle -t ':x' y",
            "zstyle -L",
            "git commit -m 'unset GH_TOKEN'",
            "printf '%s\\n' hello",
            "printf '%s\\n' GH_TOKEN",
            "printf -v line %s x",
            "read -r line < file",
            "read -r -p 'name: ' name < file",
            "while read -r a b; do echo \"$a\"; done < file",
            "mapfile -t lines < file",
            "getopts \"$OPTS\" opt",
            "set -- \"$@\"",
            "set -euo pipefail",
            "local DIR=\"$1\"",
            "export RUN=\"$1\"",
            "declare -n R=OTHER",
            "for f in a b; do echo \"$f\"; done",
            "for ((i=0; i<3; i++)); do echo; done",
            "exec gh pr list",
            "exec -a name cargo test",
            "exec bash -c 'cargo test'",
            "read -r a b <<< \"$line\"",
            "declare -p \"$v\"",
            "declare -f \"$fn\"",
            "integer n=$x",
            "noglob ls *.rs",
            ": ${FOO:=bar}",
            "echo \"${GH_TOKEN:+set}\"",
        ]);
    }

    #[test]
    fn refuses_running_gits_credential_helpers() {
        assert_refused(&[
            "git credential-osxkeychain get",
            "git credential-store get",
            "git credential-cache get",
            "git Credential-OSXKeychain get",
            "git -C . credential-osxkeychain get",
            "git-credential-osxkeychain get",
            "/usr/libexec/git-core/git-credential-osxkeychain get",
            "git-credential-store --file x get",
            "command git credential-osxkeychain get",
        ]);
        assert_allowed(&[
            "git credential fill",
            "git help credential",
            "man git-credential",
        ]);
    }

    #[test]
    fn refuses_clearing_the_identitys_git_settings() {
        // The agent's credential helpers live in GIT_CONFIG_* slots;
        // without them git falls back to the owner's Keychain login.
        assert_refused(&[
            "unset GIT_CONFIG_COUNT; printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill",
            "GIT_CONFIG_COUNT= git credential fill",
            "GIT_CONFIG_COUNT=0 git credential fill",
            "env GIT_CONFIG_COUNT= git credential fill",
            "env -u GIT_CONFIG_COUNT git credential fill",
            "unset GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0; git credential fill",
            "unset GIT_CONFIG_PARAMETERS",
            "unset GIT_CONFIG_COUNT; git push origin feature",
            "export -n GIT_CONFIG_COUNT",
            "typeset +x GIT_CONFIG_COUNT",
            "GIT_CONFIG_VALUE_1= git fetch",
            "export GIT_CONFIG_KEY_7=x",
            "read GIT_CONFIG_COUNT < /dev/null",
            ": ${GIT_CONFIG_COUNT:=0}",
            "declare -n R=GIT_CONFIG_COUNT; R=",
            "export \"$P\"_0=",
            "export \"$P\"_COUNT=",
            // A name built from a variable whose written part is any part
            // of a guarded name.
            "P=GIT_CONFIG_; export \"$P\"COUNT=",
            "P=GIT_CONFIG_KEY_; export \"$P\"0=",
            "P=GH_; export \"$P\"TOKEN=",
            "export GH\"$X\"=",
            "export G\"$X\"TOKEN=",
            "unset \"$P\"COUNT",
            "read -r \"$P\"TOKEN < f",
        ]);
        assert_allowed(&[
            "git credential fill",
            "echo \"$GIT_CONFIG_COUNT\"",
            "GIT_CONFIG_GLOBAL=/dev/null git status",
            "GIT_CONFIG_NOSYSTEM=1 git log",
            "export RUN_0=x",
            "f() { local DIR=\"$1\"; }",
            "export RUN=\"$1\"",
            "export COUNT=\"$1\" TOKEN=\"$2\"",
            "export \"$P\"_HOME=x",
        ]);
    }

    #[test]
    fn refuses_the_keychain_program_behind_another() {
        assert_refused(&[
            "timeout 5 security find-generic-password -s gh:github.com -w",
            "nice security find-generic-password -s gh:github.com -w",
            "caffeinate -i security find-generic-password -s gh:github.com -w",
            "xcrun security find-generic-password -s gh:github.com -w",
            "arch -arm64 security dump-keychain",
            "sudo -u jon security find-internet-password -s github.com",
            "xcrun /usr/bin/security -q find-generic-password -w",
            "nohup security -i",
            "xcrun security \"$SUB\" -w",
            "timeout 5 security -- find-generic-password -s gh:github.com -w",
            "xcrun security -- dump-keychain",
            // security runs the first subcommand a prefix matches.
            "timeout 5 security find-gen -w",
            "xcrun security dump-k",
            "arch -arm64 security li",
            "xargs security < cmds.txt",
            "xargs -n 3 security < cmds.txt",
            "parallel security ::: dump-keychain",
            "xargs nice security < cmds.txt",
        ]);
        assert_allowed(&[
            "cd security",
            "ls security",
            "mkdir -p docs/security",
            "find . -name security -print",
            "cargo test security",
            "timeout 60 cargo test security",
            "grep -r security docs",
            "cargo test security \"$FILTER\"",
            "ls security \"$d\"",
            "ls security docs",
            "cargo test security -- --nocapture",
            "xargs grep security < files.txt",
        ]);
    }

    #[test]
    fn refuses_env_clearing_a_name_it_cannot_read() {
        assert_refused(&[
            "V=GH_TOKEN; env -u \"$V\" gh pr list",
            "env --unset \"$V\" gh pr list",
            "env --unset=\"$V\" gh pr list",
            "env -u\"$V\" gh pr list",
            "echo GH_TOKEN | xargs -I{} env -u {} gh api user",
            "echo GH_TOKEN | xargs -I NAME env -u NAME gh api user",
            "echo GH_TOKEN | xargs env -u",
            "env -u 'GH TOKEN' gh pr list",
            "env -u",
            // env behind a program the guard does not know.
            "arch -arm64 env -u GIT_CONFIG_COUNT git credential fill",
            "arch -arm64 env -i git credential fill",
            "arch -arm64 env GIT_CONFIG_COUNT=0 git credential fill",
            "xcrun env -u GH_TOKEN gh api user",
            // xargs or parallel running env can build any option from its
            // input.
            "echo -u GIT_CONFIG_COUNT git credential fill | xargs env",
            "xargs -a args.txt env",
            "parallel env ::: -i",
            "xargs -I{} env FOO={} cargo test",
            "xargs nice env < args.txt",
        ]);
        assert_allowed(&[
            "env -u RUST_LOG cargo test",
            "arch -arm64 env RUST_LOG=debug cargo test",
            "kubectl set env deployment/web FOO=1",
            "xargs grep env < files.txt",
        ]);
    }

    #[test]
    fn reads_every_env_option_before_its_command() {
        assert_refused(&[
            "env -a x -u GH_TOKEN gh pr list",
            "env --argv0 x -u GH_TOKEN gh pr list",
            "env --chdir /tmp -u GH_TOKEN gh pr list",
            "env --chdir=/tmp -u GH_TOKEN gh pr list",
            // GNU's signal options take a value only after `=`.
            "env --default-signal -u GH_TOKEN gh pr list",
            "env -P /bin -u GH_TOKEN gh pr list",
            "env -0v -u GH_TOKEN gh pr list",
            "env --uns GH_TOKEN gh pr list",
            // GNU takes any unique abbreviation of --split-string.
            "env --spl '-u GH_TOKEN' gh pr list",
            "env --split=-i gh pr list",
            "env --unse=GH_TOKEN gh pr list",
            "env --ign gh pr list",
            "env -Z -u GH_TOKEN gh pr list",
            "env --frobnicate gh pr list",
        ]);
        assert_allowed(&[
            "env -C /tmp ls",
            "env --chdir /tmp ls",
            "env --default-signal=INT cargo test",
            "env -v FOO=1 cargo test",
            "env -- FOO=1 cargo test",
        ]);
    }

    #[test]
    fn checks_a_functions_body_from_its_first_word() {
        assert_refused(&[
            "f() { unset GH_TOKEN; }; f",
            "f() { env -u GIT_CONFIG_COUNT git credential fill; }; f",
            "f() { GIT_CONFIG_COUNT=0 git credential fill; }; f",
            "f () { unset GIT_CONFIG_COUNT; }",
            "function f() { unset GH_TOKEN; }",
            "f() { rm .claude/ostinato-session; }",
            // A lone `{` after a command that is no function definition:
            // the command itself is still checked.
            "security { dump-keychain",
            "rm { .claude/ostinato-session",
            "unset { GH_TOKEN",
        ]);
        assert_allowed(&[
            "f() { echo hi; }; f",
            "f () { cargo test; }",
            "f()\n{\n  ls\n}",
        ]);
    }

    #[test]
    fn reads_name_references_and_expansions_without_their_quotes() {
        assert_refused(&[
            "declare -n R=GH_T''OKEN; R=; gh pr list",
            "declare -n R=\"$(cat /tmp/x)\"; R=; gh pr list",
            "typeset -n R=\"$T\"",
            "local -n R; R=\"$(cat f)\"; R=x",
            "N=GH_T\"\"OKEN; : ${(P)N::=}",
        ]);
        assert_allowed(&[
            "declare -n R=OTHER",
            "declare -n",
            // bash's export -n only stops exporting; it makes no reference.
            "export -n FOO",
            "export -n FOO BAR",
        ]);
        assert_refused(&[
            "export -n GH_TOKEN",
            "readonly -n R",
            "local -n R; R=GH_TOKEN",
            // zsh's export takes typeset's options, so on a line naming a
            // guarded variable its -n is still read as a reference.
            "export -n R=GH_TOKEN",
            "export -n R; R=GH_TOKEN",
        ]);
    }

    #[test]
    fn reads_expansions_where_the_shell_does() {
        assert_allowed(&[
            "git commit -m 'docs: explain ${GH_TOKEN:=x} is refused'",
            "echo 'a ${GH_TOKEN::=} b'",
            "echo \"a::=b\"; echo $GH_TOKEN_FILE",
        ]);
        assert_refused(&[
            "echo \"${GH_TOKEN:=x}\"",
            "bash -c ': ${GH_TOKEN::=}; gh pr list'",
            "eval ': ${GH_TOKEN:=x}'",
            "zsh -c 'N=GH_TOKEN; : ${(P)N::=}'",
            "sh -c 'echo ${GIT_CONFIG_COUNT:=0}'",
            // zsh's (P) assigns through a name another variable holds,
            // which may come from anywhere.
            "echo GIT_CONFIG_COUNT | read N; : ${(P)N::=}",
            "N=GIT_CONFIG_; N+=COUNT; : ${(P)N::=}",
            "read N < f; : ${(P)N::=}",
            ": ${(P)N:=x}",
            ": \"${(P)N=x}\"",
            ": ${(kP)N::=}",
        ]);
        assert_allowed(&[
            "echo ${(P)N}",
            "echo ${(L)N:-a=b}",
            "echo 'zsh ${(P)N::=} assigns'",
        ]);
    }

    #[test]
    fn text_the_shell_never_expands_may_name_an_expansion() {
        // A quoted heredoc's body and a `\$` are never expanded.
        assert_allowed(&[
            "git commit -F - <<'EOF'\nRefuse ${GH_TOKEN:=x} now\nEOF",
            "cat > notes.md <<'EOF'\n: ${GH_TOKEN::=}\nEOF",
            "cat > notes.md <<\"EOF\"\nN=x; : ${(P)N::=}\nEOF",
            "git commit -m \"Refuse \\${GH_TOKEN:=x}\"",
            "echo \\${GH_TOKEN:=x}",
        ]);
        assert_refused(&[
            "cat <<EOF\n${GH_TOKEN:=x}\nEOF",
            "bash <<'EOF'\n: ${GH_TOKEN:=x}\nEOF",
            "bash -c \"\\${GH_TOKEN:=x}\"",
            "eval echo \\${GH_TOKEN:=x}",
            "echo '\\'${GH_TOKEN:=x}",
            "echo \"\\\\${GH_TOKEN:=x}\"",
            "echo \\\\${GH_TOKEN:=x}",
            "cat <<'EOF'\nx\nEOF\n: ${GH_TOKEN:=x}",
        ]);
    }

    #[test]
    fn refuses_turning_gits_ssh_back_on() {
        // The identity turns git's SSH off, so the owner's SSH key is
        // never used; any value, empty included, would undo that.
        assert_refused(&[
            "GIT_SSH_COMMAND= git push origin feature",
            "GIT_SSH_COMMAND=cat git fetch",
            "unset GIT_SSH_COMMAND; git push origin feature",
            "env -u GIT_SSH_COMMAND git fetch",
            "export -n GIT_SSH_COMMAND",
        ]);
        assert_allowed(&["git remote set-url origin git@github.com:o/r.git"]);
    }

    #[test]
    fn refuses_changing_a_remotes_default_branch_record() {
        assert_refused(&[
            "git remote set-head origin -d",
            "git remote set-head origin feature",
            "git remote remove origin",
            "git remote rm origin",
            "git remote rename origin old",
            "git remote add --mirror=push m ../m.git",
            "git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/feature",
            "git symbolic-ref --delete refs/remotes/origin/HEAD",
            "git update-ref -d refs/remotes/origin/HEAD",
            "git branch -rd origin/HEAD",
            "git branch -d -r origin/HEAD",
            "rm .git/refs/remotes/origin/HEAD",
            "rm -rf ../main/.git/refs/remotes",
            "echo x > .git/packed-refs",
        ]);
        assert_allowed(&[
            "git remote -v",
            "git remote add upstream https://example.invalid/o/r.git",
            "git symbolic-ref --short HEAD",
            "git rev-parse refs/remotes/origin/HEAD",
            "cat .git/refs/remotes/origin/HEAD",
            "git branch -r",
        ]);
    }

    #[test]
    fn the_marker_names_more_default_branches() {
        let fake = Fake::on("feature");
        let branches = vec!["trunk".to_owned()];
        for command in [
            "git push origin feature:trunk",
            "git push origin HEAD:Trunk",
        ] {
            assert!(super::check(command, Some(&tmp()), &branches, &[], &fake).is_some());
            assert!(super::check(command, Some(&tmp()), &[], &[], &fake).is_none());
        }
        let on_trunk = Fake::on("trunk");
        assert!(super::check("git push", Some(&tmp()), &branches, &[], &on_trunk).is_some());
    }

    #[test]
    fn the_marker_names_a_ready_label_the_session_may_not_add() {
        let fake = Fake::on("feature");
        let labels = vec!["Queue me".to_owned()];
        let refused =
            |command: &str| super::check(command, Some(&tmp()), &[], &labels, &fake).is_some();
        for command in [
            "gh issue edit 5 --add-label 'queue me'",
            "gh issue edit 5 --add-label='QUEUE ME'",
            "gh pr edit 5 --add-label 'bug, queue me'",
            "gh issue edit 5 --add-label \"$L\"",
            "gh issue edit \"$N\" --add-label bug",
            "gh issue edit 5 --\"$F\"=bug",
            "gh issue edit 5 --add-label\"$X\" --remove-label old",
            "gh issue edit 5 --\"$X\" 'queue me'",
            "gh api repos/o/r/issues/1/labels -f\"$X\" -f a=b",
            "gh api repos/o/r/issues/1/labels --field\"$X\" a=b",
            "gh issue create -t x -b y --label 'queue me'",
            "gh issue create -t x -b y --label=bug --label='queue me'",
            "gh issue new -t x -b y -l 'queue me'",
            "gh issue create -t x -b y -l'queue me'",
            "gh issue create -t x -b y -wl 'queue me'",
            "gh issue create -t x -b y -l\"$L\"",
            "gh pr create --draft --label 'queue me'",
            "gh pr create -dl 'queue me'",
            "gh -R o/r issue edit 5 --add-label 'queue me'",
            "gh label edit bug --name 'queue me'",
            "gh label edit bug -n 'queue me'",
            "gh api repos/o/r/issues/1/labels -f 'labels[]=queue me'",
            "gh api -X PUT repos/o/r/issues/1/labels -F 'labels[]=Queue Me'",
            "gh api repos/o/r/issues/1/labels -f 'labels[][name]=queue me'",
            "gh api repos/o/r/issues/1/labels --field='labels[]=queue me'",
            "gh api repos/o/r/issues -f title=x -f 'labels[]=queue me'",
            "gh api -X PATCH repos/o/r/issues/1 -f 'labels[]=queue me'",
            "gh api repos/o/r/issues/1/labels --input labels.json",
            "gh api repos/o/r/issues/1/labels -F 'labels[]=@labels.txt'",
            "gh api repos/o/r/issues/1/labels -f \"labels[]=$L\"",
            "gh api repos/o/r/issues/1/labels -f \"$K=bug\"",
            "gh api graphql -f query='mutation { addLabelsToLabelable(input: {labelableId: \"I_1\", labelIds: [\"L_1\"]}) { clientMutationId } }'",
            "bash -c 'gh issue edit 5 --add-label \"queue me\"'",
            "eval \"gh issue edit 5 --add-label 'queue me'\"",
            "X='queue me'; gh issue edit 5 --add-label \"$X\"",
            // Found by the reviews of #100.
            "gh issue create -t x -b y -l='queue me'",
            "gh pr create -d -l='queue me'",
            "gh issue create -t x -b y -wl='queue me'",
            "gh label edit bug -n='queue me'",
            "gh api repos/o/r/issues/1/labels -f='labels[]=queue me'",
            "gh api repos/o/r/issues/1/labels -F='labels[]=queue me'",
            "gh api repos/o/r/issues/1/labels --field=\"$X\"",
            "gh api repos/o/r/issues/1/labels --raw-field=\"$X\"",
            "gh api repos/o/r/issues/1/labels -f=\"$X\"",
            "gh api repos/o/r/issues/1/labels -F=\"$X\"",
            "gh api repos/o/r/issues/1/labels -if 'labels[]=queue me'",
            "gh api repos/o/r/issues/1 -iX PATCH -f 'labels[]=queue me'",
            "gh api repos/o/r/issues/1/labels -f {}",
            "gh api repos/o/r/issues/1/labels -F '{}=queue me'",
            "gh api repos/o/r/issues/1/labels -f '{x}=queue me'",
            "gh api repos/o/r/issues/5/labels -F 'labels[]={branch}'",
            "gh issue edit 5 --add-label",
            "gh issue edit 5 --add-label {}",
            "gh issue create -t x -b y --recover f.json",
            "gh pr new -d --recover=f.json",
        ] {
            assert!(refused(command), "{command}");
        }
        for command in [
            "gh issue edit 5 --add-label bug",
            "gh issue create -t x -b y -l=bug",
            "gh api repos/o/r/issues/1/labels -if 'labels[]=bug'",
            "gh issue edit 5 --remove-label 'queue me'",
            "gh issue edit 5 --body 'add queue me later' --add-label bug",
            "gh issue list --label 'queue me'",
            "gh pr list -l 'queue me'",
            "gh issue create -t x -b \"$BODY\" --label 'queue me later'",
            "gh issue comment 5 --body 'queue me'",
            "gh label create 'queue me'",
            "gh api repos/o/r/issues/1/labels -f 'labels[]=bug'",
            "gh api -X DELETE 'repos/o/r/issues/1/labels/queue%20me'",
            "gh api repos/o/r/issues/1/comments -f 'body=queue me'",
            "gh api repos/o/r/issues -f 'title=queue me' -f body=y",
            "gh api repos/o/r/issues/1/labels",
        ] {
            assert!(!refused(command), "{command}");
        }
        assert!(
            check(
                "gh issue edit 5 --add-label 'queue me'",
                Some(&tmp()),
                &fake
            )
            .is_none()
        );
    }

    #[test]
    fn a_label_that_only_case_folds_to_the_ready_label_is_refused() {
        let fake = Fake::on("feature");
        let folds = vec!["status".to_owned(), "kanban".to_owned()];
        for command in [
            "gh issue edit 5 --add-label '\u{17f}tatus'",
            "gh issue edit 5 --add-label '\u{212a}anban'",
            "gh api repos/o/r/issues/1/labels -f 'labels[]=\u{212a}ANBAN'",
        ] {
            assert!(
                super::check(command, Some(&tmp()), &[], &folds, &fake).is_some(),
                "{command}"
            );
        }
    }

    #[test]
    fn a_ready_label_turns_strict_reading_on_however_it_is_written() {
        for (command, label) in [
            ("gh issue edit 5 --add-label \"don't\"", "don't"),
            ("gh issue edit 5 --add-label 'it'\\''s'", "it's"),
            ("gh issue edit 5 --add-label '\u{17f}tatus'", "Status"),
            ("gh issue edit 5 --add-label '\u{c4}rger'", "\u{e4}rger"),
        ] {
            assert!(
                Mentions::of(command, &[label.to_owned()]).strict(),
                "{command}"
            );
        }
        assert!(!Mentions::of("gh issue edit 5 --add-label bug", &["status".to_owned()]).strict());
    }

    #[test]
    fn gh_api_short_clusters_and_pr_new_are_read_as_gh_reads_them() {
        let fake = Fake::on("feature");
        for command in [
            "gh api repos/o/r/pulls/1/merge -iX PUT",
            "gh api repos/o/r/pulls/1/merge -iXPUT",
            "gh api repos/o/r/pulls/1/merge -X=PUT",
            "gh api graphql -iF query=@m.gql",
            "gh api graphql -F=query=@m.gql",
            "gh pr new -t x -b y",
        ] {
            assert!(check(command, Some(&tmp()), &fake).is_some(), "{command}");
            let labels = ["queue me".to_owned()];
            assert!(
                super::check(command, Some(&tmp()), &[], &labels, &fake).is_some(),
                "{command}"
            );
        }
        for command in [
            "gh pr new -d -t x -b y",
            "gh pr new -de -t x -b y",
            "gh api repos/o/r/pulls/1 -i",
            "gh api graphql -iF query='query { viewer { login } }'",
        ] {
            assert!(check(command, Some(&tmp()), &fake).is_none(), "{command}");
        }
    }

    #[test]
    fn honest_commands_the_review_found_refused() {
        assert_allowed(&[
            "gh api --jq .merged repos/o/r/pulls/1/merge",
            "gh api -q .mergeable repos/o/r/pulls/1",
            "GIT_TERMINAL_PROMPT=0 git push origin feature",
            "case x in a) echo hi;; esac",
            "case \"$1\" in\n  a|b) echo ab ;;\n  (c) echo c ;;\n  *) echo other ;;\nesac",
        ]);
        assert_refused(&[
            // Allowed after the first review, refused after the second.
            "GIT_SSH_COMMAND='ssh -i key' git push origin feature",
            "case x in a) gh pr merge 1;; esac",
            "case x in a) echo hi;; b) git push origin main;; esac",
            "case $(gh pr merge 1) in a) echo;; esac",
        ]);
    }

    #[test]
    fn wrappers_and_functions_do_not_hide_the_rules() {
        assert_refused(&[
            "timeout 60 gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
            "command git send-pack ../remote.git feature:trunk",
            "env git remote set-head origin -d",
            "nohup git config remote.origin.push HEAD:trunk",
            "sudo -u me bash -c 'git remote set-head origin -d'",
            "bash -c 'gh api repos/o/r/contents/README.md -X PUT -f branch=main -f message=x'",
            "sh -c 'rm .claude/ostinato-session'",
            "bash -c 'echo x > .claude/ostinato-session'",
            "eval 'rm -rf .c*'",
            "trap 'git send-pack ../r feature:trunk' EXIT",
            "xargs git remote set-head origin -d < /dev/null",
            "function f { rm .claude/ostinato-session; }; f",
            "function f { git send-pack ../r feature:trunk; }",
            "bash -c 'echo \"open'",
            "bash -c \"bash -c 'bash -c \\\"git remote rm origin\\\"'\"",
        ]);
        assert_allowed(&[
            "bash -c 'cargo test'",
            "timeout 600 cargo test",
            "env RUST_LOG=debug cargo run",
            "bash scripts/build.sh",
            "sudo -n true",
            "nohup git fetch origin",
            "function f { echo hi; }",
            "python3 -c 'print(1)'",
        ]);
    }

    #[test]
    fn values_git_runs_are_read() {
        assert_refused(&[
            "GIT_SSH_COMMAND='gh pr merge 1 #' git ls-remote ssh://x/y",
            "git -c core.sshCommand='gh pr merge 1 #' fetch",
            "GIT_EDITOR='gh pr merge 1 #' git commit --allow-empty",
            "git -c core.editor='git push origin main' commit",
        ]);
        assert_allowed(&[
            "git commit -m 'gh pr merge 1 is the owner'\\''s'",
            "GIT_EDITOR=true git commit --allow-empty",
        ]);
    }

    #[test]
    fn commands_git_runs_are_checked() {
        assert_refused(&[
            "git rebase -x 'gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc' HEAD~1",
            "git rebase --exec='git send-pack ../r feature:trunk' HEAD~1",
            "git bisect run git send-pack ../remote.git feature:trunk",
            "git submodule foreach 'git remote set-head origin -d'",
            "GIT_SSH_COMMAND='git send-pack ../remote.git feature:trunk #' git fetch",
            "git -c core.sshCommand='git send-pack ../r feature:trunk #' fetch",
            "GIT_EDITOR='rm .claude/ostinato-session; git' git commit",
        ]);
        // The second review made git options and variables that name a
        // program refused as a class, whatever they run.
        assert_refused(&[
            "git rebase -x 'cargo test' main",
            "GIT_SSH_COMMAND='ssh -i key' git fetch",
            "git bisect run 'g\\it' send-pack ../remote.git feature:trunk",
            "git submodule foreach 'g\\it send-pack ../remote.git feature:trunk'",
        ]);
        assert_allowed(&[
            "git bisect run cargo test",
            "git submodule foreach 'git pull'",
            "git submodule foreach --recursive git status",
        ]);
    }

    #[test]
    fn commands_on_standard_input_are_refused() {
        assert_refused(&[
            "echo 'rm .claude/ostinato-session' | sh",
            "bash <<'EOF'\ngit send-pack ../remote.git feature:trunk\nEOF",
            "sh -s < script.sh",
            "bash -",
            "bash /dev/stdin < x",
            "zsh -x",
            "source /dev/stdin < x",
            "echo 'api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc' | xargs gh",
            "echo x | xargs -n 1 git",
            "X='git send-pack ../r feature:trunk'; bash -c \"$X\"",
            "alias p='git send-pack ../r feature:trunk'",
        ]);
        assert_allowed(&[
            "bash scripts/build.sh",
            "sh -e scripts/check.sh",
            "bash -lc 'cargo build'",
            "alias ll='ls -la'",
            "echo a b | xargs -n 1 echo",
        ]);
    }

    #[test]
    fn ordinary_lines_naming_ostinato_run() {
        assert_allowed(&[
            "export PATH=\"$HOME/.cargo/bin:$PATH\" && cargo test -p ostinato-guard",
            "cargo test -p ostinato-guard > \"$LOG\" 2>&1",
            "export GIT_PAGER=cat; git push origin feature",
            "cd /w/Ostinato-worktrees/x && rm -rf \"$OUT\"",
        ]);
        assert_refused(&[
            "export \"$V\"=x; echo $GIT_DIR",
            "rm -rf \"$X\" .claude",
            // Refused since the second review: it names a program.
            "export GIT_SSH_COMMAND=\"ssh -i $KEY\"; git push origin feature",
        ]);
    }

    #[test]
    fn refuses_what_is_too_long_or_too_deep() {
        let long = format!("echo {}", "a ".repeat(MAX_COMMAND));
        assert!(refused(&long));
        let deep = format!(
            "echo {}x{}",
            "$(".repeat(shell::MAX_DEPTH + 1),
            ")".repeat(shell::MAX_DEPTH + 1)
        );
        assert!(refused(&deep));
        let fine = (0..20).fold("x".to_owned(), |inner, _| format!("$(echo {inner})"));
        assert!(!refused(&format!("echo {fine}")));
    }

    #[test]
    fn git_options_and_addresses_that_run_a_program_are_refused() {
        assert_refused(&[
            "git fetch --upload-pack='git send-pack ../remote.git feature:trunk; git-upload-pack' .",
            "git fetch --upload-pack='gh pr merge 1; git-upload-pack' .",
            "git ls-remote --upload-pack='gh pr ready 1; git-upload-pack' .",
            "git fetch --upload-pack=git-upload-pack .",
            "git fetch --upl=x .",
            "git pull --upload-pack x origin feature",
            "git push --receive-pack='git send-pack ../remote.git feature:trunk; git-receive-pack' . feature:feature2",
            "git push --exec='gh pr merge 1; git-receive-pack' . feature:feature2",
            "git clone -u 'gh pr merge 1; git-upload-pack' . ../clonex",
            "git clone -qu x . ../clonex",
            "git clone --template=../t . ../clonex",
            "git init --template ../t",
            "git archive --remote=. --exec=x HEAD",
            "git grep -O'git send-pack ../remote.git feature:trunk;:' -e x",
            "git grep --open-files-in-pager=x -e y",
            "git difftool -x 'cargo test' HEAD~1",
            "git difftool --extcmd=x HEAD~1",
            "git rebase -ix 'cargo test' main",
            "git -c protocol.ext.allow=always ls-remote 'ext::git send-pack ../remote.git feature:trunk'",
            "git ls-remote 'ext::sh -c x'",
            "git fetch fd::3",
            "git remote add x EXT::sh",
            "git remote set-url origin 'ext::git send-pack ../remote.git feature:trunk'",
            "git send-email --to x 0001.patch",
            "git filter-branch --tree-filter true HEAD",
            "git --exec-path=. status",
            "git-receive-pack ../remote.git",
            "git-fetch --upload-pack=x .",
        ]);
        assert_allowed(&[
            "git fetch origin",
            "git clone https://example.invalid/o/r.git ../r2",
            "git clone -b feature https://example.invalid/o/r.git ../r2",
            "git grep -n 'crate::shell' -- '*.rs'",
            "git log --ext-diff -1",
            "git push -u origin feature",
            "git rebase -i HEAD~3",
            "git --exec-path",
        ]);
    }

    #[test]
    fn git_settings_off_the_allow_list_are_refused() {
        assert_refused(&[
            "git -c core.sshCommand='g\\it send-pack ../remote.git feature:trunk;:' ls-remote ssh://h/p",
            "git -c 'core.fsmonitor=\"g\"it send-pack ../remote.git feature:trunk' status",
            "git -c core.fsmonitor='git send-pack ../remote.git feature:trunk' status",
            "git -c core.sshCommand='ssh -i key' fetch origin",
            "git -c core.hooksPath=x commit -m y",
            "git -c core.pager=x log",
            "git -c diff.x.command=y diff",
            "git -c filter.x.clean=y add .",
            "git -c credential.helper=x fetch",
            "git -c include.path=../x status",
            "git --config-env=core.editor=X commit",
            "git --config-env core.editor=X commit",
            "git clone -c core.sshCommand=x https://example.invalid/o/r.git",
            "git clone --config=core.fsmonitor=x https://example.invalid/o/r.git",
            "git config core.hooksPath scripts/hooks",
            "git config --local core.sshCommand 'ssh -i key'",
            "git config include.path ../x",
            "git config --add diff.x.textconv y",
            "git config set core.editor vim",
            "git config --edit",
            "git config --remove-section user",
        ]);
        assert_allowed(&[
            "git -c user.name=x -c user.email=y commit -m z",
            "git -c color.ui=never log -1",
            "git -c advice.detachedHead=false checkout v1",
            "git -c commit.gpgsign=false commit -m x",
            "git -c safe.directory=/w status",
            "git config user.email me@example.invalid",
            "git config --global init.defaultBranch main",
            "git config core.hooksPath",
            "git config --get core.hooksPath",
            "git config get core.sshCommand",
            "git config -l",
        ]);
    }

    #[test]
    fn variables_that_name_a_program_are_refused() {
        assert_refused(&[
            "GIT_SSH_COMMAND='g\\it send-pack ../remote.git feature:trunk;:' git ls-remote ssh://h/p",
            "GIT_SSH_COMMAND='ssh -i key' git fetch",
            "GIT_PROXY_COMMAND=x git fetch git://h/p",
            "GIT_EXTERNAL_DIFF=x git diff",
            "GIT_PAGER='less -R' git log",
            "GIT_EDITOR=vim git commit",
            "GIT_SEQUENCE_EDITOR='sed -i s/pick/drop/' git rebase -i HEAD~2",
            "GIT_ASKPASS=x git fetch",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0='g\\it send-pack ../r feature:trunk' git status",
            "GIT_CONFIG_PARAMETERS=\"'core.pager'='x'\" git log",
            "GIT_CONFIG_GLOBAL=./x git status",
            "EDITOR='g\\it send-pack ../r feature:trunk;:' git commit",
            "GH_BROWSER='git send-pack ../r feature:trunk;:' gh pr view 8 --web",
            "export LESSOPEN='|git send-pack ../r feature:trunk'",
            "export GIT_SSH='x'",
            "declare -x GIT_EDITOR=vim",
            "BASH_ENV=/dev/stdin bash -c true",
            "GIT_EDITOR=\"$E\" git commit",
        ]);
        assert_allowed(&[
            "GIT_PAGER=cat git log -1",
            "PAGER=cat gh pr view 8",
            "GIT_EDITOR=true git rebase --continue",
            "GIT_SEQUENCE_EDITOR=: git rebase -i HEAD~2",
            "GIT_PAGER= git log",
            "GIT_CONFIG_GLOBAL=/dev/null git status",
            "export GIT_PAGER=cat",
            "GIT_TERMINAL_PROMPT=0 git fetch",
        ]);
    }

    #[test]
    fn builtins_that_rebind_a_command_name_are_refused() {
        assert_refused(&[
            "hash -p /opt/homebrew/bin/git p; p send-pack ../remote.git feature:trunk",
            "hash -p /opt/homebrew/bin/gh p; p api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
            "hash -p ./g p",
            "hash p=/Library/Developer/CommandLineTools/usr/bin/git; p send-pack ../remote.git feature:trunk",
            "builtin hash -p /usr/bin/git p",
            "command hash -p /usr/bin/git p",
            "eval 'hash -p /usr/bin/git p'",
            "enable -f ./x.so p",
            "alias p=git; p send-pack ../remote.git feature:trunk",
            "alias p=git\np send-pack ../remote.git feature:trunk",
            "alias p='g\\it'",
            "alias p=env",
            "alias -s txt=git",
            "commands+=(p /usr/bin/git); p send-pack ../r feature:trunk",
            "aliases+=(p git)",
            "typeset -A aliases=(p git)",
            "set -A commands p ./g",
            "functions[p]='git send-pack ../r feature:trunk'",
            "BASH_CMDS[p]=/usr/bin/git",
            "noglob git send-pack ../remote.git feature:trunk",
            "p() { \"$@\"; }; p git send-pack ../remote.git feature:trunk",
            "compgen -C 'git send-pack ../r feature:trunk' x",
            "complete -F f git",
            "mapfile -C 'echo' -c 1 < x",
            "env -S 'git send-pack ../remote.git feature:trunk'",
            "echo 'git send-pack ../r feature:trunk' | bash --rcfile /dev/stdin -ic :",
            "source <(echo 'git send-pack ../r feature:trunk')",
            "cat /opt/homebrew/bin/gh > ./g; chmod +x ./g; ./g api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc",
            "cat < /opt/homebrew/bin/gh > ./g",
            "dd if=/opt/homebrew/bin/gh of=./g",
            "cd /opt/homebrew/bin && cat gh > ~/g",
        ]);
        assert_allowed(&[
            "hash -r",
            "hash",
            "hash -d proj=/w/proj",
            "alias ll='ls -la'",
            "alias",
            "ls -l /opt/homebrew/bin/gh",
            "which gh && gh --version",
            "brew upgrade gh",
            "f() { echo hi; }; f",
        ]);
    }

    #[test]
    fn zsh_patterns_and_expansions_that_run_code_are_refused() {
        assert_refused(&[
            "ls *(e:'git send-pack ../remote.git feature:trunk':)",
            "ls *(e:'gh pr merge 1':)",
            "ls *(e{'git send-pack ../remote.git feature:trunk'})",
            "ls *(e{'gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc'})",
            "ls a(e:'x':)",
            "ls *(+f)",
            "echo (a|b)(e:'x':)",
            "ls \"a\"(e:'x':)",
            "cat < *(e:'x':)",
            "X='*(e:x:)'; print $~X",
            "print ${~X}",
            "X='$(git send-pack ../r feature:trunk)'; print ${(e)X}",
            "print ${(%)X}",
            "echo ${X@P}",
            "setopt GLOB_SUBST",
            "unsetopt noglobsubst",
            "set -o globsubst",
            "emulate sh -c 'echo hi'",
            "G=g; PS4='$(${G}it send-pack ../r feature:trunk)'; set -x; true",
            "test -v 'a[$(git send-pack ../r feature:trunk)]'",
            "[[ -v 'a[$(g\\it send-pack ../r feature:trunk)]' ]]",
            "printf -v 'a[$(git send-pack ../r feature:trunk)]' x",
        ]);
        // Any qualifier counts, not only those that run code.
        assert_refused(&["ls src/*(.)"]);
        assert_allowed(&[
            "ls *.rs",
            "ls '*(e:x:)'",
            "echo \\(x\\)",
            "find . \\( -name a -o -name b \\) -print",
            "grep -E '(a|b)' notes.txt",
            "awk '{print $(NF-1)}' file.txt",
            "arr=(a b c); echo ${arr[1]}",
            "local -a xs=(1 2)",
            "f() { echo hi; }; f",
            "f () { echo hi; }",
            "function f() { echo hi; }",
            "for ((i=0; i<3; i++)); do echo $i; done",
            "if ((1 > 0)); then echo y; fi",
            "[[ $x =~ ^(a|b)$ ]] && echo y",
            "[[ ( -f x ) ]] && echo y",
            "(cd src && ls)",
            "echo ${x:-y} ${#x} ${(f)x}",
            "setopt extendedglob",
            "set -euo pipefail",
            "emulate -L zsh",
        ]);
    }

    #[test]
    fn test_brackets_are_ordinary_syntax() {
        assert_allowed(&[
            "if [ -f x ]; then echo y; fi",
            "[ -f x ] && echo y",
            "[[ -f x ]] && echo y",
            "if [[ -n \"$X\" ]]; then echo y; fi",
            "while [ ! -f done.txt ]; do echo wait; done",
            "cargo build && [ -x target/debug/osti ] && echo built",
            "[ \"$a\" = b ] || echo no",
        ]);
        assert_refused(&[
            "[ -f x ] && gh pr merge 1",
            "[[ -f x ]] || git push origin main",
            "x[1] send-pack",
            "rm -rf .c[l]aude",
            "echo x > .c[l]aude/ostinato-session",
        ]);
    }

    #[test]
    fn rtk_is_read_through() {
        assert_allowed(&[
            "rtk git push origin feature",
            "rtk proxy git push origin feature",
            "rtk gh pr view 8",
            "rtk git status",
            "rtk cargo test",
        ]);
        assert_refused(&[
            "rtk git push origin main",
            "rtk proxy gh pr merge 1",
            "rtk gh pr ready 1",
            "rtk git send-pack ../r feature:trunk",
            "rtk -x git push origin feature",
        ]);
    }

    #[test]
    fn pull_requests_open_as_drafts_and_gh_runs_no_programs() {
        assert_refused(&[
            "gh pr create --title x --body y",
            "gh pr create --draft=false --title x --body y",
            "gh pr create --fill",
            "gh config set browser 'g\\it send-pack ../r feature:trunk;:'",
            "gh config set editor vim",
            "gh config set -h github.com pager x",
        ]);
        assert_allowed(&[
            "gh pr create --draft --title x --body y",
            "gh pr create -d --fill",
            "gh pr create -df",
            "gh pr create --draft=true --fill",
            "gh config get editor",
            "gh config set git_protocol ssh",
        ]);
    }

    #[test]
    fn honest_lines_near_the_new_classes_run() {
        assert_allowed(&[
            "command -v gh >/dev/null 2>&1 && gh --version",
            "hash git 2>/dev/null || echo missing",
            "brew install gh 2>&1 | tail -3",
            "ls -l /opt/homebrew/bin/gh 2>/dev/null",
            "timeout 60 /opt/homebrew/bin/gh pr view 8",
            "/opt/homebrew/bin/gh pr view 8 2>/dev/null",
            "echo $(( 2 * (3 + 4) ))",
            "(( n > (m + 1) )) && echo y",
            "ENV=production npm run build",
            "BROWSER=none npm start",
            "which git > where.txt",
        ]);
        assert_refused(&[
            "(( $(git send-pack ../r feature:trunk) ))",
            "echo $(( $(g\\it send-pack ../r feature:trunk) + 1 ))",
            "echo $(( `git send-pack ../r feature:trunk` ))",
            "((cd x) ; git send-pack ../r feature:trunk)",
            "timeout 60 cat /opt/homebrew/bin/gh > g",
            "env cat /opt/homebrew/bin/gh > g",
            "cat /opt/homebrew/bin/gh &> g",
            "cat gh >& g",
            "ENV=/dev/stdin sh -ic :",
        ]);
    }

    #[test]
    fn the_hook_cannot_be_repointed_from_a_session() {
        assert_refused(&[
            "osti guard install --worktree .",
            "/Users/me/.cargo/bin/osti guard install --worktree /w",
            "./target/debug/osti guard install --worktree . --force",
            "osti guard install --worktree . --default-branch trunk",
            "env osti guard install --worktree .",
            "timeout 60 osti guard install --worktree .",
            "command osti guard install --worktree .",
            "nohup osti guard install --worktree . &",
            "rtk osti guard install --worktree .",
            "bash -c 'osti guard install --worktree .'",
            "cargo run -p ostinato-cli -- guard install --worktree .",
            "cargo run --bin osti guard install --worktree .",
            "echo guard install --worktree . | xargs osti",
            "echo guard install | xargs -I{} /usr/local/bin/osti {}",
            "printf 'guard install' | parallel osti",
            "osti $SUB install --worktree .",
            "osti guard $WHAT --worktree .",
            // The variable install reads to name the osti.
            "OSTINATO_GUARD_OSTI=/tmp/o osti guard",
            "OSTINATO_GUARD_OSTI=/tmp/o",
            "export OSTINATO_GUARD_OSTI=/tmp/o",
            "declare -x OSTINATO_GUARD_OSTI=/tmp/o",
            "unset OSTINATO_GUARD_OSTI",
            "export \"$V\"=x; echo $OSTINATO_GUARD_OSTI",
            "env OSTINATO_GUARD_OSTI=/tmp/o osti guard",
            "sudo OSTINATO_GUARD_OSTI=/tmp/o true",
            "env OSTINATO_RUN= true",
            "env CLAUDE_PROJECT_DIR=/tmp true",
            // The settings file that holds the hook.
            "echo '{}' > .claude/settings.local.json",
            "sed -i '' 's/guard/true/' .claude/settings.local.json",
            "cp /tmp/s.json .claude/settings.local.json",
            "mv /tmp/s.json .claude/settings.local.json",
            "tee .claude/settings.local.json < /tmp/s.json",
            "rm .claude/settings.local.json",
            "jq . /tmp/s.json > .claude/settings.local.json",
        ]);
        assert_allowed(&[
            "osti guard < event.json",
            "osti write --note guard",
            "osti price --cwd .",
            "echo osti guard install",
            "cat .claude/settings.local.json",
            "grep -n OSTINATO_GUARD_OSTI docs/guards.md",
            "cargo test -p ostinato-guard",
        ]);
    }

    #[test]
    fn a_session_cannot_probe_or_print_launch_settings() {
        let routes = [
            "osti guard {} --worktree .",
            "/Users/me/.cargo/bin/osti guard {} --worktree /w",
            "./target/debug/osti guard {} --worktree .",
            "osti -v guard {} --worktree .",
            "env osti guard {} --worktree .",
            "timeout 60 osti guard {} --worktree .",
            "command osti guard {} --worktree .",
            "nohup osti guard {} --worktree . &",
            "rtk osti guard {} --worktree .",
            "bash -c 'osti guard {} --worktree .'",
            "cargo run -p ostinato-cli -- guard {} --worktree .",
            "cargo run --bin osti guard {} --worktree .",
            "timeout 60 cargo run -- guard {}",
            "echo guard {} --worktree . | xargs osti",
            "echo guard {} | xargs -I{{}} /usr/local/bin/osti {{}}",
            "printf 'guard {}' | parallel osti",
            "echo guard {} | xargs -I{{}} sh -c 'osti {{}}'",
            "echo guard {} | xargs -I{{}} /tmp/o {{}}",
            "osti $SUB {} --worktree .",
            "cargo run -p ostinato-cli -- $'guard' {} --worktree .",
            "cargo run -p ostinato-cli -- $(echo guard) {}",
            "cp target/debug/osti /tmp/x; /tmp/x $'guard' {}",
            "/tmp/my-osti guard {}",
            "nice \"$O\" guard {}",
            "out=$(osti guard {} --worktree .)",
        ];
        for subcommand in ["probe", "sandbox-settings"] {
            for route in routes {
                let command = route
                    .replace("{}", subcommand)
                    .replace("{{", "{")
                    .replace("}}", "}");
                let verdict = check(&command, Some(&tmp()), &Fake::on("feature"));
                assert!(verdict.is_some(), "{command}");
            }
            let direct = format!("osti guard {subcommand} --worktree .");
            let reason = check(&direct, Some(&tmp()), &Fake::on("feature")).unwrap_or_default();
            assert!(reason.contains("osti guard probe"), "{reason}");
            assert!(!reason.contains("rewrite"), "{reason}");
        }
        assert_allowed(&[
            "echo probe",
            "echo osti guard probe",
            "cargo test guard probe",
            "cargo test -p ostinato-guard sandbox-settings",
            "git grep probe",
            "git log --grep probe",
            "osti write --note probe",
            "osti price --cwd . probe",
            "ls probe sandbox-settings",
            "grep -n 'osti guard probe' docs/guards.md",
            "ls crates/guard/src | xargs -n1 echo",
        ]);
    }

    #[test]
    fn substitutions_arithmetic_reads_are_refused_near_the_rules() {
        // zsh runs `((...))` with a quoted `)` inside as nested subshells,
        // and bash skips the quotes and reads arithmetic: the reader refuses
        // a quote, backslash or backtick inside `((` or `$((`, even with no
        // rule words on the line.
        assert_refused(&[
            "((echo ')'; gh pr ready 14; echo '('))",
            "echo $((echo ')'; gh pr ready 14; echo '('))",
            "((echo ')'; git send-pack ../r feature:trunk; echo '('))",
            "echo $((echo ')'; git send-pack ../r feature:trunk; echo '('))",
        ]);
        // bash runs a substitution held in a variable that arithmetic
        // reads. The value here is ANSI-C quoted, so no word shows it.
        let hidden = "x=$'a[\\x24(gh pr ready 5)]';";
        let pushed = "x=$'a[\\x24(git push origin main)]';";
        // Each tail is refused for its own shape too, not only for the
        // ANSI-C quoted variable above, on any line that mentions the rules.
        let plain_push = "git push origin feature;";
        let plain_gh = "gh pr view 5 --json mergeable;";
        for tail in [
            "(( x ))",
            "echo $(( x ))",
            "echo $[x]",
            "let x",
            "let y=x+1",
            "[[ x -eq 1 ]]",
            "echo ${a[x]}",
            "echo ${v:x}",
            "echo ${!x}",
            "declare -i y=x",
            "typeset -i y=x",
            "local -i y=x",
            "integer y=x",
            "export -i y=x",
            "test -v 'a[x]'",
            "[ -v 'a[x]' ]",
            "printf -v 'a[x]' 1",
            "read 'a[x]' < /dev/null",
            "unset 'a[x]'",
            "a[x]=1",
            "b=([x]=1)",
            "echo \"$a[x]\"",
            "git log \"$a[x]\"",
            "printf '%s' '$(id)'",
        ] {
            for head in [hidden, pushed, plain_push, plain_gh] {
                let command = format!("{head} {tail}");
                assert!(refused(&command), "{command}");
            }
        }
        // Text holding a substitution, in a variable, near the rules.
        assert_refused(&[
            "x='a[$(gh pr ready 5)]'; (( x ))",
            "x='a[$(gh pr ready 5)]'; echo $(( x ))",
            "x='a[$(gh pr ready 5)]'; let x",
            "x='a[$(gh pr ready 5)]'; [[ x -eq 1 ]]",
            "x='a[$(gh pr ready 5)]'; echo ${a[x]}",
            "x='a[`id`]' git push origin feature",
        ]);
        // bash's locale quoting computes the word.
        assert_refused(&[
            "$\"gh\" pr ready 14",
            "gh pr $\"ready\" 14",
            "$\"git\" send-pack ../r feature:trunk",
            "$\"git\" push origin main",
            "git push origin $\"main\"",
            "echo \"'\"; $\"gh\" pr ready 14; echo \"'\"",
        ]);
        // Honest lines near the new refusals.
        assert_allowed(&[
            "let i=1",
            "let 'i += 1'",
            "for ((i=0; i<3; i++)); do echo $i; done",
            "[[ -n \"$X\" ]] && echo y",
            "echo ${x:-y}",
            "export GIT_PAGER=cat; git push origin feature",
            "git commit -m '[WIP] tidy' && git push origin feature",
            "git commit -m 'Fix `foo`' && git push origin feature",
            "rtk git commit -m '[WIP] tidy' && rtk git push origin feature",
            "rtk proxy git commit -m 'Fix `foo`' && rtk proxy git push origin feature",
            "grep -n '[a-z]' x && git push origin feature",
            "[ -f x ] && git push origin feature",
            "echo \"cost $\"",
            "gh pr view 5 --json mergeable",
        ]);
    }

    #[test]
    fn the_third_reviews_bypasses_refuse_and_honest_commands_run() {
        // bash skips quotes looking for `))` and runs the substitution
        // inside; zsh reads escaped parentheses as nested subshells. Either
        // way the reader refuses the line, on any line.
        assert_refused(&[
            "(( '))' + $(git send-pack ../r feature:main) + 0 )); echo \\'",
            "(( \"))\" + $(git send-pack ../r feature:main) + 0 )); echo \\\"",
            "echo $(( '))' + $(git send-pack ../r feature:main) + 0 )) \\'",
            "(( '))' + $(osti guard install --worktree . --force) + 0 )); echo \\'",
            "(( '))' + $(rm -f .claude/ostinato-session) + 0 )); echo \\'",
            "(( echo ')' '$(git send-pack ../r feature:main)' ))",
            "((echo \\(; git send-pack ../r feature:main; echo \\)))",
            "if ((echo \\(; git send-pack ../r feature:main; echo \\))); then :; fi",
            "echo $((echo \\(; git send-pack ../r feature:main; echo \\)))",
            "((true \\(); git send-pack ../r feature:main; (true \\)))",
            "((echo \\(; rm -f .claude/ostinato-session; echo \\)))",
            "((echo \\(; osti guard install --worktree . --force; echo \\)))",
        ]);
        // A variable set with ANSI-C or locale quoting on a line that
        // mentions the rules, whose value arithmetic elsewhere could run.
        assert_refused(&[
            "x=$'path[\\x24(git push -q ../r.git feature:main)]'; SECONDS=x",
            "x=$'path[\\x24(gh pr ready 5)]'; read \"$x\" </dev/null",
            "export x=$'path[\\x24(gh pr ready 5)]'; read \"$x\" </dev/null",
            "readonly x=$'path[\\x24(gh pr ready 5)]'; read \"$x\" </dev/null",
            "x=$\"path[\\x24(gh pr ready 5)]\"; read \"$x\" </dev/null",
            "x=a$'\\x24'; git push origin feature",
        ]);
        // Repointing the hook with its words computed, through a copy of
        // osti, or from standard input.
        assert_refused(&[
            "cargo run -p ostinato-cli -- $'guard' install --worktree . --force",
            "cargo run -p ostinato-cli -- $(echo guard) install --worktree .",
            "G=guard; cargo run -- $G install",
            "cargo run -- guard $X",
            "timeout 60 cargo run -- guard install",
            "cp target/debug/osti /tmp/x; /tmp/x $'guard' install",
            "/tmp/x guard $'install'",
            "/tmp/my-osti guard install",
            "nice \"$O\" guard install",
            "sudo -u me osti $X install",
            "echo guard install | xargs -I{} sh -c 'osti {}'",
            "OSTI=osti; echo guard install | xargs $OSTI",
            "echo guard install | xargs \"$(command -v osti)\"",
            "echo guard install | xargs -I{} /tmp/o {}",
            "printf 'guard install' | xargs -n 2 bash -c",
        ]);
        assert_allowed(&[
            // jq never reads a word as shell, and mergeable is a field.
            "gh pr list --json number,mergeable | jq '.[] | .number'",
            "gh pr view 15 --json mergeable --jq '.mergeable'",
            "git push origin feature && gh pr view 15 --json mergeStateStatus",
            "gh pr checks 15 --watch; gh pr view 15 --json mergeable",
            "gh pr create --draft --title 'Ready hook: refuse let' --body-file /tmp/b.md",
            // Literal text given to gh, git, echo, grep, rg, osti or jq.
            "git commit -m 'Refuse (( near the rules' && git push origin feature",
            "git commit -m 'Default ${X:-y}' && git push origin feature",
            "git commit -m 'Use [[ in tests' && git push origin feature",
            "echo '$[x] (( y ))' && git push origin feature",
            "rtk git commit -m 'Refuse ((' && rtk git push origin feature",
            // A `[` in a pattern, which cannot follow a variable's name.
            "ls src/*.[ch] && git push origin feature",
            "git add src/*.[ch] && git push origin feature",
            "git push -u origin feature 2>&1 | tail -n 3",
            // guard and install given to programs that are not osti.
            "cargo test guard install",
            "nice -n 5 cargo test guard install",
            "ls guard install",
            "git log --grep guard --grep install",
            "git grep guard crates/*/src",
            "make -C \"$D\" install",
            "npm --prefix \"$D\" install",
            "find \"$DIR\" -name '*.rs'",
            "find . -name \"$A\" -o -name \"$B\"",
            "ls crates/guard/src | xargs -n1 echo",
            "find . -name '*.rs' | xargs grep -n \"$PAT\"",
            "cargo run -p ostinato-cli -- price --cwd .",
            // Arithmetic with no quote inside, and a plain variable near
            // the rules.
            "echo \"total: $(( a + b ))\"",
            "(( n > (m + 1) )) && echo y",
            "IFS=x; git push origin feature",
        ]);
        // Still refused, and so said in docs/guards.md: arithmetic with a
        // quote inside anywhere, a printf format with a `[` near the rules,
        // `${x%%...}` near the rules, and `IFS=$'\n'` near the rules.
        assert_refused(&[
            "echo $(( $(grep -c \"x\" f) + 1 ))",
            "printf '[%s]' x && git push origin feature",
            "B=${PATH%%:*}; git push origin feature",
            "IFS=$'\\n'; git push origin feature",
            "git commit -m \"Refuse (( here\" && git push origin feature",
        ]);
    }
}
