#!/usr/bin/env python3
"""Fails when code steps around the workspace lints.

Two ways round them that clippy itself does not catch:
  a lint attribute that allows or expects a lint, in any Rust file, written
  directly or through cfg_attr (clippy's allow_attributes lint catches only
  the plain allow form);
  a crate whose Cargo.toml does not take the workspace lints, with exactly
  `[lints]` and `workspace = true`, which silently drops every denial.

Looks at tracked files and at untracked ones git would pick up, like
scripts/check-jsonl.sh. Run by `just check` and so by CI and the
pre-commit hook. Exit 0 passes, 1 fails with each problem on standard
error.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys

# A lint attribute that allows or expects a lint: `#[allow(`, `#![expect(`
# and the cfg_attr forms, with any spacing, over several lines if need be.
LINT_ESCAPE = re.compile(
    r"#\s*!?\s*\[\s*(?:allow|expect)\s*\("
    r"|#\s*!?\s*\[\s*cfg_attr\s*\([^\]]*?\b(?:allow|expect)\s*\(",
    re.DOTALL,
)
SECTION = re.compile(r"^\s*\[\s*([^\]]+?)\s*\]\s*(?:#.*)?$")
KEY = re.compile(r"^\s*([A-Za-z0-9_.\"'-]+)\s*=\s*(.*?)\s*(?:#.*)?$")


def lint_escapes(text: str) -> list[int]:
    """The line numbers where `text` allows or expects a lint."""
    return [text.count("\n", 0, m.start()) + 1 for m in LINT_ESCAPE.finditer(text)]


def takes_workspace_lints(manifest: str) -> bool:
    """True when the Cargo.toml has a `[lints]` table holding only
    `workspace = true`, and no other lints table or dotted lints key."""
    section = None
    found = False
    for line in manifest.split("\n"):
        heading = SECTION.match(line)
        if heading:
            section = heading.group(1).strip().strip('"')
            if section.startswith("lints."):
                return False
            continue
        key = KEY.match(line)
        if not key:
            continue
        name, value = key.group(1), key.group(2)
        if section is None and name.startswith("lints"):
            return False
        if section == "lints":
            if name != "workspace" or value != "true":
                return False
            found = True
    return found


def _files(pattern: str) -> list[str]:
    out = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", pattern],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return [line for line in out.splitlines() if line and os.path.exists(line)]


def main() -> int:
    root = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    os.chdir(root)
    problems = []
    for path in _files("*.rs"):
        with open(path, encoding="utf-8") as f:
            for line in lint_escapes(f.read()):
                problems.append(
                    f"{path}:{line}: a lint attribute that allows or expects a "
                    "lint. Fix the code instead."
                )
    for path in _files("*Cargo.toml"):
        if path == "Cargo.toml":
            continue  # the workspace itself, which declares the lints
        with open(path, encoding="utf-8") as f:
            if not takes_workspace_lints(f.read()):
                problems.append(
                    f"{path}: needs exactly `[lints]` with `workspace = true`, "
                    "so the workspace lints apply."
                )
    for problem in problems:
        print(f"check-lints: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
