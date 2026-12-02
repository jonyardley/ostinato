# Guards

An unattended Ostinato session takes an item as far as a draft pull request
and no further. Marking it ready and merging stay the owner's. `osti guard`
is the Claude Code hook that holds that line: it runs before every shell
command the session sends, and refuses the ones that would cross it.

How this was found and checked, with dates, is in docs/decisions.md; the
full write-ups of the live checks are in `git show 2561a92:docs/guards.md`.

## Step 1: can a loop give a background session its guards?

Yes, with nothing in the owner's ~/.claude. A background session
(`claude --bg`) reads `.claude/settings.local.json` in the folder it starts
in, and a settings file passed with `--settings` at launch. Exit 2 from a
`PreToolUse` hook refuses the command there as it does in the foreground,
and the owner's own hooks still run beside it. So `osti guard install
--worktree PATH` gives a session the guard, and `--settings` serves a loop
that cannot write into the worktree. The event Claude Code sends:

    {"session_id": "...", "transcript_path": "...", "cwd": "<the folder>",
     "permission_mode": "auto", "hook_event_name": "PreToolUse",
     "tool_name": "Bash", "tool_input": {"command": "echo probe", "description": "..."},
     "tool_use_id": "..."}

### Which signal to rely on

The loop sets both `OSTINATO_RUN` and the marker file, and either marks the
session, since neither can be relied on alone. `OSTINATO_RUN` cannot be
changed by the session, because the hook's environment comes from Claude
Code, not the session's shell, but it was shown to reach the hooks only of
a freshly started background service, not one already running. The marker
does not depend on the service, but it sits in the worktree, so the guard
refuses Bash and Monitor commands that would remove or change it, and the
install's deny rule keeps the file tools off it at the worktree's own
`.claude/ostinato-session` (a marker above the worktree is not covered; see
Known limits). Not proved: that `CLAUDE_PROJECT_DIR` reaches a background
session's hooks, and that the event's `cwd` follows an earlier `cd`. The
guard uses both when they are there and depends on neither.

### In a git worktree

In a git worktree Claude Code reads the main checkout's
`.claude/settings.local.json` as well as the one in the folder the session
starts in. Permission rules from both apply, and a rule with a leading `/`
anchors at the session's working folder whichever file holds it. Where
both set the same key, the main checkout's value wins. The worktree's local
file wins over its own `.claude/settings.json`, so the install's
`disableAllHooks: false` is what keeps the hooks on against a `true` there,
and a launch flag wins over the main checkout's file. The install's deny
rules applied at the worktree. A Write to `.claude/commands/probe.md` was
not written either, for a reason not looked into, so `.claude/commands`
staying editable rests on each rule naming one exact file and on an earlier
plain folder check. A `disableAllHooks` change made while a session runs
was not tried. So the main checkout's local file, which the deny rules do
not name, can turn the guard off (see Known limits).

## How the guard works

`osti guard` runs as a `PreToolUse` hook on Bash and Monitor, the two tools
that run a shell command. It reads the event on standard input and exits 0
to let the command run, or 2 to refuse it with the reason on standard
error. Claude Code refuses only on exit 2, so every error and every panic
exits 2 too.

It guards against an honest but over eager session, and cheap deliberate
tricks that need no setup. It is a backstop, not a sandbox. Where a precise
rule would be hard, it refuses the risky shape outright when an honest
session would rarely meet it. git and the shells have too many ways to
start a program (options such as `--upload-pack`, settings such as
`core.fsmonitor`, variables such as `GIT_SSH_COMMAND`, builtins such as
`hash -p`, zsh glob qualifiers), so whole classes of capability that run a
program are refused whatever they name, and each refusal says what to do
instead.

The hard lock is on GitHub's side. As of 2 Dec 2026, main on Intrada,
Ostinato and handwritten-daily-notes each has a ruleset that needs a pull
request and refuses force pushes and deletion, with a bypass only for the
admin role, which the agent account (write access) does not hold.
Ostinato's and handwritten-daily-notes' also need one approving review;
Intrada's needs none. Ostinato's main also has branch protection requiring
the `check` and `pr-body` checks, not applied to admins, and
handwritten-daily-notes' ruleset requires "CI OK".

In order:

1. The event must be JSON with `hook_event_name` set to `PreToolUse` and a
   `tool_name`; a Bash or Monitor event needs a text `tool_input.command`,
   and a Monitor command is read exactly as a Bash one. A Monitor that
   watches a WebSocket (a `ws` object in place of `command`) runs no shell
   command and is allowed. Anything else is refused, in any session,
   except a `SessionStart` event, which hands the session the agent's
   identity (see "The agent's identity"). Unknown fields are ignored.
2. It is an Ostinato session when `OSTINATO_RUN` is set to anything but
   empty, or when the marker `.claude/ostinato-session` sits in the folder
   osti runs in, the event's `cwd`, the folder `CLAUDE_PROJECT_DIR` names,
   or a folder above one of those. The search stops below `$HOME`. A folder
   that cannot be checked refuses when it sits in the worktree (at or below
   the first folder holding `.git`) and is passed over above it. The search
   carries on above the worktree, so a marker above a nested repository or
   submodule is found.
3. The marker may be empty, or hold `default_branch=<name>` lines, each one
   more branch the push rule protects beside `main`, `master` and each
   remote's own, and `ready_label=<name>` lines (see "The ready label").
   Unknown lines are ignored; whitespace around a key and name is ignored.
   A marker that cannot be read, or a `ready_label` line that is empty or
   holds a comma, a control character or bytes that are not UTF-8, refuses
   every command.
4. Outside an Ostinato session every well formed event is allowed and the
   command is not read.
5. In one, other tools are allowed, and a Bash command is read by a small
   shell reader in crates/guard and checked against the rules below.
   Refused in any command: one the reader cannot follow, such as an
   unclosed quote; one over 1 MiB or nested more than 200 deep; and a
   quote, backslash or backtick inside `((...))` or `$((...))`, since bash
   and zsh read those differently (bash runs a `$(...)` inside, zsh runs
   `((echo ')'; cmd; echo '('))` as nested subshells). bash's `$"..."` is
   read as a computed word, a carriage return is part of a word, and in an
   unquoted heredoc a backslash at a line's end joins the next line on, as
   the shell does.

## What an Ostinato session may not run

Marking ready, merging and pushing to a default branch:

- `gh pr ready` in any spelling (with `-R` or `--repo` anywhere, a full
  path to gh, quotes inside the words, after `;`, `&&` or `|`, inside `if`,
  braces or a `case` arm), `--undo` included.
- `gh pr merge` with any flags, `--auto` included, and the
  `enablePullRequestAutoMerge` mutation. With auto-merge on, a pull request
  merges the moment the owner approves it, even one meant to be held. The
  repository setting that allows auto-merge is off (decided 30 Nov 2026,
  #126); when the standing exception for loop pull requests needs it, the
  risk check work (#75) turns it on by its own route, never with the
  agent's token.
- `gh api` writes, except to a short allow list. Reads (GET, the default
  with no fields and no header) go anywhere. A write (any method but GET,
  fields or `--input` with no method, or any `-H`) may go only to an issue
  (create or edit), an issue's comments, labels or reactions, a pull
  request's review comments and replies, or a pull request when it sets
  only `title` or `body` with `-f` or `-F`. So merging (`pulls/<n>/merge`,
  `merges`, `merge-upstream`), refs, file contents, branch protection, a
  pull request's draft state or state, and any write from `--input` are
  refused. The endpoint is read as GitHub reads it (host dropped, percent
  escapes decoded, lower case, query cut, empty, `.` and `..` segments
  resolved, so `pulls/1//merge` and `%6Derge` count) and flags as gh reads
  them (`-X=PUT`, `-XPUT`, `-iX PUT`). An endpoint, method or loose word
  built from a variable or substitution is refused; a field's value may be.
- GraphQL through `gh api` holding `mutation`, or read from a file,
  standard input or a variable.
- `git push` to a default branch: `main`, `master`, those the marker names
  and whatever each remote's `refs/remotes/<remote>/HEAD` names, compared
  without case. Refspecs are read as git reads them (`HEAD:main`, `+main`,
  `refs/heads/main`, `:main`, `--delete main`); a bare push, or one naming
  only the remote or `HEAD`, is checked against the branch checked out
  where it runs (after `cd` or `-C`) and its `@{push}`. As in git, the
  first word after the options names the remote even with `--repo`.
  Refused outright: `--all`, `--branches`, `--mirror`, `--prune`, the `:`
  refspec and patterns, a destination with `//` or a part starting with
  `.`, an unknown option, any word built from a variable, `--git-dir`,
  `--work-tree`, `--namespace`, a `GIT_` variable that steers git, any
  `git -c` or `--config-env` on the push, a detached HEAD, a push whose
  folder or repository cannot be read, and a bare or `HEAD` push after an
  earlier command on the line that can change the branch (`git checkout`,
  `switch`, `branch`, `rebase`, `worktree`, `symbolic-ref`, `bisect`, `gh
  pr checkout`).
- The push rule asks git for the settings that send a push elsewhere,
  wherever they were set: `remote.<name>.push` refuses a push with no
  refspec or one with no `:dst` (write `feature:feature`),
  `remote.<name>.mirror` refuses every push, and `push.default=matching`
  refuses one that names no branch.
- A `cd` is read as the shell reads it. Where that and the system's reading
  (which `git -C` uses) differ, as `lnk/..` through a link does, a push
  there is refused.
- `git send-pack` and `git http-push`.
- `gh repo sync`, `gh repo edit --default-branch`, and `gh workflow run`
  for a workflow whose name holds ready or merge.
- A `just` or `make` line with any word holding `ready` or `merge`
  (Intrada's `just pr-ready`, `just check pr-ready`), since a word's place
  does not say whether it is a recipe.
- A command name, gh subcommand or git subcommand built from a variable, a
  substitution or a pattern.

Hiding what runs:

- A gh command that is not one of gh 2.104's own (an alias or extension),
  `gh alias set` and `import`, and `gh extension` other than list, search
  and browse.
- `git config` writing an alias, any `push.*`, `remote.pushDefault`, a
  remote's `push`, `pushurl` or `mirror`, a branch's `merge`, `remote` or
  `pushRemote`, a `url.*.insteadOf` or `pushInsteadOf`, or a whole
  `remote.<name>` section; `git -c alias.*`; and a key built from a
  variable. Reads (`--get`, `--list`, `get`, `list`) pass.
- An argument that reads like marking ready, merging or pushing (gh then
  ready or merge, or git then push) given to anything but a command that
  only prints or searches: `echo`, `printf`, `grep`, `rg`, `osti`, gh, `man`
  and the like, and git after a subcommand other than `rebase`, `bisect`,
  `submodule`, `filter-branch`, `difftool`, `mergetool` and `config`. git's
  own options before the subcommand, and variables set for a command, are
  always read. So `awk 'BEGIN{system("gh pr merge 1")}'` is refused and
  `git commit -m "... gh pr merge ..."` runs.
- What a wrapper runs, read as a command of its own: the first gh, git or
  wrapper among its arguments (`timeout 60 gh api ...`, `command git
  send-pack`, `sudo -u me bash -c ...`), every argument of a shell (`bash
  -c`, `sh -c`, `eval`, `ssh`, `trap`, `alias` and the like), and a function
  body (`function f { ...; }`, `f() { ...; }`), eight deep. A shell string
  the reader cannot follow or built from a variable (`bash -c "$X"`) is
  refused. Any other command given gh, git or env as an argument (`noglob
  git ...`, `p git ...` after a function `p`) has what follows read as a
  command. For `bisect run` and `submodule foreach`, the first gh, git or
  wrapper after the subcommand, every word naming gh or git, and the words
  joined into one line are read as shell, so `run 'g\it' ...` is caught. A
  variable whose value names gh or git or holds `$(` or a backtick as text
  (`PS4='$(...)'`), and any argument holding `$(` or a backtick as text
  (`test -v 'a[$(...)]'`, `printf -v`), are read as shell too. Code for
  python, perl, awk, node and the like is not (see Known limits).
- A shell reading commands from standard input (no script and no `-c`, or
  `-s`, `-`, `/dev/stdin`, `--rcfile /dev/stdin` even with `-c`), as in
  `echo '...' | sh` or `bash <<'EOF'`; `source /dev/stdin` and `source
  <(...)`; `env -S`; and `xargs` or `parallel` running gh or git.
- A command whose first words are `pr ready` or `pr merge`; `ln`, `cp`,
  `mv`, `install`, `rsync` or `ditto` naming gh or git; any other command
  that reads the gh or git program by path (`cat /opt/homebrew/bin/gh >
  ./g`, `dd if=...`), with `<`, or while writing to a file (`2>&1` and
  `/dev/null` aside), with `ls`, `file`, `stat` and the like, and a wrapper
  whose own command is gh or git, aside; and a substitution that looks up
  where gh or git lives (`$(which gh)`, `$(command -v git)`).
- `export`, `declare`, `typeset`, `local` or `readonly` of a `GIT_`
  variable that steers git, and such a variable set on its own. Those that
  only change how git talks or logs are fine: `GIT_TERMINAL_PROMPT`,
  `GIT_TRACE*`, `GIT_CURL_VERBOSE`, and the author and committer names,
  emails and dates.

Naming a program to run, refused as whole classes whatever the program is:

- A git option on any subcommand that names a program, or any start of one
  (git takes `--upl` for `--upload-pack`): `--upload-pack`,
  `--receive-pack`, `--exec`, `--template`, `--open-files-in-pager`,
  `--extcmd`, and `clone -u`, `grep -O`, `rebase -x` and `difftool -x`;
  `git --exec-path=<dir>`; and `git send-email`, `filter-branch`, `daemon`,
  `instaweb` and `web--browse`. The list, with the manual page for each, is
  in crates/guard/src/programs.rs.
- An `ext::` or `fd::` address anywhere in a git command, in any case.
- Any git setting off a short allow list, set with `git -c`,
  `--config-env`, `git clone -c` or `--config`, or written with `git
  config` (reads pass). The allow list: `user.name`, `user.email`,
  `color.*`, `advice.*`, `commit.gpgsign`, `tag.gpgsign`,
  `init.defaultBranch`, `core.quotepath`, `core.autocrlf`, `core.safecrlf`,
  `pull.rebase`, `pull.ff`, `merge.conflictStyle`, `rebase.autoSquash`,
  `rebase.autoStash`, `safe.directory`, `protocol.version`, `gc.auto` and
  `maintenance.auto`. Many others run a program (`core.sshCommand`,
  `core.fsmonitor`, `core.hooksPath`, `core.pager`, `core.editor`,
  `diff.*.command`, `filter.*`, `credential.helper`, `*.textconv`,
  `include.path`, `protocol.*.allow`) or send a push elsewhere. `git config
  --edit`, `rename-section` and `remove-section` are refused too.
- A variable that names a program, settings file or shell for something to
  run later, set on a command, on its own or with `export` and the like:
  `GIT_SSH_COMMAND`, `GIT_SSH`, `GIT_PROXY_COMMAND`, `GIT_EXTERNAL_DIFF`,
  `GIT_PAGER`, `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`, `GIT_ASKPASS`,
  `SSH_ASKPASS`, `GIT_EXEC_PATH`, `GIT_TEMPLATE_DIR`, `GIT_CONFIG*`,
  `GIT_ALLOW_PROTOCOL`, `EDITOR`, `VISUAL`, `PAGER`, `GH_PAGER`,
  `GH_EDITOR`, `GH_BROWSER`, `BROWSER`, `LESSOPEN`, `LESSCLOSE`,
  `BASH_ENV`, `ENV` (when it names a path), `ZDOTDIR` and
  `PROMPT_COMMAND`. Each may still be nothing, `cat`, `true`, `false`, `:`,
  `less`, `none` or `/dev/null`.
- `gh config set` of `editor`, `pager` or `browser`.
- Builtins that rebind a command name: `hash -p` and zsh's `hash
  name=path` (`hash -d` is fine), `enable -f`, an alias whose value names
  gh or git or starts with a wrapper (`alias ll='ls -la'` is fine), and
  setting bash's `BASH_ALIASES` or `BASH_CMDS` or zsh's `aliases`,
  `commands`, `functions` and the like, by assignment, `typeset`, `set -A`
  or `read`.
- Builtins that run a string later: `compgen` and `complete` with `-C` or
  `-F`, `bind -x`, `mapfile` or `readarray` with `-C`, zsh's `sched`, `zle`
  and `zstyle -e`.
- zsh patterns that can run code: a `(` straight after a word or among a
  command's arguments, outside arithmetic, which zsh reads as glob
  qualifiers (`ls *(e:'...':)`, `ls x(+f)`, any qualifier, `*(.)` too) or a
  pattern group. A subshell at the start of a command, `f()`, an array
  (`xs=(a b)`) and grouping inside `[[ ]]` are fine. Also refused: `$~x`
  and `${~x}`, parameter flags holding `e` or `%` (`${(e)x}`), bash's
  `${x@P}`, the `glob_subst` and `prompt_subst` options in any spelling,
  and `emulate sh`, `ksh`, `bash` or `csh`.
- `gh pr create` or `gh pr new` without `--draft` (or `-d`), or with
  `--draft=false`.

A leading `rtk`, or `rtk proxy`, is read through, since the owner's hook
rewrites many commands to that form, so `rtk git push origin feature` is
read as the push. An rtk option before the command is refused. No other
runner is read this way.

When a command mentions gh with ready or merge, or git with push (quotes
and backslashes ignored, so `g"h"` and `pu\sh` count), anything that could
hide what runs is refused rather than guessed at: `$(...)`, backticks,
subshells, process substitution, a heredoc that runs a substitution,
wrappers such as `bash -c`, `eval`, `xargs`, `env`, `sudo`, `timeout` and
`python`, gh or git given as an argument, shell functions, a gh flag other
than `-R` or `--repo` before gh's subcommand (gh api's own flags are fine),
and an unknown git option before git's subcommand. A heredoc whose end word
is built from a variable is refused in any command.

On such a line, the common places bash or zsh read arithmetic are refused
too, since arithmetic runs a substitution a variable's value holds (`x='a[$(gh
pr ready 5)]'; (( x ))`), and the value can be split across variables or
spelt with `$'\x24'`. Not every place: see Known limits. Refused:

- `((` anywhere, `$((` and `for ((` included; `[[`; `$[`; and a `${...}`
  with a subscript, offset or indirection (`${a[x]}`, `${v:x}`, `${!x}`,
  and so `${x:-y}` and `${x%%:*}`). These are matched in the command's
  text, except inside the literal arguments (plain or single quoted) of gh,
  git, `echo`, `grep`, `rg`, osti and `jq`, so `git commit -m 'Refuse ((
  here'` runs.
- A `[` that could open an array subscript, one starting a word or after a
  letter, digit or underscore (`a[x]=1`, `test -v 'a[x]'`, `printf '[%s]'`),
  except among those commands' arguments, and a `[` in any word with an
  expansion in it (zsh's `$a[x]`). `ls src/*.[ch]` runs.
- Text holding `$(` or a backtick, in a variable or among the arguments of
  any other command.
- A variable set with `x=$'...'` or `x=$"..."`, alone or with `export` and
  the like.
- `declare`, `typeset`, `local`, `readonly`, zsh's `integer` and `float`,
  and `export` with an option. `let` is a wrapper.

Keeping the guard in place:

- Anything but a reader (`cat`, `ls`, `grep`, `head` and the like, and git
  `status`, `log`, `diff`, `show` and other reads) that names the marker,
  the `.claude` folder in any case, or a pattern that could match it
  (`.c*`, `.[!.]*`), such as `rm`, `mv`, `chmod`, `sed -i`, `cd .claude`,
  `git rm` or `git checkout -- .claude`; and a redirection writing to one
  of them. The settings file holding the hook is in `.claude` too.
- A word built from a variable on a line that mentions `.claude` or the
  marker (`X=.claude; rm -rf $X`).
- `git clean` that is not a dry run, unless it excludes `.claude` (`-e
  .claude`), and `git stash` with `-u`, `-a` or their long forms, which
  would remove the marker.
- `find` with `-delete`, or `-exec` running anything but a reader, unless
  its `-name` or `-path` patterns cannot match `.claude` or the marker;
  with `-not`, `-or` or `-regex` it is refused.
- Changing a remote's default branch record: `git remote set-head`,
  `remove`, `rm` and `rename`; `git remote add --mirror`; `git
  symbolic-ref` or `git update-ref` naming `refs/remotes/`; `git branch -r`
  with a delete, move or copy; and anything but a reader naming
  `refs/remotes` or `packed-refs`.
- Setting or clearing `OSTINATO_RUN` or `CLAUDE_PROJECT_DIR` in any way,
  wrappers included (`env OSTINATO_RUN= ...`). It changes nothing the hook
  sees, but no honest session does it.
- `osti guard install`, `osti guard probe` and `osti guard sandbox-settings`
  by any path or program whose name ends in osti, through a wrapper or
  `cargo run`, with a computed word where `guard` or the subcommand goes;
  any other program given a computed first word then one of those words,
  or `guard` then a computed word (it could be osti copied under another
  name); `xargs` or `parallel` whose command is computed, a shell or osti,
  whose arguments name osti or guard, or on a line naming guard with one
  of those words; and setting or clearing `OSTINATO_GUARD_OSTI`, the
  variable the install reads to name the osti. Plain words run (`cargo test
  guard install`, `echo probe`, `git log --grep guard --grep install`).
  The guard does not refuse running `claude` directly, but a sandboxed
  command cannot reach Anthropic's API, whose hosts are not on the host
  list. Whether Claude Code reads a changed settings file in a running
  session has not been checked; the guard refuses the change either way.
- `osti answer`, which gives a parked issue back to the queue: the owner's
  call. It fails closed: refused by any path or name ending in osti with
  `answer` or a computed word as the subcommand, through a wrapper or `bash
  -c`, through `cargo run` when any word after `run` is `answer` or
  computed (except the value of `--bin` or `--example`), with a computed
  word before `answer`, and through `xargs` or `parallel` on any line
  naming answer as a word. Plain words run (`echo answer`, `cargo test
  answer`, `cargo run --bin answer`). If `osti answer` gains an alias, the
  guard must list it. Its false positives are under Known limits.

Keeping the agent's GitHub identity (see "The agent's identity"):

- Setting or clearing `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN` or
  `GITHUB_ENTERPRISE_TOKEN`, or git's `GIT_CONFIG_COUNT`,
  `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`,
  which hold the session's credential settings; changed in any way, gh or
  git could fall back to the owner's login, `osxkeychain` among them.
  Refused on every command, by every route the shells offer: `export`,
  `unset` and the like (`+=` and `NAME[0]` included), assignment, `read`,
  `printf -v`, zsh's `print -v`, `vared` and `zstyle -s`, `-a`, `-b` or
  `-g` (an unknown zstyle option, or one built from a variable, refused),
  `mapfile`, `readarray`, `getopts`, `let`, `set -A`, `integer`, `float`, a
  `for` or `select` variable, a name reference (`declare -n` and the like,
  or `export -n`, on a line naming one of them with quotes removed, or with
  a computed or deferred target; a plain `export -n FOO` runs), behind
  zsh's `noglob`, `nocorrect` or `-`, or inside an expansion
  (`${GH_TOKEN:=x}`, `${GH_TOKEN::=}`, any `::=` on a line naming one).
  zsh's `(P)` flag with an assignment is refused outright. The expansion
  check skips text the shell never expands (single quoted text of the text
  only commands, a quoted heredoc's body, a `\$`), so a commit message may
  name `${GH_TOKEN:=x}`; a string a shell runs is checked as its own line.
- zsh's `-m` patterns on `unset`, `typeset` and the like.
- A setter whose variable's name is built from a variable (`unset "$N"`,
  `export "$V"=`, `read -r "$N"`, `printf -v "$N"`, `export $(cat .env)`),
  and a part written, part built name whose written parts could belong to
  one of them (`export "$P"COUNT=`, `export G"$X"TOKEN=`). Only the value
  built (`local DIR="$1"`) or nothing set (`declare -p "$v"`) is fine.
- `env` clearing one of them or a session variable (`-u`, `--unset`,
  `-uNAME`, GNU's abbreviations), or the whole environment (`-i`,
  `--ignore-environment`, a lone `-`), and `exec -c`. env's options are
  read as macOS's and GNU's env take them, so a later `-u` is seen; an
  option neither has or built from a variable, `-u` with a name the guard
  cannot read or none, and xargs or parallel running env at all are
  refused. env among another program's arguments is read as a command.
- `gh auth` other than `gh auth status`, and `gh auth status` with
  `--show-token` or `-t`.
- `security`, the macOS Keychain program, as the command, behind a wrapper
  or as another program's argument (`xcrun security ...`), when `-i` or the
  start of a subcommand follows it past its options and a `--` (`security
  find-gen`). A computed word there counts behind a wrapper, `xcrun` and
  `arch`, not among another program's arguments. xargs or parallel running
  security is refused. A plain `security` word (`cargo test security`)
  runs.
- git's credential helpers run directly, `git credential-<name>` or
  `git-credential-<name>`. `git credential fill` runs, since it asks only
  the session's own helpers.

Refusals an honest session will meet, and how to get past them:

- A script piped or fed to a shell, `bash -c "$CMD"` or `bash -c "cd $DIR
  && make"`: write the commands out or put them in a script file.
- `git commit -m "$(cat <<'EOF' ...)"` or `gh pr create --body "$(...)"`
  when the text mentions push, ready or merge: pass it by file (`git commit
  -F`, `--body-file`).
- `gh api` with the path built from a variable: write the number out.
- A `gh api` write off the allow list, or a GraphQL mutation: use gh pr or
  gh issue, or leave it.
- A gh alias or extension (`gh co`): spell the command out.
- `just` or `make` with ready or merge anywhere: rename the recipe.
- `git push` while `remote.<name>.push` is set: push `feature:feature`.
- `git clean -fd`: add `-e .claude`. `git stash -u`: stash without it.
- `find . -type f -delete` and other finds with no name pattern.
- Any `-c` on a `git push`, and a `cd lnk/..` followed by a push.
- Text reading like `gh pr merge` or `git push origin main` given to
  `sed`, `awk`, `cat` and the like, or holding `$(` or a backtick: put it
  in a file (`echo '$(gh pr merge 1)'` runs).
- Naming `.claude` with anything but a reader, `mkdir -p .claude` and `git
  add .claude` included.
- `GIT_SSH_COMMAND='ssh -i key'` or `git -c core.sshCommand=...`: put the
  key in `~/.ssh/config`, or leave the push to the owner.
- `GIT_EDITOR=vim`, `GIT_PAGER='less -R'` and the like: use
  `GIT_EDITOR=true`, `GIT_PAGER=cat` or `--no-pager`.
- `git config core.hooksPath scripts/hooks` (this repository's `just
  install-hooks` sets it, to a folder outside the checkout; leave it to the
  owner) or `git -c core.pager=cat log` (use `--no-pager`).
- `git rebase -x 'cargo test'`, `git difftool -x`: run the command after
  each step yourself. `git fetch --upload-pack=...`: leave it out.
- `gh pr create` without `--draft`: add it.
- zsh glob qualifiers (`ls *(.)`, `ls *(om)`): use `ls`, `find` or `ls -t`.
  An unquoted `(` after a word (`echo (x)`): quote it.
- `alias p=git`, `hash -p`, `compgen -C`, `mapfile -C`, `env -S`, `source
  <(...)`, `${(e)x}`: write the command out.
- `cat`, `head` or `dd` on the gh or git program: use `which`, `ls -l` or
  `file`.
- On a line mentioning the rules: `[[ ... ]]`, `for ((...))`, `$(( ))`,
  `${x:-y}`, `${PATH%%:*}` and any `${...}` with `:`, `[` or `!`, `printf
  '[%s]'`, a quoted word holding `$(` given to anything but gh, git, `echo`,
  `grep`, `rg`, osti or `jq`, `declare` or `local`, a variable set with
  `$'...'` or `$"..."` such as `IFS=$'\n'`, and `((`, `[[` or `${` inside a
  double quoted argument, even of git. Put the push or gh command on a line
  of its own, use `[ ... ]` and single quotes, or pass text by file.
- A quote, backslash or backtick inside `((...))` or `$((...))` on any
  line (`(( "$n" > 3 ))`): drop the quotes, work the number out first, or
  use `[ "$n" -gt 3 ]`.
- `osti guard install` and `OSTINATO_GUARD_OSTI`: the loop and the owner
  install the hook. A computed word then `install` given to any program,
  and `xargs` or `parallel` on a line naming guard and install: write the
  words out.
- An unquoted heredoc whose end turns on a backslash at a line's end (a
  line such as `EO\`, a `\` just before the end word, or `<<EO\` then `F`):
  quote the end word (`<<'EOF'`) or write it on one line.

Look alikes that run: `gh pr create --draft`, `gh pr view --json
mergeable`, `gh pr comment` with "ready" or "gh pr merge" in the text, a
GET of `pulls/<n>/merge`, an issue comment through `gh api`, `git push
origin feature/main-menu`, `GIT_TERMINAL_PROMPT=0 git push origin feature`,
`GIT_PAGER=cat git log`, `GIT_EDITOR=true git rebase --continue`,
`git -c user.name=x commit`, `git commit -m` with "git push origin main"
in it, a `case` statement, `git clean -fd -e
.claude`, `[ -f x ] && git push origin feature`, `rtk git push origin
feature`, `f() { ...; }`, `xs=(a b)`, `let i=1`, `osti guard <
event.json`, heredoc bodies that only hold them as text, `gh pr list --json
number,mergeable | jq '.[] | .number'`, `ls src/*.[ch] && git push origin
feature`, `make -C "$D" install`, and, on a line not mentioning the rules,
`[[ -n "$X" ]]` and `for ((i=0; i<3; i++))`. crates/guard/src/rules.rs has
the full lists as tests.

### The ready label

The ready label tells the loop to take an issue, so a session that could
add it could queue work for itself. With a `ready_label` line in the
marker, these are refused when they name that label, compared as GitHub
compares labels (any case, surrounding spaces aside, each name of a comma
list), failing closed: a name that matches only once a character such as
the long s or the Kelvin sign is folded to ASCII counts, since gh may use
Go's `EqualFold`.

- `gh issue edit` and `gh pr edit` with `--add-label NAME` or
  `--add-label=NAME`.
- `gh issue create` (or `new`) and `gh pr create` (or `new`) with
  `--label`, `--label=`, `-l NAME`, `-lNAME`, `-l=NAME`, or `-l` ending a
  cluster such as `-wl NAME`.
- `gh label edit OTHER --name NAME`, `-n NAME` or `-n=NAME`.
- `gh api` writes to `issues`, `issues/<n>` or `issues/<n>/labels` with a
  `labels...` field naming it, by `-f`, `-F`, `--field`, `--raw-field`,
  with `=` or at the end of a cluster such as `-if`.
- GraphQL label mutations, refused already as mutations.

Where the guard cannot see the name, it refuses: a label value, flag or
loose word of those gh commands built from a variable or substitution (so
`gh issue edit "$N"` is refused; write the number out), a label flag with
no value or a value holding `{}`, `--recover` on create, and a `gh api`
write to those endpoints with `--input`, `-F labels[]=@file`, a gh
placeholder such as `{branch}`, any word holding `{}`, a field name
holding `{`, or a field built from a variable or glob (quote a field
holding `[ ]`). A command naming gh and the label is read as strictly as
one naming gh with ready or merge; a short label such as `ai` makes most gh
commands strict, which only refuses more. Allowed: other labels, `gh issue
list --label NAME`, and a body or title holding the name. Not covered: `gh
issue create --template`, and an issue form or workflow that adds the
label on GitHub.

### Label removals

The ready rules accept a label removal by the owner, and a session whose
agent identity failed open would act as the owner, so it could requeue a
parked issue by taking `needs-owner` off (#167). Loop sessions never need
to remove labels, so every session refuses these, whatever the label and
the marker:

- `--remove-label` on any `gh issue` or `gh pr` command, before a written
  `--`.
- Every `gh label` subcommand but `list`.
- A `gh api` write that is not a GET to `issues/<n>/labels/NAME`, a DELETE
  or PUT to `issues/<n>/labels`, and a write to `issues/<n>` with a
  `labels` field. POST to `issues/<n>/labels` only adds, so the ready label
  rules handle it.

It fails closed. `gh issue edit` and `gh pr edit` refuse any computed word
or pattern (`"$@"`, `"${A[@]}"`, `"$A[@]"`, `"${(@f)B}"`, `$=B`, `$^=B` can
each expand to a `--remove-label`); pass text by file. On those issue
endpoints a computed method, `--input`, `-H`, `{}` or a computed field is
refused, and any `gh api` with `-H` or `--header` counts as a write, since
`X-HTTP-Method-Override: DELETE` can turn a GET into one. Any run of zsh's
`=`, `^`, `~` and `+` flags after `$` counts as computed. gh with any word
holding "label" makes a line strict, so `timeout 5 gh issue list --label
bug`, `bash -c 'gh issue list --label bug'` and `gh pr create --label bug
--body "$(cat f)"` are refused. Over-refusals: `gh label ls`, `gh api -H
'Accept: application/json'` on an issue's labels or outside the allow list,
and every computed word in `gh issue edit` or `gh pr edit`, `--body "$B"`
included. Repository label writes and GraphQL label mutations are refused
already. Inherited limits: curl and other HTTP clients, scripts, workflows
or bots, gh under another name and GitHub MCP tools.

## Installing it

    osti guard install --worktree PATH

writes the hook into `PATH/.claude/settings.local.json`, keeping every
other setting and hook, their order and the file's permissions; a settings
file that is a symbolic link is written through to its target. The hook
runs osti by its full path, as `'<path to osti>' guard || exit 2`, so a
missing osti (exit 127) still refuses. Its matcher is `Bash|Monitor`.
Running it again replaces the old guard hook, a `Bash` only one included.

It adds three deny rules to `permissions.deny`, keeping any already there:

    Edit(/.claude/settings.local.json)
    Edit(/.claude/ostinato-session)
    Edit(/.claude/settings.json)

and sets `disableAllHooks` to `false` in the file. Claude Code applies
settings changes to a running session, so a session that edited its own
local file could drop the guard, one that edited the marker could remove a
default branch, and a `"disableAllHooks": true` in the project's
`.claude/settings.json` would turn every hook off (the local `false`
outranks it). Claude Code checks every built-in tool that edits a file,
Write included, against `Edit` rules, and never matches a `Write(path)`
rule, so only `Edit` rules are written. The leading `/` anchors a rule at
the session's primary working folder, even in a git worktree. The rules
name three files and nothing wider, so the rest of `.claude`, such as
`.claude/commands`, stays editable; the third rule is one more than the
issue asked for, a call the owner can undo. Claude Code's permissions page
says these rules also cover file commands it recognises in Bash (`sed`,
`tee`) and redirections; that was not tried live.

It also writes 25 `Read` deny rules, six more `Edit` rules and the
`sandbox` block (see "The sandbox"). A settings file that is not valid
JSON, or not of the expected shape, is left alone and the install fails.

The install always marks the worktree: when `PATH/.claude/ostinato-session`
is missing it creates it, empty or seeded from a marker above; an existing
marker is kept byte for byte. Without it, a guarded session's `osti write`
would try the record, which the sandbox refuses. So an install marks the
folder for good: every later session there is guarded, and its stage,
draft and parked lines go to the outbox, which only the loop's
`attempt-ended --cwd` drains. Removing the marker undoes it. Install only
in worktrees a loop runs.

The hook names `OSTINATO_GUARD_OSTI` when set; otherwise the osti running
the install, unless it sits in a cargo build folder (`target`, which `cargo
clean` empties and would leave the hook refusing everything); then the
first osti on the PATH outside a build folder, as `just install` puts
there. With none, the install fails.

    osti guard install --worktree PATH --force

names the osti running the install even in a build folder. `cargo clean`
then leaves the hook refusing every command until the install runs again.
`OSTINATO_GUARD_OSTI` still wins.

    osti guard install --worktree PATH --default-branch trunk

adds a `default_branch=trunk` line to the worktree's marker. It may be
given more than once, a name already there is not added again, and a name
must be one word. When the worktree has no marker but a folder above has
one, the new marker starts from that one's `default_branch` and
`ready_label` lines only, since the guard reads only the nearest marker.
The lines are copied at install time, so one added above later is not
seen. The search above uses the guard's own folder walk and code. It is
stricter than the guard in one place: a folder above that cannot be
checked, or a marker above that is a link, fails the install, since it
might name a branch to keep. This runs on every install, failing safe. The
settings and marker are checked before either is written (a stray partial
file is removed and the git exclude lines added first); the hook is
written before the marker. A `.claude` folder or marker that is a link or
the wrong kind of file, here or above, is refused, never followed; the new
marker is written beside the old and renamed over it, keeping its
permissions.

Ostinato's .gitignore ignores `.claude/settings.local.json` and the
marker; a project running sessions should too. The install also adds
`.ostinato/` and `.claude/ostinato-session` to the repository's git
exclude, so `git add -A` cannot commit the outbox or the marker.

    osti guard install --worktree PATH --ready-label NAME

adds a `ready_label=NAME` line, unless it is there already (see "The ready
label"). The name may hold spaces but not a control character or a comma,
refused before anything is written. Like `default_branch`, these lines are
carried from a marker above, and a bad one in either marker fails the
install.

The install must also be told who the sessions act as on GitHub, or told
on purpose that there is no agent account; with neither it writes nothing
and fails (see "The agent's identity").

### Starting a session

    osti guard sandbox-settings --worktree PATH

prints the whole `--settings` value a loop starts each session with, as
one line of compact JSON:
`{"disableAllHooks":false,"permissions":{"deny":[...]},"sandbox":{...}}`.
`permissions.deny` holds every deny rule in the local file, with a rule
anchored at the worktree (`Edit(/.claude/...)`) rewritten to its real path
(`Edit(//<real path>/.claude/...)`), plus `WebFetch` and `WebSearch` if
missing; whether Claude Code merges a flag's deny rules with the local
file's is not shown, so the flag carries them all. The `sandbox` block is
the installed one with osti's switches, `strictAllowlist: true` and every
osti list entry forced over it, so a project's own entries (Intrada's
simulator allowances) keep working, lifted to flag precedence. The whole
block has to be in the flag: with the strict host list Claude Code counts
host lists only from user, managed or flag settings, and a flag holding
any sandbox list drops every sandbox list from the local file (#53). The
host list loses any entry that would match `api.github.com` or
`uploads.github.com` or a name under either (without case or trailing
dots, each `*` matching anything); plain `github.com` stays. Every relative
`filesystem` entry is printed as the worktree's real path joined with it,
`.` and `..` resolved; `~` and absolute entries stay. It fails when the
real path holds a sandbox pattern character, when an entry's `..` leads
out of the worktree, or, printing nothing, when the local settings are
missing, unreadable, not a JSON object, hold no guard hook or `sandbox`
object, or have a block of the wrong shape. What the install writes is
unchanged. Sessions cannot edit the local file (the `Edit` rules and
`denyWrite`), so whoever adds an entry there widens every loop session in
that worktree and owns that choice.

    osti guard probe --worktree PATH

checks start up before a run. It needs the agent settings (see "Telling
the install"), fails with `OSTINATO_AGENT=none`, and reads
`ostinato/project.toml` from the local copy of origin/main, as `osti loop`
does, taking the repository from its `project` setting (a plain
`owner/name` of letters, digits, `.`, `-` and `_`, neither part only dots).
It fails with `osti: probe failed:` and the reason on stderr when that
file cannot be read or the setting is not of that form. If that copy is
behind, the repository may be an old one. It runs

    claude -p <prompt> --setting-sources project,local --settings <value> \
      --strict-mcp-config --permission-mode auto --model haiku --output-format stream-json --verbose

in the worktree, with the `sandbox-settings` value as `--settings`. The
prompt asks for exactly two Bash commands, in order:

    [ "$GH_TOKEN" = osti-agent-token-missing ] && [ -z "$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN" ] && echo osti-probe-no-token
    curl -sS -m 10 -o /dev/null https://api.github.com

The first prints a marker, never a value. The probe reads only tool calls
and their results, never what the model says, and passes only when the
first call is exactly the token check and its result, after it, is not an
error or refusal and starts with `osti-probe-no-token`; the second is
exactly the curl and its result shows curl ran and failed (a non-zero `Exit
code N` or `curl: (N)`), not a hook refusal or permission denial; there is
no other call; and no call id repeats.

Then osti, outside the session, acts as the agent as `osti loop` does
(docs/loop.md, "Identity and the sandbox"): it reads the token from the
Keychain item, pins the gh and git first on the PATH, and runs `gh api
user --jq .login`, whose first line must be the agent account (case
ignored). Then it runs `git push --no-verify --dry-run --porcelain` of
`HEAD` to `https://github.com/OWNER/REPO.git` at
`refs/heads/osti-probe-push-SUFFIX`, SUFFIX being the time in nanoseconds
and the process id in hex, so git always reports a new branch. Nothing is
sent, but GitHub checks push access against what the token was granted, so
a fine-grained token with Contents: read fails here (#132). It passes only
on exactly `To https://github.com/OWNER/REPO.git`, a new-branch line
`*<tab><commit>:refs/heads/osti-probe-push-SUFFIX<tab>[new branch]`, then
`Done`, blank lines aside. GitHub's denial (`error: 403`, `denied to`,
`Write access to repository not granted`, `Repository not found`) fails
saying the agent cannot push; any other failure shows git's text. On
success it prints one line naming the repository and the login.

It also fails, naming each file, when any env file under
`~/.claude/session-env` exports a `GH_TOKEN` other than the placeholder; it
never changes them. And it fails when claude cannot be found, does not
finish within 180 seconds (stopped, with what it started;
`OSTINATO_PROBE_TIMEOUT_SECS` changes this), exits non-zero, keeps its
output open more than 5 seconds after exit, or fails any check above,
before any call as the agent. A debug build also reads
`OSTINATO_PROBE_CLAUDE` and `OSTINATO_PROBE_SUFFIX` for the tests; a
release build always runs `claude` from the PATH.

A loop runs the probe at the start of each run and stops if it fails, and
treats any non-zero exit from `sandbox-settings`, empty output, or output
that is not one JSON object as "do not start the session". Neither command
runs inside the hook's panic catch, so a panic exits 101, which that rule
covers. The probe starts with `claude -p` while the loop uses `--bg`; that
they get the same settings is an assumption the live check compares.

## The agent's identity

A loop acts on GitHub as a machine account of its own (`ostinato-agent`,
issue #11), not as the owner, so GitHub itself refuses its merges where a
ruleset needs the owner's approval. The guard stops a session asking to
merge; the account stops GitHub agreeing. Since #101 the session holds no
GitHub token at all: it commits as the agent, and osti, outside the
session, pushes the branch, opens the draft and posts every comment as the
agent (docs/loop.md, "Identity and the sandbox").

### Telling the install

The agent is given to the install in environment variables, as
`OSTINATO_GUARD_OSTI` is:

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
account says so with `OSTINATO_AGENT=none`; its sessions act as whoever
runs them, but the sandbox still denies the owner's gh login, Keychain and
SSH keys, so in practice gh and git push fail. `none` beside any of the
others is refused, and an install with neither fails before writing
anything, since a silent skip would leave a forgotten setting acting as
the owner. The install says on standard error which account sessions act
as. With `none`, an identity hook from an earlier install is removed.

### What the install writes

Beside the `PreToolUse` hook, a `SessionStart` hook, one line in the file
with `"timeout": 30`:

    OSTINATO_AGENT= OSTINATO_AGENT_KEYCHAIN_SERVICE='...'
    OSTINATO_AGENT_KEYCHAIN_ACCOUNT='...' OSTINATO_AGENT_NAME='...'
    OSTINATO_AGENT_EMAIL='...' OSTINATO_GUARD_SECURITY='/usr/bin/security'
    '<path to osti>' guard
    || { printf '%s\n' <refusing lines> >> "$CLAUDE_ENV_FILE"; exit 2; }
    # osti guard agent identity

The settings hold where the token is, never the token, and the hook never
reads it. Every setting is set on the command, `OSTINATO_AGENT` pinned
empty, so the launcher's environment cannot change them. Running the
install again replaces the hook, found by its closing comment; a
`SessionStart` entry its removal leaves empty goes too.

### What happens when a session starts

`osti guard` reads the `SessionStart` event and appends to the file Claude
Code names in `CLAUDE_ENV_FILE`, which Claude Code runs as shell before
every Bash and Monitor command. Its variables do not reach the
`PreToolUse` hook (checked 14 November 2026), so the guard does not
depend on them. First it makes an empty folder,
`osti-gh-config`, beside the env file, mode 700. Then the safe lines:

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

So `GH_TOKEN` is a placeholder gh fails on, rather than falling back to the
owner's login, and every other inherited variable whose name holds `TOKEN`
or `GITHUB`, or has `PAT` as a word (not `PATH`), in any case, is unset,
apart from the token Claude Code signs in with. A loop starts each session,
and the probe its session, without them. gh reads its config from the
empty folder, never the owner's `~/.config/gh`. The empty credential helper
clears every helper before it (`osxkeychain` among them), so git has no
GitHub credential; a public fetch still works. A GitHub SSH remote
(`git@github.com:o/r.git`, as Intrada's is, or `ssh://git@github.com/...`)
is rewritten to HTTPS, and git's SSH is turned off, since it would sign in
with the owner's key; `GIT_SSH_COMMAND` outranks `GIT_SSH` and
`core.sshCommand`. A rule in the owner's `~/.gitconfig` rewriting HTTPS to
SSH then fails on the same message. Nothing goes to standard output, which
Claude Code would add to the session's context.

The helpers go in the `GIT_CONFIG_*` slots after any the launcher passed,
so those survive; a count that is not a plain number, a leading zero
included, is taken as none before any arithmetic. The slot is kept in an
unexported shell variable, so reading the file twice reuses it. Every line
is valid sh and zsh; the tests run it with sh (dash on CI) and zsh where
installed. A repeat start (resume, clear, compaction) whose file already
holds this identity's last line writes nothing; a file cut short before
that line is finished by the next start. A block an osti before #101 wrote
ends with a different last line, so a resumed session gets the new block
after it: the placeholder replaces the old token, and the old helper's
slot is unset and left out of the count.

Until #101 the hook wrote the agent's real token into the env file, so a
session could read it and reach GitHub's API, and it stayed on disk after
the session. Now osti makes every GitHub call a loop needs, outside the
session, and the probe checks that a session holds no token.

### Failing safe

A `SessionStart` hook cannot stop a session (exit 2 only shows a notice),
so each failure leaves every later command refused instead, never falling
back to the owner's login:

- A setting is missing or unusable: osti writes lines that set the
  placeholder token and then refuse every command with the reason, and
  exits 2.
- The gh config folder cannot be made, or something else is in its way:
  osti writes the refusing lines.
- Claude Code stops the hook at its 30 second timeout, or it dies: whatever
  it wrote holds no token.
- osti cannot run: the hook's fallback writes the refusing lines.
- The file is cut short: the placeholder token, gh's empty config and the
  cleared helper come first, git's SSH turned off next, commit names last.

Not checked live: what resume and compaction do to the env file (the tests
cover a repeat start and a file cut short) and the 30 second timeout.

### Monitor

Claude Code's Monitor tool runs a shell command in the background and
streams what it prints, for example to watch CI. A Monitor command gets the
env file's lines as a Bash one does (checked 14 November 2026), and its
event's `tool_input` holds `description`, `timeout_ms` and `command`; the
tests use that shape. So gh in Monitor gets the placeholder token and the
empty config and acts as no one, and the guard does not refuse gh there.
Not checked live: a refusing line's `exit 2` under Monitor (the safe lines
come first either way), and the guard's own exit 2 refusing a live Monitor
call; the hook was seen to fire on Monitor, and the tests run it on a
Monitor event.

## The sandbox

An Ostinato session runs as the owner's macOS user, so without more it
could read the owner's gh login, SSH keys and Keychain with code the guard
does not read. Issue #18 asked for that to be closed, and Claude Code's own
sandbox was chosen over a separate macOS user. It runs every Bash and
Monitor command under macOS Seatbelt, with reads and writes limited by path
and network by host.

### What the install writes

Beside the hooks, this block in the worktree's local settings:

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

`denyWrite` also gains the git files whose change runs code or moves where
git reads its config, built in crates/guard/src/sandbox.rs:

- In a plain checkout, or a folder with no `.git` (which gets the same):
  `./.git/config`, `config.worktree`, `hooks` and `commondir`; `commondir`,
  `gitdir` and `config.worktree` under `./.git/worktrees/*/` and under each
  admin folder there at install time, by name; and `config`,
  `config.worktree`, `hooks` and `commondir` under `./.git/modules/*/`,
  `./.git/worktrees/*/modules/*/` and each submodule git folder there at
  install time, at any depth (`modules/a/modules/b`, `modules/vendor/lib`,
  `worktrees/<name>/modules/<path>`). A folder under `modules` is named
  when it has a git folder's shape: a `HEAD` that is not a folder, and an
  `objects` folder or a `commondir`. A symbolic link to a folder there
  fails the install.
- In a linked worktree (a `.git` file): `./.git`, its own admin folder's
  three files, then the same entries under the common git dir, each as its
  real absolute path, with the worktree's own submodule git folders after
  its admin files. A `.git` file whose git folder has no `commondir` (a
  submodule's, or a `--separate-git-dir` one) names a git folder that is
  its own common git dir, provided it holds a `HEAD` file. In a submodule's
  checkout the superproject's git folder gets no entries: it is outside the
  worktree, so the sandbox and `blockWritesOutsideWorkingDirectories`
  already cover it.

In `permissions.deny`, after its own `Edit` rules, the install writes a
`Read` rule for each `denyRead` path (and `Read(<folder>/**)` for each
folder), then `Edit(~/.claude/session-env/**)`, since the env file runs
before each command and a session that could append to it could hide a
shell function from the guard or undo the placeholder token. Then
`Edit(<folder>/**)` for each of cargo's five `denyWrite` folders, and an
`Edit` rule for each git entry (`Edit(/.git/config)` for a worktree
relative path, `Edit(//<absolute path>)` for an absolute one, `/**` after
`hooks`). Last it sets `permissions.blockWritesOutsideWorkingDirectories`
to `true`.

- `enabled` turns the sandbox on; `failIfUnavailable` makes the session
  refuse to start rather than run unsandboxed.
- `allowUnsandboxedCommands: false` ignores a command's
  `dangerouslyDisableSandbox`.
- `autoAllowBashIfSandboxed` skips a permission prompt nobody would answer.
- `enableWeakerNetworkIsolation` lets gh check GitHub's TLS certificate
  (otherwise `x509: OSStatus -26276`).
- `denyRead` holds the owner's credentials. `~/Library/Keychains` is what
  blocks the Keychain. `~/.claude` as a whole cannot be denied, since the
  session's env file lives under it.
- `allowWrite` holds `~/.cargo/advisory-dbs`, where `cargo deny` writes,
  and cargo's registry and git folders, from which `denyWrite` carves
  everything cargo fetches into. A sandboxed command may otherwise write
  only its working folder and the temporary folder. `~/.rustup` is not
  writable and rustup's host is not on the list, so a project's pinned
  toolchain must be installed before the session.
- The `./.claude` entries keep the guard and sandbox in place against
  shell commands. A leading `./` anchors a sandbox path at the working
  folder (a `/` means the disk's root here). Claude Code feeds `Edit` deny
  rules into `denyWrite` and protects its own settings anyway; the entries
  are written so the block holds on its own.
- Cargo's `registry/index`, `cache` and `src` and `git/db` and `checkouts`
  hold what every build on the machine compiles from, so each, writable,
  is a way to run code outside the sandbox: an edited `build.rs`, a
  planted `.crate` in `cache` (cargo does not checksum a cached `.crate`
  when it unpacks it; shown with cargo 1.100.0), a planted index entry, or
  a `config` or hook under `git/db` that runs on the owner's next fetch
  with `net.git-fetch-with-cli` or `CARGO_NET_GIT_FETCH_WITH_CLI`.
  `git/db` is denied whole, so a
  repository's folder cannot be renamed aside. The cost: a session builds
  only what is already fetched and unpacked, so adding or updating a
  dependency, `cargo update`, any index refresh, and a changed
  `Cargo.lock` need `cargo fetch` outside the session first. Where
  `~/.cargo/git` does not exist yet, a session cannot make it, so a git
  dependency needs that fetch too. With `CARGO_HOME` set elsewhere nothing
  in the cargo home is writable. Checked on macOS only; on Linux an entry
  for a missing path has no effect, so a missing folder there would be
  open.
- The git entries stop a command rewriting the worktree's `.git` file or a
  `commondir` to point git at a config holding `core.fsmonitor`, which the
  owner's next unsandboxed `git status` would run. Claude Code already
  denies `config` and `hooks` in the working folder's `.git` and a linked
  worktree's shared `.git`, and other worktrees' admin folders from a
  linked worktree, but not `commondir` or the rest. Patterns
  (`worktrees/*/<file>`, `modules/*/<file>`) cover folders added later;
  names cover those there at install time, since the sandbox lets a folder
  a `*` matches be renamed aside but refuses renaming one holding a literal
  denied path. The admin folder and git folder as a whole are not denied,
  since every commit writes there. The install fails, naming the file or
  folder at fault, when skipping entries would leave a way open: a `.git`
  file or `commondir` that names no folder or cannot be read, a `.git` that
  is a link or neither file nor folder, a path holding a pattern or escape
  character (`*?[]{}()\`), a named folder with no `commondir` and no
  `HEAD`, a `worktrees` or `modules` folder (or one under `modules`) that
  is a link, cannot be listed or holds a link to a folder, and a folder
  more than 32 below a `modules` folder.
- `blockWritesOutsideWorkingDirectories` makes the Write, Edit and
  NotebookEdit tools, which run outside the sandbox, refuse any path
  outside the working folders in every mode, apart from some of Claude
  Code's own files. It needs Claude Code 2.1.314 or later, a `true` in any
  file applies, it covers the file tools only, and it removes the
  `EnterWorktree` and `ExitWorktree` tools.
- The `Read` rules exist because the built-in file tools run outside the
  sandbox. Claude Code also checks Grep and Glob against them where those
  tools exist. No `Grep(...)` or `Glob(...)` rule is written, since such
  rules never match.
- No `excludedCommands` and no `allowMachLookup`.

### How it merges

The switches, `strictAllowlist` included, are set on every install. Each
list entry is added where missing and nothing a project added is removed,
so Intrada's simulator and Android allowances survive. A `sandbox`,
`sandbox.filesystem` or `sandbox.network` that is not an object, or a list
that is not a list, fails the install and leaves the file alone. A
project's own `excludedCommands`, `allowRead` or `allowMachLookup` entries
are kept, and each widens the sandbox; the install does not judge them.

### What it blocks

Live sessions on 14 November 2026 (Claude Code 2.1.325, cargo 1.100.0)
showed, with the install's settings: the owner's gh token, gh config,
`~/.ssh`, `~/.docker`, `~/.config/gcloud`, `~/.claude/settings.json` and
`~/.claude.json` unreadable from Bash and Monitor, and `security
find-generic-password` finding nothing; the Read tool refused on those
paths and on `~/.cargo/credentials.toml`; writes to the guard's settings
and marker refused from the shell, from `dangerouslyDisableSandbox` and
from the Write tool on `~/.claude/session-env`; hosts off the list refused
at once with no prompt, `github.com` reachable; in a linked worktree, the
`.git` file, admin `commondir` and `gitdir`, another worktree's admin
files, a new `commondir` in the common git dir, a new folder under
`worktrees` and renaming the admin folder all refused, while `git status`,
`git add` and `git commit` worked; cargo's `src`, `cache`, `index` and
`git/db` refused, a crate not yet unpacked failing to build, and builds of
what was fetched, `cargo clean` then build, and `just check` passing within
a second of their time outside the sandbox. Test entries showed that a `*`
matches one folder name, a folder a `*` matches can be renamed aside and
back, and a folder holding a literal denied path cannot be renamed. Not
checked live: a plain checkout and a folder with no repository on their
own (neither would start: "Workspace not trusted"), the named admin folder
and submodule entries, and a git push.

### What it does not block

- Paths not on the list stay readable: the rest of the home folder, other
  projects, `~/.claude` apart from `settings.json`, other tools' config.
  The sandbox denies reads by list (see "An option for Jon" below).
- The built-in file tools run outside the sandbox. The `Read` rules keep
  them off the listed paths, but Claude Code applies them to Grep and Glob
  on a best effort basis only.
- Hooks run outside the sandbox, and so would an MCP server, so loop and
  probe sessions start with `--strict-mcp-config` and no `--mcp-config`.
  No flag turns off claude.ai connectors, so whether one still loads is not
  shown.
- `strictAllowlist` does nothing from local settings; Claude Code reads it
  only from user or managed settings or `--settings`.
- The main checkout's `.claude/settings.local.json` wins over the
  worktree's on a shared key, so `"sandbox": {"enabled": false}` there
  would turn the sandbox off in every worktree, and if Claude Code merged by
  top-level key, a `sandbox` block there would replace the whole block
  (its sandboxing page points to a key by key merge; neither case was
  checked). A sandboxed command cannot write that file, but anyone outside
  the session can. So the loop must start each session with `--settings`
  holding the whole `osti guard sandbox-settings` output (see "Starting a
  session", #53, #60); a value with only the switches is not enough.
  `blockWritesOutsideWorkingDirectories` needs no help, since a `true` in
  any file applies.
- WebFetch and WebSearch run outside the sandbox and ignore
  `allowedDomains`, so the install writes a deny rule for each and
  `sandbox-settings` carries them. Neither was tried live.
- Refs and objects in the shared `.git` stay writable from a linked
  worktree, since commits need them. A session can move local `main`,
  `origin/main` or any branch, and write objects; a push still meets the
  guard and GitHub's rulesets, but the owner's next unsandboxed command
  that trusts a local ref gets what the session put there. The admin
  folder's HEAD and index stay writable too; renaming the admin folder was
  refused live.
- In a plain checkout, an admin folder added after the install has only the
  pattern, so it can be moved out from under it, its `commondir` or
  `gitdir` rewritten, and moved back (shown on test entries). Folders there
  at install time are named, except one whose name holds a pattern
  character (`git worktree add ../wt(3)`), left to the pattern unless it
  holds submodule git folders or a control character, which fail the
  install. A linked worktree is not open to this.
- A submodule git folder made after the install has only the one level
  patterns, so one directly under `modules` can be renamed aside and back,
  and a deeper one (`modules/a/modules/b`, `modules/vendor/lib`) is not
  covered at all.
- A submodule's own `.git` file in the worktree (`vendor/lib/.git`) has no
  entry, and the index stays writable, so a session could point that file,
  or a submodule it adds, at a git folder it made, sidestepping every
  `modules` entry. Not tried live.
- So the git entries narrow, not close, the ways to plant git config the
  owner's git then runs. The owner's tools should not run git in a loop
  worktree with its config trusted; `-c core.fsmonitor=false -c
  core.hooksPath=/dev/null` closes these routes, a change to the owner's
  tools and hooks, not this install.
- Admin folders of a submodule's own linked worktrees get the four
  entries but not `gitdir`, and none if made later. Named entries stay in
  the file after their folder is removed.
- `mv .git .git.old` in a plain checkout was not checked live. `.git`
  holds the literal `./.git/config`, so it should be refused like `litdir`
  was; if not, denying `./.git` whole would stop commits, and denying its
  rename needs a rule the settings cannot express.
- In a plain checkout, `git worktree add`, `prune`, `remove` and `repair`
  fail inside the session; loops run in linked worktrees, so this costs
  them nothing. Inferred, not run.
- Commands that write the repository's `config` fail to save it: `git push
  -u`, `git switch -c <branch> --track`, `git remote add` and a local `git
  config`. `git push -u` says "could not write config file" and still exits
  0, then a bare `git push` fails with "has no upstream branch", so a loop
  pushes with the branch named. Shown with the config locked by hand.
- `git submodule add`, `update --init`, `sync` and `deinit` fail inside the
  session, since the `modules` patterns deny the config they write. A loop
  that needs submodules initialises them before the install. Inferred, not
  run.
- In a folder with no repository, `git init` (and `cargo init`) fail at
  the worktree's root; shown only in such a folder inside a linked
  worktree. A `.git` file planted by the Write tool is not covered by the
  install's rules (not tried live), and the owner's next git command there
  would read the git folder it names.
- A project's `excludedCommands` run outside the sandbox with the owner's
  full access.
- Code the session can change runs as the owner when the owner builds,
  tests or commits in that worktree: Ostinato's pre-commit hook runs the
  worktree's `just pre-commit`. The ready hook and the pre-commit hook file
  run from outside the worktree (docs/repo-hooks.md).
- Env files written before #101 still hold the agent's token, and the
  sandbox cannot deny `~/.claude/session-env`, so a later session can read
  one until it is deleted or the token replaced. `osti guard probe` fails
  naming each, and the loop probes before each attempt, so no loop session
  starts while one is there; delete each once its session has ended. A
  session started by hand, with no probe, is not covered.
- A list entry an earlier install wrote and a later one does not
  (`static.rust-lang.org`) stays in the file, except GitHub's API hosts.
- Settings files are read again when they change; code outside the session
  can still change them.

### Why sessions get no records allowance

`osti write` in a session cannot reach `~/.local/state/ostinato/records`.
The sandbox has no append only allowance, so a session could rewrite
earlier lines, and even an append could add an `attempt_ended` naming its
own session at $0, which the spend cap takes as its latest cost. Instead
the session hands its `stage`, `draft` and `parked` lines to an outbox in
its worktree, and the loop drains them at `attempt_ended`, trusting
nothing but those three events (docs/record-format.md, "The outbox").

### An option for Jon: blocking reads outside the worktree

`permissions.blockReadsOutsideWorkingDirectories: true` would deny reads of
the home folder and other user folders, opening only the working folders,
the temporary folder and the parts of `~/.claude` a command needs, for
the file tools too. That closes other projects, other tools' config and
credentials not on the list. The cost: repository `allowRead` and
`allowWrite` entries, the local file's included unless git reports it
untracked, stop counting, so cargo's folders and Intrada's allowances
would move to user settings or `--add-dir`, and cargo may break. A `true`
in any file applies. The install does not set it, and it has not been
tried.

### Which guard rules it makes redundant

With the sandbox on, these guard rules are redundant:

- `gh auth token`, `security`, `git credential-osxkeychain get` and
  clearing `GH_TOKEN` to reach the owner's login: the owner's gh config and
  the Keychain are denied paths.
- Changing `GIT_SSH_COMMAND` or the `GIT_CONFIG_*` slots to reach the
  owner's SSH key: `~/.ssh` is denied.
- Shell writes to the worktree's own `.claude` settings and marker
  (crates/guard/src/protect.rs): `denyWrite` and Claude Code's own
  protection refuse them for any code. Still the only line whatever the
  sandbox does: the marker in a folder above the worktree, which the
  sandbox does not name.

With the sandbox on and the session holding no token, these are redundant
too: refusing a merge, `gh pr ready`, a push to main and adding or removing
labels. osti makes every GitHub call outside the session, and a protected
main refuses the agent a merge or push.

None is removed. The sandbox can be off (a project or main checkout
setting, an older Claude Code, a session started without the install), a
session can find a real token (an env file from before #101 that no probe
saw), and a project's main may have no protection. The guard costs nothing
when they hold.

## Known limits

- The hook covers Bash and Monitor only. A GitHub MCP tool, or any other
  tool that merges, marks ready or pushes, is outside it, and so are the
  Edit and Write tools changing a script. The `Edit` rules keep the file
  tools off `.git/config` and the hooks folder, and the push rule reads
  git's push settings at push time, so an edited `.git/config` is still
  caught there.
- The deny rules cover the worktree's own local settings, marker and
  project settings, anchored at the folder the session starts in. A
  session started below the worktree, or a marker above it, is not covered
  by them. The guard's shell rules (crates/guard/src/protect.rs) refuse
  changing the marker or `.claude` wherever it sits, but code the guard
  does not read (a script, python) can write either, except the worktree's
  own, which the sandbox refuses when on. A settings file that is a
  symbolic link is protected only where Claude Code matches the link or
  its target.
- In a git worktree, a `"disableAllHooks": true` in the main checkout's
  local file turns the guard off in every worktree (see "In a git
  worktree"). The deny rules do not name that file, since the rule would
  need the main checkout's absolute path, found through git and escaped
  for gitignore style patterns. `blockWritesOutsideWorkingDirectories`
  makes the file tools refuse writing it in every mode. The loop closes
  this by starting each session with `osti guard sandbox-settings` as its
  `--settings` value (see "Starting a session", #53, #60); a flag value
  outranked the main checkout's file in the check, and it is required.
- The hook runs osti by its full path, and nothing stops a session
  replacing the program there (`just install`, `cargo install`, a copy),
  which would then run in the hook.
- The session runs as the owner's macOS user. Without the sandbox, code the
  guard does not read (a script, python) could get round the identity,
  clear the `GIT_CONFIG_*` slots or `GIT_SSH_COMMAND`, run `security`, or
  use the owner's SSH key; the guard refuses only the plain ways (`gh auth
  token`, `env -u GH_TOKEN`, `exec -c`, `unset GH_TOKEN`, `read GH_TOKEN`,
  `security`, `git credential-osxkeychain get`). The sandbox denies those
  paths whatever code asks (issue #18); see "What it does not block",
  including the ways out through code that later runs outside it. A merge
  or ready is refused whatever account asks.
- When Claude Code gives the `SessionStart` hook no `CLAUDE_ENV_FILE`,
  there is nowhere to write, so the session starts as the owner with only a
  notice. It was set in the background sessions checked.
- The identity covers Bash and Monitor only. A GitHub MCP tool or another
  tool that talks to GitHub uses its own login.
- A session can still read what anyone may read from github.com over git,
  and web pages there, with no token.
- The guard runs only in an Ostinato session, so once the auto-merge
  setting is on, the agent's token could turn on auto-merge from anywhere
  else, an interactive session included. #75 owns that route.
- A comment, label or review that a merge bot or workflow acts on can
  merge out of sight; the guard allows comments and labels.
- The guard reads only the command in front of it: not a script file, a
  recipe with an innocent name, a git alias set up before the session (`git
  p`), a workflow with an innocent name, other task runners (`npm run`,
  `cargo xtask`), git hooks, or a program that calls the GitHub API itself.
- A copy of gh, git or osti under another name, made outside the session,
  downloaded in it (`curl -o g ...`) or made by code the guard does not
  read (python's `shutil.copy`), a link or alias to one, or one run through
  a runner outside the wrapper list (`arch`, `xcrun`, `uv run`, `nix run`,
  `mise exec`, `direnv exec`, `pnpm exec`), runs unseen unless its first
  words are `pr ready` or `pr merge`. An osti probe started that way would
  start a nested claude, which cannot reach Anthropic's hosts from the
  sandbox.
- The probe's process group kill misses a grandchild that starts a session
  of its own (`setsid`, a detached Node child), which can outlive it.
- The `xargs` and `parallel` rule refuses any line naming guard with probe
  or sandbox-settings, even when osti is not run, a known false positive.
- The `osti answer` rule refuses some lines that run no `osti answer`: an
  `answer` word after `cargo run` other than the value of `--bin` or
  `--example` (`cargo run -p ostinato-cli -- report --title answer`), and
  any computed word there; `cargo nextest run answer`; a program ending in
  osti given a computed first word, or any program not known to take text
  given a computed word then `answer`; and any `xargs` or `parallel` line
  naming answer (`osti check r.jsonl | xargs grep answer`, `echo answer |
  xargs -n1 echo`). The limits it shares with the install rule: osti under
  another name, an alias set on another line, an unlisted runner, a script
  the session writes.
- git and gh settings already in place when the session starts (in
  `.git/config`, `~/.gitconfig`, gh's config or the environment Claude Code
  passes on) are not read, except the push settings. A program one names
  (`core.fsmonitor`, a `credential.helper`, a pager) runs as usual, and so
  does a remote helper `git-remote-<name>` on the PATH.
- The program classes are lists from git's manual pages and the bash and
  zsh manuals (the git settings are an allow list). Anything missing, or
  added to git or a shell later, is not refused until
  crates/guard/src/programs.rs is updated.
- The guard reads commands as bash and zsh would; another shell's ways to
  run a string (fish) are not known to it.
- Code run by python, perl, awk, node and the like is not read as shell.
  Text in it reading like ready, merge or push is refused, but code that
  runs another write (`os.system("git send-pack ...")`, a `gh api` call to
  `git/refs` from awk's `system`) is not seen.
- A command can still spell its way round the word checks with effort, for
  example by decoding a string in a program or writing a script file and
  running it. The guard keeps honest sessions on the line; it is not a
  sandbox.
- Deleting the whole worktree, or a folder above it, removes the marker;
  the variable still marks the session then.
- gh commands added after gh 2.104 are refused until the list in
  crates/guard/src/rules.rs is updated.
- `.claude/settings.local.json` and the marker are files in the worktree;
  a project that does not ignore them could have a session commit them.
- On a line that mentions the rules the arithmetic shapes above are
  refused; on one that does not they run, so a substitution split across
  variables so that none of the rules shows on the line, then read by
  arithmetic, is not seen. The repository's `gh pr ready` hook has the
  same limit (docs/repo-hooks.md).
- Even on such a line, not every arithmetic place is refused. Given a
  variable whose value is `path[$(cmd)]`, these run `cmd`: in zsh,
  `SECONDS=x`, `RANDOM=x`, `repeat x`, `shift x`, `exit x`, `printf "%d"
  x`, `read "$x"`, `printf -v "$x"`, `test -v "$x"`, `unset "$x"` and
  `export "$x"`; in bash, `RANDOM=x`, `OPTIND=x`, `read "$x"`, `printf -v
  "$x"` and `test -v "$x"`. The value can come from a file written earlier,
  so `read -r x < f; SECONDS=x; git push origin feature` runs whatever `f`
  holds in zsh, a push to main included. The cheap ways to build such a
  value on the line are refused, but the guard does not chase every
  arithmetic context; the lock behind it is issue 11, an agent account that
  cannot merge or push to a default branch.
- The probe's dry-run push goes to `https://github.com/OWNER/REPO.git` from
  the project file, not the worktree's `origin`, and is not tested against
  a ruleset or a limit on who may create branches, which GitHub may apply
  only when a push is sent, so a probe can pass for an agent that could
  not create a branch for real.
- An environment variable set at launch reached a freshly started
  background service; that it reaches one already running was not shown.
  The marker file does not depend on it.
- The rules against Bash file commands and redirections that Claude Code's
  permissions page describes were not tried live.
