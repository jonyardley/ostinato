# Decisions

One row per decision about the loop, newest first, with the open ones after
the 27 Nov rows that raised them. An open decision names its lean. docs/loop.md is the design these
shape.

| Date | Decision | Chosen | Turned down | Link |
| --- | --- | --- | --- | --- |
| 27 Nov 2026 | Where the loop runs | Revive Ostinato's loop, taken out of Intrada on 19 Nov, on handwritten-daily-notes | Claude's GitHub Action, Machinist | [hdn#12, decision 1](https://github.com/jonyardley/handwritten-daily-notes/issues/12#issuecomment-7217889981) |
| 27 Nov 2026 | How the owner marks an issue ready | The ready label, added by the owner after the plan's last edit, on a plan with its sections | A board column, an approval reply | [hdn#12, decision 2](https://github.com/jonyardley/handwritten-daily-notes/issues/12#issuecomment-7217998051) |
| 27 Nov 2026 | Which changes wait for the owner | A written risk policy about what a change does, checked by a reviewer that did not build it, enforced by a required check; unsure means wait; two weeks of marking first | A list of risky folders, the owner reviewing everything, Claude Approvals | [hdn#12, decision 3](https://github.com/jonyardley/handwritten-daily-notes/issues/12#issuecomment-7218089823) |
| 27 Nov 2026 | How the loop improves itself | A retro per slice: product lessons in the project's docs in the same pull request, loop lessons as their own pull request; seen twice becomes a lint or test; a weekly tidy and report | The owner curating every lesson weekly, a loop that edits its own rules | [hdn#12, decision 4](https://github.com/jonyardley/handwritten-daily-notes/issues/12#issuecomment-7218120136) |
| 27 Nov 2026 | What the loop does when it needs the owner | Park the issue with needs-owner and one question, carry on; a limit stops the whole run | Stopping everything until the owner answers, carrying on with a flagged best guess | [hdn#12, decision 5](https://github.com/jonyardley/handwritten-daily-notes/issues/12#issuecomment-7218272426) |
| 27 Nov 2026 | What a project supplies | One `ostinato/` folder at its root (docs/project-file.md) | None recorded | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 27 Nov 2026 | Where the loop reads the project's settings | From origin/main, never the worktree, so a session cannot change its own rules | None recorded | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 27 Nov 2026 | The merge exception to the global "never merge" rule | Written into Jon's global rules: after two weeks of marking, GitHub may auto-merge a loop pull request whose required risk check passed; no session merges by hand | Deciding after the marking, never auto-merging | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 27 Nov 2026 | Who gives the risk verdict | A GitHub Action reading the policy from main, on Jon's subscription through a token from `claude setup-token` stored as a repository secret; no API key or API billing | An Action with its own API key, the loop posting a status under a second identity | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 27 Nov 2026 | How loop sessions are kept from the owner's logins | Keep Claude Code's sandbox, confirmed after handwriting data raised it again | A separate macOS user | [#18](https://github.com/jonyardley/ostinato/issues/18) |
| 27 Nov 2026 | Shell first or Rust first | Rust first: lanes 3a and 3b build the loop in Rust and fold in the old lanes 7 and 8, so nothing is written to be deleted | Reviving the old shell loop inside osti, then porting it | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 27 Nov 2026 | Where the generic prompts live | Compiled into osti, so a project's files stay the same whatever the loop is written in | None recorded | [#61](https://github.com/jonyardley/ostinato/issues/61) |
| 14 Nov 2026 | How loop sessions are kept from the owner's logins | Claude Code's sandbox | A separate macOS user | [docs/guards.md, The sandbox](guards.md#the-sandbox) |
| 12 Nov 2026 | The loop's caps | 3 hours a session, 45 minutes of silence, 3 issues a run, $150 in 24 hours | None recorded | Intrada's crew loop spec, `git show 77c595a^:specs/crew-loop.md` in Intrada |
