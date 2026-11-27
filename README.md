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
%%{init: {"theme":"base","flowchart":{"curve":"basis","nodeSpacing":28,"rankSpacing":38,"padding":14},"themeVariables":{"fontFamily":"-apple-system, Segoe UI, Helvetica, Arial, sans-serif","fontSize":"14px","lineColor":"#8a94a6","primaryColor":"#eef2ff","primaryBorderColor":"#c7d2fe","primaryTextColor":"#1f2937","clusterBkg":"#f8fafc","clusterBorder":"#e2e8f0","edgeLabelBackground":"#ffffff"}}}%%
flowchart TD
    subgraph you["You"]
        direction TB
        plan("Approve the plan")
        design("Pick a mockup<br/><small>screen changes only</small>")
        ready("Add the ready label")
        plan --> design --> ready
    end
    subgraph loop["The loop, one issue at a time"]
        direction TB
        build("Build in its own worktree")
        check("Reviewer and QA, side by side")
        fix{{"Findings?"}}
        rounds("Fix round<br/><small>two, then a fresh session</small>")
        retro("Retro")
        build --> check --> fix
        fix -->|yes| rounds --> check
        fix -->|no| retro
    end
    draft("Draft pull request,<br/>CI green")
    park("Parked with<br/>one question")
    next("Next ready issue")
    ready --> build
    retro --> draft --> next
    rounds -. still failing .-> park --> next
    park -. you answer and<br/>add ready again .-> ready

    classDef owner fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    classDef step fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef good fill:#e8f7ee,stroke:#86d1a3,color:#0f3d24
    classDef wait fill:#fdecee,stroke:#f2a7b0,color:#5c1420
    class plan,design,ready owner
    class build,check,fix,rounds,retro,next step
    class draft good
    class park wait
    style you fill:#fffcf5,stroke:#f3dfb5
    style loop fill:#f8f9ff,stroke:#dfe3fb
```

A session also parks when it needs something only you have: a key, a
sign-in, a device, or a choice the plan does not make. The full design,
with every step and rule, is [docs/loop.md](docs/loop.md).

## What runs where

```mermaid
%%{init: {"theme":"base","flowchart":{"curve":"basis","nodeSpacing":34,"rankSpacing":48,"padding":14},"themeVariables":{"fontFamily":"Helvetica, Arial, sans-serif","fontSize":"14px","lineColor":"#8a94a6","primaryColor":"#eef2ff","primaryBorderColor":"#c7d2fe","primaryTextColor":"#1f2937","clusterBkg":"#f8fafc","clusterBorder":"#e2e8f0","edgeLabelBackground":"#ffffff"}}}%%
flowchart TB
    subgraph gh["GitHub"]
        direction LR
        issues("Issues with<br/>the ready label")
        prs("Draft pull requests")
        main("main<br/><small>only you merge</small>")
        prs -.-> main
    end
    subgraph mac["Your Mac"]
        direction LR
        loop("osti loop<br/><small>planned</small>")
        subgraph sandbox["Sandbox, one per worktree"]
            direction TB
            sessions("Builder, reviewer, QA<br/><small>osti guard checks every command</small>")
            outbox[("Outbox")]
            sessions -->|osti write| outbox
        end
        record[("Run record")]
        readers("Cockpit card<br/><small>osti watch, report: planned</small>")
        loop -->|starts| sessions
        outbox -.->|drained at the end| loop
        loop -->|osti write| record --> readers
    end
    issues --> loop
    sessions -->|as ostinato-agent| prs

    classDef step fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef store fill:#f1f5f9,stroke:#cbd5e1,color:#0f172a
    classDef hub fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    classDef good fill:#e8f7ee,stroke:#86d1a3,color:#0f3d24
    class loop,sessions,readers step
    class outbox,record store
    class issues,prs hub
    class main good
    style gh fill:#fffcf5,stroke:#f3dfb5
    style mac fill:#f8fafc,stroke:#e2e8f0
    style sandbox fill:#ffffff,stroke:#c7d2fe,stroke-dasharray:4 3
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
