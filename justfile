# Ostinato's commands. `just check` is the definition of green and CI runs
# exactly this. The pre-commit hook runs `just pre-commit`, the same checks
# made fit for every commit: secrets in what is staged only, and no
# advisory fetch when offline.

# List the recipes.
default:
    @just --list

# Everything a pull request must pass: format, lints, tests, licences and
# advisories, secrets in the whole history, no lint escapes, no .jsonl
# outside fixtures/, and a valid ostinato/ folder.
check: fmt clippy test lints deny secrets jsonl project

# The one command a builder runs before review starts. `just check` already
# is it, so this is an alias.
alias pre-review := check

# What the pre-commit hook runs: the same, except the secret scan looks only
# at what is staged and cargo deny skips advisories when offline.
pre-commit: fmt clippy test lints deny-local secrets-staged jsonl project

# Formatting, checked not applied. `cargo fmt` applies it.
fmt:
    cargo fmt --all --check

# Clippy on every target with warnings denied.
clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# The Rust tests, the repo tools' own included: the PR description
# check, the hook that checks it before an agent marks a PR ready (and its
# wrapper script), and the lint escape check, all in crates/repo-tools.
test:
    cargo test --workspace --locked

# No allow or expect lint attributes, and every crate takes the workspace
# lints.
lints:
    cargo run --quiet --locked -p ostinato-repo-tools -- check-lints

# Licences, advisories, bans and sources.
deny:
    cargo deny --locked check

# cargo deny for a commit: everything when online; offline, licences, bans
# and sources only, since advisories need the database fetch.
deny-local:
    #!/bin/sh
    set -eu
    if curl -fsSI --max-time 5 -o /dev/null https://github.com/rustsec/advisory-db; then
      cargo deny --locked check
    else
      echo "deny-local: offline, so advisories are skipped; CI checks them." >&2
      cargo deny --locked --offline check bans licenses sources
    fi

# Secrets in the whole history and in what is staged.
secrets: secrets-history secrets-staged

secrets-history:
    gitleaks git --no-banner --redact .

secrets-staged:
    gitleaks git --pre-commit --staged --no-banner --redact .

# No run records or transcripts outside fixtures/.
jsonl:
    sh scripts/check-jsonl.sh

# This repo's own ostinato/ folder, as it is on disk, checked by the osti
# built from this checkout.
project:
    cargo run --quiet --locked -p ostinato-cli -- project check --working-tree

# Checks a pull request's description by hand, before `gh pr ready`.
pr-body pr="":
    cargo run --quiet --locked -p ostinato-repo-tools -- pr-body {{pr}}

# Builds osti and puts it on your PATH.
install:
    cargo install --locked --path crates/cli

# Installs the ready hook's tool and the pre-commit hook under
# ~/.local/share/ostinato, outside every checkout, and points git there.
# Run it once per clone from the main checkout on a clean main that
# matches origin/main, and again when the hook's version goes up. docs/repo-hooks.md has the detail.
install-hooks:
    sh scripts/install-hooks.sh
