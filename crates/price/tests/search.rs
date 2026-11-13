//! Finding transcripts when folders are unreadable or symlinked. Each test
//! builds its own projects folder under cargo's scratch folder for
//! integration tests, since permissions and symlinks cannot be committed as
//! fixtures. Nothing here reads the real ~/.claude/projects.

#![cfg(unix)]

use ostinato_price::{PriceError, SessionQuery, price_session};
use std::error::Error;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

type TestResult = Result<(), Box<dyn Error>>;

const SESSION: &str = "66666666-6666-4666-8666-666666666666";

/// One request on claude-sonnet-4-6: 1000 output tokens, $0.015.
const MAIN: &str = r#"{"type":"assistant","requestId":"req_m1","message":{"id":"msg_m1","model":"claude-sonnet-4-6","usage":{"output_tokens":1000}}}
"#;

/// One request on claude-sonnet-4-6: 2000 output tokens, $0.03.
const SUBAGENT: &str = r#"{"type":"assistant","requestId":"req_s1","message":{"id":"msg_s1","model":"claude-sonnet-4-6","usage":{"output_tokens":2000}}}
"#;

/// Says something on the real standard error, which the test harness does
/// not capture, so a skip shows in a normal run and in CI.
fn note(message: &str) -> TestResult {
    writeln!(std::io::stderr(), "{message}")?;
    Ok(())
}

fn near(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

/// Gives back read and write access to everything under `dir`, so a
/// folder a failed run left unreadable can be removed.
fn open_up(dir: &Path) -> Result<(), Box<dyn Error>> {
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
        for entry in fs::read_dir(dir)? {
            open_up(&entry?.path())?;
        }
    } else {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// A fresh, empty folder for one test.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("price-search")
        .join(name);
    if fs::symlink_metadata(&dir).is_ok() {
        open_up(&dir)?;
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn write(path: &Path, text: &str) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)?;
    Ok(())
}

fn lock(path: &Path) -> Result<(), Box<dyn Error>> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o000))?;
    Ok(())
}

/// Whether a locked path really cannot be read: it can when the tests run
/// as root, and then the permission tests have nothing to show.
fn locked_out(path: &Path) -> bool {
    if fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
        fs::read_dir(path).is_err()
    } else {
        fs::File::open(path).is_err()
    }
}

#[test]
fn an_unreadable_subagent_transcript_is_counted_not_fatal() -> TestResult {
    let root = scratch("unreadable-subagent")?;
    let project = root.join("-work-p");
    write(&project.join(format!("{SESSION}.jsonl")), MAIN)?;
    let subagents = project.join(SESSION).join("subagents");
    write(&subagents.join("agent-a.jsonl"), SUBAGENT)?;
    write(&subagents.join("agent-b.jsonl"), SUBAGENT)?;
    write(&subagents.join("nested").join("agent-c.jsonl"), SUBAGENT)?;
    lock(&subagents.join("agent-b.jsonl"))?;
    lock(&subagents.join("nested"))?;
    if !locked_out(&subagents.join("agent-b.jsonl")) {
        note("SKIPPED: running as a user who can read anything")?;
        return open_up(&root);
    }
    let result = price_session(&SessionQuery::new(SESSION).with_projects_dir(&root));
    open_up(&root)?;
    let cost = result?;
    assert_eq!(cost.unreadable_files, 2);
    assert!(near(cost.total_usd, 0.045), "{}", cost.total_usd);
    Ok(())
}

#[test]
fn an_unreadable_main_transcript_is_an_error() -> TestResult {
    let root = scratch("unreadable-main")?;
    let main = root.join("-work-p").join(format!("{SESSION}.jsonl"));
    write(&main, MAIN)?;
    lock(&main)?;
    if !locked_out(&main) {
        note("SKIPPED: running as a user who can read anything")?;
        return open_up(&root);
    }
    let result = price_session(&SessionQuery::new(SESSION).with_projects_dir(&root));
    open_up(&root)?;
    assert!(matches!(result, Err(PriceError::Io { .. })), "{result:?}");
    Ok(())
}

#[test]
fn an_unreadable_unrelated_project_folder_is_skipped() -> TestResult {
    let root = scratch("unreadable-other-project")?;
    write(&root.join("-work-p").join(format!("{SESSION}.jsonl")), MAIN)?;
    let other = root.join("-work-other");
    write(&other.join("someone-else.jsonl"), MAIN)?;
    lock(&other)?;
    if !locked_out(&other) {
        note("SKIPPED: running as a user who can read anything")?;
        return open_up(&root);
    }
    let widened = price_session(&SessionQuery::new(SESSION).with_projects_dir(&root));
    let hinted = price_session(
        &SessionQuery::new(SESSION)
            .with_cwd("/somewhere/else")
            .with_projects_dir(&root),
    );
    let missing = price_session(
        &SessionQuery::new("77777777-7777-4777-8777-777777777777").with_projects_dir(&root),
    );
    open_up(&root)?;
    assert!(near(widened?.total_usd, 0.015));
    assert!(near(hinted?.total_usd, 0.015));
    assert!(
        matches!(missing, Err(PriceError::SessionNotFound { .. })),
        "{missing:?}"
    );
    Ok(())
}

#[test]
fn symlinked_project_folders_and_transcripts_are_followed_either_way() -> TestResult {
    let base = scratch("symlinks")?;
    let root = base.join("projects");
    let elsewhere = base.join("elsewhere");
    write(&elsewhere.join("p").join(format!("{SESSION}.jsonl")), MAIN)?;
    write(
        &elsewhere
            .join("p")
            .join(SESSION)
            .join("subagents")
            .join("agent-a.jsonl"),
        SUBAGENT,
    )?;
    fs::create_dir_all(&root)?;
    symlink(elsewhere.join("p"), root.join("-work-p"))?;

    let other = "88888888-8888-4888-8888-888888888888";
    write(&elsewhere.join("main.jsonl"), MAIN)?;
    fs::create_dir_all(root.join("-work-q"))?;
    symlink(
        elsewhere.join("main.jsonl"),
        root.join("-work-q").join(format!("{other}.jsonl")),
    )?;

    for query in [
        SessionQuery::new(SESSION).with_projects_dir(&root),
        SessionQuery::new(SESSION)
            .with_cwd("/work/p")
            .with_projects_dir(&root),
    ] {
        let cost = price_session(&query)?;
        assert!(near(cost.total_usd, 0.045), "{query:?}: {}", cost.total_usd);
    }
    for query in [
        SessionQuery::new(other).with_projects_dir(&root),
        SessionQuery::new(other)
            .with_cwd("/work/q")
            .with_projects_dir(&root),
    ] {
        let cost = price_session(&query)?;
        assert!(near(cost.total_usd, 0.015), "{query:?}: {}", cost.total_usd);
    }
    Ok(())
}

#[test]
fn a_session_reached_twice_through_a_symlink_is_priced_once() -> TestResult {
    let root = scratch("symlink-twice")?;
    let project = root.join("-work-p");
    write(&project.join(format!("{SESSION}.jsonl")), MAIN)?;
    write(
        &project
            .join(SESSION)
            .join("subagents")
            .join("agent-a.jsonl"),
        SUBAGENT,
    )?;
    symlink(&project, root.join("-work-p-again"))?;
    let cost = price_session(&SessionQuery::new(SESSION).with_projects_dir(&root))?;
    assert!(near(cost.total_usd, 0.045), "{}", cost.total_usd);
    Ok(())
}
