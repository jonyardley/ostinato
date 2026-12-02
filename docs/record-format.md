# The run record, version 1

A run record is what an unattended loop did on one project: which items it
picked, the stages its sessions finished, the drafts they opened, the
questions they parked, how each attempt ended and what it cost. Loops write
it through `osti write`; readers such as the Cockpit card and the weekly
report read it. Nothing is read back from GitHub to know where a run is.

## Where it lives

One file per project, on the machine, never in a repo:

- the folder is `$OSTINATO_HOME` when that is set and not empty, otherwise
  `~/.local/state/ostinato/records/`;
- the file is the project's `owner/repo` with the slash written as two
  underscores and the whole name in lower case, plus `.jsonl`: the project
  `jonyardley/intrada` writes to `jonyardley__intrada.jsonl`.

An owner or repo name is letters, digits, dots, dashes and underscores, and
is never `.` or `..`, so a project name cannot reach outside the folder.

## Lines

The file is UTF-8, one JSON object per line, each line ending in a newline.
Lines are only ever appended. Every line has these four fields:

| Field | Type | Holds |
| --- | --- | --- |
| `v` | whole number | The format version, 1 here |
| `at` | text | When it happened, in UTC: `2026-11-13T14:02:11Z`. Fractions of a second are allowed when reading; `osti write` writes whole seconds, dropping any fraction given to `--at` |
| `run` | text, not empty | The run the line belongs to, named by the loop, such as `r-1402` |
| `event` | text | What happened: one of the events below |

`osti write` puts these four first, then the event's own fields, then any
extra fields, but a reader must not rely on the order.

## Runs, attempts and sessions

A run is one go of a loop, from `run_started` to `run_ended`, or, when it
never writes one, to the project's next `run_started` (see "Runs that never
end"). Within a run, the loop makes attempts at items; an attempt starts at
`picked` and ends at `attempt_ended`, and the same item may be attempted
again, in the same run or a later one, with the next attempt number. An
attempt runs one or more Claude Code sessions, named by their session ids.

That covers both shapes of loop:

- a loop that starts one session per issue: a short run, one session per
  attempt;
- a standing team: one long run, attempts that overlap, and several
  sessions per attempt (a writer of the criteria, a developer, a reviewer,
  a tester), each named on the lines it writes.

## Items

An item is a host neutral key: the repo's name, `#`, and the issue's number
on the host, such as `intrada#2806`. A pull request is a key of the same
shape, such as `intrada#2848`. Either side of the `#` is letters, digits,
dots, dashes and underscores; GitHub keys have a number after it, other
hosts may use their own id. Any event about an item may carry `url`, the
item's link.

## Events

Fields marked optional may be left out. An empty list is left out rather
than written as `[]`, and an empty `caps` is left out rather than written
as `{}`; a reader takes a missing list as empty. A list of sessions
names each session once, with no spaces in an id, and `caps` gives each
cap once.

### run_started

A loop started a run.

| Field | Type | Holds |
| --- | --- | --- |
| `project` | text | The project, as `owner/repo` |
| `caps` | object, optional | The run's caps by name, each a number zero or more, such as `{"issues":3,"session_hours":3,"silence_min":45,"spend_24h_usd":150}` |

### picked

The loop picked an item and starts an attempt at it.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `attempt` | whole number from 1 | Which attempt at this item |

### stage

A session finished a stage of its work. Stage names are free text; the
usual ones are `brief`, `built`, `reviewed`, `qa` and `fixed`, and a standing team
might add `criteria` or `retro`.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `stage` | text, not empty | The stage's name |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | The sessions behind this stage |

A stage line holds no model, tokens or cost. A reader that wants them
runs `osti price --session ID` for each session in `sessions`, adding
`--cwd` with the session's working directory when it knows it (the
record does not hold it; without it the search covers every project
folder), and sums the results for the stage. It prints JSON with the
session's `total_usd`, its `unknown_models`, `unreadable_files` and
`malformed_lines`, and a `models` list giving each model's `model`,
`input_tokens`, `output_tokens`, `cache_read_tokens`,
`cache_write_5m_tokens`, `cache_write_1h_tokens` and `cost_usd`,
subagents included. Costs are at API prices: a weight, never a bill.

As on `attempt_ended`, a session with anything in `unknown_models`, or
`unreadable_files` above zero, is not priced in full, and a stage with
such a session gets no cost rather than a partial sum. Its tokens may
still be shown.

Limits:

- The figures come from Claude Code's chat logs, which it clears after
  its `cleanupPeriodDays` setting (30 days by default). Once a log is
  gone, `osti price` exits non-zero with nothing on standard output, so
  a reader that needs the figures later stores them itself.
  `attempt_ended`'s `session_costs` keeps each session's total, though
  not its tokens or a split by stage.
- A session is priced whole: its whole run up to when `osti price` runs,
  not its share for one stage. A session behind more than one stage,
  item or attempt is counted once for each when summed across them.
- A stage line with no `sessions` has no figures.
- Time spent comes from the lines' `at` timestamps, not from
  `osti price`.

### draft

A session opened a draft pull request for the item.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `pr` | key | The pull request, such as `intrada#2848` |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | The sessions behind it |

### parked

The attempt stopped with a question for the owner.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `reason` | code | Why, as a short code of lower case letters, digits, underscores and dashes, so the weekly report can count them. The codes in use are below |
| `question` | text, not empty | The question for the owner |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | The sessions behind it |

A loop may add the extra field `unannounced`, with the text `"true"`, when
it could not post its comment on the issue, so the owner was never told of
the park. A label that failed alone does not set it. A `parked` line
without it was announced.

Codes are free text, so a loop may write one this list does not hold, but
the weekly report reads this list, so a loop adds its codes here. Codes in
use:

| Code | The attempt parked because |
| --- | --- |
| `permission_prompt` | a session asked for a permission nobody was there to give |
| `needs_decision` | a session has a question, or a plan choice the owner has not made |
| `silence` | a session's silence reached the run's silence cap |
| `time_cap` | a session reached the run's wall clock cap |
| `spend_cap` | the loop reached its spend cap, for a loop that parks the item there. Intrada's loop ends the run at the cap instead (see below) |
| `sensitive_diff` | the diff touches a sensitive path |
| `no_draft` | a session's turn ended with no draft and no park note, or a builder ended with no hand-over note |
| `no_process` | the item shows as being worked on, but no process is behind it |
| `no_worktree` | the worktree for the attempt could not be made |
| `failed_rounds` | the reviewer, QA or CI still had findings after the second fix round |
| `usage_limit` | a session hit the plan's usage limit, for a loop that parks the item there. Intrada's loop ends the run instead (see below). osti's loop parks and ends the run (see below) |
| `input_needed` | a session is waiting for input |
| `sandbox_request` | a session is waiting on a request to go outside its sandbox |
| `worker_request` | a session is waiting on a request from one of its workers |
| `dialog_open` | a session is waiting on a dialog left open |
| `waiting` | a session is waiting on nothing named, or on something the loop does not know |
| `session_failed` | a session failed with an error, or the clock read earlier than its start |
| `issues_cap` | the run reached its issues per run limit. Only on `run_ended`, never on `parked` |

A loop that ends the run at a cap or a limit, rather than parking, writes
no `parked` line for it. It may say why on `run_ended` with an extra field,
such as `--field stopped=usage_limit`, using the same codes; `reason` itself
is a field the format names, so `osti write` refuses it there.

osti's loop does both for a session that reaches its silence or wall clock
limit: it writes `parked` with `silence` or `time_cap`, then
`attempt_ended` with outcome `stalled` or `capped`, then `run_ended` with
`stopped=silence` or `stopped=time_cap`. At Claude's usage limit it
writes `parked` with `usage_limit`, `attempt_ended` with outcome
`capped`, then `run_ended` with `stopped=usage_limit`. Any other park that ends the run,
because every later issue would meet its cause too, writes its own code
the same way, such as `stopped=sandbox_request`. At the spend limit it starts no
session and writes `run_ended` with `stopped=spend_cap` and no `parked`
line, and at the issues per run limit `run_ended` with
`stopped=issues_cap`.

### attempt_ended

An attempt at an item ended.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `outcome` | text, not empty | One of `draft`, `parked`, `stalled`, `capped`, `failed`, `cancelled`. `osti write` writes only these; a reader keeps an outcome it does not know as text, so a newer loop can add one |
| `cost_usd` | number zero or more, optional | What the attempt's sessions cost at API prices: a weight, never a bill. The sum of their running totals, so it double counts a session shared with other attempts (see below) |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | Every session the attempt ran |
| `session_costs` | object, optional | Each session's running total in US dollars at API prices when the line was written, by session id, such as `{"9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11":11.42}`. Names only sessions in `sessions`; a session that could not be priced is left out |

`osti write attempt-ended` prices each named session through the price
crate. Each session priced in full goes into `session_costs` at its
running total, rounded to four decimal places, and `cost_usd` is the sum
of those figures, rounded the same way, so the two always agree. A
session is not priced in full when pricing fails for any reason, when it
used a model with no price, or when any of its subagent transcripts could
not be read; it is left out of `session_costs`, and `cost_usd` is left out
too, so a cost is never a partial sum. With no sessions both are left out.
When `cost_usd` is left out this way, `osti write` still writes the line
and exits 0, and prints one line on standard error saying why. Transcript
lines that are not valid JSON do not count against a session: one killed
mid write leaves one torn last line, which pricing counts and skips.
`--cost-usd` gives the cost directly and `--no-price` leaves it out, both
without a word and without `session_costs`.

**Shared sessions.** A session's figure is its running total: everything
it has cost so far, not only its work on this attempt. A standing team's
criteria writer, say, works on several attempts and is named on each of
their `attempt_ended` lines, so adding up `cost_usd` across attempts
counts it once per attempt. A session on one attempt only is unaffected.
Readers that add up costs use `session_costs` instead:

- **Per attempt**: a session's cost is shared out by the increase in its
  running total since the previous `attempt_ended` line, in file order and
  in any run, that named it in `session_costs`. The first attempt to name
  it gets its whole figure. When a later figure is lower than the one
  before (prices changed, say), that attempt gets nothing from it, and the
  later figure becomes the base for the next. A line with no
  `session_costs` counts its `cost_usd`, as before.
- **Total spend** counts each session once, at its latest figure. A
  session an earlier line left unpriced counts at a later line's figure,
  so pricing it afterwards cures the gap; until then the total is unknown.

### run_ended

The run ended.

| Field | Type | Holds |
| --- | --- | --- |
| `attempts` | whole number, optional | How many attempts the run made |

## Runs that never end

A run that crashes, is killed, or stops when the machine sleeps or reboots
never writes `run_ended`. Readers close it themselves; nothing is written
for it, and `osti write run-started` does not add a `run_ended` for the run
before.

- **A later start closes it.** A later `run_started` for the same project,
  compared ignoring case, closes every earlier run of that project that has
  no `run_ended`. Readers treat such a run as ended, outcome unknown: how
  many attempts it made is unknown, and an attempt it picked that has no
  `attempt_ended` ended too, outcome unknown.
- **When it ended** is unknown. A reader that needs a time uses its last
  line's, the last thing it is known to have done; that is usually before
  the `run_started` that closed it.
- **Which lines are its own.** A run's lines are those with its name, from
  its `run_started` to the next `run_started` with the same name. A name
  used again starts a new run, so a loop that reuses `r-1422` the next day
  does not reopen the old one.
- **A late end.** A `run_ended` ends the latest run of its name that started
  before it, even when a later run has already closed that run: a run that
  ends late was not lost, and its outcome is known after all. A `run_ended`
  with no such run is ignored.
- **The newest run** of a project with no `run_ended` is still running, or
  stopped with no run after it yet. The record alone cannot tell which, so
  readers show it as running.
- **One run at a time.** These rules assume a project has one run going at
  a time; a standing team is one long run, not several. When two runs of a
  project overlap, the later one's `run_started` closes the earlier one,
  which then shows as closed, outcome unknown, while it is still going,
  until it writes its `run_ended`.
- **Lines readers leave out.** Runs are worked out from the lines readers
  keep, so a line they leave out can change them: a malformed or torn
  `run_ended` leaves its run open, to be closed by the next `run_started`
  as if it had crashed, and a malformed `run_started` leaves out a run and
  may leave an earlier one open. A line of a newer version of the format
  may be either too.

`osti check` lists each run a later run closed as never ended, and the
newest open run as still running. When a malformed or torn line comes after
a run's `run_started`, the run's note says it may be wrong and names that
line. None of these fails the check: lines are only ever appended, so a
crashed run could never be put right.

## Extra fields

A line may carry fields this page does not name. Readers keep them and pass
them on; they are never an error. `osti write` adds one with
`--field KEY=VALUE`, given after the event:

- the value is always written as a JSON string, exactly as given, so
  `--field seat=dev` writes `"seat":"dev"` and `--field tokens=1200` writes
  `"tokens":"1200"`; a reader that wants a number parses it;
- the key is letters, digits and underscores, not starting with a digit;
- a key the format names for any event (`v`, `at`, `run`, `event`,
  `project`, `caps`, `item`, `url`, `attempt`, `stage`, `pr`, `reason`,
  `question`, `outcome`, `cost_usd`, `sessions`, `session_costs`,
  `attempts`) is refused, on
  every event, so one name never means two things; use the event's own flag
  instead;
- the same key twice on one line is refused.

## Reading rules

A reader reads on past every line it cannot use, and `osti check` reports
every line either way:

| A line that | Readers | `osti check` |
| --- | --- | --- |
| is torn | skip it | lists it, exit 0 |
| is an unknown event | skip it | lists it, exit 0 |
| has a newer version | skip it | lists it, exit 0 |
| has an outcome this version does not know | keep it, with the outcome as text | passes it |
| names a session twice in a list | keep it | a problem, exit 1 |
| has `session_costs` naming a session not in `sessions`, or, alongside `cost_usd`, not pricing every session or not adding up to it | keep it | a problem, exit 1 |
| breaks this page in any other way | skip it, with a warning naming the line | a problem, exit 1 |

- **Unknown events** are skipped by readers, not errors, so a newer loop can
  write an event an older reader does not know.
- **A newer version**: a line whose `v` is above 1 is skipped the same way.
  Additions such as new fields, new events or new outcomes do not change
  `v`; only a change that would make a version 1 reader misread a line
  does.
- **A torn line** is one a writer did not finish: it is not a whole JSON
  object, because it stops in the middle of a JSON value, or in the middle
  of a character with what comes before stopping in the middle of a JSON
  value. It is usually the last line, with no newline. Before appending,
  `osti write` finishes a file that does not end in a newline by adding
  one, so a torn line stays on its own and stays torn; readers skip it
  wherever it is. A whole JSON object is never torn, newline or not: when
  it breaks this page it is reported like any other line.
- **Names given twice**: a writer names each session once in a list and
  gives each cap once (`osti write` refuses a line that does not), but a
  reader keeps such a line rather than lose the rest of the record. JSON
  readers keep one of two keys with the same name, so a cap given twice
  never reaches a reader.
- **Costs that do not match**: `osti write` writes `session_costs` that
  match the line's sessions and its `cost_usd`, and refuses a line that
  does not; a reader keeps such a line, with its fields as they are.
- **Anything else that does not match this page**, such as a known event
  missing a field, a field of the wrong type, a line that is not JSON or
  not UTF-8, or an empty line, is skipped by readers with a warning naming
  the line and what is wrong, so one bad line never blanks the rest of the
  record. The warning is not optional: the skipped line may have held an
  attempt's end or a cost, so what the reader shows may be missing it, and
  it says so rather than look whole. `osti check` reports each one with its
  line number, as a problem.

## Writing rules

- Each line is appended with one write, under an exclusive lock on the
  file, so two sessions writing at once never interleave.
- `osti write` checks the line against this page before writing it, so a
  line it writes always passes `osti check`.
- The line is written before the issue note is posted. If posting fails,
  the line stays, and `osti write` exits 3 saying so: do not run the same
  write again, or the record gets the line twice. Exit 1 means nothing was
  written: the write was refused, or the record could not be written.

## The outbox

A guarded session's sandbox may not write the records folder, by design:
the spend cap reads each session's latest cost from `attempt_ended` lines,
so a session that could write the record could write itself a $0 attempt.
So `osti write stage`, `draft` or `parked`, run in a worktree that holds
the session marker (`.claude/ostinato-session`, found as the guard finds
it: from the current folder, then from the folder in `CLAUDE_PROJECT_DIR`,
each upwards and short of the home folder), appends the line to
`.ostinato/outbox.jsonl` in that worktree instead, then posts the issue
note as usual. Every other event goes to the record as before. As for
the guard, the marker alone makes a session, whether or not
`OSTINATO_RUN` is set. When the search for the marker cannot finish (the
current folder is gone, or a folder in the worktree cannot be checked),
the line goes to the record, unless `OSTINATO_RUN` is set, when the write
is refused.
`osti guard install` adds `.ostinato/` to the repository's git exclude, so
the outbox never shows as a file to commit.

When the loop, outside the sandbox, runs `osti write attempt-ended ...
--cwd WORKTREE`, osti finds the folder holding the marker at or above
`WORKTREE` (from `--cwd` alone, never `CLAUDE_PROJECT_DIR` or the loop's
own folder, so a subfolder of the worktree still finds it) and drains
`.ostinato/outbox.jsonl` there first. With no marker above `--cwd`, it
says so on standard error and drains nothing. The
handed lines, in their order, and then `attempt_ended`, go into the record
in one write under its lock, and the outbox is removed. The session wrote
every byte of the outbox, so the drain trusts none of it:

- only `stage`, `draft` and `parked` lines are taken; any other event, an
  `attempt_ended` above all, is dropped with a warning;
- every priced field is dropped: `cost_usd`, `session_costs` and any extra
  field whose name speaks of a cost, a price, dollars or spend;
- `project` is dropped, and `run` and `attempt` are replaced with the
  loop's, so a line can never land in another run or attempt;
- `sessions` is dropped: the loop names the attempt's sessions on
  `attempt_ended`. So a handed `stage` line has no figures of its own;
  the attempt's `session_costs` still has them;
- a line naming another item than the `attempt_ended` is dropped;
- a line whose `at` is after the `attempt_ended` line's `at`, or before
  the `at` of the record's latest `picked` line for the same run, item
  and attempt (any attempt, when `attempt_ended` names none), is dropped.
  This keeps out an outbox left by an earlier attempt that ended without
  `--cwd`: its lines are older than the new attempt's `picked`. With no
  such `picked` line, or when the latest one's `at` is not a time, the
  drain cannot tell, so the outbox is left as it is and nothing is
  drained. A stale line that claims a time inside the
  window still gets through, but it says nothing the session could not
  have said itself;
- an outbox that is a symbolic link, sits in a `.ostinato` that is one, is
  not a plain file, has another hard link, or holds more than 64 KiB is
  left as it is and nothing is drained;
- a torn or malformed line is dropped with a warning.

Before reading it, the drain renames the outbox to a private name in the
same folder (`.outbox-PID-NANOS.draining`), opens that without following
a link or waiting on a FIFO, and checks through the handle that it is the
plain file it looked at. A line the session appends after that goes to a
new outbox for the next drain. The renamed file is removed once the record
is written; if it cannot be, it stays, but is never drained again. So the
drain is at most once: if the record cannot be written after the rename,
the handed lines are lost, and a check that fails after the rename leaves
the file under its private name, which the warning names.

Each warning is one line on standard error. A drain problem never stops
`attempt_ended` being written. With no `--cwd`, as when an attempt fails
before its session starts, nothing is drained and the outbox stays. The
handed lines reach the record when the attempt ends, not as they happen.

## The issue note

`picked`, `stage`, `draft`, `parked` and `attempt-ended` also post a note
on the item's issue through gh, in the same call, unless `--no-note` is
given; the run's own events post none. The note goes to the issue `--url`
links to when it is a github.com (or www.github.com) issue or pull request
link, otherwise to the project's owner, the key's repo and the key's
number, so `intrada#2806` in `jonyardley/intrada` is issue 2806 of
`jonyardley/intrada`. A note on a pull request goes through
`gh issue comment` with the pull request's number, which gh takes as
well. These need `--no-note`, and without it are refused before the line
is written:

- a key with no number and no GitHub link;
- a github.com link that is not `/owner/repo/issues/N` or
  `/owner/repo/pull/N`, such as a discussion or a pull request's files,
  rather than the note going to the key's issue instead;
- an issue gh would refuse, such as a repo name starting with a dash.

Without `--body` or `--body-file`, the note is one heading and a line:

| Event | Usual note |
| --- | --- |
| picked | **Ostinato: picked**, then "Attempt 1." |
| stage | **Ostinato: built**, named for the stage |
| draft | **Ostinato: draft**, then "Draft pull request intrada#2848." |
| parked | **Ostinato: parked** (the reason), then the question |
| attempt-ended | **Ostinato: attempt 1 ended, draft** |

`--body TEXT` or `--body-file PATH` (`-` reads standard input) posts the
text as it is in place of the usual note, so the caller writes the heading,
the summary, the pull request's link and its CI state. An empty note is
refused before the line is written.

## An example

One issue from ready to a draft pull request, with an illustrative cost:

```json
{"v":1,"at":"2026-11-13T14:22:30Z","run":"r-1422","event":"run_started","project":"jonyardley/intrada","caps":{"issues":3,"session_hours":3,"silence_min":45,"spend_24h_usd":150}}
{"v":1,"at":"2026-11-13T14:22:47Z","run":"r-1422","event":"picked","item":"intrada#2806","url":"https://github.com/jonyardley/intrada/issues/2806","attempt":1}
{"v":1,"at":"2026-11-13T14:23:31Z","run":"r-1422","event":"stage","item":"intrada#2806","stage":"brief","attempt":1,"sessions":["9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11"]}
{"v":1,"at":"2026-11-13T14:39:48Z","run":"r-1422","event":"draft","item":"intrada#2806","pr":"intrada#2848","attempt":1,"sessions":["9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11"]}
{"v":1,"at":"2026-11-13T14:40:05Z","run":"r-1422","event":"attempt_ended","item":"intrada#2806","outcome":"draft","cost_usd":11.42,"attempt":1,"sessions":["9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11"],"session_costs":{"9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11":11.42}}
{"v":1,"at":"2026-11-13T14:40:06Z","run":"r-1422","event":"run_ended","attempts":1}
```

fixtures/records holds whole records written by hand: this run in full, a
parked attempt that is picked again, a record with a torn last line, a
standing team, a run that crashed and was closed by the next with the newest
still running (every park code added for Intrada's loop appears in it), and
a record with one malformed line in the middle.
