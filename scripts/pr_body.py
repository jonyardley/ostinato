#!/usr/bin/env python3
"""Checks that a pull request's description fills in "## Look at" and
"## Review".

"Look at" says what a reviewer should check by hand; "Review" records the
code review before the owner's. A section counts as filled only when it has
at least one content line: a line that is not a sub-heading, a code fence,
punctuation alone, or a placeholder. A placeholder is a line such as
"Pending.", "TBD" or "Review pending", or any line that starts with
pending, not run, to be done, tbd or todo, so "Pending review by Opus" and
"Not run yet" hold a section's place without filling it. HTML comments and
the Claude Code attribution footer are ignored, and headings inside code
fences do not end a section. The same shape as the Cockpit's PR description
check.

Three ways to run it:
  in CI, it reads the event GitHub hands the job (GITHUB_EVENT_PATH);
  by hand, `python3 scripts/pr_body.py [PR]` checks the live description;
  scripts/hooks/guard_ready.py imports it before `gh pr ready`.
Exit 0 passes, 1 fails with the reason on standard error.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

REQUIRED = ("Look at", "Review")

FOOTER = re.compile(r"^🤖 Generated with \[Claude Code\]\(.*\)\s*$")
COMMENT = re.compile(r"<!--.*?-->", re.DOTALL)
FENCE = re.compile(r"^\s*(```|~~~)")
SUB_HEADING = re.compile(r"^\s*#{1,6}\s")

# Words that hold a section's place until the real text arrives, as their
# letters only, so "To do", "to-do" and "T.B.D." all match. Matched against
# whole lines, so real text that mentions one still counts.
PLACEHOLDERS = {
    "pending",
    "tbd",
    "tbc",
    "todo",
    "wip",
    "reviewpending",
    "pendingreview",
    "notyet",
    "notrun",
    "notrunyet",
    "tobedone",
}

# A line that opens with one of these is a placeholder whatever follows, so
# "Pending: high level code review" does not count as a review. Leading list
# markers, quotes, emphasis and numbering are stripped first.
PLACEHOLDER_START = re.compile(
    r"^(?:pending|not\s+run|to\s+be\s+done|tbd|to\s*-?\s*do)\b", re.IGNORECASE
)
LEADING_MARKUP = re.compile(r"^[\s\d\-*+>#.()\[\]_`~|:]*")


def _letters(line: str) -> str:
    return "".join(ch for ch in line if ch.isalpha()).lower()


def is_placeholder_line(line: str) -> bool:
    """True when the line only holds a section's place."""
    if _letters(line) in PLACEHOLDERS:
        return True
    return bool(PLACEHOLDER_START.match(LEADING_MARKUP.sub("", line)))


def is_content_line(line: str, fenced: bool = False) -> bool:
    """True when the line says something: not a fence, punctuation alone or
    a placeholder, and outside a code fence not a sub-heading either."""
    if FENCE.match(line) or (not fenced and SUB_HEADING.match(line)):
        return False
    if not any(ch.isalnum() for ch in line):
        return False
    return not is_placeholder_line(line)


def is_filled(text: str) -> bool:
    """True when a section's text has at least one content line."""
    fenced = False
    for line in text.split("\n"):
        if FENCE.match(line):
            fenced = not fenced
        elif is_content_line(line, fenced):
            return True
    return False


def _lines(body: str) -> list[tuple[str, bool]]:
    """The body's lines with comments and the footer gone, each flagged when
    it is a real "## " heading rather than one inside a fence."""
    fenced = False
    out = []
    for text in COMMENT.sub("", body).split("\n"):
        if FOOTER.match(text):
            continue
        if FENCE.match(text):
            fenced = not fenced
        out.append((text, not fenced and text.startswith("## ")))
    return out


def missing_sections(body: str) -> list[str]:
    """The required sections that are absent, empty or only placeholders."""
    lines = _lines(body)
    missing = []
    for name in REQUIRED:
        at = next(
            (i for i, (t, h) in enumerate(lines) if h and t.strip() == f"## {name}"),
            None,
        )
        if at is None:
            missing.append(name)
            continue
        rest = lines[at + 1 :]
        end = next((i for i, (_, h) in enumerate(rest) if h), len(rest))
        text = "\n".join(t for t, _ in rest[:end])
        if not is_filled(text):
            missing.append(name)
    return missing


def body_message(body: str) -> str | None:
    """The message to fail with, or None to pass."""
    missing = missing_sections(body)
    if not missing:
        return None
    names = " and ".join(f'"## {m}"' for m in missing)
    noun = "section" if len(missing) == 1 else "sections"
    return f"pr-body: fill in the PR description's {names} {noun}."


def check_event(event: object) -> str | None:
    """The same for a pull_request event; an odd payload fails cleanly."""
    pr = event.get("pull_request") if isinstance(event, dict) else None
    body = pr.get("body") if isinstance(pr, dict) else None
    return body_message(body if isinstance(body, str) else "")


def fetch_body(
    pr: str | None, cwd: str | None = None, repo: str | None = None
) -> str:
    """The PR's live description through gh. Raises RuntimeError when it
    cannot be read; capped at 20 seconds so a stalled gh fails here."""
    args = ["gh", "pr", "view"]
    if pr:
        args.append(pr)
    if repo:
        args += ["-R", repo]
    args += ["--json", "body", "--jq", ".body"]
    try:
        result = subprocess.run(
            args, cwd=cwd, capture_output=True, text=True, timeout=20, check=False
        )
    except (OSError, subprocess.TimeoutExpired) as err:
        raise RuntimeError(str(err)) from err
    if result.returncode != 0:
        raise RuntimeError(
            result.stderr.strip() or f"gh exited {result.returncode}"
        )
    return result.stdout


def main(argv: list[str]) -> int:
    path = os.environ.get("GITHUB_EVENT_PATH")
    if path:
        with open(path, encoding="utf-8") as f:
            message = check_event(json.load(f))
    else:
        try:
            body = fetch_body(argv[1] if len(argv) > 1 else None)
        except RuntimeError as err:
            print(f"pr-body: could not read the PR description. {err}", file=sys.stderr)
            return 1
        message = body_message(body)
    if message:
        print(message, file=sys.stderr)
        return 1
    if not path:
        print("pr-body: both required sections are filled in.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
