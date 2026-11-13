# Guards

An unattended Ostinato session takes an item as far as a draft pull request
and no further. Marking it ready and merging stay the owner's. `osti guard`
is the Claude Code hook that holds that line: it runs before every shell
command the session sends, and refuses the ones that would cross it.

## Step 1: can a loop give a background session its guards?

The question: can a loop give a background session (`claude --bg`) its
guards without the owner's personal settings in ~/.claude? Two candidates,
both checked on 13 November 2026 with Claude Code 2.1.323, each with one
throwaway background session in a scratch folder.

**Both work.** The worktree's own `.claude/settings.local.json` is read by a
background session started in that folder, and so is a settings file passed
with `--settings` at launch.

### What was run

Candidate A, the folder's local settings. A scratch folder held only
`.claude/settings.local.json`, with a `SessionStart` hook and a
`PreToolUse` hook on Bash, each writing its standard input to a file in the
folder and doing nothing else. From that folder:

    claude --bg --model haiku "Run the shell command 'echo probe' with the Bash tool once, then stop. Do nothing else."

Within a few seconds both files appeared. The `PreToolUse` file held the
event Claude Code sends:

    {"session_id": "...", "transcript_path": "...", "cwd": "<the scratch folder>",
     "permission_mode": "auto", "hook_event_name": "PreToolUse",
     "tool_name": "Bash", "tool_input": {"command": "echo probe", "description": "..."},
     "tool_use_id": "..."}

Candidate B, a flag at launch. A second, empty scratch folder; the settings
file sat outside it and was passed by path. Its `PreToolUse` hook wrote the
event and the value of an environment variable set only on the launch
command to a file, then exited 2 to refuse:

    OSTINATO_PROBE=inherited claude --bg --model haiku --settings <file> "Run the shell command 'echo probe' ..."

The file appeared holding the event and `env=inherited`, and the session's
own output said the command "was refused by a pre-tool hook before it ran".

Both sessions were stopped with `claude stop` as soon as the files
appeared, and `claude agents --json` listed neither afterwards.

### What it proves

- A background session reads `.claude/settings.local.json` from the folder
  it starts in, so `osti guard install --worktree PATH` can give it the
  guard with nothing in ~/.claude. This is the route Ostinato uses.
- `--settings` at launch works too, for a loop that cannot write into the
  worktree.
- Exit 2 from a `PreToolUse` hook refuses the command in a background
  session, as it does in the foreground.
- An environment variable on the launch command reached the session's
  hooks. Both launches printed "Starting background service", so this
  shows only that a freshly started service passes the launcher's
  environment on; it does not show that one already running does. The
  marker file below is the signal to rely on, and either one is enough
  to guard a session.
- The owner's own hooks in ~/.claude still run as well; the guard adds to
  them and does not replace them.

### Limits of the check

- The scratch folders were plain folders, not git worktrees. A worktree is
  a folder too, so nothing here should differ, but it was not run in one.
- The brief asked for one session; two were run, one per candidate, so
  each candidate has its own evidence. Candidate B's hook also refused the
  command (exit 2) as well as writing its file, to show a refusal holds in
  the background.
