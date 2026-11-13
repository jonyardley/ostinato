# Ostinato build plan

Copied from the build plan page (https://claude.ai/artifact/3kLXKJ5MDWt36cbbJdZ8EB),
which stays the source of truth. The command is `osti`; the project, crates
and repo stay Ostinato.

## Lanes

| Lane | What it does | Model | Waits on | Issue |
| --- | --- | --- | --- | --- |
| 0. Foundation | Repo, rules, CI, hooks, and every crate and command as a stub | Opus, medium | Nothing | This pull request |
| A. Record and write | The record format, reading and writing lines, `osti write`, `osti check`, posting the issue note | Opus, high | Foundation merged | #1 |
| B. Pricing | Pricing one session from its chat log, subagents included, `osti price` | Sonnet, high | Foundation merged | #2 |
| C. Guards | The hook a session runs before each command, `osti guard` | Opus, medium | Foundation merged | #3 |
| D. Intrada adopts it | Rename the crew loop to Ostinato and write the record | Opus, high, an Intrada session | A, B and C merged; Intrada #2829 merged | Filed in Intrada |
| E. The Ostinato card | Show a run on its workspace's card | Opus, high, a Cockpit session | A merged; the Needs you waits work merged | Filed in the Cockpit |
| F. Weekly report | `osti report`, trends across the records | Sonnet, medium; Opus, high to review | Weeks of records | #4 |

Each lane's pull request gets a high level code review from a fresh Opus
agent (high effort) before it goes ready; a fix round goes to another fresh
agent.

## Who owns which files

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, Cargo.lock, clippy.toml, rustfmt.toml, justfile, .github, .claude, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts | 0. Foundation | Workspace, rules, checks, hooks |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml | 0. Foundation | Argument parsing and the list of commands, all wired to stubs; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, docs/record-format.md, fixtures/records | A. Record and write | Types, reading and writing lines, checking a record, posting the issue note |
| crates/price, crates/cli/src/cmd/price.rs, fixtures/transcripts | B. Pricing | Pricing one session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, docs/guards.md | C. Guards | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs | F. Weekly report | Stub until phase 3 |

Lane A's write command calls pricing at the end of an attempt through the
price crate's one public function, which the foundation declares with its
final signature:

```rust
pub fn price_session(query: &SessionQuery) -> Result<SessionCost, PriceError>
```

Lane A codes against the stub, treating `PriceError::NotBuilt` as "leave the
cost out"; lane B fills it in.

A lane that needs a new dependency adds it to its own crate's Cargo.toml.
When two lanes both change Cargo.lock, the second to merge regenerates it
with `cargo update -w` rather than hand merging.
