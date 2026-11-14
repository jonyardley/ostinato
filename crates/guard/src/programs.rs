//! Ways a command can name a program for git, gh or the shell to run later,
//! out of the shell reader's sight. Two review rounds showed that reading
//! every such program is a losing game, so in an Ostinato session these are
//! refused as whole classes, rather than read: git options and settings
//! that name a program, variables that name one, builtins that rebind a
//! command name, and shell features that run a string. Honest sessions
//! rarely need any of them, and each refusal says what to do instead.

use crate::shell::Word;

/// git options that name a program for git to run, refused on every
/// subcommand. git accepts any unambiguous start of a long option, so a
/// word that is the start of one of these counts too. From git's own
/// documentation:
///
/// - `--upload-pack`: git-fetch(1), git-pull(1), git-clone(1),
///   git-ls-remote(1) and git-fetch-pack(1) run it in place of
///   git-upload-pack, through the shell.
/// - `--receive-pack`: git-push(1) and git-send-pack(1) run it in place of
///   git-receive-pack.
/// - `--exec`: the same for git-push(1), git-send-pack(1),
///   git-fetch-pack(1), git-ls-remote(1) and git-archive(1); a command run
///   after each commit for git-rebase(1).
/// - `--template`: git-clone(1) and git-init(1) copy hooks from it, which
///   git then runs.
/// - `--open-files-in-pager`: git-grep(1) runs its value as a pager.
/// - `--extcmd`: git-difftool(1) runs its value as the diff tool.
const PROGRAM_OPTIONS: &[&str] = &[
    "--upload-pack",
    "--receive-pack",
    "--exec",
    "--template",
    "--open-files-in-pager",
    "--extcmd",
];

/// Short options that name a program, by subcommand, from git's
/// documentation: `git clone -u` (git-clone(1), `--upload-pack`), `git
/// grep -O` (git-grep(1), `--open-files-in-pager`), `git rebase -x`
/// (git-rebase(1), `--exec`) and `git difftool -x` (git-difftool(1),
/// `--extcmd`).
const PROGRAM_SHORT: &[(&str, char)] = &[
    ("clone", 'u'),
    ("grep", 'O'),
    ("rebase", 'x'),
    ("difftool", 'x'),
];

/// git subcommands made to run programs named in their options or settings,
/// which an honest session has no use for: git-send-email(1)
/// (`--sendmail-cmd`, `--smtp-server`, `--to-cmd` and more),
/// git-filter-branch(1) (every `--*-filter` is shell), git-daemon(1)
/// (`--access-hook`), git-instaweb(1) (`--httpd`, `--browser`) and
/// git-web--browse(1) (`--cmd`).
const PROGRAM_SUBCOMMANDS: &[&str] = &[
    "send-email",
    "filter-branch",
    "daemon",
    "instaweb",
    "web--browse",
];

/// git settings a session may set with `-c`, `--config-env`, `git clone
/// -c` or `git config`: none of them names a program to run or changes
/// where a push goes. Matched without regard to case; a key ending in `.`
/// covers every key under it. Any other key is refused, since git has many
/// that run a program (`core.sshCommand`, `core.fsmonitor`,
/// `core.hooksPath`, `core.pager`, `core.editor`, `diff.<driver>.command`,
/// `filter.<driver>.clean`, `credential.helper`, `<driver>.textconv`,
/// `include.path` and more) or redirect a ref.
const ALLOWED_CONFIG: &[&str] = &[
    "user.name",
    "user.email",
    "color.",
    "advice.",
    "commit.gpgsign",
    "tag.gpgsign",
    "init.defaultbranch",
    "core.quotepath",
    "core.autocrlf",
    "core.safecrlf",
    "pull.rebase",
    "pull.ff",
    "merge.conflictstyle",
    "rebase.autosquash",
    "rebase.autostash",
    "safe.directory",
    "protocol.version",
    "gc.auto",
    "maintenance.auto",
];

/// Variables that name a program, or a file of settings or shell, for git,
/// gh, less or a shell to run later. Refused however they are set: on a
/// command, on their own, or with `export` and the like.
const PROGRAM_VARS: &[&str] = &[
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_PROXY_COMMAND",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_EXEC_PATH",
    "GIT_TEMPLATE_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_ALLOW_PROTOCOL",
    "EDITOR",
    "VISUAL",
    "PAGER",
    "GH_PAGER",
    "GH_EDITOR",
    "GH_BROWSER",
    "BROWSER",
    "LESSOPEN",
    "LESSCLOSE",
    "BASH_ENV",
    "ENV",
    "ZDOTDIR",
    "PROMPT_COMMAND",
];

/// Values a program variable may still take: none of them runs anything
/// the session chose. `GIT_PAGER=cat`, `GIT_EDITOR=true`,
/// `GIT_CONFIG_GLOBAL=/dev/null` and `BROWSER=none` are the honest uses.
const SAFE_PROGRAM_VALUES: &[&str] =
    &["", "cat", "true", "false", ":", "less", "none", "/dev/null"];

/// Shell variables that hold command names: bash's `BASH_ALIASES` and
/// `BASH_CMDS`, and zsh's `aliases`, `commands`, `functions` and the like.
/// Setting one defines an alias, rebinds a command name to a path, or
/// defines a function.
const REBIND_VARS: &[&str] = &[
    "BASH_ALIASES",
    "BASH_CMDS",
    "aliases",
    "galiases",
    "saliases",
    "dis_aliases",
    "dis_galiases",
    "dis_saliases",
    "commands",
    "functions",
    "dis_functions",
];

/// Builtins that can set a variable named among their arguments.
const VAR_SETTERS: &[&str] = &[
    "export",
    "declare",
    "typeset",
    "local",
    "readonly",
    "set",
    "read",
    "vared",
    "printf",
    "print",
    "getopts",
    "zparseopts",
    "mapfile",
    "readarray",
    "integer",
    "float",
];

/// Whether `word` is a git option naming a program, or the start of one:
/// `--upload-pack=...`, `--upl ...`.
fn long_program_option(word: &str) -> Option<&'static str> {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    if name.len() < 4 || !name.starts_with("--") {
        return None;
    }
    PROGRAM_OPTIONS
        .iter()
        .copied()
        .find(|option| option.starts_with(name))
}

/// A refusal for a git command, any subcommand, whose options or URLs name
/// a program to run: the options above, a short option such as `clone -u`,
/// the subcommands above, an `ext::` or `fd::` URL (git-remote-ext(1),
/// git-remote-fd(1)), and `-c` or `--config` on `git clone` with a key off
/// the allow list.
pub fn git(sub: &str, args: &[Word]) -> Option<String> {
    if PROGRAM_SUBCOMMANDS.contains(&sub) {
        return Some(format!(
            "git {sub} runs programs named in its options or settings, out of \
             the guard's sight, so an Ostinato session does not use it. Leave \
             it to the owner."
        ));
    }
    if let Some(word) = args.iter().find(|w| names_transport(&w.text)) {
        return Some(format!(
            "git {sub} is given {}, an ext:: or fd:: address, which makes git \
             run a command of its own. Use an ordinary remote address.",
            word.text
        ));
    }
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" {
            break;
        }
        if let Some(option) = long_program_option(text) {
            return Some(format!(
                "git {sub} {option} names a program for git to run, out of the \
                 guard's sight. Leave the option out; git's own default does \
                 the same job."
            ));
        }
        let short = text.strip_prefix('-').filter(|rest| !rest.starts_with('-'));
        if let Some(bundle) = short
            && let Some((_, c)) = PROGRAM_SHORT
                .iter()
                .find(|(s, c)| *s == sub && bundle.contains(*c))
        {
            return Some(format!(
                "git {sub} -{c} names a program for git to run, out of the \
                 guard's sight. Run the command yourself, one step at a time."
            ));
        }
        if sub == "clone" {
            let value = match text {
                "-c" | "--config" => words.next().map(|w| w.text.as_str()),
                _ => text.strip_prefix("--config="),
            };
            if let Some(reason) = value.and_then(|v| config_value(v, "git clone -c")) {
                return Some(reason);
            }
        }
    }
    None
}

/// Whether `text` is, or sets something to, an `ext::` or `fd::` address.
fn names_transport(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let value = lower.split_once('=').map_or("", |(_, v)| v);
    [lower.as_str(), value]
        .iter()
        .any(|t| t.starts_with("ext::") || t.starts_with("fd::"))
}

/// Whether a git setting may be set in a session.
pub fn config_key_allowed(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ALLOWED_CONFIG.iter().any(|allowed| {
        if allowed.ends_with('.') {
            key.starts_with(allowed) && key.len() > allowed.len()
        } else {
            key == *allowed
        }
    })
}

/// A refusal for a `key=value` setting given to git on the command line,
/// unless its key is on the allow list.
pub fn config_value(setting: &str, how: &str) -> Option<String> {
    let key = setting.split_once('=').map_or(setting, |(key, _)| key);
    (!config_key_allowed(key)).then(|| config_refusal(how, key))
}

/// The refusal for a git setting off the allow list.
pub fn config_refusal(how: &str, key: &str) -> String {
    format!(
        "{how} {key} is not one of the few git settings a session may set \
         (user.name, user.email, color.*, advice.*, commit.gpgsign and the \
         like): many settings make git run a program or send a push \
         elsewhere. Run the command without it, or leave the setting to the \
         owner."
    )
}

/// A refusal for setting `name` to `value` when the variable names a
/// program, a settings file or shell for something to run later, or holds
/// command names.
pub fn variable(name: &str, value: Option<&Word>) -> Option<String> {
    let base = name.split(['[', '+']).next().unwrap_or(name);
    if REBIND_VARS.contains(&base) {
        return Some(format!(
            "setting {base} defines an alias, a function or the path a command \
             name runs, out of the guard's sight. Run the command by its own \
             name."
        ));
    }
    let program = PROGRAM_VARS.contains(&base)
        || base.starts_with("GIT_CONFIG_KEY_")
        || base.starts_with("GIT_CONFIG_VALUE_");
    if !program {
        return None;
    }
    let safe = value.is_none_or(|v| {
        // Only an interactive shell reads ENV, as a path; `ENV=production`
        // names no file.
        let plain_env = base == "ENV" && !v.text.contains(['/', '$']);
        !v.dynamic && (plain_env || SAFE_PROGRAM_VALUES.contains(&v.text.trim()))
    });
    (!safe).then(|| {
        format!(
            "{base} names a program or a settings file for git, gh or the shell \
             to run, out of the guard's sight, so a session may set it only to \
             cat, true, : or nothing. Run the command without it."
        )
    })
}

/// A refusal for a builtin with `args` that rebinds a command name or runs
/// a string the reader never sees: `hash -p` and zsh's `hash name=path`,
/// `enable -f`, an alias whose value names gh, git or a wrapper, setting
/// one of the variables that hold command names, completion and `mapfile`
/// callbacks, `bind -x`, zsh's `sched`, and the zsh options and emulations
/// that turn a variable's value into a pattern or a prompt that runs code.
pub fn builtin(name: &str, args: &[Word], wrapper: impl Fn(&str) -> bool) -> Option<String> {
    let flags = |c: char| {
        args.iter()
            .any(|w| w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains(c))
    };
    let refuse = |what: &str, instead: &str| {
        Some(format!(
            "{what}, which the guard cannot follow, so an Ostinato session does \
             not use it. {instead}"
        ))
    };
    match name {
        "hash" if flags('p') || (!flags('d') && args.iter().any(|w| w.text.contains('='))) => {
            refuse(
                "hash -p or hash name=path makes a command name run another \
                 program",
                "Run the program by its own name or path.",
            )
        }
        "enable" if flags('f') => refuse(
            "enable -f loads a builtin from a file",
            "Run the program by its own name.",
        ),
        "alias" => alias(args, wrapper),
        "compgen" | "complete" if flags('C') || flags('F') => refuse(
            "compgen and complete with -C or -F run a command",
            "Run the command directly.",
        ),
        "bind" if flags('x') => refuse("bind -x runs a command", "Run the command directly."),
        "mapfile" | "readarray" if flags('C') => refuse(
            "mapfile -C runs a callback",
            "Read the lines with while read, and run each step directly.",
        ),
        "sched" | "zle" => refuse(
            &format!("{name} runs a command later"),
            "Run the command directly.",
        ),
        "zstyle" if flags('e') => refuse("zstyle -e runs a command", "Run the command directly."),
        "setopt" | "unsetopt" | "set" if args.iter().any(|w| subst_option(&w.text)) => refuse(
            "the glob_subst and prompt_subst options make a variable's value \
             run as a pattern or prompt, which can run code",
            "Leave the shell's options as they are.",
        ),
        "emulate"
            if args
                .iter()
                .any(|w| matches!(w.text.as_str(), "sh" | "ksh" | "bash" | "csh")) =>
        {
            refuse(
                "emulate sh or ksh turns on glob_subst, which runs a variable's \
                 value as a pattern",
                "Stay in zsh, or run a script file with sh.",
            )
        }
        _ if VAR_SETTERS.contains(&name) => args
            .iter()
            .filter(|w| !w.text.starts_with(['-', '+']))
            .find_map(|w| {
                let var = w.text.split('=').next().unwrap_or_default();
                let base = var.split(['[', '+']).next().unwrap_or(var);
                REBIND_VARS
                    .contains(&base)
                    .then(|| variable(base, None))
                    .flatten()
            }),
        _ => None,
    }
}

/// Whether an option name, as zsh reads it (case, `_` and a leading `no`
/// ignored), is `glob_subst` or `prompt_subst`.
fn subst_option(text: &str) -> bool {
    let plain: String = text
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_')
        .collect();
    let plain = plain.trim_start_matches(['-', '+']);
    let plain = plain.strip_prefix("no").unwrap_or(plain);
    matches!(plain, "globsubst" | "promptsubst")
}

/// `alias NAME=VALUE` whose value names gh or git, or starts with a
/// wrapper, so the alias runs one under another name.
fn alias(args: &[Word], wrapper: impl Fn(&str) -> bool) -> Option<String> {
    for word in args.iter().filter(|w| !w.text.starts_with(['-', '+'])) {
        let Some((_, value)) = word.text.split_once('=') else {
            continue;
        };
        let plain = plain(value);
        let first = plain.split_whitespace().next().unwrap_or_default();
        let first = first.rsplit('/').next().unwrap_or(first);
        if word.dynamic || names_gh_or_git(&plain) || wrapper(first) {
            return Some(format!(
                "alias {} runs gh, git or a command runner under another name, \
                 out of the guard's sight. Run the command by its own name.",
                word.text
            ));
        }
    }
    None
}

/// `text` with quotes and backslashes removed, line continuations joined
/// and lower cased, as the shell would leave a word that only hid its
/// letters: `g"h"`, `g\it` and `'gi't` all read as gh or git.
pub fn plain(text: &str) -> String {
    text.replace("\\\n", "")
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Whether `text`, once plain, holds gh or git as a word of its own, as a
/// command string that runs one would.
pub fn names_gh_or_git(text: &str) -> bool {
    plain(text)
        .split(|c: char| c.is_whitespace() || ";|&(){}`$<>,=:".contains(c))
        .any(|token| {
            let base = token.rsplit('/').next().unwrap_or(token);
            base == "gh" || base == "git" || base.starts_with("git-")
        })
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
    fn program_options_and_their_starts() {
        assert_eq!(
            long_program_option("--upload-pack=x"),
            Some("--upload-pack")
        );
        assert_eq!(long_program_option("--upl"), Some("--upload-pack"));
        assert_eq!(long_program_option("--exec"), Some("--exec"));
        assert_eq!(long_program_option("--ext-diff"), None);
        assert_eq!(long_program_option("--force"), None);
        assert_eq!(long_program_option("--e"), None);
    }

    #[test]
    fn settings_on_the_allow_list() {
        assert!(config_key_allowed("user.name"));
        assert!(config_key_allowed("User.Email"));
        assert!(config_key_allowed("color.ui"));
        assert!(!config_key_allowed("color."));
        assert!(!config_key_allowed("core.sshCommand"));
        assert!(!config_key_allowed("core.fsmonitor"));
        assert!(!config_key_allowed("protocol.ext.allow"));
        assert!(!config_key_allowed("include.path"));
    }

    #[test]
    fn program_variables_take_only_safe_values() {
        assert!(variable("GIT_PAGER", Some(&word("cat"))).is_none());
        assert!(variable("GIT_EDITOR", Some(&word("true"))).is_none());
        assert!(variable("GIT_PAGER", Some(&word("less -R"))).is_some());
        assert!(variable("GIT_SSH_COMMAND", Some(&word("ssh -i key"))).is_some());
        assert!(variable("GIT_CONFIG_KEY_0", Some(&word("core.pager"))).is_some());
        assert!(variable("commands", None).is_some());
        assert!(variable("RUST_LOG", Some(&word("debug"))).is_none());
    }

    #[test]
    fn plain_text_drops_what_hides_letters() {
        assert!(names_gh_or_git("g\\it send-pack"));
        assert!(names_gh_or_git("\"g\"it send-pack"));
        assert!(names_gh_or_git("x;'g'h pr merge"));
        assert!(!names_gh_or_git("digit github"));
    }
}
