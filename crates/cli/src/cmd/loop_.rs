//! `osti loop` and `osti loop stop`: owned by lanes 3a and 3b, in Rust.
//! docs/loop.md is the design. `osti loop --issue N` prepares one issue's
//! guarded builder session with `ostinato_loop::start`, refusing at the
//! first step that fails, then runs the session until it finishes or
//! parks. Bare `osti loop` and `osti loop stop` are not built yet.

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ostinato_github::{IssueRef, add_label_with, comment_with};
use ostinato_loop::finish::{POLL_ERRORS_TOLERATED, agent_gh};
use ostinato_loop::interrupt::Interrupt;
use ostinato_loop::limits::{Limits, SPEND_WINDOW_HOURS};
use ostinato_loop::lines::{
    AttemptRef, Stamp, Stop, attempt_ended, park_lines, picked, run_ended, run_started,
};
use ostinato_loop::park::ParkCode;
use ostinato_loop::price::price_sessions;
use ostinato_loop::session::{self, ClaudeDirs, Listing, SessionError, SessionId};
use ostinato_loop::spend::spend_gate;
use ostinato_loop::start::{
    AgentEnv, BriefInput, HANDOVER_FILE, SandboxValue, SessionCommand, Worktree, WorktreeError,
    agent_env, builder_brief, builder_command, clear_handover, read_handover, sandbox_value,
};
use ostinato_loop::trust::{self, Act, IssueFacts, Labelled};
use ostinato_loop::watch::{HandOver, SessionState, SessionTimes, Verdict, decide};
use ostinato_project::CheckOptions;
use ostinato_record::{
    Event, Line, Outcome, RecordError, append, read_spend, record_path, records_dir,
};
use serde_json::Value;

use super::CmdResult;
use crate::{LoopAction, LoopArgs};

/// Programs run in place of gh, osti, claude and security; debug builds only.
const GH_VAR: &str = "OSTINATO_LOOP_GH";
const OSTI_VAR: &str = "OSTINATO_LOOP_OSTI";
const CLAUDE_TEST_VAR: &str = "OSTINATO_LOOP_CLAUDE";
const SECURITY_VAR: &str = "OSTINATO_LOOP_SECURITY";

const POLL_VAR: &str = "OSTINATO_LOOP_POLL_SECS";
const STARTED_AGO_VAR: &str = "OSTINATO_LOOP_STARTED_AGO";

const CLAUDE_VAR: &str = "OSTINATO_CLAUDE";

/// The variables that aim git at another repository or index. The project
/// file's reads in crates/project do not clear them, so `osti loop`
/// refuses to start while one is set.
const REPO_VARS: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
];

// One answer, so the text checked is the text briefed.
const ISSUE_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { body state createdAt lastEditedAt author { login } userContentEdits(last: 100) { totalCount nodes { editedAt editor { login } } } labels(first: 100) { nodes { name } } timelineItems(itemTypes: [LABELED_EVENT], last: 100) { nodes { ... on LabeledEvent { createdAt actor { login } label { name } } } } } } }";

#[derive(Debug)]
pub struct DraftNotBuilt;

impl fmt::Display for DraftNotBuilt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("opening the draft is not built yet (#64, part 2b3)")
    }
}

impl Error for DraftNotBuilt {}

/// Runs `osti loop`.
pub fn run(args: &LoopArgs) -> CmdResult {
    match (&args.action, args.issue) {
        (Some(LoopAction::Stop), _) => Err("osti loop stop is not built yet".into()),
        (None, Some(issue)) => start(issue),
        (None, None) => Err("osti loop is not built yet".into()),
    }
}

/// Prepares issue `issue`'s session, in the order docs/loop.md gives.
fn start(issue: u64) -> CmdResult {
    if let Some(name) = REPO_VARS
        .iter()
        .find(|name| std::env::var_os(name).is_some())
    {
        return Err(
            format!("{name} is set, which would aim git at another repository; unset it").into(),
        );
    }
    let gh = program(GH_VAR, || Ok("gh".into()))?;
    let osti = program(OSTI_VAR, || Ok(std::env::current_exe()?.into_os_string()))?;
    let security = PathBuf::from(program(SECURITY_VAR, || Ok("/usr/bin/security".into()))?);
    let claude = claude_program()?;

    let top = checked(
        git_in(Path::new("."), &["rev-parse", "--show-toplevel"]),
        "git rev-parse",
    )?;
    let checkout = PathBuf::from(top);
    main_checkout(&checkout)?;
    checked(
        git_in(&checkout, &["fetch", "--quiet", "origin"]),
        "git fetch origin",
    )?;
    let project = ostinato_project::load(&CheckOptions::default())?;
    let settings = &project.settings;
    origin_is(&checkout, &settings.project)?;

    accounts(settings)?;
    let users = format!("users/{}", settings.agent);
    let id = answer(&gh, &["api", &users, "--jq", ".id"], "the agent's id")?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("GitHub gave {id:?} as the id of {}", settings.agent).into());
    }
    let email = format!("{id}+{}@users.noreply.github.com", settings.agent);
    let env = agent_env(settings, &email);

    let repo = [
        "repo",
        "view",
        &settings.project,
        "--json",
        "defaultBranchRef",
        "--jq",
        ".defaultBranchRef.name",
    ];
    let branch = answer(&gh, &repo, "the default branch")?;
    if branch != "main" {
        return Err(format!(
            "{}'s default branch is {branch:?}, but the project file is read from origin/main; \
             only main is supported yet",
            settings.project
        )
        .into());
    }
    let plan = trusted_plan(&gh, settings, issue)?;
    let limits = Limits::from_settings(&settings.limits)?;
    let dirs = ClaudeDirs::for_user()?;

    let interrupt = Interrupt::install()
        .map_err(|err| format!("could not catch Ctrl-C and kill signals: {err}"))?;
    let log = Log::open(&settings.project, issue)?;
    log.begin(&settings.project, &limits)?;
    let _awake = Awake::start();

    let worktree = Worktree::for_issue(&checkout, &settings.project, issue);
    let park_in = ParkIn {
        log: &log,
        settings,
        security: &security,
        checkout: &checkout,
        worktree: &worktree,
    };
    make(&park_in)?;
    let sandbox = match guard(&osti, &env, &worktree.path, &settings.labels.ready) {
        Ok(sandbox) => sandbox,
        Err(err) => return Err(log.failed(format!("{err}; {}", unmake(&worktree))).into()),
    };

    let brief = builder_brief(&BriefInput {
        issue,
        plan: &plan,
        project_brief: &project.brief,
        checks: &settings.commands.checks,
    });
    let command = builder_command(&sandbox, &brief, &worktree.path, &log.run);
    eprintln!(
        "osti loop: #{issue} is ready to start: {} in {}, run {}, with a brief of {} characters",
        claude.display(),
        command.dir.display(),
        log.run,
        brief.chars().count()
    );
    let watch = Watch {
        claude: &claude,
        worktree: &worktree.path,
        dirs: &dirs,
        limits: &limits,
        started: 0,
        interrupt: &interrupt,
        every: poll_every(),
    };
    builder(&park_in, &command, watch)
}

/// Makes the worktree and writes `picked`, or says why not: a leftover
/// starts no attempt, and any other failure parks with `no_worktree`.
fn make(park_in: &ParkIn<'_>) -> Result<(), String> {
    let (log, worktree, issue) = (park_in.log, park_in.worktree, park_in.log.issue);
    match worktree.make(OsStr::new("git"), "origin/main") {
        Ok(()) => log
            .pick()
            .map_err(|err| format!("{err}; {}", unmake(worktree)))?,
        Err(err @ (WorktreeError::FolderExists(_) | WorktreeError::BranchExists(_))) => {
            return Err(park_in.left_over(&err));
        }
        Err(err) => {
            log.pick()?;
            let why = format!("could not make the worktree for #{issue}: {err}");
            return Err(park_in.park(ParkCode::NoWorktree, Some(&why), &[], &BTreeMap::new()));
        }
    }
    Ok(())
}

/// Refuses an agent or owner that is not a GitHub login, or one account as both.
fn accounts(settings: &ostinato_project::Settings) -> Result<(), String> {
    if !is_login(&settings.agent) {
        return Err(format!("{:?} is not a GitHub login", settings.agent));
    }
    if !is_login(&settings.owner) {
        return Err(format!(
            "the owner {:?} is not a GitHub login",
            settings.owner
        ));
    }
    if settings.owner.eq_ignore_ascii_case(&settings.agent) {
        return Err(format!(
            "the owner and the agent are both {}; they must be different accounts",
            settings.agent
        ));
    }
    Ok(())
}

fn builder(park_in: &ParkIn<'_>, command: &SessionCommand, mut watch: Watch<'_>) -> CmdResult {
    let (log, worktree, issue) = (park_in.log, park_in.worktree, park_in.log.issue);
    let none = BTreeMap::new();
    if watch.interrupt.raised() {
        let why = format!("osti loop was stopped before #{issue}'s session started");
        return Err(log
            .ended(
                Outcome::Cancelled,
                &[],
                &none,
                format!("{why}; {}", unmake(worktree)),
            )
            .into());
    }
    watch.started = now().saturating_sub(debug_number(STARTED_AGO_VAR).unwrap_or(0));
    let id = match session::start(command, watch.claude) {
        Ok(id) => id,
        Err(err @ (SessionError::Untrusted { .. } | SessionError::NotProgram { .. })) => {
            return Err(log.failed(format!("{err}; {}", unmake(worktree))).into());
        }
        Err(err) if watch.interrupt.raised() => {
            return Err(log
                .ended(
                    Outcome::Cancelled,
                    &[],
                    &none,
                    format!("osti loop was stopped: {err}"),
                )
                .into());
        }
        Err(err) => {
            return Err(park_in
                .park(ParkCode::SessionFailed, Some(&err.to_string()), &[], &none)
                .into());
        }
    };

    let mut sessions = vec![id.as_str().to_owned()];
    let outcome = watch.run(&id, &mut sessions);
    let (stopped, priced) = stop_and_price(&watch, &id, &mut sessions, &worktree.path);
    let left = format!(
        "the worktree {} and the branch {} are left as they are{stopped}",
        worktree.path.display(),
        worktree.branch
    );
    let said = match outcome {
        Watched::Finished => match read_handover(&worktree.path) {
            Ok(_) => log.ended(
                Outcome::Failed,
                &sessions,
                &priced,
                format!(
                    "#{issue}'s builder finished with a hand-over note, but {DraftNotBuilt}; {left}"
                ),
            ),
            Err(err) => {
                let said = park_in.park(
                    ParkCode::NoDraft,
                    Some(&err.to_string()),
                    &sessions,
                    &priced,
                );
                format!("{said}{stopped}")
            }
        },
        Watched::Park(code, detail) => {
            let said = park_in.park(code, detail.as_deref(), &sessions, &priced);
            format!("{said}{stopped}")
        }
        Watched::Interrupted => log.ended(
            Outcome::Cancelled,
            &sessions,
            &priced,
            format!("osti loop was stopped while #{issue}'s builder ran; {left}"),
        ),
    };
    Err(said.into())
}

fn stop_and_price(
    watch: &Watch<'_>,
    id: &SessionId,
    sessions: &mut Vec<String>,
    worktree: &Path,
) -> (String, BTreeMap<String, f64>) {
    let stop = session::stop(watch.claude, id);
    if sessions.iter().all(|session| session == id.as_str()) {
        match session::state(watch.claude, id, worktree) {
            Ok(Listing::Listed(listed)) => *sessions = vec![listed.transcript_id],
            Ok(Listing::Missing) => unresolved(id, "claude agents does not list it"),
            Err(err) => unresolved(id, &err.to_string()),
        }
    }
    match stop {
        Ok(()) => {
            let wait = watch.every.min(Duration::from_secs(2));
            let (priced, unpriced) =
                price_sessions(sessions, worktree, &watch.dirs.projects, 3, wait);
            for why in unpriced {
                eprintln!("osti loop: {why}; the attempt is left unpriced");
            }
            (String::new(), priced)
        }
        Err(err) => {
            eprintln!(
                "osti loop: session {} may still be running, so its cost so far is not written \
                 and the attempt is left unpriced; the spend limit counts as reached for up to \
                 {SPEND_WINDOW_HOURS} hours",
                id.as_str()
            );
            (
                format!("; osti could not stop session {}: {err}", id.as_str()),
                BTreeMap::new(),
            )
        }
    }
}

fn unresolved(id: &SessionId, why: &str) {
    eprintln!(
        "osti loop: could not find session {}'s full id ({why}), so its cost cannot be read and \
         the spend limit counts as reached for up to {SPEND_WINDOW_HOURS} hours",
        id.as_str()
    );
}

/// The fixed words a public comment uses for the leftovers: names only, no
/// local path.
fn leftovers(worktree: &Worktree) -> String {
    let folder = worktree
        .path
        .strip_prefix(&worktree.checkout)
        .unwrap_or(&worktree.path)
        .display();
    format!(
        "Before adding the ready label again, remove the worktree `{folder}` in the checkout \
         and the branch `{}`, there and on GitHub, or the next run cannot start.",
        worktree.branch
    )
}

struct Log {
    path: PathBuf,
    run: String,
    issue: u64,
    item: String,
    url: String,
    attempt: u32,
}

impl Log {
    fn open(project: &str, issue: u64) -> Result<Self, Box<dyn Error>> {
        let path = record_path(&records_dir()?, project)?;
        let name = project.split_once('/').map_or(project, |(_, name)| name);
        let item = format!("{name}#{issue}");
        let attempt = match ostinato_record::read(&path) {
            Ok(record) => record
                .lines
                .iter()
                .filter_map(|line| match &line.event {
                    Event::Picked {
                        item: picked,
                        attempt,
                        ..
                    } if *picked == item => Some(*attempt),
                    _ => None,
                })
                .max()
                .map_or(1, |last| last.saturating_add(1)),
            Err(RecordError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => 1,
            Err(err) => {
                return Err(format!(
                    "could not read the record to number the attempt at {item}: {err}"
                )
                .into());
            }
        };
        Ok(Self {
            path,
            run: format!("r-{}-{}", now(), std::process::id()),
            issue,
            item,
            url: format!("https://github.com/{project}/issues/{issue}"),
            attempt,
        })
    }

    fn begin(&self, project: &str, limits: &Limits) -> Result<(), Box<dyn Error>> {
        let spend = spend_gate(
            &read_spend(&self.path, now(), SPEND_WINDOW_HOURS),
            limits.spend_24h_usd,
        );
        if let Err(why) = spend {
            let wrote = self
                .write(&[
                    run_started(self.stamp(), project, limits),
                    run_ended(self.stamp(), 0, Some(Stop::SpendCap)),
                ])
                .err()
                .map_or_else(String::new, |err| format!("; {err}"));
            return Err(format!("{why}; no session started{wrote}").into());
        }
        Ok(self.write(&[run_started(self.stamp(), project, limits)])?)
    }

    fn pick(&self) -> Result<(), String> {
        self.write(&[picked(self.stamp(), self.attempt(&[]))])
    }

    fn stamp(&self) -> Stamp<'_> {
        Stamp {
            at: now(),
            run: &self.run,
        }
    }

    fn attempt<'a>(&'a self, sessions: &'a [String]) -> AttemptRef<'a> {
        AttemptRef {
            item: &self.item,
            url: Some(&self.url),
            attempt: self.attempt,
            sessions,
        }
    }

    fn write(&self, lines: &[Line]) -> Result<(), String> {
        for line in lines {
            append(&self.path, line).map_err(|err| {
                format!(
                    "could not write to the record {}: {err}",
                    self.path.display()
                )
            })?;
        }
        Ok(())
    }

    fn failed(&self, why: String) -> String {
        self.ended(Outcome::Failed, &[], &BTreeMap::new(), why)
    }

    fn ended(
        &self,
        outcome: Outcome,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
        why: String,
    ) -> String {
        let lines = [
            attempt_ended(self.stamp(), self.attempt(sessions), outcome, priced),
            run_ended(self.stamp(), 1, None),
        ];
        match self.write(&lines) {
            Ok(()) => why,
            Err(err) => format!("{why}; {err}"),
        }
    }
}

struct ParkIn<'a> {
    log: &'a Log,
    settings: &'a ostinato_project::Settings,
    security: &'a Path,
    checkout: &'a Path,
    worktree: &'a Worktree,
}

impl ParkIn<'_> {
    // Error text holds local paths and child output, so the public comment gets only fixed words.
    fn park(
        &self,
        code: ParkCode,
        detail: Option<&str>,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
    ) -> String {
        let log = self.log;
        let (mut lines, stop) =
            park_lines(log.stamp(), log.attempt(sessions), code, detail, priced);
        lines.push(run_ended(log.stamp(), 1, stop));
        let mut problems: Vec<String> = log.write(&lines).err().into_iter().collect();
        let question = format!("{}\n\n{}", code.question(None), leftovers(self.worktree));
        problems.extend(self.tell(Some(&self.settings.labels.needs_owner), &question));
        let mut said = if code == ParkCode::NoWorktree {
            format!("{} parked with {}", log.item, code.as_str())
        } else {
            format!(
                "{} parked with {}; the worktree {} and the branch {} are left for the owner to read",
                log.item,
                code.as_str(),
                self.worktree.path.display(),
                self.worktree.branch
            )
        };
        for part in detail.into_iter().map(str::to_owned).chain(problems) {
            said.push_str("; ");
            said.push_str(&part);
        }
        said
    }

    /// A worktree or branch left by an earlier attempt: no attempt starts,
    /// so the run ends with none, and the issue says what to remove.
    fn left_over(&self, err: &WorktreeError) -> String {
        let log = self.log;
        let comment = format!(
            "osti found the worktree or the branch of an earlier attempt at this issue, so it \
             did not start. {}",
            leftovers(self.worktree)
        );
        let mut said = format!(
            "{err}, left by an earlier attempt at #{}; remove the worktree {} and the branch {} \
             before trying again",
            log.issue,
            self.worktree.path.display(),
            self.worktree.branch
        );
        let problems = log
            .write(&[run_ended(log.stamp(), 0, None)])
            .err()
            .into_iter()
            .chain(self.tell(None, &comment));
        for part in problems {
            said.push_str("; ");
            said.push_str(&part);
        }
        said
    }

    /// Adds `label`, if any, and posts `comment` as the agent; says what failed.
    fn tell(&self, label: Option<&str>, comment: &str) -> Vec<String> {
        let mut problems = Vec::new();
        let token = &self.settings.agent_token;
        let issue = IssueRef::new(&self.settings.project, self.log.issue);
        match agent_gh(
            self.security,
            (&token.keychain_service, &token.keychain_account),
            Duration::from_secs(30),
            self.checkout,
        ) {
            Err(err) => problems.push(format!("could not act as the agent: {err}")),
            Ok(agent) => {
                if let Some(label) = label
                    && let Err(err) = add_label_with(&agent, &issue, label)
                {
                    problems.push(format!("could not add the {label} label: {err}"));
                }
                if let Err(err) = comment_with(&agent, &issue, comment) {
                    problems.push(format!("could not post the comment: {err}"));
                }
            }
        }
        problems
    }
}

enum Watched {
    Finished,
    Park(ParkCode, Option<String>),
    Interrupted,
}

struct Watch<'a> {
    claude: &'a Path,
    worktree: &'a Path,
    dirs: &'a ClaudeDirs,
    limits: &'a Limits,
    started: i64,
    interrupt: &'a Interrupt,
    every: Duration,
}

/// One look at the session: its transcript, once listed, and what to do.
struct Look {
    transcript: Option<String>,
    said: Result<Verdict, (ParkCode, String)>,
    waiting_for: Option<String>,
}

impl Watch<'_> {
    fn run(&self, id: &SessionId, sessions: &mut Vec<String>) -> Watched {
        let mut misses = 0;
        loop {
            self.pause();
            if self.interrupt.raised() {
                return Watched::Interrupted;
            }
            let look = self.poll(id);
            if let Some(transcript) = look.transcript {
                *sessions = vec![transcript];
            }
            if self.interrupt.raised() {
                return Watched::Interrupted;
            }
            match look.said {
                Ok(Verdict::Running) => misses = 0,
                Ok(Verdict::Finished) => return Watched::Finished,
                Ok(Verdict::Park(code)) => return Watched::Park(code, look.waiting_for),
                Err((code, why)) => {
                    misses += 1;
                    if misses > POLL_ERRORS_TOLERATED {
                        return Watched::Park(code, Some(why));
                    }
                }
            }
        }
    }

    fn pause(&self) {
        let until = Instant::now() + self.every;
        while !self.interrupt.raised() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(Duration::from_millis(200)));
        }
    }

    fn poll(&self, id: &SessionId) -> Look {
        let failed = |err: SessionError| (ParkCode::SessionFailed, err.to_string());
        let miss = |transcript, said| Look {
            transcript,
            said: Err(said),
            waiting_for: None,
        };
        let listed = match session::state(self.claude, id, self.worktree) {
            Err(err) => return miss(None, failed(err)),
            Ok(Listing::Listed(listed)) => listed,
            Ok(Listing::Missing) => {
                let why = format!("claude agents no longer lists session {}", id.as_str());
                return miss(None, (ParkCode::NoProcess, why));
            }
        };
        let transcript = Some(listed.transcript_id.clone());
        let unclear = match listed.state {
            SessionState::NoProcess => Some((ParkCode::NoProcess, "has no process")),
            SessionState::Unknown => Some((ParkCode::Waiting, "is in a state osti does not know")),
            _ => None,
        };
        if let Some((code, what)) = unclear {
            let why = format!("claude agents says session {} {what}", id.as_str());
            return miss(transcript, (code, why));
        }
        let latest_write = if listed.state == SessionState::Working {
            match session::latest_write(self.dirs, &listed) {
                Ok(latest) => latest,
                Err(err) => return miss(transcript, failed(err)),
            }
        } else {
            None
        };
        let hand_over = if self.worktree.join(HANDOVER_FILE).symlink_metadata().is_ok() {
            HandOver::Written
        } else {
            HandOver::Missing
        };
        let times = SessionTimes {
            started: self.started,
            latest_write,
            now: now(),
        };
        Look {
            transcript,
            said: Ok(decide(listed.state, hand_over, times, self.limits)),
            waiting_for: listed.waiting_for,
        }
    }
}

fn poll_every() -> Duration {
    Duration::from_secs(debug_number(POLL_VAR).map_or(30, i64::unsigned_abs))
}

struct Awake(Option<Child>);

impl Awake {
    fn start() -> Self {
        let child = Command::new("caffeinate")
            .args(["-i", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(child) => Self(Some(child)),
            Err(err) => {
                eprintln!("osti loop: could not keep the Mac awake with caffeinate: {err}");
                Self(None)
            }
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or_default()
}

fn debug_number(var: &str) -> Option<i64> {
    std::env::var(var)
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|value| value.parse().ok())
}

fn claude_program() -> Result<PathBuf, String> {
    let set = |var: &str| std::env::var_os(var).filter(|value| !value.is_empty());
    let path = set(CLAUDE_TEST_VAR)
        .filter(|_| cfg!(debug_assertions))
        .or_else(|| set(CLAUDE_VAR))
        .map(PathBuf::from)
        .ok_or_else(|| {
            format!(
                "{CLAUDE_VAR} is not set; set it to the absolute path of the claude program \
                 itself, not a script or shell shim in front of it"
            )
        })?;
    session::check_program(&path).map_err(|err| format!("{CLAUDE_VAR}: {err}"))?;
    Ok(path)
}

fn trusted_plan(
    gh: &OsStr,
    settings: &ostinato_project::Settings,
    issue: u64,
) -> Result<String, String> {
    let (owner, name) = settings
        .project
        .split_once('/')
        .ok_or_else(|| format!("{:?} is not owner/repo", settings.project))?;
    let read = [
        "api".to_owned(),
        "graphql".to_owned(),
        "-f".to_owned(),
        format!("query={ISSUE_QUERY}"),
        "-f".to_owned(),
        format!("owner={owner}"),
        "-f".to_owned(),
        format!("name={name}"),
        "-F".to_owned(),
        format!("number={issue}"),
    ];
    let read: Vec<&str> = read.iter().map(String::as_str).collect();
    let json = answer(gh, &read, "the issue's plan text")?;
    let (plan, facts) =
        issue_facts(&json).map_err(|why| format!("could not read the issue's plan text: {why}"))?;
    trust::check(
        &facts,
        &settings.owner,
        &settings.agent,
        &settings.labels.ready,
    )
    .map_err(|why| format!("#{issue} is not trusted to brief the builder: {why}"))?;
    if plan.is_empty() {
        return Err("GitHub gave nothing for the issue's plan text".into());
    }
    Ok(plan)
}

fn issue_facts(json: &str) -> Result<(String, IssueFacts), String> {
    let all: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
    let issue = all
        .pointer("/data/repository/issue")
        .filter(|issue| issue.is_object())
        .ok_or("GitHub's answer has no issue")?;
    let text = |v: &Value, path: &str| -> Result<String, String> {
        v.pointer(path)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("GitHub's answer has no {path}"))
    };
    let maybe = |v: &Value, path: &str| text(v, path).ok();
    let act = |v: &Value, by: &str| -> Result<Act, String> {
        Ok(Act {
            by: maybe(v, by),
            at: text(v, "/createdAt")?,
        })
    };
    let nodes = |path: &str| {
        issue
            .pointer(path)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("GitHub's answer has no {path}"))
    };
    let edited_at = match issue.pointer("/lastEditedAt") {
        Some(Value::Null) => None,
        _ => Some(text(issue, "/lastEditedAt")?),
    };
    let edits = nodes("/userContentEdits/nodes")?;
    let total = issue
        .pointer("/userContentEdits/totalCount")
        .and_then(Value::as_u64)
        .ok_or("GitHub's answer has no /userContentEdits/totalCount")?;
    if u64::try_from(edits.len()).map_err(|err| err.to_string())? < total {
        return Err(format!(
            "GitHub gave {} of the issue's {total} edits; the rest cannot be checked",
            edits.len()
        ));
    }
    let facts = IssueFacts {
        open: text(issue, "/state")? == "OPEN",
        written: act(issue, "/author/login")?,
        edited_at,
        edits: edits
            .iter()
            .map(|n| {
                Ok(Act {
                    by: maybe(n, "/editor/login"),
                    at: text(n, "/editedAt")?,
                })
            })
            .collect::<Result<_, String>>()?,
        labels: nodes("/labels/nodes")?
            .iter()
            .map(|n| text(n, "/name"))
            .collect::<Result<_, _>>()?,
        labelled: nodes("/timelineItems/nodes")?
            .iter()
            .map(|n| Labelled {
                label: maybe(n, "/label/name"),
                by: maybe(n, "/actor/login"),
                at: maybe(n, "/createdAt"),
            })
            .collect(),
    };
    Ok((text(issue, "/body")?.trim().to_owned(), facts))
}

/// Refuses a linked worktree, inside which the issue's worktree would nest.
fn main_checkout(checkout: &Path) -> Result<(), String> {
    let dir = |flag: &str| -> Result<PathBuf, String> {
        let said = checked(git_in(checkout, &["rev-parse", flag]), "git rev-parse")?;
        checkout
            .join(said)
            .canonicalize()
            .map_err(|err| format!("could not find git's {flag}: {err}"))
    };
    if dir("--git-dir")? == dir("--git-common-dir")? {
        Ok(())
    } else {
        Err(format!(
            "{} is a linked worktree; run osti loop from the project's main checkout",
            checkout.display()
        ))
    }
}

/// Refuses an origin that is not `project` (owner/repo) on github.com.
fn origin_is(checkout: &Path, project: &str) -> Result<(), String> {
    let url = checked(
        git_in(checkout, &["config", "--get", "remote.origin.url"]),
        "git config remote.origin.url",
    )?;
    match github_repo(&url) {
        Some(found) if found.eq_ignore_ascii_case(project) => Ok(()),
        _ => Err(format!(
            "origin is {url}, not github.com/{project}, the project file's repository"
        )),
    }
}

/// The owner/repo of a github.com remote URL, in its https, ssh or scp form.
fn github_repo(url: &str) -> Option<&str> {
    let rest = [
        "https://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, repo) = rest.split_once('/')?;
    (!owner.is_empty() && !repo.is_empty() && !repo.contains('/')).then_some(rest)
}

/// Whether `name` is a GitHub login: letters, digits and single hyphens,
/// neither first nor last, at most 39 characters.
fn is_login(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 39
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

/// Removes the worktree and its branch after a later step stopped, and
/// says what was removed or what is left.
fn unmake(worktree: &Worktree) -> String {
    let path = worktree.path.display();
    let branch = &worktree.branch;
    let folder = checked(
        git_in(
            &worktree.checkout,
            &[
                "worktree",
                "remove",
                "--force",
                &worktree.path.to_string_lossy(),
            ],
        ),
        "git worktree remove",
    );
    let deleted = checked(
        git_in(&worktree.checkout, &["branch", "-D", branch]),
        "git branch -D",
    );
    match (folder, deleted) {
        (Ok(_), Ok(_)) => format!("removed the worktree {path} and the branch {branch}"),
        (Err(why), Ok(_)) => {
            format!("removed the branch {branch}, but the worktree {path} is left: {why}")
        }
        (Ok(_), Err(why)) => {
            format!("removed the worktree {path}, but the branch {branch} is left: {why}")
        }
        (Err(one), Err(two)) => {
            format!("the worktree {path} and the branch {branch} are left: {one}; {two}")
        }
    }
}

/// Installs the guard in `worktree`, clears a stale hand-over note, probes
/// the sandbox and returns the checked `--settings` value.
fn guard(
    osti: &OsStr,
    env: &AgentEnv,
    worktree: &Path,
    ready: &str,
) -> Result<SandboxValue, Box<dyn Error>> {
    let path = worktree.as_os_str();
    let install = guarded(osti, env)
        .args(["guard", "install", "--worktree"])
        .arg(path)
        .args(["--ready-label", ready])
        .output();
    checked(install, "osti guard install")?;
    clear_handover(worktree)?;
    let probe = guarded(osti, env)
        .args(["guard", "probe", "--worktree"])
        .arg(path)
        .output();
    checked(probe, "osti guard probe")?;
    let printed = guarded(osti, env)
        .args(["guard", "sandbox-settings", "--worktree"])
        .arg(path)
        .output()
        .map_err(|err| format!("could not run osti guard sandbox-settings: {err}"))?;
    Ok(sandbox_value(printed.status, &printed.stdout)?)
}

/// `default`, or in a debug build the program `var` names.
fn program(
    var: &str,
    default: impl FnOnce() -> std::io::Result<OsString>,
) -> std::io::Result<OsString> {
    match std::env::var_os(var).filter(|v| cfg!(debug_assertions) && !v.is_empty()) {
        Some(found) => Ok(found),
        None => default(),
    }
}

/// `osti` with the agent's environment, from which `osti guard` reads who
/// the session acts as, and no `GIT_` variable.
fn guarded(osti: &OsStr, env: &AgentEnv) -> Command {
    let mut command = Command::new(osti);
    command.stdin(Stdio::null());
    for name in &env.remove {
        command.env_remove(name);
    }
    clear_git_vars(&mut command);
    command.envs(env.set.iter().map(|(name, value)| (name, value)));
    command
}

/// git in `dir` with every `GIT_` variable cleared, as
/// crates/loop/src/start/worktree.rs runs it.
fn git_in(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    clear_git_vars(&mut command);
    command.output()
}

fn clear_git_vars(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
}

/// What gh printed for `args`, trimmed, refusing a failure or nothing.
/// The owner's `GH_HOST` and `GH_REPO` are dropped so the answer comes
/// from github.com for the repo `args` names.
fn answer(gh: &OsStr, args: &[&str], what: &str) -> Result<String, String> {
    let output = Command::new(gh)
        .args(args)
        .env_remove("GH_HOST")
        .env_remove("GH_REPO")
        .stdin(Stdio::null())
        .output();
    let text = checked(output, "gh").map_err(|why| format!("could not read {what}: {why}"))?;
    if text.is_empty() {
        return Err(format!("GitHub gave nothing for {what}"));
    }
    Ok(text)
}

/// The trimmed standard output of a child that succeeded, or why not.
fn checked(output: std::io::Result<Output>, what: &str) -> Result<String, String> {
    let output = output.map_err(|err| format!("could not run {what}: {err}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{what} failed ({}): {}",
            output.status,
            said.trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| format!("{what} printed something that is not UTF-8 text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_letters_digits_and_single_inner_hyphens() {
        for good in ["ostinato-agent", "a", "A1-b2", &"x".repeat(39)] {
            assert!(is_login(good), "{good}");
        }
        for bad in [
            "",
            "-a",
            "a-",
            "a--b",
            "a/b",
            "a b",
            "../x",
            "a?b",
            &"x".repeat(40),
        ] {
            assert!(!is_login(bad), "{bad}");
        }
    }

    #[test]
    fn reads_owner_and_repo_from_a_github_url() {
        for url in [
            "https://github.com/o/r.git",
            "https://github.com/o/r",
            "git@github.com:o/r.git",
            "ssh://git@github.com/o/r",
        ] {
            assert_eq!(github_repo(url), Some("o/r"), "{url}");
        }
        for url in [
            "https://gitlab.com/o/r.git",
            "/local/path",
            "https://github.com/o",
            "https://github.com/o/r/x",
        ] {
            assert_eq!(github_repo(url), None, "{url}");
        }
    }
}
