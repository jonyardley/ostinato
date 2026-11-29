//! `osti loop` and `osti loop stop`, through the built osti. Owned by loop
//! lanes 3a and 3b. Until a lane builds a command, its test here checks it
//! says it is not built yet; that lane replaces the test with its real ones.
//!
//! `osti loop --issue N` runs in a fresh git repo under the system's
//! temporary folder, its own origin, with stand-in gh and osti scripts that
//! log each call to one file. Every `GIT_` variable is cleared.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

/// Runs osti with `args`, with the loop's own variables cleared.
fn osti(args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_osti"))
        .args(args)
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .stdin(Stdio::null())
        .output()?)
}

/// Checks a stub command exits 1 and says it is not built yet.
fn not_built(args: &[&str]) -> TestResult {
    let out = osti(args)?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(stderr.contains("not built yet"), "{args:?}: {stderr}");
    Ok(())
}

#[test]
fn loop_is_not_built_yet() -> TestResult {
    not_built(&["loop"])
}

#[test]
fn loop_stop_is_not_built_yet() -> TestResult {
    not_built(&["loop", "stop"])
}

const TOML: &str = r#"osti = "0.1"
project = "jonyardley/handwritten-daily-notes"
owner = "jonyardley"
agent = "ostinato-agent"

[labels]
ready = "ready-to-build"
needs_owner = "needs-owner"
in_flight = "in-flight"

[plan]
sections = ["Done looks like"]
screen_paths = []

[commands]
checks = "just pre-review"

[agent_token]
keychain_service = "ostinato-hdn-loop"
keychain_account = "ostinato-agent"
"#;

const RISK: &str = "# Risk policy\n\n## Waits for the owner\n\n- secrets\n\n## Large\n\n\
                    - over 400 lines\n\n## Unsure means wait\n\n- wait\n";

const PLAN: &str = "PLAN-TEXT-NEVER-PRINTED";

/// What each stand-in does, as a line of shell.
struct Fakes {
    id: &'static str,
    plan: &'static str,
    install: &'static str,
    probe: &'static str,
    settings: &'static str,
}

impl Default for Fakes {
    fn default() -> Self {
        Self {
            id: "echo 4242",
            plan: "echo PLAN-TEXT-NEVER-PRINTED",
            install: "exit 0",
            probe: "exit 0",
            settings: r#"printf '%s' '{"sandbox":{}}'"#,
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let mut command = Command::new("git");
    command.args(args).current_dir(dir).stdin(Stdio::null());
    clear_git_vars(&mut command);
    let out = command.output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

fn clear_git_vars(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
}

fn script(path: &Path, body: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// A scratch folder holding `checkout`, a repo whose origin is itself with
/// `toml` as its project file, and the stand-ins under `bin`.
fn world(name: &str, fakes: &Fakes, toml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("osti-loop-test-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    let checkout = dir.join("checkout");
    std::fs::create_dir_all(checkout.join("ostinato"))?;
    std::fs::create_dir_all(dir.join("bin"))?;
    let dir = dir.canonicalize()?;
    let checkout = dir.join("checkout");
    for (file, text) in [
        ("project.toml", toml),
        ("brief.md", "Be brief.\n"),
        ("risk.md", RISK),
    ] {
        std::fs::write(checkout.join("ostinato").join(file), text)?;
    }
    let path = checkout.to_string_lossy().into_owned();
    git(&checkout, &["init", "--quiet", "-b", "main"])?;
    git(&checkout, &["add", "--all"])?;
    git(
        &checkout,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--quiet",
            "-m",
            "test",
        ],
    )?;
    git(&checkout, &["remote", "add", "origin", &path])?;
    let d = dir.display();
    script(
        &dir.join("bin/gh"),
        &format!(
            "echo \"gh $*\" >> '{d}/calls'\ncase \"$1 $2\" in\n\
             'api users/ostinato-agent') {};;\n'repo view') echo main;;\n\
             'issue view') {};;\n*) exit 9;;\nesac",
            fakes.id, fakes.plan
        ),
    )?;
    script(
        &dir.join("bin/osti"),
        &format!(
            "echo \"osti $*\" >> '{d}/calls'\ncase \"$2\" in\n\
             install) env > '{d}/install-env'; {};;\nprobe) {};;\n\
             sandbox-settings) {};;\n*) exit 9;;\nesac",
            fakes.install, fakes.probe, fakes.settings
        ),
    )?;
    Ok(dir)
}

/// What one `osti loop --issue 7` did.
struct Run {
    code: Option<i32>,
    stderr: String,
    calls: String,
    worktree: PathBuf,
}

/// Runs `osti loop --issue 7` in `dir`'s checkout with the stand-ins and
/// `env`.
fn run_in(dir: &Path, env: &[(&str, &str)]) -> Result<Run, Box<dyn Error>> {
    let checkout = dir.join("checkout");
    let mut command = Command::new(env!("CARGO_BIN_EXE_osti"));
    command
        .args(["loop", "--issue", "7"])
        .current_dir(&checkout)
        .env("OSTINATO_LOOP_GH", dir.join("bin/gh"))
        .env("OSTINATO_LOOP_OSTI", dir.join("bin/osti"))
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .envs(env.iter().copied())
        .stdin(Stdio::null());
    clear_git_vars(&mut command);
    let out = command.output()?;
    Ok(Run {
        code: out.status.code(),
        stderr: String::from_utf8(out.stderr)?,
        calls: std::fs::read_to_string(dir.join("calls")).unwrap_or_default(),
        worktree: checkout.join(".claude/worktrees/handwritten-daily-notes-7"),
    })
}

fn run(name: &str, fakes: &Fakes) -> Result<Run, Box<dyn Error>> {
    run_in(&world(name, fakes, TOML)?, &[])
}

/// Checks the run refused with `said` on standard error and never made
/// the call `never`.
fn refused(run: &Run, said: &str, never: &str) {
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains(said), "{}", run.stderr);
    assert!(!run.stderr.contains("ready to start"), "{}", run.stderr);
    assert!(!run.calls.contains(never), "{}", run.calls);
}

#[test]
fn loop_issue_prepares_the_session_then_stops_at_the_start() -> TestResult {
    let dir = world("happy", &Fakes::default(), TOML)?;
    let run = run_in(
        &dir,
        &[
            ("OSTINATO_AGENT", "none"),
            ("OSTINATO_GUARD_SECURITY", "/bin/false"),
        ],
    )?;
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("not built yet"), "{}", run.stderr);
    assert!(
        run.stderr.contains("#7 is ready to start: claude in "),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("with a brief of "), "{}", run.stderr);
    assert!(!run.stderr.contains(PLAN), "{}", run.stderr);
    assert!(!run.stderr.contains("sandbox"), "{}", run.stderr);
    assert!(run.worktree.join("ostinato/project.toml").is_file());
    git(
        &dir.join("checkout"),
        &["rev-parse", "--verify", "--quiet", "refs/heads/loop/7"],
    )?;

    let w = run.worktree.display();
    let expected = format!(
        "gh api users/ostinato-agent --jq .id\n\
         gh repo view jonyardley/handwritten-daily-notes --json defaultBranchRef --jq .defaultBranchRef.name\n\
         osti guard install --worktree {w} --ready-label ready-to-build\n\
         osti guard probe --worktree {w}\n\
         osti guard sandbox-settings --worktree {w}\n\
         gh issue view 7 --repo jonyardley/handwritten-daily-notes --json body --jq .body\n"
    );
    assert_eq!(run.calls, expected);

    let env = std::fs::read_to_string(dir.join("install-env"))?;
    for line in [
        "OSTINATO_AGENT_EMAIL=4242+ostinato-agent@users.noreply.github.com",
        "OSTINATO_AGENT_NAME=ostinato-agent",
        "OSTINATO_AGENT_KEYCHAIN_SERVICE=ostinato-hdn-loop",
        "OSTINATO_AGENT_KEYCHAIN_ACCOUNT=ostinato-agent",
    ] {
        assert!(env.lines().any(|l| l == line), "{line} missing from {env}");
    }
    assert!(
        !env.lines().any(|l| l.starts_with("OSTINATO_AGENT=")),
        "{env}"
    );
    assert!(!env.contains("OSTINATO_GUARD_SECURITY"), "{env}");
    Ok(())
}

#[test]
fn loop_issue_refuses_a_project_that_fails_its_check() -> TestResult {
    let dir = world("bad-project", &Fakes::default(), "osti = \"0.1\"\n")?;
    let run = run_in(&dir, &[])?;
    refused(&run, "ostinato/project.toml", "gh");
    assert!(!run.worktree.exists());
    Ok(())
}

#[test]
fn loop_issue_refuses_when_the_agent_id_lookup_fails() -> TestResult {
    for (name, id, said) in [
        ("id-fails", "echo 'HTTP 404' >&2; exit 1", "HTTP 404"),
        ("id-null", "echo null", "\"null\" as the id"),
        ("id-empty", "true", "GitHub gave nothing for the agent's id"),
    ] {
        let run = run(
            name,
            &Fakes {
                id,
                ..Fakes::default()
            },
        )?;
        refused(&run, said, "osti guard");
        assert!(!run.worktree.exists(), "{name}");
    }
    Ok(())
}

#[test]
fn loop_issue_refuses_when_the_worktree_or_branch_is_there() -> TestResult {
    let dir = world("folder-there", &Fakes::default(), TOML)?;
    std::fs::create_dir_all(dir.join("checkout/.claude/worktrees/handwritten-daily-notes-7"))?;
    refused(
        &run_in(&dir, &[])?,
        "left by an earlier attempt at #7",
        "osti guard",
    );

    let dir = world("branch-there", &Fakes::default(), TOML)?;
    git(&dir.join("checkout"), &["branch", "loop/7"])?;
    let run = run_in(&dir, &[])?;
    refused(&run, "left by an earlier attempt at #7", "osti guard");
    assert!(run.stderr.contains("remove the worktree"), "{}", run.stderr);
    Ok(())
}

#[test]
fn loop_issue_refuses_when_a_guard_step_fails() -> TestResult {
    let fail = "echo 'it broke' >&2; exit 1";
    let cases = [
        (
            "install",
            Fakes {
                install: fail,
                ..Fakes::default()
            },
            "osti guard install failed",
            "guard probe",
        ),
        (
            "probe",
            Fakes {
                probe: fail,
                ..Fakes::default()
            },
            "osti guard probe failed",
            "sandbox-settings",
        ),
        (
            "settings-fail",
            Fakes {
                settings: fail,
                ..Fakes::default()
            },
            "sandbox-settings failed",
            "issue view",
        ),
        (
            "settings-empty",
            Fakes {
                settings: "true",
                ..Fakes::default()
            },
            "printed nothing",
            "issue view",
        ),
        (
            "settings-array",
            Fakes {
                settings: "echo '[]'",
                ..Fakes::default()
            },
            "JSON array",
            "issue view",
        ),
        (
            "settings-scalar",
            Fakes {
                settings: "echo '\"x\"'",
                ..Fakes::default()
            },
            "single JSON value",
            "issue view",
        ),
    ];
    for (name, fakes, said, never) in cases {
        let run = run(name, &fakes)?;
        refused(&run, said, never);
        if name == "install" || name == "probe" {
            assert!(run.stderr.contains("it broke"), "{name}: {}", run.stderr);
        }
    }
    Ok(())
}

#[test]
fn loop_issue_refuses_an_issue_it_cannot_read_or_with_no_plan() -> TestResult {
    let unread = Fakes {
        plan: "echo 'not found' >&2; exit 1",
        ..Fakes::default()
    };
    refused(
        &run("issue-unread", &unread)?,
        "could not read the issue's plan text",
        "gh pr",
    );
    let empty = Fakes {
        plan: "echo",
        ..Fakes::default()
    };
    refused(
        &run("issue-empty", &empty)?,
        "GitHub gave nothing for the issue's plan text",
        "gh pr",
    );
    Ok(())
}
