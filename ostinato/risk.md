# Ostinato: the risk policy

A change to anything under `ostinato/` always waits for Jon, whatever this list says.

## Waits for the owner

A pull request waits for Jon if it touches any of these:

- The guard: crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs or docs/guards.md.
- The ready hook or the pre-commit hook: crates/repo-tools or scripts/hooks.
- CI, GitHub settings and the PR description job: anything under .github.
- The repo's rules and checks: CLAUDE.md, the justfile, anything under scripts, clippy.toml, deny.toml, rust-toolchain.toml, rustfmt.toml, and the lints or shared versions in the workspace Cargo.toml.
- The command's entry point: crates/cli/src/main.rs and crates/cli/src/cmd/mod.rs.
- .claude/settings.json.
- Anything under `ostinato/`.
- Dependencies: a new dependency or a changed version in any Cargo.toml, or any change to Cargo.lock.
- The record format: crates/record, docs/record-format.md or fixtures/records.
- The loop's own rules: how it picks, starts, watches, stops, parks or briefs a session, in crates/loop, crates/project, docs/loop.md or docs/project-file.md.

## Large

A pull request waits for Jon if it is over either limit:

- Over 400 added lines.
- Over 12 files changed.

## Unsure means wait

- A reviewer that cannot tell gives "wait".
