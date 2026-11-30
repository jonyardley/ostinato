#!/bin/sh
# `just install-hooks`: installs both repository hooks outside every
# checkout, under ~/.local/share/ostinato, where a sandboxed session cannot
# write. The ready hook in .claude/settings.json runs the tool from bin/,
# and git runs the pre-commit hook from hooks/. Run it in a terminal from
# the main checkout on main, since what it installs is trusted from then on.
set -eu

share="$HOME/.local/share/ostinato"
hooks="$share/hooks"
root=$(git rev-parse --show-toplevel)
cd "$root"

cargo install --quiet --locked --force --path crates/repo-tools --root "$share"

mkdir -p "$hooks"
cp scripts/hooks/pre-commit "$hooks/pre-commit.new"
chmod 755 "$hooks/pre-commit.new"
mv -f "$hooks/pre-commit.new" "$hooks/pre-commit"

git config core.hooksPath "$hooks"
echo "install-hooks: the ready hook is $share/bin/ostinato-repo-tools and git's hooks folder is $hooks."
