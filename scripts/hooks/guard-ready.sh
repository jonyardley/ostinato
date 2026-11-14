#!/bin/sh
# Claude Code PreToolUse hook for Bash and Monitor, set in
# .claude/settings.json: the gh pr ready hook, `ostinato-repo-tools
# ready-hook` (crates/repo-tools). Not a git hook, though it sits in the
# folder git's hooks path names; git runs only files named after its hooks.
#
# It builds the tool into its own target folder, target/repo-tools, so it
# never waits on a cargo lock another build holds, then runs it on the
# event Claude Code passes on standard input. The build is --locked, so
# it uses exactly the versions Cargo.lock names, and --offline, so it
# never fetches a crate or reaches the network on every command. When the
# build fails, the last good build runs, so a half edited crate does not
# refuse every command, including the cargo command that would fix it.
# With no earlier build and crates not yet downloaded, the offline build
# fails and every command is refused until one build has run; the message
# says how.
#
# It fails closed. Claude Code refuses a command only on exit 2, so every
# failure here exits 2: no project folder, no binary after a failed build,
# and any exit but 0 from the tool, a crash included. The settings entry
# adds `|| exit 2` and onFailure block, for when this file is missing or
# cannot run at all.
set -u

say() {
  printf 'Blocked by scripts/hooks/guard-ready.sh: %s\n' "$1" >&2
}

root=${CLAUDE_PROJECT_DIR:-}
if [ -z "$root" ]; then
  say "CLAUDE_PROJECT_DIR is not set, so the gh pr ready hook cannot run."
  exit 2
fi

target="$root/target/repo-tools"
tool="$target/debug/ostinato-repo-tools"

# From the project folder, so rustup picks the toolchain it names.
if ! log=$(cd "$root" && CARGO_TARGET_DIR="$target" cargo build --quiet --locked --offline -p ostinato-repo-tools 2>&1 </dev/null); then
  if [ ! -x "$tool" ]; then
    say "could not build the gh pr ready hook, so every command is refused until it builds. Fix the build, or run \`cargo fetch --locked && CARGO_TARGET_DIR=target/repo-tools cargo build --locked --offline -p ostinato-repo-tools\` in a terminal (the hook builds offline, so crates must be downloaded first). cargo said:
$log"
    exit 2
  fi
fi

"$tool" ready-hook
code=$?
if [ "$code" -ne 0 ]; then
  if [ "$code" -ne 2 ]; then
    say "the gh pr ready hook failed (exit $code), so the command is refused."
  fi
  exit 2
fi
exit 0
