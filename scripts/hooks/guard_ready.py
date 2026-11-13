#!/usr/bin/env python3
"""Claude Code PreToolUse hook for Bash, set in .claude/settings.json.

Before an agent's `gh pr ready` on an Ostinato pull request, it reads the
PR's live description and refuses the call while "## Look at" or "## Review"
is empty or a placeholder, by the same rules as scripts/pr_body.py. CI skips
that check on drafts, so this is where an unfinished description is caught.
`gh pr ready --undo` goes back to draft and always passes. Pull requests in
other repos are left alone.

Exit 2 refuses the call, with the reason on standard error; exit 0 lets it
through. Claude Code blocks only on exit 2, so the hook fails closed: an
event it cannot read, a command it cannot follow, a repo it cannot work out
or a description it cannot fetch is refused, and so is any error of its
own. The one gap is a missing python3, which exits 127 and lets the
command through; CLAUDE.md lists it as a known limit.

How a command is read. A command that mentions a gh word, or mentions ready
or merge and expands anything, is read by a small shell reader that knows
quotes, escapes, comments, redirections, heredocs, `$(...)`, backticks and
subshells, and splits at `;`, `&&`, `||`, `|`, `&` and newlines. Every
`gh pr ready` in it is checked, not only the first. When the command
mentions gh and ready or merge, anything that could hide what runs is
refused rather than guessed at: command substitution, backticks, subshells,
process substitution, a heredoc that expands, a wrapper such as `bash -c`,
`eval`, `xargs`, `env` or `sudo`, gh given as an argument to anything, a
shell function, and a command name built from a variable or a pattern. `gh api` calls that mark a pull request ready
or merge one are refused outright, since which pull request cannot be told
from the call.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

REFUSE = 2
PREFIX = "Blocked by scripts/hooks/guard_ready.py: "

try:
    sys.path.insert(
        0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
    )
    from pr_body import body_message, fetch_body
except Exception as _err:  # fail closed when the shared check cannot load
    IMPORT_ERROR: Exception | None = _err
else:
    IMPORT_ERROR = None

THIS_REPO = ("jonyardley", "ostinato")

# gh as a word of its own, once quotes and backslashes are gone, so g"h"
# and \gh count but "github" and "high" do not.
GH_WORD = re.compile(r"(?<![A-Za-z0-9_.-])gh(?![A-Za-z0-9_-])", re.IGNORECASE)
# Words that make a command worth reading strictly.
STRICT_WORD = re.compile(r"ready|merge", re.IGNORECASE)
ASSIGNMENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*\+?=")
NAME_CHAR = re.compile(r"[A-Za-z0-9_]")
BRACE_LIST = re.compile(r"\{[^{}]*(?:,|\.\.)[^{}]*\}")

# Words that open a compound command; the command proper follows.
LEADING_RESERVED = {
    "!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while",
    "until", "time",
}
# Words that open a line with no command of its own in it.
HEADERS = {"for", "select", "case", "esac", "in", "[", "[[", "test"}
# Commands that run another command, or a script, given as their arguments
# or their input. Matched on the name without any version, so python3.12
# counts as python.
WRAPPERS = {
    "bash", "sh", "zsh", "dash", "ksh", "mksh", "fish", "csh", "tcsh", "yash",
    "busybox", "eval", "exec", "source", ".", "xargs", "env", "sudo", "doas",
    "su", "runuser", "command", "builtin", "nohup", "nice", "ionice",
    "timeout", "gtimeout", "stdbuf", "unbuffer", "watch", "script",
    "parallel", "setsid", "chronic", "caffeinate", "flock", "strace",
    "dtruss", "ltrace", "python", "pypy", "perl", "ruby", "node", "nodejs",
    "deno", "bun", "php", "lua", "tclsh", "osascript", "expect", "ssh",
    "find", "coproc", "npx", "uvx", "pipx", "alias", "trap",
}
# How pflag spells true for a bool flag given as --undo=VALUE.
TRUE_WORDS = {"true", "t", "1"}
SUBSHELL_SEPS = {"|", "|&", "&"}


class Refusal(Exception):
    """The hook refuses the command, saying why."""


class ShellSyntax(Exception):
    """The command is not shell the reader can follow."""


class Word:
    """One shell word after quote removal. `dynamic` marks a word whose
    value the shell computes: a variable, a substitution, a pattern, a brace
    list, ANSI-C quoting or zsh's =cmd."""

    def __init__(self, text: str = "", dynamic: bool = False) -> None:
        self.text = text
        self.dynamic = dynamic


class Simple:
    """One simple command: its words, the separator that ended it, and
    whether it sits inside a substitution or subshell."""

    def __init__(self, nested: bool) -> None:
        self.words: list[Word] = []
        self.nested = nested
        self.sep = ""


class Parsed:
    """Every simple command found, at every depth, and what in the command
    hides what runs."""

    def __init__(self) -> None:
        self.commands: list[Simple] = []
        self.indirect: list[str] = []


class _Reader:
    """A small shell reader: enough of sh, bash and zsh to find every
    command a Bash tool call runs, and to notice what it cannot follow."""

    def __init__(self, src: str, parsed: Parsed, nested: bool) -> None:
        self.src = src
        self.i = 0
        self.parsed = parsed
        self.nested = nested
        self.heredocs: list[tuple[str, bool, bool]] = []

    def peek(self, ahead: int = 0) -> str:
        at = self.i + ahead
        return self.src[at] if at < len(self.src) else ""

    def run(self, stop: str | None = None) -> None:
        """Reads commands until the end, or until an unmatched `stop`."""
        cmd = Simple(self.nested)
        word: Word | None = None

        def end_word() -> None:
            nonlocal word
            if word is not None:
                if BRACE_LIST.search(word.text):
                    word.dynamic = True
                cmd.words.append(word)
                word = None

        def end_cmd(sep: str) -> None:
            nonlocal cmd
            end_word()
            cmd.sep = sep
            if cmd.words:
                self.parsed.commands.append(cmd)
            cmd = Simple(self.nested)

        while self.i < len(self.src):
            c = self.peek()
            if c in " \t\r":
                end_word()
                self.i += 1
            elif c == "\n":
                end_cmd("\n")
                self.i += 1
                self.read_heredocs()
            elif c == "\\" and self.peek(1) == "\n" and word is None:
                self.i += 2  # a line continuation between words
            elif c == "#" and word is None:
                while self.i < len(self.src) and self.peek() != "\n":
                    self.i += 1
            elif c in ";|" or (c == "&" and self.peek(1) != ">"):
                op = c
                self.i += 1
                if self.peek() in ("&", "|", ";"):
                    op += self.peek()
                    self.i += 1
                end_cmd(op)
            elif c in "<>" or c == "&":
                if (
                    c != "&"
                    and word is not None
                    and not word.dynamic
                    and word.text.isdigit()
                ):
                    word = None  # a file descriptor number, as in 2>
                end_word()
                self.redirect()
            elif c == "(":
                end_word()
                self.parsed.indirect.append("a subshell")
                self.i += 1
                self.nest(")")
            elif c == ")":
                if stop == ")":
                    end_cmd(")")
                    self.i += 1
                    return
                raise ShellSyntax("an unmatched )")
            else:
                if word is None:
                    word = Word()
                self.word_part(word)
        if stop is not None:
            raise ShellSyntax(f"no closing {stop}")
        end_cmd("")

    def nest(self, stop: str) -> None:
        """Reads a nested command list up to `stop`; its commands count as
        nested ones."""
        inner = _Reader(self.src, self.parsed, nested=True)
        inner.i = self.i
        inner.run(stop)
        self.i = inner.i

    def word_part(self, word: Word) -> None:
        """Reads one piece of a word: a quoted run, an expansion or one
        plain character."""
        c = self.peek()
        if c == "\\":
            nxt = self.peek(1)
            self.i += 2
            if nxt != "\n":
                word.text += nxt
        elif c == "'":
            end = self.src.find("'", self.i + 1)
            if end < 0:
                raise ShellSyntax("an unclosed single quote")
            word.text += self.src[self.i + 1 : end]
            self.i = end + 1
        elif c == '"':
            self.i += 1
            self.double_quoted(word)
        elif c == "$":
            self.dollar(word, quoted=False)
        elif c == "`":
            self.backtick(word)
        else:
            if c in "*?[" or (c == "=" and word.text == ""):
                # A pattern, or zsh's =cmd, which expands to a path.
                word.dynamic = True
            word.text += c
            self.i += 1

    def double_quoted(self, word: Word) -> None:
        while True:
            if self.i >= len(self.src):
                raise ShellSyntax("an unclosed double quote")
            c = self.peek()
            if c == '"':
                self.i += 1
                return
            if c == "\\":
                nxt = self.peek(1)
                if nxt in ("$", "`", '"', "\\"):
                    word.text += nxt
                elif nxt != "\n":
                    word.text += "\\" + nxt
                self.i += 2
            elif c == "$":
                self.dollar(word, quoted=True)
            elif c == "`":
                self.backtick(word)
            else:
                word.text += c
                self.i += 1

    def dollar(self, word: Word, quoted: bool) -> None:
        nxt = self.peek(1)
        if nxt == "(":
            word.dynamic = True
            self.parsed.indirect.append("command substitution")
            self.i += 2
            self.nest(")")
        elif nxt == "{":
            word.dynamic = True
            depth = 0
            start = self.i
            while self.i < len(self.src):
                ch = self.peek()
                self.i += 1
                if ch == "{":
                    depth += 1
                elif ch == "}":
                    depth -= 1
                    if depth == 0:
                        body = self.src[start : self.i]
                        if "$(" in body or "`" in body:
                            self.parsed.indirect.append("command substitution")
                        return
            raise ShellSyntax("an unclosed ${")
        elif nxt == "'" and not quoted:
            word.dynamic = True  # ANSI-C quoting can spell anything
            self.i += 2
            while True:
                if self.i >= len(self.src):
                    raise ShellSyntax("an unclosed $' quote")
                ch = self.peek()
                self.i += 2 if ch == "\\" else 1
                if ch == "'":
                    return
        elif nxt and (NAME_CHAR.match(nxt) or nxt in "@*#?$!-"):
            word.dynamic = True
            self.i += 2
            if NAME_CHAR.match(nxt) and not nxt.isdigit():
                while self.i < len(self.src) and NAME_CHAR.match(self.peek()):
                    self.i += 1
        else:
            word.text += "$"
            self.i += 1

    def backtick(self, word: Word) -> None:
        word.dynamic = True
        self.parsed.indirect.append("backticks")
        self.i += 1
        inner = ""
        while True:
            if self.i >= len(self.src):
                raise ShellSyntax("an unclosed backtick")
            c = self.peek()
            if c == "\\" and self.peek(1) in ("`", "\\", "$"):
                inner += self.peek(1)
                self.i += 2
                continue
            self.i += 1
            if c == "`":
                break
            inner += c
        _Reader(inner, self.parsed, nested=True).run()

    def redirect(self) -> None:
        """Reads a redirection and its target, which is not a word of the
        command. Heredocs are queued to skip once the line ends."""
        ops = ("&>>", "&>", "<<<", "<<-", "<<", "<>", "<&", ">&", ">>", ">|",
               "<(", ">(", "<", ">")
        op = next((o for o in ops if self.src.startswith(o, self.i)), None)
        if op is None:
            raise ShellSyntax("a stray &")
        self.i += len(op)
        if op in ("<(", ">("):
            self.parsed.indirect.append("process substitution")
            self.nest(")")
            return
        while self.peek() in (" ", "\t"):
            self.i += 1
        target = Word()
        start = self.i
        while self.i < len(self.src) and self.peek() not in " \t\r\n;&|<>()":
            self.word_part(target)
        if self.i == start:
            raise ShellSyntax(f"{op} with no target")
        if op in ("<<", "<<-"):
            quoted = any(q in self.src[start : self.i] for q in "'\"\\")
            self.heredocs.append((target.text, op == "<<-", quoted))

    def read_heredocs(self) -> None:
        """Skips the bodies of the heredocs opened on the line just read. An
        unquoted heredoc expands its body, so a substitution in it counts."""
        for delim, strip_tabs, quoted in self.heredocs:
            body: list[str] = []
            while self.i < len(self.src):
                end = self.src.find("\n", self.i)
                line = self.src[self.i : end if end >= 0 else len(self.src)]
                self.i = end + 1 if end >= 0 else len(self.src)
                if (line.lstrip("\t") if strip_tabs else line) == delim:
                    break
                body.append(line)
            text = "\n".join(body)
            if not quoted and ("$(" in text or "`" in text):
                self.parsed.indirect.append("a heredoc that runs a substitution")
        self.heredocs = []


def parse(command: str) -> Parsed:
    """Every simple command in `command`, at every depth. Raises
    ShellSyntax on shell the reader cannot follow."""
    parsed = Parsed()
    _Reader(command, parsed, nested=False).run()
    return parsed


class ReadyCall:
    """A `gh pr ready` the command runs: which PR, the repo it names if it
    names one, the directory it runs in, and any GH_REPO the command or the
    environment sets."""

    def __init__(
        self,
        pr: str | None,
        repo: str | None,
        cwd: str | None,
        env_repos: list[str],
    ) -> None:
        self.pr = pr
        self.repo = repo
        self.cwd = cwd
        self.env_repos = env_repos


def _base(word: Word) -> str:
    return word.text.rstrip("/").rsplit("/", 1)[-1].lower()


def _gh_args(words: list[Word]) -> tuple[list[Word], list[Word], Word | None]:
    """Splits gh's arguments into positional words, flag words, and the
    value of -R or --repo in any of its spellings."""
    positional: list[Word] = []
    flags: list[Word] = []
    repo: Word | None = None
    i = 0
    only_positional = False
    while i < len(words):
        word = words[i]
        text = word.text
        if only_positional or not text.startswith("-") or text == "-":
            positional.append(word)
        elif text == "--":
            only_positional = True
        elif text in ("-R", "--repo"):
            flags.append(word)
            if i + 1 < len(words):
                repo = words[i + 1]
                i += 1
            else:
                repo = Word("", dynamic=True)
        elif text.startswith("--repo="):
            flags.append(word)
            repo = Word(text[len("--repo=") :], word.dynamic)
        elif text.startswith("-R"):
            flags.append(word)
            repo = Word(text[2:].lstrip("="), word.dynamic)
        else:
            flags.append(word)
        i += 1
    return positional, flags, repo


def _is_undo(flags: list[Word]) -> bool:
    undo = False
    for flag in flags:
        if flag.text == "--undo":
            undo = True
        elif flag.text.startswith("--undo="):
            undo = flag.text[len("--undo=") :].lower() in TRUE_WORDS
    return undo


def _check_api(words: list[Word], strict: bool) -> None:
    """Refuses a gh api call that marks a pull request ready or merges one,
    or whose GraphQL query the hook cannot see."""
    lowered = [w.text.lower() for w in words]
    joined = " ".join(lowered)
    if "markpullrequestreadyforreview" in joined:
        raise Refusal(
            "gh api marks a pull request ready, which skips the description "
            "check. Use `gh pr ready` instead."
        )
    if any(
        name in joined
        for name in ("mergepullrequest", "enablepullrequestautomerge",
                     "enqueuepullrequest")
    ) or any(re.search(r"(?:^|/)pulls/[^/]+/merge/?$", t) for t in lowered):
        raise Refusal("gh api merges a pull request. Agents never merge.")
    if any(re.search(r"(?:^|/)pulls/[^/]+/?$", t) for t in lowered) and any(
        re.search(r"(?:^|=)draft=", t) for t in lowered
    ):
        raise Refusal(
            "gh api changes a pull request's draft state, which skips the "
            "description check. Use `gh pr ready` instead."
        )
    if "graphql" in lowered and any(
        t == "--input" or t.startswith("--input=") or re.search(r"(?:^|=)query=@", t)
        for t in lowered
    ):
        raise Refusal(
            "gh api graphql reads its query from a file, so the hook cannot "
            "see whether it marks a pull request ready. Pass the query inline."
        )
    if strict and any(w.dynamic for w in words):
        raise Refusal(
            "a gh api call in a command that mentions ready or merge uses a "
            "variable or a substitution, so the hook cannot see what it does."
        )


def ready_calls(command: str, cwd: str | None) -> list[ReadyCall]:
    """Every `gh pr ready` the command runs, in order. Raises Refusal when
    the command could run one, or mark ready or merge another way, in a way
    the hook cannot check."""
    plain = re.sub(r"[\"'\\]", "", command.replace("\\\n", ""))
    mentions_gh = bool(GH_WORD.search(plain))
    strict = bool(STRICT_WORD.search(plain))
    expands = "$" in command or "`" in command
    if not mentions_gh and not (strict and expands):
        return []
    try:
        parsed = parse(command)
    except ShellSyntax as err:
        raise Refusal(
            f"could not read the command ({err}), and it could run gh."
        ) from err
    if mentions_gh and strict and parsed.indirect:
        raise Refusal(
            "the command mentions gh and ready or merge and uses "
            f"{parsed.indirect[0]}, so the hook cannot tell what runs. Run gh "
            "directly, and pass long text by file (--body-file, git commit -F)."
        )

    env_repos: list[str] = []
    for cmd in parsed.commands:
        for word in cmd.words:
            if word.text.startswith(("GH_REPO=", "GH_REPO+=")):
                env_repos.append("?" if word.dynamic else word.text.split("=", 1)[1])
    if os.environ.get("GH_REPO"):
        env_repos.append(os.environ["GH_REPO"])

    calls: list[ReadyCall] = []
    where = cwd
    prev_sep = ""
    for cmd in parsed.commands:
        piped = cmd.nested or cmd.sep in SUBSHELL_SEPS or prev_sep in ("|", "|&")
        if not cmd.nested:
            prev_sep = cmd.sep
        words = cmd.words
        i = 0
        prefix_repo: Word | None = None
        while i < len(words):
            text = words[i].text
            if text in LEADING_RESERVED:
                i += 1
            elif ASSIGNMENT.match(text):
                if text.startswith("GH_REPO="):
                    prefix_repo = Word(text[len("GH_REPO=") :], words[i].dynamic)
                i += 1
            else:
                break
        if i >= len(words):
            continue
        head = words[i]
        args = words[i + 1 :]
        if strict and mentions_gh and any(_base(w) == "gh" for w in args):
            raise Refusal(
                f"gh is an argument of {head.text or 'a computed command'} in "
                "a command that mentions ready or merge, so the hook cannot "
                "tell whether it runs. Run gh directly."
            )
        if head.text == "function" and not head.dynamic:
            if strict:
                raise Refusal(
                    "the command defines a shell function and mentions ready "
                    "or merge, so the hook cannot tell what runs."
                )
            continue
        if head.text in HEADERS:
            continue
        if head.dynamic:
            if strict:
                raise Refusal(
                    f"the command name {head.text or '(computed)'} is built "
                    "from a variable, a substitution or a pattern, and the "
                    "command mentions ready or merge."
                )
            continue
        name = _base(head)
        if name in WRAPPERS or re.sub(r"[0-9.]+$", "", name) in WRAPPERS:
            if strict and mentions_gh:
                raise Refusal(
                    f"the command runs something through {head.text} and "
                    "mentions gh and ready or merge, so the hook cannot tell "
                    "what runs. Run gh directly."
                )
            continue
        if name == "git" and strict and any("alias." in w.text for w in args):
            raise Refusal(
                "the command sets a git alias and mentions ready or merge."
            )
        if name in ("cd", "pushd", "popd"):
            if piped:
                continue  # runs in a subshell; the directory does not carry
            if name == "cd" and len(args) == 1 and not args[0].dynamic:
                target = os.path.expanduser(args[0].text)
                if target == "-":
                    where = None
                elif os.path.isabs(target):
                    where = target
                else:
                    where = os.path.join(where, target) if where else None
            else:
                where = None
            continue
        if name != "gh":
            continue

        positional, flags, repo = _gh_args(args)
        if not positional:
            continue
        group = positional[0]
        sub = positional[1] if len(positional) > 1 else None
        if group.dynamic or (sub is not None and sub.dynamic):
            raise Refusal(
                "a gh subcommand is built from a variable, a substitution or a "
                "pattern, so the hook cannot tell what it runs."
            )
        group_name = group.text.lower()
        if group_name == "api":
            _check_api(args, strict)
            continue
        if group_name == "alias" and strict:
            raise Refusal(
                "the command sets a gh alias and mentions ready or merge."
            )
        if group_name != "pr" or sub is None or sub.text.lower() != "ready":
            continue
        if any(w.dynamic for w in args) or (prefix_repo and prefix_repo.dynamic):
            raise Refusal(
                "this `gh pr ready` has a word built from a variable or a "
                "substitution, so the hook cannot tell which pull request."
            )
        if _is_undo(flags):
            continue
        pr = positional[2].text if len(positional) > 2 else None
        named = repo.text if repo else (prefix_repo.text if prefix_repo else None)
        calls.append(ReadyCall(pr, named, where, env_repos))
    return calls


def parse_repo(spec: str) -> tuple[str, str] | None:
    """owner and repo from OWNER/REPO, HOST/OWNER/REPO, a URL or an scp
    style remote, the way gh reads them: scheme, user, trailing slash and
    .git dropped. None when it cannot."""
    text = re.sub(r"^[A-Za-z][A-Za-z0-9+.-]*://", "", spec.strip())
    scp = re.match(r"^[^/@:]+@([^/:]+):(?!\d+/)(.*)$", text)
    if scp:
        text = f"{scp.group(1)}/{scp.group(2)}"
    text = re.sub(r"^[^/@]+@", "", text).rstrip("/")
    if text.lower().endswith(".git"):
        text = text[: -len(".git")].rstrip("/")
    parts = text.split("/")
    if any(not p for p in parts):
        return None
    if len(parts) == 2:
        return parts[0], parts[1]
    if len(parts) == 3:
        return parts[1], parts[2]
    return None


def parse_pr_url(url: str) -> tuple[str, str] | None:
    """owner and repo from a pull request URL; None when it is not one."""
    text = re.sub(r"^[A-Za-z][A-Za-z0-9+.-]*://", "", url.strip())
    text = re.sub(r"^[^/@]+@", "", text)
    parts = text.split("/")
    if len(parts) >= 5 and parts[3].lower() in ("pull", "pulls") and all(parts[:3]):
        return parts[1], parts[2]
    return None


def _ours(found: tuple[str, str] | None) -> bool:
    """True when the repo is Ostinato, or could not be read."""
    if found is None:
        return True
    return (found[0].lower(), found[1].lower()) == THIS_REPO


def remote_urls(cwd: str) -> list[str]:
    """The URLs of the git remotes in `cwd`. Raises RuntimeError when git
    cannot say."""
    try:
        result = subprocess.run(
            ["git", "-C", cwd, "remote", "-v"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as err:
        raise RuntimeError(str(err)) from err
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or f"git exited {result.returncode}")
    return [
        line.split()[1] for line in result.stdout.splitlines() if len(line.split()) >= 2
    ]


def is_ours(call: ReadyCall) -> bool:
    """True when the call readies an Ostinato PR, or might. A URL or a repo
    named with -R, --repo or a GH_REPO prefix decides it; otherwise the
    directory's git remotes do, along with any GH_REPO the command or the
    environment sets. Raises Refusal when the directory's repo cannot be
    worked out."""
    if call.pr and re.match(r"^https?://", call.pr, re.IGNORECASE):
        if _ours(parse_pr_url(call.pr)):
            return True
        return call.repo is not None and _ours(parse_repo(call.repo))
    if call.repo is not None:
        return _ours(parse_repo(call.repo))
    if any(r == "?" or _ours(parse_repo(r)) for r in call.env_repos):
        return True
    if not call.cwd:
        raise Refusal(
            "could not tell which repo this `gh pr ready` is for: no working "
            "directory. Name it with -R owner/repo."
        )
    try:
        urls = remote_urls(call.cwd)
    except RuntimeError as err:
        raise Refusal(
            "could not tell which repo this `gh pr ready` is for "
            f"({err}). Name it with -R owner/repo."
        ) from err
    if not urls:
        raise Refusal(
            "could not tell which repo this `gh pr ready` is for: the "
            "directory has no git remote. Name it with -R owner/repo."
        )
    return any(_ours(parse_repo(url)) for url in urls)


def decide(event: object) -> tuple[int, str | None]:
    """The exit code and the reason to print."""
    if IMPORT_ERROR is not None:
        return REFUSE, f"{PREFIX}could not load scripts/pr_body.py. {IMPORT_ERROR}"
    if not isinstance(event, dict):
        return REFUSE, f"{PREFIX}the hook event is not a JSON object."
    tool = event.get("tool_name")
    if not isinstance(tool, str):
        return REFUSE, f"{PREFIX}the hook event names no tool."
    if tool != "Bash":
        return 0, None
    tool_input = event.get("tool_input")
    command = tool_input.get("command") if isinstance(tool_input, dict) else None
    if not isinstance(command, str):
        return REFUSE, f"{PREFIX}the Bash event has no command."
    cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else None
    try:
        for call in ready_calls(command, cwd):
            if not is_ours(call):
                continue
            try:
                body = fetch_body(call.pr, call.cwd, call.repo)
            except RuntimeError as err:
                return REFUSE, f"{PREFIX}could not read the PR description. {err}"
            message = body_message(body)
            if message is not None:
                return REFUSE, f"{PREFIX}{message} Then run `gh pr ready` again."
    except Refusal as why:
        return REFUSE, f"{PREFIX}{why}"
    return 0, None


def main() -> int:
    try:
        code, reason = decide(json.loads(sys.stdin.read()))
    except Exception as err:  # fail closed on anything unexpected
        code, reason = REFUSE, (
            f"{PREFIX}the hook failed, so the command is refused. {err!r}"
        )
    if reason:
        try:
            print(reason, file=sys.stderr)
        except Exception:  # a closed standard error must not fail open
            pass
    return code


if __name__ == "__main__":
    try:
        EXIT = main()
    except BaseException:  # anything at all refuses
        EXIT = REFUSE
    sys.exit(EXIT)
