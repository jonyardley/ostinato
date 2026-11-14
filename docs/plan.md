# Ostinato build plan

The lane table and ownership map from the build plan page
(https://claude.ai/artifact/3kLXKJ5MDWt36cbbJdZ8EB), which stays the source
of truth, plus the foundation's additions to the map listed below it. The
command is `osti`; the project, crates and repo stay Ostinato.

## Lanes

| Lane | What it does | Model | Waits on | Issue |
| --- | --- | --- | --- | --- |
| 0. Foundation | Repo, rules, CI, hooks, and every crate and command as a stub | Opus, medium | Nothing | This pull request |
| A. Record and write | The record format, reading and writing lines, `osti write`, `osti check`, posting the issue note | Opus, high | Foundation merged | #1 |
| B. Pricing | Pricing one session from its chat log, subagents included, `osti price` | Sonnet, high | Foundation merged | #2 |
| C. Guards | The hook a session runs before each command, `osti guard` | Opus, medium | Foundation merged | #3 |
| D. Intrada adopts it | Rename the crew loop to Ostinato and write the record | Opus, high, an Intrada session | A, B and C merged; Intrada #2829 merged | Filed in Intrada |
| E. The Ostinato card | Show a run on its workspace's card | Opus, high, a Cockpit session | A merged; the Needs you waits work merged | Filed in the Cockpit |
| F. Weekly report | `osti report`, trends across the records | Sonnet, medium; reviewed as the global rules set it | Weeks of records | #4 |

Each lane's pull request is reviewed before it goes ready, as the global
rules in ~/.claude/CLAUDE.md, section "Subagents, review and lane size", set
it. CLAUDE.md, "Draft, review, ready", names the local sensitive surfaces.

## Who owns which files

The build plan's map, with the foundation's additions in the second table
folded in. CLAUDE.md carries the same map.

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github, .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, docs/plan.md | 0. Foundation | Workspace, rules, checks, hooks |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | 0. Foundation | Argument parsing and the list of commands, all wired to stubs, and their tests; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | A. Record and write | Types, reading and writing lines, checking a record, posting the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | B. Pricing | Pricing one session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | C. Guards | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | F. Weekly report | Stub until phase 3 |
| crates/repo-tools | 0. Foundation | The repo's own safety checks: the PR description check, the `gh pr ready` hook and the lint escape check |
| Cargo.lock | Shared, written only by cargo | Every dependency's exact version |

What the foundation added to the build plan's map, and why:

| Addition | Owner | Why |
| --- | --- | --- |
| .claude, .gitignore, clippy.toml, rustfmt.toml | 0. Foundation | Settings and rules the plan names (the hook, test lints, formatting) but gives no row |
| scripts, all of it, not only scripts/hooks | 0. Foundation | The .jsonl check and the hook scripts sit together |
| crates/cli/Cargo.toml, crates/cli/src/cmd/mod.rs | 0. Foundation | They wire the commands, like main.rs |
| crates/cli/tests/entry.rs, and one crates/cli/tests file per lane | Foundation, then each lane | main.rs's own promises are tested through the built osti; each lane tests its command in its own file |
| crates/cli/src/cmd/check.rs | A. Record and write | The plan names `osti check` but no owner; it checks a record, so it sits with the record |
| Cargo.lock | Shared, written only by cargo | The plan gives it no owner; see below |
| docs/plan.md | 0. Foundation | This file |
| crates/repo-tools | 0. Foundation | The Python safety scripts ported to Rust (#6), so the repo needs no python3. A crate of its own rather than osti subcommands, since osti ships to loops and its main.rs is frozen for lanes. Its ready hook reads commands with the guard crate's shell reader, so the two cannot drift |

Lane A's write command calls pricing at the end of an attempt through the
price crate's one public function, which the foundation declares with its
final signature:

```rust
pub fn price_session(query: &SessionQuery) -> Result<SessionCost, PriceError>
```

Lane A codes against the stub, treating any error from `price_session`,
not only `PriceError::NotBuilt`, as "leave the cost out"; lane B fills it in.

Cargo.lock is shared and only cargo writes it. A lane that needs a new
dependency adds it to its own crate's Cargo.toml and commits the Cargo.lock
that cargo writes as a result, in the same pull request. When two pull
requests both change Cargo.lock, the one merging second rebases onto main
in merge order and reruns cargo (`cargo check` or `cargo update -w`) to
write it again, rather than merging the conflict by hand. Every cargo step
in `just check` runs with `--locked`, so a Cargo.lock that does not match
the manifests fails the check.
