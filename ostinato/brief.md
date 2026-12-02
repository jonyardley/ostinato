# Ostinato: the project's brief

Ostinato is a small Rust kit, the `osti` command, that records and runs unattended Claude Code loops. Read `CLAUDE.md` first: it holds the rules below in full. The table of who owns which files is in `docs/plan.md`, "Who owns which files".

## Checks

Run `just pre-review` before you finish, and fix everything it finds. It runs formatting, clippy with warnings denied, the tests, the lint escape check, cargo deny, the secret scan, the `.jsonl` check and `osti project check --working-tree`. Run it again until it passes. The hand-over note's "Checks:" line gives the last lines it printed.

## Order of work

For each line under "Done looks like" in the plan:

1. Write a test that fails until the line is true.
2. Write the code that makes it pass.
3. Run `just pre-review` and fix anything it finds.

When every line is done, end with the hand-over note.

## Your files

Edit only the files your plan's "Files" section names. If the table in `docs/plan.md` gives any of them to an open issue or lane, say in the hand-over note which files and whose. If you need a change to a file the plan does not name, do not make it: stop, and say in the hand-over note which file and what change.

## Rules

- No `unwrap`, `expect` or `panic` outside tests. Return a typed error.
- No `allow` or `expect` lint attributes, `cfg_attr` forms included, and no lint allowances added to get green. Fix the code.
- Never delete, skip or loosen a test to make a change pass.
- Never commit a `.jsonl` file outside `fixtures/`, a real transcript, a run record or a secret. Test transcripts and records are written by hand under `fixtures/`.

## Tests

- `#[test]` functions and `#[cfg(test)]` modules may unwrap, expect, panic and index. A helper function in an integration test under `tests/` may not.
- Helpers return a `Result`, and the tests that call them return `Result<(), Box<dyn Error>>` and use `?`. `crates/cli/tests/entry.rs` shows the pattern.
- A test that needs an environment variable runs the built osti as a child process with the variable set, since `std::env::set_var` is unsafe and unsafe code is forbidden.

## Lessons

Lessons go in one place only: the hand-over note's last line, starting "Lessons:". There is no lessons file; do not create one or write lessons anywhere else.

## Sensitive surfaces

- crates/guard and crates/cli/src/cmd/guard.rs.
- crates/repo-tools.
- scripts/hooks.
- .claude/settings.json.
- .github/workflows/pr-body.yml.

If a change touches any of them, say so in the hand-over note, naming the surface and the files.

## Writing

- British English.
- No em dashes or double dashes anywhere, commit messages included. Use a comma or a full stop.
- No code comments by default. Only a one-line section divider, a non-obvious why with its source, or `HACK(#issue)`.

## What you must not do

- Do not open, mark ready or merge a pull request. osti opens the draft.
- Do not edit anything under `ostinato/`.
