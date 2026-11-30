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
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github (.github/CODEOWNERS included), .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, ostinato/, docs/plan.md, docs/repo-hooks.md | Foundation | Workspace, rules, checks, hooks, the loop's project folder |
| crates/repo-tools | Foundation | The repo's own safety checks, in Rust: the PR description check, the `gh pr ready` hook and the lint escape check. Never ships to loops |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | Foundation | Argument parsing and the commands, wired to stubs, and their tests; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | Lane A, record and write; loop lanes 6 (#67), 3a (#64) and 3c (#93) may also change them, and say so in their pull requests | The record format, reading and writing lines, the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | Lane B, pricing | Pricing a session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | Lane C, guards; loop lanes 1 (#60) and 15 (#56) also edit them | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | Lane F, weekly report | Stub until phase 3 |
| docs/loop.md, docs/project-file.md, docs/decisions.md | Foundation | The loop's design, the project's interface and the decisions |
| crates/loop, crates/cli/src/cmd/loop_.rs, crates/cli/tests/loop.rs | Loop lanes 3a, 3b, 3c, 10 (#71) and 11 (#72) | The loop, in Rust |
| fixtures/session | Loop lanes 3a, 3b, 3c, 10 (#71) and 11 (#72) | Hand-written claude output (agents.json, bg-*.txt, stop*.txt) that crates/loop/src/session.rs and crates/cli/tests/loop.rs read |
| crates/project, crates/cli/src/cmd/project.rs, crates/cli/tests/project.rs | Loop lane 2, project file | Reading and checking a project's `ostinato/` folder |
| crates/cli/src/cmd/spend.rs, crates/cli/tests/spend.rs | Loop lane 6, spend | `osti spend`, read from the record through crates/record |
| crates/project after lane 2 merges, or crates/loop | Loop lane 3b, pick in Rust | The ready rules and trusted reads that `osti loop` picks with |
| Cargo.lock | Shared, written only by cargo | Every dependency's exact version |

A lane edits only its own files. If it needs a change in someone else's file,
it says so in its pull request and stops; it does not make the change. The
price crate's `price_session` signature is frozen: lane A calls it.
A lane that builds a stubbed command replaces that command's not-built-yet
test, in its own tests file, with its real tests, and asks the foundation,
in its pull request, for any new flag in main.rs.

Only cargo writes Cargo.lock. A lane may add a dependency to its own crate's
Cargo.toml and commit the resulting Cargo.lock in the same pull request. The
pull request that merges second rebases onto main in merge order and reruns
cargo (`cargo check` or `cargo update -w`) rather than merging a Cargo.lock
conflict by hand. A shared version in the workspace Cargo.toml is the
foundation's: ask for it.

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
- Only the lane's owned files changed.
- CI is green on the last commit, and "## Look at" and "## Review" are
  filled in.

## Draft, review, ready

Review, draft, ready and lane size follow ~/.claude/CLAUDE.md, "Subagents,
review and lane size". Local to Ostinato:

- `just pre-review` runs before review starts. It is an alias of
  `just check`, which already holds every fast check and repo rule.
- The merge lock is GitHub branch protection on main. The command hook below
  is a convenience, as docs/plan.md already says of the guard.
- A pull request opens as a draft with "## Look at" saying what to check by
  hand, and "## Review" records who reviewed, what they found and what
  happened to each finding.
- The guard and hook code is a sensitive surface, so a change there always
  gets the second reviewer: crates/guard, crates/cli/src/cmd/guard.rs,
  crates/repo-tools, scripts/hooks, scripts/install-hooks.sh and the
  justfile's install-hooks recipe, .claude/settings.json (its hooks, and any
  setting there that turns them off) and CI's PR description job,
  .github/workflows/pr-body.yml.
- The hook in .claude/settings.json, on Bash and Monitor commands, and CI's
  PR description job refuse `gh pr ready` while "Look at" or "Review" is
  empty or a placeholder. In a command that mentions gh and ready or merge,
  the hook also refuses anything that hides what runs, such as `$(...)`,
  backticks, subshells, `bash -c` or `eval`. Pass long text by file
  (`git commit -F`, `--body-file`). Detail: docs/repo-hooks.md.
- Loop mode: a session started by `osti loop` stops at the draft, which
  osti opens, never marks ready, and edits only the files its plan's
  "Files" section names; its hand-over note names any other lane's files
  among them. ostinato/brief.md is its brief.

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
