# Ostinato

Ostinato is a small Rust kit that records what unattended Claude Code loops
do. A loop and its sessions call one command, `osti`, which appends a line
per event to a run record (one file per project, on the machine, never in a
repo), posts the matching issue note, prices sessions at API prices, and
guards an unattended session against marking ready or merging. Readers such
as the Cockpit and the weekly report read the record files. GitHub only to
start; items are host neutral keys such as `intrada#2806`.

The plan: docs/plan.md is the source of truth for the plan across Ostinato,
Intrada and the Cockpit: the lane table, the ownership map and the identity
work. The build plan page is history, and
this file supersedes it. The Build order board
(https://github.com/users/jonyardley/projects/3) is the plan's live view.

## Where code goes

A lane edits only the files its issue or plan names. If it needs a change in
any other file, it says so in its pull request and stops. The map of who
owns which files is in docs/plan.md, "Who owns which files". Only cargo
writes Cargo.lock; docs/plan.md has the merge order detail.

## Never

- No `unwrap`, `expect` or `panic` outside tests. The workspace lints deny
  them; return a typed error instead.
- No `allow` or `expect` lint attributes, cfg_attr forms included, and no
  lint allowances added to get green. Fix the code. Every crate's
  Cargo.toml has `[lints]` with `workspace = true` and nothing else there.
  `just check` enforces both through `just lints` (crates/repo-tools).
- No weakened tests: never delete, skip or loosen a test to make a change
  pass.
- Never commit real transcripts, run records, client issue text or secrets.
  Test transcripts and records are written by hand and live under fixtures/.
  `just check` refuses any .jsonl outside fixtures/ and scans for secrets.
- Agents never merge, never mark a pull request ready before its review is
  done, never push to main.
- Never edit Intrada or the Cockpit from here. Work for them is filed as an
  issue in that repo and built by its own sessions.
- British English, and no em dashes or double dashes, in code, comments,
  docs and commit messages.

## Tests

- `#[test]` functions and `#[cfg(test)]` modules may unwrap, expect, panic
  and index (clippy.toml). Nothing else counts as a test to clippy, so a
  helper function in an integration test under tests/ may not.
- Helpers return a `Result`, and the tests that call them return
  `Result<(), Box<dyn Error>>` and use `?`. crates/cli/tests/entry.rs shows
  the pattern. Never allow a lint to get round this.
- `std::env::set_var` is unsafe in edition 2024, and unsafe code is
  forbidden, so a test that needs an environment variable runs the built
  osti as a child process with the variable set.

## Definition of done

- `just check` passes locally (CI runs exactly this; the justfile lists its
  checks).
- New behaviour has tests; a format change updates its fixtures in the same
  pull request.
- Only the files the lane's issue or plan names changed.
- CI is green on the last commit, and "## Look at" and "## Review" are
  filled in.

## Draft, review, ready

Review, draft, ready and lane size follow ~/.claude/CLAUDE.md, "Subagents,
review and lane size". Local to Ostinato:

- `just pre-review` runs before review starts. It is an alias of
  `just check`, which already holds every fast check and repo rule.
- Main's branch protection lets the owner's admin account through, so for
  an interactive session the command hook below is the only merge lock.
  Loops run gh as the agent account under `osti guard`.
- A pull request opens as a draft with "## Look at" saying what to check by
  hand, and "## Review" records who reviewed, what they found and what
  happened to each finding.
- The guard and hook code is a sensitive surface, so a change there always
  gets the second reviewer: crates/guard, crates/cli/src/cmd/guard.rs,
  crates/repo-tools, scripts/hooks, scripts/install-hooks.sh and the
  justfile's install-hooks recipe, .claude/settings.json (its hooks, and any
  setting there that turns them off) and CI's PR description job,
  .github/workflows/pr-body.yml.
- The hook in .claude/settings.json, on Bash and Monitor commands, refuses
  `gh pr merge` outright, in any repo. It and CI's PR description job
  refuse `gh pr ready` while "Look at" or "Review" is empty or a
  placeholder. In a command that mentions ready or merge, the hook also
  refuses anything that hides what runs: `$(...)`, backticks and a command
  named by a variable. Pass long text by file (`git commit -F`,
  `--body-file`), and never write gh, pr and merge together in a command,
  even in a message. Detail: docs/repo-hooks.md.
- Loop mode: a session started by `osti loop` stops at the draft, which
  osti opens, never marks ready, and edits only the files its plan's
  "Files" section names; its hand-over note names any of them that the
  map in docs/plan.md gives to an open issue or lane. ostinato/brief.md is its brief.

## Commands

`just check` is everything a pull request must pass, and `just pre-review`
is the same command under the name for the step before review.
`just pre-commit` is what the pre-commit hook runs (the same checks, but
secrets in staged files only and no cargo deny advisories offline),
`just install` puts osti on your PATH, `just install-hooks` installs both
repository hooks outside every checkout (once per clone, from main, in a
terminal; every Bash call is refused until it has run) and `just pr-body
[PR]` checks a description by hand. The justfile comments hold the detail.

## Known limits

- The ready hook's install, failure and trust limits are in
  docs/repo-hooks.md.
- `osti guard` exits 2 on any error or panic, because Claude Code refuses
  a command only on exit 2.
