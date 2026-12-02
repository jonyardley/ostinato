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
state.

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
| Done | 0, 1, 2. Foundation, GitHub from the sandbox, project file (#62, #60 with #53, #63) | The docs and stubs, `osti guard sandbox-settings` and `osti guard probe`, `osti project check` | 1,350 planned, 3,787 actual | Nothing |
| Done | Lanes 3a, 3b, 3c, 6, 10, 11 and 15, with the flags (#91, #67, #64, #56, #65, #93, #71, #72) | Flags and stubs, spend, start, watch and finish, the ready label guard, the ready rules and pick, the briefs, reviewer and QA, fix rounds and the retro | About 5,200 planned | Nothing |
| Done | Runs and fixes (#26, #40, #92, #142, #101, #88, #89) | Ostinato's own folder, the ready hook from outside the worktree, the first-run follow-ups through the loop, the first real run on handwritten-daily-notes, the finished-but-blocked state, no token in a session, and two small docs fixes | Not sized | Nothing |
| Next | 4. The project's setup, Jon's part (jonyardley/handwritten-daily-notes#15), still open | Built there: its `ostinato/` folder, labels, agent access, the Keychain item, ruleset | The project's | Nothing |
| Next | 5. The milestone run (#66) | A reviewed and QA'd draft with its retro, or a park, from one command; then tag v0.1.0. docs/milestone-run.md has the steps | Live check | The items in epic #181, and jonyardley/handwritten-daily-notes#15 |
| Next | Restart pick (#94) | Pick back up a stopped attempt from its branch | Not sized | Nothing; 3b part 2 (#65) is done |
| Deferred | 12. QA against the mockup (#73) | QA checks a built screen against the chosen mockup | Not sized | The first screen issue |
| Deferred | 14. Risk check (#75) | A GitHub workflow and a prompt in the project, with no Rust in osti; the required check, two weeks of marking (none on handwritten-daily-notes) | In the project | Real pull requests from the loop |
| After | Agent PM (#84) | An agent drafts plans for the owner to approve | Not sized | 5 |
| After | 16. Weekly report (#4) and docs tidy (#76) | `osti report` and a weekly tidy session | 800, split | About 20 real attempts |
| Folded | 7, 8, 9 and 13 | 7 into 3b, 8 into 3a, 9 into 3c, 13 into 3b | None | None |

`osti watch` (#78, #79) is not planned: the Cockpit's loop view replaces
it (epic #163).

Phase 1 is the milestone "Loop works on handwritten-daily-notes", built in
Rust from the start (Jon chose Rust first on 27 Nov 2026, so no shell loop
is revived). Its lanes are built; the milestone run (#66) is what is left.
Lane 12 (#73) waits for the first screen issue, and lane 14 (#75) for real
pull requests from the loop.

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

This is the only copy of the map. A lane edits only the files its issue or
plan names. If it needs a change in any other file, it says so in its pull
request and stops. Where a row says lanes never edit a file, that holds even
when an issue or plan names it. Lanes A, B, C, 2, 3a, 3b, 3c and 6 have
merged, so their areas now belong to the foundation.

| Path | Owner | Holds |
| --- | --- | --- |
| Cargo.toml, clippy.toml, rustfmt.toml, justfile, .github (.github/CODEOWNERS included), .claude, .gitignore, CLAUDE.md, README.md, deny.toml, rust-toolchain.toml, scripts, ostinato/, docs/plan.md, docs/repo-hooks.md | Foundation | Workspace, rules, checks, hooks, the loop's project folder |
| crates/repo-tools | Foundation | The repo's own safety checks, in Rust: the PR description check, the `gh pr ready` hook and the lint escape check. Never ships to loops, so it is a crate of its own rather than osti subcommands. Its ready hook reads commands with the guard crate's shell reader, so the two cannot drift |
| crates/cli/src/main.rs, crates/cli/src/cmd/mod.rs, crates/cli/Cargo.toml, crates/cli/tests/entry.rs | Foundation | Argument parsing and the list of commands, and their tests; lanes never edit them |
| docs/loop.md, docs/project-file.md, docs/decisions.md | Foundation | The loop's design, the project's interface and the decisions |
| crates/record, crates/github, crates/cli/src/cmd/write.rs, crates/cli/src/cmd/check.rs, crates/cli/tests/write.rs, crates/cli/tests/check.rs, docs/record-format.md, fixtures/records | Foundation; #160 changes them | The record format, reading and writing lines, checking a record, the issue note |
| crates/price, crates/cli/src/cmd/price.rs, crates/cli/tests/price.rs, fixtures/transcripts | Foundation | Pricing a session from its chat log, subagents included. `price_session`'s signature is frozen, since osti write and the loop call it |
| crates/guard, crates/cli/src/cmd/guard.rs, crates/cli/tests/guard.rs, docs/guards.md | Foundation | The hook a session runs before each command |
| crates/project, crates/cli/src/cmd/project.rs, crates/cli/tests/project.rs | Foundation | Reading and checking a project's `ostinato/` folder |
| crates/cli/src/cmd/spend.rs, crates/cli/tests/spend.rs | Foundation | `osti spend`, read from the record through crates/record |
| crates/loop, crates/cli/src/cmd/loop_.rs, crates/cli/tests/loop.rs | Foundation; fix rounds (#71) and retros (#72) edit them, and #160 changes the `run_started` write in crates/cli/src/cmd/loop_.rs | The loop, in Rust, including the ready rules it picks with |
| fixtures/session | Foundation; fix rounds (#71) and retros (#72) edit them | Hand-written claude output (agents.json, bg-*.txt, stop*.txt) that crates/loop/src/session.rs and crates/cli/tests/loop.rs read |
| crates/report, crates/cli/src/cmd/report.rs, crates/cli/tests/report.rs | Lane 16, weekly report (#4) | Not there yet; the lane starts them from empty |
| Cargo.lock | Shared, written only by cargo | Every dependency's exact version |

A lane that builds a stubbed command replaces that command's not-built-yet
test, in its own tests file, with its real tests, and asks the foundation,
in its pull request, for any new flag in main.rs. The weekly report lane (#4)
names its command and crate entries for main.rs, cmd/mod.rs and both
Cargo.toml files in its pull request, and the foundation adds them.

Cargo.lock is shared and only cargo writes it. A lane that needs a new
dependency adds it to its own crate's Cargo.toml and commits the Cargo.lock
that cargo writes as a result, in the same pull request. A shared version in
the workspace Cargo.toml belongs to the foundation: ask for it. When two
pull requests both change Cargo.lock, the one merging second merges main in
and reruns cargo (`cargo check` or `cargo update -w`) to write Cargo.lock
again, rather than resolving its conflict by hand. Every cargo step
in `just check` runs with `--locked`, so a Cargo.lock that does not match
the manifests fails the check.
