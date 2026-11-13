# Ostinato

Ostinato is a small Rust kit that records what unattended Claude Code loops
do. A loop and its sessions call one command, `osti`, which appends a line
per event to a run record (one file per project, on the machine, never in a
repo), posts the matching issue note, prices sessions at API prices, and
guards an unattended session against marking ready or merging. Readers such
as the Cockpit and the weekly report read the record files. GitHub only to
start; items are host neutral keys such as `intrada#2806`.

The plan: docs/plan.md, copied from the build plan page, which stays the
source of truth.

## Where code goes

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, Cargo.lock, clippy.toml, rustfmt.toml, justfile, .github, .claude, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts | Foundation | Workspace, rules, checks, hooks |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml | Foundation | Argument parsing and the commands, wired to stubs; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, docs/record-format.md, fixtures/records | Lane A, record and write | The record format, reading and writing lines, the issue note |
| crates/price, crates/cli/src/cmd/price.rs, fixtures/transcripts | Lane B, pricing | Pricing a session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, docs/guards.md | Lane C, guards | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs | Lane F, weekly report | Stub until phase 3 |

A lane edits only its own files. If it needs a change in someone else's file,
it says so in its pull request and stops; it does not make the change. The
price crate's `price_session` signature is frozen: lane A calls it.

## Never

- No `unwrap`, `expect` or `panic` outside tests. The workspace lints deny
  them; return a typed error instead.
- No `allow` or `expect` lint attributes, and no lint allowances added to get
  green. Fix the code.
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

## Definition of done

- `just check` passes locally: format, clippy with warnings denied on every
  target, tests, cargo deny, gitleaks, the script tests and the .jsonl check.
- New behaviour has tests; a format change updates its fixtures in the same
  pull request.
- Only the lane's owned files changed.
- CI is green on the last commit.
- The pull request's "## Look at" and "## Review" sections are filled in.

## Draft, review, ready

1. Every pull request opens as a draft, with "## Look at" saying what to
   check by hand.
2. A fresh Opus agent, which did not write it, runs a high level code review
   (`/code-review high`) and reports each finding with file and line.
3. Each finding is fixed (by another fresh agent) or answered in the pull
   request, and "## Review" records who reviewed, what it found and what
   happened to each finding.
4. Only when every check is green on the last commit does it go ready with
   `gh pr ready`. The hook in .claude/settings.json refuses `gh pr ready`
   while "Look at" or "Review" is empty or a placeholder; CI's PR description
   job checks the same once it leaves draft.
5. The owner merges. Agents never do.

## Commands

- `just check`: everything a commit must pass.
- `just install`: builds osti and puts it on your PATH.
- `just install-hooks`: points git at scripts/hooks, so every commit runs
  `just check` first. Run it once per clone.
- `just pr-body [PR]`: checks a pull request's description by hand.
