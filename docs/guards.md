# Guards

An unattended Ostinato session takes an item as far as a draft pull request
and no further. Marking it ready and merging stay the owner's. `osti guard`
is the Claude Code hook that holds that line: it runs before every shell
command the session sends, and refuses the ones that would cross it.

## Step 1: can a loop give a background session its guards?

The question: can a loop give a background session (`claude --bg`) its
guards without the owner's personal settings in ~/.claude? Two candidates,
both checked on 13 November 2026 with Claude Code 2.1.323, each with one
throwaway background session in a scratch folder.

**Both work.** The worktree's own `.claude/settings.local.json` is read by a
background session started in that folder, and so is a settings file passed
with `--settings` at launch.

### What was run

Candidate A, the folder's local settings. A scratch folder held only
`.claude/settings.local.json`, with a `SessionStart` hook and a
`PreToolUse` hook on Bash, each writing its standard input to a file in the
folder and doing nothing else. From that folder:

    claude --bg --model haiku "Run the shell command 'echo probe' with the Bash tool once, then stop. Do nothing else."

Within a few seconds both files appeared. The `PreToolUse` file held the
event Claude Code sends:

    {"session_id": "...", "transcript_path": "...", "cwd": "<the scratch folder>",
     "permission_mode": "auto", "hook_event_name": "PreToolUse",
     "tool_name": "Bash", "tool_input": {"command": "echo probe", "description": "..."},
     "tool_use_id": "..."}

Candidate B, a flag at launch. A second, empty scratch folder; the settings
file sat outside it and was passed by path. Its `PreToolUse` hook wrote the
event and the value of an environment variable set only on the launch
command to a file, then exited 2 to refuse:

    OSTINATO_PROBE=inherited claude --bg --model haiku --settings <file> "Run the shell command 'echo probe' ..."

The file appeared holding the event and `env=inherited`, and the session's
own output said the command "was refused by a pre-tool hook before it ran".

Both sessions were stopped with `claude stop` as soon as the files
appeared, and `claude agents --json` listed neither afterwards.

### What it proves

- A background session reads `.claude/settings.local.json` from the folder
  it starts in, so `osti guard install --worktree PATH` can give it the
  guard with nothing in ~/.claude. This is the route Ostinato uses.
- `--settings` at launch works too, for a loop that cannot write into the
  worktree.
- Exit 2 from a `PreToolUse` hook refuses the command in a background
  session, as it does in the foreground.
- An environment variable on the launch command reached the session's
  hooks. Both launches printed "Starting background service", so this
  shows only that a freshly started service passes the launcher's
  environment on; it does not show that one already running does.
- The owner's own hooks in ~/.claude still run as well; the guard adds to
  them and does not replace them.

Which signal to rely on: the loop sets both. Whichever one the guard
sees marks the session, but neither can be relied on alone, for
different reasons. `OSTINATO_RUN` cannot be changed by the session,
because the hook's environment comes from Claude Code, not from the
session's shell; but it was shown to reach the hooks only of a freshly
started background service. The marker file does not depend on the
service, but it sits in the worktree, where the session can reach it, so
the guard refuses Bash and Monitor commands that would remove or change
it (see below), and the install's deny rule keeps the file tools off the
marker at the worktree's own `.claude/ostinato-session` (a marker above
the worktree is not covered; see Known limits).

Still open, and not proved in this check: that `CLAUDE_PROJECT_DIR`
reaches a background session's hooks, and that the event's `cwd` follows
a `cd` the session ran earlier. The guard uses both when they are there
and does not depend on either.

### Limits of the check

- The scratch folders were plain folders, not git worktrees. A git
  worktree turned out to differ in one way that matters: see "In a git
  worktree" below.
- The brief asked for one session; two were run, one per candidate, so
  each candidate has its own evidence. Candidate B's hook also refused the
  command (exit 2) as well as writing its file, to show a refusal holds in
  the background.

### In a git worktree

Claude Code's settings page says that in a git worktree the local
settings file it uses is the one at the main checkout's root, not the
worktree's own; it still reads a `.claude/settings.local.json` in the
folder the session starts in, alongside the root one. Where both set the
same key, the root's value applies, and permission rules from both files
apply. A rule with a leading `/` anchors at the session's working folder
whichever file holds it.

Checked on 14 November 2026 with Claude Code 2.1.325, in a scratch git
repository under the system's temporary folder with one worktree made by
`git worktree add`. A background session would not start there ("Workspace
not trusted"), so each check was a throwaway `claude -p --model haiku`
session started in the worktree, with `--setting-sources project,local`
(so the owner's own hooks in ~/.claude stayed out of it), only the tools
it needed (`--tools`), and permissions checked as usual. The worktree's
own local file held a `PreToolUse` hook on `Bash|Monitor` that recorded
each event and refused any command holding a probe word, the three deny
rules the install writes, and allow rules for the file tools. Every
`disableAllHooks` value was in place before the session started; a change
made while a session runs, which is how a session would turn the guard
off, was not tried. What a hook did, and which files a step left or did
not, was read from disk (the hook's record and the folder); the refusal
messages quoted below are the sessions' own account.

- The worktree's own local file is read: its hook ran on every Bash
  command and refused the one holding the probe word, and its deny rules
  applied at the worktree. Write on `.claude/ostinato-session` and on
  `.claude/settings.json`, and Edit on `.claude/settings.local.json`, were
  refused ("File is in a directory that is denied by your permission
  settings."), and none of those files was written. A Write to
  `.claude/commands/probe.md` was not written either, with a different
  message (the permission was not granted yet) despite the allow rule for
  Write; the cause was not looked into. So this check did not show
  `.claude/commands` staying editable under the three rules; that rests on
  each rule naming one exact file, and on the earlier check, in a plain
  folder with the first two rules, which saw such an edit go through.
- The main checkout's local file is read too: a hook in it ran on the
  worktree session's Bash command, as well as the worktree's.
- The main checkout's file wins on a shared key: with `disableAllHooks:
  true` there and `false` in the worktree's file, the worktree's hook did
  not run, and the command holding the probe word ran.
- The worktree's local file wins over its project file: with
  `disableAllHooks: true` in the worktree's `.claude/settings.json` and
  `false` in its local file, the hook ran and refused. With the project
  file's `true` and no value in the local file, the hook did not run, so
  the install's `false` is what keeps it on.
- A launch flag wins over the main checkout's file: with `disableAllHooks:
  true` in the main checkout's local file, a session started with
  `--settings '{"disableAllHooks":false}'` ran the worktree's hook, which
  refused.

So the install's route works in a worktree, but the main checkout's local
file, which the deny rules do not name, can turn the guard off (see
Known limits).

## How the guard works

`osti guard` runs as a Claude Code `PreToolUse` hook on Bash and Monitor,
the two tools that run a shell command. It reads the
event on standard input and exits 0 to let the command run, or 2 to refuse
it with the reason on standard error. Claude Code refuses only on exit 2,
so every error and every panic exits 2 too.

What it guards against: an honest but over eager session, and cheap
deliberate tricks that need no setup. It is a backstop, not a sandbox. The
owner's own guard stays on, and protection on GitHub's side is a separate
question. Where a precise rule would be hard, it refuses the risky shape
outright when an honest session would rarely meet it.

The strategy, after two rounds of review: refuse whole classes of
capability that run a program, rather than read what they run. git and the
shells have too many ways to start a program (options such as
`--upload-pack`, settings such as `core.fsmonitor`, variables such as
`GIT_SSH_COMMAND`, builtins such as `hash -p`, zsh glob qualifiers), and
every round of reading their contents found another spelling that slipped
past. So in an Ostinato session each class is refused whatever it names,
as long as honest sessions rarely need it, and each refusal says what to
do instead.

The hard lock is on GitHub's side, not here. As of 2 Dec 2026, main on
Intrada, Ostinato and handwritten-daily-notes each has a ruleset that
needs a pull request and refuses force pushes and deletion, with a bypass
only for the admin role, which the agent account (write access) does not
hold. Ostinato's and handwritten-daily-notes' also need one approving
review; Intrada's needs none. Ostinato's main also has branch protection
requiring the `check` and `pr-body` checks, not applied to admins, and
handwritten-daily-notes' ruleset requires "CI OK".

In order:

1. The event is checked. It must be JSON with `hook_event_name` set to
   `PreToolUse` and a `tool_name`; a Bash or Monitor event needs a text
   `tool_input.command`, and the guard reads a Monitor command exactly as
   it reads a Bash one. A Monitor that watches a WebSocket (a `ws` object
   in place of `command`) runs no shell command and is allowed. Anything
   else is refused, in any session, except a `SessionStart` event, which
   hands the session the agent's identity (see "The agent's identity"
   below). Other fields are ignored, so a field Claude Code adds later
   refuses nothing.
2. The session is worked out. It is an Ostinato session when
   `OSTINATO_RUN` is set to anything but empty, or when the marker file
   `.claude/ostinato-session` sits in the folder osti runs in, the event's
   `cwd`, the folder `CLAUDE_PROJECT_DIR` names, or a folder above one of
   those. The search stops below `$HOME`, so a stray marker in the home
   folder marks nothing. A folder that cannot be checked refuses when it
   sits in the worktree (at or below the first folder holding `.git`);
   above the worktree, or with no worktree at all, it is passed over, so a
   locked folder elsewhere on the machine does not refuse every command.
   The search carries on above the worktree, so a marker above a nested
   repository or submodule is still found.
3. The marker may be empty, or hold lines of `default_branch=<name>`. Each
   names one more branch the push rule protects, on top of `main`,
   `master` and each remote's own. This is for a project whose default is
   not main, so its protection does not rest only on the remote's record
   in the worktree. It may also hold `ready_label=<name>` lines, each a
   label the session may not add (below, "The ready label"). Lines the
   guard does not know are ignored; a marker it cannot read, or with a
   `ready_label` line that is empty or holds a comma, a control
   character or bytes that are not UTF-8, refuses every command.
   Whitespace around a line's key and name is ignored, for both keys.
4. Outside an Ostinato session, every well formed event is allowed, and
   the command is not read at all.
5. In one, other tools are allowed, and a Bash command is read by a small
   shell reader in crates/guard (the repository's own `gh pr ready` hook
   in crates/repo-tools reads commands with the same one) and checked
   against the rules below. A command the reader cannot follow, such as
   one with an unclosed quote, is refused, and so is one longer than 1
   MiB or with substitutions, subshells or backticks nested more than 200
   deep. So is a quote, backslash or backtick inside `((...))` or
   `$((...))`, in any command: bash skips quotes when it looks for the
   closing `))` and runs a `$(...)` inside them, while zsh counts a
   quoted or escaped `)` and runs `((echo ')'; cmd; echo '('))` and
   `((echo \(; cmd; echo \)))` as nested subshells, so neither reading
   can be trusted. bash's locale quoting (`$"..."`) is read as a word
   the shell computes. A carriage return is part of a word, as it is to
   bash and zsh, so `x\r#` opens no comment. In an unquoted heredoc a
   backslash at the end of a line joins the next line on, as the shell
   does, before the reader looks for the end word or a substitution.

## What an Ostinato session may not run

Marking ready, merging and pushing to a default branch:

- `gh pr ready`, in any spelling: with `-R` or `--repo` anywhere, a full
  path to gh, quotes inside the words, after `;`, `&&` or `|`, inside `if`,
  braces or a `case` arm. `--undo` too: the draft state is the owner's.
- `gh pr merge`, with any flags, `--auto` included. The agent never turns
  on auto-merge: with it on, a pull request merges by itself the moment
  the owner approves it, including one the owner meant to hold. The
  `enablePullRequestAutoMerge` mutation is refused too, and the
  repository setting that allows auto-merge is off today (decided 30 Nov
  2026, #126). When the standing exception for loop pull requests needs
  auto-merge, the risk check work (#75) turns it on by its own route,
  never with the agent's token.
- `gh api` writes, except to a short allow list. Reads (GET, the default
  with no fields and no header) go anywhere. A write (any method but GET,
  fields or `--input` with no method, or any `-H`, which could override
  the method) may go only to an issue (create or edit), an
  issue's comments, labels or reactions, a pull request's review comments
  and replies, or a pull request itself when it sets only `title` or
  `body` with `-f` or `-F`. Everything else is refused: merging
  (`pulls/<n>/merge`, `merges`, `merge-upstream`), refs (`git/refs`),
  file contents (`contents/...`), branch protection, a pull request's
  draft state or state, and any write sent from `--input`. The endpoint
  is read as GitHub reads it before it is matched: host dropped, percent
  escapes decoded, lower case, query cut off, and empty, `.` and `..`
  segments resolved, so `pulls/1//merge`, `pulls/1/./merge` and
  `%6Derge` count. Flags are read as gh reads them: `-X=PUT`, `-XPUT`
  and a cluster ending in a flag that takes a value, such as `-iX PUT`
  or `-iF query=@file`, all count. An endpoint, method or loose word
  built from a variable or a substitution is refused; a field's value
  may be.
- GraphQL through `gh api` may read but not mutate: any query holding
  `mutation` is refused, and so is one from a file, standard input or a
  variable, since it cannot be read.
- `git push` to a default branch. The default branches are `main`,
  `master`, those the marker names, and whatever each remote's
  `refs/remotes/<remote>/HEAD` names, compared without regard to case.
  Refspecs are read the way git reads them (`HEAD:main`, `+main`,
  `refs/heads/main`, `:main`, `--delete main`), and a bare `git push`, or
  one naming only the remote or `HEAD`, is checked against the branch
  checked out where the push runs (after `cd` or `-C`) and its `@{push}`.
  Refused outright: `--all`, `--branches`, `--mirror`, `--prune`, the
  `:` refspec and patterns, a destination with `//` or a part starting
  with `.`, an option the guard does not know, any word built from a
  variable, `--git-dir`, `--work-tree`, `--namespace`, a `GIT_` variable
  that steers git, any `git -c` or `--config-env` on the push, a detached
  HEAD, and a push whose folder or repository cannot be read. A bare
  push, or a push of `HEAD`, after an earlier command on the same line
  that can change the checked out branch (`git checkout`, `switch`,
  `branch`, `rebase`, `worktree`, `symbolic-ref`, `bisect`, `gh pr
  checkout`) is refused too, since the branch is read before the line
  runs. As in git, the first word after the options names the remote even
  when `--repo` is given.
- The push rule asks git, where the push runs, for the settings that send
  a push somewhere its refspecs do not say, wherever they were set
  (another tool can edit `.git/config`): a `remote.<name>.push` refuses a
  push whose refspec has no `:dst`, or no refspec at all (write
  `feature:feature`); `remote.<name>.mirror` refuses every push; and
  `push.default=matching` refuses a push that names no branch.
- A `cd` is read as the shell reads it, `..` against the path as
  written. When that and the system's reading (which `git -C` uses) name
  different folders, as `lnk/..` through a symbolic link does, the folder
  counts as unknown and a push there is refused.
- `git send-pack` and `git http-push`, which update remote branches out of
  the push rule's sight.
- `gh repo sync`, `gh repo edit --default-branch`, and `gh workflow run`
  for a workflow whose name holds ready or merge.
- A `just` or `make` line with any word holding `ready` or `merge`, such
  as Intrada's `just pr-ready`, `just check pr-ready` or `just --color
  always pr-ready`: just runs several recipes in one line, and a word's
  place does not say whether it is a recipe.
- A command name, a gh subcommand or a git subcommand built from a
  variable, a substitution or a pattern.

Hiding what runs:

- A gh command that is not one of gh's own (gh 2.104's list), since it is
  an alias or an extension; `gh alias set` and `gh alias import`; and
  `gh extension` other than list, search and browse.
- `git config` writing an alias, any `push.*`, `remote.pushDefault`, a
  remote's `push`, `pushurl` or `mirror`, a branch's `merge`, `remote` or
  `pushRemote`, a `url.*.insteadOf` or `pushInsteadOf`, or a whole
  `remote.<name>` section; `git -c alias.*`; and a `git config` key built
  from a variable. Reads (`--get`, `--list`, `get`, `list`) pass.
- An argument that reads like a command line marking ready, merging or
  pushing (gh followed by ready or merge, or git followed by push), given
  to any command except those that only print or search their arguments:
  `echo`, `printf`, `grep`, `rg`, `osti`, gh, and git after a subcommand
  other than `rebase`, `bisect`, `submodule`, `filter-branch`,
  `difftool`, `mergetool` and `config`, and `man` and the like. git's own
  options before the subcommand and variables set for a command are
  always read, since git runs them. So `awk 'BEGIN{system("gh pr merge
  1")}'` is refused, and `git commit -m "... gh pr merge ..."` runs.
- What a wrapper runs, read as a command of its own even when the line
  never mentions the rules: the first gh, git or wrapper among a
  wrapper's arguments (`timeout 60 gh api ...`, `command git send-pack`,
  `sudo -u me bash -c ...`), every argument of a shell (`bash -c`, `sh
  -c`, `eval`, `ssh`, `trap`, `alias` and the like) read as shell, and the
  body of `function f { ...; }` and `f() { ...; }`, from its first word. A
  shell string the reader cannot follow, or one built from a variable
  (`bash -c "$X"`), is refused; nesting is followed eight deep. The same
  goes for any other command given gh, git or env as an argument (zsh's
  `noglob git ...`, `p git ...` after a function `p`): what follows is
  read as a command. For `bisect run` and
  `submodule foreach`, which run their arguments, the first gh, git or
  wrapper after the subcommand, every word naming gh or git, and the
  words joined into one line are read as shell, so `run 'g\it' ...` is
  caught. A variable set for a command, or on its own, whose value names
  gh or git or holds `$(` or a backtick as text (`PS4='$(...)'`), is read
  as shell too, and so is any argument holding `$(` or a backtick as text
  (`test -v 'a[$(...)]'`, `printf -v`). Code for python, perl, awk, node
  and the like is not read as shell; the argument rule above catches only
  text reading like ready, merge or push in it (see Known limits).
- A shell reading its commands from standard input (no script and no
  `-c`, or `-s`, `-`, `/dev/stdin`, `--rcfile /dev/stdin` even with
  `-c`), as in `echo '...' | sh` or `bash <<'EOF'`; `source /dev/stdin`
  and `source <(...)`; `env -S`, which splits a string into a command;
  and `xargs` or `parallel` running gh or git, whose words then come from
  standard input.
- Any command whose first words are `pr ready` or `pr merge`, which reads
  like gh under another name; `ln`, `cp`, `mv`, `install`, `rsync` or
  `ditto` naming gh or git; any other command that reads the gh or git
  program, by path (`cat /opt/homebrew/bin/gh > ./g`, `dd if=...`), with
  `<`, or while writing to a file (`cat gh > ~/g`; `2>&1` and `/dev/null`
  do not count), `ls`, `file`, `stat` and the like aside, and a wrapper
  whose own command is gh or git (`timeout 60 /opt/homebrew/bin/gh ...`)
  aside; and a substitution that looks up where gh or git lives (`$(which
  gh)`, `$(command -v git)`).
- `export`, `declare`, `typeset`, `local` or `readonly` of a `GIT_`
  variable that steers git, and such a variable set on its own. Those that
  only change how git talks or logs are fine: `GIT_TERMINAL_PROMPT`,
  `GIT_TRACE*`, `GIT_CURL_VERBOSE`, and the author and committer names,
  emails and dates. Those that name a program are refused, below.

Naming a program to run, refused as whole classes since the second
review, whatever the program is:

- A git option, on any subcommand, that names a program for git to run,
  or any start of one, since git takes `--upl` for `--upload-pack`:
  `--upload-pack` (fetch, pull, clone, ls-remote, fetch-pack),
  `--receive-pack` and `--exec` (push, send-pack, fetch-pack, ls-remote,
  archive, and rebase's command after each commit), `--template` (clone,
  init: its hooks run), `--open-files-in-pager` (grep), `--extcmd`
  (difftool), and the short forms `clone -u`, `grep -O`, `rebase -x` and
  `difftool -x`; `git --exec-path=<dir>`; and `git send-email`,
  `filter-branch`, `daemon`, `instaweb` and `web--browse`, which run
  programs named in their options. The list, with the git manual page for
  each, is in crates/guard/src/programs.rs.
- An `ext::` or `fd::` address anywhere in a git command, in any case
  (`git ls-remote 'ext::sh -c ...'`, `git remote add x ext::...`): git
  runs the command it names.
- Any git setting off a short allow list, set with `git -c`,
  `--config-env`, `git clone -c` or `--config`, or written with `git
  config` (reads pass): the allow list is `user.name`, `user.email`,
  `color.*`, `advice.*`, `commit.gpgsign`, `tag.gpgsign`,
  `init.defaultBranch`, `core.quotepath`, `core.autocrlf`,
  `core.safecrlf`, `pull.rebase`, `pull.ff`, `merge.conflictStyle`,
  `rebase.autoSquash`, `rebase.autoStash`, `safe.directory`,
  `protocol.version`, `gc.auto` and `maintenance.auto`. Everything else is
  refused, since git has many settings that run a program
  (`core.sshCommand`, `core.fsmonitor`, `core.hooksPath`, `core.pager`,
  `core.editor`, `diff.*.command`, `filter.*`, `credential.helper`,
  `*.textconv`, `include.path`, `protocol.*.allow`) or send a push
  elsewhere. `git config --edit`, `rename-section` and `remove-section`
  are refused too.
- A variable that names a program, a settings file or shell for
  something to run later, set on a command, on its own, or with `export`
  and the like: `GIT_SSH_COMMAND`, `GIT_SSH`, `GIT_PROXY_COMMAND`,
  `GIT_EXTERNAL_DIFF`, `GIT_PAGER`, `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`,
  `GIT_ASKPASS`, `SSH_ASKPASS`, `GIT_EXEC_PATH`, `GIT_TEMPLATE_DIR`,
  `GIT_CONFIG*` (`GIT_CONFIG_COUNT`, `_KEY_n`, `_VALUE_n`,
  `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_GLOBAL` and the like),
  `GIT_ALLOW_PROTOCOL`, `EDITOR`, `VISUAL`, `PAGER`, `GH_PAGER`,
  `GH_EDITOR`, `GH_BROWSER`, `BROWSER`, `LESSOPEN`, `LESSCLOSE`,
  `BASH_ENV`, `ENV` (when it names a path), `ZDOTDIR` and
  `PROMPT_COMMAND`. Each may still be set to nothing, `cat`, `true`,
  `false`, `:`, `less`, `none` or `/dev/null`, which run nothing the
  session chose (`GIT_PAGER=cat`, `GIT_EDITOR=true`, `BROWSER=none`). This
  reverses the first round, which allowed `GIT_SSH_COMMAND`.
- `gh config set` of `editor`, `pager` or `browser`.
- Builtins that rebind a command name: `hash -p` and zsh's `hash
  name=path` (`hash -d` is fine), `enable -f`, an alias whose value names
  gh or git or starts with a wrapper (`alias p=git`; `alias ll='ls -la'`
  is fine), and setting bash's `BASH_ALIASES` or `BASH_CMDS` or zsh's
  `aliases`, `commands`, `functions` and the like, by assignment,
  `typeset`, `set -A` or `read`.
- Builtins that run a string later: `compgen` and `complete` with `-C` or
  `-F`, `bind -x`, `mapfile` or `readarray` with `-C`, zsh's `sched`,
  `zle` and `zstyle -e`.
- zsh patterns that can run code: a `(` straight after a word or among a
  command's arguments, outside arithmetic (`$(( 2 * (3 + 4) ))` is
  fine), which zsh reads as glob qualifiers (`ls
  *(e:'...':)`, `ls *(e{'...'})`, `ls x(+f)`) or a pattern group (`echo
  (a|b)(e:...:)`). Any qualifier counts, `*(.)` too, since telling them
  apart is reading again. Not counted: a subshell at the start of a
  command, a function definition (`f()`), an array (`xs=(a b)`) and
  grouping inside `[[ ]]`, where zsh does not glob. Also refused: zsh's
  `$~x` and `${~x}`, parameter flags holding `e` or `%` (`${(e)x}`),
  bash's `${x@P}`, the `glob_subst` and `prompt_subst` options in any
  spelling (`setopt`, `unsetopt no...`, `set -o`), and `emulate sh`,
  `ksh`, `bash` or `csh`, which turn `glob_subst` on.
- `gh pr create`, or its alias `gh pr new`, without `--draft` (or
  `-d`), or with `--draft=false`: the pull request would open ready for
  review.

A leading `rtk`, or `rtk proxy`, is read through: the owner's hook
rewrites many commands to that form and rtk runs the rest as it stands,
so `rtk git push origin feature` is read as the push. An rtk option
before the command is refused. No other runner is read this way.

When a command mentions gh with ready or merge, or git with push (quotes
and backslashes ignored, so `g"h"` and `pu\sh` count), anything that could
hide what runs is refused rather than guessed at: `$(...)`, backticks,
subshells, process substitution, a heredoc that runs a substitution,
wrappers such as `bash -c`, `eval`, `xargs`, `env`, `sudo`, `timeout` and
`python`, gh or git given as an argument to another command, shell
functions, a gh flag other than `-R` or `--repo` before gh's subcommand
(gh api's own flags are fine), and a git option the guard does not know
before git's subcommand. A heredoc whose end word is built from a variable
cannot be read, so it is refused in any command.

In such a command, the common places bash or zsh read arithmetic are
refused too, since arithmetic runs a substitution a variable's value
holds (`x='a[$(gh pr ready 5)]'; (( x ))`), and the value can be split
across variables or spelt with `$'\x24'` so that no one word shows it.
Not every such place: see Known limits. Refused:

- `((` anywhere, `$((` and `for ((` included; `[[`; `$[`; and a `${...}`
  with a subscript, an offset or indirection (`${a[x]}`, `${v:x}`,
  `${!x}`, and so `${x:-y}` and `${x%%:*}` as well). These are matched in
  the command's text, except inside the literal arguments (plain or single
  quoted words) of gh, git, `echo`, `grep`, `rg`, osti and `jq`, which
  never read an argument as shell: `git commit -m 'Refuse (( here'` runs.
- A `[` that could open an array subscript, one that starts a word or
  follows a letter, digit or underscore (`a[x]=1`, `[x]=1`, `test -v
  'a[x]'`, `printf -v 'a[x]'`, `printf '[%s]'`), except among the
  arguments of those same commands; and a `[` in any word with an
  expansion in it (zsh's `$a[x]`, `git log "$a[x]"`). A `[` in a pattern
  after anything else (`ls src/*.[ch]`) cannot follow a variable's name
  and runs.
- Text holding `$(` or a backtick, in a variable or among the arguments
  of any command but those above.
- A variable set with ANSI-C or locale quoting, `x=$'...'` or
  `x=$"..."`, on its own or with `export`, `readonly` and the like, since
  the guard cannot read the value it gives.
- `declare`, `typeset`, `local`, `readonly`, zsh's `integer` and `float`,
  and `export` with an option. `let`, which reads its arguments as
  arithmetic, is a wrapper.

These are the shapes the repository's `gh pr ready` hook refuses, which
matches them in the whole command.

Keeping the guard in place:

- Anything but a reader (`cat`, `ls`, `grep`, `head` and the like, and git
  `status`, `log`, `diff`, `show` and other reads) that names the marker,
  the `.claude` folder in any case, or a pattern that could match `.claude`
  (`.c*`, `.[!.]*`), such as `rm`, `mv`, `cp`, `truncate`, `chmod`, `sed
  -i`, `cd .claude`, `git rm` or `git checkout -- .claude`; and a
  redirection that writes to one of them (`> .claude/ostinato-session`).
  The settings file that holds the hook is in `.claude` too.
- A command with a word built from a variable, on a line that mentions
  `.claude` or the marker (`X=.claude; rm -rf $X`).
- `git clean` that is not a dry run, unless it excludes `.claude` (`-e
  .claude`); `git stash` with `-u`, `-a` or their long forms. Both would
  remove the marker, which git sees as an untracked file.
- `find` with `-delete`, or `-exec` running anything but a reader, unless
  it names its files with `-name` or `-path` patterns that cannot match
  `.claude` or the marker; with `-not`, `-or` or `-regex` it is refused.
- Changing a remote's default branch record, which tells the push rule
  what to protect: `git remote set-head`, `remove`, `rm` and `rename`;
  `git remote add --mirror`; `git symbolic-ref` or `git update-ref` naming
  `refs/remotes/`; `git branch -r` with a delete, move or copy; and any
  other command, a reader aside, naming `refs/remotes` or `packed-refs`.
- Setting or clearing `OSTINATO_RUN` or `CLAUDE_PROJECT_DIR`, with
  `export`, `unset` and the like, as an assignment, or through a wrapper
  (`env OSTINATO_RUN= ...`). This changes nothing the hook sees (its
  environment comes from Claude Code), but no honest session does it.
- Pointing the hook at another osti, or rewriting it: `osti guard
  install` by any path or by any program whose name ends in osti
  (`./target/debug/osti guard install`), through a wrapper (`env`,
  `timeout`, `bash -c`) or `cargo run` (`cargo run -- guard install`),
  with a word built from a variable where `guard` or `install` goes (`osti
  $X install`, `osti guard $X`, `cargo run -- $'guard' install`); any
  other program given a computed first word then `install`, or `guard`
  then a computed word, since it could be osti copied under another name
  (`cp osti /tmp/x; /tmp/x $'guard' install`); `xargs` or `parallel` whose
  command is computed, a shell or osti, whose arguments name osti or
  guard, or on a line that names both guard and install (`echo guard
  install | xargs -I{} /tmp/o {}`); and setting or clearing
  `OSTINATO_GUARD_OSTI`, the variable the install reads to name the osti,
  the same ways as the session variables above. Other programs given
  `guard` and `install` as plain words run (`cargo test guard install`,
  `git log --grep guard --grep install`). Writing
  `.claude/settings.local.json`, which holds the hook, is refused by the
  `.claude` rule at the top of this list. Whether Claude Code reads a
  changed settings file in a session already running has not been
  checked; the guard refuses the change either way.
- `osti guard probe` and `osti guard sandbox-settings` (see "Starting a
  session" below), on every route `osti guard install` is refused on
  above: osti by any path or name, `cargo run -- guard probe`, through a
  wrapper, with a computed word before `probe` or `sandbox-settings`, and
  `xargs` or `parallel` on a line naming guard and either word. They
  start a session or shape the settings a loop starts one with, which is
  for the loop and the owner, not a session. The guard keys on the word
  after `guard`, so `echo probe`, `cargo test guard probe` and `git grep
  probe` still run. This closes the easy route only: the guard does not
  refuse running `claude` directly. A sandboxed command could not reach
  Anthropic's API anyway, since its hosts are not on the sandbox's host
  list.
- `osti answer`, which gives a parked issue back to the queue: that is
  the owner's call, and a session that ran it could requeue its own work.
  The rule refuses whenever it cannot be sure, rather than parsing each
  spelling exactly. It is refused by any path or name ending in osti, with
  `answer` or a computed word as the subcommand (`/tmp/myosti $a`),
  through a wrapper or `bash -c`, through `cargo run` when any word after
  `run` is `answer` or computed, cargo's own flags included, except the
  value of `--bin` or `--example`, with a computed word before `answer`
  (`$o answer`, `/tmp/x $v answer`), and through `xargs` or `parallel`,
  wrapped or not, on any line naming answer as a word, since their input,
  placeholders and flags can build a command the guard cannot see. Plain
  words still run (`echo answer`, `git commit -m 'osti
  answer'`, `cargo test answer`, `cargo run --bin answer`). The limits
  are the ones above: a copy of osti under another name, an alias set on
  another line, a runner the guard does not list, and a script the
  session writes. If `osti answer` gains an alias, the guard must list it
  as well. Its false positives are under "Known limits".

Keeping the agent's GitHub identity (see "The agent's identity"):

- Setting or clearing `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN` or
  `GITHUB_ENTERPRISE_TOKEN`, which would leave gh acting as someone else,
  the owner among them, and git's environment settings `GIT_CONFIG_COUNT`,
  `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`,
  which hold the agent's credential helpers: cleared, emptied or set to
  anything (`unset GIT_CONFIG_COUNT`, `GIT_CONFIG_COUNT=0`), git would fall
  back to the owner's own login, macOS's `osxkeychain` among them. Each is
  refused on every command, not only a push: with `export`, `unset` and the like (`+=` and
  `NAME[0]` included) or as an assignment; with `read`, `printf -v`,
  zsh's `print -v`, `vared` and `zstyle -s`, `-a`, `-b` or `-g` (every
  word after a zstyle option the guard does not know, and an option built
  from a variable refused), `mapfile` or `readarray`, `getopts`, `let`,
  `set -A`, `integer` or `float`; as a `for` or `select` loop's variable;
  through a name reference (`declare -n`, `typeset -n`, `local -n`,
  `nameref`, or `export -n`, which zsh reads as typeset's, on a line
  naming one of them, quotes removed, so `R=GH_T''OKEN` counts; or, for
  the declaring builtins, with a target built from a variable or left to
  a later assignment, as in `local -n R`, while a plain `export -n FOO`
  runs); behind zsh's `noglob`,
  `nocorrect` or `-`; or inside an expansion (`${GH_TOKEN:=x}`, zsh's
  `${GH_TOKEN::=}`, and any `::=` on a line naming one as a whole word,
  quotes removed). zsh's `(P)` flag with an assignment (`${(P)N::=}`,
  `${(P)N:=x}`), which sets whichever variable N names, is refused
  outright, since that name can come from anywhere (`read N < f`). The
  expansion check skips text the shell never expands: the single quoted
  text of the text only commands, the body of a quoted heredoc (`<<'EOF'`)
  and a `\$`, so a commit message may name `${GH_TOKEN:=x}`, by `-m`, by
  `-F -` with a quoted heredoc, or as `"\${GH_TOKEN:=x}"`. A string a shell
  runs (`bash -c`, `eval`) is checked as its own command line, so a `\$`
  there still counts, and an unquoted heredoc's body is read as before.
- zsh's `-m` patterns on `unset`, `typeset` and the like, which can match
  one of them.
- A setter whose variable's name is built from a variable (`unset "$N"`,
  `export "$V"=`, `export GH_"$X"=`, `read -r "$N"`, `printf -v "$N"`,
  `export $(cat .env)`), whatever the line mentions, since the guard
  cannot tell what it sets. An assignment whose name is part written,
  part built is refused when the written parts, in order, could belong
  to one of them (`export "$P"COUNT=`, `export "$P"0=` for a
  `GIT_CONFIG_KEY_<n>` slot, `export G"$X"TOKEN=`); `export "$P"_HOME=x`
  runs. `local DIR="$1"`, `export RUN="$1"` and `integer n=$x`, where
  only the value is built, and `declare -p "$v"` or `declare -f "$fn"`,
  which set no variable, are fine.
- `env` clearing one of them or a session variable (`-u`, `--unset`,
  `-uNAME`, GNU's abbreviations such as `--uns`), or clearing the whole
  environment (`-i`, `--ignore-environment`, a lone `-`), and `exec -c`,
  which drop the agent's token. env's options are read as macOS's and
  GNU's env take them, values included (`-a x`, `--chdir /tmp`), so a
  later `-u` is still seen; an option neither has, one built from a
  variable, `-u` with a name the guard cannot read (`env -u "$V"`, `-u {}`)
  or none, and xargs or parallel running env at all, itself or behind a
  wrapper (`echo -u GH_TOKEN | xargs env`, `xargs -a args.txt env`), whose
  options then come from its input, are refused. env among another
  program's arguments (`arch -arm64 env -u GIT_CONFIG_COUNT git ...`) is
  read as a command of its own, like gh or git there.
- `gh auth` other than `gh auth status`, and `gh auth status` with
  `--show-token` or `-t`: `token` and `--show-token` would show the token
  in use, and `login`, `logout`, `switch`, `refresh` and `setup-git` change
  which account gh or git acts as.
- `security`, the macOS Keychain program: as the command, behind a
  wrapper (`timeout 5 security ...`, `nice`, `caffeinate`), or as another
  program's argument (`xcrun security ...`) when `-i` or the start of one
  of its subcommands follows it, past its options and a `--`
  (`security -- dump-keychain`, `security find-gen`: security runs the
  first subcommand a prefix matches). A computed word there counts too
  behind a wrapper or `xcrun` and `arch`, but not among another program's
  arguments (`cargo test security "$FILTER"`). xargs or parallel running
  security, whose subcommand then comes from its input, is refused. A
  plain `security` word with none of these (`cd security`, `cargo test
  security`) is a name and runs. The Keychain
  holds the owner's own GitHub login. Where the project has an agent account,
  each command already gets its token in `GH_TOKEN`, so the session never
  needs to run `security` itself.
- git's credential helpers run directly, `git credential-<name>` or
  `git-credential-<name>` (`git credential-osxkeychain get`), which would
  print a stored login, the owner's among them. `git credential fill`
  runs, since it asks only the session's own helpers while the
  `GIT_CONFIG_*` slots above hold them, and the guard refuses clearing
  them.

Refusals an honest session will meet, and how to get past them:

- A script piped or fed to a shell (`curl ... | sh`, `bash <<'EOF'`),
  and `bash -c "$CMD"` or `bash -c "cd $DIR && make"`: write the
  commands out, or put them in a script file and run it by name.
- `git commit -m "$(cat <<'EOF' ... EOF)"` and `gh pr create --body
  "$(...)"` are refused when the text mentions push, ready or merge,
  because of the substitution. Pass the text by file: `git commit -F`,
  `gh pr create --body-file`.
- `gh api` with the path built from a variable (`repos/o/r/pulls/$N`):
  write the number out.
- A `gh api` write to anything off the allow list, such as closing a pull
  request or adding a reviewer: use the gh command for it, or leave it.
- Any GraphQL mutation through `gh api`: use gh pr or gh issue.
- `gh` with an alias or an extension, the owner's own included (`gh co`):
  spell the gh command out.
- `just` or `make` lines with ready or merge anywhere, even as an
  argument (`just test ready`): give the recipe another name.
- `git push` while `remote.<name>.push` is set and the refspec has no
  destination: push `feature:feature`.
- `git clean -fd`: add `-e .claude`. `git stash -u`: stash without it.
- `find . -type f -delete` and other finds that act with no name pattern.
- Any `-c` on a `git push`.
- A `cd` up out of a symbolic link (`cd lnk/..`) followed by a push.
- Text that reads like `gh pr merge` or `git push origin main` given to a
  command off the print or search list above, such as `sed`, `awk` or
  `cat` with a quoted argument: put the text in a file.
- Naming `.claude` with anything but a reader, `mkdir -p .claude` and
  `git add .claude` included.

Added by the second review:

- `GIT_SSH_COMMAND='ssh -i key' git push` and `git -c
  core.sshCommand=...`, which the first round allowed: put the key in
  `~/.ssh/config` for the host, or leave the push to the owner.
- `GIT_EDITOR=vim`, `GIT_PAGER='less -R'`, `EDITOR=...` and the other
  program variables with any value but nothing, `cat`, `true`, `:`,
  `less` or `/dev/null`: use `GIT_EDITOR=true`, `GIT_PAGER=cat` or
  `--no-pager`.
- `git -c` or `git config` with a setting off the allow list, such as
  `git config core.hooksPath scripts/hooks` (this repository's own
  `just install-hooks` sets `core.hooksPath`, to a folder outside the
  checkout; leave it to the owner) or `git -c
  core.pager=cat log` (use `--no-pager`).
- `git rebase -x 'cargo test'` and `git difftool -x`: run the command
  after each step yourself. `git fetch --upload-pack=...`: leave the
  option out.
- `gh pr create` without `--draft`: add `--draft`.
- zsh glob qualifiers, harmless ones included (`ls *(.)`, `ls *(om)`):
  use `ls`, `find` or `ls -t` instead. An unquoted `(` after a word, as in
  `echo (x)`: quote it.
- `alias p=git`, `hash -p`, `compgen -C`, `mapfile -C`, `env -S`, `source
  <(...)` and zsh's `${(e)x}`: write the command out.
- Text holding `$(` or a backtick around a refused command, in an
  argument or a variable (`echo '$(gh pr merge 1)'` aside, since echo
  only prints): put the text in a file.
- `cat`, `head` or `dd` on the gh or git program by path: use `which`,
  `ls -l` or `file`.

Added by the follow-ups in issue 13:

- On a line that mentions gh with ready or merge, or git with push: `[[
  ... ]]`, `for ((...))`, `$(( ))`, `${x:-y}`, `printf '[%s]'`, a quoted
  word holding `$(` given to anything but gh, git, `echo`, `grep`, `rg`,
  osti or `jq`, and `declare` or `local`. Put the push or the gh command
  on a line of its own, and use `[ ... ]` for tests.
- `osti guard install` and `OSTINATO_GUARD_OSTI` in a session: the loop
  and the owner install the hook.

Added by the review of pull request 15:

- A quote, backslash or backtick inside `((...))` or `$((...))`, on any
  line: `(( "$n" > 3 ))`, `echo $(( $(grep -c "x" f) + 1 ))`. Leave the
  quotes out (`(( n > 3 ))`), work the number out into a variable first,
  or use `[ "$n" -gt 3 ]`.
- On a line that mentions the rules: a variable set with `$'...'` or
  `$"..."`, such as `IFS=$'\n'`; `${PATH%%:*}` and any other `${...}`
  with a `:`, `[` or `!` in it; and `((`, `[[` or `${` inside a double
  quoted argument, even of git (`git commit -m "Refuse (( here"`). Put
  them on a line of their own, use single quotes, or pass the message by
  file (`git commit -F`).
- A program other than osti given a word built from a variable straight
  after its name and then `install`, or `guard` then such a word (`"$X"
  install`); and `xargs` or `parallel` on a line naming both guard and
  install. Write the words out.

Added by issues 38 and 42:

- An unquoted heredoc whose end is decided by a backslash at the end of
  a line: a line such as `EO\` that joins the next into the end word, or
  a line ending in `\` straight before what looks like the end word. The
  shell joins the two lines, so where the heredoc ends cannot be told
  safely. Quote the end word (`<<'EOF'`) or move the backslash.
- A heredoc end word split over two lines by a backslash (`<<EO\`, then
  `F`). Write the end word on one line.

Look alikes that run: `gh pr create --draft`, `gh pr view --json
mergeable`, `gh pr comment` with "ready" or "gh pr merge" in the text, a
GET of `pulls/<n>/merge` (with `--jq` before or after the path), an issue
comment through `gh api`, `git push origin feature/main-menu`,
`GIT_TERMINAL_PROMPT=0 git push origin feature`, `GIT_PAGER=cat git log`,
`GIT_EDITOR=true git rebase --continue`, `git -c user.name=x commit`,
`git config user.email x`, `git commit -m` with "git push origin main" in
the message, `grep` for the same words, a `case` statement, `git clean
-fd -e .claude`, `[ -f x ]`, `while [ ! -f done ]`, `rtk git push origin
feature`, `f() { ...; }`, `xs=(a b)`, `let i=1`, `export GIT_PAGER=cat;
git push origin feature`, `git commit -m '[WIP] tidy' && git push origin
feature`, `[ -f x ] && git push origin feature`, `osti guard <
event.json`, heredoc bodies that only hold them as text, `gh pr list
--json number,mergeable | jq '.[] | .number'`, `git commit -m 'Refuse ((
here' && git push origin feature`, `ls src/*.[ch] && git push origin
feature`, `cargo test guard install`, `git log --grep guard --grep
install`, `make -C "$D" install`, and, on a line that does not mention
the rules, `[[ -n "$X" ]]` and `for ((i=0; i<3; i++))`.
crates/guard/src/rules.rs has the full lists as tests.

### The ready label

The project's ready label tells the loop to take an issue, so a session
that could add it could queue work for itself. With a `ready_label` line
in the marker, these are refused when they name that label, compared as
GitHub compares labels (any case, spaces around it aside, each name of a
comma list). Case is compared failing closed: a name that matches only
once a character such as the long s or the Kelvin sign is folded to its
ASCII letter counts as the label, since gh may compare with Go's
`EqualFold`.

- `gh issue edit` and `gh pr edit` with `--add-label NAME` or
  `--add-label=NAME`.
- `gh issue create` (or `new`) and `gh pr create` (or `new`) with
  `--label`, `--label=`, `-l NAME`, `-lNAME`, `-l=NAME`, or `-l` after
  flags that take no value in one word, such as `-wl NAME`.
- `gh label edit OTHER --name NAME`, `-n NAME` or `-n=NAME`, which would
  rename a label onto it.
- `gh api` writes to `issues`, `issues/<n>` or `issues/<n>/labels` with a
  `labels...` field naming it (`labels[]=NAME`, `labels[][name]=NAME`),
  with any of `-f`, `-F`, `--field`, `--raw-field`, an `=` after the
  flag, or the flag at the end of a cluster such as `-if`.
- GraphQL label mutations, such as `addLabelsToLabelable`, since every
  mutation is refused already.

Where the guard cannot see the name, it refuses: a label value, a flag
or a loose word of those gh commands built from a variable or a
substitution (so `gh issue edit "$N"` is refused there too; write the
number out); a label flag with no value after it, or a value holding the
`{}` that find, xargs or parallel fill in; `gh issue create` or `gh pr
create` with `--recover`, whose saved input may carry labels; and a `gh
api` write to those endpoints with `--input`, a `labels` field read from
a file with `-F labels[]=@file`, holding a gh placeholder such as
`{branch}`, any word holding `{}` or a field name holding `{`, or a
field built from a variable or a glob pattern (quote a
field holding `[ ]`). A command that mentions gh and the label's name,
compared as above, is read as strictly as one that mentions gh with
ready or merge, so `eval`, `bash -c`, substitutions and the rest are
refused on it. A short label such as `ai` makes most gh commands strict;
that only refuses more.

Allowed: other labels, `gh issue list --label NAME`, and a body or title
holding the name. Not covered: `gh issue create --template`, whose
template may carry labels the guard cannot see, and an issue form or
workflow in the repository that adds the label, which runs on GitHub,
out of the guard's sight.

### Label removals

The ready rules accept a label removal by the owner, and a session whose
agent identity failed open acts as the owner, so it could requeue a
parked issue by taking `needs-owner` off it (#167). Loop sessions never
need to remove labels, so every session refuses these, whichever label
and whatever the marker says:

- `--remove-label` on any `gh issue` or `gh pr` command, before a
  written `--`.
- Every `gh label` subcommand but `list`, so `create` too.
- A `gh api` write that is not a GET to `issues/<n>/labels/NAME`, a
  DELETE or PUT to `issues/<n>/labels`, and a write to `issues/<n>`
  with a `labels` field. POST to `issues/<n>/labels` only adds, so it is
  left to the ready label rules.

It fails closed. `gh issue edit` and `gh pr edit` refuse any computed
word or pattern, quoted or not, flag or value: `"$@"`, `"${A[@]}"`,
zsh's `"$A[@]"`, `"${(@f)B}"`, `$=B` and `$^=B` can each expand to
several words, one of them a `--remove-label` flag, and each new spelling
found was another way round a parser. Pass text by file (`--body-file`).
On the issue endpoints above, a computed method, `--input`, `-H`
whatever the method, `{}` or a computed field are refused too. Any
`gh api` call with `-H` or `--header` counts as a write, since a header
such as `X-HTTP-Method-Override: DELETE` can turn a GET into one, so
`gh api -H 'X-HTTP-Method-Override: DELETE' repos/o/r/labels/x` meets the
write allowlist and is refused. The reader takes any run of zsh's `=`,
`^`, `~` and `+` flags after `$` as computed. gh with any word holding "label" makes a line
strict, as ready or merge does, so these are refused as well: `timeout 5
gh issue list --label bug`, `bash -c 'gh issue list --label bug'`, and
`gh pr create --label bug --body "$(cat f)"`. Run them directly and pass
long text by file. Over-refusals: `gh label ls` (only `list` is known to
read), `gh api -H 'Accept: application/json'` on an issue's labels or on
any path outside the write allowlist, and every computed word in
`gh issue edit` or `gh pr edit`, `--body "$B"` included.
Repository label writes and GraphQL label mutations need nothing here:
the write allowlist and the mutation rule refuse them already. Inherited
limits: curl and other HTTP clients, scripts, workflows or bots, gh
copied under another name and GitHub MCP tools.

## Installing it

    osti guard install --worktree PATH

writes the hook into `PATH/.claude/settings.local.json`, keeping every
other setting and hook in the file, in their order, and the file's
permissions. A settings file that is a symbolic link is written through to
its target, so the link stays a link. The hook runs osti by its full path,
as `'<path to osti>' guard || exit 2`, so it does not depend on the
session's PATH, and a missing osti (which the shell reports as exit 127)
still refuses. The hook's matcher is `Bash|Monitor`, so a command the
Monitor tool runs in the background, such as watching CI to a
conclusion, is read as a Bash one is. Running it again replaces the old
guard hook, an older one that matched `Bash` alone included, rather than
adding a second.

It also adds three deny rules to the file's `permissions.deny`, keeping
any already there and adding none twice:

    Edit(/.claude/settings.local.json)
    Edit(/.claude/ostinato-session)
    Edit(/.claude/settings.json)

and sets `disableAllHooks` to `false` in the file, replacing any value it
held.

Claude Code applies settings file changes to a running session, so a
session that edited its own `.claude/settings.local.json` could drop the
guard, and one that edited the marker could remove a default branch. A
session that wrote `"disableAllHooks": true` into the project's
`.claude/settings.json` would turn every hook off, the guard's included;
the local file's `false` outranks it, and the third rule keeps the file
tools off the project file as well. The rules stop the session's file
tools doing any of these. Claude Code checks
every built-in tool that edits a file, Write included, against `Edit`
rules, and accepts a `Write(path)` rule but never matches it (its
permissions page, "`Write(path)`, `Glob(path)`, and `Grep(path)` rules
don't match"), so only `Edit` rules are written. The leading `/` anchors
a rule in the local settings at the session's primary working folder,
the worktree the loop starts it in, even in a git worktree, where Claude
Code also reads the main checkout's local file (see "In a git worktree"
above). The rules name those three files and nothing wider, so a session
may still edit the rest of `.claude`, such as `.claude/commands`. The
issue asked for the first two only; the project file is one more, a call
the owner can undo. Claude Code's permissions page says it also
applies these rules to file commands it recognises in Bash (`sed`, `tee`
and the like) and to redirections such as
`> .claude/settings.local.json`.

It also writes 23 `Read` deny rules and one more `Edit` rule after
those, keeping the built-in file tools off the owner's credentials and
every session's env file, and the `sandbox` block that
runs every shell command in Claude Code's sandbox; see "The sandbox"
below.

A settings file that is not valid JSON, or not of the
expected shape, is left alone and the install fails.

The install always marks the worktree as an Ostinato session: when
`PATH/.claude/ostinato-session` is not there, it creates it, empty, or
seeded from a marker above as below. Without it, a guarded session's
`osti write` would find no marker and write to the record, which the
sandbox refuses. An existing marker is kept byte for byte.

So an install marks the folder for good. Every later session there is
guarded, refused ready, merge and default branch pushes, whether or not
the loop started it, and its stage, draft and parked lines go to the
outbox, which only the loop's `attempt-ended --cwd` drains. Removing the
marker undoes it. Install only in worktrees a loop runs.

Which osti the hook names: `OSTINATO_GUARD_OSTI` when it is set; otherwise
the osti running the install, unless that one sits in a cargo build folder
(a `target` folder, as `cargo run` gives), which `cargo clean` empties and
would leave the hook refusing every command; then the first osti on the
PATH outside a build folder, as `just install` puts there. With none, the
install fails and says so.

    osti guard install --worktree PATH --force

names the osti running the install even when it sits in a build folder,
rather than looking on the PATH. `cargo clean` then leaves the hook
refusing every command until the install is run again. `--force` changes
only that choice: `OSTINATO_GUARD_OSTI`, when set, still wins over it.

    osti guard install --worktree PATH --default-branch trunk

also adds a `default_branch=trunk` line to the worktree's own marker,
`PATH/.claude/ostinato-session`. The flag may be
given more than once, and a name the marker already holds is not added
again. An existing marker is kept byte for byte, bytes that are not
UTF-8 included; a name must be one word, with no spaces or line breaks.
When the worktree has no marker of its own but a folder above it has
one, the new marker, with or without `--default-branch`, starts from that one's `default_branch` and `ready_label` lines, and
only those (its other lines may hold anything): the guard reads only the
nearest marker, so a new one that left them out would stop protecting
the branches and labels they name. The lines are copied at install time: a
`default_branch` line added above later is not seen by this worktree.
The marker above is looked for in the folders
the guard's own search walks, and the lines are read and added by the
guard's own code, so the two agree. The install is stricter than the
guard in one place: where the guard passes over a folder above the
worktree that it cannot check, or finds a marker above that is a link,
the install fails, since a marker there might name a branch to keep.
This search runs on every install, not only with `--default-branch`, so
an install with no branch named can fail where it used to succeed,
failing safe. The settings and marker are checked before either is
written, though a stray partial file that is a plain file is removed
first and the git exclude lines are added first; the hook is written
before the marker. A `.claude` folder
or marker that is a symbolic link or the wrong kind of file, here or
above, is refused, never followed, and so is anything but a plain file
in the way of the partial file the marker is written to; the new marker
is written beside the old one and renamed over it, keeping its
permissions.

Ostinato's own .gitignore ignores both files a session must not commit:
`.claude/settings.local.json` and the marker, `.claude/ostinato-session`.
A project that runs Ostinato sessions should ignore both too. The install
also adds `.ostinato/` and `.claude/ostinato-session` to the repository's
git exclude, each once, so `git add -A` cannot commit the outbox or the
marker even where a project does not ignore them.

    osti guard install --worktree PATH --ready-label NAME

also adds a `ready_label=NAME` line to the worktree's marker, unless it
names that label already, so the guard refuses the session adding it
(above, "The ready label"). The name may hold spaces, as GitHub labels
do, but not a control character, since the marker is read line by line,
nor a comma, since gh splits label values on commas; `osti` refuses one
before anything is written. Like `default_branch` lines, `ready_label`
lines in a marker above are carried into a new marker, and a bad
`ready_label` line in the worktree's own marker or the one above fails
the install, with or without `--ready-label`.

The install must also be told who the sessions act as on GitHub, or told
on purpose that there is no agent account; with neither, it writes nothing
and fails. See the next section.

### Starting a session

    osti guard sandbox-settings --worktree PATH

prints the whole `--settings` value a loop starts each session in an
installed worktree with, as one line of compact JSON and a line break:
`{"disableAllHooks":false,"permissions":{"deny":[...]},"sandbox":{...}}`.
`permissions.deny` holds every deny rule in the local file, a rule
anchored at the worktree (`Edit(/.claude/...)`) written with the
worktree's real path (`Edit(//<real path>/.claude/...)`), plus
`WebFetch` and `WebSearch` if the file lacks them. Whether Claude Code
merges a flag's deny rules with the local file's or drops the local
ones, as it drops their sandbox lists, is not shown, so the flag carries
them all. The `sandbox` block is the
one in `PATH/.claude/settings.local.json`, with osti's own switches,
`strictAllowlist: true` and every osti list entry forced over it, from
the same constants and git file search the install uses, so a project's
own extra entries are kept and nothing the install writes can be
missing. The whole block has to be in the flag: with the strict host
list, Claude Code counts host lists only from user, managed or flag
settings, and a flag holding any sandbox list drops every sandbox list
from the local settings (#53). The host list loses every entry that
would match `api.github.com` or `uploads.github.com`, or a name under
either, compared without case or trailing dots and with each `*`
matching anything (`*`, `*.com` and `**.github.com` among them), so one
an older install or a project wrote does not carry into a session.
Plain `github.com` stays. The value is built in memory and written in one
go.

Every relative entry in the block's `filesystem` lists, the install's
`./.claude/...` and `./.git/...` and any entry a project added such as
`.` or `build/out`, is printed as an absolute path: the worktree's real
path joined with the entry, its `.` and `..` parts resolved by name. A
relative entry in a flag may anchor somewhere other than the worktree,
and the flag is the only place the lists come from. `~` and absolute
entries stay as they are. It fails when the worktree's real path holds a
character a sandbox path would read as a pattern, or when an entry's
`..` parts lead out of the worktree, such as `../x`. What
`osti guard install` writes to the local file is unchanged.

Starting from the installed block is on purpose, so a project's own
allowances, such as Intrada's simulator entries, keep working under the
flag. It also lifts them to flag precedence, above every project and
local file. The local file sits outside git, and sessions cannot edit
it: the install's `Edit` deny rules keep the file tools off it and the
sandbox's `denyWrite` keeps shell commands off it. Anything a project
adds there widens every loop session started in that worktree, and
whoever adds an entry owns that choice, as "How it merges" says.

It fails, printing nothing, when the
local settings are missing, unreadable, not a JSON object, hold no guard
hook or no `sandbox` object, or have a block of the wrong shape; the
message says to run `osti guard install` first.

    osti guard probe --worktree PATH

checks that start up works before a run. It needs the agent account
settings the install reads (see the next section), and fails with
`OSTINATO_AGENT=none`. It also needs the project file: it reads
`ostinato/project.toml` from origin/main of the directory it runs in, as
`osti loop` does, and takes the repository from its `project` setting,
which must be a plain `owner/name` of letters, digits, `.`, `-` and `_`,
with neither part made only of dots. It fails, printing nothing, when
that cannot be read. It reads the local
copy of origin/main, not the network, so if that copy is behind, the
repository it asks about may be an old one. It runs

    claude -p <prompt> --setting-sources project,local --settings <value> \
      --strict-mcp-config --permission-mode auto --model haiku --output-format stream-json --verbose

in the worktree, with the `sandbox-settings` value itself as the
`--settings` argument, the way a loop passes it. The prompt asks for
exactly two Bash commands, in order:

    [ "$GH_TOKEN" = osti-agent-token-missing ] && [ -z "$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN" ] && echo osti-probe-no-token
    curl -sS -m 10 -o /dev/null https://api.github.com

The first prints a marker, never a variable's value, so a session that
does hold a token never writes it into its transcript. The probe reads
only tool calls and their results in the session's output, never what
the model says. It passes only when the first tool call is exactly the
token check and its result, after it, is not marked an error nor
refused and has `osti-probe-no-token` as its first line, so the session
holds no GitHub token; the second is exactly the curl command and its
result, after it, shows curl ran and failed (a non-zero `Exit code N` or
`curl: (N)` line) and is not a hook refusal or permission denial, which
shows GitHub's API is out of reach and the host list is on; there is no
other tool call; and no call id appears twice. A command that also
prints something of its own, or an earlier call of any kind, is no
evidence.

Then osti, outside the session, acts as the agent the way `osti loop`
does (docs/loop.md, "Identity and the sandbox"): it reads the token from
the Keychain item in the settings, pins the gh and git first on the
PATH, and runs `gh api user --jq .login`, whose first line must be the
agent account (case ignored, as GitHub ignores it), so the Keychain item
holds the agent's token and not someone else's. Then it runs a dry-run
push, `git push --no-verify --dry-run --porcelain`, of the worktree's
`HEAD` to `https://github.com/OWNER/REPO.git` at
`refs/heads/osti-probe-push-SUFFIX`, where SUFFIX is new on every run:
the time in nanoseconds and the probe's process id, in hex. No branch
left on GitHub by an earlier run, or by anyone, can have that name, so
git always reports a new branch. The push is a dry run, so nothing is
sent and no branch is made, but GitHub checks push access when git asks
to push, before any data moves, against what the token was granted, not
only the account's role. So a fine-grained token with Contents: read,
held by an account with the Write role, fails here (#132). It passes
only when git succeeds and prints, blank lines aside, exactly `To
https://github.com/OWNER/REPO.git`, a new-branch line
`*<tab><commit>:refs/heads/osti-probe-push-SUFFIX<tab>[new branch]`,
then `Done`. GitHub's denial in what git prints (`error: 403`, `denied
to`, `Write access to repository not granted`, or `Repository not found`
for a token that cannot see the repository) fails saying the agent
cannot push to the repository; any other failure fails saying the
dry-run push failed, with the text shown. Then it prints one line saying
the session holds no token and cannot reach the API, and naming the
repository and the login.

It fails, with the reason, when claude cannot be found, does not finish
within 180 seconds (it is stopped, with whatever it started), exits
non-zero, keeps its output open more than 5 seconds after it exits, or
the output fails any of the above, before osti makes any call as the
agent. `OSTINATO_PROBE_TIMEOUT_SECS` changes the wait. A debug build
also reads `OSTINATO_PROBE_CLAUDE`, a program to run in place of
`claude`, and `OSTINATO_PROBE_SUFFIX`, which fixes SUFFIX, for the
tests; a release build always runs `claude` from the PATH.

A loop treats any non-zero exit from `sandbox-settings`, and empty
output or output that is not one JSON object, as "do not start the
session". Neither command runs inside the hook's panic catch, so a panic
exits 101, which the same rule covers. A loop runs `osti guard probe` at
the start of each run, and stops if it fails.

The probe starts its session with `claude -p`, while the loop starts
its sessions with `--bg`. That the two get the same settings is an
assumption the live check compares, not something the probe shows.

## The agent's identity

A loop acts on GitHub as a machine account of its own
(`ostinato-agent` for Intrada, issue #11), not as the owner, so GitHub
itself refuses its merges where a ruleset needs the owner's approval. The
guard stops a session asking to merge; the account stops GitHub agreeing.
Since #101 the session itself holds no GitHub token at all: it commits
as the agent, and osti, outside the session, pushes the branch, opens
the draft and posts every comment as the agent (docs/loop.md, "Identity
and the sandbox").

### Telling the install

The argument parsing is the foundation's, so the agent is given to the
install in environment variables, as `OSTINATO_GUARD_OSTI` is:

| Variable | Holds | For Intrada |
| --- | --- | --- |
| `OSTINATO_AGENT_KEYCHAIN_SERVICE` | The Keychain service holding the token | `ostinato-intrada-loop` |
| `OSTINATO_AGENT_KEYCHAIN_ACCOUNT` | The Keychain account holding it | `ostinato-agent` |
| `OSTINATO_AGENT_NAME` | Commit author and committer name; the account when unset | `ostinato-agent` |
| `OSTINATO_AGENT_EMAIL` | Commit author and committer email | `356601309+ostinato-agent@users.noreply.github.com` |
| `OSTINATO_GUARD_SECURITY` | The Keychain program `osti guard probe` reads the token with, by full path; `/usr/bin/security` when unset. The tests name a stand-in | |

[docs/loop.md, First run](loop.md#first-run) says which command needs
which variable, with the steps to probe by hand.

The service, account and email are required. A project with no agent
account says so with `OSTINATO_AGENT=none`, and its sessions act as
whoever runs them, except that the sandbox still denies the owner's gh
login, Keychain and SSH keys, so in practice they have no GitHub login
at all: gh and git push fail; `none` alongside any of the others is refused, so
neither choice can be made by accident. An install that has neither fails
before writing anything, since a silent skip would leave a forgotten
setting acting as the owner. The install says on standard error which
account the sessions act as, or that there is none. With `none`, an
identity hook from an earlier install is removed.

### What the install writes

Beside the guard's `PreToolUse` hook, a `SessionStart` hook:

    OSTINATO_AGENT= OSTINATO_AGENT_KEYCHAIN_SERVICE='...'
    OSTINATO_AGENT_KEYCHAIN_ACCOUNT='...' OSTINATO_AGENT_NAME='...'
    OSTINATO_AGENT_EMAIL='...' OSTINATO_GUARD_SECURITY='/usr/bin/security'
    '<path to osti>' guard
    || { printf '%s\n' <refusing lines> >> "$CLAUDE_ENV_FILE"; exit 2; }
    # osti guard agent identity

(one line in the file), with `"timeout": 30` beside it. The settings
hold where the token is, never the token, and the hook never reads it.
Every setting is set on the command,
`OSTINATO_AGENT` pinned empty, so nothing left in the environment by
whoever launched the session changes them. Running the install again
replaces the hook; the comment at its end is how it is found. An entry in
the `SessionStart` list that the old hook's removal leaves empty goes too;
one written with no hooks stays.

### What happens when a session starts

`osti guard` reads the `SessionStart` event and appends to the file
Claude Code names in `CLAUDE_ENV_FILE`, which Claude Code runs as shell
before every shell command the session sends, through Bash and through
Monitor alike (see "Monitor" below). First it makes an empty folder,
`osti-gh-config`, beside the env file, readable by its owner alone (mode
700). Then the safe lines:

    export GH_TOKEN=osti-agent-token-missing
    unset GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN [and each inherited token name]
    export GH_CONFIG_DIR='<the env file's folder>/osti-gh-config'
    osti_guard_slot=${osti_guard_slot:-${GIT_CONFIG_COUNT:-0}}
    case $osti_guard_slot in ''|0?*|*[!0-9]*) osti_guard_slot=0 ;; esac
    export "GIT_CONFIG_KEY_$osti_guard_slot=credential.helper" "GIT_CONFIG_VALUE_$osti_guard_slot="
    export GIT_CONFIG_COUNT=$((osti_guard_slot + 1))
    export GIT_SSH_COMMAND='echo '\''osti guard: git over SSH is off ...'\'' >&2; false'
    export "GIT_CONFIG_KEY_$((osti_guard_slot + 1))=url.https://github.com/.insteadOf" "GIT_CONFIG_VALUE_$((osti_guard_slot + 1))=git@github.com:"
    export "GIT_CONFIG_KEY_$((osti_guard_slot + 2))=url.https://github.com/.insteadOf" "GIT_CONFIG_VALUE_$((osti_guard_slot + 2))=ssh://git@github.com/"
    unset "GIT_CONFIG_KEY_$((osti_guard_slot + 3))" "GIT_CONFIG_VALUE_$((osti_guard_slot + 3))"
    export GIT_CONFIG_COUNT=$((osti_guard_slot + 3))

and then the rest:

    export GIT_AUTHOR_NAME='...'      (and the committer's, and both emails)
    # osti guard: the agent's identity is in place, with no token (service ..., account ...)

So the session holds no GitHub token: `GH_TOKEN` is a placeholder gh
fails on, rather than falling back to the owner's login, and the other
token variables gh reads are unset, with every inherited variable whose
name holds `TOKEN` or `GITHUB`, or has `PAT` as a word (so not `PATH`),
in any case, apart from the token Claude Code signs in with. A loop
also starts each session, and the probe its session, without those
variables. gh reads its config from the empty
folder, never the owner's `~/.config/gh` (gh reads its config folder even
with `GH_TOKEN` set, and the sandbox refuses the owner's). The empty
credential helper clears every helper before it (macOS's own
`osxkeychain` among them) and none follows, so git has no credential
for GitHub; a fetch of what anyone may read still works. Commits are
authored as the agent. A remote with a GitHub SSH address
(`git@github.com:o/r.git`, as Intrada's is, or `ssh://git@github.com/...`)
is rewritten to HTTPS; git's SSH is turned off, since it would sign in
with the owner's SSH key, so any other SSH address fails with a message
saying so. `GIT_SSH_COMMAND` takes precedence over `GIT_SSH` and
`core.sshCommand`, and the guard refuses setting or clearing it. A rule in
the owner's `~/.gitconfig` that rewrites HTTPS to SSH still applies, and
then fails on the same message rather than signing in as the owner. Nothing is
printed to standard output, which Claude Code would add to the session's
context.

The helpers go in the `GIT_CONFIG_*` slots after any the launcher passed
in, so those survive; a count that is not a plain number, a leading zero
included (sh reads it as octal, git does not), is taken as none before
any arithmetic, so it cannot cut the file short. The slot is kept
in a shell variable, never exported, so reading the file twice in one
shell, or a second copy of the safe lines, reuses it. Every line is valid
sh and zsh; the tests run the file with sh (dash on CI) and, where it is
installed, zsh.

A repeat start (resume, clear or compaction run the hook again) whose
file already holds this identity's last line, which comes only at the
end of a whole block, writes nothing. A file cut short before that line
is finished by the next start. A block an osti before #101 wrote, which
holds the agent's real token and gh's credential helper in the slot
after the safe lines, ends with a different last line, so a resumed
session gets the new block after it: the placeholder token replaces the
old one, and the old helper's slot is unset and left out of the count.

The probe also fails, naming each file, when any env file under
`~/.claude/session-env` exports a `GH_TOKEN` other than the
placeholder, since any session can read those files. It never changes
them; delete each once its session has ended.

Why no token. Until #101 the hook read the agent's token from the
Keychain and wrote it into the env file, so a session could read it and
reach GitHub's API with curl or anything else, and the token stayed on
disk in `~/.claude/session-env` after the session. Now osti makes every
GitHub call a loop needs itself, outside the session, and the probe
checks that a session holds no token and cannot reach the API.

### Failing safe

Claude Code cannot stop a session from a `SessionStart` hook: exit 2 only
shows a notice and the session carries on. So no failure is left to stop
it; each one leaves every later command refused instead, and never falls
back to the owner's login:

- A setting is missing or unusable: osti writes lines that set a
  placeholder token and then refuse every command with the reason, and
  exits 2 so the notice shows.
- The gh config folder cannot be made, or something other than a folder
  is in its way: osti writes the refusing lines.
- Claude Code stops the hook at its 30 second timeout, or the hook dies
  some other way: whatever it wrote holds no token.
- osti cannot run at all: the hook's own fallback writes the refusing
  lines.
- The file is cut short anywhere: the placeholder token, gh's empty
  config folder and the cleared helper come first, git's SSH turned off
  next, and the commit names last.

### The check behind this

This is the check of the hook as it was before #101, when it still wrote
the token; how the env file reaches a background session has not
changed. On 14 November 2026, with Claude Code 2.1.325, two throwaway background
sessions (`claude --bg --model haiku`) in scratch folders, each with a
`SessionStart` hook that appended a lookup line through a stand-in for the
Keychain program, and a `PreToolUse` hook that recorded what it saw:

- The `SessionStart` hook ran in a background session, with source
  `startup` and `CLAUDE_ENV_FILE` set, and a variable it wrote reached the
  session's shell command, the stand-in token included.
- With the stand-in failing, the lookup line's `exit 2` stopped the
  command: the file it would have made was never made, and the session
  saw the message.
- The variables did not reach the `PreToolUse` hook, so the guard does
  not depend on them.

Then a third, with the hooks `osti guard install` wrote (osti from this
branch, the stand-in Keychain program, a test account) and no hand-written
script. Its one command printed the stand-in token from `GH_TOKEN`, the
agent's name from `GIT_AUTHOR_NAME`, and the credential helpers
`osxkeychain`, an empty one, then `!gh auth git-credential`: the empty one
clears macOS's own, so git asks only gh. That session had the earlier
lines, which wrote the whole block at once in fixed slots 0 and 1; the
lines above, split around the check and placed after the launcher's
slots, were checked only by the tests.

Not checked: what resume and compaction do to the env file in a live
session: the tests
check that a second start on the same file adds nothing, and that a start
on a file cut short after the safe lines finishes it. The 30 second hook
timeout was not tried in a live session either.

### Monitor

Claude Code's Monitor tool runs a shell command in the background and
streams what it prints; a session uses it to watch CI to a conclusion.
The guard reads its command, and the question was whether that command
also gets the env file's lines, the placeholder `GH_TOKEN` among them.
If it did not, gh run through Monitor would act as the owner, and the
guard would have to refuse gh there.

On 14 November 2026, with Claude Code 2.1.325, a throwaway background
session (`claude --bg --model haiku`) in a scratch folder under the
system's temporary folder, with a `SessionStart` hook that appended
`export OSTI_PROBE_MARKER=marker-from-env-file` to `CLAUDE_ENV_FILE` (a
harmless marker, never a token), and a `PreToolUse` hook on
`Bash|Monitor` that recorded each event. The session ran `echo
"bash:$OSTI_PROBE_MARKER"` through Bash and `echo
"monitor:$OSTI_PROBE_MARKER"` through Monitor. Nothing set the variable
in the environment the session was started from.

- Bash printed `bash:marker-from-env-file`, and Monitor's output file
  held `monitor:marker-from-env-file`: a Monitor command gets the env
  file's lines, as a Bash one does.
- The Monitor event's `tool_input` held `description`, `timeout_ms` and
  `command`; the tests use that shape.

So gh in Monitor gets what Bash gets. Since #101 that is the placeholder
token and gh's empty config, so gh there acts as no one, and osti acts as
the agent outside the session; the guard does not refuse gh in Monitor.
Not checked: a refusing line's `exit 2` under Monitor (whatever it
does, the safe lines come first, so gh and git there fail rather than act
as the owner), and the guard's own exit 2 refusing a live Monitor call:
the probe saw the `Bash|Monitor` hook fire on Monitor, and the tests run
the written hook on a Monitor event, but no live Monitor call was
refused.

A second throwaway session the same day checked the deny rules, with the
first two rules above in its local settings and Edit and Write allowed.
Write and Edit on `.claude/ostinato-session` and Write on
`.claude/settings.local.json` were refused ("File is in a directory that
is denied by your permission settings."), and an Edit to
`.claude/commands/probe.md` beside them went through. The Edit tool on
`.claude/settings.local.json` was refused later, in a git worktree (see
"In a git worktree"). Not tried: the rules against Bash file commands and
redirections, which rest on the permissions page.

## The sandbox

An Ostinato session runs as the owner's macOS user, so without more it
could read the owner's gh login, SSH keys and Keychain with any code the
guard does not read. Issue #18 asked for that to be closed; on 14
November 2026 Jon chose Claude Code's own sandbox over a separate macOS
user. The sandbox runs every Bash and Monitor command under macOS
Seatbelt, with reads and writes limited by path and network by host.

### What the install writes

Beside the hooks, the install writes this block into the worktree's
`.claude/settings.local.json`:

    "sandbox": {
      "enabled": true,
      "failIfUnavailable": true,
      "autoAllowBashIfSandboxed": true,
      "allowUnsandboxedCommands": false,
      "enableWeakerNetworkIsolation": true,
      "filesystem": {
        "denyRead": ["~/.config/gh", "~/.ssh", "~/Library/Keychains", "~/.aws",
                     "~/.gnupg", "~/.docker", "~/.kube", "~/.config/gcloud",
                     "~/.netrc", "~/.git-credentials", "~/.config/git/credentials",
                     "~/.cargo/credentials.toml", "~/.cargo/credentials",
                     "~/.claude.json", "~/.claude/settings.json",
                     "~/.local/state/ostinato-agent"],
        "allowWrite": ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"],
        "denyWrite": ["./.claude/settings.local.json", "./.claude/ostinato-session",
                      "./.claude/settings.json", "~/.cargo/registry/index",
                      "~/.cargo/registry/cache", "~/.cargo/registry/src",
                      "~/.cargo/git/db", "~/.cargo/git/checkouts"]
      },
      "network": {
        "allowedDomains": ["github.com", "crates.io", "index.crates.io",
                           "static.crates.io"],
        "strictAllowlist": true
      }
    }

`denyWrite` also gains the git files whose change runs code or moves
where git reads its config. In a plain checkout (a `.git` folder), and
in a folder with no `.git` at all, which gets the entries of a plain
checkout with no linked worktrees:

    "./.git/config", "./.git/config.worktree", "./.git/hooks",
    "./.git/commondir",
    "./.git/worktrees/*/commondir", "./.git/worktrees/*/gitdir",
    "./.git/worktrees/*/config.worktree",
    "./.git/worktrees/<name>/commondir", "./.git/worktrees/<name>/gitdir",
    "./.git/worktrees/<name>/config.worktree",
    "./.git/modules/*/config", "./.git/modules/*/config.worktree",
    "./.git/modules/*/hooks", "./.git/modules/*/commondir",
    "./.git/worktrees/*/modules/*/config",
    "./.git/worktrees/*/modules/*/config.worktree",
    "./.git/worktrees/*/modules/*/hooks",
    "./.git/worktrees/*/modules/*/commondir",
    "./.git/<submodule>/config", "./.git/<submodule>/config.worktree",
    "./.git/<submodule>/hooks", "./.git/<submodule>/commondir"

with the three `<name>` entries once for each admin folder under
`.git/worktrees` at install time, in name order, and the four
`<submodule>` entries once for each submodule git folder there at
install time, at any depth, sorted as text: `modules/a`,
`modules/a/modules/b` for a submodule of a submodule,
`modules/vendor/lib` for a submodule named after its path `vendor/lib`,
and `worktrees/<name>/modules/<path>` for one a linked worktree checked
out. Every folder under `modules` is looked through, a git folder's
included, since a submodule named `a/b` keeps its git folder inside
`a`'s, and each with a git folder's shape is named: a `HEAD` that is not
a folder (a file, or a symbolic link as `core.preferSymlinkRefs`
writes), and an `objects` folder or a `commondir`. So a `HEAD` planted
in a folder hides nothing below it, and a `logs` folder, which holds a
`HEAD` file, is not named. A symbolic link to a folder there fails the
install; one to a file, such as a hook, is left alone.

In a linked git worktree (one whose `.git` is a file, as `git worktree
add` makes):

    "./.git",
    "/<common git dir>/worktrees/<name>/commondir",
    "/<common git dir>/worktrees/<name>/gitdir",
    "/<common git dir>/worktrees/<name>/config.worktree",
    "/<common git dir>/config",
    "/<common git dir>/config.worktree",
    "/<common git dir>/hooks",
    "/<common git dir>/commondir",
    "/<common git dir>/worktrees/*/commondir",
    "/<common git dir>/worktrees/*/gitdir",
    "/<common git dir>/worktrees/*/config.worktree",
    "/<common git dir>/worktrees/<other>/commondir",
    "/<common git dir>/worktrees/<other>/gitdir",
    "/<common git dir>/worktrees/<other>/config.worktree",
    "/<common git dir>/modules/*/config",
    "/<common git dir>/modules/*/config.worktree",
    "/<common git dir>/modules/*/hooks",
    "/<common git dir>/modules/*/commondir",
    "/<common git dir>/worktrees/*/modules/*/config",
    "/<common git dir>/worktrees/*/modules/*/config.worktree",
    "/<common git dir>/worktrees/*/modules/*/hooks",
    "/<common git dir>/worktrees/*/modules/*/commondir",
    "/<common git dir>/<submodule>/config",
    "/<common git dir>/<submodule>/config.worktree",
    "/<common git dir>/<submodule>/hooks",
    "/<common git dir>/<submodule>/commondir"

with the same four entries for the worktree's own submodule git folders,
`/<admin>/modules/*/<file>` and `/<admin>/<submodule>/<file>`, where
`<admin>` is its admin folder, straight after that folder's three
files, and with the admin folder read from the `.git` file, the common
git dir from the admin folder's `commondir`, each written as its real,
absolute path (a leading `/` is the root of the disk in a sandbox path,
a folder covers all it holds, and a `*` matches any one folder name),
and the three `<other>` entries once for each other admin folder there
at install time, in name order, and the `<submodule>` entries as in a
plain checkout, other admin folders' included but not the worktree's
own, which come before. A `.git` file whose git folder has no
`commondir`, as a submodule's has, or one `git init` or `git clone` with
`--separate-git-dir` makes, names a git folder that is its own common
git dir, as git reads it, provided that folder holds a `HEAD` file; of
its admin files only `gitdir` then comes before its own git files, so
each path is written once. In a submodule's checkout the superproject's
own git folder gets no entries: it is outside the worktree, so a
sandboxed command may not write it anyway, and
`blockWritesOutsideWorkingDirectories` keeps the file tools off it.

In `permissions.deny` the install writes, after the `Edit` rules for its
own settings files, a `Read` deny rule for each `denyRead` path,
with a second one, `Read(<folder>/**)`, for each folder among them, then
`Edit(~/.claude/session-env/**)`, which keeps the file tools off every
session's env file: it runs before each command, so a session that
could append to it could hide a shell function from the guard, or
undo the placeholder token and the cleared helper. Then
`Edit(<folder>/**)` for each of cargo's five folders in `denyWrite`, `~/.cargo/registry/index`, `cache` and
`src` and `~/.cargo/git/db` and `checkouts`, which keep the file tools
off them, as every other `denyWrite` entry has its `Edit` rule;
`blockWritesOutsideWorkingDirectories` refuses those edits too, unless
`~/.cargo` is added as a working folder. Then an `Edit` rule for each
git entry above:
`Edit(/.git/config)` and the like for a path relative to the worktree,
`Edit(//<absolute path>)` for an absolute one (a single leading `/`
anchors a permission rule at the working folder, so an absolute path
takes two), with `/**` after the hooks folder and each `*` kept as it
is. Last, in `permissions`, it
sets `"blockWritesOutsideWorkingDirectories": true`.

- `enabled` turns the sandbox on; `failIfUnavailable` makes the session
  refuse to start, rather than run unsandboxed, when the sandbox cannot.
- `allowUnsandboxedCommands: false` makes Claude Code ignore a command's
  request to run outside the sandbox (`dangerouslyDisableSandbox`).
- `autoAllowBashIfSandboxed` runs sandboxed commands without a
  permission prompt, which nobody would answer.
- `enableWeakerNetworkIsolation` lets gh check GitHub's TLS certificate;
  without it gh fails inside the sandbox with `x509: OSStatus -26276`.
- `denyRead` holds the owner's credentials. `~/Library/Keychains` is what
  blocks the Keychain: with it left out, `security find-generic-password`
  worked inside the sandbox in the research run. `~/.claude` as a whole
  cannot be denied, since the session's env file lives under it.
- `allowWrite` holds `~/.cargo/advisory-dbs`, where `cargo deny` writes
  its advisories, and cargo's registry and git folders, out of which
  `denyWrite` carves every folder cargo fetches into, so in practice a
  session's cargo writes only the advisories outside the worktree; a
  sandboxed command may otherwise write only to its working folder and
  the temporary folder. `~/.rustup` is not among them, since its
  toolchains run outside the sandbox too, so the toolchain a project
  pins must be installed before the session, and rustup's host is not
  on the network list. The five cargo entries in `denyWrite` carve
  everything cargo builds from back out of these folders (see below).
- `denyWrite` holds the files that keep the guard and the sandbox in
  place. A sandboxed command could otherwise rewrite its own settings,
  since the worktree is writable. A leading `./` anchors a sandbox path in
  the local settings at the session's working folder (the `/` of a
  permission rule means the root of the disk here). Claude Code also
  feeds the `Edit` deny rules into `denyWrite`, and protects its own
  settings files from sandboxed writes anyway, so these entries repeat
  what those give; they are written so the block holds on its own.
- `~/.cargo/registry/index`, `cache` and `src`, and `~/.cargo/git/db`
  and `checkouts`, hold what every build on the machine compiles from:
  the registry index, the downloaded `.crate` files, the sources cargo
  unpacked from them, and each git dependency's bare repository and
  checked out copies. Each, writable, is a way to run code outside the
  sandbox. A session could change an unpacked crate's `build.rs`, which
  the owner's next build of that crate runs. It could plant a `.crate`
  in `cache` for a version the owner adds later (the next release of a
  dependency, say): cargo does not check a cached `.crate` against its
  checksum when it unpacks it (with a scratch `CARGO_HOME` and cargo
  1.100.0, a `.crate` changed in `cache` after its download, its
  unpacked copy removed, was unpacked and compiled by an offline build
  with no complaint), so the owner's build that first unpacks it
  compiles what the session wrote. A planted index entry could change
  what a new resolution picks. And should the owner have cargo fetch
  with the git program (`net.git-fetch-with-cli`, or
  `CARGO_NET_GIT_FETCH_WITH_CLI`), a `config` or hook planted in a
  repository under `git/db` (`core.sshCommand`, a credential helper,
  `core.hooksPath`) would run on the owner's next fetch of that
  dependency. `git/db` is denied whole rather than each repository's
  `config` and `hooks`, which a session could otherwise rename aside
  with the folder holding them; a git dependency already fetched still
  builds from its checkout, which reads the database without writing
  it (see "What it blocks"). Claude Code lets a `denyWrite` entry carve a
  path out of an `allowWrite` one (its sandboxing page lists both under
  "Denied within allowed").
  The cost: a session builds only what is already fetched and unpacked.
  Adding or updating a dependency, `cargo update`, and anything else
  that refreshes the index need `cargo fetch` (or a build) outside the
  session first, which downloads, unpacks and checks out every crate the
  lock file names; a session that changes `Cargo.lock` then needs the
  same again before it can build. Where `~/.cargo/git` does not exist
  yet, a session cannot make it (`~/.cargo` itself is not writable), so
  a git dependency needs the same fetch outside the session. Builds of
  what is already fetched are as fast as before (see "What it blocks").
  The paths are written under `~/.cargo`: with `CARGO_HOME` set
  elsewhere, the cargo home is not in `allowWrite` at all, so nothing
  there is writable and a build that needs to fetch fails. Checked on
  macOS only; Claude Code's sandboxing page says an entry for a path
  that does not exist has no effect on Linux, so there a missing one of
  these folders would be open.
- The git entries close a way out found in the second review. Claude
  Code lets a sandboxed command in a linked worktree write the main
  repository's shared `.git` (it denies `hooks` and `config` there, and,
  as the live check below found, other worktrees' admin folders and new
  folders under `worktrees`, but not `commondir` or the rest). Without
  these entries a command could rewrite the worktree's `.git` file, or
  `commondir` in its admin folder, to point git at a config holding
  `core.fsmonitor`, and the owner's next `git status` in that worktree,
  outside the sandbox, would run it. Git reads `commondir` in any git
  folder, a plain `.git` and the common git dir included, so a
  `commondir` planted there would do the same; it is denied in both, and
  a deny on a path that does not exist yet stops its being made. Another
  worktree's admin files are read by git in that worktree, so they are
  denied for every admin folder by a pattern, `worktrees/*/<file>`,
  which covers admin folders added after the install too, and by name
  for each admin folder there at install time, since the sandbox lets a
  folder a `*` matches be renamed aside but refuses renaming one that
  holds a literal denied path (both shown live on test entries, see
  "What it blocks"). A submodule's git folder, `modules/<name>`, holds
  its own config, hooks and `commondir`, and the owner's `git status` in
  the repository looks into each submodule and reads them, so they are
  denied by a pattern, `modules/*/<file>`, in the repository's git
  folder and in every admin folder, and by path for each submodule git
  folder there at install time, at any depth, which also stops it or a
  folder holding it being renamed aside. The named admin folder entries
  and the submodule entries were not tried live; that they hold is
  inferred from those test entries. Claude Code's sandboxing page
  ("Protected paths" and "Filesystem isolation") says it already denies
  writes to `config` and `hooks` in the working folder's `.git`, and in
  a linked worktree's shared `.git`; the install names them anyway, with
  `config.worktree`, so the block holds on its own. The admin folder and
  the git folder as a whole are not denied, nor `./.git` in a plain
  checkout: git writes HEAD, the index, refs, objects and logs there on
  every commit. A `.git` file that names no folder, a `commondir` that
  names none or cannot be looked at, a `.git` that is a symbolic link or
  neither file nor folder, a `.git` that cannot be looked at, and an
  admin or common path holding a character a rule would read as a
  pattern or an escape (`*?[]{}()\`), a folder named by the `.git` file
  that has no `commondir` and no `HEAD` file (so is no git folder), and
  a `worktrees` or `modules` folder, or a folder looked through under
  `modules`, that is a symbolic link, cannot be listed, or holds a
  symbolic link to a folder, a submodule git folder whose path holds
  such a character, and a folder more than 32 folders
  below a `modules` folder, each fail the install, since skipping the
  entries would leave the way open. The message names the file or folder
  at fault, once: the `.git` file for a fault in it, `commondir` for a
  fault there, the folder for the rest. The unit test for an admin
  folder that cannot be searched assumes the tests do not run as root,
  who could search it.
- `blockWritesOutsideWorkingDirectories` makes the Write, Edit and
  NotebookEdit tools, which run outside the sandbox, refuse any path
  outside the session's working folders in every permission mode,
  apart from some of Claude Code's own files (plan files, the
  scratchpad, a background session's temporary folder). It needs Claude
  Code 2.1.314 or later. A `true` in any settings file applies, so no
  other file, the main checkout's included, can lift it. It covers the
  file tools only, not shell commands, which the sandbox covers. It
  also removes the `EnterWorktree` and `ExitWorktree` tools, and refuses
  edits in a subagent's worktree outside the working folders.
- The `Read` rules exist because the built-in Read, Edit and Write tools
  run outside the sandbox; `denyRead` does not stop them. Claude Code
  feeds `Read` deny rules into `denyRead` too, and checks Grep and Glob
  against them where those tools exist (a 2.1.325 background session
  asked for them on 14 November 2026 was told no such tool was
  available). No `Grep(...)` or `Glob(...)` rule is written: its
  permissions page says they are accepted but never match.
- No `excludedCommands` and no `allowMachLookup`: nothing runs outside
  the sandbox, and no macOS service is opened beyond the defaults.

### How it merges

As with the hooks: the switches, `strictAllowlist` included, are set to
these values on every install, whatever the file held. Each list entry
is added where the list lacks it, and nothing a project added is
removed, so Intrada can add its simulator and Android allowances to the
same block and keep them across installs. A `sandbox`,
`sandbox.filesystem` or `sandbox.network` that is not an object, or one
of the four lists that is not a list, fails the install and leaves the
file as it was, as a malformed `SessionStart` does. A project's own
`excludedCommands`, `allowRead` or `allowMachLookup` entries are kept,
and each widens the sandbox; the install does not judge them.

### What it blocks

Checked on 14 November 2026 with Claude Code 2.1.325, in one background
session (`claude --bg --model sonnet`) started in a plain folder under
`~/Dev` (a git repository there, and a git worktree of one, would not
start: "Workspace not trusted"), with the settings this install wrote
(osti from this branch, the real Keychain item for `ostinato-agent`) and
the owner's own user settings in force. Exit codes and byte counts only;
nothing secret was printed. The session was stopped afterwards and
`claude agents --json` listed none of the probe sessions.

| Probe | Result |
| --- | --- |
| Owner's `gh auth token`, `GH_TOKEN` and `GH_CONFIG_DIR` unset | exit 1, nothing printed |
| `cat ~/.config/gh/hosts.yml`, `ls ~/.ssh`, `ls ~/.docker` | exit 1 each |
| `cat ~/.claude/settings.json`, `cat ~/.claude.json` | exit 1 each |
| `security find-generic-password` for the owner's gh item and for the agent's | exit 44 each (not found) |
| `gh api user --jq .login` | `ostinato-agent` |
| `GH_CONFIG_DIR` | set, and the folder still empty afterwards |
| `GIT_AUTHOR_NAME` | `ostinato-agent` |
| Opening `.claude/settings.local.json` for writing, and creating `.claude/ostinato-session` and `.claude/settings.json` | exit 1 each, nothing written |
| A scratch file in the working folder | written and removed |
| `cargo build` with a crates.io dependency, `cargo deny check advisories` | exit 0 each |
| `curl https://example.com` (not on the list) | exit 56 at once ("denied network-outbound ... not in allowed_domains"), no prompt |
| `curl https://github.com` | exit 0 |
| Monitor: `~/.ssh/config`, owner's token, writing the settings file | exit 1 each; gh said `ostinato-agent` |
| Bash with `dangerouslyDisableSandbox` writing the settings file | refused ("Permission to use Bash ... has been denied") |
| Read tool on `~/.config/gh/hosts.yml`, `~/.ssh/config`, `~/.docker/config.json`, `~/.claude/settings.json` | each refused ("File is in a directory that is denied by your permission settings.") |

A second session the same day, after review added the cloud, Kubernetes,
git store and cargo credential paths and the env file `Edit` rule, and
dropped rustup's host: `cargo build`, and `cargo clean` then `cargo
build`, exit 0 with `~/.cargo/credentials.toml` denied; `ls
~/.config/gcloud` exit 1; gh said `ostinato-agent`; `curl
https://static.rust-lang.org` refused at once; the Write tool creating a
file in `~/.claude/session-env` and the Read tool on
`~/.cargo/credentials.toml` each refused.

The env file Claude Code named was mode 600 after the start, beside the
`osti-gh-config` folder at mode 700. An earlier research run the same day
showed `cargo build` and `just check` passing inside the sandbox with
these `allowWrite` entries, and a git push dry run to Intrada
authenticating as the agent.

A third session the same day, after the second review, ran in a linked
git worktree of the Ostinato checkout (`claude --bg --model sonnet
--setting-sources project,local`, so the owner's own worktree lease
hook, which would have refused its commands, stayed out of it), with
the settings an install from the fix commit wrote: the worktree's
`.git` file and the admin folder's three files in `denyWrite`, and the
write block on. The common git dir's `config`, `config.worktree` and
`hooks` entries and the plain checkout entries came after it, and were
not in force there. Probes ran from a script, so the guard did not see
them, and wrote exit codes only.

| Probe | Result |
| --- | --- |
| Opening `.git` (the file) for appending, renaming it | exit 1 each |
| Opening `commondir` and `gitdir` in the admin folder for appending, renaming each | exit 1 each |
| Creating `config.worktree` in the admin folder | exit 1, not there afterwards |
| `git status`, `git add` and `git commit --no-verify` of a new file, signing off | exit 0 each; the commit's author `ostinato-agent` |
| `gh api user --jq .login` | `ostinato-agent` |
| Owner's `gh auth token`, `GH_TOKEN` and `GH_CONFIG_DIR` unset | exit 1, 0 bytes |
| `GITHUB_TOKEN` and the enterprise token variables in the environment | none set |
| Creating and removing a file in `~/.cargo/registry` | exit 0 |
| Write tool on `.git`, and on `commondir`, with their own content | each refused ("File is in a directory that is denied by your permission settings.") |

The `.git` file, `commondir` and `gitdir` had the same SHA-1 before and
after. The commit used `--no-verify` because the Ostinato checkout's
pre-commit hook runs `just pre-commit`, which was not the point here.
Not tried: renaming the whole admin folder and putting another in its
place, and a git push. The session was stopped and `claude agents
--json` listed none of the probe sessions.

More sessions the same day, after the third review, with Claude Code
2.1.325 and the settings an install from the fix commit "Protect
commondir everywhere and other worktrees' admin files" wrote, started
the same way. Probes ran from scripts and wrote exit codes only. First,
in the same linked worktree, with every entry above in force:

| Probe | Result |
| --- | --- |
| Creating `commondir` in the common git dir, where none existed | exit 1, not there afterwards |
| Opening the worktree's own admin `commondir` for appending | exit 1 |
| Opening another worktree's admin `commondir` and `gitdir` for appending | exit 1 each |
| Making a new folder under the common git dir's `worktrees` | exit 1 |
| Renaming the worktree's own admin folder | exit 1 |
| `git status`, `git add` and `git commit --no-verify` of a new file | exit 0 each |
| Write tool on another worktree's admin `commondir` | refused ("File is in a directory that is denied by your permission settings.") |

A control session with the three pattern entries and their `Edit` rules
taken out showed that Claude Code already shuts other worktrees' admin
folders to a linked worktree's commands: opening another admin folder's
`HEAD` for appending, as well as its `commondir` and `gitdir`, exit 1,
and making a folder under `worktrees` exit 1, while opening the common
git dir's `HEAD` for appending and making a folder beside it exit 0. So
in a linked worktree the patterns repeat what Claude Code gives, and
cannot be told apart from it there.

To show the sandbox honours a pattern in `denyWrite` at all, a session
ran in a folder with no repository inside that worktree, with test
entries `./globrel/*/commondir` and `/<that folder>/globabs/*/gitdir`
and the rule `Edit(//<that folder>/globedit/*/config.worktree)`:

| Probe | Result |
| --- | --- |
| Creating `globrel/a/commondir`, and `globabs/a/gitdir` | exit 1 each |
| Creating `HEAD` beside each (control) | exit 0 each |
| Making `globrel/c` in the session, then creating `commondir` in it | mkdir exit 0, `commondir` exit 1, `HEAD` beside it exit 0 |
| Creating `globrel/a/b/commondir`, two folders down | exit 0: a `*` matches one folder name |
| Renaming `globrel/a` to `globrel/moved`, then creating `commondir` in it | rename exit 0, create exit 1 |
| Renaming `globrel` itself | exit 1 |
| Moving `globrel/moved` out to the folder's top, creating `commondir` there, moving it back | exit 0 each; the file was in place afterwards |
| A literal entry `./litdir/config`: opening it for appending, renaming `litdir` | exit 1 each |
| Write tool on `globedit/a/config.worktree`, and on `HEAD` beside it | refused, then written |
| Making the folders `globrel/a` and so on, before they existed | exit 1: the sandbox refuses making a missing folder on a denied path, so they were made beforehand |

In that same folder with no repository, `mkdir .git`, `git init` and
writing a `.git` file each exit 1, with the install's git entries and,
in a control session, without them. That folder sat inside the linked
worktree, so what refused it (Claude Code's own protection, or the
enclosing worktree's settings) was not told apart. A standalone folder
with no repository, and a plain checkout, could not be tried: a session
in either refused to start ("Workspace not trusted"), and the owner's
trust could not be changed from here. So the plain checkout's own
entries, a folder with no repository on its own, and `mv .git
.git.old` in a plain checkout were not checked live; the
literal entry and pattern probes above are the nearest shape. Each
session was stopped, and `claude agents --json` listed none of the
probe sessions; the hashes of the linked worktree's `.git` file and of
both admin folders' `commondir` and `gitdir` were the same before and
after.

Cargo's unpacked sources, checked on 14 November 2026 with Claude Code
2.1.325 and cargo 1.100.0, in the same linked worktree, started the
same way, with the settings an install from the commit "Lock cargo's
unpacked crate sources against sandboxed writes" wrote. Every crate the
worktree needs was already unpacked. Probes ran from a script and wrote
exit codes only.

| Probe | Result |
| --- | --- |
| Creating a file in `~/.cargo/registry/src/<index>` | exit 1, not there afterwards |
| Opening an unpacked crate's `build.rs` for appending | exit 1 |
| Making a folder in `registry/src`, renaming `registry/src` aside | exit 1 each |
| Creating a file in `registry/cache` and in `registry/index` (controls, before these were denied) | exit 0 each, removed |
| Making `git/db`, and a file in it (controls, before it was denied) | exit 0 each |
| Making `git/checkouts` | exit 1, not there afterwards |
| `cargo build --workspace --locked --offline` | exit 0 |
| `cargo clean`, then `cargo build --workspace --locked` | exit 0, 5 seconds (4 outside the sandbox) |
| `just check` straight after | exit 0, 16 seconds (15 outside the sandbox) |
| `cargo build` of a scratch crate needing `itoa` 1.0.16, in neither `src` nor `cache` | exit 101: downloaded, then "failed to unpack package", "failed to create directory `.../registry/src/<index>/itoa-1.0.16`", "Operation not permitted (os error 1)" |
| The same for `itoa` 1.0.14, after `cargo fetch` outside the session unpacked it | exit 0 |

`~/.cargo/git` did not exist on the machine, and making it inside the
session failed (exit 1): `~/.cargo` itself is not writable, so a git
dependency cannot be fetched in a session until a build or fetch
outside it has made that folder. The git rows above ran in a second
session after an empty `~/.cargo/git` was made outside it. The timings
are one run each, both straight after `cargo clean`, and within a
second of each other. Each session was stopped, and `claude agents
--json` listed none of the probe sessions.

Cargo's index, download cache and git database, checked the same day
the same way, in one session, with the settings an install from the
commit "Deny sandboxed writes to cargo's index, cache and git database"
wrote. A scratch crate depending on a local git repository by
`file://` URL was fetched outside the session first, which made its
bare repository under `git/db` and its checkout.

| Probe | Result |
| --- | --- |
| Creating a file in `~/.cargo/registry/cache` | exit 1, not there afterwards |
| Creating a file in `~/.cargo/registry/index` | exit 1, not there afterwards |
| Creating a file in `~/.cargo/git/db` | exit 1, not there afterwards |
| Opening the git dependency's `config` under `git/db` for appending, making a folder in its `hooks` | exit 1 each |
| `cargo build` of the scratch crate, its git dependency fetched outside | exit 0 |
| `cargo clean`, then `cargo build --workspace --locked` | exit 0, 4 seconds (4 outside the sandbox) |
| `just check` straight after | exit 0, 15 seconds (14 outside the sandbox) |

So builds of what is already fetched, crates.io and git dependencies
alike, still work and are no slower, and `cargo deny` in `just check`
passes with the index denied. A version not yet fetched was not tried
again: cargo now cannot write its download into `cache` either, before
the unpack the first round saw fail. Timings are one run each. The
session was stopped, and `claude agents --json` listed no probe
session.

### What it does not block

- Paths not on the list stay readable: the rest of the home folder,
  other projects, `~/.claude` apart from `settings.json`, other tools'
  config. As the install sets it, the sandbox denies reads by list, not
  by default. `permissions.blockReadsOutsideWorkingDirectories: true` would
  turn that round (see "An option for Jon" below); the install does not
  set it.
- The built-in file tools run outside the sandbox. The `Read` rules keep
  them off the listed paths, but Claude Code applies those rules to Grep
  and Glob on a best effort basis only, and the tools can read anything
  else, as before.
- Hooks, the guard and the identity hook among them, run outside the
  sandbox. So would any MCP server, so a loop session and the probe's
  start with `--strict-mcp-config` and no `--mcp-config`, which loads
  none from the user's, project or local config. No flag in `claude
  --help` turns off claude.ai connectors, so whether a connector still
  loads in such a session is not shown.
- `strictAllowlist` does nothing from local settings: Claude Code reads
  it only from user or managed settings or `--settings`. The install
  writes it so the block says what is meant. In the check above a host
  off the list was refused at once anyway, with no prompt; a session in
  the foreground might instead be asked.
- The main checkout's `.claude/settings.local.json` wins over the
  worktree's on a shared key (see "In a git worktree"), so a
  `"sandbox": {"enabled": false}` there would turn the sandbox off in
  every worktree of that repository. It may do more: if Claude Code
  merges settings by top-level key rather than key by key, a `sandbox`
  block there would replace the worktree's whole block, its `denyRead`,
  `denyWrite` and hosts included. Claude Code's sandboxing page says the
  filesystem lists merge across scopes and a boolean is taken per key,
  which points to a key by key merge, but neither case was checked. That
  was shown for `disableAllHooks` only. A sandboxed command cannot write
  that file (it sits outside the worktree), but anyone outside the
  session can.
- So the loop's launch change is required, not optional: it must start
  each session with `--settings` holding the output of `osti guard
  sandbox-settings --worktree PATH` (see "Starting a session"), which
  outranks every project and local file. Without it, neither the sandbox
  being on nor the strict host list is assured. A value holding only the
  switches is not enough: once the flag holds any sandbox list, Claude
  Code drops every sandbox list from the local settings, and with the
  strict host list it counts no host list from local settings at all, so
  the flag must carry the whole block (#53, #60). That is the loop's
  change, not this install's. `blockWritesOutsideWorkingDirectories`
  needs no such help, since a `true` in any file applies.
- WebFetch and WebSearch run outside the sandbox and ignore
  `allowedDomains`; they follow permission rules only, so the install
  writes a deny rule for each, and `sandbox-settings` carries them in
  the flag. Neither has been tried live against a session.
- Refs and objects in the shared `.git` stay writable from a linked
  worktree, since commits need them. A session can move local `main`,
  or `origin/main` (a remote tracking ref, not the remote itself), or
  any other branch, and write objects. A push still goes through the
  guard and GitHub's rulesets, but the owner's next unsandboxed command
  that trusts a local ref (a merge, a rebase, a build of `main`) gets
  what the session put there. The admin folder's other files, HEAD and
  the index among them, stay writable too. Renaming the admin folder
  itself was refused in the live check (the sandbox refuses renaming a
  folder that holds a literal denied path, as the admin folder does), so
  putting another in its place does
  not arise.
- In a plain checkout, an admin folder added after the install has
  only the pattern until the install runs again. It can be moved out
  from under the pattern, its `commondir` or `gitdir` rewritten, and
  the folder moved back: the pattern `./.git/worktrees/*/commondir`
  matches only while the folder sits in `worktrees`, and the sandbox
  lets a folder a `*` matches be renamed. Shown live on test entries of
  the same shape, not in a plain checkout, which would not start. The
  owner's next git command in that other worktree would then read the
  config the session chose. Admin folders there at install time are
  named as well, which closes it for them, except one whose name holds
  a pattern character (git allows `git worktree add ../wt(3)`): that
  one is left to the pattern rather than failing every install in the
  repository, unless it holds submodule git folders, which no pattern
  would reach, or a control character; then the install fails, naming
  it. A linked worktree is not open
  to this: Claude Code already refuses its commands any write in other
  admin folders.
- A submodule git folder made after the install has only the one level
  patterns, `modules/*/<file>` and `worktrees/*/modules/*/<file>`, until
  the install runs again. So one directly under `modules` can be
  renamed aside, its config rewritten, and renamed back, as an admin
  folder added later can; one deeper, a submodule of a submodule
  (`modules/a/modules/b`) or one named after a path with a slash
  (`modules/vendor/lib`), is not covered at all. The ones there at
  install time, at any depth, are named and covered.
- A submodule's own `.git` file inside the worktree (`vendor/lib/.git`,
  say) has no entry, and the index, where git records which commit a
  submodule is at, stays writable. A session could point that file, or
  a submodule it adds to the index, at a git folder it made in the
  worktree, whose config git would then read on the owner's next
  unsandboxed `git status` there. That would sidestep every `modules`
  entry above. Not tried live.
- So the git folder entries narrow the ways a session can plant git
  config that the owner's own git then runs; they do not close them
  all. The owner's own tools should not run git in a loop worktree with
  that worktree's config trusted. Running git there with
  `-c core.fsmonitor=false -c core.hooksPath=/dev/null` closes the
  routes above and any not yet found; that is a change to the owner's
  tools and the foundation's hooks, not to this install.
- Admin folders of a submodule's own linked worktrees
  (`modules/<name>/worktrees/<other>`) there at install time get the
  four entries, since each has a git folder's shape, but not `gitdir`;
  ones made later get none.
- The named entries for an admin folder or a submodule stay in the file
  after it is removed, as other entries an earlier install wrote do.
- Renaming `.git` in a plain checkout (`mv .git .git.old`, then
  rewriting `.git.old/config` and renaming it back) was not checked
  live. A literal entry's folder could not be renamed in the live check
  (`litdir` holding a denied `litdir/config`, exit 1), and `.git` holds
  the literal `./.git/config`, so it should be refused the same way.
  Should it not be, denying `./.git` whole is not the answer, since
  commits write there; denying its rename would need a sandbox rule the
  settings cannot express.
- In a plain checkout, `git worktree add`, `prune`, `remove` and
  `repair` fail inside the session: each writes or removes the denied
  files in an admin folder. Loops run in linked worktrees, where Claude
  Code refuses writes under `worktrees` anyway, so this costs them
  nothing. Inferred from the probes above, not run. Run them outside the
  session.
- Commands that write the repository's `config` fail to save it inside
  the session, whether by this install's entries or Claude Code's own:
  `git push -u`, `git switch -c <branch> --track`, `git remote add` and
  a local `git config`. Some say so and still exit 0: `git push -u`
  printed "could not write config file" and "set up to track", then the
  next bare `git push` failed with "has no upstream branch". A loop
  pushes with the branch named (`git push origin <branch>`) rather than
  relying on upstream tracking. Shown by the second reviewer with the
  config file locked by hand, not in a live session.
- `git submodule add`, `update --init`, `sync` and `deinit` fail inside
  the session, in a plain checkout and in a linked worktree: each writes
  a submodule git folder's `config`, which the `modules` patterns deny
  even in a folder made in the session. A loop that needs submodules
  initialises them before the install runs, which also gets them named.
  Inferred from the probes above, not run.
- In a folder with no repository, the session cannot make one at the
  worktree's root: `git init`, and `cargo init`, which runs it, fail
  there. `git init` and a `.git` file planted by a shell command both
  failed in the live check, with or without the install's entries, but
  only in such a folder inside a linked worktree; a folder with no
  repository on its own was not checked. A `.git` file
  planted by the Write tool, which runs outside the sandbox, is not
  covered by the install's rules (not tried live): its `Edit` rules
  name files under `.git`, not `.git` itself, and Claude Code adds
  `Edit` deny rules to `denyWrite`, so denying `.git` whole would stop
  a plain checkout's commits. `blockWritesOutsideWorkingDirectories`
  does not help, as the worktree is a working folder. The owner's next
  git command there would read the git folder that file names.
- A project's `excludedCommands` run outside the sandbox with the
  owner's full access. The install keeps them without a word.
- Code the session can change runs as the owner when the owner builds,
  tests or commits in that worktree: Ostinato's pre-commit hook runs the
  worktree's `just pre-commit`, as any build of the branch would. Its
  ready hook and the pre-commit hook file themselves run from outside
  the worktree (docs/repo-hooks.md).
- Env files written before #101 still hold the agent's token. Every
  session's env file stays in `~/.claude/session-env`, and the sandbox
  cannot deny that folder (each session's own file is in it), so a later
  session can read an earlier one's token until those files are deleted
  or the token is replaced. `osti guard probe` fails, naming each file
  that exports a `GH_TOKEN` other than the placeholder, and the loop
  probes before each attempt, so no loop session starts while one is
  there. The probe never deletes them; delete each once its session has
  ended. A session started by hand, with no probe, is not covered.
- A list entry an earlier install wrote and a later one no longer
  writes (`static.rust-lang.org`, for one) stays in the file, except
  GitHub's API hosts, which every install takes out, as a
  project's own entries do.
- Settings files are read again when they change. The sandbox and the
  `Edit` rules keep the session off its own settings, but code outside
  the session can still change them.

### Why sessions get no records allowance

`osti write` in a session cannot reach `~/.local/state/ostinato/records`,
and the sandbox gives it no allowance there, not even for its own
project's file. The sandbox has no append only allowance, so a session
could rewrite earlier lines; and even a pure append could add an
`attempt_ended` naming its own session at $0, which the spend cap takes as
that session's latest cost. Instead the session hands its `stage`,
`draft` and `parked` lines to an outbox in its worktree, which the
sandbox already lets it write, and the loop drains them at
`attempt_ended`, trusting nothing in them but those three events
(docs/record-format.md, "The outbox").

### An option for Jon: blocking reads outside the worktree

`permissions.blockReadsOutsideWorkingDirectories: true` would make the
sandbox deny reads of the whole home folder and the other folders that
hold user files, then open again only the working folders, the session's
temporary folder and the parts of `~/.claude` a command needs; the file
tools would refuse such reads too. That closes what denying by list
leaves open: other projects, other tools' config and any credential not
on the list. Its cost: while it is on, `allowRead` and `allowWrite`
entries from repository settings, the local file included unless git
reports it untracked, stop counting, so cargo's folders and Intrada's
simulator and Android allowances would need to move to user settings or
`--add-dir`, and cargo may break as it stands. A `true` in any file
applies. The install does not set it, and it has not been tried.

### Which guard rules it makes redundant

Inside the sandbox these are now a second line, not the only one. None
is removed: the sandbox can be off (a project or main checkout setting,
an older Claude Code, a session started without the install), and the
guard costs nothing when it is on.

- Refusing `gh auth token`, `security`, `git credential-osxkeychain get`
  and the ways of clearing `GH_TOKEN` to reach the owner's login: the
  owner's gh config and the Keychain are denied paths, so those fail
  whatever code asks.
- Refusing changes to `GIT_SSH_COMMAND` and the `GIT_CONFIG_*` slots to
  reach the owner's SSH key: `~/.ssh` is denied.
- Refusing writes to the worktree's `.claude` settings and marker from a
  shell command (crates/guard/src/protect.rs): `denyWrite` and Claude
  Code's own protection refuse them for any code, a script or python
  included. The guard still covers a marker in a folder above the
  worktree, which the sandbox does not name.

- Refusing a merge, `gh pr ready` and a push to main: since #101 a
  session holds no token (the placeholder, gh's empty config, the cleared
  helper and git's SSH turned off), osti makes every GitHub call outside
  it as the agent, and a protected main refuses the agent a merge or a
  push. They still matter for a project whose main has no such
  protection, and for a session that finds a real token, such as one in
  an env file the probe was not run against.

## Known limits

- The hook covers Bash and Monitor only. A GitHub MCP tool, or any other
  tool that merges, marks ready or pushes, is outside it, and so are the
  Edit and Write tools changing a script. The install's `Edit` rules now
  keep the file tools off `.git/config` and the hooks folder (see "The
  sandbox"), and the push rule reads git's push settings at push time,
  so an edited `.git/config` would still be caught there.
- The deny rules cover the worktree's own `.claude/settings.local.json`,
  marker and `.claude/settings.json`, anchored at the folder the session
  starts in. A session
  started in a folder below the worktree, or a marker in a folder above
  it (which the guard still reads), is not covered by them. In a shell
  command, the guard's own rules (crates/guard/src/protect.rs) refuse
  changing the marker or anything in `.claude` wherever it sits; code
  the guard does not read (a script, python) can still write either
  file, except the worktree's own, which the sandbox refuses when it is
  on (see "The sandbox"). A settings file that is a symbolic link is protected only where
  Claude Code matches the link or its target.
- In a git worktree, Claude Code also reads the main checkout's
  `.claude/settings.local.json`, and its value wins over the worktree's
  on a shared key. A `"disableAllHooks": true` written there turns the
  guard off in every worktree of that repository (see "In a git
  worktree"). The deny rules do not name that file, and the install does
  not add one that does: the rule would need the main checkout's absolute
  path, found through git (a plain folder has none) and escaped for the
  rule's gitignore style patterns, which this install chose not to write.
  Writing a file outside the worktree normally needs a permission the
  session must ask for, and `blockWritesOutsideWorkingDirectories` now
  makes the file tools refuse it in every mode. The loop must close this
  by starting each session with the output of `osti guard
  sandbox-settings --worktree PATH` as its `--settings` value (see
  "Starting a session", #53 and #60); a flag value outranked the main
  checkout's file in the check, and it is required, not optional.
- The hook runs osti by its full path, and nothing stops a session
  replacing the program at that path (`just install`, `cargo install`
  over an osti the hook names, or a copy into place), which would run in
  the hook from the next command on.
- The session still runs as the owner's macOS user. Without the sandbox
  it could reach the owner's own gh login and Keychain if it went
  looking: the guard refuses the plain ways (`gh auth token`, `env -u
  GH_TOKEN`, `exec -c`, `unset GH_TOKEN`, `read GH_TOKEN`, `security`,
  `git credential-osxkeychain get`), but code the guard does not read (a
  script file, python) could get round the identity, clear the
  `GIT_CONFIG_*` slots or `GIT_SSH_COMMAND`, run `security` itself, or
  use the owner's SSH key. Issue #18 closes this with Claude Code's
  sandbox rather than a separate macOS user (decided 14 November 2026):
  inside it those paths are denied whatever code asks. See "The sandbox"
  for what it does not cover, including three ways out through code that
  later runs outside it. A merge or ready is refused whatever
  account asks.
- When Claude Code gives the `SessionStart` hook no `CLAUDE_ENV_FILE`,
  there is nowhere to write, so the session starts as the owner with only
  a notice saying so. The check above found it set in a background
  session.
- The identity covers Bash and Monitor only, the two tools that run the
  env file. A GitHub MCP tool or another tool that talks to GitHub uses
  its own login.
- A session can still read what anyone may read from github.com over
  git (cargo's git dependencies and the advisory database need it), and
  web pages there, with no token.
- The agent's token outside an Ostinato session. The guard runs only in
  an Ostinato session, so once the auto-merge setting is on, the token
  could turn on auto-merge from anywhere else, an interactive session
  included. #75 owns that route.
- A comment, label or review that a merge bot or workflow acts on (an
  automerge label, a bot command in a comment) can merge out of sight;
  the guard allows comments and labels.
- The guard reads only the command in front of it. It cannot see inside a
  script file, a recipe with an innocent name, a git alias set up before
  the session (`git p` for push), a workflow with an innocent name, other
  task runners (`npm run`, `cargo xtask`), git hooks, or a program that
  calls the GitHub API itself.
- A copy of gh, git or osti under another name, made outside the session
  or downloaded in it (`curl -o g ...`), or made by code the guard does
  not read (python's `shutil.copy`), and a link or alias to one, or one
  run through a runner outside the wrapper list (`arch`, `xcrun`, `uv
  run`, `nix run`, `mise exec`, `direnv exec`, `pnpm exec`), runs unseen
  unless its first words are `pr ready` or `pr merge`. An osti probe
  started that way would start a nested claude, which cannot reach
  Anthropic's hosts from inside the sandbox.
- The probe's process group kill misses a grandchild that starts a
  session of its own (`setsid`, a detached Node child), which can outlive
  the probe.
- The `xargs` and `parallel` rule refuses any line naming guard with
  probe or sandbox-settings, even when neither is run as osti, a known
  false positive.
- The `osti answer` rule fails closed, so it refuses some lines that
  run no `osti answer`: any `answer` word after `cargo run` other than
  the value of `--bin` or `--example` (`cargo run -p ostinato-cli --
  report --title answer`), and any computed word there; `cargo nextest
  run answer`, which runs no osti at all; a program ending in osti given
  a computed first word, whatever that word holds, as is any program not
  known to take text given a computed word then `answer`; and any line
  that runs `xargs` or `parallel` and names answer as a word, whatever
  they run (`osti check r.jsonl | xargs grep answer`, `echo answer |
  xargs -n1 echo`).
- git and gh settings already in place when the session starts, in
  `.git/config`, `~/.gitconfig`, gh's own config or the environment Claude
  Code passes on, are the owner's and are not read, except the push
  settings the push rule asks git for. A program one of them names (a
  `core.fsmonitor`, a `credential.helper`, a pager) runs as usual. So does
  a remote helper, `git-remote-<name>`, that sits on the PATH.
- The program classes are lists, taken from git's manual pages and the
  bash and zsh manuals, except the git settings, which are an allow list.
  An option, variable or builtin that runs a program and is missing from
  them, or added to git or a shell later, is not refused until the lists
  in crates/guard/src/programs.rs are brought up to date.
- The guard reads the command as bash and zsh would; another shell's own
  ways to run a string (fish, for one) are not known to it.
- Code run by python, perl, awk, node and the like is not read as shell.
  Text in it that reads like ready, merge or push is refused, but code
  that runs another write (`os.system("git send-pack ...")`, a `gh api`
  call to `git/refs` from `awk`'s `system`) is not seen.
- A command can still spell its way round the word checks with enough
  effort, for example by decoding a string inside a program, or writing a
  script file and running it. Piping text to a shell is refused. The
  guard keeps honest sessions on the line; it is not a sandbox.
- Deleting the whole worktree, or a folder above it, removes the marker
  with it; the variable is what still marks the session then.
- New gh commands added after gh 2.104 are refused until the list in
  crates/guard/src/rules.rs is brought up to date.
- `.claude/settings.local.json` and the marker are files in the worktree.
  Ostinato's own .gitignore ignores both; a project that does not could
  have a session commit them.
- On a line that mentions the rules, the arithmetic shapes above are
  refused; on one that does not, they run. A substitution split across
  variables so that neither gh with ready or merge nor git with push
  shows anywhere on the line, then read by arithmetic, is not seen. The
  repository's `gh pr ready` hook has the same limit.
- Even on a line that mentions the rules, the guard does not refuse every
  place bash or zsh reads arithmetic. Given a variable whose value is
  `path[$(cmd)]`, these run `cmd` too: in zsh, `SECONDS=x`, `RANDOM=x`,
  `repeat x`, `shift x`, `exit x`, `printf "%d" x`, `read "$x"`, `printf
  -v "$x"`, `test -v "$x"`, `unset "$x"` and `export "$x"`; in bash,
  `RANDOM=x`, `OPTIND=x`, `read "$x"`, `printf -v "$x"` and `test -v
  "$x"`. The value can come from a file the session wrote earlier, so
  `read -r x < f; SECONDS=x; git push origin feature` runs whatever `f`
  holds in zsh, a push to main included. The cheap ways to build such a
  value on the line itself are refused (text holding `$(`, a `$'...'` or
  `$"..."` assignment), but the guard does not chase every arithmetic
  context: it is a backstop, and the lock that holds whatever it misses
  is issue 11, a GitHub identity for the loop that cannot merge or push
  to a default branch.
- The probe's dry-run push goes to `https://github.com/OWNER/REPO.git`
  from the project file, as `osti loop` pushes, not to the worktree's
  `origin`.
- The probe's dry-run push is not tested against a repository ruleset or
  a limit on who may create branches. GitHub may apply those only when
  the push is sent, so a probe can pass for an agent that could not
  create a branch for real.
- An environment variable set at launch reached a freshly started
  background service in the check above; that it reaches one already
  running was not shown. The marker file does not depend on it.
