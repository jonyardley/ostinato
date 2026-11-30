#!/bin/sh
# `just install-hooks`: installs both repository hooks outside every
# checkout, under ~/.local/share/ostinato, where a sandboxed session cannot
# write. The ready hook in .claude/settings.json runs the tool from bin/,
# and git runs the pre-commit hook from hooks/. What it installs is trusted
# from then on, so it refuses unless it runs in the main checkout, on main,
# matching origin/main with a clean tree. git's hooks path is set per clone.
# It builds in a fresh folder there, stages both copies beside the live ones and
# swaps them in, and the hooks path, only once everything has built.
set -eu

share="$HOME/.local/share/ostinato"
bin="$share/bin"
hooks="$share/hooks"
tool=ostinato-repo-tools
root=$(git rev-parse --show-toplevel)
cd "$root"

refuse() {
  echo "install-hooks: $1 What it installs runs outside the sandbox from then on, so it installs only a clean main that matches origin/main, from the main checkout. Nothing was installed." >&2
  exit 1
}

[ "$(git rev-parse --path-format=absolute --git-dir)" = "$(git rev-parse --path-format=absolute --git-common-dir)" ] ||
  refuse "this is a linked worktree; run it from the main checkout."
branch=$(git symbolic-ref --quiet --short HEAD || true)
[ "$branch" = main ] || refuse "the checkout is on ${branch:-a detached HEAD}, not main."
git fetch --quiet origin main || refuse "could not fetch origin/main."
[ "$(git rev-parse HEAD)" = "$(git rev-parse refs/remotes/origin/main)" ] ||
  refuse "main does not match origin/main; pull or push first."
[ -z "$(git status --porcelain)" ] || refuse "the tree has uncommitted or untracked changes."

failed() {
  echo "install-hooks: $1 Nothing was installed." >&2
  exit 1
}

# The build is trusted, so it stages where a loop session cannot write, never in TMPDIR or /tmp (#123 review).
mkdir -p "$share" && stage=$(mktemp -d "$share/stage.XXXXXX") || failed "could not create a build folder in $share."
trap 'rm -rf "$stage"; rm -f "$bin/$tool.new" "$hooks/pre-commit.new"' EXIT

cargo install --quiet --locked --force --path crates/repo-tools \
  --target-dir "$stage/target" --root "$stage/root" ||
  failed "cargo could not build the tool."
mkdir -p "$bin" "$hooks" || failed "could not create $share."
cp "$stage/root/bin/$tool" "$bin/$tool.new" || failed "the build left no tool to install."
cp scripts/hooks/pre-commit "$hooks/pre-commit.new" || failed "could not copy the pre-commit hook."
chmod 755 "$bin/$tool.new" "$hooks/pre-commit.new" || failed "could not make the copies runnable."

partial() {
  echo "install-hooks: $1 The install stopped part way through; run it again." >&2
  exit 1
}

mv -f "$bin/$tool.new" "$bin/$tool" || failed "could not swap in the tool."
mv -f "$hooks/pre-commit.new" "$hooks/pre-commit" || partial "could not swap in the pre-commit hook."
git config core.hooksPath "$hooks" || partial "could not set git's hooks path."
echo "install-hooks: the ready hook is $bin/$tool and this clone's hooks folder is $hooks. Run it again in each other clone."
