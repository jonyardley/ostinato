//! What an Ostinato session may not run, decided for one shell command.
//!
//! Refused: `gh pr ready`, `gh pr merge`, `gh api` calls that merge or mark
//! ready, a `git push` to a default branch, and a `just` or `make` target
//! named for ready or merge. When the command mentions gh with ready or
//! merge, or git with push, anything that could hide what runs is refused
//! rather than guessed at. Whatever cannot be read is refused.

use std::path::{Path, PathBuf};

use crate::git::Repo;
use crate::shell::{self, Simple, Word};

/// Words that open a compound command; the command proper follows.
const LEADING_RESERVED: &[&str] = &[
    "!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "time",
];

/// Words that open a line with no command of their own in it.
const HEADERS: &[&str] = &["for", "select", "case", "esac", "in", "[", "[[", "test"];

/// Commands that run another command, or a script, given as their
/// arguments or their input. Matched on the name without any version, so
/// python3.12 counts as python. The same list as `scripts/hooks/guard_ready.py`.
const WRAPPERS: &[&str] = &[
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
    "rtk",
];

/// Branches always treated as a default branch, whatever the remote says.
const ALWAYS_PROTECTED: &[&str] = &["main", "master"];

/// GraphQL mutations that merge a pull request or mark one ready.
const MUTATIONS: &[&str] = &[
    "mergepullrequest",
    "mergebranch",
    "markpullrequestreadyforreview",
    "enablepullrequestautomerge",
    "enqueuepullrequest",
];

/// The answer for one command: `None` lets it run, `Some` refuses it.
pub type Verdict = Option<String>;

/// Decides one Bash command run in `cwd` (the event's working directory,
/// when it gave one).
pub fn check(command: &str, cwd: Option<&Path>, repo: &dyn Repo) -> Verdict {
    let parsed = match shell::parse(command) {
        Ok(parsed) => parsed,
        Err(err) => return Some(format!("could not read the command: {err}.")),
    };
    let mentions = Mentions::of(command);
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

    let mut walk = Walk {
        cwd: cwd.map(Path::to_path_buf),
        prev_sep: String::new(),
        head_moved: false,
        mentions,
        repo,
    };
    for cmd in &parsed.commands {
        if let Some(reason) = walk.command(cmd) {
            return Some(reason);
        }
    }
    None
}

/// What the raw command mentions, quotes and escapes removed, so `g"h"`
/// and `pu\sh` still count. Drives how strictly it is read.
#[derive(Debug, Clone, Copy)]
struct Mentions {
    gh_ready_or_merge: bool,
    git_push: bool,
}

impl Mentions {
    fn of(command: &str) -> Self {
        let plain: String = command
            .replace("\\\n", "")
            .chars()
            .filter(|c| !matches!(c, '"' | '\'' | '\\'))
            .collect::<String>()
            .to_ascii_lowercase();
        let ready_or_merge = plain.contains("ready") || plain.contains("merge");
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
            (true, true) => "gh with ready or merge, and git push",
            (true, false) => "gh with ready or merge",
            _ => "git push",
        }
    }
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

        let mut words = cmd.words.as_slice();
        let mut git_env = false;
        while let Some((first, rest)) = words.split_first() {
            if LEADING_RESERVED.contains(&first.text.as_str()) {
                words = rest;
            } else if is_assignment(&first.text) {
                git_env |= first.text.starts_with("GIT_");
                words = rest;
            } else {
                break;
            }
        }
        let (head, args) = words.split_first()?;
        let strict = self.mentions.strict();

        if strict && args.iter().any(is_gh_or_git) {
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
        if head.text == "function" {
            return strict.then(|| {
                format!(
                    "the command defines a shell function and mentions {}, so \
                     the guard cannot tell what runs.",
                    self.mentions.topic()
                )
            });
        }
        if HEADERS.contains(&head.text.as_str()) {
            return None;
        }
        let name = head.base();
        if is_wrapper(&name) {
            return strict.then(|| {
                format!(
                    "the command runs something through {} and mentions {}, so \
                     the guard cannot tell what runs. Run it directly.",
                    head.text,
                    self.mentions.topic()
                )
            });
        }
        let verdict = self.dispatch(&name, args, piped, git_env);
        if moves_head(&name, args) {
            self.head_moved = true;
        }
        verdict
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
            "git-push" => self.push(self.cwd.clone(), args, git_env),
            "just" | "make" => recipe(name, args),
            _ => None,
        }
    }

    fn change_dir(&mut self, name: &str, args: &[Word]) {
        let args: Vec<&Word> = args.iter().filter(|w| w.text != "--").collect();
        self.cwd = match (name, args.as_slice()) {
            ("cd", []) => home(),
            ("cd", [target]) if !target.dynamic && target.text != "-" => {
                resolve(self.cwd.as_deref(), &target.text)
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
            if only_positional || !text.starts_with('-') || text == "-" {
                positional.push(word);
            } else if text == "--" {
                only_positional = true;
            } else if text == "-R" || text == "--repo" {
                // Its value is not a subcommand.
                words.next();
            } else if positional.len() < 2
                && !text.starts_with("--repo=")
                && !text.starts_with("-R")
                && self.mentions.strict()
            {
                return Some(format!(
                    "gh has the flag {text} before its subcommand, in a command \
                     that mentions ready or merge, so the guard cannot tell which \
                     subcommand runs. Put flags after the subcommand."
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
        match (group.as_str(), sub.as_deref()) {
            ("pr", Some("ready")) => Some(
                "an Ostinato session leaves its pull request as a draft: \
                 marking it ready is the owner's."
                    .to_owned(),
            ),
            ("pr", Some("merge")) => {
                Some("an Ostinato session never merges: every merge is the owner's.".to_owned())
            }
            ("api", _) => self.gh_api(args),
            ("alias", _) if self.mentions.strict() => Some(
                "the command sets a gh alias and mentions ready or merge, so the \
                 guard cannot tell what it will run."
                    .to_owned(),
            ),
            _ => None,
        }
    }

    fn gh_api(&self, args: &[Word]) -> Verdict {
        let call = ApiCall::read(args);
        if self.mentions.strict() && args.iter().any(|w| w.dynamic) {
            return Some(
                "a gh api call in a command that mentions ready or merge uses a \
                 variable or a substitution, so the guard cannot see what it \
                 does."
                    .to_owned(),
            );
        }
        let merge = "an Ostinato session never merges, and gh api would merge here.";
        let segments: Vec<&str> = call.endpoint.split('/').collect();
        if call.endpoint == "graphql" || call.endpoint.ends_with("/graphql") {
            let joined = args
                .iter()
                .map(|w| w.text.to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(found) = MUTATIONS.iter().find(|m| joined.contains(*m)) {
                return Some(format!(
                    "an Ostinato session never merges or marks a pull request \
                     ready, and this GraphQL call runs {found}."
                ));
            }
            if call.input || call.fields.iter().any(|f| f.contains("=@")) {
                return Some(
                    "gh api graphql reads its query from a file or standard \
                     input, so the guard cannot see whether it merges or marks \
                     ready. Pass the query inline."
                        .to_owned(),
                );
            }
            if args.iter().any(|w| w.dynamic) {
                return Some(
                    "a gh api graphql query is built from a variable or a \
                     substitution, so the guard cannot see what it does."
                        .to_owned(),
                );
            }
            return None;
        }
        if !call.writes() {
            return None;
        }
        match segments.as_slice() {
            [.., "pulls", _, "merge"] | [.., "merges"] => Some(merge.to_owned()),
            [.., "pulls", _]
                if call.input
                    || call
                        .fields
                        .iter()
                        .any(|f| f.starts_with("draft=") || f.starts_with("draft[")) =>
            {
                Some(
                    "an Ostinato session leaves its pull request's draft state \
                     alone, and this gh api call could change it."
                        .to_owned(),
                )
            }
            _ => None,
        }
    }

    fn git(&self, args: &[Word], mut git_env: bool) -> Verdict {
        let mut dir = self.cwd.clone();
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
                    if self.mentions.strict() && value.text.to_ascii_lowercase().contains("alias.")
                    {
                        return Some(
                            "the command sets a git alias and mentions push, so the \
                             guard cannot tell what it will run."
                                .to_owned(),
                        );
                    }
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
                    return match text {
                        "push" => self.push(dir, words, git_env),
                        "config"
                            if self.mentions.strict()
                                && words
                                    .iter()
                                    .any(|w| w.text.to_ascii_lowercase().starts_with("alias.")) =>
                        {
                            Some(
                                "the command sets a git alias and mentions push, so \
                                 the guard cannot tell what it will run."
                                    .to_owned(),
                            )
                        }
                        _ => None,
                    };
                }
            }
        }
        None
    }

    /// A `git push` with `args` (the words after push), run in `dir`.
    fn push(&self, dir: Option<PathBuf>, args: &[Word], git_env: bool) -> Verdict {
        if git_env {
            return Some(
                "this git push names its repository with --git-dir, --work-tree, \
                 --namespace or a GIT_ variable, so the guard cannot tell which \
                 branch it updates."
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
        let mut protected: Vec<String> = ALWAYS_PROTECTED.iter().map(|b| (*b).to_owned()).collect();
        match self.repo.default_branches(&dir) {
            Ok(found) => protected.extend(found),
            Err(err) => {
                return Some(format!(
                    "could not read the repository's default branch ({err}), so \
                     this git push is refused."
                ));
            }
        }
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
            if protected.contains(&branch) {
                return refuse(&branch);
            }
            if let Some(target) = self.repo.push_branch(&dir)
                && protected.contains(&target)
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
            if protected.contains(&target) {
                return refuse(&target);
            }
        }
        None
    }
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

/// The parts of a `gh api` call the rules look at.
struct ApiCall {
    endpoint: String,
    method: Option<String>,
    fields: Vec<String>,
    input: bool,
}

impl ApiCall {
    fn read(args: &[Word]) -> Self {
        let mut call = Self {
            endpoint: String::new(),
            method: None,
            fields: Vec::new(),
            input: false,
        };
        let mut endpoint: Option<&Word> = None;
        let mut words = args
            .iter()
            .skip_while(|w| !w.text.eq_ignore_ascii_case("api"));
        words.next();
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            let method = |value: &Word| {
                if value.dynamic {
                    "?".to_owned()
                } else {
                    value.text.to_ascii_uppercase()
                }
            };
            match text {
                "-X" | "--method" => call.method = words.next().map(method),
                "-f" | "-F" | "--field" | "--raw-field" => {
                    if let Some(value) = words.next() {
                        call.fields.push(value.text.to_ascii_lowercase());
                    }
                }
                "--input" => {
                    words.next();
                    call.input = true;
                }
                "-H" | "--header" | "-q" | "--jq" | "-t" | "--template" | "--cache" | "-p"
                | "--preview" | "--hostname" => {
                    words.next();
                }
                _ if text.starts_with("--method=")
                    || (text.starts_with("-X") && text.len() > 2) =>
                {
                    let value = text
                        .trim_start_matches("--method=")
                        .trim_start_matches("-X");
                    call.method = Some(if word.dynamic {
                        "?".to_owned()
                    } else {
                        value.to_ascii_uppercase()
                    });
                }
                _ if text.starts_with("--input=") => call.input = true,
                _ if ["--field=", "--raw-field="]
                    .iter()
                    .any(|p| text.starts_with(p)) =>
                {
                    let value = text.split_once('=').map_or("", |(_, v)| v);
                    call.fields.push(value.to_ascii_lowercase());
                }
                _ if (text.starts_with("-f") || text.starts_with("-F")) && text.len() > 2 => {
                    call.fields
                        .push(text.get(2..).unwrap_or_default().to_ascii_lowercase());
                }
                _ if text.starts_with('-') => {}
                _ => {
                    if endpoint.is_none() {
                        endpoint = Some(word);
                    }
                }
            }
        }
        if let Some(word) = endpoint {
            let lower = word.text.to_ascii_lowercase();
            let path = lower.split('?').next().unwrap_or_default();
            path.trim_matches('/').clone_into(&mut call.endpoint);
        }
        call
    }

    /// Whether gh sends anything but a GET: a method other than GET, or,
    /// with no method, a field or an input body.
    fn writes(&self) -> bool {
        match &self.method {
            Some(method) => method != "GET",
            None => !self.fields.is_empty() || self.input,
        }
    }
}

/// A `just` recipe or `make` target named for ready or merge, such as
/// `just pr-ready`, which can mark ready or merge out of the guard's sight.
fn recipe(name: &str, args: &[Word]) -> Verdict {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        match text {
            "-f"
            | "--justfile"
            | "-d"
            | "--working-directory"
            | "-C"
            | "--directory"
            | "--file"
            | "--makefile"
            | "-I"
            | "--include-dir" => {
                words.next();
            }
            "--set" => {
                words.next();
                words.next();
            }
            _ if text.starts_with('-') || text.contains('=') => {}
            _ => {
                let lower = text.to_ascii_lowercase();
                if lower.contains("ready") || lower.contains("merge") {
                    return Some(format!(
                        "{name} {text} is named for ready or merge, and an Ostinato \
                         session leaves those to the owner."
                    ));
                }
                if name == "just" {
                    // Later words are the recipe's own arguments.
                    return None;
                }
            }
        }
    }
    None
}

fn is_assignment(text: &str) -> bool {
    let Some((name, _)) = text.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_gh_or_git(word: &Word) -> bool {
    let base = word.base();
    base == "gh" || base == "git" || base.starts_with("git-")
}

fn is_wrapper(name: &str) -> bool {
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

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The folder `target` names, from `base`. `None` when it cannot be told or
/// is not an existing folder: a failed `cd` followed by `;` leaves the
/// shell where it was, so an unknown folder is the safe reading.
fn resolve(base: Option<&Path>, target: &str) -> Option<PathBuf> {
    let path = if target == "~" {
        home()?
    } else if let Some(rest) = target.strip_prefix("~/") {
        home()?.join(rest)
    } else if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        base?.join(target)
    };
    path.is_dir().then_some(path)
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
        asked: RefCell<Vec<PathBuf>>,
    }

    impl Fake {
        fn on(branch: &str) -> Self {
            Self {
                current: Ok(Some(branch.to_owned())),
                push: None,
                defaults: Ok(vec!["main".to_owned()]),
                asked: RefCell::new(Vec::new()),
            }
        }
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
        ] {
            assert!(refused(command), "{command}");
        }
        for command in [
            "just check",
            "just pr-body 12",
            "make test",
            "just test ready",
        ] {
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
            "gh pr create --base main --fill",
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
}
