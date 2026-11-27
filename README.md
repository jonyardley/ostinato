# Ostinato

Ostinato is a small Rust kit that records what an unattended Claude Code
loop does on a project's GitHub issues, and is growing to run that loop
itself. Once it does, you approve a plan and add a label; the loop builds
the issue in its own worktree, has it reviewed and checked, and leaves you
a draft pull request or one question. Its one command, `osti`, also
guards every session it starts: a session cannot merge, mark a pull
request ready or push to main.

The loop is being built now (epic [#61](https://github.com/jonyardley/ostinato/issues/61)).
Recording, pricing and the guard work today. Anything marked *planned*
below is not built yet and links to the issue that will build it.

## One issue's path

```mermaid
flowchart TD
    plan["Owner approves a plan<br/>(Done looks like, Files, Tests)"]
    design{"Changes a screen?"}
    mock["Design step: owner picks<br/>one of two or three mockups"]
    ready["Owner adds the ready label"]
    pick["osti picks the issue"]
    build["Builder session in its own<br/>worktree, guard installed"]
    check["Reviewer and QA,<br/>side by side"]
    fix{"Findings?"}
    rounds{"Two fix rounds and a<br/>fresh session used?"}
    retro["Retro sorts the lessons"]
    draft["Draft pull request,<br/>CI green"]
    park["Park: needs-owner label<br/>and one question"]
    next["Next ready issue"]

    plan --> design
    design -->|yes| mock --> ready
    design -->|no| ready
    ready --> pick --> build --> check --> fix
    fix -->|none| retro --> draft --> next
    fix -->|some| rounds
    rounds -->|no| build
    rounds -->|yes| park --> next
```

A session also parks when it needs something only you have: a key, a
sign-in, a device, or a choice the plan does not make. The full design,
with every step and rule, is [docs/loop.md](docs/loop.md).

## What runs where

```mermaid
flowchart LR
    subgraph mac["Your Mac"]
        loop["osti loop<br/>(planned)"]
        subgraph sandbox["Claude Code sandbox, one per worktree"]
            sessions["Builder, reviewer<br/>and QA sessions"]
            guard["osti guard<br/>before every command"]
            outbox[("Outbox in<br/>the worktree")]
        end
        record[("Run record<br/>~/.local/state/ostinato/records")]
        readers["The Cockpit card, and planned:<br/>osti watch, osti report"]
    end
    subgraph gh["GitHub"]
        issues["Issues and labels"]
        prs["Draft pull requests"]
        main["main, protected<br/>by a ruleset"]
    end

    loop -->|starts| sessions
    guard -. refuses merge, ready, push to main .- sessions
    loop -->|reads ready issues| issues
    sessions -->|as ostinato-agent| prs
    sessions -->|osti write| outbox
    outbox -->|drained at attempt end| loop
    loop -->|osti write| record
    record --> readers
    prs -. only you merge .-> main
```

The run record is one file per project on the machine, never in a repo
([docs/record-format.md](docs/record-format.md)). Only the loop writes it:
a session's lines wait in an outbox in its worktree until the attempt ends.
Each step of an attempt also posts a short note on the issue.

## What to expect

On GitHub you will see:

- draft pull requests, with CI green on their last commit;
- parked issues with the needs-owner label and one plain question as a
  comment. Answer it and add the ready label again, and the loop picks it
  back up;
- a short note on the issue at each step of an attempt.

The loop never merges, never marks a pull request ready and never pushes to
main. The guard refuses those commands in a session, and on GitHub the
ruleset on main stops the agent account merging or pushing there.
Today you merge every pull request; [docs/loop.md](docs/loop.md), Risk,
has the design for letting some merge on their own later.

Any of these stops the whole run: 3 hours in one session, 45 minutes of
silence, 3 issues, $150 of spend in 24 hours at API prices, or the
subscription's usage limit. A project can change the first four in
`[limits]` in `project.toml`.

## Setting up a project

A project supplies one folder, `ostinato/`, at its root.
[docs/project-file.md](docs/project-file.md) has every file and key.

1. Add `ostinato/project.toml` (settings, labels, limits, the osti version
   range) and `ostinato/brief.md` (the project's commands and order of
   work). Add `ostinato/risk.md`, the risk policy, before any auto-merge.
2. Install osti at a version the project names. There are no release tags
   yet; the first, v0.1.0, is cut when the loop's first real run passes.
   Until then, run `just install` in a clone of this repo. After it:
   `cargo install --locked --git https://github.com/jonyardley/ostinato --tag v0.1.0 ostinato-cli`.
3. Give sessions the agent account, `ostinato-agent`, with its token in
   the Keychain under the service and account `project.toml` names.
4. Create the labels: ready, needs-owner and in-flight, or the names in
   `[labels]`.
5. Protect main with a ruleset that has no bypass, so the agent account
   cannot merge or push there.

## Using it

| Command | What it does | State |
| --- | --- | --- |
| `osti loop` | Runs the loop on the project's ready issues, from its main checkout | Planned, [#64](https://github.com/jonyardley/ostinato/issues/64) |
| `osti loop stop` | Stops the loop once the current attempt ends | Planned, [#64](https://github.com/jonyardley/ostinato/issues/64) |
| `osti watch` | A live terminal view of the loop in a project | Planned, [#78](https://github.com/jonyardley/ostinato/issues/78) |
| `osti check` | Checks a run record against the format | Works |
| `osti price` | Prices one Claude Code session at API prices, subagents included | Works |
| `osti write` | Adds a line to the run record and posts the issue note; for loop authors | Works |
| `osti guard` | The hook each session runs before a command; `osti guard install` sets it up ([docs/guards.md](docs/guards.md)) | Works |
| `osti guard sandbox-settings`, `osti guard probe` | The settings a loop starts a session with, and a check that a session reaches GitHub as the agent | Planned, [#60](https://github.com/jonyardley/ostinato/issues/60) |
| `osti project check` | Checks a project's `ostinato/` folder, in its own CI | Planned, [#63](https://github.com/jonyardley/ostinato/issues/63) |
| `osti report` | The weekly trends across the run records | Planned, [#4](https://github.com/jonyardley/ostinato/issues/4) |

`osti <command> --help` gives each command's options.

## Developing Ostinato

You need Rust (rustup installs the version in `rust-toolchain.toml`),
[just](https://github.com/casey/just), cargo-deny and gitleaks.

```sh
just install-hooks   # once per clone: every commit runs just pre-commit
just check           # everything CI runs
just pre-review      # the same, before a pull request's review
just install         # puts osti on your PATH
```

Work is split into lanes, and each lane edits only the files it owns.
[CLAUDE.md](CLAUDE.md) has the ownership map and the rules, and
[docs/plan.md](docs/plan.md) has the lanes.

Where the docs live:

- [docs/loop.md](docs/loop.md): how the loop works;
- [docs/project-file.md](docs/project-file.md): what a project supplies;
- [docs/decisions.md](docs/decisions.md): every decision, and the open ones;
- [docs/record-format.md](docs/record-format.md): the run record;
- [docs/guards.md](docs/guards.md): the guard and the sandbox;
- [docs/repo-hooks.md](docs/repo-hooks.md): this repo's own hooks.
