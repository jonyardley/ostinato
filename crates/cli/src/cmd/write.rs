//! `osti write`: owned by lane A (record and write).
//!
//! Builds the line for the event, appends it to the project's record, then
//! posts the issue note for the events that have one (picked, stage, draft,
//! parked and attempt ended), unless `--no-note`. At `attempt_ended` it
//! prices the sessions through `ostinato_price::price_session`, leaving the
//! cost out when pricing returns any error, not only "not built". Prints
//! nothing on success. docs/record-format.md is the format.
//!
//! Everything that can be refused (the flags, the note's text, which issue
//! the note goes to) is settled before the line is written, so a refused
//! write leaves no line behind. The line goes first and the note second:
//! when posting fails the line stays, and the error says so.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ostinato_github::IssueRef;
use ostinato_price::SessionQuery;
use ostinato_record::{Event, KNOWN_FIELDS, Line, Outcome};
use serde_json::{Map, Value};

use super::CmdResult;
use crate::{AttemptArgs, FieldArgs, ItemArgs, NoteArgs, OutcomeArg, WriteArgs, WriteEvent};

/// Runs `osti write`.
pub fn run(args: &WriteArgs) -> CmdResult {
    let project = args
        .project
        .as_deref()
        .ok_or("give --project owner/repo, or set OSTINATO_PROJECT")?;
    let run = args
        .run
        .as_deref()
        .ok_or("give --run with the run's name, or set OSTINATO_RUN")?;
    let at = match &args.at {
        Some(at) if ostinato_record::utc_seconds(at).is_none() => {
            return Err(format!(
                "--at must be a UTC time such as 2026-11-13T14:02:11Z, not {at:?}"
            )
            .into());
        }
        Some(at) => at.clone(),
        None => ostinato_record::now_utc()?,
    };
    let planned = plan(&args.event, project);
    let extra = extra_fields(planned.fields)?;
    let line = Line::new(at, run, planned.event).with_extra(extra);
    // Checked here as well as in append, so a bad line is reported as such
    // before the note's text or issue is looked at.
    line.to_json()?;
    let path = ostinato_record::record_path(&ostinato_record::records_dir()?, project)?;
    let note = match planned.note {
        Some(note) if !args.no_note => Some(note.prepare(project)?),
        _ => None,
    };
    ostinato_record::append(&path, &line)?;
    if let Some((issue, body)) = note {
        ostinato_github::comment(&issue, &body).map_err(|err| {
            format!(
                "the line is written to {}, but the note on {}#{} was not posted: {err}. \
                 Do not write the line again; post the note by hand.",
                path.display(),
                issue.repo,
                issue.number
            )
        })?;
    }
    Ok(ExitCode::SUCCESS)
}

/// The line's event, its extra fields, and the note it posts, if any.
struct Planned<'a> {
    event: Event,
    fields: &'a FieldArgs,
    note: Option<Note<'a>>,
}

/// The issue note an event posts.
struct Note<'a> {
    item: &'a ItemArgs,
    args: &'a NoteArgs,
    /// The note to post when no `--body` or `--body-file` is given.
    usual: String,
}

impl Note<'_> {
    /// Which issue gets the note, and its text.
    fn prepare(self, project: &str) -> Result<(IssueRef, String), String> {
        let issue = issue_for(project, &self.item.item, self.item.url.as_deref())?;
        let body = match (&self.args.body, &self.args.body_file) {
            (Some(body), _) => body.clone(),
            (None, Some(file)) => read_body(file)?,
            (None, None) => self.usual,
        };
        if body.trim().is_empty() {
            return Err("the note is empty: give it some text, or use --no-note".to_owned());
        }
        Ok((issue, body))
    }
}

impl<'a> Planned<'a> {
    /// An event that posts no note.
    fn bare(event: Event, fields: &'a FieldArgs) -> Self {
        Self {
            event,
            fields,
            note: None,
        }
    }

    /// An event that posts a note on its item, `usual` unless the command
    /// line gives one.
    fn noted(
        event: Event,
        fields: &'a FieldArgs,
        item: &'a ItemArgs,
        args: &'a NoteArgs,
        usual: String,
    ) -> Self {
        Self {
            event,
            fields,
            note: Some(Note { item, args, usual }),
        }
    }
}

/// Builds the line's event from the command line. Pricing happens here, at
/// `attempt_ended`.
fn plan<'a>(event: &'a WriteEvent, project: &str) -> Planned<'a> {
    match event {
        WriteEvent::RunStarted { caps, extra } => Planned::bare(
            Event::RunStarted {
                project: project.to_owned(),
                caps: caps.clone(),
            },
            extra,
        ),
        WriteEvent::Picked {
            item,
            attempt,
            note,
            extra,
        } => Planned::noted(
            Event::Picked {
                item: item.item.clone(),
                url: item.url.clone(),
                attempt: *attempt,
            },
            extra,
            item,
            note,
            format!("**Ostinato: picked**\n\nAttempt {attempt}."),
        ),
        WriteEvent::Stage {
            stage,
            item,
            attempt,
            note,
            extra,
        } => Planned::noted(
            Event::Stage {
                item: item.item.clone(),
                url: item.url.clone(),
                stage: stage.clone(),
                attempt: attempt.attempt,
                sessions: attempt.sessions.clone(),
            },
            extra,
            item,
            note,
            format!("**Ostinato: {stage}**"),
        ),
        WriteEvent::Draft {
            item,
            pr,
            attempt,
            note,
            extra,
        } => Planned::noted(
            Event::Draft {
                item: item.item.clone(),
                url: item.url.clone(),
                pr: pr.clone(),
                attempt: attempt.attempt,
                sessions: attempt.sessions.clone(),
            },
            extra,
            item,
            note,
            format!("**Ostinato: draft**\n\nDraft pull request {pr}."),
        ),
        WriteEvent::Parked {
            item,
            attempt,
            note,
            reason,
            question,
            extra,
        } => parked(item, attempt, note, reason, question, extra),
        WriteEvent::AttemptEnded {
            item,
            outcome,
            cost_usd,
            attempt,
            note,
            cwd,
            no_price,
            extra,
        } => {
            let cost_usd = cost(*no_price, *cost_usd, &attempt.sessions, cwd.as_deref());
            attempt_ended(item, outcome_of(*outcome), cost_usd, attempt, note, extra)
        }
        WriteEvent::RunEnded { attempts, extra } => Planned::bare(
            Event::RunEnded {
                attempts: *attempts,
            },
            extra,
        ),
    }
}

/// The plan for `parked`.
fn parked<'a>(
    item: &'a ItemArgs,
    attempt: &AttemptArgs,
    note: &'a NoteArgs,
    reason: &str,
    question: &str,
    fields: &'a FieldArgs,
) -> Planned<'a> {
    Planned::noted(
        Event::Parked {
            item: item.item.clone(),
            url: item.url.clone(),
            reason: reason.to_owned(),
            question: question.to_owned(),
            attempt: attempt.attempt,
            sessions: attempt.sessions.clone(),
        },
        fields,
        item,
        note,
        format!("**Ostinato: parked** ({reason})\n\n{question}"),
    )
}

/// The plan for `attempt_ended`, once the cost is known.
fn attempt_ended<'a>(
    item: &'a ItemArgs,
    outcome: Outcome,
    cost_usd: Option<f64>,
    attempt: &AttemptArgs,
    note: &'a NoteArgs,
    fields: &'a FieldArgs,
) -> Planned<'a> {
    let which = attempt
        .attempt
        .map_or_else(|| "attempt".to_owned(), |n| format!("attempt {n}"));
    Planned::noted(
        Event::AttemptEnded {
            item: item.item.clone(),
            url: item.url.clone(),
            outcome,
            cost_usd,
            attempt: attempt.attempt,
            sessions: attempt.sessions.clone(),
        },
        fields,
        item,
        note,
        format!("**Ostinato: {which} ended, {}**", outcome.as_str()),
    )
}

fn outcome_of(outcome: OutcomeArg) -> Outcome {
    match outcome {
        OutcomeArg::Draft => Outcome::Draft,
        OutcomeArg::Parked => Outcome::Parked,
        OutcomeArg::Stalled => Outcome::Stalled,
        OutcomeArg::Capped => Outcome::Capped,
        OutcomeArg::Failed => Outcome::Failed,
        OutcomeArg::Cancelled => Outcome::Cancelled,
    }
}

/// The `--field` values, each written as a JSON string exactly as given. A
/// name the format uses for any event is refused, and so is a name given
/// twice.
fn extra_fields(fields: &FieldArgs) -> Result<Map<String, Value>, String> {
    let mut extra = Map::new();
    for (name, value) in &fields.fields {
        if KNOWN_FIELDS.contains(&name.as_str()) {
            return Err(format!(
                "--field {name}: {name} is a field the format names, so it cannot be an extra field; use the event's own flag"
            ));
        }
        if extra
            .insert(name.clone(), Value::String(value.clone()))
            .is_some()
        {
            return Err(format!("--field {name} is given twice"));
        }
    }
    Ok(extra)
}

/// The cost an `attempt_ended` line carries: none with `--no-price`, the
/// one given with `--cost-usd`, otherwise the sessions' price.
fn cost(
    no_price: bool,
    given: Option<f64>,
    sessions: &[String],
    cwd: Option<&Path>,
) -> Option<f64> {
    if no_price {
        return None;
    }
    given.or_else(|| price(sessions, cwd))
}

/// The total cost of the sessions at API prices, rounded to four decimal
/// places, or `None` when there are none, any one cannot be priced for any
/// reason, or any one used a model with no price: never a partial sum.
fn price(sessions: &[String], cwd: Option<&Path>) -> Option<f64> {
    if sessions.is_empty() {
        return None;
    }
    let mut total = 0.0;
    for session in sessions {
        let mut query = SessionQuery::new(session.clone());
        if let Some(cwd) = cwd {
            query = query.with_cwd(cwd);
        }
        let cost = ostinato_price::price_session(&query).ok()?;
        if !cost.unknown_models.is_empty() {
            return None;
        }
        total += cost.total_usd;
    }
    let total = (total * 10_000.0).round() / 10_000.0;
    (total.is_finite() && !total.is_sign_negative()).then_some(total)
}

/// The GitHub issue a note goes to: the one `url` links to, when it is a
/// github.com issue or pull request link, otherwise the project's owner,
/// the key's repo and the key's number, so `intrada#2806` in
/// `jonyardley/intrada` is issue 2806 of jonyardley/intrada.
fn issue_for(project: &str, key: &str, url: Option<&str>) -> Result<IssueRef, String> {
    if let Some(issue) = url.and_then(IssueRef::from_url) {
        return Ok(issue);
    }
    let owner = project.split_once('/').map(|(owner, _)| owner);
    let from_key = key.split_once('#').and_then(|(repo, number)| {
        let number = number.parse::<u64>().ok().filter(|n| *n > 0)?;
        Some(IssueRef::new(format!("{}/{repo}", owner?), number))
    });
    from_key.ok_or_else(|| {
        format!(
            "cannot tell which GitHub issue {key:?} is: give a key such as intrada#2806, its link with --url, or --no-note"
        )
    })
}

/// The note's text from a file, or from standard input for `-`.
fn read_body(file: &PathBuf) -> Result<String, String> {
    if file.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|err| format!("could not read the note from standard input: {err}"))?;
        return Ok(text);
    }
    std::fs::read_to_string(file)
        .map_err(|err| format!("could not read the note from {}: {err}", file.display()))
}
