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
state; the waits in this file are as of 1 December 2026.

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
planned added lines with tests; for the lanes built so far, the actual
added lines sit beside them.

The rows follow the build order from the loop design review
(https://claude.ai/artifact/MTBoHsb2BoDBviwkS6y5aP), as Jon approved it on
27 Nov 2026. Rows in the same step are built side by side. Jon split
lanes 3a, 3b and 3c into two parts each on 27 Nov 2026, so each lane stays
under 800 added lines.

| Step | Lane | What | Lines | Waits on |
| --- | --- | --- | --- | --- |
| Done | 0. Loop foundation (#62) | The three docs, ownership rows, stubs for `osti loop`, `osti project check`, `osti guard sandbox-settings` and `osti guard probe` | 600 planned, 754 actual | Nothing |
| Done | 1. GitHub from the sandbox (#60, with #53) | `osti guard sandbox-settings` and `osti guard probe` | 250 planned, 1,759 actual | Nothing |
| Done | 2. Project file (#63) | crates/project: read and check `ostinato/` from main, `osti project check`, the version range | 500 planned, 1,274 actual | 0 |
| 1 | Flags and stubs (#91), foundation | `osti loop --issue N`, `osti spend --project OWNER/REPO --hours N` and the ready label's name on `osti guard install`, each with a not-built-yet test for its lane to replace; and the empty crates/loop, so the loop lanes can start | 120 | Nothing |
| 1 | Docs | This file, docs/loop.md, docs/decisions.md, README.md and CLAUDE.md matched to the review | Small | Nothing |
| 1 | 4. The project's setup (jonyardley/handwritten-daily-notes#15) | Built there: its `ostinato/` folder, labels, agent access, the Keychain item, ruleset | The project's | 2 |
| 2 | 6. Spend (#67) | The 24 hour sum in crates/record and `osti spend --project OWNER/REPO --hours 24`. Lane 3a part 2 calls the sum. Folds in #33 | 150 | Flags |
| 2 | 3a part 1. Start (#64) | `osti loop --issue N` up to the session: the worktree, the guard install with the ready label flag, the project check, the probe, the sandbox value check, a minimal builder brief compiled into osti, and the `claude --bg` command line, built but not run. Folds in #69 and the old lane 8. Built beside lane 15, but merges after it, since it passes the ready label to the guard install | 700 | Flags; merges after 15 |
| 2 | 15. Ready label guard (#56) | The label's name from the session marker | 150 | Flags |
| 3 | 3a part 2. Watch and finish (#64) | Start and watch the builder session, silence, the limits (spend through #67), stop, the park codes, the record lines; the builder's hand-over note, which ends with a lessons line; osti opens the draft with that note, waits for CI and prices the attempt | 750 | 6, 3a part 1 |
| 4 | First real run (#92) | One issue Jon names on handwritten-daily-notes, builder alone, no ready rules, ending in a draft or a park | Live check | 3a part 2, 15, 4; now Next 2 below |
| 5 | 3b part 1. Ready rules (#65) | The ready rules in crates/project: trusted reads from main, one comment listing every failed rule, the Design section rule. Folds in #74 (the old lane 13), #68 and the old lane 7 | 650 | First real run; now Next 3 below |
| Done | 3c part 1. Briefs (#93) | The full builder brief, and the reviewer and QA briefs, compiled into osti, and the hand-over note's full fields. Folds in #70 (the old lane 9) | 650 | First real run |
| 6 | 3b part 2. Pick (#65) | Pick the next ready issue and keep going, in crates/loop | 600 | 3b part 1 |
| In review | 3c part 2. Reviewer and QA (#93) | Reviewer then QA as fresh sessions, a test per "Done looks like" line. Built 1 Dec 2026 as a draft pull request; findings park until the fix rounds | 650 | 3c part 1 |
| 7 | 10. Fix rounds (#71) | Each round a fresh builder session, never a resume; two rounds, then park. Split in two: part one, the reviewer's and QA's findings; part two, CI failures on the draft | 500 for part one | 3c part 2 |
| 7 | 11. Retro (#72) | Its own session before the draft: product lessons in the same pull request, loop lessons as their own | 300 | 3c part 2 |
| 8 | 5. The milestone run (#66) | A reviewed and QA'd draft with its retro, or a park, from one command; then tag v0.1.0 | Live check | 3b part 2, 3c part 2, 10, 11, 4 |
| Done | Ostinato's own folder (#26) | This repo's `ostinato/` folder, CODEOWNERS, `osti project check --working-tree` in `just check`, the loop mode note | 150 | Nothing |
| Done | Ready hook from outside the worktree (#40) | The ready hook and osti's hook run from binaries built from main, kept outside the worktree | Not sized | Nothing |
| Done | First-run follow-ups, through the loop | #111, #113, #114, #115, #116, #118, then #124, #125, #126, #128, #132 and #133, built by `osti loop` on Ostinato by 1 Dec 2026 | Not sized | Nothing |
| Next 1 | A finished builder parked as an unknown state (#142) | Claude Code marks a session blocked when its turn ends on a message for the owner; osti reads that as finished, and names any state it does not know. Built by hand, since the bug parks every loop run | 120 | Nothing |
| Next 2 | The token outside gh (#101) | A guarded session reaches GitHub's API with curl and the agent's token; close it, and run the agent's gh from a checked absolute path. Guard code, so the second reviewer | Not sized | Jon's choice of fix |
| Next 2 | Small docs, through the loop (#88, #89) | Live proof that #142 is fixed | 60 | #142 merged |
| Next 2 | First real run (#92) | Jon chose on 1 Dec 2026 to run it once on handwritten-daily-notes, builder alone, to prove the loop on a second project | Live check | #142 merged |
| Next 3 | 3b part 1, then part 2 (#65) | The ready rules, then pick the next ready issue and keep going, as in steps 5 and 6 above | 1,250 | First real run (#92) |
| Next 4 | Restart pick (#94) | Moved up from "After" on 1 Dec 2026: pick back up a stopped attempt from its branch | Not sized | 3b part 2 |
| Deferred | 12. QA against the mockup (#73) | QA checks a built screen against the chosen mockup | Not sized | The first screen issue |
| Deferred | 14. Risk check (#75) | A GitHub workflow and a prompt in the project, with no Rust in osti; the required check, two weeks of marking (none on handwritten-daily-notes) | In the project | Real pull requests from the loop |
| After | `osti watch` (#78, #79) | A live terminal view of the loop, and a detail panel for the chosen issue | Not sized | 5 |
| After | Agent PM (#84) | An agent drafts plans for the owner to approve | Not sized | 5 |
| After | 16. Weekly report (#4) and docs tidy (#76) | `osti report` and a weekly tidy session | 800, split | About 20 real attempts |
| Folded | 7, 8, 9 and 13 | 7 into 3b, 8 into 3a, 9 into 3c, 13 into 3b | None | None |

Phase 1 is the milestone "Loop works on handwritten-daily-notes", steps 1
to 8, built in Rust from the start (Jon chose Rust first on 27 Nov 2026,
so no shell loop is revived). Spend (lane 6), once phase 2 (#33), now
sits in phase 1, beside 3a part 1, and the ready label guard (lane 15) moved in
before the first real run. Lane 12 (#73) waits for the first screen
issue. Lane 14 (#75) waits for real pull requests from the loop. Phase 3
(#26, Ostinato's own issues through the loop) was to follow the milestone;
on 30 Nov 2026 Jon moved it ahead, and the first run's follow-ups went
through the loop on this repo by 1 Dec 2026. On 1 Dec 2026 Jon moved
restart pick (#94) into the Next rows, after 3b part 2.
On 27 Nov 2026 about 4,870 planned lines were left in phase 1; the three lanes built so
far came in at about 2.8 times their plan. Lanes 1, 3a, 3b, 3c and 15 get
the second reviewer.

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
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github (.github/CODEOWNERS included), .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, ostinato/, docs/plan.md, docs/repo-hooks.md | 0. Foundation | Workspace, rules, checks, hooks, the loop's project folder |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | 0. Foundation | Argument parsing and the list of commands, all wired to stubs, and their tests; lanes never edit them |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | A. Record and write; loop lanes 6 (#67), 3a (#64) and 3c (#93) may also change them, and say so in their pull requests | Types, reading and writing lines, checking a record, posting the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | B. Pricing | Pricing one session from its chat log, subagents included |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | C. Guards; loop lanes 1 (#60) and 15 (#56) also edit them | The hook a session runs before each command |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | F. Weekly report | Stub until phase 3 |
| docs/loop.md, docs/project-file.md, docs/decisions.md | 0. Foundation | The loop's design, the project's interface and the decisions |
| crates/loop, crates/cli/src/cmd/loop_.rs, crates/cli/tests/loop.rs | Loop lanes 3a, 3b, 3c, 10 (#71) and 11 (#72) | The loop, in Rust |
| fixtures/session | Loop lanes 3a, 3b, 3c, 10 (#71) and 11 (#72) | Hand-written claude output (agents.json, bg-*.txt, stop*.txt) that crates/loop/src/session.rs and crates/cli/tests/loop.rs read |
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
