# The project file

What a project supplies to run Ostinato's loop: one folder, `ostinato/`, at
its root. Everything else about the loop lives in Ostinato (docs/loop.md),
and `osti project check` checks the folder (below).

The folder is `ostinato/`, not `.ostinato/`: the guard install already
keeps `.ostinato/` out of git for the outbox.

## The folder

| File | Holds | Required |
| --- | --- | --- |
| `ostinato/project.toml` | Settings, below | Yes |
| `ostinato/brief.md` | The project's part of the session brief: its commands, its order of work, where its lessons go | Yes |
| `ostinato/risk.md` | The risk policy, in the format below | Yes, before any auto-merge |
| `ostinato/qa.md` | How QA runs the real thing, such as a widget or a screenshot command | No |
| `ostinato/sandbox.json` | Extra sandbox paths, domains and services, merged into the block osti writes | No |

## project.toml

The first version:

```toml
osti = "0.1"
project = "jonyardley/handwritten-daily-notes"
owner = "jonyardley"
agent = "ostinato-agent"

[labels]
ready = "ready"
needs_owner = "needs-owner"
in_flight = "in-flight"

[plan]
sections = ["Done looks like", "Files", "Tests"]
screen_paths = ["widget/**", "setup/**"]

[commands]
checks = "just pre-review"
setup = ""

[limits]
spend_24h_usd = 150
session_hours = 3
silence_minutes = 45
issues_per_run = 3

[agent_token]
keychain_service = "ostinato-hdn-loop"
keychain_account = "ostinato-agent"
```

| Key | Holds |
| --- | --- |
| `osti` | The osti versions this project works with, as a version range |
| `project` | The repository, as owner/repo; also the run record's name |
| `owner` | The login whose labels and comments count as the owner's |
| `agent` | The login sessions act as on GitHub |
| `labels.ready` | The label the owner adds to approve a plan |
| `labels.needs_owner` | The label a park adds |
| `labels.in_flight` | The label on an issue the loop is building |
| `plan.sections` | The headings a plan must have, each with something under it; the plan is the issue body today (docs/loop.md, Ready) |
| `plan.screen_paths` | Globs; a plan that names a matching path needs a Design section |
| `commands.checks` | The project's one command a build must pass before review |
| `commands.setup` | Optional. Runs outside the sandbox on a fresh worktree |
| `limits.*` | Optional. Ostinato's defaults otherwise (docs/loop.md, Stopping) |
| `agent_token.*` | The Keychain item holding the agent's token |

## The risk policy

`ostinato/risk.md` has fixed headings, each a list:

- **Waits for the owner.** What a change does, in plain words. For example:
  touches how handwriting or its text is stored, shown, logged or sent;
  sign-in and tokens; secrets; who can see what; deleting data; deploy or
  CI settings; the loop's own rules; a new service or dependency.
- **Large.** The added lines and files over which a change waits.
- **Unsure means wait.** Fixed text: a reviewer that cannot tell gives
  "wait".

A change to anything under `ostinato/` always waits for the owner, whatever
the list says. docs/loop.md, Risk, says how the policy is used.

## Pinning

Ostinato has no release tags yet. The first, `v0.1.0`, is cut at lane 5's
milestone run (#66). A project names the versions it works with in
`osti = "..."`, and `osti loop` refuses to start when the installed osti is
outside that range.

Each release carries a ready-built osti for Apple silicon Macs
(`aarch64-apple-darwin`) and GitHub's Linux machines
(`x86_64-unknown-linux-gnu`), with a GitHub build attestation. Download
the archive for your machine from the version you pin, never from the
latest release, and check the attestation before you unpack it. The check
needs gh signed in, and passes only for an archive that release.yml built
from that version's tag.

```sh
version=vX.Y.Z
target=aarch64-apple-darwin
gh release download "$version" --repo jonyardley/ostinato --pattern "osti-$target.tar.gz"
gh attestation verify "osti-$target.tar.gz" --repo jonyardley/ostinato \
  --cert-identity "https://github.com/jonyardley/ostinato/.github/workflows/release.yml@refs/tags/$version" \
  --deny-self-hosted-runners
tar -xzf "osti-$target.tar.gz" osti
mkdir -p ~/.local/bin
install -m 755 osti ~/.local/bin/osti
```

On Linux, set `target=x86_64-unknown-linux-gnu`. `~/.local/bin` must be on
your PATH.

The archive's `.sha256` file only catches a broken download; the
attestation is the check that the program is ours.

To build from source instead, install the package `ostinato-cli`, which
builds the `osti` command; this needs Rust 1.100:

```sh
cargo install --locked --git https://github.com/jonyardley/ostinato --tag vX.Y.Z ostinato-cli
```

A known limit: the agent account has write access, so it can delete a
release or race the release workflow with one of its own. That spoils the
version number for good, since it cannot be reused. It cannot get a
swapped program accepted while the tag ruleset is on, because only the
owner can create tags, and the attestation check refuses anything
release.yml did not build from the tag. The tag ruleset is what stops a
tag at an unreviewed commit. Without it, the agent could tag a commit on
its own branch, and that commit's release.yml would attest under the
identity the check accepts. So the ruleset must be on before any release
workflow is on main.

## Starting

The project runs `osti loop` in its main checkout; a `just crew` recipe may
wrap it. `osti loop stop` is not built yet; Ctrl-C stops the session and
ends the attempt in the record.

## Read from main

The loop reads `ostinato/` from the default branch on GitHub
(origin/main), never from the worktree, so a session cannot change its own
rules. A value the guard needs during a session, such as the ready label's
name (#56), is written into the session marker at install, which the
session may not edit.

A known limit: crates/project reads `refs/remotes/origin/main` unless
`working_tree` is set, and its git calls do not clear `GIT_` variables,
unlike the loop's reads of untrusted commits. docs/loop.md, Known limits,
says which of them `osti loop` refuses.

## Stable across versions

The builder, reviewer, QA, fix round and retro briefs are compiled into
osti, so the project's command and its files stay the same as osti changes.

## osti project check

`osti project check` checks the folder: the format of each file, the
version range, and the risk policy's headings, and runs in the project's
own CI.

It reads origin/main by default, and `--working-tree` checks the folder as
it is on disk, so the project's CI can check a pull request's own copy.
