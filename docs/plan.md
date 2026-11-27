# Ostinato plan

This file is the source of truth for the plan across Ostinato, Intrada and
the Cockpit. The original build plan page
(https://claude.ai/artifact/3kLXKJ5MDWt36cbbJdZ8EB) is kept as history;
this file supersedes it. The command is `osti`; the project, crates and repo stay
Ostinato.

## The board is the live view

The Build order board (https://github.com/users/jonyardley/projects/3) is
this plan's live view. Every piece of work in any of the three repos that
the plan depends on is a card there, with its order and what it waits on.
This file holds the lanes, the ownership map and the reasons; the board
holds the current state. Where the two differ, the board wins on current
state; the waits in this file are as of 14 November 2026.

Each repo owns its own code and issues. Ostinato never edits Intrada or the
Cockpit: work for them is filed as an issue in that repo and built by its
own sessions.

## Lanes

| Lane | What it does | Model | Waits on | Issue |
| --- | --- | --- | --- | --- |
| 0. Foundation | Repo, rules, CI, hooks, and every crate and command as a stub | Opus, medium | Nothing | Pull requests #5, #12 and #14, merged |
| A. Record and write | The record format, reading and writing lines, `osti write`, `osti check`, posting the issue note | Opus, high | Foundation merged | #1, done |
| B. Pricing | Pricing one session from its chat log, subagents included, `osti price` | Sonnet, high | Foundation merged | #2, done |
| C. Guards | The hook a session runs before each command, `osti guard` | Opus, medium | Foundation merged | #3, done |
| D. Intrada adopts it | Superseded by epic #61. Intrada took the loop out on 19 Nov 2026 (jonyardley/intrada#2909), and the loop now lives here | | | jonyardley/intrada#2854, closed |
| E. The Ostinato card | Show a run on its workspace's card, as the Details tab in the agents panel | Opus, high, a Cockpit session | A done; tracks jonyardley/cmux-cockpit#397, #388, #398 and #399; #399 also waits on a real run from the loop (epic #61, lane 5) and ostinato#20 | The Cockpit's Details tab epic, jonyardley/cmux-cockpit#400 |
| F. Weekly report | `osti report`, trends across the records | Opus, medium, as every lane of epic #61 | About 20 real attempts in the records | #4, now lane 16 of epic #61 |

Each lane's pull request is reviewed before it goes ready, as the global
rules in ~/.claude/CLAUDE.md, section "Subagents, review and lane size", set
it. CLAUDE.md, "Draft, review, ready", names the local sensitive surfaces.

### The loop's lanes (epic #61)

The loop moves here, with handwritten-daily-notes as its first project.
docs/loop.md is the design, docs/project-file.md the project's interface
and docs/decisions.md the decisions. These lanes are numbered to keep them
apart from the lettered ones above; lane 0 here is the loop's foundation
(#62). Every build is Opus at medium, reviewed by Opus at medium. Sizes are
added lines with tests.

| Lane | What | Lines | Waits on |
| --- | --- | --- | --- |
| 0. Loop foundation (#62) | The three docs, ownership rows, stubs for `osti loop`, `osti project check`, `osti guard sandbox-settings` and `osti guard probe` | 600 | Nothing |
| 1. GitHub from the sandbox (#60, with #53) | `osti guard sandbox-settings` and `osti guard probe` | 250 | Nothing |
| 2. Project file | crates/project: read and check `ostinato/` from main, `osti project check`, the version range | 500 | 0 |
| 3a. Run in Rust | `osti loop` for one named issue: the worktree, the guard install and the sandbox value, start and watch the session, the caps, park, stop, the record lines. Replaces the old lane 8 | 800 | 1, 2 |
| 3b. Pick in Rust | The ready rules and trusted reads from main, the generic brief, reviewer and QA prompts compiled into osti. Replaces the old lane 7 | 800 | 3a |
| 4. The project's setup | An issue in handwritten-daily-notes, built there: its `ostinato/` folder, labels, agent access, Keychain item, ruleset | The project's | 2 |
| 5. First real run | A real attempt that drafts or parks, with a record `osti check` passes and a cost | Live check | 3b, 4 |
| 6. Spend | `osti spend --hours 24` from the record (#33) | 250 | 5 |
| 7. Pick in Rust | Folded into 3b | None | None |
| 8. Run in Rust | Folded into 3a | None | None |
| 9. A test per done line | QA fails a pull request without one | 200 | 5 |
| 10. Fix rounds, fresh session | Two rounds, a fresh session, then park | 400 | 5 |
| 11. Retro split | Product lessons in the same pull request, loop lessons as their own | 300 | 5 |
| 12. Design step | A Design section for screen issues; QA checks against the mockup | 250 | 5 |
| 13. Keep going | The next ready issue after each draft, inside the caps | 200 | 5 |
| 14. Risk check | The independent risk reviewer, the required check, two weeks of marking (none on handwritten-daily-notes, two weeks on any other project) | 600 | 11 |
| 15. Ready label guard (#56) | The label's name from the session marker | 150 | 2 |
| 16. Weekly report (#4) and docs tidy | `osti report` and a weekly tidy session | 800, split | About 20 real attempts |

Phase 1 is lanes 0 to 5, built in Rust from the start (Jon chose Rust
first on 27 Nov 2026, so no shell loop is revived), phase 2 (#33) lane 6,
and phase 3 (#26, Ostinato's own issues through the loop) the rest. Lanes
1, 3a, 3b, 14 and 15 get the second reviewer.

## Identity work

Decided after the build plan page was written. Loop sessions run as the
owner's macOS user, so reading commands in the guard can only ever be a
backstop (#11). The real lock sits on GitHub's side and on the machine.

| Work | What it does | Waits on |
| --- | --- | --- |
| #11 | Loop sessions act through a GitHub identity (the machine account ostinato-agent) that can push branches, open draft pull requests and comment, but cannot merge | Closed |
| #16 | `osti guard install` hands a session that identity and nothing else does | Closed |
| #18 | Loops run as a separate Mac user with no access to Jon's logins | Closed; Jon chose the sandbox on 14 Nov 2026. Raised again by epic #61; Jon kept the sandbox on 27 Nov 2026 (docs/decisions.md) |
| #19 | Closed the gaps the review of #17 found | Done |

## Who owns which files

The build plan page's map, with the foundation's additions in the second table
folded in. CLAUDE.md carries the same map.

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github, .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, docs/plan.md, docs/repo-hooks.md | 0. Foundation | Workspace, rules, checks, hooks |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | 0. Foundation | Argument parsing and the list of commands, all wired to stubs, and their tests; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | A. Record and write | Types, reading and writing lines, checking a record, posting the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | B. Pricing | Pricing one session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | C. Guards; loop lanes 1 (#60) and 15 (#56) also edit them | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | F. Weekly report | Stub until phase 3 |
| docs/loop.md, docs/project-file.md, docs/decisions.md | 0. Foundation | The loop's design, the project's interface and the decisions |
| crates/loop, crates/cli/src/cmd/loop_.rs, crates/cli/tests/loop.rs | Loop lanes 3a and 3b | The loop, in Rust |
| crates/project, crates/cli/src/cmd/project.rs, crates/cli/tests/project.rs | Loop lane 2 | Reading and checking a project's `ostinato/` folder |
| crates/cli/src/cmd/spend.rs, crates/cli/tests/spend.rs | Loop lane 6 | `osti spend`, read from the record through crates/record |
| crates/project after lane 2 merges, or crates/loop | Loop lane 3b | The ready rules and trusted reads that `osti loop` picks with |
| crates/repo-tools | 0. Foundation | The repo's own safety checks: the PR description check, the `gh pr ready` hook and the lint escape check |
| Cargo.lock | Shared, written only by cargo | Every dependency's exact version |

What the foundation added to the build plan page's map, and why:

| Addition | Owner | Why |
| --- | --- | --- |
| .claude, .gitignore, clippy.toml, rustfmt.toml | 0. Foundation | Settings and rules the build plan page names (the hook, test lints, formatting) but gives no row |
| scripts, all of it, not only scripts/hooks | 0. Foundation | The .jsonl check and the hook scripts sit together |
| crates/cli/Cargo.toml, crates/cli/src/cmd/mod.rs | 0. Foundation | They wire the commands, like main.rs |
| crates/cli/tests/entry.rs, and one crates/cli/tests file per lane | Foundation, then each lane | main.rs's own promises are tested through the built osti; each lane tests its command in its own file |
| crates/cli/src/cmd/check.rs | A. Record and write | The build plan page names `osti check` but no owner; it checks a record, so it sits with the record |
| Cargo.lock | Shared, written only by cargo | The build plan page gives it no owner; see below |
| docs/plan.md | 0. Foundation | This file |
| docs/repo-hooks.md | 0. Foundation | The ready hook's full detail and known limits, moved out of CLAUDE.md so every session loads less |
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
