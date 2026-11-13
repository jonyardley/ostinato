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
  environment on; it does not show that one already running does. The
  marker file below is the signal to rely on, and either one is enough
  to guard a session.
- The owner's own hooks in ~/.claude still run as well; the guard adds to
  them and does not replace them.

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

In order:

1. The event is checked. It must be JSON with `hook_event_name` set to
   `PreToolUse` and a `tool_name`; a Bash event needs a text
   `tool_input.command`. Anything else is refused, in any session. Other
   fields are ignored, so a field Claude Code adds later refuses nothing.
2. The session is worked out. It is an Ostinato session when
   `OSTINATO_RUN` is set to anything but empty, or when the marker file
   `.claude/ostinato-session` sits in the folder osti runs in, the event's
   `cwd`, the folder `CLAUDE_PROJECT_DIR` names, or any folder above one of
   those. The loop writes the marker (and sets the variable, which its
   `osti write` calls use anyway). A folder that cannot be checked refuses.
3. Outside an Ostinato session, every well formed event is allowed.
4. In one, other tools are allowed, and a Bash command is read by a small
   shell reader (a port of the one in `scripts/hooks/guard_ready.py`) and
   checked against the rules below. A command the reader cannot follow,
   such as one with an unclosed quote, is refused.

## What an Ostinato session may not run

- `gh pr ready`, in any spelling: with `-R` or `--repo` anywhere, a full
  path to gh, quotes inside the words, after `;`, `&&` or `|`, inside `if`
  or braces. `--undo` too: the draft state is the owner's.
- `gh pr merge`, with any flags, `--auto` included.
- `gh api` calls that merge or mark ready: a write to
  `pulls/<n>/merge` or `repos/<o>/<r>/merges`; a write to `pulls/<n>`
  that sets `draft` or sends a body from `--input`; and GraphQL that runs
  `mergePullRequest`, `mergeBranch`, `markPullRequestReadyForReview`,
  `enablePullRequestAutoMerge` or `enqueuePullRequest`. GraphQL whose query
  comes from a file, standard input or a variable is refused, since it
  cannot be read.
- `git push` to a default branch. The default branches are `main`,
  `master` and whatever each remote's `refs/remotes/<remote>/HEAD` names.
  Refspecs are read the way git reads them (`HEAD:main`, `+main`,
  `refs/heads/main`, `:main`, `--delete main`), and a bare `git push`, or
  one naming only the remote or `HEAD`, is checked against the branch
  checked out where the push runs (after `cd` or `-C`) and its `@{push}`.
  Refused outright: `--all`, `--branches`, `--mirror`, `--prune`, the
  `:` refspec and patterns, an option the guard does not know, any word
  built from a variable, `--git-dir`, `--work-tree`, `--namespace` or a
  `GIT_` assignment, a detached HEAD, and a push whose folder or repository
  cannot be read. A bare push, or a push of `HEAD`, after an earlier
  command on the same line that can change the checked out branch (`git
  checkout`, `switch`, `branch`, `rebase`, `worktree`, `symbolic-ref`,
  `bisect`, `gh pr checkout`) is refused too, since the branch is read
  before the line runs. As in git, the first word after the options names
  the remote even when `--repo` is given.
- A `just` recipe or `make` target whose name holds `ready` or `merge`,
  such as Intrada's `just pr-ready`, which can do either out of sight.
- A command name, a gh subcommand or a git subcommand built from a
  variable, a substitution or a pattern.

When a command mentions gh with ready or merge, or git with push (quotes
and backslashes ignored, so `g"h"` and `pu\sh` count), anything that could
hide what runs is refused rather than guessed at: `$(...)`, backticks,
subshells, process substitution, a heredoc that runs a substitution,
wrappers such as `bash -c`, `eval`, `xargs`, `env`, `sudo`, `timeout` and
`python`, gh or git given as an argument to another command, shell
functions, gh or git aliases set in the command, a gh flag other than
`-R` or `--repo` before gh's subcommand, and a git option the guard does
not know before git's subcommand. A heredoc whose end word is built from a
variable cannot be read, so it is refused in any command.

Two refusals an honest session will meet, and how to get past them:

- `git commit -m "$(cat <<'EOF' ... EOF)"` and `gh pr create --body
  "$(...)"` are refused when the text mentions push, ready or merge,
  because of the substitution. Pass the text by file: `git commit -F`,
  `gh pr create --body-file`.
- A `case` statement is refused as unreadable: the reader does not follow
  its `pattern)` lines.

Look alikes that run: `gh pr create --draft`, `gh pr view --json
mergeable`, `gh pr comment` with "ready" in the text, a GET of
`pulls/<n>/merge`, `git push origin feature/main-menu`, `git commit -m`
with "git push origin main" in the message, `grep` for the same words, and
heredoc bodies that only hold them as text. crates/guard/src/rules.rs has
the full lists as tests.

## Installing it

    osti guard install --worktree PATH

writes the hook into `PATH/.claude/settings.local.json`, keeping every
other setting and hook in the file. The hook runs osti by its full path, as
`'<path to osti>' guard || exit 2`, so it does not depend on the session's
PATH, and a missing osti (which the shell reports as exit 127) still
refuses. Running it again replaces the old guard hook rather than adding a
second. A settings file that is not valid JSON, or not of the expected
shape, is left alone and the install fails.

## Known limits

- The guard reads only the command in front of it. It cannot see inside a
  script file, a recipe with an innocent name, a gh alias or extension or
  a git alias set up earlier, or a program that calls the GitHub API
  itself.
- A command can still spell its way round the word checks with enough
  effort, for example by decoding a string and piping it to a shell, when
  the words gh, git, ready, merge and push never appear. The guard keeps
  honest sessions on the line; it is not a sandbox.
- `.claude/settings.local.json` and the marker are files in the worktree.
  Ostinato's own .gitignore ignores the settings file; a project that does
  not should ignore both, so a session cannot commit them.
- An environment variable set at launch reached a freshly started
  background service in the check above; that it reaches one already
  running was not shown. The marker file does not depend on it.
