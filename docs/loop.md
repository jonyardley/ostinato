# The loop

How Ostinato's loop builds a project's ready issues unattended, in Rust
(epic #61). `osti loop` takes each ready issue in turn, and
`osti loop --issue N` builds that one issue; `osti loop stop` is not
built yet.

The behaviour comes from Intrada's crew loop, which left Intrada on 19 Nov
2026 (jonyardley/intrada#2909). Its spec is `specs/crew-loop.md` in Intrada
at the commit before 77c595a (`git show 77c595a^:specs/crew-loop.md`). Where
this page says "the old loop", it means that spec. The path, the caps and
the park codes below come from it; what changed, and why, is said where it
applies.

Decisions behind this page are in docs/decisions.md.

## What the loop is

A command, `osti loop`, run by hand in a project's main checkout. It takes
the project's ready issues one at a time, builds each in its own worktree
and Claude Code session, and leaves either a draft pull request or the
issue parked with one question for the owner. Every step writes a line to
the project's run record (docs/record-format.md).

`osti loop stop` is not built. Ctrl-C, or a kill, stops the session and
ends the attempt in the record before osti exits.

How the loop works lives here. A project supplies only its settings: one
folder, `ostinato/`, at its root. docs/project-file.md is that interface.
The loop is Rust from the start; no shell loop is revived.

## The roles

| Role | Who | Does |
| --- | --- | --- |
| PM and designer | The owner (Jon) | Writes or approves the plan, picks a mockup for a screen issue, adds the ready label |
| Lead | osti itself, a program with fixed rules, not an agent | Picks the issue, makes the worktree, installs the guard, fills each role's brief, starts and watches the sessions, enforces the caps, parks, opens the draft pull request as the agent, writes the record |
| Builder | An agent, in its own session | Builds the plan in the worktree, a test per "Done looks like" line, ends with a hand-over note |
| Reviewer | An agent, in its own session | Reads the diff for correctness; did not write it |
| QA | An agent, in its own session | Runs the real thing and checks each "Done looks like" line. Checking a screen against its chosen mockup is deferred to #73, until the first screen issue |
| Retro | An agent, in its own session after the reviewer and QA | Sorts the slice's lessons by kind (see Learning) |
| Docs tidy | A weekly session | Prunes stale lessons |
| Reporter | `osti report`, planned | The weekly trends from the run records (#4) |

The builder, reviewer, QA and retro prompts ship in osti, so a project
writes no agents. An agent PM that drafts plans for the owner to approve is
planned (#84); until then the owner writes or approves every plan.

## One issue's path

One build at a time. For each issue:

1. **Plan.** The owner approves a plan with its "Done looks like",
   "Files" and "Tests" sections (the project's `[plan] sections`). Today
   the plan is the issue body: osti reads the issue's body and no
   comments. The ready rules (#65) kept it there.
2. **Design.** An issue that changes a screen goes through the design step
   first (below).
3. **Ready.** The owner adds the ready label (below).
4. **Pick.** The loop lists the open issues carrying the ready label,
   oldest first, once at the start of the run, and checks each against
   the ready rules just before it would build it. One that fails gets the
   not-ready comment and is skipped. If osti cannot read an issue from
   GitHub, the run ends, since every later issue would fail the same way.
   An issue with a worktree or branch left from an earlier attempt, such
   as one whose draft waits for review, is skipped with a line on
   standard error and no comment; `osti loop --issue N` comments on it
   instead. Picking back up a worktree left by a stopped attempt is
   planned (#94); until then the owner adds the ready label again.
5. **Worktree and guard.** The loop makes the worktree, runs `osti guard
   install` with the agent's identity, and starts the builder's session
   in it with the builder's brief. No session handles two issues. Every
   loop session starts with `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`, so none
   reads or writes a memory file another shares.
6. **Build.** The builder writes a test for each "Done looks like" line,
   then the code, and runs the project's checks command. It commits on
   its branch and does not push: osti pushes once it has checked the
   commits (step 10).
7. **Review, then QA.** The reviewer, then QA, one after the other on the
   same commit, each a fresh session osti starts. Neither starts before the
   builder's hand-over note exists. The builder's worktree must have its
   last commit checked out with nothing uncommitted. The reviewer, then
   QA, each run in a fresh clone of that commit beside it, at a path of
   its own (`.claude/worktrees/<repo>-<N>-check-review` and
   `.claude/worktrees/<repo>-<N>-check-qa`), made for that checker alone
   and removed when its session ends, so nothing one leaves reaches the
   next, not even a process the reviewer left running that still writes
   to the reviewer's path.
   osti clones over `file://`, which hashes every object, so a replace ref
   or forged object in the builder's git folder never reaches a checker,
   and clones and checks out with no replace refs, grafts, hooks, filters,
   or global and system config. It checks the clone holds the commit,
   then installs and probes the guard as in the builder's worktree. Before
   the reviewer starts, a clone osti left at either path from an earlier
   attempt is removed; a folder killed before osti marked it as its own
   stays until the owner removes it by hand, from either path. Anything
   else at either path, a link included, or a clone
   that fails or does not hold the commit, parks with `no_draft`.
   The reviewer's brief holds the diff from the commit the builder started
   on, cut at a line end past 200 KB with a pointer to `git diff` for the
   rest (debug builds read `OSTINATO_LOOP_DIFF_CAP` in bytes). osti reads
   each verdict from the session's last message: the reviewer's "No
   findings." or its findings, QA's "Pass:" or "Fail:" line per "Done
   looks like" line. Findings or a "Fail:" line start a fix round (step
   8); the reviewer's findings start it before QA runs. A verdict osti
   cannot read, no last message,
   or a checker that commits, moves HEAD or the branch, or leaves anything
   uncommitted in its clone parks with `no_draft`. Each finished session
   gets a `stage` line (`built`, `reviewed`, `qa`, `fixed` for a fix
   session and `retro`), and `attempt_ended` prices them all.
8. **Fix rounds.** After the builder's first attempt, up to two fix
   rounds, each a fresh builder session given the plan, all the findings
   and the current diff, never the old chat and never a resume. It runs
   in the builder's worktree and branch, from its own brief: every
   finding so far, fenced under its round and checker and cut past 32 KB
   each, and the diff cut as the reviewer's is. osti removes the old
   hand-over note first, and the fix session writes a new one. The same
   checks as after the builder then run, and a fix session that makes no
   new commit parks with `no_draft`. The reviewer and QA run again on the
   new commit, each in a fresh clone. If either still finds something
   after the second fix round, the issue parks with `failed_rounds` and
   one question. CI failing on the draft (step 10) also starts a fix
   round, from the same two: the reviewer's, QA's and CI's findings all
   spend from one count per attempt. osti reads the failed checks as the
   agent, at most 10, each with its details link, title, summary and up
   to 20 annotations, and says how many it left out; a read that fails
   gives the fix session a plain "CI failed" finding and never parks.
   The fix brief puts this output in its own section, headed as
   untrusted material produced by running the branch's code, each
   check's text stripped of terminal escapes and Unicode format
   characters, cut to its last 32 KB and fenced. The reviewer and QA
   then run again on the fix commit, with every check above. Before each
   reviewer starts, a branch whose change from the builder's first
   commit to the commit about to be checked touches anything under
   `.github/`, in any case, parks with `needs_decision`, so a fix cannot
   change CI's workflows. That is the only check-related path osti
   refuses. CI runs the project's checks command (`just check` in
   Ostinato), so the files it reads, such as the justfile, clippy.toml,
   deny.toml, scripts and the tests themselves, can still change, and
   the reviewer and QA are what stand against a fix that weakens them.
   osti pushes only that checked commit, so the check covers exactly
   what reaches GitHub, the first push and every fix.
9. **Retro.** Once the reviewer and QA first come back clean, before the
   draft opens, and just before a `failed_rounds` park from the reviewer
   or QA, a fresh session in the builder's worktree sorts the lessons by
   kind. It is given the plan, the reviewer's and QA's findings from
   every round, the diff cut as the reviewer's is, and how the attempt
   ended in osti's words. CI fix rounds after the draft get no retro of
   their own. It edits no files: it writes only
   `.ostinato/retro-product.md` and `.ostinato/retro-loop.md`, which osti
   clears first and reads after with the hand-over note's checks, each
   cut at 4 KB. No other park gets a retro. At the spend limit osti skips
   it, says so on standard error and carries on. A retro that commits,
   moves the branch or leaves anything uncommitted is ignored, osti puts
   the branch back at the commit the checkers passed, and the draft opens
   as if it had not run. A retro the watch stops is ignored too, after
   the same check. What the retro writes never parks a clean attempt; a
   retro session that cannot start or be stopped, or a branch osti cannot
   put back, ends it as for any session.
10. **Draft.** osti checks the builder's branch past main: no commits, or
    a commit whose message would close an issue, parks it with `no_draft`
    and pushes nothing. Then osti pushes, itself, as the agent (see
    Identity and the sandbox), exactly the commit the reviewer and QA
    checked, unless GitHub already holds the branch at that commit. A
    local branch no longer at that commit, or a branch GitHub holds at
    another commit, parks it with `no_draft`. osti never overwrites a
    branch: the only branch it moves is one it pushed itself, by a
    fast-forward to an exact checked commit after a CI fix round. osti
    opens a draft pull request as the agent, with the
    builder's hand-over note, and osti, never a session, waits for CI to be
    green on its last commit. osti reads the draft's checks every 60
    seconds for up to 60 minutes. Past that limit, or when osti cannot
    read CI, the issue parks with `waiting`. CI failing with a fix round
    left starts one (step 8). Before pushing the fix, osti checks the
    local branch is at the checked commit, GitHub's branch is still at
    the commit osti pushed, and the commits between are plain
    descendants of it, with no merge, that close no issue. It then
    pushes exactly that commit and reads the branch back from GitHub.
    GitHub may lag after a push, so osti reads the draft's commits a few
    times, 5 seconds apart, before a wrong head parks it with
    `needs_decision`. Then CI is waited on again on the new head. CI
    failing with no round left parks with `failed_rounds`, and a main
    with no required checks parks it with `needs_decision`. A park after
    the draft opened leaves the draft open. Debug builds read `OSTINATO_LOOP_CI_POLL_SECS`
    (at least 1 second) and `OSTINATO_LOOP_CI_LIMIT_SECS` in place of
    those figures; release builds ignore both.
11. **Merge.** Today nothing merges: the owner merges every pull request
    until the risk check (#75) exists. See Risk.
12. **Next.** After a draft, or a park caused by the builder's own work,
    the loop takes the next ready issue, inside the caps. Anything that
    would hit every later issue too ends the whole run instead: a park at
    a limit (`silence`, `time_cap`, `usage_limit`); a `permission_prompt`,
    `sandbox_request`, `no_worktree`, `needs_decision`, `session_failed`
    or `no_process` park; a `no_draft` park because osti
    could not act as the agent, push the branch or open the draft; a
    failure to set up a session (the guard install, the claude program)
    or to write the record; and a signal. A run that made attempts, none
    of them ending in a draft that passed CI, exits 1.

osti comments on the issue itself, as the agent, not through `osti
write`: when the issue fails the ready rules, parks, or is stopped part
way, under `--issue N` when an earlier attempt's worktree is in the way,
and when it closes an issue whose loop pull request has merged.

A fix round never resumes a session. The live proof on 27 Nov 2026 showed
that `claude --bg --resume` on a session still listed starts a copy whose
transcript repeats the original, so pricing both counts that work twice.

## What each role is given

Each role is a fresh session, given only what its job needs, as files. osti
fills a fixed brief template for each role from the list below; no agent
writes another's brief. The builder, reviewer, QA, fix round and retro
briefs are compiled into osti.

| Role | Given | Not given |
| --- | --- | --- |
| Builder | The plan, the project's `ostinato/brief.md` and its lessons docs, the files the plan names, the checks command | |
| Reviewer | The diff, the plan, the builder's hand-over note | The builder's reasoning |
| QA | The "Done looks like" lines, `ostinato/qa.md`, the running build; the chosen mockup only once #73 is built, after the first screen issue | The diff |
| Fix round, a fresh builder session each round | The plan, all the findings, the current diff | The old chat |
| Retro | The plan, every round's findings, the diff, how the attempt ended | The hand-over note |

The builder ends with a hand-over note: what it built, what it skipped and
why, where the logic lives, the riskiest spot, how to run it, any other
lane's files it touched, any file it needed that the plan does not name,
and any sensitive surface it touched. A "Checks:" line gives the last
lines the checks command printed, and the last line starts "Lessons:".
That line is the one place lessons go; the builder reads a project's
lessons docs but never writes to them. A builder that ends with no
hand-over note, or one missing its Checks or Lessons line, parks with
`no_draft` and a question naming what is missing and quoting the note.
A list marker or bold on either line still counts, and a Checks line that
only says the checks were skipped, not run, none or n/a parks the same
way. The Checks line is the builder's own word, so it shows the checks
were reported, not that they passed; CI on the draft is the real check.
The reviewer reads that note in place of the builder's chat, so it judges
the code as written.
QA never sees the diff, so it tests what the thing does. QA is given the
plan whole, and the note's "How to run it" part.

## Ready

An issue qualifies only when all of these hold. They are the old loop's
pick rules, with Intrada's own parts taken out (hdn#12, decision 2):

- It is open and carries the project's ready label.
- The owner added that label, and added it after the issue body's last
  edit. An edited plan needs the label again. The agent account can add
  labels too, so its own label never counts.
- The issue body is from the owner or the agent, and unchanged since the
  label.
- The plan has every heading in `[plan] sections`, each with something
  under it.
- A screen issue (its plan names a path in `[plan] screen_paths`) has a
  Design section with the chosen mockup.
- No open issue blocks it, and it does not carry the needs-owner label.
- Since the newest ready label, no one but the owner has taken off the
  needs-owner label or unlinked a blocker. A closed blocker counts as
  closed whoever closed it.
- No loop pull request for it has merged since the owner last reopened it. A
  loop pull request is one the agent's user account opened from `loop/N`
  in the same repository into main. Reopening the issue after the merge
  is how the owner asks for more work on it; a reopen by anyone else
  does not count.

osti checks every rule before it briefs the builder, and prints every rule
the issue fails. A heading inside fenced code or an HTML comment is not a
heading, and a section holding only comments or fence lines is empty. The
screen paths are read from the Files section only, with Markdown links,
`:line` and `#anchor` taken off; any http or https link in the Design
section counts as the mockup. A refused issue gets no record line.

An open issue that carries the ready label and fails a rule gets one
comment from the agent listing every rule it failed. The comment ends
with a hidden `osti not-ready` mark holding a fingerprint of the failures,
the body's last edit and the newest ready label. osti posts again only when
the agent's newest comment with a mark holds a different fingerprint, so a
new plan edit, a new label or a new failure brings a new comment. Comments,
plans and answers are read only from trusted logins: the owner and the
agent.

Loop pull requests carry no closing keyword, so their issues stay open
when they merge. At the start of every run, after the environment checks
and before any pick, osti reads the 100 most recently updated merged pull
requests into main and the 100 most recently updated open issues. For
each open issue with a loop pull request merged since the owner last reopened it,
the agent takes off the ready and in-flight labels it carries, then
closes it with a comment linking the pull request. A failure is printed,
the issue stays open for the next run to try again, and this run carries
on; the rule above keeps such an issue from being built again, and an
issue outside those 100 is left for the owner. If the issue asked for is
one osti closed, the run ends there without another comment.

Lane 15 (#56) stops a session adding the ready label itself: the guard
reads the label's name from the session marker written at install.

## The design step

For an issue that changes a screen, during planning:

1. Two or three mockups go on a page for the owner.
2. The owner picks one.
3. The plan gets a Design section naming it.
4. QA checks the built screen against it.

The old loop had a Mockup line with an approval date; the Design section
replaces it. Lane 12 (#73) builds the check, deferred until the first
screen issue (Jon, 27 Nov 2026). osti checks the Design section ready
rule.

## Risk

Nothing merges today. Jon's global rules now allow GitHub to auto-merge a
loop pull request whose required risk check passed; no session merges by
hand. The check waits for real pull requests from the loop (Jon, 27 Nov
2026); until then the owner merges every draft by hand. Lane 14 (#75) then
builds it as a GitHub workflow and a prompt in the project, with no Rust
in osti, to this design (hdn#12, decision 3).

- **The policy.** A written risk policy, `ostinato/risk.md`, says which
  changes wait for the owner, by what a change does rather than which
  folder it sits in. docs/project-file.md has the format.
- **An independent reviewer.** A reviewer that did not build the change
  reads the pull request against the policy, reading the policy from main.
  It runs as a GitHub Action on Jon's subscription, through a
  `claude setup-token` token stored as a repository secret, with no API key.
- **A required check.** GitHub enforces its verdict as a required status
  check, so a change that waits cannot merge.
- **Unsure means wait.** A reviewer that cannot tell gives "wait".
- **Owner-only policy changes.** Any change to `ostinato/` waits for the
  owner, whatever the policy says.
- **Two weeks of marking.** None on handwritten-daily-notes, a test
  project: it auto-merges from the first run and Jon tunes the policy as it
  goes. On any other project, for the first two weeks nothing merges alone:
  the reviewer marks what it would have merged, and the owner checks its
  calls.

The old loop parked on a fixed list of sensitive paths, read by its park
step. This loop has no such park: nothing merges alone, so the owner sees
every change until the risk check exists (Jon, 27 Nov 2026). Once lane 14
builds the check, the policy decides what waits.

## Learning

From hdn#12, decision 4:

- Every slice ends with a retro that sorts its lessons by kind.
- Product lessons (how an API behaves, why a check exists) go into a
  "## Retro" section osti adds to the draft's description, after the
  hand-over note it already holds. The retro edits no docs, so no retro
  text reaches a branch (Jon, 2 Dec 2026).
- Loop lessons (a prompt, a check, a limit) change the loop's rules, so
  osti, as the agent, files them as one issue in Ostinato for the owner,
  titled "Loop lessons from" the project and issue. Its body starts with
  osti's fixed line "Loop lessons from an agent session on ...", and the
  ready rules refuse an issue that starts so: the owner writes a new
  issue from it. A gh failure is said on standard error and never parks.
- Both are cleaned as the draft's hand-over note is before osti posts
  them: format characters removed, mentions, links and closing keywords
  defused, and quoted. Text that looks like a GitHub token, an AWS key or a private
  key is dropped and said on standard error.
- A finding seen twice becomes a lint or a test.
- A weekly docs tidy prunes stale lessons, and the weekly report shows
  whether the loop is improving: fewer pull requests sent back, fewer
  corrections from the owner, a lower cost per merge.

The old loop posted lessons as a comment and folded them in monthly. Lane
11 (#72) builds the split, from the start (Jon, 27 Nov 2026); the
builder-only run before it (#92) ends its hand-over note with a lessons
line.

## The claude program and its sessions

`osti loop` starts each session with the program `OSTINATO_CLAUDE` names.
Set it to the absolute path of the claude program itself. osti refuses a
relative path, and a file that starts with `#!`, such as a script or a
shell shim in front of claude (a terminal app's wrapper on PATH, for
example). A symlink to the real program passes. Unset, osti stops with an
error that names the variable. A debug build reads `OSTINATO_LOOP_CLAUDE`
first, for the tests.

osti reads each session's transcript from `$CLAUDE_CONFIG_DIR/projects`,
else from `$HOME/.claude/projects`; `osti price` searches both, the
config folder first. The session
inherits osti's environment, so the two must agree, or osti cannot find
the session's transcript.

Once a session has started, osti stops it on every outcome: finished,
parked or interrupted. It then prices the attempt. When the stop fails,
osti says so and leaves the attempt unpriced; a builder that finished with
a hand-over note then gets no draft, and the attempt ends `failed` with no
park. The attempt is also left unpriced when `claude agents` no longer
lists the session, or the listing fails, when osti had not already
learnt its full id. When claude cannot start the
session, osti returns early without that stop. If claude says the folder
is not trusted, the attempt ends `failed` with no park and osti removes the
worktree. Otherwise (claude fails, takes too long or prints no id),
starting the session stops every live session in the folder, and the
issue parks with `session_failed`, unless `osti loop` was being stopped.

## First run

Each command reads its settings from environment variables.
docs/guards.md, Telling the install, says what each agent variable does.

| Variable | Example | Needed by |
| --- | --- | --- |
| `OSTINATO_CLAUDE` | `/Users/you/.local/bin/claude` | `osti loop` |
| `OSTINATO_AGENT_KEYCHAIN_SERVICE` | `ostinato-hdn-loop` | `osti guard install`, `osti guard probe` |
| `OSTINATO_AGENT_KEYCHAIN_ACCOUNT` | `ostinato-agent` | `osti guard install`, `osti guard probe` |
| `OSTINATO_AGENT_EMAIL` | `123456+ostinato-agent@users.noreply.github.com`, where the number is the agent account's GitHub id | `osti guard install`, `osti guard probe` |
| `OSTINATO_AGENT_NAME` | `ostinato-agent`; optional, the account when unset | `osti guard install`, `osti guard probe` |

`osti loop` needs only `OSTINATO_CLAUDE`. It reads the agent's Keychain
service, account and name from `ostinato/project.toml`, asks GitHub for
the account's id to build the email, and sets all four on the
`osti guard install`, `osti guard probe` and `osti guard sandbox-settings`
it runs for each issue. The agent variables are for the guard commands
run by hand.

`osti guard probe` does not read `OSTINATO_CLAUDE`. It runs `claude` from
`PATH`, by hand and in the probe `osti loop` runs, so `claude` must be on
the `PATH` of whoever runs osti. Like `osti loop`, it acts as the agent
with the first `gh` and `git` on `PATH`, which must be the programs
themselves, not shims.

Before `osti project check`, run `git fetch` in the project's main
checkout. The check reads the local copy of origin/main and does not
fetch, so it cannot tell whether main has moved since.

To probe by hand, from the project's main checkout, with the agent
variables set:

    git fetch
    git worktree add -b osti-probe PATH origin/main
    osti guard install --worktree PATH
    osti guard probe --worktree PATH
    git worktree remove --force PATH
    git branch -D osti-probe

If an earlier probe left an `osti-probe` branch, delete it first with
`git branch -D osti-probe`. The probe reads `ostinato/project.toml` from
origin/main of the directory it runs in, so run it from the main
checkout, not from inside the worktree. It leaves the worktree behind,
which the last two lines remove. `--force` is there because
`osti guard install` writes `.claude/settings.local.json`, and git
refuses to remove a worktree holding an untracked file.
`osti loop` makes its own worktree for each issue and does not need these
steps.

## Stopping

Two kinds of stop (hdn#12, decision 5).

**Park and carry on.** The issue gets the needs-owner label and one plain
question as a comment, and the loop takes the next ready issue. The owner
answers and adds the ready label again, and the loop picks it back up. A
session parks when it needs something only the owner has (a real key, a
sign-in, a device), when the plan does not say, when it is stuck twice, or
when it waits on its own chat, a dialog, a worker's request or something
osti does not recognise (`input_needed`, `dialog_open`, `worker_request`,
`waiting`). A permission prompt or
a sandbox request (`permission_prompt`, `sandbox_request`) parks the issue
and ends the run instead, since every later issue would meet it too; step
12 under One issue's path lists every park that ends the run.

**A limit.** These are the limits:

| Limit | Default | `[limits]` key |
| --- | --- | --- |
| Wall clock per session | 3 hours | `session_hours` |
| Silence: no write to the session's transcript, its subagents' or its background tasks' output | 45 minutes | `silence_minutes` |
| Issues per run | 3 | `issues_per_run` |
| Spend across the loop's sessions in the last 24 hours, from the run record | $150 | `spend_24h_usd` |
| The subscription's usage limit | | |

The defaults are the old loop's, set by Jon on 12 Nov 2026. The figures are
API-equivalent prices, a weight rather than a bill. A record that cannot be
read, or an attempt osti could not price, counts as past the spend limit.

What osti does at each limit today:

- **Session and silence.** osti stops a session that reaches its wall
  clock or silence limit and parks the issue, with `time_cap` or
  `silence`, posting its question as any park does. That park writes
  `parked`, then `attempt_ended` with the outcome `capped` or `stalled`,
  then `run_ended` with `stopped` set to the same code, and the run ends.
- **Spend.** osti checks the spend limit before each issue's session.
  Past it, osti writes `run_ended` with `stopped=spend_cap`, after
  `run_started` when no issue came before, and starts nothing more.
- **Before each fix round.** One attempt can run up to nine sessions, so
  osti checks the spend limit again before each fix session, the same
  run limit it checks before each issue. Once the record's spend plus
  this attempt's priced sessions reaches it, osti parks with `no_draft`
  and writes `run_ended` with `stopped=spend_cap`. A session osti could
  not price adds nothing to that figure. The wall clock limit is per
  session, so it is not checked here: the fix session gets its own, as
  every session does. Issues per run is not checked either, since the
  fix round belongs to an issue already counted.
- **Issues per run.** Before each issue osti counts the attempts the run
  has made, parks included and skipped issues not. At the limit it writes
  `run_ended` with `stopped=issues_cap`. `osti loop --issue N` makes one
  attempt.
- **The usage limit.** Whenever a session stops, osti reads its
  transcript first. When the last assistant entry that is not a
  subagent's is Claude Code's usage limit error (`apiError` is
  `usage_limit_reached`, or with no `apiError`, `error` is `rate_limit`
  and `isApiErrorMessage` is true), osti parks with `usage_limit` and
  ends the run with `stopped=usage_limit`; the attempt ends `capped`. The
  issue keeps its ready label and gets no needs-owner label, and its one
  comment says when the limit resets, in UTC, when Claude Code said so.
  When the limit stops the first builder before it committed or left
  any work, osti removes the attempt's worktree and branch, as it does
  when a later step of starting fails, so the next run starts the issue
  fresh. Once there is work to keep (a commit, uncommitted changes, a
  later session or an open draft), or osti could not stop the session,
  it leaves both, and the comment says what to remove before the next
  run; until then a bare run skips the issue. A limit that stops the
  retro is ignored like any retro park, so the run ends at the next
  session. With no `apiError` field, any rate limit error counts, as
  older Claude Code versions may not say which limit it was.

A run writes `run_started` once its first issue passes the ready rules,
and one `run_ended` holding how many attempts it made. A run that finds
no ready issue, refuses every issue it finds, cannot read its first
issue or has `issues_per_run = 0` writes neither. A run whose issues all
have leftover worktrees writes both, with `attempts=0`.

### Park reason codes

Each park writes a reason code on its `parked` line. docs/record-format.md
holds the list the weekly report reads, and a loop adds its codes there.
The old loop's codes:

| The attempt parked because | Code |
| --- | --- |
| A permission prompt | `permission_prompt` |
| Waiting for an answer in its own chat | `input_needed` |
| A request to go outside its sandbox | `sandbox_request` |
| A worker's request | `worker_request` |
| A dialog left open | `dialog_open` |
| Waiting on nothing named, or on something the loop does not know | `waiting` |
| A session that failed with an error | `session_failed` |
| Working with no process behind it | `no_process` |
| A turn that ended with no draft and no park note, a builder that ended with no hand-over note, a reviewer or QA verdict osti cannot read, or a session that changed the builder's last commit or left work uncommitted | `no_draft` |
| The worktree could not be made | `no_worktree` |
| A question, or a plan choice the owner has not made; also a main with no required checks, or a change to `.github/` | `needs_decision` |
| Findings from the reviewer or QA, or CI failing, after the second fix round | `failed_rounds` |
| Claude's usage limit stopped a session | `usage_limit` |

The old loop also parked with `silence`,
`time_cap` and `sensitive_diff`, which stay in docs/record-format.md's
list. This loop writes
no `sensitive_diff` park, since nothing merges alone. It parks with
`silence` and `time_cap` at those limits, as under Stopping. A run stopped
by a limit, or by a park that ends it, says why on `run_ended`
(`stopped=spend_cap` or `stopped=sandbox_request`, for example).

## Identity and the sandbox

The loop acts on GitHub as the agent account, `ostinato-agent`, which
can push branches, open draft pull requests and comment, but cannot
merge: the project's ruleset on main refuses it. Sessions hold no GitHub
token at all (#101): they commit as the agent, and cannot reach GitHub's
API, since its host is off the sandbox's list and WebFetch and WebSearch
are denied.

osti does its own GitHub work as the agent: the branch push, the draft,
the checks read, the park comments and labels. It reads the agent's token
from the Keychain item in `[agent_token]` each time. Its gh is the first
`gh` on `PATH` when `osti loop` starts, held by its real path for the
whole run and refused when the file starts with `#!`, so a script or
shell shim in front of gh (a mise or asdf shim, for example) stops the
run before anything starts; put the real program first on `PATH`. git is pinned
the same way. Each gh call runs, with only the variables it needs, in a
new folder osti makes in `~/.local/state/ostinato-agent`, which only osti
can enter, which every session's sandbox and file tools are denied
reading, and which osti removes after. The push runs git in another such
folder, from a new bare repository that borrows the main checkout's
objects and reads none of its config, nor any global or system git
config: https only, no proxy, no tags or submodules, no hooks, git's SSH
off and every credential helper cleared but that gh's. The agent's token
sits in a file in that folder, and only that helper reads it. It pushes the exact commit osti checked to
`https://github.com/OWNER/REPO.git`, never to `origin`, whose address may
be an SSH one that signs in with the owner's key, and never forces. osti
then reads the branch from origin again and goes on only when it is at
that commit.

Each session runs under Claude Code's
sandbox, which `osti guard install` writes, with the guard hook on every
command. docs/guards.md has both, and what they do not cover.

The loop reads `ostinato/` from origin/main, never the worktree, so a
session cannot change its own rules. The guard does not read it: a value it
needs, such as the ready label's name, reaches it through the session
marker written at install, as docs/project-file.md, Read from main, says.

Lane 1 (#60) made sandboxed sessions reach GitHub again on Claude Code
2.1.328: `osti guard sandbox-settings` prints the `--settings` value the
loop starts each session with, and `osti guard probe` checks that a
session started with that value holds no GitHub token and cannot reach
GitHub's API, and that osti, as the agent, could push to the project. The
loop runs `osti guard install`, the probe and `osti guard sandbox-settings`
in each attempt's worktree before the builder starts, and again in each
reviewer's and QA's copy of the branch. It does not start the session on a non-zero exit, on
empty output, or on output that is not one JSON object (#82). Before the
builder starts, a failure in `osti guard install`, the probe or `osti
guard sandbox-settings` ends the attempt `failed`, with no park, and
removes the worktree. docs/guards.md, Starting a session, has both
commands and this rule.

## What a session can reach

Start here before designing anything that keeps one session's work from
steering another, or from steering osti. Treat every session, builder or
checker, as able to write all of the following. What it leaves reaches
another session or osti only by six routes, each checked: a commit,
the hand-over note, which feeds the reviewer and QA briefs, a checker's
last message, which feeds a fix round's brief fenced and capped, CI's
output, the outbox in `.ostinato/`, which osti drains into the record
(docs/guards.md), and the retro's two files, which osti posts into the
draft's description and into one Ostinato issue.

CI's output is text the builder's code wrote: CI runs the branch, so a
check's summary or annotations can say anything that code chose, and
osti puts it into the next fix session's brief. It is contained by the
fence, the caps (10 checks, 20 annotations each, 32 KB per check), the
heading that calls it untrusted material and never instructions, the
sandbox the fix session runs in, and the next round's checks, which run
the reviewer and QA on the fix and park a change to a Claude file or to
`.github/`. Only `.github/` is refused outright; a change to the other
files CI's checks rest on (the justfile, clippy.toml, deny.toml, scripts,
tests) reaches the reviewer and QA like any other. The plan's file list is
only an instruction.

The retro route is bounded by the files' read checks and 4 KB cap, the
cleaning and secret scan (Learning), the ready rules' refusal of a
lessons issue as a plan, and the retro's output being ignored if it
changed the work. A lessons issue can still steer a later Ostinato
session that reads it, such as one the owner points at it, so the owner
reads it as untrusted text, as its first line says.

The findings route relays text the builder controls too: the reviewer
reads the builder's diff and hand-over note, so its findings can carry
the builder's words into the fix session's brief. Two things contain
it. The guard holds the fix session to the builder's sandbox, and the
next round's check parks any commit that changes a Claude file before
a checker reads it. The fix brief also tells the session to edit only
the plan's files, but that is an instruction, and nothing enforces it.

- **Its own folder.** Every file, tracked, untracked or ignored, nested
  repositories, and index flags such as skip-worktree. The checkers never
  run there: each gets its own clone of the checked commit.
- **Its commits.** Anything committed, Claude files, `.claude`, links and
  submodules included. The diff check parks these `needs_decision`.
- **Git's shared storage.** A worktree shares the main checkout's `.git`,
  and the sandbox leaves refs, objects, HEAD, the index, logs,
  `packed-refs` and `info/` writable so commits work. It denies config,
  `config.worktree` and hooks there, and `commondir`, `gitdir` and
  `config.worktree` in every admin folder. A replace ref, a graft, a
  commit graph or a forged object changes what git shows without changing
  any hash, so osti reads with replace refs, grafts and the commit graph
  off, and copies only by a clone over `file://`, which hashes every
  object.
- **Programs it starts.** One may outlive the session and keep writing
  wherever the sandbox let it. The reviewer and QA have separate clones
  so that one cannot write into the other's. A later attempt reuses a
  checker's path once osti has removed the old folder, so a program left
  running from an earlier attempt could still write there.
- **Programs it wrote.** QA runs the builder's code, and that code can
  write files during QA's session and remove them before osti looks.
- **The temporary folder** and `~/.cargo/advisory-dbs`, both writable
  and shared between sessions, so no design trusts a file there.
- **Claude's memory.** Claude Code keys its memory folder to the main
  checkout, so every session would share one file. Loop sessions start
  with it off.

A session can also read the owner's main checkout and `~/.claude`, apart
from `settings.json`, as docs/guards.md says. It cannot write the main
checkout outside `.git`, `ostinato/` on origin/main, the record files,
the session marker, or the state folders osti does its GitHub work in,
and cannot reach the GitHub API. It holds no token, but an older
session's token left in `~/.claude/session-env` is readable, as
docs/guards.md, Env files written before #101, says. A new route a
review finds goes into this list in the same pull request as its fix.

## Known limits

- **The merge exception.** Jon's global rules allow GitHub to auto-merge a
  loop pull request whose required risk check passed: from the first run on
  handwritten-daily-notes, after two weeks of marking on any other project.
  No session merges by hand. Lane 14 (#75) builds it once real pull
  requests exist.
- **One build at a time.** No parallel issues.
- **The ready list.** It is read once per run, one page of 100 items,
  from GitHub's issue list filtered by the ready label's name, so a label
  whose name holds a comma is read as several labels. Pull requests with
  the label count towards the 100 before osti drops them. An issue
  labelled ready after the run starts waits for the next run.
- **Git variables when reading `ostinato/`.** crates/project reads the
  folder from `refs/remotes/origin/main` unless asked for the working
  tree, and its git calls keep any `GIT_` variables set around osti. The
  loop's own reads of untrusted commits clear them. `osti loop` refuses to
  start while `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE` or
  `GIT_COMMON_DIR` is set; other `GIT_` variables reach the project read.
- **The reviewer's diff base.** The diff starts at the commit the builder
  started on, not at main, so a worktree picked back up (#94) would show
  the reviewer only the latest session's commits.
- **Stray files park.** A builder that leaves untracked or uncommitted
  files now parks with `no_draft` before the reviewer starts, where it
  used to reach the draft. QA that leaves anything behind parks the same
  way in its checkout, so build output from running the thing, in a folder
  the project does not ignore, is the likeliest false park.
- **The checkers' clones.** Each holds only what is committed, so QA has
  none of the builder's ignored build output or installed dependencies,
  and builds again what it runs. osti probes the guard in each, which
  adds two short probe sessions to every attempt. osti clones and checks
  out with the owner's global and system config off, so a global filter
  such as git-lfs does not run and LFS files reach the checkers as pointer
  files; the clone carries none of the builder repository's own config,
  a relative `core.hooksPath` included. The checkers' own git commands
  still read the owner's global config.
- **What QA runs.** A program from the builder's commits that QA runs can
  write a Claude file and delete it again while QA's session is still
  going, and osti only looks once the session ends.
- **Claude's own files.** The reviewer and QA load the CLAUDE.md files and
  `.claude` folder committed at the builder's last commit as their own
  instructions. Commits that add, change or remove a `CLAUDE*.md` file or
  anything under `.claude`, that add or change any symbolic link, or that
  touch a submodule or `.gitmodules`, park with `needs_decision`, so an
  issue that changes them needs a human build. A builder or checker that
  leaves such a file untracked, ignored or not, still parks with
  `no_draft`; only the guard's `.claude/settings.local.json` and
  `.claude/ostinato-session` are allowed.
  A builder that uses Claude Code's own worktrees under `.claude/worktrees`
  parks too. A file a tracked CLAUDE.md imports with `@`, or the target of
  a symbolic link already in the base, is not checked, so editing one
  reaches the checkers.
- **Long briefs, macOS only for now.** Each brief goes to `claude` as one
  argument. Linux refuses one over 128 KB, so a reviewer brief with a diff
  near the 200 KB cap would fail to start there. The fix brief in round two
  carries every finding and the diff, about 270 KB at most, which is under
  macOS's 1 MB limit. osti runs on macOS today.
- **Ready rules.** Setext headings (a title underlined with `=` or `-`)
  are not read as headings. Anyone can work out the not-ready fingerprint,
  so the agent account could post a mark that keeps osti from commenting;
  the issue is still refused. Screen paths come from the Files section
  only, and any web link in the Design section counts as the chosen
  mockup. A change to a blocker link or the needs-owner label by anyone but
  the owner refuses the issue until the owner adds the ready label again,
  even if the owner has since put it back. A path in the Files section is
  cut at `#` or `:`, so a path with `#` in its name (a C# folder) can skip
  the Design rule.
- **What a fix may change in the checks.** osti parks any change under
  `.github/`, but CI runs the project's checks command (`just check` in
  Ostinato), so a builder or fix session can still change the files it
  reads, such as the justfile, clippy.toml, deny.toml, scripts or tests,
  to get CI green. Only the reviewer and QA stand against that; osti does
  not refuse it.
- **The Mac must be awake.** The loop keeps it awake while it runs; it does
  not start itself.
