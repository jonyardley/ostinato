#!/usr/bin/env python3
"""Tests for the PR description check and the gh pr ready hook. Run by
`just check` as `python3 -m unittest discover -s scripts -p 'test_*.py'`."""

from __future__ import annotations

import os
import sys
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "hooks"))

import guard_ready  # noqa: E402
import pr_body  # noqa: E402

FOOTER = "🤖 Generated with [Claude Code](https://claude.com/claude-code)"
FILLED = f"""## What changed

Stubs.

## Look at

The help text of osti write.

## Review

pending: high level code review by a fresh Opus agent

{FOOTER}
"""


class PrBody(unittest.TestCase):
    def test_filled_sections_pass(self):
        self.assertIsNone(pr_body.body_message(FILLED))

    def test_missing_section_fails(self):
        body = FILLED.replace("## Look at", "## Notes")
        self.assertEqual(pr_body.missing_sections(body), ["Look at"])

    def test_comment_only_section_fails(self):
        body = "## Look at\n\n<!-- Required. -->\n\n## Review\n\nNo findings.\n"
        self.assertEqual(pr_body.missing_sections(body), ["Look at"])

    def test_placeholders_fail(self):
        for word in ("Pending.", "- **TBD**", "> to-do", "(wip)", "Review pending"):
            body = f"## Look at\n\n{word}\n\n## Review\n\nNo findings.\n"
            self.assertEqual(pr_body.missing_sections(body), ["Look at"], word)

    def test_footer_alone_is_empty(self):
        body = f"## Look at\n\nThe help text.\n\n## Review\n\n{FOOTER}\n"
        self.assertEqual(pr_body.missing_sections(body), ["Review"])

    def test_fenced_heading_does_not_end_a_section(self):
        body = "## Look at\n\n```\n## Review\n```\n"
        self.assertEqual(pr_body.missing_sections(body), ["Review"])

    def test_odd_event_fails_cleanly(self):
        self.assertIsNotNone(pr_body.check_event(None))
        self.assertIsNotNone(pr_body.check_event({"pull_request": {"body": None}}))
        self.assertIsNone(pr_body.check_event({"pull_request": {"body": FILLED}}))


def bash(command: str, cwd: str = "/work/ostinato") -> dict:
    return {"tool_name": "Bash", "tool_input": {"command": command}, "cwd": cwd}


class GuardReady(unittest.TestCase):
    def decide(self, event, body=FILLED, error=None):
        def fake_fetch(pr, cwd=None, repo=None):
            if error:
                raise RuntimeError(error)
            return body

        with mock.patch.object(guard_ready, "fetch_body", fake_fetch):
            return guard_ready.decide(event)[0]

    def test_other_commands_pass(self):
        self.assertEqual(self.decide(bash("cargo test"), body=""), 0)
        self.assertEqual(self.decide({"tool_name": "Edit"}, body=""), 0)

    def test_ready_with_filled_body_passes(self):
        self.assertEqual(self.decide(bash("gh pr ready 12")), 0)

    def test_ready_with_empty_review_is_refused(self):
        body = FILLED.replace(
            "pending: high level code review by a fresh Opus agent", "Pending."
        )
        self.assertEqual(self.decide(bash("gh pr ready 12"), body=body), 2)
        self.assertEqual(self.decide(bash("cd x && gh pr ready"), body=body), 2)
        self.assertEqual(self.decide(bash("gh -R jonyardley/ostinato pr ready 1"), body=body), 2)

    def test_undo_passes(self):
        self.assertEqual(self.decide(bash("gh pr ready 12 --undo"), body=""), 0)

    def test_other_repo_passes(self):
        self.assertEqual(self.decide(bash("gh pr ready 3 -R jonyardley/intrada"), body=""), 0)
        url = "https://github.com/jonyardley/intrada/pull/3"
        self.assertEqual(self.decide(bash(f"gh pr ready {url}"), body=""), 0)

    def test_quoted_mention_is_not_a_command(self):
        command = 'git commit -m "then; gh pr ready 12"'
        self.assertEqual(self.decide(bash(command), body=""), 0)

    def test_unreadable_description_is_refused(self):
        self.assertEqual(self.decide(bash("gh pr ready 12"), error="offline"), 2)

    def test_unclosed_quote_without_ready_call_passes(self):
        command = "cat <<'EOF'\nit's already done\nEOF"
        self.assertEqual(self.decide(bash(command), body=""), 0)

    def test_unclosed_quote_with_ready_call_is_refused(self):
        with self.assertRaises(ValueError):
            guard_ready.ready_call(bash("gh pr ready 12 'oops"))


if __name__ == "__main__":
    unittest.main()
