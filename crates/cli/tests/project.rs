//! `osti project check`, through the built osti. Owned by loop lane 2
//! (project file).
//!
//! Each test builds its own git repo under the system's temporary folder,
//! with origin/main pointing at its one commit. Every `GIT_` variable is
//! cleared, so a run inside a git hook never touches this repo.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

const TOML: &str = r#"osti = "0.1"
project = "jonyardley/handwritten-daily-notes"
owner = "jonyardley"
agent = "ostinato-agent"

[labels]
ready = "ready"
needs_owner = "needs-owner"
in_flight = "in-flight"

[plan]
sections = ["Done looks like", "Files", "Tests"]
screen_paths = ["widget/**"]

[commands]
checks = "just pre-review"
setup = ""

[limits]
spend_24h_usd = 150
session_hours = 3
silence_minutes = 45
issues_per_run = 3

[agent_token]
keychain_service = "ostinato-hdn-loop"
keychain_account = "ostinato-agent"
"#;

const BRIEF: &str = "Run `just check` before review.\n";

const RISK: &str = "# Risk policy

## Waits for the owner

- secrets and tokens

## Large

- over 400 added lines

## Unsure means wait

- a reviewer that cannot tell says wait
";

/// The valid folder, as (file, contents); a test changes or drops entries.
fn valid() -> Vec<(&'static str, String)> {
    vec![
        ("project.toml", TOML.to_owned()),
        ("brief.md", BRIEF.to_owned()),
        ("risk.md", RISK.to_owned()),
        ("qa.md", "Take a screenshot.\n".to_owned()),
        ("sandbox.json", r#"{"domains": ["example.com"]}"#.to_owned()),
    ]
}

/// `valid()` with `file` replaced by `contents`, or dropped when `None`.
fn with(file: &'static str, contents: Option<&str>) -> Vec<(&'static str, String)> {
    let mut files = valid();
    files.retain(|(name, _)| *name != file);
    if let Some(contents) = contents {
        files.push((file, contents.to_owned()));
    }
    files
}

fn git(dir: &Path, args: &[&str]) -> Result<(), Box<dyn Error>> {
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

/// A fresh git repo holding `files` under `ostinato/`, committed, with
/// origin/main at that commit.
fn repo(name: &str, files: &[(&str, String)]) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("osti-project-test-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(dir.join("ostinato"))?;
    let dir = dir.canonicalize()?;
    for (file, contents) in files {
        std::fs::write(dir.join("ostinato").join(file), contents)?;
    }
    git(&dir, &["init", "--quiet"])?;
    git(&dir, &["config", "user.name", "Test"])?;
    git(&dir, &["config", "user.email", "test@example.com"])?;
    git(&dir, &["add", "--all"])?;
    git(
        &dir,
        &[
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "test",
        ],
    )?;
    git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"])?;
    Ok(dir)
}

fn osti(dir: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    osti_with(dir, args, &[])
}

/// Runs the check with `env` set after every `GIT_` variable is cleared.
fn osti_with(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Output, Box<dyn Error>> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_osti"));
    command
        .args(["project", "check"])
        .args(args)
        .current_dir(dir)
        .env_remove("OSTINATO_PROJECT")
        .env_remove("OSTINATO_RUN")
        .stdin(Stdio::null());
    clear_git_vars(&mut command);
    command.envs(env.iter().copied());
    Ok(command.output()?)
}

/// Checks `files` from origin/main and returns the problem lines, after
/// asserting the check exited 1 for them.
fn problems(name: &str, files: &[(&str, String)]) -> Result<Vec<String>, Box<dyn Error>> {
    let out = osti(&repo(name, files)?, &[])?;
    let stderr = String::from_utf8(out.stderr)?;
    if out.status.code() != Some(1) {
        return Err(format!("expected exit 1, got {:?}: {stderr}", out.status).into());
    }
    Ok(stderr.lines().map(str::to_owned).collect())
}

/// Asserts the folder has exactly one problem, naming `file` and `what`.
fn one_problem(name: &str, files: &[(&str, String)], file: &str, what: &str) -> TestResult {
    let lines = problems(name, files)?;
    if lines.len() != 1 {
        return Err(format!("expected one problem, got {lines:?}").into());
    }
    let line = lines.first().ok_or("no problem")?;
    if !line.starts_with(&format!("ostinato/{file}: ")) || !line.contains(what) {
        return Err(format!("{line:?} does not name {file} and {what:?}").into());
    }
    Ok(())
}

fn toml_with(from: &str, to: &str) -> Vec<(&'static str, String)> {
    with("project.toml", Some(&TOML.replace(from, to)))
}

#[test]
fn a_valid_folder_passes() -> TestResult {
    let dir = repo("valid", &valid())?;
    let out = osti(&dir, &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    let commit = rev_parse(&dir, &["--short", "refs/remotes/origin/main"])?;
    assert_eq!(
        stdout,
        format!(
            "ostinato/ is valid, read from origin/main at {commit} (local copy, not fetched).\n"
        )
    );
    Ok(())
}

fn rev_parse(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let mut command = Command::new("git");
    command
        .arg("rev-parse")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null());
    clear_git_vars(&mut command);
    let out = command.output()?;
    if !out.status.success() {
        return Err(format!("git rev-parse {args:?} failed").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

#[test]
fn a_local_tag_named_origin_main_does_not_shadow_the_remote() -> TestResult {
    let dir = repo("shadow", &valid())?;
    std::fs::write(dir.join("ostinato/project.toml"), "osti = ")?;
    git(&dir, &["add", "--all"])?;
    git(
        &dir,
        &[
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--quiet",
            "-m",
            "broken",
        ],
    )?;
    git(&dir, &["tag", "origin/main"])?;
    git(&dir, &["branch", "origin/main"])?;
    let out = osti(&dir, &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    let commit = rev_parse(&dir, &["--short", "refs/remotes/origin/main"])?;
    assert!(stdout.contains(&format!(" at {commit} ")), "{stdout}");
    Ok(())
}

#[test]
fn optional_files_and_keys_may_be_left_out() -> TestResult {
    let toml = TOML
        .replace("setup = \"\"\n", "")
        .replace("[limits]\n", "")
        .replace(
            "spend_24h_usd = 150\nsession_hours = 3\nsilence_minutes = 45\nissues_per_run = 3\n",
            "",
        );
    let files = [
        ("project.toml", toml),
        ("brief.md", BRIEF.to_owned()),
        ("risk.md", RISK.to_owned()),
    ];
    let out = osti(&repo("optional", &files)?, &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    Ok(())
}

#[test]
fn project_toml_missing() -> TestResult {
    one_problem(
        "toml-missing",
        &with("project.toml", None),
        "project.toml",
        "missing",
    )
}

#[test]
fn project_toml_does_not_parse() -> TestResult {
    one_problem(
        "toml-bad",
        &with("project.toml", Some("osti = ")),
        "project.toml",
        "does not parse",
    )
}

#[test]
fn project_toml_unknown_key() -> TestResult {
    one_problem(
        "toml-unknown",
        &toml_with("[labels]\n", "[labels]\ncolour = \"red\"\n"),
        "project.toml",
        "colour",
    )
}

#[test]
fn osti_range_does_not_parse() -> TestResult {
    one_problem(
        "osti-bad",
        &toml_with("osti = \"0.1\"", "osti = \"one\""),
        "project.toml",
        "not a version range",
    )
}

#[test]
fn osti_range_excludes_this_osti() -> TestResult {
    let running = env!("CARGO_PKG_VERSION");
    one_problem(
        "osti-old",
        &toml_with("osti = \"0.1\"", "osti = \"^99\""),
        "project.toml",
        running,
    )?;
    one_problem(
        "osti-old-range",
        &toml_with("osti = \"0.1\"", "osti = \"^99\""),
        "project.toml",
        "^99",
    )
}

#[test]
fn project_is_not_owner_repo() -> TestResult {
    for (n, bad) in ["notes", "a/b/c", "/notes", "a/"].into_iter().enumerate() {
        let files = toml_with("jonyardley/handwritten-daily-notes", bad);
        one_problem(&format!("repo-{n}"), &files, "project.toml", "owner/repo")?;
    }
    Ok(())
}

#[test]
fn blank_values() -> TestResult {
    for (n, (from, to, key)) in [
        ("owner = \"jonyardley\"", "owner = \"\"", "owner"),
        ("agent = \"ostinato-agent\"", "agent = \" \"", "agent"),
        ("ready = \"ready\"", "ready = \"\"", "labels.ready"),
        (
            "needs_owner = \"needs-owner\"",
            "needs_owner = \"\"",
            "labels.needs_owner",
        ),
        (
            "in_flight = \"in-flight\"",
            "in_flight = \"\"",
            "labels.in_flight",
        ),
        (
            "checks = \"just pre-review\"",
            "checks = \"\"",
            "commands.checks",
        ),
        (
            "keychain_service = \"ostinato-hdn-loop\"",
            "keychain_service = \"\"",
            "agent_token.keychain_service",
        ),
        (
            "keychain_account = \"ostinato-agent\"",
            "keychain_account = \"\"",
            "agent_token.keychain_account",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        one_problem(
            &format!("blank-{n}"),
            &toml_with(from, to),
            "project.toml",
            &format!("{key} is empty"),
        )?;
    }
    Ok(())
}

#[test]
fn plan_sections_empty() -> TestResult {
    let files = toml_with(
        "sections = [\"Done looks like\", \"Files\", \"Tests\"]",
        "sections = []",
    );
    one_problem("sections", &files, "project.toml", "plan.sections is empty")
}

#[test]
fn plan_blank_entries() -> TestResult {
    one_problem(
        "blank-section",
        &toml_with("\"Files\"", "\" \""),
        "project.toml",
        "plan.sections has a blank entry",
    )?;
    one_problem(
        "blank-screen-path",
        &toml_with("[\"widget/**\"]", "[\"widget/**\", \"\"]"),
        "project.toml",
        "plan.screen_paths has a blank entry",
    )
}

#[test]
fn limits_not_positive() -> TestResult {
    for (n, (from, to, key)) in [
        ("spend_24h_usd = 150", "spend_24h_usd = 0", "spend_24h_usd"),
        (
            "spend_24h_usd = 150",
            "spend_24h_usd = -1.5",
            "spend_24h_usd",
        ),
        (
            "spend_24h_usd = 150",
            "spend_24h_usd = inf",
            "spend_24h_usd",
        ),
        ("session_hours = 3", "session_hours = 0", "session_hours"),
        (
            "silence_minutes = 45",
            "silence_minutes = -45",
            "silence_minutes",
        ),
        ("issues_per_run = 3", "issues_per_run = 0", "issues_per_run"),
    ]
    .into_iter()
    .enumerate()
    {
        one_problem(
            &format!("limit-{n}"),
            &toml_with(from, to),
            "project.toml",
            &format!("limits.{key} is not positive"),
        )?;
    }
    Ok(())
}

#[test]
fn brief_missing_or_blank() -> TestResult {
    one_problem(
        "brief-missing",
        &with("brief.md", None),
        "brief.md",
        "missing",
    )?;
    one_problem(
        "brief-blank",
        &with("brief.md", Some(" \n\n")),
        "brief.md",
        "blank",
    )
}

#[test]
fn risk_missing() -> TestResult {
    one_problem("risk-missing", &with("risk.md", None), "risk.md", "missing")
}

#[test]
fn risk_lacks_a_heading() -> TestResult {
    for (n, heading) in ["Waits for the owner", "Large", "Unsure means wait"]
        .into_iter()
        .enumerate()
    {
        let risk = RISK.replace(&format!("## {heading}"), "## Something else");
        one_problem(
            &format!("risk-heading-{n}"),
            &with("risk.md", Some(&risk)),
            "risk.md",
            &format!("lacks the heading \"{heading}\""),
        )?;
    }
    Ok(())
}

#[test]
fn risk_heading_without_a_list() -> TestResult {
    let risk = RISK.replace("- over 400 added lines\n", "Over 400 added lines.\n");
    one_problem(
        "risk-list",
        &with("risk.md", Some(&risk)),
        "risk.md",
        "\"Large\" has no list item",
    )?;
    let risk = RISK.replace("- a reviewer that cannot tell says wait\n", "");
    one_problem(
        "risk-list-end",
        &with("risk.md", Some(&risk)),
        "risk.md",
        "\"Unsure means wait\" has no list item",
    )
}

#[test]
fn qa_blank() -> TestResult {
    one_problem("qa-blank", &with("qa.md", Some("\n")), "qa.md", "blank")
}

#[test]
fn sandbox_not_one_object() -> TestResult {
    for (n, bad) in ["[]", "{", "{} {}", "\"paths\""].into_iter().enumerate() {
        one_problem(
            &format!("sandbox-{n}"),
            &with("sandbox.json", Some(bad)),
            "sandbox.json",
            "not one JSON object",
        )?;
    }
    Ok(())
}

#[test]
fn every_problem_is_listed() -> TestResult {
    let mut files = toml_with("owner = \"jonyardley\"", "owner = \"\"");
    files.retain(|(name, _)| *name != "brief.md" && *name != "sandbox.json");
    files.push(("sandbox.json", "[]".to_owned()));
    let lines = problems("several", &files)?;
    assert_eq!(lines.len(), 3, "{lines:?}");
    for file in ["project.toml", "brief.md", "sandbox.json"] {
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(&format!("ostinato/{file}: "))),
            "{file}: {lines:?}"
        );
    }
    Ok(())
}

#[test]
fn working_tree_is_read_only_when_asked() -> TestResult {
    let dir = repo("working-tree", &valid())?;
    std::fs::write(dir.join("ostinato/project.toml"), "osti = ")?;
    let out = osti(&dir, &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    let out = osti(&dir, &["--working-tree"])?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("ostinato/project.toml: does not parse"),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn missing_origin_main_says_to_fetch() -> TestResult {
    let dir = repo("no-origin", &valid())?;
    git(&dir, &["update-ref", "-d", "refs/remotes/origin/main"])?;
    let out = osti(&dir, &[])?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("osti: "), "{stderr}");
    assert!(stderr.contains("git fetch"), "{stderr}");
    Ok(())
}

#[test]
fn runs_from_a_subfolder() -> TestResult {
    let dir = repo("subfolder", &valid())?;
    for args in [&[][..], &["--working-tree"][..]] {
        let out = osti(&dir.join("ostinato"), args)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?}: {}",
            String::from_utf8(out.stderr)?
        );
    }
    let out = osti(&dir.join("ostinato"), &["--working-tree"])?;
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "ostinato/ is valid, read from the working tree.\n"
    );
    Ok(())
}

const BAD_GIT_VARS: &[(&str, &str)] = &[
    ("GIT_OBJECT_DIRECTORY", "/nonexistent"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.repositoryformatversion"),
    ("GIT_CONFIG_VALUE_0", "99"),
];

#[test]
fn a_bad_git_object_directory_and_config_do_not_reach_project_check() -> TestResult {
    let dir = repo("bad-git-vars", &valid())?;
    let out = osti_with(&dir, &[], BAD_GIT_VARS)?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    let commit = rev_parse(&dir, &["--short", "refs/remotes/origin/main"])?;
    assert_eq!(
        String::from_utf8(out.stdout)?,
        format!(
            "ostinato/ is valid, read from origin/main at {commit} (local copy, not fetched).\n"
        )
    );
    Ok(())
}

#[test]
fn the_working_tree_check_ignores_bad_git_variables_too() -> TestResult {
    let dir = repo("bad-git-vars-tree", &valid())?;
    let out = osti_with(&dir, &["--working-tree"], BAD_GIT_VARS)?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stderr)?
    );
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "ostinato/ is valid, read from the working tree.\n"
    );
    Ok(())
}
