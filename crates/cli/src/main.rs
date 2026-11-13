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
    /// Add one line to a project's run record, and post the issue note for a
    /// stage.
    Write(WriteArgs),
    /// Price one Claude Code session at API prices and print it as JSON.
    Price(PriceArgs),
    /// Run as a Claude Code `PreToolUse` hook on Bash, reading the event on
    /// standard input; exit 2 refuses the command.
    Guard(GuardArgs),
    /// Build the weekly report from the run records.
    Report(ReportArgs),
    /// Check a run record against the format.
    Check(CheckArgs),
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
    },
    /// The loop picked an item.
    Picked {
        #[command(flatten)]
        item: ItemArgs,
        /// Which attempt at this item, counting from 1.
        #[arg(long, default_value_t = 1)]
        attempt: u32,
    },
    /// A session finished a stage, such as brief, built, reviewed or qa.
    Stage {
        /// The stage's name; free text.
        stage: String,
        #[command(flatten)]
        item: ItemArgs,
    },
    /// A session opened a draft pull request.
    Draft {
        #[command(flatten)]
        item: ItemArgs,
        /// The pull request, as a key such as intrada#2848.
        #[arg(long)]
        pr: String,
    },
    /// The attempt stopped with a question for the owner.
    Parked {
        #[command(flatten)]
        item: ItemArgs,
        /// A short reason code.
        #[arg(long)]
        reason: String,
        /// The question for the owner.
        #[arg(long)]
        question: String,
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
        #[arg(long)]
        cost_usd: Option<f64>,
        /// A Claude Code session the attempt ran; repeat for each.
        #[arg(long = "session", value_name = "ID")]
        sessions: Vec<String>,
        /// The sessions' working directory, to find their transcripts.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Leave the cost out rather than pricing the sessions.
        #[arg(long, conflicts_with = "cost_usd")]
        no_price: bool,
    },
    /// The run ended.
    #[command(alias = "run_ended")]
    RunEnded {
        /// How many attempts the run made.
        #[arg(long)]
        attempts: Option<u32>,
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
    /// The session's working directory, to narrow the search.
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
    },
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
    #[arg(long, env = "OSTINATO_PROJECT", conflicts_with = "file")]
    pub project: Option<String>,
    /// A record file to check.
    #[arg(long)]
    pub file: Option<PathBuf>,
}

/// Reads `NAME=VALUE` for `--cap`.
fn parse_cap(text: &str) -> Result<(String, f64), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("expected NAME=VALUE, got {text:?}"))?;
    let value = value
        .parse::<f64>()
        .map_err(|_| format!("the value of {name} is not a number: {value:?}"))?;
    Ok((name.to_owned(), value))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Write(args) => cmd::write::run(&args),
        Command::Price(args) => cmd::price::run(&args),
        Command::Guard(args) => cmd::guard::run(&args),
        Command::Report(args) => cmd::report::run(&args),
        Command::Check(args) => cmd::check::run(&args),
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

    #[test]
    fn arguments_are_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn write_stage_parses() {
        let cli = Cli::try_parse_from([
            "osti",
            "write",
            "--project",
            "jonyardley/intrada",
            "--run",
            "r-1402",
            "stage",
            "built",
            "--item",
            "intrada#2806",
        ])
        .unwrap();
        let Command::Write(args) = cli.command else {
            panic!("expected write");
        };
        assert_eq!(args.project.as_deref(), Some("jonyardley/intrada"));
        let WriteEvent::Stage { stage, item } = args.event else {
            panic!("expected stage");
        };
        assert_eq!(stage, "built");
        assert_eq!(item.item, "intrada#2806");
    }

    #[test]
    fn write_flags_may_follow_the_event() {
        let cli = Cli::try_parse_from([
            "osti",
            "write",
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
        ])
        .unwrap();
        let Command::Write(args) = cli.command else {
            panic!("expected write");
        };
        assert_eq!(args.run.as_deref(), Some("r-1"));
        let WriteEvent::AttemptEnded {
            outcome, sessions, ..
        } = args.event
        else {
            panic!("expected attempt_ended");
        };
        assert_eq!(outcome, OutcomeArg::Draft);
        assert_eq!(sessions, ["a", "b"]);
    }

    #[test]
    fn caps_parse() {
        assert_eq!(parse_cap("issues=3"), Ok(("issues".to_owned(), 3.0)));
        assert!(parse_cap("issues").is_err());
        assert!(parse_cap("issues=many").is_err());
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
}
