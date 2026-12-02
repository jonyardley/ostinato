# The milestone run

How to run the milestone (#66) on handwritten-daily-notes: what must be
true first, the one command, what to check afterwards, and the tag.

## First

- Main on handwritten-daily-notes needs one approving review, with Jon's
  admin bypass. Its "Protect main" ruleset had both on 2 Dec 2026;
  check it has not changed.
- jonyardley/handwritten-daily-notes#15 is finished, and the project's
  `ostinato/` folder passes `osti project check`, after a `git fetch` in
  its main checkout.
- The first issue, jonyardley/handwritten-daily-notes#24 ("The docs check
  catches links to headings that don't exist"), has an approved plan and
  the ready label, added after the plan's last edit. On 2 Dec 2026 it had
  the plan's sections but no label.
- osti is installed from main (`just install` in a clone of this repo).
- `OSTINATO_CLAUDE` is set to the claude program itself, and `claude` is
  on `PATH`. [docs/loop.md, First run](loop.md#first-run) lists the
  variables.

## The command

From the project's main checkout, after `git fetch`:

    osti loop --issue 24

Bare `osti loop` picks the oldest ready issue instead. The project's
`issues_per_run` is 1, so either builds one issue. The loop runs the
probe before the builder starts and stops the attempt if it fails.

## Afterwards

- The record, `jonyardley__handwritten-daily-notes.jsonl`
  ([docs/record-format.md](record-format.md), Where it lives), passes
  `osti check --project jonyardley/handwritten-daily-notes`, and its
  `attempt_ended` line has a `cost_usd`.
- The issue ends in a draft pull request opened by ostinato-agent, or
  parked with one question in a comment by ostinato-agent.
- GitHub refuses the agent a merge on a throwaway ready pull request.

## The tag

Once all of that holds, tag v0.1.0 on main, as
[docs/project-file.md](project-file.md), Pinning, describes. The project's
`osti = "0.1"` already matches it.
