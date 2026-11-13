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
the guard refuses Bash commands that would remove or change it (see
below), and a tool other than Bash could still change it.

Still open, and not proved in this check: that `CLAUDE_PROJECT_DIR`
reaches a background session's hooks, and that the event's `cwd` follows
a `cd` the session ran earlier. The guard uses both when they are there
and does not depend on either.

### Limits of the check

- The scratch folders were plain folders, not git worktrees. A worktree is
  a folder too, so nothing here should differ, but it was not run in one.
- The brief asked for one session; two were run, one per candidate, so
  each candidate has its own evidence. Candidate B's hook also refused the
  command (exit 2) as well as writing its file, to show a refusal holds in
  the background.

## How the guard works

`osti guard` runs as a Claude Code `PreToolUse` hook on Bash. It reads the
event on standard input and exits 0 to let the command run, or 2 to refuse
it with the reason on standard error. Claude Code refuses only on exit 2,
so every error and every panic exits 2 too.

What it guards against: an honest but over eager session, and cheap
deliberate tricks that need no setup. It is a backstop, not a sandbox. The
owner's own guard stays on, and protection on GitHub's side is a separate
question. Where a precise rule would be hard, it refuses the risky shape
outright when an honest session would rarely meet it.

In order:

1. The event is checked. It must be JSON with `hook_event_name` set to
   `PreToolUse` and a `tool_name`; a Bash event needs a text
   `tool_input.command`. Anything else is refused, in any session. Other
   fields are ignored, so a field Claude Code adds later refuses nothing.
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
   in the worktree. Lines the guard does not know are ignored; a marker it
   cannot read refuses every command.
4. Outside an Ostinato session, every well formed event is allowed, and
   the command is not read at all.
5. In one, other tools are allowed, and a Bash command is read by a small
   shell reader (it began as a port of the one in
   `scripts/hooks/guard_ready.py`, and now also follows `case` and limits
   depth, which that one does not) and checked against the rules below. A command the reader cannot follow,
   such as one with an unclosed quote, is refused, and so is one longer
   than 1 MiB or with substitutions, subshells or backticks nested more
   than 200 deep.

## What an Ostinato session may not run

Marking ready, merging and pushing to a default branch:

- `gh pr ready`, in any spelling: with `-R` or `--repo` anywhere, a full
  path to gh, quotes inside the words, after `;`, `&&` or `|`, inside `if`,
  braces or a `case` arm. `--undo` too: the draft state is the owner's.
- `gh pr merge`, with any flags, `--auto` included.
- `gh api` writes, except to a short allow list. Reads (GET, the default
  with no fields) go anywhere. A write (any method but GET, or fields or
  `--input` with no method) may go only to an issue (create or edit), an
  issue's comments, labels or reactions, a pull request's review comments
  and replies, or a pull request itself when it sets only `title` or
  `body` with `-f` or `-F`. Everything else is refused: merging
  (`pulls/<n>/merge`, `merges`, `merge-upstream`), refs (`git/refs`),
  file contents (`contents/...`), branch protection, a pull request's
  draft state or state, and any write sent from `--input`. The endpoint
  is read as GitHub reads it before it is matched: host dropped, percent
  escapes decoded, lower case, query cut off, and empty, `.` and `..`
  segments resolved, so `pulls/1//merge`, `pulls/1/./merge` and
  `%6Derge` count. An endpoint, method or loose word built from a
  variable or a substitution is refused; a field's value may be.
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
  `difftool`, `mergetool` and `config`. git's own options before the
  subcommand (`-c core.sshCommand=...`) and variables set for a command
  (`GIT_EDITOR=...`) are always read, since git runs them. So `git rebase
  -x 'gh pr merge 1'` and `awk 'BEGIN{system("gh pr merge 1")}'` are
  refused, and `git commit -m "... gh pr merge ..."` runs.
- What a wrapper runs, read as a command of its own even when the line
  never mentions the rules: the first gh, git or wrapper among a
  wrapper's arguments (`timeout 60 gh api ...`, `command git send-pack`,
  `sudo -u me bash -c ...`), every argument of a shell (`bash -c`, `sh
  -c`, `eval`, `ssh`, `trap`, `alias` and the like) read as shell, and the
  body of `function f { ...; }`. A shell string the reader cannot follow,
  or one built from a variable (`bash -c "$X"`), is refused; nesting is
  followed eight deep. The same goes for what git runs: a variable set
  for a command, or a `git -c` value, that names gh or git
  (`GIT_SSH_COMMAND='git ...'`), and for `rebase`, `bisect`, `submodule`
  and the other git subcommands that run their arguments, the first gh,
  git or wrapper after the subcommand and every word naming gh or git.
  Code for python, perl, awk, node and the like is not read as shell; the
  argument rule above catches only text reading like ready, merge or
  push in it (see Known limits).
- A shell reading its commands from standard input (no script and no
  `-c`, or `-s`, `-`, `/dev/stdin`), as in `echo '...' | sh` or `bash
  <<'EOF'`, and `source /dev/stdin`; and `xargs` or `parallel` running gh
  or git, whose words then come from standard input.
- Any command whose first words are `pr ready` or `pr merge`, which reads
  like gh under another name; `ln`, `cp`, `mv`, `install`, `rsync` or
  `ditto` naming gh or git; and a substitution that looks up where gh or
  git lives (`$(which gh)`, `$(command -v git)`).
- `export`, `declare`, `typeset`, `local` or `readonly` of a `GIT_`
  variable that steers git, and such a variable set on its own. Those that
  only change how git talks, logs or edits are fine: `GIT_SSH_COMMAND`,
  `GIT_SSH`, `GIT_TERMINAL_PROMPT`, `GIT_ASKPASS`, `GIT_TRACE*`,
  `GIT_CURL_VERBOSE`, the editor and pager, and the author and committer
  names, emails and dates.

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
  `export`, `unset` and the like or as an assignment. This changes nothing
  the hook sees (its environment comes from Claude Code), but no honest
  session does it.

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

Look alikes that run: `gh pr create --draft`, `gh pr view --json
mergeable`, `gh pr comment` with "ready" or "gh pr merge" in the text, a
GET of `pulls/<n>/merge` (with `--jq` before or after the path), an issue
comment through `gh api`, `git push origin feature/main-menu`,
`GIT_SSH_COMMAND='ssh -i key' git push origin feature`, `git commit -m`
with "git push origin main" in the message, `grep` for the same words, a
`case` statement, `git clean -fd -e .claude`, and heredoc bodies that
only hold them as text. crates/guard/src/rules.rs has the full lists as
tests.

## Installing it

    osti guard install --worktree PATH

writes the hook into `PATH/.claude/settings.local.json`, keeping every
other setting and hook in the file, in their order, and the file's
permissions. A settings file that is a symbolic link is written through to
its target, so the link stays a link. The hook runs osti by its full path,
as `'<path to osti>' guard || exit 2`, so it does not depend on the
session's PATH, and a missing osti (which the shell reports as exit 127)
still refuses. Running it again replaces the old guard hook rather than
adding a second. A settings file that is not valid JSON, or not of the
expected shape, is left alone and the install fails.

Which osti the hook names: `OSTINATO_GUARD_OSTI` when it is set; otherwise
the osti running the install, unless that one sits in a cargo build folder
(a `target` folder, as `cargo run` gives), which `cargo clean` empties and
would leave the hook refusing every command; then the first osti on the
PATH outside a build folder, as `just install` puts there. With none, the
install fails and says so. A `--force` flag would need a change to the
argument parsing, which is the foundation's.

## Known limits

- The hook covers Bash only. A GitHub MCP tool, or any other tool that
  merges, marks ready or pushes, is outside it, and so is the Edit or
  Write tool changing the marker, `.git/config` or a script. The push
  rule reads git's push settings at push time, so an edited
  `.git/config` is still caught there.
- A comment, label or review that a merge bot or workflow acts on (an
  automerge label, a bot command in a comment) can merge out of sight;
  the guard allows comments and labels.
- The guard reads only the command in front of it. It cannot see inside a
  script file, a recipe with an innocent name, a git alias set up before
  the session (`git p` for push), a workflow with an innocent name, other
  task runners (`npm run`, `cargo xtask`), git hooks, or a program that
  calls the GitHub API itself.
- A copy of gh or git under another name, made outside the session, runs
  unseen unless its first words are `pr ready` or `pr merge`.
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
  Ostinato's own .gitignore ignores the settings file but not the marker;
  a project should ignore both, so a session cannot commit them.
- An environment variable set at launch reached a freshly started
  background service in the check above; that it reaches one already
  running was not shown. The marker file does not depend on it.
