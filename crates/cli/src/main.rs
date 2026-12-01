//! osti, the Ostinato command.
//!
//! This file parses the arguments and hands each subcommand to its file in
//! `cmd/`. It belongs to the foundation and no lane edits it, so every flag a
//! lane needs is declared here up front. Lanes fill in `cmd/<name>.rs`.

mod cmd;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Records what unattended Claude Code loops do.
#[derive(Debug, Parser)]
#[command(name = "osti", version, about, propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Add one line to a project's run record, and post the issue note for
    /// picked, stage, draft, parked and attempt ended.
    // Boxed, as the largest by far.
    Write(Box<WriteArgs>),
    /// Price one Claude Code session at API prices and print it as JSON.
    Price(PriceArgs),
    /// Run as a Claude Code `PreToolUse` hook on Bash, reading the event on
    /// standard input; exit 2 refuses the command.
    Guard(GuardArgs),
    /// Build the weekly report from the run records.
    Report(ReportArgs),
    /// Check a run record against the format.
    Check(CheckArgs),
    /// Run the loop on this project's ready issues, from its main checkout.
    Loop(LoopArgs),
    /// Work with the project's `ostinato/` folder.
    Project(ProjectArgs),
    /// Sum what a project's loop sessions cost over the last few hours,
    /// from its run record.
    Spend(SpendArgs),
}

/// `osti write <event>`: the flags every event shares, then the event.
#[derive(Debug, Args)]
pub struct WriteArgs {
    /// The project whose record gets the line, as owner/repo.
    #[arg(long, env = "OSTINATO_PROJECT", global = true)]
    pub project: Option<String>,
    /// The run the line belongs to.
    #[arg(long, env = "OSTINATO_RUN", global = true)]
    pub run: Option<String>,
    /// Write the line but post no issue note.
    #[arg(long, global = true)]
    pub no_note: bool,
    /// Use this UTC timestamp in place of now, for tests and backfilling.
    #[arg(long, env = "OSTINATO_AT", global = true, hide = true)]
    pub at: Option<String>,
    #[command(subcommand)]
    pub event: WriteEvent,
}

/// The item an event is about.
#[derive(Debug, Args)]
pub struct ItemArgs {
    /// A host neutral key such as intrada#2806.
    #[arg(long)]
    pub item: String,
    /// The item's link.
    #[arg(long)]
    pub url: Option<String>,
}

/// Fields no flag names. The format keeps unknown fields, so a loop can
/// write one before the kit knows it. Given after the event, since clap
/// would drop values given on both sides of it.
#[derive(Debug, Args)]
pub struct FieldArgs {
    /// A field to add to the line as it is; repeat for each.
    #[arg(long = "field", value_name = "KEY=VALUE", value_parser = parse_field)]
    pub fields: Vec<(String, String)>,
}

/// Which attempt and sessions an event belongs to.
#[derive(Debug, Args)]
pub struct AttemptArgs {
    /// Which attempt at the item, counting from 1.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    pub attempt: Option<u32>,
    /// A Claude Code session the attempt ran; repeat for each.
    #[arg(long = "session", value_name = "ID")]
    pub sessions: Vec<String>,
}

/// The issue note an event posts, when it posts one.
#[derive(Debug, Args)]
pub struct NoteArgs {
    /// The note's text in place of the usual one line: a heading such as
    /// "Ostinato: built", then a summary, the pull request's link and its
    /// CI state.
    #[arg(long, value_name = "TEXT", conflicts_with = "body_file")]
    pub body: Option<String>,
    /// Read the note's text from this file; "-" reads standard input.
    #[arg(long, value_name = "PATH")]
    pub body_file: Option<PathBuf>,
}

/// One event per subcommand, named as in the record with dashes; the record's
/// own underscore names work too.
#[derive(Debug, Subcommand)]
pub enum WriteEvent {
    /// A loop started a run.
    #[command(alias = "run_started")]
    RunStarted {
        /// A cap on the run, such as issues=3 or `spend_24h_usd=150`;
        /// repeat for each.
        #[arg(long = "cap", value_name = "NAME=VALUE", value_parser = parse_cap)]
        caps: Vec<(String, f64)>,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// The loop picked an item.
    Picked {
        #[command(flatten)]
        item: ItemArgs,
        /// Which attempt at this item, counting from 1.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        attempt: u32,
        #[command(flatten)]
        note: NoteArgs,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// A session finished a stage, such as brief, built, reviewed or qa.
    Stage {
        /// The stage's name; free text.
        stage: String,
        #[command(flatten)]
        item: ItemArgs,
        #[command(flatten)]
        attempt: AttemptArgs,
        #[command(flatten)]
        note: NoteArgs,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// A session opened a draft pull request.
    Draft {
        #[command(flatten)]
        item: ItemArgs,
        /// The pull request, as a key such as intrada#2848.
        #[arg(long)]
        pr: String,
        #[command(flatten)]
        attempt: AttemptArgs,
        #[command(flatten)]
        note: NoteArgs,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// The attempt stopped with a question for the owner.
    Parked {
        #[command(flatten)]
        item: ItemArgs,
        #[command(flatten)]
        attempt: AttemptArgs,
        #[command(flatten)]
        note: NoteArgs,
        /// A short reason code.
        #[arg(long)]
        reason: String,
        /// The question for the owner.
        #[arg(long)]
        question: String,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// An attempt at an item ended; prices its sessions unless a cost is
    /// given.
    #[command(alias = "attempt_ended")]
    AttemptEnded {
        #[command(flatten)]
        item: ItemArgs,
        /// How the attempt ended.
        #[arg(long, value_enum)]
        outcome: OutcomeArg,
        /// The cost in US dollars, in place of pricing the sessions.
        #[arg(long, value_parser = parse_usd)]
        cost_usd: Option<f64>,
        #[command(flatten)]
        attempt: AttemptArgs,
        #[command(flatten)]
        note: NoteArgs,
        /// The sessions' working directory, to find their transcripts.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Leave the cost out rather than pricing the sessions.
        #[arg(long, conflicts_with = "cost_usd")]
        no_price: bool,
        #[command(flatten)]
        extra: FieldArgs,
    },
    /// The run ended.
    #[command(alias = "run_ended")]
    RunEnded {
        /// How many attempts the run made.
        #[arg(long)]
        attempts: Option<u32>,
        #[command(flatten)]
        extra: FieldArgs,
    },
}

/// How an attempt ended, as `--outcome` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutcomeArg {
    Draft,
    Parked,
    Stalled,
    Capped,
    Failed,
    Cancelled,
}

/// `osti price --session ID`.
#[derive(Debug, Args)]
pub struct PriceArgs {
    /// The Claude Code session id.
    #[arg(long)]
    pub session: String,
    /// The session's working directory, as a hint: its project folder is
    /// searched first, and the search widens to every project folder when
    /// the session is not there.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Look for transcripts here in place of ~/.claude/projects.
    #[arg(long)]
    pub projects_dir: Option<PathBuf>,
}

/// `osti guard` reads a hook event; `osti guard install` sets the hook up.
#[derive(Debug, Args)]
pub struct GuardArgs {
    #[command(subcommand)]
    pub action: Option<GuardAction>,
}

#[derive(Debug, Subcommand)]
pub enum GuardAction {
    /// Write the guard hook into a worktree's local Claude settings.
    Install {
        /// The worktree to guard.
        #[arg(long)]
        worktree: PathBuf,
        /// One more branch the push rule protects, on top of main, master
        /// and each remote's own. Added as a line to the worktree's marker
        /// file, `.claude/ostinato-session`, which also marks the worktree
        /// as an Ostinato session. May be given more than once.
        #[arg(long = "default-branch", value_name = "NAME")]
        default_branches: Vec<String>,
        /// Name this osti in the hook even when it runs from a cargo build
        /// folder, rather than looking for an installed one on the PATH.
        /// `cargo clean` then leaves the hook refusing every command until
        /// the install is run again. `OSTINATO_GUARD_OSTI`, when set, still
        /// names the osti instead.
        #[arg(long)]
        force: bool,
        /// The project's ready label, written into the session marker so
        /// the guard refuses a session adding it.
        #[arg(long, value_name = "NAME", value_parser = parse_ready_label)]
        ready_label: Option<String>,
    },
    /// Print the full `--settings` value a loop starts a session in this
    /// worktree with: hooks kept on, and the sandbox block.
    SandboxSettings {
        /// The worktree the session runs in.
        #[arg(long)]
        worktree: PathBuf,
    },
    /// Start a short sandboxed session in this worktree and check that it
    /// reaches GitHub as the agent account.
    Probe {
        /// The worktree to probe.
        #[arg(long)]
        worktree: PathBuf,
    },
}

/// `osti loop` runs the loop; `osti loop stop` stops it.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct LoopArgs {
    #[command(subcommand)]
    pub action: Option<LoopAction>,
    /// Build this one issue, by number, rather than picking the next ready
    /// one.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub issue: Option<u64>,
}

#[derive(Debug, Subcommand)]
pub enum LoopAction {
    /// Stop the running loop once its current attempt ends.
    Stop,
}

/// `osti project <action>`.
#[derive(Debug, Args)]
pub struct ProjectArgs {
    #[command(subcommand)]
    pub action: ProjectAction,
}

#[derive(Debug, Subcommand)]
pub enum ProjectAction {
    /// Check the project's `ostinato/` folder: its format, the osti version
    /// range and the risk policy's headings.
    Check {
        /// Check the folder as it is in the working tree rather than on
        /// origin/main, for the project's own CI.
        #[arg(long)]
        working_tree: bool,
    },
}

/// `osti spend --project OWNER/REPO --hours N`.
#[derive(Debug, Args)]
pub struct SpendArgs {
    /// The project whose record to read, as owner/repo.
    #[arg(long, value_name = "OWNER/REPO", value_parser = parse_owner_repo)]
    pub project: String,
    /// How many hours back to sum, from now.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub hours: u32,
}

/// `osti report`.
#[derive(Debug, Args)]
pub struct ReportArgs {
    /// The first day covered, as YYYY-MM-DD; seven days ago by default.
    #[arg(long)]
    pub since: Option<String>,
    /// The records folder, in place of the usual one.
    #[arg(long)]
    pub records_dir: Option<PathBuf>,
    /// Write the page here in place of standard output.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

/// `osti check`: one project's record, or one file.
#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The project whose record to check, as owner/repo.
    #[arg(long, env = "OSTINATO_PROJECT")]
    pub project: Option<String>,
    /// A record file to check. Wins over --project, so a loop session's
    /// `OSTINATO_PROJECT` does not get in the way.
    #[arg(long)]
    pub file: Option<PathBuf>,
}

/// Reads a money or cap value: a finite number, zero or more.
fn parse_amount(text: &str) -> Result<f64, String> {
    let value = text
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("{text:?} is not a number"))?;
    if !value.is_finite() || value.is_sign_negative() {
        return Err(format!("{text:?} must be a finite number, zero or more"));
    }
    Ok(value)
}

/// Reads `--cost-usd`.
fn parse_usd(text: &str) -> Result<f64, String> {
    parse_amount(text)
}

/// Reads `NAME=VALUE` for `--cap`.
fn parse_cap(text: &str) -> Result<(String, f64), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("expected NAME=VALUE, got {text:?}"))?;
    if name.is_empty() {
        return Err(format!("the cap in {text:?} has no name"));
    }
    let value = parse_amount(value).map_err(|err| format!("the value of {name}: {err}"))?;
    Ok((name.to_owned(), value))
}

/// Reads `KEY=VALUE` for `--field`. The key is a field name: letters,
/// digits and underscores, not starting with a digit. The value is text;
/// lane A decides how it is written.
fn parse_field(text: &str) -> Result<(String, String), String> {
    let (key, value) = text
        .split_once('=')
        .ok_or_else(|| format!("expected KEY=VALUE, got {text:?}"))?;
    let well_formed = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !well_formed {
        return Err(format!(
            "the field name {key:?} must be letters, digits and underscores"
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}

/// Reads `--ready-label`: text a marker line can hold, spaces allowed.
fn parse_ready_label(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("the ready label is empty".to_owned());
    }
    ostinato_guard::check_ready_label(text).map_err(|err| err.to_string())?;
    Ok(text.to_owned())
}

/// Reads an `OWNER/REPO` project: one slash, text either side.
fn parse_owner_repo(text: &str) -> Result<String, String> {
    match text.split_once('/') {
        Some((owner, repo)) if !owner.is_empty() && !repo.is_empty() && !repo.contains('/') => {
            Ok(text.to_owned())
        }
        _ => Err(format!("expected OWNER/REPO, got {text:?}")),
    }
}

/// The exit code that makes Claude Code refuse a tool call. It refuses on
/// no other code, so the guard hook leaves with this on every failure.
const HOOK_REFUSE: u8 = 2;

/// From here on, a panic refuses the command: it prints why and exits 2,
/// rather than unwinding to Rust's usual exit code 101, which Claude Code
/// would take as letting the command through. Exiting inside the hook also
/// covers a build that aborts on panic.
fn refuse_on_panic() {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("osti guard refused this command: it failed unexpectedly. {info}");
        std::process::exit(i32::from(HOOK_REFUSE));
    }));
}

/// The guard hook's exit code: what the guard returned, or 2 for any error.
fn hook_exit(result: cmd::CmdResult) -> ExitCode {
    result.unwrap_or_else(|err| {
        eprintln!("osti guard refused this command: {err}");
        ExitCode::from(HOOK_REFUSE)
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Command::Guard(args) = &cli.command
        && args.action.is_none()
    {
        refuse_on_panic();
        return hook_exit(cmd::guard::run(args));
    }
    let result = match cli.command {
        Command::Write(args) => cmd::write::run(&args),
        Command::Price(args) => cmd::price::run(&args),
        Command::Guard(args) => cmd::guard::run(&args),
        Command::Report(args) => cmd::report::run(&args),
        Command::Check(args) => cmd::check::run(&args),
        Command::Loop(args) => cmd::loop_::run(&args),
        Command::Project(args) => cmd::project::run(&args),
        Command::Spend(args) => cmd::spend::run(&args),
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("osti: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn write(args: &[&str]) -> WriteArgs {
        let cli = Cli::try_parse_from(["osti", "write"].iter().chain(args)).unwrap();
        let Command::Write(write) = cli.command else {
            panic!("expected write");
        };
        *write
    }

    #[test]
    fn arguments_are_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn write_stage_parses() {
        let args = write(&[
            "--project",
            "jonyardley/intrada",
            "--run",
            "r-1402",
            "stage",
            "built",
            "--item",
            "intrada#2806",
        ]);
        assert_eq!(args.project.as_deref(), Some("jonyardley/intrada"));
        let WriteEvent::Stage { stage, item, .. } = args.event else {
            panic!("expected stage");
        };
        assert_eq!(stage, "built");
        assert_eq!(item.item, "intrada#2806");
    }

    #[test]
    fn write_flags_may_follow_the_event() {
        let args = write(&[
            "attempt_ended",
            "--item",
            "intrada#2806",
            "--outcome",
            "draft",
            "--session",
            "a",
            "--session",
            "b",
            "--run",
            "r-1",
        ]);
        assert_eq!(args.run.as_deref(), Some("r-1"));
        let WriteEvent::AttemptEnded {
            outcome, attempt, ..
        } = args.event
        else {
            panic!("expected attempt_ended");
        };
        assert_eq!(outcome, OutcomeArg::Draft);
        assert_eq!(attempt.sessions, ["a", "b"]);
    }

    #[test]
    fn note_body_comes_as_text_or_a_file() {
        let args = write(&[
            "stage",
            "built",
            "--item",
            "intrada#2806",
            "--body",
            "Ostinato: built\n\nA summary.\n\nDraft intrada#2848, CI green.",
        ]);
        let WriteEvent::Stage { note, .. } = args.event else {
            panic!("expected stage");
        };
        assert!(
            note.body
                .is_some_and(|b| b.starts_with("Ostinato: built\n"))
        );
        for event in [
            &["picked", "--item", "i#1"][..],
            &["stage", "qa", "--item", "i#1"],
            &["draft", "--item", "i#1", "--pr", "i#2"],
            &[
                "parked",
                "--item",
                "i#1",
                "--reason",
                "r",
                "--question",
                "q",
            ],
            &["attempt-ended", "--item", "i#1", "--outcome", "parked"],
        ] {
            let mut line = event.to_vec();
            line.extend(["--body-file", "-"]);
            let parsed = write(&line);
            let note = match parsed.event {
                WriteEvent::Picked { note, .. }
                | WriteEvent::Stage { note, .. }
                | WriteEvent::Draft { note, .. }
                | WriteEvent::Parked { note, .. }
                | WriteEvent::AttemptEnded { note, .. } => note,
                other => panic!("unexpected {other:?}"),
            };
            assert_eq!(note.body_file.as_deref(), Some(std::path::Path::new("-")));
        }
        let both = Cli::try_parse_from([
            "osti",
            "write",
            "stage",
            "built",
            "--item",
            "i#1",
            "--body",
            "x",
            "--body-file",
            "f",
        ]);
        assert!(both.is_err());
    }

    #[test]
    fn events_name_their_attempt_and_sessions() {
        for event in [
            &["stage", "built", "--item", "i#1"][..],
            &["draft", "--item", "i#1", "--pr", "i#2"],
            &[
                "parked",
                "--item",
                "i#1",
                "--reason",
                "r",
                "--question",
                "q",
            ],
            &["attempt-ended", "--item", "i#1", "--outcome", "draft"],
        ] {
            let mut line = event.to_vec();
            line.extend(["--attempt", "2", "--session", "s-1", "--session", "s-2"]);
            let parsed = write(&line);
            let attempt = match parsed.event {
                WriteEvent::Stage { attempt, .. }
                | WriteEvent::Draft { attempt, .. }
                | WriteEvent::Parked { attempt, .. }
                | WriteEvent::AttemptEnded { attempt, .. } => attempt,
                other => panic!("unexpected {other:?}"),
            };
            assert_eq!(attempt.attempt, Some(2));
            assert_eq!(attempt.sessions, ["s-1", "s-2"]);
        }
        let zero = Cli::try_parse_from([
            "osti",
            "write",
            "stage",
            "b",
            "--item",
            "i#1",
            "--attempt",
            "0",
        ]);
        assert!(zero.is_err());
    }

    #[test]
    fn fields_repeat_on_every_event() {
        for event in [
            &["run-started", "--cap", "issues=3"][..],
            &["picked", "--item", "i#1"],
            &["stage", "built", "--item", "i#1"],
            &["draft", "--item", "i#1", "--pr", "i#2"],
            &[
                "parked",
                "--item",
                "i#1",
                "--reason",
                "r",
                "--question",
                "q",
            ],
            &["attempt-ended", "--item", "i#1", "--outcome", "draft"],
            &["run-ended"],
        ] {
            let mut line = event.to_vec();
            line.extend(["--field", "loop=crew", "--field", "note=a=b"]);
            let extra = match write(&line).event {
                WriteEvent::RunStarted { extra, .. }
                | WriteEvent::Picked { extra, .. }
                | WriteEvent::Stage { extra, .. }
                | WriteEvent::Draft { extra, .. }
                | WriteEvent::Parked { extra, .. }
                | WriteEvent::AttemptEnded { extra, .. }
                | WriteEvent::RunEnded { extra, .. } => extra,
            };
            assert_eq!(
                extra.fields,
                [
                    ("loop".to_owned(), "crew".to_owned()),
                    ("note".to_owned(), "a=b".to_owned()),
                ]
            );
        }
        let bad = Cli::try_parse_from(["osti", "write", "run-ended", "--field", "no-equals"]);
        assert!(bad.is_err());
        let before = Cli::try_parse_from(["osti", "write", "--field", "a=b", "run-ended"]);
        assert!(
            before.is_err(),
            "a field before the event must not be dropped quietly"
        );
        assert!(parse_field("=x").is_err());
        assert!(parse_field("1x=y").is_err());
        assert!(parse_field("a b=y").is_err());
        assert_eq!(parse_field("_k="), Ok(("_k".to_owned(), String::new())));
    }

    #[test]
    fn caps_parse() {
        assert_eq!(parse_cap("issues=3"), Ok(("issues".to_owned(), 3.0)));
        assert_eq!(
            parse_cap("spend_24h_usd=0"),
            Ok(("spend_24h_usd".to_owned(), 0.0))
        );
        assert!(parse_cap("issues").is_err());
        assert!(parse_cap("issues=many").is_err());
        assert!(parse_cap("=3").is_err());
    }

    #[test]
    fn amounts_must_be_finite_and_not_negative() {
        for bad in [
            "NaN", "nan", "inf", "-inf", "infinity", "1e999", "-1", "-0", "-0.01",
        ] {
            assert!(parse_amount(bad).is_err(), "{bad}");
            assert!(parse_cap(&format!("issues={bad}")).is_err(), "{bad}");
        }
        assert_eq!(parse_usd("12.5"), Ok(12.5));
        let base = [
            "osti",
            "write",
            "attempt-ended",
            "--item",
            "i#1",
            "--outcome",
            "draft",
        ];
        for bad in ["--cost-usd=-1", "--cost-usd=NaN", "--cost-usd=inf"] {
            let mut line = base.to_vec();
            line.push(bad);
            assert!(Cli::try_parse_from(line).is_err(), "{bad}");
        }
        let mut line = base.to_vec();
        line.push("--cost-usd=3.25");
        assert!(Cli::try_parse_from(line).is_ok());
        let cap = Cli::try_parse_from(["osti", "write", "run-started", "--cap", "issues=-3"]);
        assert!(cap.is_err());
    }

    #[test]
    fn check_takes_a_file_or_a_project() {
        let cli = Cli::try_parse_from(["osti", "check", "--file", "r.jsonl", "--project", "o/r"])
            .unwrap();
        let Command::Check(args) = cli.command else {
            panic!("expected check");
        };
        assert!(args.file.is_some());
    }

    #[test]
    fn guard_runs_bare_or_installs() {
        let bare = Cli::try_parse_from(["osti", "guard"]).unwrap();
        assert!(matches!(
            bare.command,
            Command::Guard(GuardArgs { action: None })
        ));
        let install =
            Cli::try_parse_from(["osti", "guard", "install", "--worktree", "/tmp/w"]).unwrap();
        assert!(matches!(
            install.command,
            Command::Guard(GuardArgs {
                action: Some(GuardAction::Install { .. })
            })
        ));
    }

    #[test]
    fn guard_install_takes_default_branches_and_force() {
        let Command::Guard(GuardArgs {
            action:
                Some(GuardAction::Install {
                    default_branches,
                    force,
                    ..
                }),
        }) = Cli::try_parse_from(["osti", "guard", "install", "--worktree", "/tmp/w"])
            .unwrap()
            .command
        else {
            panic!("expected guard install");
        };
        assert_eq!(default_branches, Vec::<String>::new());
        assert!(!force);
        let Command::Guard(GuardArgs {
            action:
                Some(GuardAction::Install {
                    default_branches,
                    force,
                    ..
                }),
        }) = Cli::try_parse_from([
            "osti",
            "guard",
            "install",
            "--worktree",
            "/tmp/w",
            "--default-branch",
            "trunk",
            "--default-branch=release",
            "--force",
        ])
        .unwrap()
        .command
        else {
            panic!("expected guard install");
        };
        assert_eq!(default_branches, ["trunk", "release"]);
        assert!(force);
    }

    #[test]
    fn loop_runs_bare_or_stops() {
        let bare = Cli::try_parse_from(["osti", "loop"]).unwrap();
        assert!(matches!(
            bare.command,
            Command::Loop(LoopArgs { action: None, .. })
        ));
        let stop = Cli::try_parse_from(["osti", "loop", "stop"]).unwrap();
        assert!(matches!(
            stop.command,
            Command::Loop(LoopArgs {
                action: Some(LoopAction::Stop),
                ..
            })
        ));
    }

    #[test]
    fn loop_takes_one_issue() {
        let Command::Loop(LoopArgs { action, issue }) =
            Cli::try_parse_from(["osti", "loop", "--issue", "64"])
                .unwrap()
                .command
        else {
            panic!("expected loop");
        };
        assert!(action.is_none());
        assert_eq!(issue, Some(64));
        for bad in [
            &["osti", "loop", "--issue"][..],
            &["osti", "loop", "--issue", "0"],
            &["osti", "loop", "--issue", "x"],
            &["osti", "loop", "--issue", "64", "stop"],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn spend_takes_a_project_and_hours() {
        let Command::Spend(SpendArgs { project, hours }) = Cli::try_parse_from([
            "osti",
            "spend",
            "--project",
            "jonyardley/intrada",
            "--hours",
            "24",
        ])
        .unwrap()
        .command
        else {
            panic!("expected spend");
        };
        assert_eq!(project, "jonyardley/intrada");
        assert_eq!(hours, 24);
        for bad in [
            &["osti", "spend", "--hours", "24"][..],
            &["osti", "spend", "--project", "o/r"],
            &["osti", "spend", "--project", "o/r", "--hours", "0"],
            &["osti", "spend", "--project", "o/r", "--hours", "-1"],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn guard_install_takes_a_ready_label() {
        let Command::Guard(GuardArgs {
            action: Some(GuardAction::Install { ready_label, .. }),
        }) = Cli::try_parse_from([
            "osti",
            "guard",
            "install",
            "--worktree",
            "/tmp/w",
            "--ready-label",
            "ready",
        ])
        .unwrap()
        .command
        else {
            panic!("expected guard install");
        };
        assert_eq!(ready_label.as_deref(), Some("ready"));
        assert!(
            Cli::try_parse_from(["osti", "guard", "--ready-label", "ready"]).is_err(),
            "the ready label belongs to install only"
        );
    }

    #[test]
    fn project_check_reads_main_unless_told() {
        let Command::Project(ProjectArgs {
            action: ProjectAction::Check { working_tree },
        }) = Cli::try_parse_from(["osti", "project", "check"])
            .unwrap()
            .command
        else {
            panic!("expected project check");
        };
        assert!(!working_tree);
        assert!(Cli::try_parse_from(["osti", "project"]).is_err());
    }

    #[test]
    fn guard_sandbox_settings_and_probe_take_a_worktree() {
        for action in ["sandbox-settings", "probe"] {
            assert!(Cli::try_parse_from(["osti", "guard", action]).is_err());
        }
        let settings =
            Cli::try_parse_from(["osti", "guard", "sandbox-settings", "--worktree", "/tmp/w"])
                .unwrap();
        assert!(matches!(
            settings.command,
            Command::Guard(GuardArgs {
                action: Some(GuardAction::SandboxSettings { .. })
            })
        ));
        let probe =
            Cli::try_parse_from(["osti", "guard", "probe", "--worktree", "/tmp/w"]).unwrap();
        assert!(matches!(
            probe.command,
            Command::Guard(GuardArgs {
                action: Some(GuardAction::Probe { .. })
            })
        ));
    }

    #[test]
    fn guard_errors_refuse() {
        let refused = hook_exit(Err("the guard broke".into()));
        assert_eq!(format!("{refused:?}"), format!("{:?}", ExitCode::from(2)));
        let allowed = hook_exit(Ok(ExitCode::SUCCESS));
        assert_eq!(format!("{allowed:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    /// Runs itself again as a child that installs the guard's panic hook and
    /// panics, and checks the child exits 2.
    #[test]
    fn guard_panics_refuse() {
        if std::env::var_os("OSTI_GUARD_PANIC_CHILD").is_some() {
            refuse_on_panic();
            panic!("a guard bug");
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::guard_panics_refuse", "--test-threads=1"])
            .env("OSTI_GUARD_PANIC_CHILD", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2));
    }
}
