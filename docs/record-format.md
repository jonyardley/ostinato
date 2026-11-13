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
| `at` | text | When it happened, in UTC: `2026-11-13T14:02:11Z`. Fractions of a second are allowed when reading; `osti write` writes whole seconds |
| `run` | text, not empty | The run the line belongs to, named by the loop, such as `r-1402` |
| `event` | text | What happened: one of the events below |

`osti write` puts these four first, then the event's own fields, then any
extra fields, but a reader must not rely on the order.

## Runs, attempts and sessions

A run is one go of a loop, from `run_started` to `run_ended`. Within a run,
the loop makes attempts at items; an attempt starts at `picked` and ends at
`attempt_ended`, and the same item may be attempted again, in the same run
or a later one, with the next attempt number. An attempt runs one or more
Claude Code sessions, named by their session ids.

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
names each session once, with no spaces in an id.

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
usual ones are `brief`, `built`, `reviewed` and `qa`, and a standing team
might add `criteria` or `retro`.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `stage` | text, not empty | The stage's name |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | The sessions behind this stage |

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
| `reason` | code | Why, as a short code of lower case letters, digits, underscores and dashes, so the weekly report can count them. Codes in use: `permission_prompt`, `needs_decision`, `silence`, `time_cap`, `spend_cap`, `sensitive_diff`, `no_draft` |
| `question` | text, not empty | The question for the owner |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | The sessions behind it |

### attempt_ended

An attempt at an item ended.

| Field | Type | Holds |
| --- | --- | --- |
| `item` | key | The item |
| `url` | text, optional | Its link |
| `outcome` | text | One of `draft`, `parked`, `stalled`, `capped`, `failed`, `cancelled` |
| `cost_usd` | number zero or more, optional | What the attempt's sessions cost at API prices: a weight, never a bill |
| `attempt` | whole number from 1, optional | Which attempt |
| `sessions` | list of text, optional | Every session the attempt ran |

`osti write attempt-ended` prices each named session through the price
crate and writes the sum, rounded to four decimal places. It leaves
`cost_usd` out when there are no sessions, when any one session cannot be
priced (for any reason), or when any session used a model with no price, so
a cost is never a partial sum. `--cost-usd` gives the cost directly and
`--no-price` leaves it out.

### run_ended

The run ended.

| Field | Type | Holds |
| --- | --- | --- |
| `attempts` | whole number, optional | How many attempts the run made |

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
  `question`, `outcome`, `cost_usd`, `sessions`, `attempts`) is refused, on
  every event, so one name never means two things; use the event's own flag
  instead;
- the same key twice on one line is refused.

## Reading rules

- **Unknown events** are skipped by readers, not errors, so a newer loop can
  write an event an older reader does not know. `osti check` lists them, but
  does not fail on them.
- **A newer version**: a line whose `v` is above 1 is skipped the same way.
  Additions such as new fields or new events do not change `v`; only a
  change that would make a version 1 reader misread a line does.
- **A torn line** is one a writer did not finish: the last line, when it
  has no newline and is not a whole JSON object, or any line that stops in
  the middle of a JSON value or of a character. Readers skip it, wherever
  it is, and `osti check` lists it without failing. Before appending, `osti
  write` finishes a file that does not end in a newline by adding one, so a
  torn line stays torn rather than running into the next line.
- **Anything else that does not match this page**, such as a known event
  missing a field, a field of the wrong type or a line that is not JSON, is
  an error for readers, and `osti check` reports it with its line number.

## Writing rules

- Each line is appended with one write, under an exclusive lock on the
  file, so two sessions writing at once never interleave.
- `osti write` checks the line against this page before writing it, so a
  line it writes always passes `osti check`.
- The line is written before the issue note is posted. If posting fails,
  the line stays, and `osti write` exits 1 saying so: do not run the same
  write again, or the record gets the line twice.

## The issue note

`picked`, `stage`, `draft`, `parked` and `attempt-ended` also post a note
on the item's issue through gh, in the same call, unless `--no-note` is
given; the run's own events post none. The note goes to the issue `--url`
links to when it is a github.com issue or pull request link, otherwise to
the project's owner, the key's repo and the key's number, so
`intrada#2806` in `jonyardley/intrada` is issue 2806 of
`jonyardley/intrada`. A key with no number and no GitHub link needs
`--no-note`.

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
{"v":1,"at":"2026-11-13T14:40:05Z","run":"r-1422","event":"attempt_ended","item":"intrada#2806","outcome":"draft","cost_usd":11.42,"attempt":1,"sessions":["9f1c2a4e-0b7d-4c55-8e21-3a6d5b0c7e11"]}
{"v":1,"at":"2026-11-13T14:40:06Z","run":"r-1422","event":"run_ended","attempts":1}
```

fixtures/records holds whole records written by hand: this run in full, a
parked attempt that is picked again, a record with a torn last line, and a
standing team.
