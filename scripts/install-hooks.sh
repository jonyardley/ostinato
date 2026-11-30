#!/bin/sh
# `just install-hooks`: installs both repository hooks outside every
# checkout, under ~/.local/share/ostinato, where a sandboxed session cannot
# write. The ready hook in .claude/settings.json runs the tool from bin/,
# and git runs the pre-commit hook from hooks/. What it installs is trusted
# from then on, so it refuses unless the checkout is main, matches
# origin/main and has a clean tree. git's hooks path is set per clone.
set -eu

share="$HOME/.local/share/ostinato"
hooks="$share/hooks"
root=$(git rev-parse --show-toplevel)
cd "$root"

refuse() {
  echo "install-hooks: $1 What it installs runs outside the sandbox from then on, so it installs only a clean main that matches origin/main. Nothing was installed." >&2
  exit 1
}

branch=$(git symbolic-ref --quiet --short HEAD || true)
[ "$branch" = main ] || refuse "the checkout is on ${branch:-a detached HEAD}, not main."
git fetch --quiet origin main || refuse "could not fetch origin/main."
[ "$(git rev-parse HEAD)" = "$(git rev-parse refs/remotes/origin/main)" ] ||
  refuse "main does not match origin/main; pull or push first."
[ -z "$(git status --porcelain)" ] || refuse "the tree has uncommitted or untracked changes."

cargo install --quiet --locked --force --path crates/repo-tools --root "$share"

mkdir -p "$hooks"
cp scripts/hooks/pre-commit "$hooks/pre-commit.new"
chmod 755 "$hooks/pre-commit.new"
mv -f "$hooks/pre-commit.new" "$hooks/pre-commit"

git config core.hooksPath "$hooks"
echo "install-hooks: the ready hook is $share/bin/ostinato-repo-tools and this clone's hooks folder is $hooks. Run it again in each other clone."
