//! One line of a record: the typed events, turning a line into JSON text and
//! back, and the checks both directions share. docs/record-format.md is the
//! format this follows.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::time::utc_seconds;

/// The format version this crate reads and writes.
pub const VERSION: u32 = 1;

/// Every field name the format gives a meaning, on any event. `osti write`
/// refuses an extra field with one of these names, so a name never means
/// two things.
pub const KNOWN_FIELDS: [&str; 18] = [
    "v",
    "at",
    "run",
    "event",
    "project",
    "caps",
    "item",
    "url",
    "attempt",
    "stage",
    "pr",
    "reason",
    "question",
    "outcome",
    "cost_usd",
    "sessions",
    "session_costs",
    "attempts",
];

/// A cost in US dollars rounded to four decimal places, as the record
/// writes `cost_usd` and `session_costs`.
#[must_use]
pub fn round_usd(usd: f64) -> f64 {
    (usd * 10_000.0).round() / 10_000.0
}

/// How an attempt at one item ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// A draft pull request was opened.
    Draft,
    /// The attempt stopped to ask the owner something.
    Parked,
    /// The session went quiet past its silence cap.
    Stalled,
    /// The session hit a time or spend cap.
    Capped,
    /// The attempt failed for another reason.
    Failed,
    /// Someone stopped the attempt.
    Cancelled,
    /// An outcome this version does not know, kept as the record wrote it,
    /// so a newer loop can add one. Readers keep it; `osti write` never
    /// writes one.
    Other(String),
}

impl Outcome {
    /// Every outcome, in the order the format lists them.
    pub const ALL: [Self; 6] = [
        Self::Draft,
        Self::Parked,
        Self::Stalled,
        Self::Capped,
        Self::Failed,
        Self::Cancelled,
    ];

    /// The outcome as the record writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Draft => "draft",
            Self::Parked => "parked",
            Self::Stalled => "stalled",
            Self::Capped => "capped",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Other(text) => text,
        }
    }

    /// The outcome this version knows by the name `text`, if any.
    #[must_use]
    pub fn from_name(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_str() == text)
    }

    /// The outcome a record names `text`: one this version knows, or
    /// [`Outcome::Other`] holding the text as it is.
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        Self::from_name(text).unwrap_or_else(|| Self::Other(text.to_owned()))
    }
}

/// One event in a run. docs/record-format.md says what each field holds.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// A loop started a run on a project.
    RunStarted {
        /// The project, as owner/repo.
        project: String,
        /// The run's caps, by name, such as `issues` or `spend_24h_usd`.
        caps: Vec<(String, f64)>,
    },
    /// The loop picked an item and starts an attempt at it.
    Picked {
        /// A host neutral key such as `intrada#2806`.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// Which attempt at this item, counting from 1.
        attempt: u32,
    },
    /// A session finished a stage of its work on an item.
    Stage {
        /// The item's key.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// The stage's name; free text, such as `brief` or `built`.
        stage: String,
        /// Which attempt, when the writer says.
        attempt: Option<u32>,
        /// The sessions behind this stage.
        sessions: Vec<String>,
    },
    /// A session opened a draft pull request for an item.
    Draft {
        /// The item's key.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// The pull request, as a key such as `intrada#2848`.
        pr: String,
        /// Which attempt, when the writer says.
        attempt: Option<u32>,
        /// The sessions behind it.
        sessions: Vec<String>,
    },
    /// The attempt stopped with a question for the owner.
    Parked {
        /// The item's key.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// A short reason code, such as `permission_prompt`.
        reason: String,
        /// The question for the owner.
        question: String,
        /// Which attempt, when the writer says.
        attempt: Option<u32>,
        /// The sessions behind it.
        sessions: Vec<String>,
    },
    /// An attempt at an item ended.
    AttemptEnded {
        /// The item's key.
        item: String,
        /// The item's link.
        url: Option<String>,
        /// How it ended.
        outcome: Outcome,
        /// What it cost at API prices, when known: the sum of its
        /// sessions' running totals, so a session shared with other
        /// attempts is counted on each.
        cost_usd: Option<f64>,
        /// Which attempt, when the writer says.
        attempt: Option<u32>,
        /// The Claude Code sessions the attempt ran.
        sessions: Vec<String>,
        /// Each priced session's running total in US dollars when the line
        /// was written, by session id; a session that could not be priced
        /// is left out.
        session_costs: BTreeMap<String, f64>,
    },
    /// The run ended.
    RunEnded {
        /// How many attempts the run made, when the loop says.
        attempts: Option<u32>,
    },
}

impl Event {
    /// The event's name as the record writes it, such as `attempt_ended`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::RunStarted { .. } => "run_started",
            Self::Picked { .. } => "picked",
            Self::Stage { .. } => "stage",
            Self::Draft { .. } => "draft",
            Self::Parked { .. } => "parked",
            Self::AttemptEnded { .. } => "attempt_ended",
            Self::RunEnded { .. } => "run_ended",
        }
    }

    /// The item the event is about, for every event but the run's own.
    #[must_use]
    pub fn item(&self) -> Option<&str> {
        match self {
            Self::Picked { item, .. }
            | Self::Stage { item, .. }
            | Self::Draft { item, .. }
            | Self::Parked { item, .. }
            | Self::AttemptEnded { item, .. } => Some(item),
            Self::RunStarted { .. } | Self::RunEnded { .. } => None,
        }
    }
}

/// One line of a record: the fields every line has, its event, and any
/// fields the format does not name, kept as they were.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Line {
    /// The format version.
    pub v: u32,
    /// When it happened, as a UTC timestamp.
    pub at: String,
    /// The run it belongs to.
    pub run: String,
    /// What happened.
    pub event: Event,
    /// Fields the format does not name for this event, kept as they were.
    pub extra: Map<String, Value>,
}

impl Line {
    /// A version 1 line with no extra fields.
    #[must_use]
    pub fn new(at: impl Into<String>, run: impl Into<String>, event: Event) -> Self {
        Self {
            v: VERSION,
            at: at.into(),
            run: run.into(),
            event,
            extra: Map::new(),
        }
    }

    /// The same line with these extra fields.
    #[must_use]
    pub fn with_extra(mut self, extra: Map<String, Value>) -> Self {
        self.extra = extra;
        self
    }

    /// The line as JSON text, without the newline, after checking it
    /// against the format.
    ///
    /// # Errors
    ///
    /// A message saying what does not match the format: an empty field, a
    /// bad key or timestamp, a number that is not finite, or an extra field
    /// with a name the format uses.
    pub fn to_json(&self) -> Result<String, String> {
        validate(self)?;
        let mut out = Writer::default();
        out.field("v", &self.v.to_string())?;
        out.text("at", &self.at)?;
        out.text("run", &self.run)?;
        out.text("event", self.event.name())?;
        match &self.event {
            Event::RunStarted { project, caps } => {
                out.text("project", project)?;
                if !caps.is_empty() {
                    let mut inner = Writer::default();
                    for (name, value) in caps {
                        inner.field(name, &number(*value))?;
                    }
                    out.field("caps", &inner.finish())?;
                }
            }
            Event::Picked { item, url, attempt } => {
                out.text("item", item)?;
                out.optional_text("url", url.as_deref())?;
                out.field("attempt", &attempt.to_string())?;
            }
            Event::Stage {
                item,
                url,
                stage,
                attempt,
                sessions,
            } => {
                out.text("item", item)?;
                out.optional_text("url", url.as_deref())?;
                out.text("stage", stage)?;
                out.attempt_and_sessions(*attempt, sessions)?;
            }
            Event::Draft {
                item,
                url,
                pr,
                attempt,
                sessions,
            } => {
                out.text("item", item)?;
                out.optional_text("url", url.as_deref())?;
                out.text("pr", pr)?;
                out.attempt_and_sessions(*attempt, sessions)?;
            }
            Event::Parked {
                item,
                url,
                reason,
                question,
                attempt,
                sessions,
            } => {
                out.text("item", item)?;
                out.optional_text("url", url.as_deref())?;
                out.text("reason", reason)?;
                out.text("question", question)?;
                out.attempt_and_sessions(*attempt, sessions)?;
            }
            Event::AttemptEnded {
                item,
                url,
                outcome,
                cost_usd,
                attempt,
                sessions,
                session_costs,
            } => {
                out.text("item", item)?;
                out.optional_text("url", url.as_deref())?;
                out.text("outcome", outcome.as_str())?;
                if let Some(cost) = cost_usd {
                    out.field("cost_usd", &number(*cost))?;
                }
                out.attempt_and_sessions(*attempt, sessions)?;
                if !session_costs.is_empty() {
                    let mut inner = Writer::default();
                    for (session, cost) in session_costs {
                        inner.field(session, &number(*cost))?;
                    }
                    out.field("session_costs", &inner.finish())?;
                }
            }
            Event::RunEnded { attempts } => {
                if let Some(attempts) = attempts {
                    out.field("attempts", &attempts.to_string())?;
                }
            }
        }
        for (name, value) in &self.extra {
            let json = serde_json::to_string(value).map_err(|err| err.to_string())?;
            out.field(name, &json)?;
        }
        Ok(out.finish())
    }
}

/// What reading one line gave.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Parsed {
    /// A line of an event this version knows.
    Line(Line),
    /// A line readers skip, with why: an event this version does not know,
    /// or a newer version of the format.
    Skipped(String),
}

/// Why a line could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LineError {
    /// The line stops in the middle of a JSON value: a write that did not
    /// finish. Readers skip it.
    Torn,
    /// The line does not match the format; the text says how.
    Invalid(String),
}

/// Reads one line of a record, without its newline.
///
/// # Errors
///
/// [`LineError::Torn`] when the line stops in the middle of a JSON value,
/// and [`LineError::Invalid`] when it does not match the format.
pub fn parse_line(text: &str) -> Result<Parsed, LineError> {
    let value: Value = serde_json::from_str(text).map_err(|err| {
        if err.is_eof() {
            LineError::Torn
        } else {
            LineError::Invalid(format!("not JSON: {err}"))
        }
    })?;
    let Value::Object(mut fields) = value else {
        return Err(LineError::Invalid("not a JSON object".to_owned()));
    };
    from_fields(&mut fields).map_err(LineError::Invalid)
}

/// The line held in `fields`, which loses every field it uses.
fn from_fields(fields: &mut Map<String, Value>) -> Result<Parsed, String> {
    let v = match fields.remove("v") {
        Some(Value::Number(n)) => n.as_u64(),
        None => return Err("missing v".to_owned()),
        Some(_) => None,
    }
    .ok_or("v must be a whole number")?;
    if v > u64::from(VERSION) {
        return Ok(Parsed::Skipped(format!(
            "version {v}, newer than this reader"
        )));
    }
    if v < u64::from(VERSION) {
        return Err(format!("v must be {VERSION}, not {v}"));
    }
    let at = take_text(fields, "at")?;
    let run = take_text(fields, "run")?;
    let name = take_text(fields, "event")?;
    let event = match name.as_str() {
        "run_started" => Event::RunStarted {
            project: take_text(fields, "project")?,
            caps: take_amounts(fields, "caps", "the cap")?,
        },
        "picked" => Event::Picked {
            item: take_text(fields, "item")?,
            url: take_optional_text(fields, "url")?,
            attempt: take_attempt(fields)?.ok_or("missing attempt")?,
        },
        "stage" => Event::Stage {
            item: take_text(fields, "item")?,
            url: take_optional_text(fields, "url")?,
            stage: take_text(fields, "stage")?,
            attempt: take_attempt(fields)?,
            sessions: take_sessions(fields)?,
        },
        "draft" => Event::Draft {
            item: take_text(fields, "item")?,
            url: take_optional_text(fields, "url")?,
            pr: take_text(fields, "pr")?,
            attempt: take_attempt(fields)?,
            sessions: take_sessions(fields)?,
        },
        "parked" => Event::Parked {
            item: take_text(fields, "item")?,
            url: take_optional_text(fields, "url")?,
            reason: take_text(fields, "reason")?,
            question: take_text(fields, "question")?,
            attempt: take_attempt(fields)?,
            sessions: take_sessions(fields)?,
        },
        "attempt_ended" => {
            let item = take_text(fields, "item")?;
            let url = take_optional_text(fields, "url")?;
            let outcome = Outcome::from_text(&take_text(fields, "outcome")?);
            let cost_usd = match fields.remove("cost_usd") {
                None => None,
                Some(value) => Some(value.as_f64().ok_or("cost_usd must be a number")?),
            };
            Event::AttemptEnded {
                item,
                url,
                outcome,
                cost_usd,
                attempt: take_attempt(fields)?,
                sessions: take_sessions(fields)?,
                session_costs: take_amounts(fields, "session_costs", "the session")?
                    .into_iter()
                    .collect(),
            }
        }
        "run_ended" => Event::RunEnded {
            attempts: match fields.remove("attempts") {
                None => None,
                Some(value) => Some(whole(&value).ok_or("attempts must be a whole number")?),
            },
        },
        other => return Ok(Parsed::Skipped(format!("unknown event {other:?}"))),
    };
    let line = Line {
        v: VERSION,
        at,
        run,
        event,
        extra: std::mem::take(fields),
    };
    validate_known(&line)?;
    Ok(Parsed::Line(line))
}

fn take_text(fields: &mut Map<String, Value>, name: &str) -> Result<String, String> {
    take_optional_text(fields, name)?.ok_or_else(|| format!("missing {name}"))
}

fn take_optional_text(
    fields: &mut Map<String, Value>,
    name: &str,
) -> Result<Option<String>, String> {
    match fields.remove(name) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("{name} must be text")),
    }
}

fn take_attempt(fields: &mut Map<String, Value>) -> Result<Option<u32>, String> {
    match fields.remove("attempt") {
        None => Ok(None),
        Some(value) => whole(&value)
            .map(Some)
            .ok_or_else(|| "attempt must be a whole number from 1".to_owned()),
    }
}

fn take_sessions(fields: &mut Map<String, Value>) -> Result<Vec<String>, String> {
    match fields.remove("sessions") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::String(text) => Ok(text),
                _ => Err("sessions must be a list of text".to_owned()),
            })
            .collect(),
        Some(_) => Err("sessions must be a list of text".to_owned()),
    }
}

/// An object of numbers by name, such as `caps`, with `what` naming one
/// entry in a message ("the cap").
fn take_amounts(
    fields: &mut Map<String, Value>,
    field: &str,
    what: &str,
) -> Result<Vec<(String, f64)>, String> {
    match fields.remove(field) {
        None => Ok(Vec::new()),
        Some(Value::Object(amounts)) => amounts
            .into_iter()
            .map(|(name, value)| {
                value
                    .as_f64()
                    .map(|amount| (name.clone(), amount))
                    .ok_or_else(|| format!("{what} {name:?} must be a number"))
            })
            .collect(),
        Some(_) => Err(format!("{field} must be an object")),
    }
}

/// `value` as a `u32`, when it is a whole number that fits.
fn whole(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|n| u32::try_from(n).ok())
}

/// Checks a line built in code against the format, before it is written.
fn validate(line: &Line) -> Result<(), String> {
    if line.v != VERSION {
        return Err(format!("v must be {VERSION}, not {}", line.v));
    }
    validate_known(line)?;
    consistent(line)?;
    if let Event::AttemptEnded {
        outcome: Outcome::Other(outcome),
        ..
    } = &line.event
    {
        return Err(format!(
            "outcome must be one of draft, parked, stalled, capped, failed or cancelled, not {outcome:?}"
        ));
    }
    for name in line.extra.keys() {
        if !is_field_name(name) {
            return Err(format!(
                "the field name {name:?} must be letters, digits and underscores, not starting with a digit"
            ));
        }
        if KNOWN_FIELDS.contains(&name.as_str()) {
            return Err(format!(
                "{name} is a field the format names, so it cannot be an extra field"
            ));
        }
    }
    Ok(())
}

/// Checks the fields of a known event's line. Extra fields are not checked
/// here: a reader keeps whatever it finds.
fn validate_known(line: &Line) -> Result<(), String> {
    if utc_seconds(&line.at).is_none() {
        return Err(format!(
            "at must be a UTC time such as 2026-11-13T14:02:11Z, not {:?}",
            line.at
        ));
    }
    not_blank("run", &line.run)?;
    match &line.event {
        Event::RunStarted { project, caps } => {
            check_project(project)?;
            for (name, value) in caps {
                if !is_field_name(name) {
                    return Err(format!(
                        "the cap name {name:?} must be letters, digits and underscores"
                    ));
                }
                amount(&format!("the cap {name:?}"), *value)?;
            }
        }
        Event::Picked { item, url, attempt } => {
            check_key("item", item)?;
            check_url(url.as_deref())?;
            check_attempt(Some(*attempt))?;
        }
        Event::Stage {
            item,
            url,
            stage,
            attempt,
            sessions,
        } => {
            check_key("item", item)?;
            check_url(url.as_deref())?;
            not_blank("stage", stage)?;
            check_attempt(*attempt)?;
            check_sessions(sessions)?;
        }
        Event::Draft {
            item,
            url,
            pr,
            attempt,
            sessions,
        } => {
            check_key("item", item)?;
            check_url(url.as_deref())?;
            check_key("pr", pr)?;
            check_attempt(*attempt)?;
            check_sessions(sessions)?;
        }
        Event::Parked {
            item,
            url,
            reason,
            question,
            attempt,
            sessions,
        } => {
            check_key("item", item)?;
            check_url(url.as_deref())?;
            check_reason(reason)?;
            not_blank("question", question)?;
            check_attempt(*attempt)?;
            check_sessions(sessions)?;
        }
        Event::AttemptEnded {
            item,
            url,
            outcome,
            cost_usd,
            attempt,
            sessions,
            session_costs,
        } => {
            check_key("item", item)?;
            check_url(url.as_deref())?;
            not_blank("outcome", outcome.as_str())?;
            if let Some(cost) = cost_usd {
                amount("cost_usd", *cost)?;
            }
            check_attempt(*attempt)?;
            check_sessions(sessions)?;
            for (session, cost) in session_costs {
                amount(&format!("the session {session:?}'s cost"), *cost)?;
            }
        }
        Event::RunEnded { .. } => {}
    }
    Ok(())
}

/// True for a field name: letters, digits and underscores, not starting
/// with a digit.
#[must_use]
pub fn is_field_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// True for a name part of a project or key: letters, digits, dots, dashes
/// and underscores, and not `.` or `..`.
pub(crate) fn is_name_part(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Checks a project, `owner/repo`.
pub(crate) fn check_project(project: &str) -> Result<(), String> {
    match project.split_once('/') {
        Some((owner, repo)) if is_name_part(owner) && is_name_part(repo) => Ok(()),
        _ => Err(format!(
            "the project must be owner/repo, each letters, digits, dots, dashes and underscores, not {project:?}"
        )),
    }
}

/// Checks an item or pull request key such as `intrada#2806`.
fn check_key(field: &str, key: &str) -> Result<(), String> {
    match key.split_once('#') {
        Some((name, id)) if is_name_part(name) && is_name_part(id) => Ok(()),
        _ => Err(format!(
            "{field} must be a key such as intrada#2806, not {key:?}"
        )),
    }
}

fn check_url(url: Option<&str>) -> Result<(), String> {
    match url {
        Some(url)
            if !(url.starts_with("https://") || url.starts_with("http://"))
                || url.chars().any(char::is_whitespace) =>
        {
            Err(format!("url must be an http or https link, not {url:?}"))
        }
        _ => Ok(()),
    }
}

fn check_attempt(attempt: Option<u32>) -> Result<(), String> {
    if attempt == Some(0) {
        return Err("attempt counts from 1".to_owned());
    }
    Ok(())
}

fn check_sessions(sessions: &[String]) -> Result<(), String> {
    for session in sessions {
        if session.trim().is_empty() || session.chars().any(char::is_whitespace) {
            return Err(format!(
                "a session id must be text with no spaces, not {session:?}"
            ));
        }
    }
    Ok(())
}

/// Checks that a line is consistent with itself: it names each session
/// once and gives each cap once, and an `attempt_ended` line's
/// `session_costs` names only its sessions and, alongside `cost_usd`,
/// prices every one of them and adds up to it. A writer is held to this,
/// and `osti check` reports a line that breaks it, but a reader keeps the
/// line: none of this stops the line being read.
pub(crate) fn consistent(line: &Line) -> Result<(), String> {
    named_once(line)?;
    if let Event::AttemptEnded {
        cost_usd,
        sessions,
        session_costs,
        ..
    } = &line.event
    {
        if let Some(stray) = session_costs
            .keys()
            .find(|session| !sessions.contains(session))
        {
            return Err(format!(
                "session_costs names the session {stray:?}, which the line's sessions do not"
            ));
        }
        if let Some(cost) = cost_usd
            && !session_costs.is_empty()
        {
            if session_costs.len() != sessions.len() {
                return Err(
                    "session_costs must price every session when cost_usd is given".to_owned(),
                );
            }
            let sum = round_usd(session_costs.values().sum());
            if (sum - cost).abs() > 1e-9 {
                return Err(format!(
                    "cost_usd is {cost}, but session_costs adds up to {sum}"
                ));
            }
        }
    }
    Ok(())
}

/// Checks that a line names each session once and gives each cap once.
fn named_once(line: &Line) -> Result<(), String> {
    match &line.event {
        Event::RunStarted { caps, .. } => {
            let mut seen = BTreeSet::new();
            for (name, _) in caps {
                if !seen.insert(name.as_str()) {
                    return Err(format!("the cap {name:?} is given twice"));
                }
            }
        }
        Event::Stage { sessions, .. }
        | Event::Draft { sessions, .. }
        | Event::Parked { sessions, .. }
        | Event::AttemptEnded { sessions, .. } => {
            let mut seen = BTreeSet::new();
            for session in sessions {
                if !seen.insert(session.as_str()) {
                    return Err(format!("the session {session:?} is named twice"));
                }
            }
        }
        Event::Picked { .. } | Event::RunEnded { .. } => {}
    }
    Ok(())
}

fn check_reason(reason: &str) -> Result<(), String> {
    let well_formed = !reason.is_empty()
        && reason
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'));
    if well_formed {
        Ok(())
    } else {
        Err(format!(
            "reason must be a code of lower case letters, digits, underscores and dashes, such as permission_prompt, not {reason:?}"
        ))
    }
}

fn not_blank(field: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(())
}

fn amount(field: &str, value: f64) -> Result<(), String> {
    if !value.is_finite() || value.is_sign_negative() {
        return Err(format!("{field} must be a finite number, zero or more"));
    }
    Ok(())
}

/// A finite number as JSON: whole numbers without a decimal point, so a cap
/// of 3 is written `3`, not `3.0`. Rust writes floats without an exponent,
/// which is always valid JSON.
fn number(value: f64) -> String {
    format!("{value}")
}

/// Builds a JSON object's text field by field, keeping the order given.
#[derive(Default)]
struct Writer {
    out: String,
}

impl Writer {
    /// Adds a field whose value is already JSON text.
    fn field(&mut self, name: &str, json: &str) -> Result<(), String> {
        let key = serde_json::to_string(name).map_err(|err| err.to_string())?;
        self.out.push(if self.out.is_empty() { '{' } else { ',' });
        self.out.push_str(&key);
        self.out.push(':');
        self.out.push_str(json);
        Ok(())
    }

    fn text(&mut self, name: &str, text: &str) -> Result<(), String> {
        let json = serde_json::to_string(text).map_err(|err| err.to_string())?;
        self.field(name, &json)
    }

    fn optional_text(&mut self, name: &str, text: Option<&str>) -> Result<(), String> {
        match text {
            Some(text) => self.text(name, text),
            None => Ok(()),
        }
    }

    fn attempt_and_sessions(
        &mut self,
        attempt: Option<u32>,
        sessions: &[String],
    ) -> Result<(), String> {
        if let Some(attempt) = attempt {
            self.field("attempt", &attempt.to_string())?;
        }
        if !sessions.is_empty() {
            let json = serde_json::to_string(sessions).map_err(|err| err.to_string())?;
            self.field("sessions", &json)?;
        }
        Ok(())
    }

    fn finish(self) -> String {
        if self.out.is_empty() {
            "{}".to_owned()
        } else {
            self.out + "}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Line {
        match parse_line(text).unwrap() {
            Parsed::Line(line) => line,
            other => panic!("expected a line, got {other:?}"),
        }
    }

    fn every_event() -> Vec<Event> {
        vec![
            Event::RunStarted {
                project: "jonyardley/intrada".to_owned(),
                caps: vec![
                    ("issues".to_owned(), 3.0),
                    ("spend_24h_usd".to_owned(), 150.5),
                ],
            },
            Event::Picked {
                item: "intrada#2806".to_owned(),
                url: Some("https://github.com/jonyardley/intrada/issues/2806".to_owned()),
                attempt: 1,
            },
            Event::Stage {
                item: "intrada#2806".to_owned(),
                url: None,
                stage: "built".to_owned(),
                attempt: Some(1),
                sessions: vec!["s-1".to_owned()],
            },
            Event::Draft {
                item: "intrada#2806".to_owned(),
                url: None,
                pr: "intrada#2848".to_owned(),
                attempt: None,
                sessions: Vec::new(),
            },
            Event::Parked {
                item: "intrada#2806".to_owned(),
                url: None,
                reason: "permission_prompt".to_owned(),
                question: "May it run \"gh api\"?\nIt asked twice.".to_owned(),
                attempt: Some(2),
                sessions: vec!["s-1".to_owned(), "s-2".to_owned()],
            },
            Event::AttemptEnded {
                item: "intrada#2806".to_owned(),
                url: None,
                outcome: Outcome::Draft,
                cost_usd: Some(38.2),
                attempt: Some(1),
                sessions: vec!["s-1".to_owned(), "s-2".to_owned()],
                session_costs: BTreeMap::from([
                    ("s-1".to_owned(), 30.15),
                    ("s-2".to_owned(), 8.05),
                ]),
            },
            Event::RunEnded { attempts: Some(1) },
            Event::RunEnded { attempts: None },
        ]
    }

    #[test]
    fn every_event_round_trips() {
        for event in every_event() {
            let mut extra = Map::new();
            extra.insert("seat".to_owned(), Value::String("dev".to_owned()));
            let line = Line::new("2026-11-13T14:02:11Z", "r-1402", event).with_extra(extra);
            let text = line.to_json().unwrap();
            assert!(!text.contains('\n'), "{text}");
            assert_eq!(parse(&text), line, "{text}");
        }
    }

    #[test]
    fn lines_are_written_in_the_documented_order() {
        let line = Line::new(
            "2026-11-13T14:02:11Z",
            "r-1402",
            Event::RunStarted {
                project: "jonyardley/intrada".to_owned(),
                caps: vec![
                    ("issues".to_owned(), 3.0),
                    ("spend_24h_usd".to_owned(), 150.0),
                ],
            },
        );
        assert_eq!(
            line.to_json().unwrap(),
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r-1402","event":"run_started","project":"jonyardley/intrada","caps":{"issues":3,"spend_24h_usd":150}}"#
        );
        let ended = Line::new(
            "2026-11-13T15:05:02Z",
            "r-1402",
            Event::AttemptEnded {
                item: "intrada#2806".to_owned(),
                url: None,
                outcome: Outcome::Draft,
                cost_usd: Some(38.2),
                attempt: None,
                sessions: Vec::new(),
                session_costs: BTreeMap::new(),
            },
        );
        assert_eq!(
            ended.to_json().unwrap(),
            r#"{"v":1,"at":"2026-11-13T15:05:02Z","run":"r-1402","event":"attempt_ended","item":"intrada#2806","outcome":"draft","cost_usd":38.2}"#
        );
    }

    #[test]
    fn unknown_fields_are_kept() {
        let line = parse(
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":"qa","seat":"qa","usage":{"pct":61}}"#,
        );
        assert_eq!(
            line.extra.get("seat"),
            Some(&Value::String("qa".to_owned()))
        );
        assert!(line.extra.get("usage").is_some_and(Value::is_object));
        let again = parse(&line.to_json().unwrap());
        assert_eq!(again, line);
    }

    #[test]
    fn a_name_from_another_event_is_kept_when_read() {
        let line = parse(
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_ended","reason":"usage_cap"}"#,
        );
        assert!(line.extra.contains_key("reason"));
    }

    #[test]
    fn unknown_events_and_newer_versions_are_skipped() {
        for text in [
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"board_synced"}"#,
            r#"{"v":2,"whatever":true}"#,
        ] {
            assert!(matches!(parse_line(text), Ok(Parsed::Skipped(_))), "{text}");
        }
    }

    #[test]
    fn a_line_cut_short_is_torn() {
        let rich = r#"{"v":1,"at":"2026-11-13T14:02:11.250Z","run":"r","event":"parked","item":"a#1","reason":"x","question":"Is \"this\" café\nor café?","cost":38.25,"big":1200,"ok":true,"no":false,"none":null,"usage":{"pct":61,"list":[1,2.5,"x"]},"sessions":["s-1","s-2"]}"#;
        for whole in [
            r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_ended"}"#,
            rich,
        ] {
            assert!(parse_line(whole).is_ok(), "{whole}");
            for cut in 1..whole.len() {
                let Some(torn) = whole.get(..cut) else {
                    continue;
                };
                assert_eq!(parse_line(torn), Err(LineError::Torn), "{torn}");
            }
        }
    }

    #[test]
    fn lines_that_break_the_format_say_why() {
        for (text, says) in [
            ("not json", "not JSON"),
            ("[1]", "not a JSON object"),
            (r#"{"at":"2026-11-13T14:02:11Z"}"#, "missing v"),
            (r#"{"v":"1"}"#, "whole number"),
            (r#"{"v":0}"#, "v must be 1"),
            (r#"{"v":1,"run":"r","event":"run_ended"}"#, "missing at"),
            (
                r#"{"v":1,"at":"yesterday","run":"r","event":"run_ended"}"#,
                "UTC",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":" ","event":"run_ended"}"#,
                "run must not be empty",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","item":"a#1"}"#,
                "missing attempt",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","item":"a#1","attempt":0}"#,
                "counts from 1",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","item":"a#1","attempt":1.5}"#,
                "whole number",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","item":"2806","attempt":1}"#,
                "key",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"picked","item":"a#1","url":"ftp://x","attempt":1}"#,
                "url",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":""}"#,
                "stage must not be empty",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":"qa","sessions":"s"}"#,
                "list of text",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":"qa","sessions":[1]}"#,
                "list of text",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"parked","item":"a#1","reason":"Permission prompt","question":"q"}"#,
                "reason must be a code",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"attempt_ended","item":"a#1","outcome":" "}"#,
                "outcome must not be empty",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_started","project":"a/b","caps":{"bad name":3}}"#,
                "the cap name \"bad name\"",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"attempt_ended","item":"a#1","outcome":"draft","cost_usd":-1}"#,
                "zero or more",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_started","project":"../x"}"#,
                "owner/repo",
            ),
            (
                r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"run_started","project":"a/b","caps":{"issues":"3"}}"#,
                "must be a number",
            ),
        ] {
            match parse_line(text) {
                Err(LineError::Invalid(message)) => {
                    assert!(message.contains(says), "{text}: {message}");
                }
                other => panic!("{text}: expected invalid, got {other:?}"),
            }
        }
    }

    #[test]
    fn writing_refuses_what_reading_would() {
        let bad_extra = |name: &str| {
            let mut extra = Map::new();
            extra.insert(name.to_owned(), Value::String("x".to_owned()));
            Line::new(
                "2026-11-13T14:02:11Z",
                "r",
                Event::RunEnded { attempts: None },
            )
            .with_extra(extra)
            .to_json()
        };
        for name in KNOWN_FIELDS {
            assert!(bad_extra(name).is_err(), "{name}");
        }
        assert!(bad_extra("1x").is_err());
        assert!(bad_extra("a-b").is_err());
        assert!(bad_extra("seat").is_ok());
        let infinite = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::AttemptEnded {
                item: "a#1".to_owned(),
                url: None,
                outcome: Outcome::Failed,
                cost_usd: Some(f64::INFINITY),
                attempt: None,
                sessions: Vec::new(),
                session_costs: BTreeMap::new(),
            },
        );
        assert!(infinite.to_json().is_err());
        let blank_session = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::Stage {
                item: "a#1".to_owned(),
                url: None,
                stage: "qa".to_owned(),
                attempt: None,
                sessions: vec![String::new()],
            },
        );
        assert!(blank_session.to_json().is_err());
        let twice = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::Draft {
                item: "a#1".to_owned(),
                url: None,
                pr: "a#2".to_owned(),
                attempt: None,
                sessions: vec!["s-1".to_owned(), "s-2".to_owned(), "s-1".to_owned()],
            },
        );
        assert!(
            twice
                .to_json()
                .is_err_and(|err| err.contains("named twice"))
        );
        let cap_twice = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::RunStarted {
                project: "o/r".to_owned(),
                caps: vec![("issues".to_owned(), 3.0), ("issues".to_owned(), 5.0)],
            },
        );
        assert!(
            cap_twice
                .to_json()
                .is_err_and(|err| err.contains("given twice"))
        );
    }

    #[test]
    fn an_unknown_outcome_is_kept_as_text_but_never_written() {
        let text = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"attempt_ended","item":"a#1","outcome":"merged"}"#;
        let line = parse(text);
        let Event::AttemptEnded { outcome, .. } = &line.event else {
            panic!("expected attempt_ended, got {line:?}");
        };
        assert_eq!(outcome, &Outcome::Other("merged".to_owned()));
        assert_eq!(outcome.as_str(), "merged");
        assert!(
            line.to_json()
                .is_err_and(|err| err.contains("outcome must be one of"))
        );
    }

    #[test]
    fn a_name_given_twice_is_read_but_never_written() {
        let text = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"stage","item":"a#1","stage":"qa","sessions":["s-1","s-1"]}"#;
        let line = parse(text);
        assert!(named_once(&line).is_err_and(|err| err == r#"the session "s-1" is named twice"#));
        assert!(line.to_json().is_err_and(|err| err.contains("named twice")));
    }

    #[test]
    fn session_costs_are_written_after_the_sessions() {
        let line = Line::new(
            "2026-11-13T15:05:02Z",
            "r",
            Event::AttemptEnded {
                item: "a#1".to_owned(),
                url: None,
                outcome: Outcome::Draft,
                cost_usd: Some(3.5),
                attempt: Some(1),
                sessions: vec!["s-2".to_owned(), "s-1".to_owned()],
                session_costs: BTreeMap::from([("s-2".to_owned(), 3.0), ("s-1".to_owned(), 0.5)]),
            },
        );
        assert_eq!(
            line.to_json().unwrap(),
            r#"{"v":1,"at":"2026-11-13T15:05:02Z","run":"r","event":"attempt_ended","item":"a#1","outcome":"draft","cost_usd":3.5,"attempt":1,"sessions":["s-2","s-1"],"session_costs":{"s-1":0.5,"s-2":3}}"#
        );
    }

    #[test]
    fn session_costs_must_match_the_line_when_written_and_are_kept_when_read() {
        let base = r#"{"v":1,"at":"2026-11-13T14:02:11Z","run":"r","event":"attempt_ended","item":"a#1","outcome":"draft","#;
        for (rest, says) in [
            (
                r#""sessions":["s-1"],"session_costs":{"s-1":1,"s-9":2}}"#,
                r#"names the session "s-9""#,
            ),
            (
                r#""cost_usd":3,"sessions":["s-1","s-2"],"session_costs":{"s-1":1}}"#,
                "must price every session",
            ),
            (
                r#""cost_usd":3,"sessions":["s-1","s-2"],"session_costs":{"s-1":1,"s-2":1.5}}"#,
                "adds up to 2.5",
            ),
        ] {
            let line = parse(&format!("{base}{rest}"));
            assert!(
                consistent(&line).is_err_and(|err| err.contains(says)),
                "{rest}"
            );
            assert!(
                line.to_json().is_err_and(|err| err.contains(says)),
                "{rest}"
            );
        }
        // Without cost_usd, a session that could not be priced is left out.
        let partial = parse(&format!(
            r#"{base}"sessions":["s-1","s-2"],"session_costs":{{"s-2":1.25}}}}"#
        ));
        assert_eq!(consistent(&partial), Ok(()));
        for (rest, says) in [
            (r#""session_costs":[1]}"#, "session_costs must be an object"),
            (
                r#""session_costs":{"s":"1"}}"#,
                r#"the session "s" must be a number"#,
            ),
            (
                r#""sessions":["s"],"session_costs":{"s":-1}}"#,
                "zero or more",
            ),
        ] {
            match parse_line(&format!("{base}{rest}")) {
                Err(LineError::Invalid(message)) => {
                    assert!(message.contains(says), "{rest}: {message}");
                }
                other => panic!("{rest}: expected invalid, got {other:?}"),
            }
        }
    }

    #[test]
    fn costs_round_to_four_places() {
        assert_eq!(round_usd(1.234_56), 1.2346);
        assert_eq!(round_usd(0.1 + 0.2), 0.3);
    }

    #[test]
    fn names_in_messages_are_quoted_and_escaped() {
        let odd = "x\u{1b}[31m\ny".to_owned();
        let caps = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::RunStarted {
                project: "o/r".to_owned(),
                caps: vec![(odd.clone(), 1.0), (odd.clone(), 2.0)],
            },
        );
        // The name is checked before the repeat, and shown escaped.
        let err = caps.to_json().unwrap_err();
        assert!(err.starts_with(r#"the cap name "x\u{1b}[31m\ny""#), "{err}");
        let sessions = Line::new(
            "2026-11-13T14:02:11Z",
            "r",
            Event::Draft {
                item: "a#1".to_owned(),
                url: None,
                pr: "a#2".to_owned(),
                attempt: None,
                sessions: vec!["s\u{1b}".to_owned(), "s\u{1b}".to_owned()],
            },
        );
        assert_eq!(
            sessions.to_json(),
            Err(r#"the session "s\u{1b}" is named twice"#.to_owned())
        );
    }

    #[test]
    fn outcomes_have_one_name_each() {
        for outcome in Outcome::ALL {
            assert_eq!(Outcome::from_name(outcome.as_str()), Some(outcome));
        }
        assert_eq!(Outcome::from_name("Draft"), None);
        assert_eq!(Outcome::from_text("draft"), Outcome::Draft);
        assert_eq!(
            Outcome::from_text("Draft"),
            Outcome::Other("Draft".to_owned())
        );
    }

    #[test]
    fn known_fields_cover_every_event() {
        for event in every_event() {
            let text = Line::new("2026-11-13T14:02:11Z", "r", event)
                .to_json()
                .unwrap();
            let Value::Object(fields) = serde_json::from_str::<Value>(&text).unwrap() else {
                panic!("not an object");
            };
            for name in fields.keys() {
                assert!(KNOWN_FIELDS.contains(&name.as_str()), "{name}");
            }
        }
        for name in ["v", "at", "run", "event"] {
            assert!(KNOWN_FIELDS.contains(&name));
        }
    }
}
