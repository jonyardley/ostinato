# The repository's ready hook

This repository runs a hook before every Bash and Monitor command a Claude
Code session makes here. Its job is to stop a session marking a pull request
ready before its review is done, and to stop it hiding a `gh pr ready` or a
merge where the hook cannot read it. It is set in .claude/settings.json and
runs `ostinato-repo-tools ready-hook` (crates/repo-tools), from the copy
`just install-hooks` puts outside every checkout.

This is not `osti guard`, the hook that unattended loops run; that one is
documented in docs/guards.md.

CLAUDE.md keeps what a session needs to act. This page holds the detail.

## What it refuses

- `gh pr ready` while the pull request's "## Look at" or "## Review" section
  is empty or a placeholder ("pending", "not run yet" and the like count as
  placeholders). CI's PR description job, .github/workflows/pr-body.yml,
  checks the same on every event once the pull request leaves draft.
- In a command that mentions gh and ready or merge, anything that hides
  what runs:
  - `$(...)`, backticks and subshells;
  - every place bash reads arithmetic: `((`, `[[`, `$[`, array subscripts,
    `${v:x}`, `${!y}`, and `declare` and its kin. Single-quoted arguments
    of echo, grep, egrep, fgrep, osti and jq, the single-quoted value
    of gh's `--jq`, `-q`, `--template` or `-t` under gh api, cache, issue,
    label, pr, project, release, repo, run, search or workflow, and quoted
    heredocs fed to cat, jq, grep or one of those gh commands are not read
    as arithmetic; everything else still is;
  - text holding `$(`;
  - `bash -c`, `eval`, `let`, `xargs` and other wrappers;
  - variables where gh's subcommand goes.
- A wrapper with a computed argument, or a pattern word, in a command that
  mentions only ready or merge. A pattern word such as `rea?y` counts as a
  mention, except as the next section says.

It reads Monitor commands as it reads Bash ones. Pass long text by file
(`git commit -F`, `--body-file`) instead.

## What does not count as a mention

Two harmless shapes do not count as mentioning ready or merge, so the
strict checks above do not run on them:

- Ready or merge only in a value gh reads as data: the value of `--json`,
  `--jq`, `-q`, `--template` or `-t` under gh api, cache, issue, label, pr,
  project, release, repo, run, search or workflow, such as
  `gh pr list --json number,mergeable --jq .number`. This holds only when
  all of these are true:
  - the line expands nothing (no `$` or backtick) and holds no `((` or
    `[[`;
  - every command in it is gh under one of those commands, or one of cat,
    echo, jq, grep, egrep, fgrep, head, tail, wc, uniq, cut, tr, column,
    ls, pwd and true, named without a path;
  - gh's second word is a plain subcommand that is not ready or merge, or
    the command is `gh api`, and no `--` comes before the value;
  - the value is not `--json` under `gh workflow run`, where `--json`
    takes no value;
  - the hook finds nothing hidden, such as a subshell or a function, and
    ready or merge stands nowhere else in the text, assignments and heredoc
    bodies included.
- A pattern word that is only an argument of a plain command, such as the
  `*foo*` in `ls *foo*; find "$d" -name x`, in a line that never mentions gh
  and names no command by a variable. A pattern given to gh, git, a
  wrapper, a declaring builtin, `function`, `for` or `case` still counts.

## Where it runs from

- `just install-hooks` (scripts/install-hooks.sh) builds the tool with
  `cargo install --locked` in a fresh folder under
  `~/.local/share/ostinato`, never the checkout's target/ or TMPDIR,
  which a sandboxed session can write. It then puts the tool in
  `~/.local/share/ostinato/bin`,
  copies the pre-commit hook to `~/.local/share/ostinato/hooks` and points
  git's `core.hooksPath` there. Nothing goes live until the build
  succeeds, and the hooks path is set last. The hook runs that copy and
  builds nothing, so a call costs no build, the first one included.
- Run it in a terminal from the main checkout on main, once per clone,
  and again when the hook's version goes up. Git's `core.hooksPath` is
  set per clone, so another clone of Ostinato needs its own run. What it
  installs is trusted from then on, so it refuses unless it runs in the
  main checkout, not a linked worktree, on main, matching origin/main
  after a fetch, with a clean tree, and says which of those failed.
- A loop session, sandboxed with the loop's install, cannot change what
  either hook runs. The sandbox
  lets a command write only to its worktree, the temporary folder and
  cargo's advisory folder, and `blockWritesOutsideWorkingDirectories`
  keeps the file tools in the worktree too, so `~/.local/share/ostinato`
  is out of reach. Git's hooks path lives in the shared git config, which
  the loop's install already denies. From the worktree the hook reads only
  .claude/settings.json, which the install's `denyWrite` and Claude Code
  already protect, so no worktree path is added to `denyWrite`.
- The settings name the hook version they expect (`ready-hook --version
  N`). An installed copy older than that refuses every command until
  `just install-hooks` runs again; settings expecting the installed
  version or an older one pass. A test checks the settings never expect
  more than `HOOK_VERSION` in crates/repo-tools/src/ready.rs.
- A version bump takes two pull requests. Raising both numbers in one
  would lock that pull request's own worktree out, since its settings
  would expect a version no installed copy has yet.
  1. Raise `HOOK_VERSION` with the rule change and leave the settings'
     number alone. Merge it and run `just install-hooks` on main.
  2. In a later pull request, raise the settings' number to match, so
     any older install refuses until it is reinstalled.

## How it fails

- The hook fails closed: no home folder, no installed tool, an installed
  tool older than the settings expect, a crash and any exit but 0 or 2 all
  refuse, through the settings command's own check, `|| exit 2` and
  `onFailure: "block"`. A missing install says to run `just install-hooks`.
- `onFailure` needs Claude Code 2.1.295 or later; before that, a hook that
  times out (after 600 seconds) lets the command through. CI's PR
  description job is the backstop.

## Known limits

- A change to the hook's rules takes effect only once `just install-hooks`
  runs again. Only a raised version makes the old copy refuse; a change
  without one runs the older rules until the next install.
- A change to scripts/hooks/pre-commit reaches the installed copy only
  when `just install-hooks` runs again. No version guards it, so the old
  copy keeps running without a word until then.
- The pre-commit hook file sits outside the worktree, but what it runs,
  `just pre-commit`, is the worktree's justfile, tests and build scripts.
  The owner's commit in a session's worktree runs the session's code, as
  any build or test of that branch would.
- A session without the sandbox can still write anywhere the owner can,
  `~/.local/share/ostinato` included. CI's PR description job is the
  backstop; the real lock is issue #11, a GitHub identity for agents that
  cannot merge.
- The hook cannot see inside a gh alias set up earlier, a gh extension, a
  just recipe or a script file; it reads only the command in front of it.
- A pattern that builds a command name passes once it is only an argument
  of a plain command: `ls rea?y | xargs $TOOL pr` is let through. This was
  accepted with the pattern exemption above, since a pattern free
  equivalent, `printf %s%s rea dy | xargs $TOOL pr`, already passed.
- A gh data value written to a file and run by a later command, and string
  building such as `printf 'gh pr rea%sy 5' d | sed e`, are not caught.
