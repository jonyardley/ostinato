//! `osti check`, through the built osti. Owned by lane A.
//!
//! Runs osti with a fresh temporary `OSTINATO_HOME` and `HOME` and the
//! loop's own variables cleared.

use std::error::Error;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult = Result<(), Box<dyn Error>>;

/// A temporary home and records folder, removed when dropped.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Result<Self, Box<dyn Error>> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "ostinato-check-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        if root.exists() {
            std::fs::remove_dir_all(&root)?;
        }
        std::fs::create_dir_all(root.join("home"))?;
        std::fs::create_dir_all(root.join("records"))?;
        Ok(Self { root })
    }

    fn osti(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(env!("CARGO_BIN_EXE_osti"))
            .args(args)
            .env_remove("OSTINATO_PROJECT")
            .env_remove("OSTINATO_RUN")
            .env_remove("OSTINATO_AT")
            .env("HOME", self.root.join("home"))
            .env("OSTINATO_HOME", self.root.join("records"))
            .output()?)
    }

    /// Writes `text` to a file in the sandbox and returns its path.
    fn file(&self, name: &str, text: &str) -> Result<String, Box<dyn Error>> {
        let path = self.root.join(name);
        std::fs::write(&path, text)?;
        Ok(path
            .to_str()
            .ok_or("temporary path is not UTF-8")?
            .to_owned())
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str) -> Result<String, Box<dyn Error>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/records")
        .join(name);
    Ok(path.to_str().ok_or("fixture path is not UTF-8")?.to_owned())
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn every_fixture_passes() -> TestResult {
    let sandbox = Sandbox::new()?;
    for (name, lines) in [
        ("crashed-run.jsonl", 30),
        ("intrada-2806.jsonl", 9),
        ("parked-then-picked.jsonl", 23),
        ("standing-team.jsonl", 29),
        ("torn-last-line.jsonl", 3),
    ] {
        let file = fixture(name)?;
        let out = sandbox.osti(&["check", "--file", &file])?;
        assert!(out.status.success(), "{name}: {}", stdout(&out));
        assert!(
            stdout(&out).ends_with(&format!(
                "{file}: {lines} lines match version 1 of the format, no problems\n"
            )),
            "{name}: {}",
            stdout(&out)
        );
    }
    Ok(())
}

#[test]
fn torn_and_skipped_lines_are_noted_but_pass() -> TestResult {
    let sandbox = Sandbox::new()?;
    let torn = fixture("torn-last-line.jsonl")?;
    let out = sandbox.osti(&["check", "--file", &torn])?;
    assert!(out.status.success());
    assert!(stdout(&out).starts_with(&format!("{torn}:4: torn, skipped by readers\n")));
    let team = fixture("standing-team.jsonl")?;
    let out = sandbox.osti(&["check", "--file", &team])?;
    assert!(out.status.success());
    assert!(stdout(&out).starts_with(&format!(
        "{team}:2: skipped by readers: unknown event \"board_synced\"\n"
    )));
    Ok(())
}

#[test]
fn runs_that_never_ended_are_noted_but_pass() -> TestResult {
    let sandbox = Sandbox::new()?;
    let file = fixture("crashed-run.jsonl")?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{file}:1: run \"r-1112\" never ended: closed by run \"r-1113\" starting at line 7, outcome unknown\n\
             {file}:18: run \"r-1114\" has not ended: still running, or stopped with no run after it yet\n\
             {file}: 30 lines match version 1 of the format, no problems\n"
        )
    );
    Ok(())
}

#[test]
fn a_run_that_ended_is_not_noted() -> TestResult {
    let sandbox = Sandbox::new()?;
    let file = fixture("parked-then-picked.jsonl")?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(
        stdout(&out),
        format!("{file}: 23 lines match version 1 of the format, no problems\n")
    );
    Ok(())
}

#[test]
fn a_name_used_again_closes_its_own_earlier_run() -> TestResult {
    let sandbox = Sandbox::new()?;
    let file = sandbox.file(
        "again.jsonl",
        concat!(
            r#"{"v":1,"at":"2026-11-13T10:00:00Z","run":"r-1","event":"run_started","project":"o/r"}"#,
            "\n",
            r#"{"v":1,"at":"2026-11-14T10:00:00Z","run":"r-1","event":"run_started","project":"o/r"}"#,
            "\n",
            r#"{"v":1,"at":"2026-11-14T10:30:00Z","run":"r-1","event":"run_ended","attempts":1}"#,
            "\n",
        ),
    )?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{file}:1: run \"r-1\" never ended: closed when run \"r-1\" started again at line 2, outcome unknown\n\
             {file}: 3 lines match version 1 of the format, no problems\n"
        )
    );
    Ok(())
}

#[test]
fn a_run_note_names_a_line_after_its_start_that_could_not_be_read() -> TestResult {
    let sandbox = Sandbox::new()?;
    let file = sandbox.file(
        "unread-end.jsonl",
        concat!(
            r#"{"v":1,"at":"2026-11-13T10:00:00Z","run":"r-1","event":"run_started","project":"o/r"}"#,
            "\n",
            r#"{"v":1,"at":"2026-11-13T10:30:00Z","run":"r-1","event":"run_ended","attempts":"one"}"#,
            "\n",
            r#"{"v":1,"at":"2026-11-14T10:00:00Z","run":"r-1","event":"run_started","project":"o/r"}"#,
            "\n",
            r#"{"v":1,"at":"2026-11-14T10:30:00Z","run":"r-1","event":"run_ended","attempts":1}"#,
            "\n",
        ),
    )?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let printed = stdout(&out);
    let printed: Vec<&str> = printed.lines().collect();
    assert_eq!(printed.len(), 3, "{printed:?}");
    assert!(
        printed
            .first()
            .is_some_and(|line| line.starts_with(&format!("{file}:2: problem: "))),
        "{printed:?}"
    );
    let rest: Vec<String> = printed
        .iter()
        .skip(1)
        .map(|line| (*line).to_owned())
        .collect();
    assert_eq!(
        rest,
        [
            format!(
                "{file}:1: run \"r-1\" never ended: closed when run \"r-1\" started again at line 3, outcome unknown; this may be wrong, since line 2 could not be read"
            ),
            format!("{file}: 3 lines match version 1 of the format, 1 problem"),
        ]
    );
    Ok(())
}

#[test]
fn a_run_note_counts_unread_lines_past_three() -> TestResult {
    let sandbox = Sandbox::new()?;
    let start =
        r#"{"v":1,"at":"2026-11-13T10:00:00Z","run":"r-1","event":"run_started","project":"o/r"}"#;
    let mut text = format!("{start}\n");
    for _ in 0..5 {
        text.push_str("not json\n");
    }
    let file = sandbox.file("many.jsonl", &text)?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert!(
        stdout(&out).contains(&format!(
            "{file}:1: run \"r-1\" has not ended: still running, or stopped with no run after it yet; this may be wrong, since lines 2, 3, 4 and 2 more could not be read\n"
        )),
        "{}",
        stdout(&out)
    );
    Ok(())
}

#[test]
fn the_malformed_fixture_fails_on_its_one_bad_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    let file = fixture("malformed-line.jsonl")?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "{file}:3: problem: missing stage\n\
             {file}: 5 lines match version 1 of the format, 1 problem\n"
        )
    );
    Ok(())
}

#[test]
fn each_line_that_breaks_the_format_is_reported_in_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let good = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_ended"}"#;
    let file = sandbox.file(
        "bad.jsonl",
        &[
            good,
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","attempt":1}"#,
            r#"{"v":3,"anything":"goes"}"#,
            "not json",
            good,
            r#"{"v":1,"at":"2026-11-13T14:02:11","run":"r","event":"run_ended"}"#,
            "",
        ]
        .join("\n"),
    )?;
    let out = sandbox.osti(&["check", "--file", &file])?;
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    let expected = [
        format!("{file}:2: problem: missing item"),
        format!("{file}:3: skipped by readers: version 3, newer than this reader"),
        format!("{file}:4: problem: not JSON"),
        format!("{file}:6: problem: at must be a UTC time"),
        format!("{file}: 2 lines match version 1 of the format, 3 problems"),
    ];
    let printed = stdout(&out);
    let printed: Vec<&str> = printed.lines().collect();
    assert_eq!(printed.len(), expected.len(), "{printed:?}");
    for (line, start) in printed.iter().zip(&expected) {
        assert!(
            line.starts_with(start.as_str()),
            "{line:?} should start {start:?}"
        );
    }
    Ok(())
}

#[test]
fn a_project_is_checked_in_ostinato_home() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(&[
        "write",
        "--project",
        "o/r",
        "--run",
        "r-1",
        "--no-note",
        "run-started",
    ])?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = sandbox.osti(&["check", "--project", "O/R"])?;
    assert!(out.status.success(), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("o__r.jsonl: 1 line matches version 1 of the format, no problems")
    );
    Ok(())
}

#[test]
fn a_missing_record_or_no_record_named_is_an_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let out = sandbox.osti(&["check", "--project", "o/none"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("o__none.jsonl"));
    let out = sandbox.osti(&["check"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("give --project owner/repo or --file PATH")
    );
    let out = sandbox.osti(&["check", "--project", "../x"])?;
    assert_eq!(out.status.code(), Some(1));
    Ok(())
}

/// Runs `osti check --file FILE` with its standard output a pipe nobody
/// reads, as `osti check ... | head -1` leaves it once head has gone.
fn check_into_a_closed_pipe(sandbox: &Sandbox, file: &str) -> Result<Output, Box<dyn Error>> {
    let (reader, writer) = std::io::pipe()?;
    drop(reader);
    let child = Command::new(env!("CARGO_BIN_EXE_osti"))
        .args(["check", "--file", file])
        .env("HOME", sandbox.root.join("home"))
        .env("OSTINATO_HOME", sandbox.root.join("records"))
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    Ok(child.wait_with_output()?)
}

#[test]
fn a_closed_pipe_stops_check_quietly() -> TestResult {
    let sandbox = Sandbox::new()?;
    let clean = fixture("standing-team.jsonl")?;
    let out = check_into_a_closed_pipe(&sandbox, &clean)?;
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert_eq!(stderr, "");
    let bad = sandbox.file("bad.jsonl", "not json\nnot json either\n")?;
    let out = check_into_a_closed_pipe(&sandbox, &bad)?;
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert_eq!(stderr, "");
    Ok(())
}
