//! A project's `ostinato/` folder: reading it from origin/main and checking
//! it. docs/project-file.md is the format.

mod risk;
mod source;

use serde::Deserialize;
use source::Source;
use std::fmt;

/// What can go wrong reading the folder, as opposed to a problem in it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    /// There is no origin/main to read from.
    #[error("origin/main is not there to read ostinato/ from; run git fetch and try again")]
    MissingRef,
    /// git could not be run.
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    /// git ran and failed.
    #[error("git {command} failed: {message}")]
    Git {
        /// The git subcommand.
        command: String,
        /// What git said.
        message: String,
    },
    /// A working-tree file could not be read.
    #[error("could not read {path}: {source}")]
    Read {
        /// The file.
        path: String,
        /// Why.
        source: std::io::Error,
    },
    /// The folder has problems, so it cannot be loaded.
    #[error("ostinato/ has {} problem(s): {}", .0.len(), join(.0))]
    Invalid(Vec<Problem>),
}

fn join(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Where the folder is read from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckOptions {
    /// Read the working tree rather than origin/main.
    pub working_tree: bool,
}

/// One thing wrong with the folder: the file and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file under `ostinato/`.
    pub file: &'static str,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ostinato/{}: {}", self.file, self.message)
    }
}

/// The whole folder, read and checked.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Project {
    /// project.toml.
    pub settings: Settings,
    /// brief.md.
    pub brief: String,
    /// risk.md.
    pub risk: String,
    /// qa.md, if there is one.
    pub qa: Option<String>,
    /// sandbox.json, if there is one.
    pub sandbox: Option<serde_json::Map<String, serde_json::Value>>,
}

/// project.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Settings {
    pub osti: String,
    pub project: String,
    pub owner: String,
    pub agent: String,
    pub labels: Labels,
    pub plan: Plan,
    pub commands: Commands,
    #[serde(default)]
    pub limits: Limits,
    pub agent_token: AgentToken,
}

/// `[labels]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Labels {
    pub ready: String,
    pub needs_owner: String,
    pub in_flight: String,
}

/// `[plan]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Plan {
    pub sections: Vec<String>,
    pub screen_paths: Vec<String>,
}

/// `[commands]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Commands {
    pub checks: String,
    #[serde(default)]
    pub setup: Option<String>,
}

/// `[limits]`; each is optional, and Ostinato's default applies otherwise.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Limits {
    pub spend_24h_usd: Option<f64>,
    pub session_hours: Option<i64>,
    pub silence_minutes: Option<i64>,
    pub issues_per_run: Option<i64>,
}

/// `[agent_token]`: the Keychain item holding the agent's token.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AgentToken {
    pub keychain_service: String,
    pub keychain_account: String,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Checked {
    /// Every problem, none when the folder is valid.
    pub problems: Vec<Problem>,
    /// The origin/main commit read, abbreviated; `None` for the working tree.
    pub commit: Option<String>,
}

/// Checks the folder and lists every problem in it.
///
/// # Errors
///
/// When the folder cannot be read: no origin/main, or git or the disk
/// failing.
pub fn check(options: &CheckOptions) -> Result<Checked, ProjectError> {
    let source = Source::open(options.working_tree)?;
    let (_, problems) = read(&source)?;
    let commit = source.short_commit()?;
    Ok(Checked { problems, commit })
}

/// Reads the folder for use, refusing it if it has any problem.
///
/// # Errors
///
/// As [`check`], or [`ProjectError::Invalid`] with every problem.
pub fn load(options: &CheckOptions) -> Result<Project, ProjectError> {
    load_from(&Source::open(options.working_tree)?)
}

fn load_from(source: &Source) -> Result<Project, ProjectError> {
    match read(source)? {
        (Some(project), problems) if problems.is_empty() => Ok(project),
        (_, problems) => Err(ProjectError::Invalid(problems)),
    }
}

fn read(source: &Source) -> Result<(Option<Project>, Vec<Problem>), ProjectError> {
    let mut problems = Vec::new();
    let mut text = |file: &'static str, required: bool| -> Result<Option<String>, ProjectError> {
        match source.read(file)? {
            None if required => {
                problems.push(problem(file, "is missing"));
                Ok(None)
            }
            None => Ok(None),
            Some(bytes) => {
                if let Ok(text) = String::from_utf8(bytes) {
                    Ok(Some(text))
                } else {
                    problems.push(problem(file, "is not UTF-8 text"));
                    Ok(None)
                }
            }
        }
    };
    let toml_text = text("project.toml", true)?;
    let brief = text("brief.md", true)?;
    let risk = text("risk.md", true)?;
    let qa = text("qa.md", false)?;
    let sandbox_text = text("sandbox.json", false)?;

    let settings = toml_text.and_then(|t| match toml::from_str::<Settings>(&t) {
        Ok(settings) => {
            check_settings(&settings, &mut problems);
            Some(settings)
        }
        Err(err) => {
            let message = format!("does not parse: {}", err.message());
            problems.push(problem("project.toml", &message));
            None
        }
    });
    if brief.as_deref().is_some_and(is_blank) {
        problems.push(problem("brief.md", "is blank"));
    }
    if let Some(risk) = &risk {
        check_risk(risk, &mut problems);
    }
    if qa.as_deref().is_some_and(is_blank) {
        problems.push(problem("qa.md", "is present but blank"));
    }
    let sandbox = sandbox_text.and_then(|t| {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&t) {
            Some(map)
        } else {
            problems.push(problem("sandbox.json", "is not one JSON object"));
            None
        }
    });
    let project = match (settings, brief, risk) {
        (Some(settings), Some(brief), Some(risk)) => Some(Project {
            settings,
            brief,
            risk,
            qa,
            sandbox,
        }),
        _ => None,
    };
    Ok((project, problems))
}

fn problem(file: &'static str, message: &str) -> Problem {
    Problem {
        file,
        message: message.to_owned(),
    }
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn check_settings(settings: &Settings, problems: &mut Vec<Problem>) {
    let mut say = |message: String| problems.push(problem("project.toml", &message));
    check_version(&settings.osti, &mut say);
    let repo_ok = settings
        .project
        .split_once('/')
        .is_some_and(|(owner, repo)| {
            [owner, repo]
                .iter()
                .all(|part| !part.is_empty() && !part.contains(['/', ' ', '\t']))
        });
    if !repo_ok {
        say(format!("project {:?} is not owner/repo", settings.project));
    }
    let required = [
        ("owner", &settings.owner),
        ("agent", &settings.agent),
        ("labels.ready", &settings.labels.ready),
        ("labels.needs_owner", &settings.labels.needs_owner),
        ("labels.in_flight", &settings.labels.in_flight),
        ("commands.checks", &settings.commands.checks),
        (
            "agent_token.keychain_service",
            &settings.agent_token.keychain_service,
        ),
        (
            "agent_token.keychain_account",
            &settings.agent_token.keychain_account,
        ),
    ];
    for (key, value) in required {
        if is_blank(value) {
            say(format!("{key} is empty"));
        }
    }
    if settings.plan.sections.is_empty() {
        say("plan.sections is empty".to_owned());
    }
    for (key, entries) in [
        ("plan.sections", &settings.plan.sections),
        ("plan.screen_paths", &settings.plan.screen_paths),
    ] {
        if entries.iter().any(|entry| is_blank(entry)) {
            say(format!("{key} has a blank entry"));
        }
    }
    let limits = &settings.limits;
    if limits
        .spend_24h_usd
        .is_some_and(|v| !v.is_finite() || v <= 0.0)
    {
        say("limits.spend_24h_usd is not positive".to_owned());
    }
    for (key, value) in [
        ("session_hours", limits.session_hours),
        ("silence_minutes", limits.silence_minutes),
        ("issues_per_run", limits.issues_per_run),
    ] {
        if value.is_some_and(|v| v <= 0) {
            say(format!("limits.{key} is not positive"));
        }
    }
}

fn check_version(range: &str, say: &mut impl FnMut(String)) {
    let running = env!("CARGO_PKG_VERSION");
    match semver::VersionReq::parse(range) {
        Err(err) => say(format!("osti {range:?} is not a version range: {err}")),
        Ok(req) => {
            if semver::Version::parse(running).is_ok_and(|version| !req.matches(&version)) {
                say(format!(
                    "osti {range:?} does not include this osti, version {running}"
                ));
            }
        }
    }
}

fn check_risk(text: &str, problems: &mut Vec<Problem>) {
    let found = risk::headings(text);
    for wanted in risk::HEADINGS {
        match found.iter().find(|(title, _)| title == wanted) {
            None => problems.push(problem("risk.md", &format!("lacks the heading {wanted:?}"))),
            Some((_, false)) => problems.push(problem(
                "risk.md",
                &format!("the heading {wanted:?} has no list item under it"),
            )),
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_refuses_a_folder_with_problems() {
        let root = std::env::temp_dir().join(format!("osti-project-load-{}", std::process::id()));
        let folder = root.join("ostinato");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("brief.md"), " \n").unwrap();
        let loaded = load_from(&Source::Disk(root.clone()));
        std::fs::remove_dir_all(&root).unwrap();
        match loaded {
            Err(ProjectError::Invalid(problems)) => assert_eq!(problems.len(), 3, "{problems:?}"),
            other => panic!("expected Invalid, got {other:?}"),
        }
    }
}
