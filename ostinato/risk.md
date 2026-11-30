# Ostinato: the risk policy

A change to anything under `ostinato/` always waits for Jon, whatever this list says.

## Waits for the owner

A pull request waits for Jon if it touches any of these:

- The guard: crates/guard, crates/cli/src/cmd/guard.rs or docs/guards.md.
- The ready hook or the pre-commit hook: crates/repo-tools or scripts/hooks.
- CI or the PR description job: anything under .github, or the justfile's checks.
- .claude/settings.json.
- Anything under `ostinato/`.
- A new dependency, in any Cargo.toml.
- The record format: crates/record, docs/record-format.md or fixtures/records.
- The loop's own rules: how it picks, starts, watches, stops, parks or briefs a session, in crates/loop, crates/project, docs/loop.md or docs/project-file.md.

## Large

A pull request waits for Jon if it is over either limit:

- Over 400 added lines.
- Over 12 files changed.

## Unsure means wait

- A reviewer that cannot tell gives "wait".
