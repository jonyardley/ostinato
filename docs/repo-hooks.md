# The repository's ready hook

This repository runs a hook before every Bash and Monitor command a Claude
Code session makes here. Its job is to stop a session marking a pull request
ready before its review is done, and to stop it hiding a `gh pr ready` or a
merge where the hook cannot read it. It is set in .claude/settings.json and
runs scripts/hooks/guard-ready.sh, which runs `ostinato-repo-tools
ready-hook` from crates/repo-tools.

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
    of echo, grep, egrep, fgrep, rg, osti and jq, the single-quoted value
    of gh's `--jq`, `-q`, `--template` or `-t` under gh api, cache, issue,
    label, pr, project, release, repo, run, search or workflow, and quoted
    heredocs fed to cat, jq, grep or one of those gh commands are not read
    as arithmetic; everything else still is;
  - text holding `$(`;
  - `bash -c`, `eval`, `let`, `xargs` and other wrappers;
  - variables where gh's subcommand goes.
- A wrapper with a computed argument, or a pattern word, in a command that
  mentions only ready or merge.

It reads Monitor commands as it reads Bash ones. Pass long text by file
(`git commit -F`, `--body-file`) instead.

## How it builds

- On every Bash and Monitor call the hook builds its tool into
  target/repo-tools, with `--locked` and `--offline`, so the first call in a
  fresh clone waits for that build.
- When a later build fails, it runs the last good build, which may be older
  than the source.
- With no build at all, crates not yet downloaded included, it refuses every
  command until one succeeds. Build it by hand with `cargo fetch --locked`
  and then
  `CARGO_TARGET_DIR=target/repo-tools cargo build --locked --offline -p ostinato-repo-tools`.

## How it fails

- The hook fails closed: a missing script, tool or cargo, a crash and any
  exit but 0 or 2 all refuse, through `|| exit 2` and `onFailure: "block"`
  in the settings.
- `onFailure` needs Claude Code 2.1.295 or later; before that, a hook that
  times out (after 600 seconds) lets the command through. CI's PR
  description job is the backstop.

## Known limits

- The hook trusts the working tree and target/repo-tools. A session can edit
  the hook's source, or swap the built tool under target/repo-tools
  (gitignored) so that the next build reports it fresh and the hook lets
  everything through. CI's PR description job is the backstop; the real
  lock is issue #11, a GitHub identity for agents that cannot merge.
- The hook cannot see inside a gh alias set up earlier, a gh extension, a
  just recipe or a script file; it reads only the command in front of it.
