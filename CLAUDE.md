# Ostinato

Ostinato is a small Rust kit that records what unattended Claude Code loops
do. A loop and its sessions call one command, `osti`, which appends a line
per event to a run record (one file per project, on the machine, never in a
repo), posts the matching issue note, prices sessions at API prices, and
guards an unattended session against marking ready or merging. Readers such
as the Cockpit and the weekly report read the record files. GitHub only to
start; items are host neutral keys such as `intrada#2806`.

The plan: docs/plan.md is the source of truth for the plan across Ostinato,
Intrada and the Cockpit: the lane table, the ownership map, the identity work
and the foundation's additions to the map. The build plan page is history, and
this file supersedes it. The Build order board
(https://github.com/users/jonyardley/projects/3) is the plan's live view.

## Where code goes

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github, .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, docs/plan.md, docs/repo-hooks.md | Foundation | Workspace, rules, checks, hooks |
| crates/repo-tools | Foundation | The repo's own safety checks, in Rust: the PR description check, the `gh pr ready` hook and the lint escape check. Never ships to loops |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | Foundation | Argument parsing and the commands, wired to stubs, and their tests; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | Lane A, record and write | The record format, reading and writing lines, the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | Lane B, pricing | Pricing a session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | Lane C, guards | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | Lane F, weekly report | Stub until phase 3 |
| Cargo.lock | Shared, written only by cargo | Every dependency's exact version |

A lane edits only its own files. If it needs a change in someone else's file,
it says so in its pull request and stops; it does not make the change. The
price crate's `price_session` signature is frozen: lane A calls it.

Cargo.lock is shared and only cargo writes it; nobody edits it by hand. A
lane may add a dependency to its own crate's Cargo.toml and commit the
Cargo.lock that cargo writes as a result, in the same pull request. When
two pull requests both change Cargo.lock, the one merging second rebases
onto main in merge order and reruns cargo (`cargo check` or `cargo update
-w`) to write it again, rather than merging the conflict by hand. A shared
version in the workspace Cargo.toml is still the foundation's: ask for it.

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

- `just check` passes locally: format, clippy with warnings denied on every
  target, tests, the lint escape check, cargo deny, gitleaks over the whole
  history and the .jsonl check.
- New behaviour has tests; a format change updates its fixtures in the same
  pull request.
- Only the lane's owned files changed.
- CI is green on the last commit.
- The pull request's "## Look at" and "## Review" sections are filled in.

## Draft, review, ready

1. Every pull request opens as a draft, with "## Look at" saying what to
   check by hand.
2. Review follows the global rules in ~/.claude/CLAUDE.md, section
   "Subagents, review and lane size": who reviews, at what level, and when
   a second reviewer joins. The one local fact: Ostinato's guard and hook
   code is a sensitive surface, so a change there always gets the second
   reviewer. That code is crates/guard, crates/cli/src/cmd/guard.rs,
   crates/repo-tools, scripts/hooks, .claude/settings.json (its hooks, and
   any setting there that turns them off) and CI's PR description job,
   .github/workflows/pr-body.yml.
3. Each finding is fixed or answered in the pull request, and "## Review"
   records who reviewed, what it found and what happened to each finding.
4. Only when every check is green on the last commit does it go ready with
   `gh pr ready`. The hook in .claude/settings.json, on Bash and Monitor
   commands, refuses it while "Look at" or "Review" is empty or a
   placeholder, as does CI's PR description job. In a command that
   mentions gh and ready or merge, it also refuses anything that hides
   what runs, such as `$(...)`, backticks, subshells, `bash -c` or `eval`.
   Pass long text by file (`git commit -F`, `--body-file`) instead.
5. The owner merges. Agents never do.

## Commands

- `just check`: everything a pull request must pass; CI runs exactly this.
- `just pre-commit`: what the pre-commit hook runs. The same checks, except
  the secret scan covers only what is staged and cargo deny skips
  advisories when offline.
- `just install`: builds osti and puts it on your PATH.
- `just install-hooks`: points git at scripts/hooks, so every commit runs
  `just pre-commit` first. Run it once per clone.
- `just pr-body [PR]`: checks a pull request's description by hand.

## Known limits

- In a fresh clone the first command waits while the ready hook builds its
  tool. With no build and a failed one (crates not yet downloaded, say), it
  refuses every command until a build succeeds; build it by hand with
  `cargo fetch --locked` and then
  `CARGO_TARGET_DIR=target/repo-tools cargo build --locked --offline -p ostinato-repo-tools`.
- The ready hook trusts the working tree and target/repo-tools, and before
  Claude Code 2.1.295 a timed-out hook lets a command through, so CI's PR
  description job is the backstop. docs/repo-hooks.md holds the detail.
- `osti guard` exits 2 on any error or panic, because Claude Code refuses
  a command only on exit 2.
