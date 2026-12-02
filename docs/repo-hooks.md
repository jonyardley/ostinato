# The repository's ready hook

This repository runs a hook before every Bash and Monitor command a Claude
Code session makes here. Its job is to stop a session merging a pull
request, marking one ready before its review is done, or hiding either
where the hook cannot read it. It is set in .claude/settings.json and runs
`ostinato-repo-tools ready-hook` (crates/repo-tools), from the copy `just
install-hooks` puts outside every checkout.

This is not `osti guard`, the hook that unattended loops run; that one is
documented in docs/guards.md.

CLAUDE.md keeps what a session needs to act. This page holds the detail.

## What it refuses

An interactive session runs gh as the owner, an admin whom main's branch
protection lets through, so for those sessions this hook is the only thing
that stops a merge.

- `gh pr merge`, always, in any repo, whatever its flags.
- `gh pr ready` while the pull request's "## Look at" or "## Review"
  section is empty or a placeholder ("pending", "not run yet" and the like
  count as placeholders), in any repo. CI's PR description job,
  .github/workflows/pr-body.yml, checks the same on every event once the
  pull request leaves draft. The hook reads the description with `gh pr
  view` in the command's folder, with the same pull request and `-R`. It
  refuses a ready that names no pull request number or URL, one whose
  command changes folder (`cd`, `pushd`, `popd`, `chdir`, `env -C`) or
  sets `GH_REPO`, `GH_HOST`, `GIT_DIR` or `GIT_WORK_TREE` and does not
  name the repo, and one whose description gh cannot fetch within 20
  seconds. `gh pr
  ready --undo` always passes.
- A GitHub API call, through gh, curl or anything else, that marks a pull
  request ready or merges one: the GraphQL mutations
  markPullRequestReadyForReview, mergePullRequest,
  enablePullRequestAutoMerge and enqueuePullRequest, `pulls/N/merge`, and
  `pulls/N` with `draft=`, with or without a query string. Also `gh api
  graphql` reading its query from a file or with a variable or
  substitution anywhere in the command, always, and in a command that
  mentions ready or merge, any `gh api` call with a variable or
  substitution in it.
- A pr subcommand or gh command the shell computes, such as `gh pr $x` or
  `gh pr {mer,}ge`, and gh or `gh pr` run with no command the hook can
  see, as under `xargs` or `find -exec`.
- zsh's `=gh` counts as gh, and `hash -p` in a command that mentions gh is
  refused, since it gives gh another name.
- In a command that mentions ready or merge (or opens a `$'...'` or
  `$"..."` quote; a `$` inside another quote, as in `grep '^$'`, does not
  count), anything that could name a command the hook cannot see:
  - a variable, backtick or pattern where a command's name goes, past
    any redirects and `time`'s options;
  - a variable, backtick, pattern or brace in a word with `pr` or `api`
    later in the same simple command, whatever comes before it, as in
    `arch -arm64 $g pr merge 5`;
  - a variable or backtick in what a wrapper runs, such as `bash -c`,
    `env`, `xargs`, `timeout` or `find -exec`;
  - `eval`, `$'...'` and `$"..."`;
  - setting a gh alias, or the word `alias` anywhere;
  - beside gh, `$(...)`, backticks, process substitution and a git alias
    (`alias.`).

The hook reads the command as text, not with a shell parser: quotes and
backslashes are dropped and case is ignored, so `g"h" pr mer\ge` reads as
gh. It also reads the text with every `$name`, `${...}` and brace taken
out, so pieces the shell joins, as in `mer${z}ge`, still count as a
mention of ready or merge and as an API path. It finds gh's command and
subcommand the way gh does, so a flag before
the subcommand takes the next word as its value. It reads Monitor commands
as it reads Bash ones. It refuses a mention of gh, pr and merge together
even in a message or comment, so pass long text by file (`git commit -F`,
`--body-file`) instead.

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
- A version bump usually takes two pull requests, since raising both
  numbers in one locks out any session that starts in that pull request's
  worktree: its settings expect a version no installed copy has yet.
  1. Raise `HOOK_VERSION` with the rule change and leave the settings'
     number alone. Merge it and run `just install-hooks` on main.
  2. In a later pull request, raise the settings' number to match, so
     any older install refuses until it is reinstalled.

  When the old copy lets through something it must not, raise both in
  one pull request and accept the lockout until it merges. Version 2 did
  this, because version 1 let `gh pr merge` through.

## How it fails

- The hook fails closed: no home folder, no installed tool, an installed
  tool older than the settings expect, a crash and any exit but 0 or 2 all
  refuse, through the settings command's own check, `|| exit 2` and
  `onFailure: "block"`. A missing install says to run `just install-hooks`.
- `onFailure` needs Claude Code 2.1.295 or later; before that, a hook that
  times out (after 600 seconds) lets the command through. CI's PR
  description job is the backstop for ready; nothing backs up a merge.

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
  `~/.local/share/ostinato` included, and so can replace the hook. For an
  interactive session nothing else stops a merge. Loops run gh as the
  agent account, under `osti guard` (docs/guards.md).
- The hook reads only the command in front of it. It cannot see inside a
  script file, a just recipe, a gh alias or git alias set up earlier, or a
  gh extension, nor a copy or link of gh under another name.
- String building piped into a shell, such as `base64 -d | sh` or
  `printf 'g%sh' ... | sh`, is not caught, nor other shell expansion
  beyond variables and braces, such as `${x:-mer}ge` reading its default
  or arithmetic building a word.
- `>| o $g pr merge 5` is not caught, because the hook reads the `|`
  after `>` as the start of a new command.
- `hash` with its flags run together, such as `hash -dp`, is not caught.
- Further shell puzzles of this kind go on this list as known limits;
  the hook does not grow to catch each one.
- curl, or any HTTP client, given a token saved earlier can call the API
  with nothing the hook recognises, beyond the paths and mutation names
  above.
- `gh pr create` without `--draft` is not refused; CI's PR description
  job catches an unfinished description once the pull request is ready.
