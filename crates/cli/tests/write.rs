//! `osti write`, through the built osti. Owned by lane A.
//!
//! Every run happens in a sandbox: a fresh temporary `OSTINATO_HOME` and
//! `HOME`, the loop's own variables cleared, and `PATH` holding only a fake
//! gh that writes down what it was asked. So no test can post to a real
//! issue, even one that forgets `--no-note`.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::error::Error;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use ostinato_record::{Event, Line, Outcome, read};

type TestResult = Result<(), Box<dyn Error>>;

/// A gh that appends its arguments and standard input to `$FAKE_GH_LOG`,
/// and fails when `$FAKE_GH_FAIL` is set. Shell builtins only, since `PATH`
/// holds nothing else.
const FAKE_GH: &str = r#"#!/bin/sh
{
  printf 'args:'
  for arg in "$@"; do printf ' [%s]' "$arg"; done
  printf '\n'
  while IFS= read -r line || [ -n "$line" ]; do printf 'stdin: %s\n' "$line"; done
} >> "$FAKE_GH_LOG"
if [ -n "$FAKE_GH_FAIL" ]; then
  printf 'HTTP 502: the fake gh was told to fail\n' >&2
  exit 1
fi
"#;

const AT: &str = "2026-11-13T14:23:31Z";

/// What gh is asked when a note goes on intrada#2806.
const COMMENT_2806: &str =
    "args: [issue] [comment] [2806] [--repo] [jonyardley/intrada] [--body-file] [-]\n";

/// A temporary home, records folder and fake gh, removed when dropped.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Result<Self, Box<dyn Error>> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "ostinato-write-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        if root.exists() {
            std::fs::remove_dir_all(&root)?;
        }
        for dir in ["home", "records", "bin"] {
            std::fs::create_dir_all(root.join(dir))?;
        }
        let gh = root.join("bin/gh");
        std::fs::write(&gh, FAKE_GH)?;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))?;
        Ok(Self { root })
    }

    /// Runs osti in the sandbox with `args`, `stdin` and `env` on top.
    fn osti(
        &self,
        args: &[&str],
        stdin: &str,
        env: &[(&str, &str)],
    ) -> Result<Output, Box<dyn Error>> {
        self.osti_in(&self.root, args, stdin, env)
    }

    /// [`Sandbox::osti`] with `dir` as the current folder.
    fn osti_in(
        &self,
        dir: &std::path::Path,
        args: &[&str],
        stdin: &str,
        env: &[(&str, &str)],
    ) -> Result<Output, Box<dyn Error>> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_osti"))
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", self.root.join("bin"))
            .env("HOME", self.root.join("home"))
            .env("OSTINATO_HOME", self.root.join("records"))
            .env("FAKE_GH_LOG", self.root.join("gh.log"))
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("osti has no standard input")?
            .write_all(stdin.as_bytes())?;
        Ok(child.wait_with_output()?)
    }

    /// `osti write --project jonyardley/intrada --run r-1422 --at AT` and
    /// then `args`.
    fn write(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        self.write_with(args, "", &[])
    }

    fn write_with(
        &self,
        args: &[&str],
        stdin: &str,
        env: &[(&str, &str)],
    ) -> Result<Output, Box<dyn Error>> {
        let mut line = vec![
            "write",
            "--project",
            "jonyardley/intrada",
            "--run",
            "r-1422",
            "--at",
            AT,
        ];
        line.extend_from_slice(args);
        self.osti(&line, stdin, env)
    }

    fn record(&self) -> PathBuf {
        self.root.join("records/jonyardley__intrada.jsonl")
    }

    /// The record's lines, as text.
    fn record_text(&self) -> Result<String, Box<dyn Error>> {
        Ok(std::fs::read_to_string(self.record())?)
    }

    fn lines(&self) -> Result<Vec<Line>, Box<dyn Error>> {
        Ok(read(&self.record())?.lines)
    }

    /// What the fake gh was asked, or nothing when it never ran.
    fn gh_log(&self) -> Result<String, Box<dyn Error>> {
        let log = self.root.join("gh.log");
        if !log.exists() {
            return Ok(String::new());
        }
        Ok(std::fs::read_to_string(log)?)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Asserts osti succeeded and printed nothing.
fn assert_quiet_success(out: &Output) {
    assert!(out.status.success(), "stderr: {}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "");
}

/// Asserts osti failed with exit 1 and said `says` on standard error.
fn assert_refused(out: &Output, says: &str) {
    assert_eq!(out.status.code(), Some(1), "stderr: {}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(says), "expected {says:?} in {stderr:?}");
}

/// Asserts osti wrote the line but could not post the note: exit 3, and
/// `says` on standard error.
fn assert_note_not_posted(out: &Output, says: &str) {
    assert_eq!(out.status.code(), Some(3), "stderr: {}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(says), "expected {says:?} in {stderr:?}");
}

#[test]
fn a_stage_writes_its_line_and_posts_its_note_in_one_call() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&["stage", "built", "--item", "intrada#2806"])?;
    assert_quiet_success(&out);
    assert_eq!(
        sandbox.record_text()?,
        format!(
            "{{\"v\":1,\"at\":\"{AT}\",\"run\":\"r-1422\",\"event\":\"stage\",\"item\":\"intrada#2806\",\"stage\":\"built\"}}\n"
        )
    );
    assert_eq!(
        sandbox.gh_log()?,
        format!("{COMMENT_2806}stdin: **Ostinato: built**\n")
    );
    Ok(())
}

/// One write of every event, with every flag it takes.
const EVERY_EVENT: [&[&str]; 7] = [
    &[
        "run-started",
        "--cap",
        "issues=3",
        "--cap",
        "spend_24h_usd=150",
        "--field",
        "shape=loop",
    ],
    &[
        "picked",
        "--item",
        "intrada#2806",
        "--url",
        "https://github.com/jonyardley/intrada/issues/2806",
        "--attempt",
        "2",
    ],
    &[
        "stage",
        "brief",
        "--item",
        "intrada#2806",
        "--attempt",
        "2",
        "--session",
        "s-1",
        "--field",
        "seat=lead",
    ],
    &[
        "draft",
        "--item",
        "intrada#2806",
        "--pr",
        "intrada#2848",
        "--attempt",
        "2",
        "--session",
        "s-1",
    ],
    &[
        "parked",
        "--item",
        "intrada#2806",
        "--reason",
        "needs_decision",
        "--question",
        "Which \"ready\" wins?\nThe old or the new?",
        "--session",
        "s-1",
    ],
    &[
        "attempt_ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
        "--cost-usd",
        "38.2",
        "--attempt",
        "2",
        "--session",
        "s-1",
        "--session",
        "s-2",
    ],
    &["run_ended", "--attempts", "1"],
];

#[test]
fn every_event_writes_a_line_that_passes_check() -> TestResult {
    let sandbox = Sandbox::new()?;
    for event in EVERY_EVENT {
        let mut args = vec!["--no-note"];
        args.extend_from_slice(event);
        assert_quiet_success(&sandbox.write(&args)?);
    }
    assert_eq!(sandbox.gh_log()?, "", "--no-note posts nothing");
    let check = sandbox.osti(&["check", "--project", "jonyardley/intrada"], "", &[])?;
    assert!(check.status.success(), "{}", text(&check.stdout));
    assert!(text(&check.stdout).contains("7 lines match version 1 of the format, no problems"));
    let lines = sandbox.lines()?;
    let names: Vec<&str> = lines.iter().map(|line| line.event.name()).collect();
    assert_eq!(
        names,
        [
            "run_started",
            "picked",
            "stage",
            "draft",
            "parked",
            "attempt_ended",
            "run_ended"
        ]
    );
    let mut lines = lines.into_iter();
    let first = lines.next().ok_or("no first line")?;
    assert_eq!(
        first.event,
        Event::RunStarted {
            project: "jonyardley/intrada".to_owned(),
            caps: vec![
                ("issues".to_owned(), 3.0),
                ("spend_24h_usd".to_owned(), 150.0)
            ],
        }
    );
    assert_eq!(
        first.extra.get("shape").and_then(|v| v.as_str()),
        Some("loop")
    );
    let parked = lines.nth(3).ok_or("no parked line")?;
    assert!(matches!(
        parked.event,
        Event::Parked { ref question, .. } if question == "Which \"ready\" wins?\nThe old or the new?"
    ));
    let ended = lines.next().ok_or("no attempt_ended line")?;
    assert_eq!(
        ended.event,
        Event::AttemptEnded {
            item: "intrada#2806".to_owned(),
            url: None,
            outcome: Outcome::Draft,
            cost_usd: Some(38.2),
            attempt: Some(2),
            sessions: vec!["s-1".to_owned(), "s-2".to_owned()],
            session_costs: BTreeMap::new(),
        }
    );
    Ok(())
}

#[test]
fn the_record_is_named_for_the_project_under_ostinato_home() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(
        &["write", "--no-note", "run-ended"],
        "",
        &[
            ("OSTINATO_PROJECT", "Example/Notes-App"),
            ("OSTINATO_RUN", "r-9"),
        ],
    )?;
    assert_quiet_success(&out);
    let lines = read(&sandbox.root.join("records/example__notes-app.jsonl"))?.lines;
    assert_eq!(lines.len(), 1);
    assert!(lines.iter().all(|line| line.run == "r-9"));
    Ok(())
}

#[test]
fn without_ostinato_home_records_go_under_home() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write_with(&["--no-note", "run-ended"], "", &[("OSTINATO_HOME", "")])?;
    assert_quiet_success(&out);
    let path = sandbox
        .root
        .join("home/.local/state/ostinato/records/jonyardley__intrada.jsonl");
    assert_eq!(read(&path)?.lines.len(), 1);
    Ok(())
}

#[test]
fn lines_are_appended_in_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    for stage in ["brief", "built", "reviewed", "qa"] {
        assert_quiet_success(&sandbox.write(&[
            "stage",
            stage,
            "--item",
            "intrada#2806",
            "--no-note",
        ])?);
    }
    let stages: Vec<String> = sandbox
        .lines()?
        .into_iter()
        .filter_map(|line| match line.event {
            Event::Stage { stage, .. } => Some(stage),
            _ => None,
        })
        .collect();
    assert_eq!(stages, ["brief", "built", "reviewed", "qa"]);
    Ok(())
}

#[test]
fn fields_are_written_as_text_exactly_as_given() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&[
        "--no-note",
        "run-ended",
        "--field",
        "tokens=1200",
        "--field",
        "note=a=b",
        "--field",
        "empty=",
    ])?;
    assert_quiet_success(&out);
    assert_eq!(
        sandbox.record_text()?,
        format!(
            "{{\"v\":1,\"at\":\"{AT}\",\"run\":\"r-1422\",\"event\":\"run_ended\",\"empty\":\"\",\"note\":\"a=b\",\"tokens\":\"1200\"}}\n"
        )
    );
    Ok(())
}

#[test]
fn a_field_the_format_names_is_refused_on_every_event() -> TestResult {
    let sandbox = Sandbox::new()?;
    for name in ostinato_record::KNOWN_FIELDS {
        let field = format!("{name}=x");
        let out = sandbox.write(&["--no-note", "run-ended", "--field", &field])?;
        assert_refused(&out, "is a field the format names");
    }
    let out = sandbox.write(&[
        "stage",
        "qa",
        "--item",
        "intrada#2806",
        "--field",
        "item=intrada#1",
    ])?;
    assert_refused(&out, "use the event's own flag");
    assert!(!sandbox.record().exists(), "nothing was written");
    assert_eq!(sandbox.gh_log()?, "", "and nothing was posted");
    Ok(())
}

#[test]
fn a_field_given_twice_is_refused() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&["--no-note", "run-ended", "--field", "a=1", "--field", "a=2"])?;
    assert_refused(&out, "--field a is given twice");
    assert!(!sandbox.record().exists());
    Ok(())
}

#[test]
fn the_project_and_run_are_needed() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(
        &["write", "--run", "r-1", "--no-note", "run-ended"],
        "",
        &[],
    )?;
    assert_refused(&out, "--project");
    let out = sandbox.osti(
        &["write", "--project", "o/r", "--no-note", "run-ended"],
        "",
        &[],
    )?;
    assert_refused(&out, "--run");
    let out = sandbox.osti(
        &[
            "write",
            "--project",
            "o",
            "--run",
            "r",
            "--no-note",
            "run-ended",
        ],
        "",
        &[],
    )?;
    assert_refused(&out, "owner/repo");
    assert_eq!(std::fs::read_dir(sandbox.root.join("records"))?.count(), 0);
    Ok(())
}

#[test]
fn the_time_is_now_unless_given_and_must_be_utc() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(
        &[
            "write",
            "--project",
            "jonyardley/intrada",
            "--run",
            "r",
            "--no-note",
            "run-ended",
        ],
        "",
        &[],
    )?;
    assert_quiet_success(&out);
    let lines = sandbox.lines()?;
    let at = lines.first().map(|line| line.at.clone()).ok_or("no line")?;
    assert!(ostinato_record::utc_seconds(&at).is_some(), "{at}");
    assert!(at.ends_with('Z') && !at.contains('.'), "{at}");
    for bad in ["yesterday", "2026-11-13T14:23:31+01:00", "2026-11-13"] {
        let out = sandbox.osti(
            &[
                "write",
                "--project",
                "jonyardley/intrada",
                "--run",
                "r",
                "--no-note",
                "--at",
                bad,
                "run-ended",
            ],
            "",
            &[],
        )?;
        assert_refused(&out, "--at must be a UTC time");
    }
    assert_eq!(sandbox.lines()?.len(), 1);
    Ok(())
}

#[test]
fn a_fraction_of_a_second_is_dropped() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(
        &[
            "write",
            "--project",
            "jonyardley/intrada",
            "--run",
            "r",
            "--no-note",
            "--at",
            "2026-11-13T14:23:31.987Z",
            "run-ended",
        ],
        "",
        &[],
    )?;
    assert_quiet_success(&out);
    assert!(
        sandbox
            .record_text()?
            .starts_with(r#"{"v":1,"at":"2026-11-13T14:23:31Z","#)
    );
    Ok(())
}

#[test]
fn a_bad_value_is_refused_before_anything_happens() -> TestResult {
    let sandbox = Sandbox::new()?;
    let refused: [(&[&str], &str); 5] = [
        (
            &[
                "parked",
                "--item",
                "intrada#2806",
                "--reason",
                "Needs a decision",
                "--question",
                "q",
            ],
            "reason must be a code",
        ),
        (&["stage", "qa", "--item", "2806"], "item must be a key"),
        (
            &["stage", " ", "--item", "intrada#2806"],
            "stage must not be empty",
        ),
        (
            &["draft", "--item", "intrada#2806", "--pr", "2848"],
            "pr must be a key",
        ),
        (
            &["picked", "--item", "intrada#2806", "--url", "github.com/x"],
            "url must be",
        ),
    ];
    for (args, says) in refused {
        assert_refused(&sandbox.write(args)?, says);
    }
    assert!(!sandbox.record().exists());
    assert_eq!(sandbox.gh_log()?, "");
    Ok(())
}

#[test]
fn each_noted_event_has_its_usual_note() -> TestResult {
    let sandbox = Sandbox::new()?;
    let cases: [(&[&str], &str); 4] = [
        (
            &["picked", "--item", "intrada#2806", "--attempt", "2"],
            "stdin: **Ostinato: picked**\nstdin: \nstdin: Attempt 2.\n",
        ),
        (
            &["draft", "--item", "intrada#2806", "--pr", "intrada#2848"],
            "stdin: **Ostinato: draft**\nstdin: \nstdin: Draft pull request intrada#2848.\n",
        ),
        (
            &[
                "parked",
                "--item",
                "intrada#2806",
                "--reason",
                "permission_prompt",
                "--question",
                "May it run the migration?",
            ],
            "stdin: **Ostinato: parked** (permission_prompt)\nstdin: \nstdin: May it run the migration?\n",
        ),
        (
            &[
                "attempt-ended",
                "--item",
                "intrada#2806",
                "--outcome",
                "stalled",
                "--attempt",
                "2",
                "--no-price",
            ],
            "stdin: **Ostinato: attempt 2 ended, stalled**\n",
        ),
    ];
    for (args, note) in cases {
        let before = sandbox.gh_log()?;
        assert_quiet_success(&sandbox.write(args)?);
        let after = sandbox.gh_log()?;
        assert_eq!(
            after.strip_prefix(&before),
            Some(format!("{COMMENT_2806}{note}").as_str())
        );
    }
    assert_eq!(sandbox.lines()?.len(), 4);
    Ok(())
}

#[test]
fn run_lines_post_no_note() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_quiet_success(&sandbox.write(&["run-started", "--cap", "issues=3"])?);
    assert_quiet_success(&sandbox.write(&["run-ended", "--attempts", "0"])?);
    assert_eq!(sandbox.gh_log()?, "");
    assert_eq!(sandbox.lines()?.len(), 2);
    Ok(())
}

#[test]
fn a_full_note_comes_from_body_or_a_file_or_standard_input() -> TestResult {
    let sandbox = Sandbox::new()?;
    let note = "**Ostinato: built**\n\nOne slice.\n\nDraft intrada#2848, CI green.";
    let posted = format!(
        "{COMMENT_2806}stdin: **Ostinato: built**\nstdin: \nstdin: One slice.\nstdin: \nstdin: Draft intrada#2848, CI green.\n"
    );
    let file = sandbox.root.join("note.md");
    std::fs::write(&file, note)?;
    let file = file.to_str().ok_or("temporary path is not UTF-8")?;
    let ways: [(&[&str], &str); 3] = [
        (&["--body", note], ""),
        (&["--body-file", file], ""),
        (&["--body-file", "-"], note),
    ];
    for (flags, stdin) in ways {
        let before = sandbox.gh_log()?;
        let mut args = vec!["stage", "built", "--item", "intrada#2806"];
        args.extend_from_slice(flags);
        assert_quiet_success(&sandbox.write_with(&args, stdin, &[])?);
        assert_eq!(
            sandbox.gh_log()?.strip_prefix(&before),
            Some(posted.as_str())
        );
    }
    assert_eq!(sandbox.lines()?.len(), 3);
    Ok(())
}

#[test]
fn an_empty_or_missing_note_is_refused_before_the_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&["stage", "built", "--item", "intrada#2806", "--body", " \n"])?;
    assert_refused(&out, "the note is empty");
    let out = sandbox.write_with(
        &[
            "stage",
            "built",
            "--item",
            "intrada#2806",
            "--body-file",
            "-",
        ],
        "",
        &[],
    )?;
    assert_refused(&out, "the note is empty");
    let missing = sandbox.root.join("no-such-note.md");
    let missing = missing.to_str().ok_or("temporary path is not UTF-8")?;
    let out = sandbox.write(&[
        "stage",
        "built",
        "--item",
        "intrada#2806",
        "--body-file",
        missing,
    ])?;
    assert_refused(&out, "could not read the note");
    assert!(!sandbox.record().exists());
    assert_eq!(sandbox.gh_log()?, "");
    Ok(())
}

#[test]
fn a_failed_note_keeps_the_line_and_says_so() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write_with(
        &["stage", "built", "--item", "intrada#2806"],
        "",
        &[("FAKE_GH_FAIL", "1")],
    )?;
    assert_note_not_posted(&out, "the line is written to");
    assert_note_not_posted(&out, "HTTP 502: the fake gh was told to fail");
    assert_note_not_posted(&out, "Do not write the line again");
    assert_eq!(text(&out.stderr).lines().count(), 1);
    assert_eq!(sandbox.lines()?.len(), 1);
    Ok(())
}

#[test]
fn a_missing_gh_keeps_the_line_and_says_so() -> TestResult {
    let sandbox = Sandbox::new()?;
    std::fs::remove_file(sandbox.root.join("bin/gh"))?;
    let out = sandbox.write(&["stage", "built", "--item", "intrada#2806"])?;
    assert_note_not_posted(&out, "could not run gh");
    assert_eq!(sandbox.lines()?.len(), 1);
    Ok(())
}

#[test]
fn the_link_decides_which_issue_gets_the_note() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&[
        "stage",
        "built",
        "--item",
        "intrada#2806",
        "--url",
        "https://github.com/someone/elsewhere/issues/9",
    ])?;
    assert_quiet_success(&out);
    assert!(
        sandbox
            .gh_log()?
            .starts_with("args: [issue] [comment] [9] [--repo] [someone/elsewhere] ")
    );
    // A link that is not a GitHub issue leaves the key to decide.
    let before = sandbox.gh_log()?;
    let out = sandbox.write(&[
        "stage",
        "qa",
        "--item",
        "intrada#2806",
        "--url",
        "https://example.com/t/2806",
    ])?;
    assert_quiet_success(&out);
    assert!(
        sandbox
            .gh_log()?
            .strip_prefix(&before)
            .is_some_and(|new| new.starts_with(COMMENT_2806))
    );
    Ok(())
}

#[test]
fn a_github_link_to_no_issue_is_refused_before_the_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    for url in [
        "https://github.com/someone/elsewhere/discussions/9",
        "https://github.com/someone/elsewhere",
        "https://www.github.com/someone/elsewhere/pull/9/files",
    ] {
        let out = sandbox.write(&["stage", "built", "--item", "intrada#2806", "--url", url])?;
        assert_refused(&out, "not to an issue or pull request");
    }
    assert!(!sandbox.record().exists());
    assert_eq!(sandbox.gh_log()?, "");
    // With no note, the link is only recorded.
    assert_quiet_success(&sandbox.write(&[
        "stage",
        "built",
        "--item",
        "intrada#2806",
        "--url",
        "https://github.com/someone/elsewhere/discussions/9",
        "--no-note",
    ])?);
    // A www.github.com link to a pull request is followed.
    assert_quiet_success(&sandbox.write(&[
        "stage",
        "qa",
        "--item",
        "intrada#2806",
        "--url",
        "https://www.github.com/someone/elsewhere/pull/9",
    ])?);
    assert!(
        sandbox
            .gh_log()?
            .starts_with("args: [issue] [comment] [9] [--repo] [someone/elsewhere] ")
    );
    assert_eq!(sandbox.lines()?.len(), 2);
    Ok(())
}

#[test]
fn a_key_gh_would_refuse_is_refused_before_the_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    // The record takes a key starting with a dash, but gh would read the
    // repo as a flag, so the note is refused first.
    let out = sandbox.write(&["stage", "built", "--item=-intrada#2806"])?;
    assert_refused(&out, "the note cannot be posted");
    assert!(!sandbox.record().exists());
    assert_eq!(sandbox.gh_log()?, "");
    assert_quiet_success(&sandbox.write(&[
        "stage",
        "built",
        "--item=-intrada#2806",
        "--no-note",
    ])?);
    assert_eq!(sandbox.lines()?.len(), 1);
    Ok(())
}

#[test]
fn an_item_with_no_issue_number_needs_a_link_or_no_note() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.write(&["stage", "built", "--item", "tools#abc"])?;
    assert_refused(&out, "cannot tell which GitHub issue");
    assert!(!sandbox.record().exists());
    assert_quiet_success(&sandbox.write(&[
        "stage",
        "built",
        "--item",
        "tools#abc",
        "--no-note",
    ])?);
    assert_eq!(sandbox.lines()?.len(), 1);
    Ok(())
}

#[test]
fn an_attempt_is_priced_or_its_cost_left_out() -> TestResult {
    let sandbox = Sandbox::new()?;
    let base = [
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
    ];
    let cases: [(&[&str], Option<f64>); 4] = [
        // No transcripts under the sandbox's HOME, so the session cannot
        // be priced: the cost is left out, not guessed.
        (&["--session", "no-such-session", "--cwd", "/nowhere"], None),
        (&[], None),
        (
            &["--session", "no-such-session", "--cost-usd", "3.25"],
            Some(3.25),
        ),
        (&["--session", "no-such-session", "--no-price"], None),
    ];
    let left_out_because = [
        // --cwd /nowhere has no session marker above it, so it is also
        // said that no outbox is drained.
        Some(concat!(
            "osti: no session marker is at or above --cwd /nowhere, so no outbox is drained\n",
            r#"osti: the attempt_ended line is written without cost_usd: the session "no-such-session" could not be priced: "#,
        )),
        Some(
            "osti: the attempt_ended line is written without cost_usd: no sessions were named to price\n",
        ),
        None,
        None,
    ];
    for ((flags, _), why) in cases.iter().zip(left_out_because) {
        let mut args = base.to_vec();
        args.extend_from_slice(flags);
        let out = sandbox.write(&args)?;
        match why {
            // The line is written, and one line says why it has no cost.
            Some(why) => {
                assert!(out.status.success(), "stderr: {}", text(&out.stderr));
                assert_eq!(text(&out.stdout), "");
                let stderr = text(&out.stderr);
                assert!(stderr.starts_with(why), "{stderr:?}");
                assert_eq!(stderr.lines().count(), why.lines().count(), "{stderr:?}");
            }
            None => assert_quiet_success(&out),
        }
    }
    let costs: Vec<Option<f64>> = sandbox
        .lines()?
        .into_iter()
        .map(|line| match line.event {
            Event::AttemptEnded { cost_usd, .. } => cost_usd,
            _ => Some(-1.0),
        })
        .collect();
    let expected: Vec<Option<f64>> = cases.iter().map(|case| case.1).collect();
    assert_eq!(costs, expected);
    Ok(())
}

/// Copies the folder `from` into `to`, files and folders alike.
fn copy_folder(from: &std::path::Path, to: &std::path::Path) -> TestResult {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A fixture session's running total as the price crate gives it,
/// rounded as the record writes it.
fn fixture_cost(transcripts: &std::path::Path, session: &str) -> Result<f64, Box<dyn Error>> {
    let query = ostinato_price::SessionQuery::new(session).with_projects_dir(transcripts);
    let cost = ostinato_price::price_session(&query)?;
    Ok(ostinato_record::round_usd(cost.total_usd))
}

#[test]
fn each_session_s_own_cost_is_recorded() -> TestResult {
    let sandbox = Sandbox::new()?;
    let transcripts =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/transcripts/agreed");
    copy_folder(&transcripts, &sandbox.root.join("home/.claude/projects"))?;
    let alpha = "11111111-1111-4111-8111-111111111111";
    let beta = "22222222-2222-4222-8222-222222222222";
    let base = [
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
        "--session",
        alpha,
        "--session",
        beta,
    ];
    assert_quiet_success(&sandbox.write(&base)?);
    // One session that cannot be priced leaves cost_usd out, but the
    // others keep their own costs.
    let mut args = base.to_vec();
    args.extend_from_slice(&["--session", "no-such-session"]);
    let out = sandbox.write(&args)?;
    assert!(out.status.success(), "stderr: {}", text(&out.stderr));
    assert!(text(&out.stderr).contains("could not be priced"));
    let expected = BTreeMap::from([
        (alpha.to_owned(), fixture_cost(&transcripts, alpha)?),
        (beta.to_owned(), fixture_cost(&transcripts, beta)?),
    ]);
    let found: Vec<(Option<f64>, BTreeMap<String, f64>)> = sandbox
        .lines()?
        .into_iter()
        .filter_map(|line| match line.event {
            Event::AttemptEnded {
                cost_usd,
                session_costs,
                ..
            } => Some((cost_usd, session_costs)),
            _ => None,
        })
        .collect();
    let total = ostinato_record::round_usd(expected.values().sum());
    assert!(total > 0.0);
    assert_eq!(found, [(Some(total), expected.clone()), (None, expected)]);
    let report = ostinato_record::check(&sandbox.record())?;
    assert!(report.is_clean(), "{report:?}");
    Ok(())
}

#[test]
fn the_record_holds_one_line_per_write_with_no_torn_lines() -> TestResult {
    let sandbox = Sandbox::new()?;
    std::thread::scope(|scope| -> TestResult {
        let writers: Vec<_> = (0..4)
            .map(|n| {
                let sandbox = &sandbox;
                scope.spawn(move || -> Result<bool, String> {
                    let item = format!("intrada#{}", n + 1);
                    let out = sandbox
                        .write(&["--no-note", "stage", "built", "--item", &item])
                        .map_err(|err| err.to_string())?;
                    Ok(out.status.success())
                })
            })
            .collect();
        for writer in writers {
            let ok = writer.join().map_err(|_| "a writer panicked")??;
            assert!(ok);
        }
        Ok(())
    })?;
    let report = ostinato_record::check(&sandbox.record())?;
    assert_eq!(report.lines, 4);
    assert!(report.is_clean() && report.torn.is_empty(), "{report:?}");
    Ok(())
}

#[test]
fn the_record_path_is_never_outside_ostinato_home() -> TestResult {
    let sandbox = Sandbox::new()?;
    for project in ["../escape", "a/../../b", "/etc/passwd", "a/b/c"] {
        let out = sandbox.osti(
            &[
                "write",
                "--project",
                project,
                "--run",
                "r",
                "--no-note",
                "run-ended",
            ],
            "",
            &[],
        )?;
        assert_refused(&out, "owner/repo");
    }
    assert_eq!(
        std::fs::read_dir(&sandbox.root)?.count(),
        3,
        "home, records and bin only"
    );
    Ok(())
}

/// The sandbox itself: osti runs with nothing on `PATH` but the fake gh.
#[test]
fn the_sandbox_has_only_the_fake_gh() -> TestResult {
    let sandbox = Sandbox::new()?;
    let names: Vec<String> = std::fs::read_dir(sandbox.root.join("bin"))?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    assert_eq!(names, ["gh"]);
    Ok(())
}

/// A worktree in the sandbox marked as a guarded session's.
fn session_worktree(sandbox: &Sandbox) -> Result<PathBuf, Box<dyn Error>> {
    let worktree = sandbox.root.join("worktree");
    std::fs::create_dir_all(worktree.join(".claude"))?;
    std::fs::write(worktree.join(".claude/ostinato-session"), "")?;
    Ok(worktree)
}

/// The loop's `picked` line for attempt 2, which bounds the handed lines
/// a drain takes.
fn picked_attempt_2(sandbox: &Sandbox) -> Result<(), Box<dyn Error>> {
    let out = sandbox.write(&[
        "--no-note",
        "picked",
        "--item",
        "intrada#2806",
        "--attempt",
        "2",
    ])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(text(&out.stderr).into())
    }
}

const PROJECT: [&str; 6] = [
    "write",
    "--project",
    "jonyardley/intrada",
    "--run",
    "r-session",
    "--no-note",
];

#[test]
fn a_session_hands_its_lines_to_the_outbox_and_the_loop_drains_them() -> TestResult {
    let sandbox = Sandbox::new()?;
    let worktree = session_worktree(&sandbox)?;
    let inside = worktree.join("crates/deep");
    std::fs::create_dir_all(&inside)?;
    let mut stage = PROJECT.to_vec();
    stage.extend([
        "--at",
        AT,
        "stage",
        "built",
        "--item",
        "intrada#2806",
        "--attempt",
        "7",
    ]);
    assert_quiet_success(&sandbox.osti_in(&inside, &stage, "", &[])?);
    let mut draft = PROJECT.to_vec();
    draft.extend([
        "--at",
        AT,
        "draft",
        "--item",
        "intrada#2806",
        "--pr",
        "intrada#2900",
    ]);
    assert_quiet_success(&sandbox.osti_in(&worktree, &draft, "", &[])?);
    // Nothing reaches the record from inside the session.
    assert!(!sandbox.record().exists());
    let outbox = worktree.join(".ostinato/outbox.jsonl");
    assert_eq!(std::fs::read_to_string(&outbox)?.lines().count(), 2);

    // The loop, outside the worktree, ends the attempt and drains it.
    picked_attempt_2(&sandbox)?;
    let cwd = worktree.to_string_lossy().into_owned();
    let out = sandbox.write(&[
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
        "--attempt",
        "2",
        "--cost-usd",
        "1.25",
        "--cwd",
        &cwd,
    ])?;
    assert_quiet_success(&out);
    assert!(!outbox.exists());
    let lines = read(&sandbox.record())?.lines;
    let names: Vec<_> = lines.iter().map(|line| line.event.name()).collect();
    assert_eq!(names, ["picked", "stage", "draft", "attempt_ended"]);
    for line in &lines {
        assert_eq!(line.run, "r-1422");
    }
    assert!(matches!(
        lines[1].event,
        Event::Stage {
            attempt: Some(2),
            ..
        }
    ));
    let check = sandbox.osti(&["check", "--project", "jonyardley/intrada"], "", &[])?;
    assert_eq!(check.status.code(), Some(0), "{}", text(&check.stderr));
    Ok(())
}

#[test]
fn the_loops_own_events_and_an_end_without_cwd_never_touch_the_outbox() -> TestResult {
    let sandbox = Sandbox::new()?;
    let worktree = session_worktree(&sandbox)?;
    let mut picked = PROJECT.to_vec();
    picked.extend(["picked", "--item", "intrada#2806", "--attempt", "1"]);
    assert_quiet_success(&sandbox.osti_in(&worktree, &picked, "", &[])?);
    let outbox = worktree.join(".ostinato/outbox.jsonl");
    assert!(!outbox.exists());
    let mut stage = PROJECT.to_vec();
    stage.extend(["stage", "built", "--item", "intrada#2806"]);
    assert_quiet_success(&sandbox.osti_in(&worktree, &stage, "", &[])?);
    // With no --cwd there is no worktree to drain, so the outbox stays.
    let out = sandbox.write(&[
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "failed",
        "--no-price",
    ])?;
    assert_quiet_success(&out);
    assert!(outbox.exists());
    let names: Vec<_> = read(&sandbox.record())?
        .lines
        .iter()
        .map(|line| line.event.name())
        .collect();
    assert_eq!(names, ["picked", "attempt_ended"]);
    Ok(())
}

#[test]
fn a_drain_problem_warns_but_the_attempt_still_ends() -> TestResult {
    let sandbox = Sandbox::new()?;
    let worktree = session_worktree(&sandbox)?;
    std::fs::create_dir_all(worktree.join(".ostinato"))?;
    std::fs::write(
        worktree.join(".ostinato/outbox.jsonl"),
        "{\"v\":1,\"event\":\"attempt_ended\"}\n",
    )?;
    picked_attempt_2(&sandbox)?;
    let cwd = worktree.to_string_lossy().into_owned();
    let out = sandbox.write(&[
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
        "--no-price",
        "--cwd",
        &cwd,
    ])?;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("only stage, draft and parked"));
    assert_eq!(read(&sandbox.record())?.lines.len(), 2);
    Ok(())
}

#[test]
fn a_session_named_by_claude_project_dir_hands_its_lines_over_as_the_guard_finds_it() -> TestResult
{
    let sandbox = Sandbox::new()?;
    let worktree = session_worktree(&sandbox)?;
    let outside = sandbox.root.join("elsewhere");
    std::fs::create_dir_all(&outside)?;
    let mut stage = PROJECT.to_vec();
    stage.extend(["stage", "built", "--item", "intrada#2806"]);
    let project_dir = worktree.to_string_lossy().into_owned();
    let out = sandbox.osti_in(
        &outside,
        &stage,
        "",
        &[("CLAUDE_PROJECT_DIR", project_dir.as_str())],
    )?;
    assert_quiet_success(&out);
    assert!(!sandbox.record().exists());
    assert!(worktree.join(".ostinato/outbox.jsonl").exists());
    Ok(())
}

#[test]
fn the_loop_drains_the_outbox_from_a_subfolder_of_the_worktree() -> TestResult {
    let sandbox = Sandbox::new()?;
    let worktree = session_worktree(&sandbox)?;
    let inside = worktree.join("crates/deep");
    std::fs::create_dir_all(&inside)?;
    let mut stage = PROJECT.to_vec();
    stage.extend(["--at", AT, "stage", "built", "--item", "intrada#2806"]);
    assert_quiet_success(&sandbox.osti_in(&inside, &stage, "", &[])?);
    let outbox = worktree.join(".ostinato/outbox.jsonl");
    assert!(outbox.exists());
    picked_attempt_2(&sandbox)?;
    // The loop names the subfolder; the outbox is in the marked folder
    // above it, where the session wrote it.
    let cwd = inside.to_string_lossy().into_owned();
    let out = sandbox.write(&[
        "--no-note",
        "attempt-ended",
        "--item",
        "intrada#2806",
        "--outcome",
        "draft",
        "--attempt",
        "2",
        "--no-price",
        "--cwd",
        &cwd,
    ])?;
    assert_quiet_success(&out);
    assert!(!outbox.exists());
    let names: Vec<_> = read(&sandbox.record())?
        .lines
        .iter()
        .map(|line| line.event.name())
        .collect();
    assert_eq!(names, ["picked", "stage", "attempt_ended"]);
    Ok(())
}

#[test]
fn a_marker_search_that_cannot_finish_writes_to_the_record_unless_in_a_loop() -> TestResult {
    let sandbox = Sandbox::new()?;
    // A repository whose .claude folder cannot be looked into, so the
    // search for the marker inside it fails.
    let repo = sandbox.root.join("repo");
    std::fs::create_dir_all(repo.join(".git"))?;
    std::fs::create_dir_all(repo.join(".claude"))?;
    std::fs::set_permissions(repo.join(".claude"), std::fs::Permissions::from_mode(0o000))?;
    let mut stage = PROJECT.to_vec();
    stage.extend(["stage", "built", "--item", "intrada#2806"]);
    let outside_a_loop = sandbox.osti_in(&repo, &stage, "", &[]);
    let in_a_loop = sandbox.osti_in(&repo, &stage, "", &[("OSTINATO_RUN", "r-session")]);
    std::fs::set_permissions(repo.join(".claude"), std::fs::Permissions::from_mode(0o755))?;
    assert_quiet_success(&outside_a_loop?);
    assert_eq!(read(&sandbox.record())?.lines.len(), 1);
    assert_refused(&in_a_loop?, "could not look for the Ostinato marker");
    assert_eq!(read(&sandbox.record())?.lines.len(), 1);
    Ok(())
}
