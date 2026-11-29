//! `osti loop` and `osti loop stop`, through the built osti. Owned by loop
//! lanes 3a and 3b. Until a lane builds a command, its test here checks it
//! says it is not built yet; that lane replaces the test with its real ones.
//!
//! `osti loop --issue N` runs in a fresh git repo under the system's
//! temporary folder, with stand-in gh and osti scripts that log each call
//! to one file and save their environment. Its origin is the project's
//! GitHub URL, which git rewrites to the repo itself. Every `GIT_` variable
//! is cleared, and the folder is removed when the test ends.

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

const ORIGIN: &str = "https://github.com/jonyardley/handwritten-daily-notes.git";

/// What each stand-in does, as a line of shell.
struct Fakes {
    id: &'static str,
    branch: &'static str,
    plan: String,
    install: &'static str,
    probe: &'static str,
    settings: &'static str,
}

impl Default for Fakes {
    fn default() -> Self {
        Self {
            id: "echo 4242",
            branch: "echo main",
            plan: issue(PLAN, "jonyardley", "10:00", "jonyardley"),
            install: "exit 0",
            probe: "exit 0",
            settings: r#"printf '%s' '{"sandbox":{}}'"#,
        }
    }
}

/// GitHub's answer for open issue 7, on 27 Nov 2026: written by the owner
/// at 09:00, edited by `editor` at `edited`, labelled ready by `labeller`
/// at 12:00.
fn answer(body: &str, editor: &str, edited: &str, labeller: &str) -> serde_json::Value {
    let ready = serde_json::json!({ "name": "ready-to-build" });
    let edited = format!("2026-11-27T{edited}:00Z");
    serde_json::json!({ "data": { "repository": { "issue": {
        "body": body,
        "state": "OPEN",
        "createdAt": "2026-11-27T09:00:00Z",
        "lastEditedAt": edited,
        "author": { "login": "jonyardley" },
        "userContentEdits": { "totalCount": 1, "nodes": [{
            "editedAt": edited,
            "editor": { "login": editor },
        }] },
        "labels": { "nodes": [ready] },
        "timelineItems": { "nodes": [{
            "createdAt": "2026-11-27T12:00:00Z",
            "actor": { "login": labeller },
            "label": ready,
        }] },
    } } } })
}

fn printed(answer: &serde_json::Value) -> String {
    format!("printf '%s' '{answer}'")
}

fn issue(body: &str, editor: &str, edited: &str, labeller: &str) -> String {
    printed(&answer(body, editor, edited, labeller))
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

fn has_branch(checkout: &Path) -> bool {
    git(
        checkout,
        &["rev-parse", "--verify", "--quiet", "refs/heads/loop/7"],
    )
    .is_ok()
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

/// A scratch folder, removed when dropped.
struct World {
    dir: PathBuf,
}

impl World {
    fn checkout(&self) -> PathBuf {
        self.dir.join("checkout")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Writes the stand-ins under `bin`, each logging its call and saving its
/// environment.
fn stand_ins(dir: &Path, fakes: &Fakes) -> TestResult {
    let d = dir.display();
    script(
        &dir.join("bin/gh"),
        &format!(
            "echo \"gh $*\" >> '{d}/calls'\nenv > '{d}/gh-env'\ncase \"$1 $2\" in\n\
             'api users/ostinato-agent') {};;\n'repo view') {};;\n\
             'api graphql') {};;\n*) exit 9;;\nesac",
            fakes.id, fakes.branch, fakes.plan
        ),
    )?;
    script(
        &dir.join("bin/osti"),
        &format!(
            "echo \"osti $*\" >> '{d}/calls'\nenv > '{d}'/\"$2\"-env\ncase \"$2\" in\n\
             install) {};;\nprobe) {};;\n\
             sandbox-settings) {};;\n*) exit 9;;\nesac",
            fakes.install, fakes.probe, fakes.settings
        ),
    )
}

/// A scratch folder holding `checkout`, a repo with `toml` as its project
/// file whose origin is the project's GitHub URL rewritten to itself, and
/// the stand-ins under `bin`.
fn world(name: &str, fakes: &Fakes, toml: &str) -> Result<World, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("osti-loop-test-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    let checkout = dir.join("checkout");
    std::fs::create_dir_all(checkout.join("ostinato"))?;
    std::fs::create_dir_all(dir.join("bin"))?;
    let world = World {
        dir: dir.canonicalize()?,
    };
    let checkout = world.checkout();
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
    git(&checkout, &["remote", "add", "origin", ORIGIN])?;
    git(
        &checkout,
        &["config", &format!("url.{path}.insteadOf"), ORIGIN],
    )?;
    stand_ins(&world.dir, fakes)?;
    Ok(world)
}

/// What one `osti loop --issue 7` did.
struct Run {
    code: Option<i32>,
    stderr: String,
    calls: String,
    worktree: PathBuf,
}

/// Runs `osti loop --issue 7` in `cwd` with `world`'s stand-ins and `env`.
fn run_at(world: &World, cwd: &Path, env: &[(&str, &str)]) -> Result<Run, Box<dyn Error>> {
    let dir = &world.dir;
    let _ = std::fs::remove_file(dir.join("calls"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_osti"));
    clear_git_vars(&mut command);
    command
        .args(["loop", "--issue", "7"])
        .current_dir(cwd)
        .env("OSTINATO_LOOP_GH", dir.join("bin/gh"))
        .env("OSTINATO_LOOP_OSTI", dir.join("bin/osti"))
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .envs(env.iter().copied())
        .stdin(Stdio::null());
    let out = command.output()?;
    Ok(Run {
        code: out.status.code(),
        stderr: String::from_utf8(out.stderr)?,
        calls: std::fs::read_to_string(dir.join("calls")).unwrap_or_default(),
        worktree: world
            .checkout()
            .join(".claude/worktrees/handwritten-daily-notes-7"),
    })
}

fn run_in(world: &World, env: &[(&str, &str)]) -> Result<Run, Box<dyn Error>> {
    run_at(world, &world.checkout(), env)
}

/// A fresh world for `fakes`, kept so its folder outlives the checks, and
/// one run in it.
fn run(name: &str, fakes: &Fakes) -> Result<(World, Run), Box<dyn Error>> {
    let world = world(name, fakes, TOML)?;
    let run = run_in(&world, &[])?;
    Ok((world, run))
}

/// Checks the run refused with `said` on standard error and never made
/// the call `never`.
fn refused(run: &Run, said: &str, never: &str) {
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains(said), "{}", run.stderr);
    assert!(!run.stderr.contains("ready to start"), "{}", run.stderr);
    assert!(!run.calls.contains(never), "{}", run.calls);
}

/// Checks the run reached the stop before the session and removed the
/// worktree and branch again.
fn stopped(world: &World, run: &Run) {
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("not built yet"), "{}", run.stderr);
    assert!(
        run.stderr.contains("#7 is ready to start: claude in "),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("removed the worktree"),
        "{}",
        run.stderr
    );
    assert!(!run.worktree.exists(), "{}", run.stderr);
    assert!(!has_branch(&world.checkout()), "{}", run.stderr);
}

const OWNER_ENV: [(&str, &str); 8] = [
    ("OSTINATO_AGENT", "none"),
    ("OSTINATO_GUARD_SECURITY", "/bin/false"),
    ("GH_TOKEN", "owner-token"),
    ("GITHUB_TOKEN", "owner-token"),
    ("GH_ENTERPRISE_TOKEN", "owner-token"),
    ("GH_HOST", "ghe.example.com"),
    ("GH_REPO", "someone/else"),
    ("GIT_AUTHOR_NAME", "Owner"),
];

#[test]
fn loop_issue_prepares_the_session_then_stops_at_the_start() -> TestResult {
    let world = world("happy", &Fakes::default(), TOML)?;
    let run = run_in(&world, &OWNER_ENV)?;
    stopped(&world, &run);
    assert!(run.stderr.contains("with a brief of "), "{}", run.stderr);
    assert!(!run.stderr.contains(PLAN), "{}", run.stderr);
    assert!(!run.stderr.contains("sandbox"), "{}", run.stderr);

    let w = run.worktree.display();
    let calls: Vec<&str> = run.calls.lines().collect();
    assert_eq!(calls.len(), 6, "{}", run.calls);
    assert_eq!(calls[0], "gh api users/ostinato-agent --jq .id");
    assert_eq!(
        calls[1],
        "gh repo view jonyardley/handwritten-daily-notes --json defaultBranchRef --jq .defaultBranchRef.name"
    );
    let query = calls[2]
        .strip_prefix("gh api graphql -f query=query(")
        .and_then(|rest| {
            rest.strip_suffix(" -f owner=jonyardley -f name=handwritten-daily-notes -F number=7")
        })
        .ok_or("the issue query call has another shape")?;
    for field in [
        "issue(number: $number) { body state createdAt lastEditedAt author { login } ",
        "userContentEdits(last: 100) { totalCount nodes { editedAt editor { login } } }",
        "labels(first: 100) { nodes { name } }",
        "timelineItems(itemTypes: [LABELED_EVENT], last: 100) { nodes { ... on LabeledEvent { createdAt actor { login } label { name } } } }",
    ] {
        assert!(query.contains(field), "{field} missing from {query}");
    }
    assert_eq!(
        calls[3..].join("\n"),
        format!(
            "osti guard install --worktree {w} --ready-label ready-to-build\n\
             osti guard probe --worktree {w}\n\
             osti guard sandbox-settings --worktree {w}"
        )
    );

    for child in ["install", "probe", "sandbox-settings"] {
        let env = std::fs::read_to_string(world.dir.join(format!("{child}-env")))?;
        for line in [
            "OSTINATO_AGENT_EMAIL=4242+ostinato-agent@users.noreply.github.com",
            "OSTINATO_AGENT_NAME=ostinato-agent",
            "OSTINATO_AGENT_KEYCHAIN_SERVICE=ostinato-hdn-loop",
            "OSTINATO_AGENT_KEYCHAIN_ACCOUNT=ostinato-agent",
        ] {
            assert!(env.lines().any(|l| l == line), "{child}: {line} missing");
        }
        for name in [
            "OSTINATO_AGENT=",
            "OSTINATO_GUARD_SECURITY=",
            "GH_TOKEN=",
            "GITHUB_TOKEN=",
            "GH_ENTERPRISE_TOKEN=",
            "GH_HOST=",
            "GH_REPO=",
            "GIT_",
        ] {
            assert!(
                !env.lines().any(|l| l.starts_with(name)),
                "{child} has {name}"
            );
        }
    }
    let gh = std::fs::read_to_string(world.dir.join("gh-env"))?;
    for name in ["GH_HOST=", "GH_REPO="] {
        assert!(!gh.lines().any(|l| l.starts_with(name)), "gh has {name}");
    }

    let again = run_in(&world, &[])?;
    stopped(&world, &again);
    Ok(())
}

#[test]
fn loop_issue_refuses_a_repository_variable_in_its_environment() -> TestResult {
    let world = world("git-dir", &Fakes::default(), TOML)?;
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        let run = run_in(&world, &[(name, "/elsewhere")])?;
        refused(&run, &format!("{name} is set"), "gh");
        assert!(run.calls.is_empty(), "{name}: {}", run.calls);
    }
    Ok(())
}

#[test]
fn loop_issue_refuses_a_linked_worktree() -> TestResult {
    let world = world("linked", &Fakes::default(), TOML)?;
    let linked = world.dir.join("linked");
    git(
        &world.checkout(),
        &["worktree", "add", "--quiet", &linked.to_string_lossy()],
    )?;
    let run = run_at(&world, &linked, &[])?;
    refused(&run, "is a linked worktree", "gh");
    Ok(())
}

#[test]
fn loop_issue_refuses_an_origin_that_is_not_the_project() -> TestResult {
    let world = world("origin", &Fakes::default(), TOML)?;
    git(
        &world.checkout(),
        &[
            "config",
            "remote.origin.url",
            "https://github.com/someone/else.git",
        ],
    )?;
    git(
        &world.checkout(),
        &[
            "config",
            &format!("url.{}.insteadOf", world.checkout().display()),
            "https://github.com/someone/else.git",
        ],
    )?;
    let run = run_in(&world, &[])?;
    refused(
        &run,
        "not github.com/jonyardley/handwritten-daily-notes",
        "gh",
    );
    Ok(())
}

#[test]
fn loop_issue_refuses_an_agent_that_is_not_a_login() -> TestResult {
    let toml = TOML.replace("agent = \"ostinato-agent\"", "agent = \"../repos/x/hooks\"");
    let world = world("bad-agent", &Fakes::default(), &toml)?;
    let run = run_in(&world, &[])?;
    refused(&run, "is not a GitHub login", "gh");
    Ok(())
}

#[test]
fn loop_issue_refuses_an_owner_that_is_not_a_login_or_is_the_agent() -> TestResult {
    for (name, owner, said) in [
        (
            "bad-owner",
            "a b",
            "the owner \"a b\" is not a GitHub login",
        ),
        (
            "owner-agent",
            "Ostinato-Agent",
            "must be different accounts",
        ),
    ] {
        let toml = TOML.replace("owner = \"jonyardley\"", &format!("owner = \"{owner}\""));
        let world = world(name, &Fakes::default(), &toml)?;
        let run = run_in(&world, &[])?;
        refused(&run, said, "gh");
    }
    Ok(())
}

#[test]
fn loop_issue_refuses_a_project_that_fails_its_check() -> TestResult {
    let world = world("bad-project", &Fakes::default(), "osti = \"0.1\"\n")?;
    let run = run_in(&world, &[])?;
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
        let (_world, run) = run(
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
fn loop_issue_refuses_a_default_branch_other_than_main() -> TestResult {
    let (_world, run) = run(
        "trunk",
        &Fakes {
            branch: "echo trunk",
            ..Fakes::default()
        },
    )?;
    refused(&run, "default branch is \"trunk\"", "osti guard");
    assert!(!run.worktree.exists());
    Ok(())
}

#[test]
fn loop_issue_refuses_when_the_worktree_or_branch_is_there() -> TestResult {
    let world1 = world("folder-there", &Fakes::default(), TOML)?;
    std::fs::create_dir_all(
        world1
            .checkout()
            .join(".claude/worktrees/handwritten-daily-notes-7"),
    )?;
    refused(
        &run_in(&world1, &[])?,
        "left by an earlier attempt at #7",
        "osti guard",
    );

    let world2 = world("branch-there", &Fakes::default(), TOML)?;
    git(&world2.checkout(), &["branch", "loop/7"])?;
    let run = run_in(&world2, &[])?;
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
            "gh pr",
        ),
        (
            "settings-empty",
            Fakes {
                settings: "true",
                ..Fakes::default()
            },
            "printed nothing",
            "gh pr",
        ),
        (
            "settings-array",
            Fakes {
                settings: "echo '[]'",
                ..Fakes::default()
            },
            "JSON array",
            "gh pr",
        ),
        (
            "settings-scalar",
            Fakes {
                settings: "echo '\"x\"'",
                ..Fakes::default()
            },
            "single JSON value",
            "gh pr",
        ),
    ];
    for (name, fakes, said, never) in cases {
        let world = world(name, &fakes, TOML)?;
        let run = run_in(&world, &[])?;
        refused(&run, said, never);
        assert!(
            run.stderr.contains("removed the worktree"),
            "{name}: {}",
            run.stderr
        );
        assert!(!run.worktree.exists(), "{name}");
        assert!(!has_branch(&world.checkout()), "{name}");
        if name == "install" || name == "probe" {
            assert!(run.stderr.contains("it broke"), "{name}: {}", run.stderr);
        }
    }
    Ok(())
}

#[test]
fn loop_issue_after_a_failed_probe_leaves_nothing_and_can_run_again() -> TestResult {
    let fakes = Fakes {
        probe: "exit 1",
        ..Fakes::default()
    };
    let world = world("probe-again", &fakes, TOML)?;
    let run = run_in(&world, &[])?;
    refused(&run, "osti guard probe failed", "sandbox-settings");
    assert!(!run.worktree.exists());
    assert!(!has_branch(&world.checkout()));

    stand_ins(&world.dir, &Fakes::default())?;
    let again = run_in(&world, &[])?;
    stopped(&world, &again);
    Ok(())
}

#[test]
fn loop_issue_refuses_an_issue_it_cannot_read_or_with_no_plan() -> TestResult {
    let unread = Fakes {
        plan: "echo 'not found' >&2; exit 1".into(),
        ..Fakes::default()
    };
    let (_w1, run1) = run("issue-unread", &unread)?;
    refused(&run1, "could not read the issue's plan text", "osti guard");
    assert!(!run1.worktree.exists());
    for (name, plan) in [
        ("issue-empty", "echo".to_owned()),
        (
            "issue-blank",
            issue("  ", "jonyardley", "10:00", "jonyardley"),
        ),
    ] {
        let empty = Fakes {
            plan,
            ..Fakes::default()
        };
        let (_w2, run2) = run(name, &empty)?;
        refused(
            &run2,
            "GitHub gave nothing for the issue's plan text",
            "osti guard",
        );
        assert!(!run2.worktree.exists(), "{name}");
    }
    let missing = Fakes {
        plan: r#"echo '{"data":{"repository":{"issue":null}}}'"#.into(),
        ..Fakes::default()
    };
    let (_w3, run3) = run("issue-missing", &missing)?;
    refused(&run3, "GitHub's answer has no", "osti guard");
    Ok(())
}

#[test]
fn loop_issue_refuses_text_the_owner_has_not_approved() -> TestResult {
    for (name, editor, edited, labeller, said) in [
        (
            "by-outsider",
            "outsider",
            "10:00",
            "jonyardley",
            "written or edited by outsider",
        ),
        (
            "after-label",
            "jonyardley",
            "13:00",
            "jonyardley",
            "edited after the ready-to-build label",
        ),
        (
            "agent-label",
            "ostinato-agent",
            "10:00",
            "ostinato-agent",
            "last added by ostinato-agent",
        ),
    ] {
        let fakes = Fakes {
            plan: issue(PLAN, editor, edited, labeller),
            ..Fakes::default()
        };
        let (_world, run) = run(name, &fakes)?;
        refused(
            &run,
            "#7 is not trusted to brief the builder: ",
            "osti guard",
        );
        assert!(run.stderr.contains(said), "{name}: {}", run.stderr);
        assert!(!run.stderr.contains(PLAN), "{name}: {}", run.stderr);
        assert!(!run.worktree.exists(), "{name}");
    }
    Ok(())
}

fn refused_issue(name: &str, answer: &serde_json::Value, said: &str) -> TestResult {
    let fakes = Fakes {
        plan: printed(answer),
        ..Fakes::default()
    };
    let (_world, run) = run(name, &fakes)?;
    refused(&run, said, "osti guard");
    assert!(!run.stderr.contains(PLAN), "{name}: {}", run.stderr);
    assert!(!run.worktree.exists(), "{name}");
    Ok(())
}

#[test]
fn loop_issue_refuses_an_outsiders_text_a_closed_issue_or_unseen_edits() -> TestResult {
    let mut outsider = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    outsider["data"]["repository"]["issue"]["author"]["login"] = "outsider".into();
    refused_issue("outsider-body", &outsider, "written or edited by outsider")?;

    let mut ghost = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    ghost["data"]["repository"]["issue"]["userContentEdits"]["nodes"][0]["editor"] =
        serde_json::Value::Null;
    refused_issue(
        "ghost-editor",
        &ghost,
        "written or edited by an account GitHub no longer names",
    )?;

    let mut closed = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    closed["data"]["repository"]["issue"]["state"] = "CLOSED".into();
    refused_issue(
        "closed",
        &closed,
        "#7 is not trusted to brief the builder: it is closed",
    )?;

    let mut unseen = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    unseen["data"]["repository"]["issue"]["userContentEdits"]["totalCount"] = 101.into();
    refused_issue(
        "unseen-edits",
        &unseen,
        "GitHub gave 1 of the issue's 101 edits",
    )
}

#[test]
fn loop_issue_skips_other_labels_events_but_not_a_bad_ready_event() -> TestResult {
    let mut other = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    let events = &mut other["data"]["repository"]["issue"]["timelineItems"]["nodes"];
    let list = events.as_array_mut().ok_or("no label events")?;
    list.push(
        serde_json::json!({ "createdAt": "soon", "actor": null, "label": { "name": "bug" } }),
    );
    list.push(serde_json::json!({ "createdAt": null, "actor": null, "label": null }));
    let world = world(
        "other-label",
        &Fakes {
            plan: printed(&other),
            ..Fakes::default()
        },
        TOML,
    )?;
    stopped(&world, &run_in(&world, &[])?);

    let mut bad = answer(PLAN, "jonyardley", "10:00", "jonyardley");
    bad["data"]["repository"]["issue"]["timelineItems"]["nodes"][0]["createdAt"] = "soon".into();
    refused_issue(
        "bad-ready-event",
        &bad,
        "GitHub gave \"soon\", which is not a time",
    )
}
