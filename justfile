# Ostinato's commands. `just check` is the definition of green and CI runs
# exactly this. The pre-commit hook runs `just pre-commit`, the same checks
# made fit for every commit: secrets in what is staged only, and no
# advisory fetch when offline.

# List the recipes.
default:
    @just --list

# Everything a pull request must pass: format, lints, tests, licences and
# advisories, secrets in the whole history, no lint escapes, and no .jsonl
# outside fixtures/.
check: fmt clippy test scripts-test lints deny secrets jsonl

# What the pre-commit hook runs: the same, except the secret scan looks only
# at what is staged and cargo deny skips advisories when offline.
pre-commit: fmt clippy test scripts-test lints deny-local secrets-staged jsonl

# Formatting, checked not applied. `cargo fmt` applies it.
fmt:
    cargo fmt --all --check

# Clippy on every target with warnings denied.
clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# The Rust tests.
test:
    cargo test --workspace --locked

# The tests for the PR description check, the gh pr ready hook and the lint
# escape check.
scripts-test:
    python3 -m unittest discover -s scripts -p 'test_*.py'

# No allow or expect lint attributes, and every crate takes the workspace
# lints.
lints:
    python3 scripts/check_lints.py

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

# Checks a pull request's description by hand, before `gh pr ready`.
pr-body pr="":
    python3 scripts/pr_body.py {{pr}}

# Builds osti and puts it on your PATH.
install:
    cargo install --locked --path crates/cli

# Points git at scripts/hooks, so every commit runs `just pre-commit` first.
install-hooks:
    git config core.hooksPath scripts/hooks
