#!/usr/bin/env python3
"""Claude Code PreToolUse hook for Bash, set in .claude/settings.json.

Before an agent's `gh pr ready` on an Ostinato pull request, it reads the
PR's live description and refuses the call while "## Look at" or "## Review"
is empty or a placeholder, by the same rules as scripts/pr_body.py. CI skips
that check on drafts, so this is where an unfinished description is caught.
`gh pr ready --undo` goes back to draft and always passes. Pull requests in
other repos are left alone.

Exit 2 refuses the call, with the reason on standard error; exit 0 lets it
through. It fails closed: an event or command it cannot read, or a
description it cannot fetch, is refused.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from pr_body import body_message, fetch_body  # noqa: E402

REFUSE = 2
SEPARATORS = {";", "&&", "||", "|", "&", "\n"}
REPO_FLAGS = {"-R", "--repo"}
THIS_REPO = re.compile(r"(?:^|/)ostinato$", re.IGNORECASE)
LOOSE_READY = re.compile(r"\bgh\b.*\bpr\s+ready\b", re.DOTALL)
THIS_REPO_PR = re.compile(r"/ostinato/pull/\d+", re.IGNORECASE)


class ReadyCall:
    """A `gh pr ready` the command runs: which PR, in which repo, where."""

    def __init__(self, pr: str | None, repo: str | None, cwd: str | None):
        self.pr = pr
        self.repo = repo
        self.cwd = cwd


def _segments(command: str) -> list[list[str]]:
    """The command's words, split into simple commands at shell separators.
    Quoted text stays one word, so a quoted body that mentions
    `; gh pr ready` is not read as a command. Raises ValueError on a
    command shlex cannot read, such as an unclosed quote."""
    lexer = shlex.shlex(command, posix=True, punctuation_chars=";&|")
    lexer.whitespace_split = True
    lexer.commenters = ""
    segments: list[list[str]] = [[]]
    for word in lexer:
        if word in SEPARATORS:
            segments.append([])
        else:
            segments[-1].append(word)
    return [s for s in segments if s]


def _repo_flag(words: list[str]) -> str | None:
    for i, word in enumerate(words):
        if word.startswith("--repo="):
            return word[len("--repo=") :]
        if word in REPO_FLAGS and i + 1 < len(words):
            return words[i + 1]
    return None


def _ready_in(words: list[str], cwd: str | None) -> ReadyCall | None:
    """The `gh pr ready` this simple command runs, or None."""
    gh = next(
        (i for i, w in enumerate(words) if w == "gh" or w.endswith("/gh")), None
    )
    if gh is None:
        return None
    rest = words[gh + 1 :]
    pr_at = next((i for i, w in enumerate(rest) if w == "pr"), None)
    if pr_at is None or pr_at + 1 >= len(rest) or rest[pr_at + 1] != "ready":
        return None
    own = [w for w in rest[pr_at + 2 :] if not re.match(r"^\d*[<>]", w)]
    if "--undo" in own:
        return None
    pr = next(
        (
            w
            for i, w in enumerate(own)
            if not w.startswith("-") and (i == 0 or own[i - 1] not in REPO_FLAGS)
        ),
        None,
    )
    env_repo = next(
        (w[len("GH_REPO=") :] for w in words[:gh] if w.startswith("GH_REPO=")), None
    )
    repo = _repo_flag(own) or _repo_flag(rest[:pr_at]) or env_repo
    return ReadyCall(pr, repo, cwd)


def ready_call(event: object) -> ReadyCall | None:
    """The `gh pr ready` a Bash event would run, or None when it runs none.
    The directory is the event's cwd, moved by any `cd` earlier on."""
    if not isinstance(event, dict) or event.get("tool_name") != "Bash":
        return None
    tool_input = event.get("tool_input")
    command = tool_input.get("command") if isinstance(tool_input, dict) else None
    if not isinstance(command, str):
        raise ValueError("the Bash event has no command")
    if "ready" not in command:
        return None
    cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else None
    try:
        segments = _segments(command)
    except ValueError:
        # shlex cannot read it, often an apostrophe in a heredoc. Let it
        # through only when nothing in it could be `gh ... pr ready`.
        if LOOSE_READY.search(command):
            raise
        return None
    for words in segments:
        if words[0] == "cd" and len(words) == 2:
            target = os.path.expanduser(words[1])
            cwd = target if os.path.isabs(target) else (
                os.path.join(cwd, target) if cwd else None
            )
            continue
        call = _ready_in(words, cwd)
        if call:
            return call
    return None


def is_ours(call: ReadyCall) -> bool:
    """True when the call readies an Ostinato PR: by its URL, its repo flag,
    or failing both the project this hook is set for."""
    if call.pr and re.match(r"^https?://", call.pr):
        return bool(THIS_REPO_PR.search(call.pr))
    if call.repo:
        return bool(THIS_REPO.search(call.repo))
    return True


def decide(event: object) -> tuple[int, str | None]:
    """The exit code and the reason to print."""
    call = ready_call(event)
    if call is None or not is_ours(call):
        return 0, None
    try:
        body = fetch_body(call.pr, call.cwd, call.repo)
    except RuntimeError as err:
        return REFUSE, (
            "Blocked by scripts/hooks/guard_ready.py: could not read the PR "
            f"description. {err}"
        )
    message = body_message(body)
    if message is None:
        return 0, None
    return REFUSE, (
        f"Blocked by scripts/hooks/guard_ready.py: {message} "
        "Then run `gh pr ready` again."
    )


def main() -> int:
    try:
        code, reason = decide(json.load(sys.stdin))
    except Exception as err:  # fail closed on anything unexpected
        code, reason = REFUSE, (
            "Blocked: scripts/hooks/guard_ready.py failed, so the command is "
            f"refused. {err}"
        )
    if reason:
        print(reason, file=sys.stderr)
    return code


if __name__ == "__main__":
    sys.exit(main())
