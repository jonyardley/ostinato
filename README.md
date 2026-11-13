# Ostinato

Ostinato records what unattended Claude Code loops do.
A loop and its sessions call one command, `osti`, at each step of a run.
Each call appends one line to a run record kept on the machine, never in a repo.
Views such as the Cockpit card and the weekly report read those records.

## Install

Needs Rust (rustup installs the version in rust-toolchain.toml for you) and
[just](https://github.com/casey/just).

```sh
just install
osti --help
```

To work on it, also install cargo-deny, gitleaks and python3, then run
`just install-hooks` once so every commit runs `just pre-commit`, the
commit sized `just check`.

## Status

In build. Every command is wired up but returns "not built yet" until its
lane lands; see docs/plan.md.
