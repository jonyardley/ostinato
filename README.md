# Ostinato

Ostinato is a small Rust kit for running Claude Code unattended on a
project's GitHub issues. Its one command, `osti`, records what a loop
does, prices each session and guards a session against merging, and
`osti loop` drives them (epic
[#61](https://github.com/jonyardley/ostinato/issues/61)). Anything marked
*planned* below is designed but not built, and links to its issue.

## What you get

You hand the loop issues with an approved plan and it
hands back draft pull requests that already have:

- a test for each "Done looks like" line in the plan;
- a review from an agent that did not write the code;
- a QA run against the real thing;
- green CI on the last commit.

When it is stuck it parks the issue and asks you one question. Every
attempt is recorded and priced, and a retro runs before the draft opens
or before a park after the second fix round.
Today you merge every pull request yourself.

## What is real today

| Part | State |
| --- | --- |
| The run record: `osti write` adds a line and posts the issue note, `osti check` checks the file | Works |
| `osti price`: one session at API prices, subagents included | Works |
| The guard and the sandbox, set up by `osti guard install` | Works |
| Sandboxed sessions with no GitHub token, osti acting as the agent: `osti guard sandbox-settings`, `osti guard probe` | Works, see [docs/guards.md](docs/guards.md) |
| `osti project check`: reads and checks a project's `ostinato/` folder | Works, [#63](https://github.com/jonyardley/ostinato/issues/63) |
| `osti loop`: the worktree, the sessions, the limits, parking | Works, [#64](https://github.com/jonyardley/ostinato/issues/64) |
| The ready rules, and carrying on to the next ready issue | Works, [#65](https://github.com/jonyardley/ostinato/issues/65) |
| The builder, reviewer and QA briefs, with a test for each "Done looks like" line or QA fails the pull request | Works, [#93](https://github.com/jonyardley/ostinato/issues/93) |
| Up to two fix rounds, each a fresh session, then a park | Works, [#71](https://github.com/jonyardley/ostinato/issues/71) |
| The retro before the draft, or before a park after the fix rounds | Works, [#72](https://github.com/jonyardley/ostinato/issues/72) |
| The design step: a chosen mockup for a screen issue | Deferred, [#73](https://github.com/jonyardley/ostinato/issues/73) |
| The risk check, and auto-merge behind it | Deferred, [#75](https://github.com/jonyardley/ostinato/issues/75) |
| An agent PM that drafts plans for you to approve | Planned, [#84](https://github.com/jonyardley/ostinato/issues/84) |
| `osti report`: the weekly trends | Planned, [#4](https://github.com/jonyardley/ostinato/issues/4) |

There are no release tags yet. The first, v0.1.0, is cut at the
milestone run (#66); [docs/milestone-run.md](docs/milestone-run.md) has
the steps.

## What Ostinato brings, what your project brings

```mermaid
flowchart LR
    subgraph osti["Ostinato brings, inside osti"]
        direction TB
        loop("The loop<br/><small>picks, starts, watches, limits</small>")
        roles("The roles<br/><small>builder, reviewer, QA, retro</small>")
        safety("The guard and sandbox")
        record("The run record and pricing")
        loop ~~~ roles ~~~ safety ~~~ record
    end
    subgraph proj["Your project brings"]
        direction TB
        folder("An ostinato/ folder<br/><small>settings, brief, QA how-to, risk policy</small>")
        checks("Its own check command<br/><small>such as just pre-review</small>")
        github("On GitHub<br/><small>an agent account, three labels,<br/>a ruleset on main</small>")
        plans("Issues with a plan")
        folder ~~~ checks ~~~ github ~~~ plans
    end
    proj -->|read from main| osti
    classDef ost fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef you fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    class loop,roles,safety,record ost
    class folder,checks,github,plans you
    style osti fill:#f8f9ff,stroke:#dfe3fb,color:#1e1b4b
    style proj fill:#fffcf5,stroke:#f3dfb5,color:#5b3a00
```

A project writes no agents: the roles' prompts ship inside osti. The
first project is handwritten-daily-notes. Its folder is on its main,
with no `qa.md` yet:

```text
handwritten-daily-notes/
├── ostinato/
│   ├── project.toml   labels, limits, the agent, the osti version range
│   ├── brief.md       its commands, its order of work, where lessons go
│   ├── qa.md          how QA runs the real thing (optional)
│   └── risk.md        which changes wait for you, in plain words
├── justfile           pre-review: the checks a build must pass
└── ...                its code
```

[docs/project-file.md](docs/project-file.md) has every file and key.

## How one issue goes through

```mermaid
flowchart LR
    you("You approve the plan<br/>and add the ready label")
    build("osti builds it<br/>in its own worktree")
    check("Reviewer and QA<br/>check it")
    draft("Draft pull request<br/>for you to merge")
    park("Parked with<br/>one question")
    you --> build --> check --> draft
    check -.->|stuck| park -.->|you answer| you
    classDef owner fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    classDef step fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef good fill:#e8f7ee,stroke:#86d1a3,color:#0f3d24
    classDef wait fill:#fdecee,stroke:#f2a7b0,color:#5c1420
    class you owner
    class build,check step
    class draft good
    class park wait
```

An issue is ready when its plan has "Done looks like", "Files" and "Tests"
sections and you added the ready label after the plan's last edit. Edit
the plan and it needs the label again. Findings go to a fresh builder
session for up to two rounds, then the issue parks.
[docs/loop.md](docs/loop.md) has every step and rule.

## Who does what

```mermaid
flowchart LR
    pm("PM<br/><small>plan: problem, Done looks like,<br/>Files, Tests</small>")
    design("Designer<br/><small>mockups; you pick one</small>")
    lead("Lead<br/><small>picks, briefs, routes,<br/>enforces limits</small>")
    builder("Builder<br/><small>tests first, then code</small>")
    rev("Reviewer<br/><small>reads the diff cold</small>")
    qa("QA<br/><small>runs the real thing</small>")
    retro("Retro<br/><small>sorts the lessons</small>")
    pr("Draft pull request")
    pm --> lead --> builder
    pm -.->|screen issues| design --> lead
    builder --> rev --> qa
    rev & qa -.->|findings| builder
    qa --> retro --> pr
    retro -.->|product lessons| docs[("Your docs")]
    retro -.->|loop lessons| rules[("Ostinato's rules")]
    classDef you fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    classDef ost fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef prog fill:#bccbf2,stroke:#4f6bc4,color:#14213d
    classDef out fill:#e8f7ee,stroke:#86d1a3,color:#0f3d24
    class pm,design you
    class lead prog
    class builder,rev,qa,retro ost
    class pr,docs,rules out
```

Yellow is you, the darker blue is osti itself, the pale blue boxes are
agents whose prompts ship in osti, and green is what comes out.

- **PM and designer: you.** You write or approve the plan, pick a mockup
  for a screen issue and add the ready label. An agent PM that drafts
  plans for you to approve is planned
  ([#84](https://github.com/jonyardley/ostinato/issues/84)).
- **Lead: osti.** A program with fixed rules, not an agent. It picks the
  issue, briefs each role, enforces the limits, opens the draft pull
  request and writes the record.
- **Builder.** Writes a test for each "Done looks like" line, then the
  code, and ends with a hand-over note.
- **Reviewer.** Reads the diff for correctness. It did not write it.
- **QA.** Runs the real thing against each "Done looks like" line.
- **Retro.** Sorts the attempt's lessons by kind.

The reviewer and QA are separate sessions because they answer different
questions. The reviewer sees the code without the builder's reasoning, so
it judges what is written. QA never sees the diff, so it tests what the
thing does.

## What each agent is given

Each role is a fresh session, given only what its job needs, as files.
osti fills a fixed brief for each role; no agent writes another's brief.

| Role | Given | Not given |
| --- | --- | --- |
| Builder | The plan, the project's `brief.md` and lessons docs, the files the plan names, the checks command | |
| Reviewer | The diff, the plan, the builder's hand-over note | The builder's reasoning |
| QA | The "Done looks like" lines, `ostinato/qa.md`, the running build, the chosen mockup | The diff |
| Fix round, a fresh builder session each round | The plan, all the findings, the current diff | The old chat |
| Retro | The plan, every round's findings, how the attempt ended | |

The builder ends with a hand-over note: what it built, what it skipped
and why, where the logic lives, the riskiest spot, how to run it, and a
lessons line.

## How it gets better

A retro before each draft, or each park after the fix rounds, sorts the
attempt's lessons by kind:

- lessons about your product go into your project's docs, in the same
  pull request as the code;
- lessons about the loop come to Ostinato as their own small pull
  request, for you to approve;
- a finding seen twice becomes a lint or a test.

A weekly tidy prunes stale lessons (planned,
[#76](https://github.com/jonyardley/ostinato/issues/76)), and the weekly
report shows whether it is working: fewer pull requests sent back, fewer
corrections from you, a lower cost per merge.

## When it stops

A session parks when it needs something only you have (a key, a sign-in,
a device), when the plan does not say, or when it is stuck twice. The
issue gets the needs-owner label and one plain question, and the loop
takes the next ready issue. Answer, add the ready label again, and the
loop picks it back up.

A park that every later issue would meet too ends the run instead: a
permission prompt, a sandbox request, a session that failed or vanished,
a worktree osti could not make, or a decision every draft would need.
The run record names the park that stopped it.

A limit stops the whole run: 3 hours in one session, 45 minutes of
silence, 3 issues, $150 of spend in 24 hours at API prices, or the
subscription's usage limit. A project can change the first four in
`[limits]` in `project.toml`.

## Why you can leave it running

```mermaid
flowchart LR
    issues("GitHub issues")
    loop("osti loop")
    sessions("Claude Code sessions<br/><small>sandboxed and guarded</small>")
    prs("Draft pull requests")
    record[("Run record<br/><small>on your Mac</small>")]
    issues --> loop --> sessions --> prs
    loop --> record
    classDef hub fill:#fff7e6,stroke:#f5c46b,color:#5b3a00
    classDef step fill:#eef2ff,stroke:#c7d2fe,color:#1e1b4b
    classDef store fill:#f1f5f9,stroke:#cbd5e1,color:#0f172a
    classDef good fill:#e8f7ee,stroke:#86d1a3,color:#0f3d24
    class issues hub
    class loop,sessions step
    class record store
    class prs good
```

- The guard refuses a session that tries to merge, mark a pull request
  ready or push to main. This works today.
- The sandbox keeps a session away from your logins and keys. This works
  today too, and [docs/guards.md](docs/guards.md) says what it does not
  cover.
- Sessions act on GitHub as an agent account, and your ruleset on main
  stops that account merging or pushing there.
- The loop reads `ostinato/` from main, never the worktree, so a
  session cannot change its own rules.

The loop itself never merges. [docs/loop.md](docs/loop.md), Risk, has the
design for letting GitHub merge a pull request that passes a risk check.

The run record is one file per project on your Mac, never in a repo
([docs/record-format.md](docs/record-format.md)). A sandboxed session
cannot write it, so its stage, draft and parked lines wait in an outbox
in its worktree until the loop adds them as the attempt ends. osti
comments on the issue, as the agent, when it parks it, stops part way or
finds it not ready, and closes it with a comment once its loop pull
request has merged.

## What it costs

`osti price` prices a session from its transcript at API prices,
subagents included. On a subscription that figure is a weight, not a
bill. `osti write` puts each attempt's cost in the run record, and the
loop's 24 hour limit reads it from there.

## Setting up a project

A project supplies one folder, `ostinato/`, at its root.

1. Add `ostinato/project.toml` (settings, labels, limits, the osti version
   range) and `ostinato/brief.md` (the project's commands and order of
   work). Add `ostinato/risk.md`, the risk policy, before any auto-merge.
2. Install osti at a version the project names: download that release's
   archive for your machine, check it with `gh attestation verify`, and
   unpack `osti` onto your PATH. Never install from the latest release.
   [docs/project-file.md, Pinning](docs/project-file.md#pinning) has the
   commands, and the `cargo install` line to build from source instead.
   The first tag, v0.1.0, is still cut at the milestone run (#66); until
   then, run `just install` in a clone of this repo.
3. Give the loop the agent account, `ostinato-agent`, with its token in
   the Keychain under the service and account `project.toml` names. osti
   reads it outside every session; sessions get no token.
   `osti guard probe --worktree PATH` confirms that a session there holds
   no token and that the agent account can push.
4. Create the labels: ready, needs-owner and in-flight, or the names in
   `[labels]`.
5. Protect main with a ruleset that needs one approving review and gives
   the agent account's role no bypass, so it cannot merge or push there.
6. Set `OSTINATO_CLAUDE` to the absolute path of the claude program
   itself before `osti loop`. osti refuses a relative path and a script or
   shell shim (a file starting `#!`), such as a terminal app's wrapper on
   PATH; a symlink to the real program passes. Unset, osti names the
   variable in its error. Keep `CLAUDE_CONFIG_DIR` the same for osti and
   the session, or osti cannot find the session's transcript
   ([docs/loop.md](docs/loop.md), The claude program and its sessions).
   [docs/loop.md, First run](docs/loop.md#first-run) lists every variable a
   first run needs and the steps for `osti guard probe`.

## Using it

| Command | What it does | State |
| --- | --- | --- |
| `osti loop` | Runs the loop on the project's ready issues, from its main checkout; `--issue N` builds that one | Works |
| `osti loop stop` | Stops the loop once the current attempt ends | Not built; Ctrl-C stops the session and ends the attempt in the record |
| `osti check` | Checks a run record against the format | Works |
| `osti price` | Prices one Claude Code session at API prices, subagents included | Works |
| `osti write` | Adds a line to the run record and posts the issue note; for loop authors | Works |
| `osti guard` | The hook each session runs before a command; `osti guard install` sets it up ([docs/guards.md](docs/guards.md)) | Works |
| `osti guard sandbox-settings`, `osti guard probe` | Prints the settings a loop starts each session with, and checks before a run that a session started with them holds no GitHub token and cannot reach GitHub's API, and that the agent can push ([docs/guards.md](docs/guards.md)) | Works |
| `osti project check` | Checks a project's `ostinato/` folder, in its own CI | Works |
| `osti report` | The weekly trends across the run records | Planned, [#4](https://github.com/jonyardley/ostinato/issues/4) |

`osti <command> --help` gives each command's options.

## Developing Ostinato

You need Rust (rustup installs the version in `rust-toolchain.toml`),
[just](https://github.com/casey/just), cargo-deny and gitleaks.

```sh
just install-hooks   # once per clone, from main: installs both hooks outside the checkout
just check           # everything CI runs
just pre-review      # the same, before a pull request's review
just install         # puts osti on your PATH
```

Work is split into lanes, and each lane edits only the files its issue or
plan names. [docs/plan.md](docs/plan.md) has the lanes and the map of who
owns which files, and [CLAUDE.md](CLAUDE.md) has the rules.

Where the docs live:

- [docs/loop.md](docs/loop.md): how the loop works;
- [docs/project-file.md](docs/project-file.md): what a project supplies;
- [docs/decisions.md](docs/decisions.md): every decision;
- [docs/record-format.md](docs/record-format.md): the run record;
- [docs/guards.md](docs/guards.md): the guard and the sandbox;
- [docs/milestone-run.md](docs/milestone-run.md): the first milestone run;
- [docs/repo-hooks.md](docs/repo-hooks.md): this repo's own hooks.

## Licence

MIT, see [LICENSE](LICENSE).
