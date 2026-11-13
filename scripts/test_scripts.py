#!/usr/bin/env python3
"""Tests for the PR description check, the gh pr ready hook and the lint
escape check. Run by `just check` as
`python3 -m unittest discover -s scripts -p 'test_*.py'`."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "hooks"))

import check_lints  # noqa: E402
import guard_ready  # noqa: E402
import pr_body  # noqa: E402

HOOK = os.path.join(HERE, "hooks", "guard_ready.py")
FOOTER = "🤖 Generated with [Claude Code](https://claude.com/claude-code)"
FILLED = f"""## What changed

Stubs.

## Look at

The help text of osti write.

## Review

Code review high by a fresh Opus agent: two findings, both fixed.

{FOOTER}
"""
EMPTY_REVIEW = FILLED.replace(
    "Code review high by a fresh Opus agent: two findings, both fixed.",
    "pending: high level code review by a fresh Opus agent",
)
OURS = ["https://github.com/jonyardley/ostinato.git"]
INTRADA = ["git@github.com:jonyardley/intrada.git"]


def section(text: str) -> str:
    return f"## Look at\n\n{text}\n\n## Review\n\nNo findings.\n"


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
            self.assertEqual(pr_body.missing_sections(section(word)), ["Look at"], word)

    def test_pending_text_is_not_filled(self):
        for text in (
            "pending: high level code review by a fresh Opus agent",
            "Pending review by Opus",
            "Not run yet",
            "To be done",
            "TODO: write this",
            "TBD once CI is green",
            "- [ ] Pending",
            "1. pending",
            "**Not run** until the lane lands",
            "-",
            "...",
            "---",
            "### A sub-heading\n\n```\n```",
            "Pending.\n\n- TBD\n\n...",
        ):
            self.assertEqual(pr_body.missing_sections(section(text)), ["Look at"], text)

    def test_this_prs_own_old_review_text_fails(self):
        self.assertEqual(pr_body.missing_sections(EMPTY_REVIEW), ["Review"])

    def test_real_text_passes(self):
        for text in (
            "No findings.",
            "Nothing to run by hand.",
            "Run `osti write --help` and read the flags.",
            "The review found one pending question, answered in the comments.",
            "To do this by hand, run osti write --help.",
            "Pending.\n\nCode review high: no findings.",
            "```\ncargo run -q -- guard\n```",
        ):
            self.assertEqual(pr_body.missing_sections(section(text)), [], text)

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


def bash(command: str, cwd: str | None = "/work/ostinato") -> dict:
    event = {"tool_name": "Bash", "tool_input": {"command": command}}
    if cwd is not None:
        event["cwd"] = cwd
    return event


class GuardReady(unittest.TestCase):
    """The hook's decisions, with gh and git replaced by fakes."""

    def decide(self, event, body=FILLED, error=None, remotes=None, fetched=None):
        def fake_fetch(pr, cwd=None, repo=None):
            if fetched is not None:
                fetched.append((pr, cwd, repo))
            if error:
                raise RuntimeError(error)
            return body

        def fake_remotes(cwd):
            if remotes is None:
                return OURS
            if isinstance(remotes, Exception):
                raise remotes
            if isinstance(remotes, dict):
                return remotes[cwd]
            return remotes

        with mock.patch.object(guard_ready, "fetch_body", fake_fetch), \
                mock.patch.object(guard_ready, "remote_urls", fake_remotes), \
                mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("GH_REPO", None)
            return guard_ready.decide(event)[0]

    def refused(self, command, **kw):
        kw.setdefault("body", EMPTY_REVIEW)
        return self.decide(bash(command), **kw) == 2

    def passed(self, command, **kw):
        kw.setdefault("body", EMPTY_REVIEW)
        return self.decide(bash(command), **kw) == 0

    # What must still pass.

    def test_other_commands_pass(self):
        for command in (
            "cargo test",
            "ls -la",
            "echo it's high time",
            "git log --oneline | head",
            "cat <<'EOF'\nit's already done, ready or not\nEOF",
            "echo the merge is ready",
        ):
            self.assertTrue(self.passed(command), command)
        self.assertEqual(self.decide({"tool_name": "Edit"}, body=""), 0)

    def test_gh_look_alikes_pass(self):
        for command in (
            "gh pr view 5",
            "gh pr view 5 --json body",
            "gh pr list --state open",
            "gh pr checks 5 --watch",
            "gh pr create --draft --title x --body-file body.md",
            "gh pr merge --help >/dev/null; echo done",
            "gh issue view 1",
            "gh pr view 5 --json isDraft --jq .isDraft | grep -q ready",
            "gh api repos/{owner}/{repo}/pulls/5 --jq .mergeable",
            'git commit -m "then; gh pr ready 12"',
            "git commit -F msg.txt && gh pr view 5",
        ):
            self.assertTrue(self.passed(command), command)

    def test_ready_on_another_repo_passes(self):
        for command in (
            "gh pr ready 3 -R jonyardley/intrada",
            "gh pr ready 3 --repo=jonyardley/intrada",
            "gh pr ready 3 -Rjonyardley/intrada",
            "GH_REPO=jonyardley/intrada gh pr ready 3",
            "gh pr ready https://github.com/jonyardley/intrada/pull/3",
            "gh pr ready 3 -R https://github.com/jonyardley/intrada.git/",
        ):
            self.assertTrue(self.passed(command, body=""), command)

    def test_ready_in_another_repos_directory_passes(self):
        self.assertTrue(self.passed("gh pr ready 3", remotes=INTRADA))
        self.assertTrue(
            self.passed("cd /work/intrada && gh pr ready 3", remotes={"/work/intrada": INTRADA})
        )

    def test_ready_with_filled_body_passes(self):
        self.assertEqual(self.decide(bash("gh pr ready 12")), 0)
        self.assertEqual(self.decide(bash("gh pr ready 12\ngh pr view 12")), 0)

    def test_undo_passes(self):
        self.assertTrue(self.passed("gh pr ready 12 --undo", body=""))
        self.assertTrue(self.passed("gh pr ready 12 --undo=true", body=""))

    # Refusals by the description check.

    def test_ready_with_empty_review_is_refused(self):
        for command in (
            "gh pr ready 12",
            "cd x && gh pr ready",
            "gh -R jonyardley/ostinato pr ready 1",
            "gh pr ready 5 --undo=false",
            "gh pr ready 5 2>/dev/null",
            "gh 2>/dev/null pr ready 5",
            "/opt/homebrew/bin/gh pr ready 5",
            'g"h" pr re\\ady 5',
            "if true; then gh pr ready 5; fi",
            "time gh pr ready 5",
            "gh pr \\\n  ready 5",
            "gh \\\n  pr ready 5",
            "\\\n  gh pr ready 5",
            "g\\\nh pr ready 5",
        ):
            self.assertTrue(self.refused(command), command)

    def test_every_ready_call_is_checked(self):
        bodies = {"3": "", "5": EMPTY_REVIEW}
        fetched = []
        command = "gh pr ready 3 -R jonyardley/intrada && gh pr ready 5"
        with mock.patch.object(
            guard_ready, "fetch_body", lambda pr, cwd=None, repo=None: bodies[pr]
        ), mock.patch.object(guard_ready, "remote_urls", lambda cwd: OURS):
            self.assertEqual(guard_ready.decide(bash(command))[0], 2)
        self.assertTrue(self.refused("gh pr ready 4 --undo; gh pr ready 5"))
        self.assertTrue(self.refused("gh pr view 5 --json body\ngh pr ready 5"))
        self.decide(bash("gh pr ready 1; gh pr ready 2"), fetched=fetched)
        self.assertEqual([pr for pr, _, _ in fetched], ["1", "2"])

    def test_repo_spellings_count_as_ours(self):
        for repo in (
            "jonyardley/ostinato",
            "JonYardley/Ostinato",
            "github.com/jonyardley/ostinato",
            "https://github.com/jonyardley/ostinato",
            "https://github.com/jonyardley/ostinato/",
            "https://github.com/jonyardley/ostinato.git",
            "git@github.com:jonyardley/ostinato.git",
            "ssh://git@github.com/jonyardley/ostinato.git",
            "someone/ostinato/extra/parts",
            "ostinato",
            "",
        ):
            self.assertTrue(self.refused(f"gh pr ready 5 -R '{repo}'"), repo)
        self.assertTrue(
            self.refused("gh pr ready https://GitHub.com/JonYardley/Ostinato/pull/5/")
        )
        self.assertTrue(self.refused("gh pr ready https://example.com/not-a-pr"))

    def test_lookalike_repo_names_are_not_ours(self):
        self.assertFalse(guard_ready._ours(guard_ready.parse_repo("evil/ostinato")))
        self.assertFalse(guard_ready._ours(guard_ready.parse_repo("jonyardley/ostinato-x")))

    def test_repo_from_the_directory(self):
        self.assertTrue(self.refused("gh pr ready 5", remotes=OURS))
        self.assertTrue(self.refused("gh pr ready 5", remotes=INTRADA + OURS))
        self.assertTrue(self.refused("gh pr ready 5", remotes=["/some/local/path"]))
        self.assertTrue(self.refused("gh pr ready 5", remotes=[]))
        self.assertTrue(self.refused("gh pr ready 5", remotes=RuntimeError("not a repo")))
        self.assertTrue(self.refused("cd $DIR && gh pr ready 5", remotes=INTRADA))
        event = bash("gh pr ready 5", cwd=None)
        self.assertEqual(self.decide(event, body="", remotes=INTRADA), 2)

    def test_gh_repo_in_the_command_or_environment_counts(self):
        self.assertTrue(
            self.refused("export GH_REPO=jonyardley/ostinato; gh pr ready 5", remotes=INTRADA)
        )
        with mock.patch.dict(os.environ, {"GH_REPO": "jonyardley/ostinato"}):
            with mock.patch.object(guard_ready, "fetch_body", lambda *a, **k: ""), \
                    mock.patch.object(guard_ready, "remote_urls", lambda cwd: INTRADA):
                self.assertEqual(guard_ready.decide(bash("gh pr ready 5"))[0], 2)

    def test_unreadable_description_is_refused(self):
        self.assertEqual(self.decide(bash("gh pr ready 12"), error="offline"), 2)

    # Refusals because the hook cannot tell what runs.

    def test_wrappers_are_refused(self):
        for command in (
            "bash -c 'gh pr ready 5'",
            "sh -c 'gh pr ready 5'",
            "zsh -c 'gh pr ready 5'",
            "eval 'gh pr ready 5'",
            "eval gh pr ready 5",
            "echo 5 | xargs gh pr ready",
            "echo 5 | xargs -I{} gh pr ready {}",
            "env gh pr ready 5",
            "env GH_REPO=jonyardley/intrada gh pr ready 5",
            "sudo gh pr ready 5",
            "command gh pr ready 5",
            "exec gh pr ready 5",
            "nohup gh pr ready 5",
            "timeout 30 gh pr ready 5",
            "python3 -c \"import os; os.system('gh pr ready 5')\"",
            "python3.12 -c \"import os; os.system('gh pr ready 5')\"",
            "echo 'gh pr ready 5' | sh",
            "bash <<'EOF'\ngh pr ready 5\nEOF",
            "find . -name x -exec gh pr ready 5 \\;",
            "alias r='gh pr ready'",
            "git -c alias.r='!gh pr ready 5' r",
            "function f { gh pr ready 5; }; f",
            "time -p gh pr ready 5",
            "noglob gh pr ready 5",
            "nocorrect gh pr ready 5",
        ):
            self.assertTrue(self.refused(command, body=FILLED), command)

    def test_substitutions_and_subshells_are_refused(self):
        for command in (
            "echo $(gh pr ready 5)",
            'echo "$(gh pr ready 5)"',
            "echo `gh pr ready 5`",
            "(gh pr ready 5)",
            "(cd /work/intrada; gh pr ready 5)",
            "f() { gh pr ready 5; }; f",
            "cat <(gh pr ready 5)",
            "x=$(gh pr ready 5)",
            "gh pr ready $(echo 5)",
            "cat <<EOF\n$(gh pr ready 5)\nEOF",
            "echo ${X:-$(gh pr ready 5)}",
            "echo ${X:-`gh pr ready 5`}",
            'git commit -m "$(cat <<\'EOF\'\nfix gh pr ready\nEOF\n)"',
        ):
            self.assertTrue(self.refused(command, body=FILLED), command)

    def test_variables_and_patterns_in_the_gh_position_are_refused(self):
        for command in (
            "GH=gh; $GH pr ready 5",
            "${GH} pr ready 5",
            "X=g; ${X}h pr ready 5",
            "gh pr $SUB 5",
            "gh $GROUP ready 5",
            "gh pr rea? 5",
            "gh pr {ready,view} 5",
            "gh pr ready $PR",
            "gh pr ready 5 -R $REPO",
            "gh pr ready 5 $FLAGS",
            "=gh pr ready 5",
            "$'\\x67h' pr ready 5",
            "gh pr $'\\x72eady' 5",
            "for n in 5; do gh pr ready $n; done",
        ):
            self.assertTrue(self.refused(command, body=FILLED), command)

    def test_gh_api_ready_and_merge_are_refused(self):
        for command in (
            "gh api graphql -f query='mutation { markPullRequestReadyForReview("
            'input: {pullRequestId: "PR_x"}) { clientMutationId } }\'',
            "gh api graphql -F query=@ready.graphql",
            "gh api graphql --input q.json",
            "gh api -X PUT repos/jonyardley/ostinato/pulls/5/merge",
            "gh api --method PUT repos/{owner}/{repo}/pulls/5/merge",
            "gh api repos/jonyardley/intrada/pulls/3/merge -X PUT",
            "gh api graphql -f query='mutation { mergePullRequest(input: {}) { x } }'",
            "gh api graphql -f query='mutation { enablePullRequestAutoMerge(input: {}) { x } }'",
            "gh api -X PATCH repos/jonyardley/ostinato/pulls/5 -F draft=false",
            'Q=\'markPullRequestReadyForReview\'; gh api graphql -f query="$Q"',
        ):
            self.assertTrue(self.refused(command, body=FILLED), command)

    def test_unreadable_commands_are_refused(self):
        for command in (
            "gh pr ready 12 'oops",
            'gh pr view 5 "oops',
            "echo `gh pr view 5",
            "case x in a) gh pr ready 5;; esac",
            "echo ) gh",
            "X=$(echo ready 'oops",
        ):
            self.assertTrue(self.refused(command, body=FILLED), command)

    def test_unclosed_quote_without_gh_passes(self):
        command = "cat <<EOF\nit's already done\nEOF\necho it's"
        self.assertTrue(self.passed(command, body=""))

    # Inputs the hook cannot read.

    def test_odd_events_are_refused(self):
        for event in ({}, [], None, "gh pr ready 5", 3, {"tool_name": 7},
                      {"tool_name": "Bash"}, {"tool_name": "Bash", "tool_input": []},
                      {"tool_name": "Bash", "tool_input": {"command": 5}}):
            self.assertEqual(self.decide(event), 2, event)

    def test_errors_inside_the_hook_are_refused(self):
        with mock.patch.object(guard_ready, "ready_calls", side_effect=KeyError("x")):
            with mock.patch("sys.stdin") as stdin, mock.patch("sys.stderr"):
                stdin.read.return_value = json.dumps(bash("gh pr ready 5"))
                self.assertEqual(guard_ready.main(), 2)


class GuardReadyProcess(unittest.TestCase):
    """The hook run as Claude Code runs it, checking the real exit codes."""

    def run_hook(self, stdin: str, hook: str = HOOK) -> int:
        env = {k: v for k, v in os.environ.items() if k not in ("PYTHONPATH", "GH_REPO")}
        result = subprocess.run(
            [sys.executable, hook],
            input=stdin,
            capture_output=True,
            text=True,
            env=env,
            timeout=30,
            check=False,
        )
        if result.returncode == 2:
            self.assertIn("guard_ready.py", result.stderr)
        return result.returncode

    def test_unreadable_input_exits_2(self):
        for stdin in ("{}", "[]", "", "not json", "null", '{"tool_name": "Bash"}'):
            self.assertEqual(self.run_hook(stdin), 2, stdin)

    def test_plain_commands_exit_0(self):
        self.assertEqual(self.run_hook(json.dumps(bash("cargo test"))), 0)
        self.assertEqual(self.run_hook(json.dumps({"tool_name": "Edit"})), 0)

    def test_a_broken_import_exits_2(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.mkdir(os.path.join(tmp, "hooks"))
            copy = os.path.join(tmp, "hooks", "guard_ready.py")
            shutil.copy(HOOK, copy)
            self.assertEqual(self.run_hook(json.dumps(bash("cargo test")), copy), 2)
            with open(os.path.join(tmp, "pr_body.py"), "w", encoding="utf-8") as f:
                f.write("this is not python\n")
            self.assertEqual(self.run_hook(json.dumps(bash("cargo test")), copy), 2)


class RemoteUrls(unittest.TestCase):
    """The repo a directory belongs to, from real git repos."""

    def setUp(self):
        # Git hands hooks GIT_DIR and GIT_INDEX_FILE; without this the temp
        # repos below would be the real one.
        patcher = mock.patch.dict(os.environ, {}, clear=False)
        patcher.start()
        self.addCleanup(patcher.stop)
        for name in [n for n in os.environ if n.startswith("GIT_")]:
            del os.environ[name]

    def repo(self, tmp: str, url: str | None) -> str:
        path = os.path.join(tmp, "r")
        os.mkdir(path)
        subprocess.run(["git", "init", "-q", path], check=True)
        if url:
            subprocess.run(["git", "-C", path, "remote", "add", "origin", url], check=True)
        return path

    def test_remotes_are_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = self.repo(tmp, "git@github.com:jonyardley/intrada.git")
            urls = guard_ready.remote_urls(path)
            self.assertEqual(urls[0], "git@github.com:jonyardley/intrada.git")
            call = guard_ready.ReadyCall("5", None, path, [])
            self.assertFalse(guard_ready.is_ours(call))

    def test_no_remote_or_no_repo_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = self.repo(tmp, None)
            with self.assertRaises(guard_ready.Refusal):
                guard_ready.is_ours(guard_ready.ReadyCall("5", None, path, []))
            with self.assertRaises(guard_ready.Refusal):
                guard_ready.is_ours(
                    guard_ready.ReadyCall("5", None, os.path.join(tmp, "missing"), [])
                )


class CheckLints(unittest.TestCase):
    def test_lint_escapes_are_found(self):
        for text in (
            "#[allow(clippy::unwrap_used)]\nfn f() {}",
            "#![allow(dead_code)]",
            "#[expect(clippy::panic)]",
            "#![expect(unused)]",
            "# [ allow (dead_code)]",
            "#[cfg_attr(test, allow(clippy::unwrap_used))]",
            "#[cfg_attr(\n    test,\n    expect(dead_code)\n)]",
        ):
            self.assertTrue(check_lints.lint_escapes(text), text)

    def test_clean_code_passes(self):
        for text in (
            "#[derive(Debug)]\nstruct S;",
            "#[must_use]\nfn f() {}",
            "#[cfg_attr(test, derive(Debug))]",
            "let allowed = true;",
            "#[deny(clippy::unwrap_used)]",
        ):
            self.assertEqual(check_lints.lint_escapes(text), [], text)

    def test_line_numbers(self):
        self.assertEqual(check_lints.lint_escapes("a\nb\n#[allow(x)]\n"), [3])

    def test_crate_manifests(self):
        good = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n"
        self.assertTrue(check_lints.takes_workspace_lints(good))
        for bad in (
            "[package]\nname = \"x\"\n",
            "[lints]\nworkspace = false\n",
            "[lints.clippy]\nunwrap_used = \"allow\"\n",
            "[lints]\nworkspace = true\n\n[lints.rust]\nunsafe_code = \"allow\"\n",
            "[lints]\nworkspace = true\nclippy = {}\n",
            "lints.workspace = true\n[package]\nname = \"x\"\n",
        ):
            self.assertFalse(check_lints.takes_workspace_lints(bad), bad)


if __name__ == "__main__":
    unittest.main()
