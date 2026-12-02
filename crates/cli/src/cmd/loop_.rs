//! `osti loop` and `osti loop stop`: owned by lanes 3a and 3b, in Rust.
//! docs/loop.md is the design. `osti loop --issue N` prepares one issue's
//! guarded builder session with `ostinato_loop::start`, refusing at the
//! first step that fails, then runs the session until it finishes or
//! parks, then opens the draft as the agent and waits for its CI. Bare
//! `osti loop` does the same for each open issue with the ready label,
//! oldest first, inside the run's limits. `osti loop stop` is not built yet.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ostinato_github::{
    AgentGh, Branches, IssueRef, Pinned, Runner, add_label_with, close_with, comment_with,
    commit_checks, create_draft_pr, failed_checks_with, pr_commits_with, pr_head_with,
    remove_label_with,
};
use ostinato_loop::finish::{
    CiResult, Clock, Commit, POLL_ERRORS_TOLERATED, agent_gh, closing_commits, draft_body_with,
    draft_event, draft_title, wait_for_ci,
};
use ostinato_loop::interrupt::Interrupt;
use ostinato_loop::limits::{Limits, SPEND_WINDOW_HOURS};
use ostinato_loop::lines::{
    AttemptRef, Stamp, Stop, attempt_ended, park_lines, picked, run_ended, run_started,
    stage as stage_line,
};
use ostinato_loop::park::{
    DraftAt, ParkCode, no_commit_question, no_commit_record, usage_limit_question,
};
use ostinato_loop::price::price_sessions;
use ostinato_loop::ready::{self, Rules, Tell};
use ostinato_loop::reap::{self, REAP_QUERY};
use ostinato_loop::retro::{
    Cleaned, LESSONS_REPO, LOOP_FILE, PRODUCT_FILE, cleaned, lessons_lead, lessons_title,
};
use ostinato_loop::session::{self, ClaudeDirs, Listing, SessionError, SessionId};
use ostinato_loop::spend::spend_gate;
use ostinato_loop::start::{
    AgentEnv, BriefInput, DIFF_CAP, Finding, FindingSource, FixInput, HANDOVER_FILE, HandoverError,
    NO_RUN, QaInput, RetroInput, ReviewerInput, SandboxValue, SessionCommand, Worktree,
    WorktreeError, agent_env, branch_for, builder_brief, builder_command, capped_diff,
    clear_handover, clear_retro, fix_brief, missing_lines, qa_brief, read_handover, read_retro,
    retro_brief, reviewer_brief, run_part, sandbox_value, unfinished_question,
};
use ostinato_loop::trust::{Act, IssueFacts, Labelled};
use ostinato_loop::verdict::{
    Checked, Checker, changed_question, findings_question, read_verdict, verdict_question,
};
use ostinato_loop::watch::{HandOver, SessionState, SessionTimes, Verdict, decide};
use ostinato_project::CheckOptions;
use ostinato_record::{
    Event, Line, Outcome, RecordError, append, format_utc, read_spend, record_path, records_dir,
};
use serde_json::{Map, Value};

use super::CmdResult;
use crate::{LoopAction, LoopArgs};

/// Programs run in place of gh, osti, claude and security; debug builds only.
const GH_VAR: &str = "OSTINATO_LOOP_GH";
const OSTI_VAR: &str = "OSTINATO_LOOP_OSTI";
const CLAUDE_TEST_VAR: &str = "OSTINATO_LOOP_CLAUDE";
const SECURITY_VAR: &str = "OSTINATO_LOOP_SECURITY";

const POLL_VAR: &str = "OSTINATO_LOOP_POLL_SECS";
const STARTED_AGO_VAR: &str = "OSTINATO_LOOP_STARTED_AGO";
const CI_POLL_VAR: &str = "OSTINATO_LOOP_CI_POLL_SECS";
const CI_LIMIT_VAR: &str = "OSTINATO_LOOP_CI_LIMIT_SECS";
const DIFF_CAP_VAR: &str = "OSTINATO_LOOP_DIFF_CAP";

/// How often osti reads the draft's checks, and for how long at most.
const CI_POLL_SECS: i64 = 60;
const CI_LIMIT_SECS: i64 = 60 * 60;

/// The branch drafts merge into; the project file is read from it too.
const BASE: &str = "main";

const CLAUDE_VAR: &str = "OSTINATO_CLAUDE";

/// osti clears every `GIT_` variable on its git calls, so these would be
/// ignored; refusing says osti is not reading the repository the shell aims
/// at, usually because a git hook or another repository's tooling started it.
const REPO_VARS: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
];

// One answer, so the text checked is the text briefed.
const ISSUE_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $head: String!, $base: String!) { repository(owner: $owner, name: $name) { merged: pullRequests(headRefName: $head, states: MERGED, baseRefName: $base, first: 100) { nodes { number url headRefName isCrossRepository mergedAt author { __typename login } } } issue(number: $number) { body state createdAt lastEditedAt author { login } title userContentEdits(last: 100) { totalCount nodes { editedAt editor { login } } } labels(first: 100) { totalCount nodes { name } } timelineItems(itemTypes: [LABELED_EVENT, RENAMED_TITLE_EVENT], last: 100) { totalCount nodes { __typename ... on LabeledEvent { createdAt actor { login } label { name } } ... on RenamedTitleEvent { createdAt actor { login } currentTitle } } } changes: timelineItems(itemTypes: [UNLABELED_EVENT, BLOCKED_BY_REMOVED_EVENT], last: 100) { totalCount nodes { __typename ... on UnlabeledEvent { createdAt actor { login } label { name } } ... on BlockedByRemovedEvent { createdAt actor { login } blockingIssue { number repository { nameWithOwner } } } } } blockedBy(first: 100) { totalCount nodes { number state repository { nameWithOwner } } } comments(last: 100) { nodes { author { login } body } } reopened: timelineItems(itemTypes: [REOPENED_EVENT], last: 100) { nodes { ... on ReopenedEvent { createdAt actor { login } } } } } } }";

/// Runs `osti loop`.
pub fn run(args: &LoopArgs) -> CmdResult {
    match (&args.action, args.issue) {
        (Some(LoopAction::Stop), _) => Err("osti loop stop is not built yet".into()),
        (None, only) => start(only),
    }
}

/// Runs issue `only`, or else each ready issue in turn, in the order docs/loop.md gives.
fn start(only: Option<u64>) -> CmdResult {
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
    let (agent_program, agent_git) = agent_programs()?;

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
    let reads = (gh.as_os_str(), (security.as_path(), &agent_program));
    let queue = if let Some(issue) = only {
        reaped(&gh, (&security, &agent_program), settings, issue)?;
        vec![(
            issue,
            Some(trusted_plan(reads, settings, issue).map_err(Unready::said)?),
        )]
    } else {
        reap_merged(&gh, (&security, &agent_program), settings);
        ready_issues(&gh, settings)?
            .into_iter()
            .map(|issue| (issue, None))
            .collect()
    };
    let limits = Limits::from_settings(&settings.limits)?;
    let dirs = ClaudeDirs::for_user()?;

    let interrupt = Interrupt::install()
        .map_err(|err| format!("could not catch Ctrl-C and kill signals: {err}"))?;
    let record = RunLog::open(&settings.project)?;
    let _awake = Awake::start();

    let setup = Setup {
        gh: &gh,
        osti: &osti,
        env: &env,
        claude: &claude,
        security: &security,
        agent_program: &agent_program,
        agent_git: &agent_git,
        checkout: &checkout,
        project: &project,
        limits: &limits,
        dirs: &dirs,
        interrupt: &interrupt,
    };
    setup.each(&record, queue, only.is_some())
}

impl Setup<'_> {
    /// Builds each issue in `queue` in turn, checking the limits and each
    /// unchecked issue's plan first, until the queue or a limit ends the
    /// run. `one` keeps `--issue N`'s exit: the attempt's own.
    fn each(&self, record: &RunLog, queue: Vec<(u64, Option<Plan>)>, one: bool) -> CmdResult {
        let (settings, limits) = (&self.project.settings, self.limits);
        if queue.is_empty() {
            eprintln!(
                "osti loop: no open issue carries the {} label",
                settings.labels.ready
            );
        }
        let reads = (self.gh, (self.security, self.agent_program));
        let (mut attempts, mut drafts) = (0, 0);
        let mut last: CmdResult = Ok(ExitCode::SUCCESS);
        for (issue, plan) in queue {
            if self.interrupt.raised() {
                let said = "osti loop was stopped between issues".to_owned();
                return record.end(attempts, None, Err(said.into()));
            }
            if attempts >= limits.issues_per_run {
                eprintln!(
                    "osti loop: the run reached its limit of {} issues",
                    limits.issues_per_run
                );
                let result = if one { last } else { drafted(attempts, drafts) };
                return record.end(attempts, Some(Stop::IssuesCap), result);
            }
            let (plan, title) = match plan.map_or_else(|| trusted_plan(reads, settings, issue), Ok)
            {
                Ok(plan) => plan,
                Err(Unready::Refused(why)) => {
                    eprintln!("osti loop: {why}");
                    continue;
                }
                Err(Unready::Unread(why)) => return record.end(attempts, None, Err(why.into())),
            };
            let log = match Log::open(&settings.project, issue, record) {
                Ok(log) => log,
                Err(err) => return record.end(attempts, None, Err(err)),
            };
            let spend = spend_gate(
                &read_spend(&record.path, now(), SPEND_WINDOW_HOURS),
                limits.spend_24h_usd,
            );
            if let Err(why) = spend {
                let said = format!("{why}; no session started");
                if let Err(err) = record.begin(&settings.project, limits) {
                    return Err(format!("{said}; {err}").into());
                }
                return record.end(attempts, Some(Stop::SpendCap), Err(said.into()));
            }
            record.begin(&settings.project, limits)?;
            let result = self.attempt(&log, &plan, &title, one);
            attempts += u32::from(log.picked.get());
            let ends = match log.end.get() {
                Some(End::Draft) => {
                    drafts += 1;
                    None
                }
                Some(End::SpendCapped) => Some(Some(Stop::SpendCap)),
                Some(End::NoAttempt | End::Parked) => None,
                Some(End::Halted(code)) => Some(Some(Stop::Park(code))),
                Some(End::Failed) | None => Some(None),
            };
            if let Some(stop) = ends {
                return record.end(attempts, stop, result);
            }
            if !one && let Err(said) = &result {
                eprintln!("osti loop: {said}");
            }
            last = result;
        }
        let result = if one { last } else { drafted(attempts, drafts) };
        record.end(attempts, None, result)
    }
}

/// A bare run's exit: a failure when it made attempts and none ended in a draft.
fn drafted(attempts: u32, drafts: u32) -> CmdResult {
    if attempts > 0 && drafts == 0 {
        return Err(format!("the run made {attempts} attempts and none ended in a draft").into());
    }
    Ok(ExitCode::SUCCESS)
}

/// An issue's plan text and title.
type Plan = (String, String);

/// Why an issue's plan was not taken: GitHub could not be read, which
/// would meet every later issue too, or the ready rules refused it.
enum Unready {
    Unread(String),
    Refused(String),
}

impl Unready {
    fn said(self) -> String {
        match self {
            Self::Unread(why) | Self::Refused(why) => why,
        }
    }
}

/// A park's code, and whether this time its cause would meet every later
/// issue too, as a failure to reach GitHub or act as the agent does.
#[derive(Clone, Copy)]
struct Cause {
    code: ParkCode,
    whole_run: bool,
}

impl From<ParkCode> for Cause {
    fn from(code: ParkCode) -> Self {
        Self {
            code,
            whole_run: false,
        }
    }
}

/// What every attempt in one run shares.
struct Setup<'a> {
    gh: &'a OsStr,
    osti: &'a OsStr,
    env: &'a AgentEnv,
    claude: &'a Path,
    security: &'a Path,
    agent_program: &'a Pinned,
    agent_git: &'a Pinned,
    checkout: &'a Path,
    project: &'a ostinato_project::Project,
    limits: &'a Limits,
    dirs: &'a ClaudeDirs,
    interrupt: &'a Interrupt,
}

impl Setup<'_> {
    /// Builds one ready issue, from its worktree to its draft or park,
    /// leaving what ended it in `log`.
    fn attempt(&self, log: &Log, plan: &str, title: &str, one: bool) -> CmdResult {
        let (settings, issue) = (&self.project.settings, log.issue);
        let worktree = Worktree::for_issue(self.checkout, &settings.project, issue);
        let park_in = ParkIn {
            log,
            settings,
            security: self.security,
            gh: self.agent_program,
            git: self.agent_git,
            checkout: self.checkout,
            worktree: &worktree,
            one,
            draft: Cell::new(None),
        };
        make(&park_in)?;
        let sandbox = match guard(self.osti, self.env, &worktree.path, &settings.labels.ready) {
            Ok(sandbox) => sandbox,
            Err(err) => return Err(log.failed(format!("{err}; {}", unmake(&worktree))).into()),
        };

        let watch = Watch {
            claude: self.claude,
            worktree: &worktree.path,
            dirs: self.dirs,
            limits: self.limits,
            started: 0,
            interrupt: self.interrupt,
            every: poll_every(),
            note: true,
        };
        let checking = Checking {
            osti: self.osti,
            env: self.env,
            sandbox: &sandbox,
            plan,
            brief: &self.project.brief,
            checks: &settings.commands.checks,
            qa: self.project.qa.as_deref(),
        };
        builder(&park_in, watch, title, &checking)
    }
}

/// The open issues carrying the ready label, oldest first and pull
/// requests left out, as the owner's gh reads them.
fn ready_issues(gh: &OsStr, settings: &ostinato_project::Settings) -> Result<Vec<u64>, String> {
    let path = format!("repos/{}/issues", settings.project);
    let label = format!("labels={}", settings.labels.ready);
    let read = [
        "api",
        "--method=GET",
        &path,
        "-f",
        "state=open",
        "-f",
        &label,
        "-f",
        "sort=created",
        "-f",
        "direction=asc",
        "-f",
        "per_page=100",
    ];
    let json = answer(gh, &read, "the ready issues")?;
    let unreadable = |why: &str| format!("could not read the ready issues: {why}");
    let all: Value = serde_json::from_str(&json).map_err(|err| unreadable(&err.to_string()))?;
    all.as_array()
        .ok_or_else(|| unreadable("GitHub's answer is not a list"))?
        .iter()
        .filter(|issue| issue.get("pull_request").is_none())
        .map(|issue| {
            issue
                .get("number")
                .and_then(Value::as_u64)
                .ok_or_else(|| unreadable("an issue has no number"))
        })
        .collect()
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
            return Err(park_in.park(
                ParkCode::NoWorktree,
                Opened::Not,
                None,
                Some(&why),
                &[],
                &BTreeMap::new(),
            ));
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

fn builder(
    park_in: &ParkIn<'_>,
    watch: Watch<'_>,
    title: &str,
    checking: &Checking<'_>,
) -> CmdResult {
    let (log, worktree, issue) = (park_in.log, park_in.worktree, park_in.log.issue);
    let brief = builder_brief(&BriefInput {
        issue,
        plan: checking.plan,
        project_brief: checking.brief,
        checks: checking.checks,
    });
    let command = builder_command(checking.sandbox, &brief, &worktree.path, &log.run);
    eprintln!(
        "osti loop: #{issue} is ready to start: {} in {}, run {}, with a brief of {} characters",
        watch.claude.display(),
        command.dir.display(),
        log.run,
        brief.chars().count()
    );
    let cut = head_of(&worktree.path);
    let mut spent = Spent::default();
    let ran = park_in.launch(&command, watch, "builder", &mut spent)?;
    let note = park_in.finished(&ran, (watch, cut.as_deref()), "builder", &spent)?;
    let built = Built {
        title,
        note: &note,
        sessions: &spent.sessions,
        priced: &spent.priced,
        retro: None,
    };
    hand_over(park_in, &built, watch, checking, cut.as_deref())
}

/// Checks a finished builder's note, runs the reviewer and QA on its last
/// commit, and opens the draft once both come back clean, unless the run
/// was stopped first, then waits for its CI. Findings and a CI failure
/// share the attempt's [`FIX_ROUNDS`] fix rounds; a CI fix is checked
/// again and pushed onto the draft.
fn hand_over(
    park_in: &ParkIn<'_>,
    built: &Built<'_>,
    watch: Watch<'_>,
    checking: &Checking<'_>,
    cut: Option<&str>,
) -> CmdResult {
    let interrupt = watch.interrupt;
    if interrupt.raised() {
        let why = "stopped before osti read the hand-over note";
        let parked = (ParkCode::NoDraft, NOT_OPENED, why);
        return Err(park_in.stop_or_park(built, interrupt, Opened::Not, parked));
    }
    if let Some(said) = unfinished(park_in, built.note, built.sessions, built.priced) {
        return Err(said.into());
    }
    park_in.log.stage("built", built.sessions);
    let mut rounds = Rounds {
        note: built.note.to_owned(),
        found: Vec::new(),
        spent: Spent {
            sessions: built.sessions.to_vec(),
            priced: built.priced.clone(),
        },
        used: 0,
        retro: None,
    };
    let mut head = park_in.check_rounds(&mut rounds, watch, checking, cut)?;
    let end = format!("passed after {} fix rounds", rounds.used);
    let (found, spent) = (&rounds.found, &mut rounds.spent);
    rounds.retro = park_in.retro((found, &end), watch, checking, cut, spent)?;
    let (agent, pr) = park_in.draft(&rounds.built(built.title), &head, interrupt)?;
    loop {
        let waited = park_in.wait(&agent, &head, interrupt);
        if waited != Ok(CiResult::Failed) || rounds.used >= FIX_ROUNDS || interrupt.raised() {
            let built = rounds.built(built.title);
            return park_in.settle(&built, &agent, (pr, &head), waited, interrupt);
        }
        let on = (watch, checking, cut);
        head = park_in.ci_round(&mut rounds, &agent, (pr, &head), on)?;
    }
}

/// The attempt across its fix rounds: the last hand-over note, every
/// finding so far with its check round, the sessions, and the fix rounds
/// used.
struct Rounds {
    note: String,
    found: Vec<(u32, FindingSource, String)>,
    spent: Spent,
    used: u32,
    /// The retro's product lessons, cleaned, for the draft's description.
    retro: Option<String>,
}

impl Rounds {
    fn built<'a>(&'a self, title: &'a str) -> Built<'a> {
        Built {
            title,
            note: &self.note,
            sessions: &self.spent.sessions,
            priced: &self.spent.priced,
            retro: self.retro.as_deref(),
        }
    }
}

impl ParkIn<'_> {
    /// Runs the reviewer and QA on the branch's last commit, and a fix
    /// round while either finds something and a round is left, returning
    /// the commit both came back clean on.
    fn check_rounds(
        &self,
        rounds: &mut Rounds,
        watch: Watch<'_>,
        checking: &Checking<'_>,
        cut: Option<&str>,
    ) -> Result<String, String> {
        loop {
            let by = Builder::of(rounds.used);
            let spent = &mut rounds.spent;
            let (head, outcome) = self.checkers(&rounds.note, watch, checking, (cut, by), spent)?;
            let Some((checker, text)) = outcome else {
                return Ok(head);
            };
            if rounds.used >= FIX_ROUNDS {
                let found = &mut rounds.found;
                found.push((rounds.used + 1, checker.into(), text.clone()));
                let end = "parked: findings remained after two fix rounds";
                if self.draft.get().is_none() {
                    self.retro((found, end), watch, checking, cut, spent)?;
                }
                let parked = findings_question(checker, &text, &self.at());
                let why = format!(
                    "{} still found something after two fix rounds",
                    checker.name()
                );
                let asked = Some((parked.told.as_str(), parked.recorded.as_str()));
                let (sessions, priced) = (&spent.sessions, &spent.priced);
                let opened = Opened::Not;
                return Err(self.park(parked.code, opened, asked, Some(&why), sessions, priced));
            }
            rounds.used += 1;
            rounds.found.push((rounds.used, checker.into(), text));
            let found = &rounds.found;
            rounds.note = self.fix(rounds.used, found, watch, checking, cut, spent)?;
        }
    }

    /// Runs a fix round for CI failing on `pushed`, the draft's head, then
    /// the reviewer and QA again, and fast-forwards the draft to the commit
    /// they checked, which it returns once GitHub shows it.
    fn ci_round(
        &self,
        rounds: &mut Rounds,
        agent: &AgentGh,
        (pr, pushed): (u64, &str),
        (watch, checking, cut): (Watch<'_>, &Checking<'_>, Option<&str>),
    ) -> Result<String, String> {
        let round = rounds.used + 1;
        let failed = self.ci_findings(agent, pushed);
        let found = failed
            .into_iter()
            .map(|text| (round, FindingSource::Ci, text));
        rounds.found.extend(found);
        rounds.used = round;
        let spent = &mut rounds.spent;
        rounds.note = self.fix(round, &rounds.found, watch, checking, cut, spent)?;
        let checked = self.check_rounds(rounds, watch, checking, cut)?;
        let (sessions, priced) = (&rounds.spent.sessions, &rounds.spent.priced);
        let opened = Opened::Draft(pr);
        if let Err((asked, why, whole_run)) = self.push_ff(agent, Some(pushed), &checked) {
            let asked = Some((asked.as_str(), asked.as_str()));
            let code = ParkCode::NoDraft;
            let cause = Cause { code, whole_run };
            return Err(self.park(cause, opened, asked, Some(&why), sessions, priced));
        }
        if let Err(why) = self.github_caught_up(agent, pr, &checked, watch.interrupt) {
            let asked = unconfirmed(pr);
            let asked = Some((asked.as_str(), asked.as_str()));
            let code = ParkCode::NeedsDecision;
            return Err(self.park(code, opened, asked, Some(&why), sessions, priced));
        }
        Ok(checked)
    }

    /// Each failed check on `sha` as a finding, read as the agent: its
    /// name, details, title, summary and annotations, saying how many were
    /// left out. A failed read gives one plain finding, never a park.
    fn ci_findings(&self, agent: &AgentGh, sha: &str) -> Vec<String> {
        let failed = match failed_checks_with(agent, &self.settings.project, BASE, sha, true) {
            Ok(failed) if !failed.checks.is_empty() => failed,
            Ok(_) => return vec![format!("CI failed on {sha}; osti found no failed check.")],
            Err(err) => {
                eprintln!("osti loop: could not read the failed checks on {sha}: {err}");
                return vec![format!(
                    "CI failed on {sha}; osti could not read which checks failed."
                )];
            }
        };
        let last = failed.checks.len();
        let checks = failed.checks.iter().enumerate().map(|(at, check)| {
            let mut lines = vec![format!("Check: {}", check.name)];
            lines.extend(
                check
                    .details_url
                    .iter()
                    .map(|url| format!("Details: {url}")),
            );
            lines.extend(check.title.iter().map(|title| format!("Title: {title}")));
            lines.extend(check.summary.iter().map(|text| format!("Summary:\n{text}")));
            if !check.annotations.is_empty() {
                lines.push("Annotations:".to_owned());
                lines.extend(check.annotations.iter().cloned());
            }
            if check.annotations_left_out > 0 {
                let more = check.annotations_left_out;
                lines.push(format!("osti left out {more} more annotations."));
            }
            if at + 1 == last && failed.left_out > 0 {
                let more = failed.left_out;
                lines.push(format!("osti left out {more} more failed checks."));
            }
            lines.join("\n")
        });
        checks.collect()
    }
}

// The reviewer and QA

/// The question for commits osti could not read, with the draft at `draft`.
fn not_checked(draft: &DraftAt) -> String {
    format!(
        "osti could not read the builder's commits, so it started no reviewer and {}. Should \
         the loop try again, or does the plan need a change?",
        draft.left()
    )
}

const UNCOMMITTED_COPY: &str = "left uncommitted changes in its fresh checkout of the builder's \
                                last commit";

/// The question for a checker's clone osti could not make.
fn no_copy(draft: &DraftAt) -> String {
    format!(
        "osti could not make a fresh clone of the builder's last commit for the reviewer or QA, \
         so it did not start that checker and {}. The run record on the machine that ran it \
         says why. Should the loop try again?",
        draft.left()
    )
}

/// The question for commits by `by` that change a file Claude Code loads.
fn human_build(by: Builder, draft: &DraftAt) -> String {
    format!(
        "{} change a CLAUDE.md file, a file under .claude, a symbolic link or a submodule, \
         which could give the reviewer and QA instructions of their own, so osti started no \
         reviewer and {}. An issue that changes them needs a human build: should someone take \
         this by hand?",
        by.commits(),
        draft.left()
    )
}

/// The session that made the commits the reviewer and QA check: the
/// builder, or the fix session in a given round.
#[derive(Clone, Copy)]
enum Builder {
    First,
    Fix(u32),
}

impl Builder {
    fn of(round: u32) -> Self {
        if round == 0 {
            Self::First
        } else {
            Self::Fix(round)
        }
    }

    fn name(self) -> String {
        match self {
            Self::First => "The builder".to_owned(),
            Self::Fix(round) => format!("The fix session in round {round}"),
        }
    }

    fn commits(self) -> String {
        match self {
            Self::First => "The builder's commits".to_owned(),
            Self::Fix(round) => format!("The commits from the fix session in round {round}"),
        }
    }
}

/// The fix rounds an attempt may have, each a fresh builder session.
const FIX_ROUNDS: u32 = 2;

/// The question for a fix round osti could not start for `source`'s findings.
fn not_fixed(source: Option<FindingSource>, draft: &DraftAt) -> String {
    let what = if source == Some(FindingSource::Ci) {
        "CI failing on the draft"
    } else {
        "the reviewer's or QA's findings"
    };
    format!(
        "osti could not start a fix round for {what}, so it {}. The run record on the machine \
         that ran it says why. Should the loop try again, or does the plan need a change?",
        draft.left()
    )
}

/// The question for commits by `by` that change a file under `.github/`.
fn workflows_question(by: Builder, draft: &DraftAt) -> String {
    format!(
        "{} change a file under .github, where CI's workflows live, so the change could pass \
         CI by changing them. osti started no reviewer and {}. An issue that changes them needs \
         a human build: should someone take this by hand?",
        by.commits(),
        draft.left()
    )
}

/// The question for a fix session that made no new commit.
fn no_fix_commit(draft: &DraftAt) -> String {
    format!(
        "The fix session made no new commit, so osti did not run the reviewer and QA again and \
         {}. Its hand-over note in the worktree may say why. Should the loop try again, or does \
         the plan need a change?",
        draft.left()
    )
}

/// What the builder, the reviewer and QA are started with: the osti and
/// agent settings that install the guard, the builder's sandbox, the plan,
/// and the project's brief, checks command and QA notes.
struct Checking<'a> {
    osti: &'a OsStr,
    env: &'a AgentEnv,
    sandbox: &'a SandboxValue,
    plan: &'a str,
    brief: &'a str,
    checks: &'a str,
    qa: Option<&'a str>,
}

/// The attempt's sessions so far, and the prices osti could read.
#[derive(Default)]
struct Spent {
    sessions: Vec<String>,
    priced: BTreeMap<String, f64>,
}

/// How one session ended: what the watch saw, the session's own ids, and
/// why osti may not have stopped it.
struct Ran {
    watched: Watched,
    own: Vec<String>,
    stopped: String,
}

/// How a session left the builder's work at its last commit.
#[derive(Clone, Copy)]
enum Changed {
    Moved,
    Uncommitted,
    ClaudeFiles,
}

impl Changed {
    fn what(self) -> &'static str {
        match self {
            Self::Moved => "left HEAD off the branch's last commit, or moved the branch",
            Self::Uncommitted => "left uncommitted changes in the worktree",
            Self::ClaudeFiles => {
                "left a file git does not track that Claude Code loads as instructions or \
                 settings (a CLAUDE.md, a CLAUDE.local.md or a file under .claude)"
            }
        }
    }

    /// Where the draft stands once it parks, so uncommitted work is kept.
    fn opened(self) -> Opened {
        match self {
            Self::Moved | Self::ClaudeFiles => Opened::Not,
            Self::Uncommitted => Opened::NotUncommitted,
        }
    }
}

/// How the worktree differs from the commit `head` checked out on its
/// branch with nothing uncommitted and no stray file Claude Code would
/// load; `None` when it does not.
fn changed(worktree: &Worktree, head: &str) -> Option<Changed> {
    let branch = format!("refs/heads/{}", worktree.branch);
    if sha_of(&worktree.path, &branch).ok().as_deref() != Some(head) {
        return Some(Changed::Moved);
    }
    changed_at(&worktree.path, head)
}

/// How the checkout at `dir` differs from `head` checked out with nothing
/// uncommitted and no stray file Claude Code would load.
fn changed_at(dir: &Path, head: &str) -> Option<Changed> {
    if sha_of(dir, "HEAD").ok().as_deref() != Some(head) {
        return Some(Changed::Moved);
    }
    if uncommitted(dir, head) {
        return Some(Changed::Uncommitted);
    }
    stray_claude_files(dir).then_some(Changed::ClaudeFiles)
}

/// Moves the worktree's branch back to `head` from where it is now, so a
/// racing writer makes it fail, then resets the index and working tree to
/// `head`; fails unless the worktree is then exactly `head` again.
fn put_back(worktree: &Worktree, head: &str) -> Result<(), String> {
    let dir = &worktree.path;
    let branch = format!("refs/heads/{}", worktree.branch);
    let moved = checked(
        git_untrusted(dir, &["rev-parse", "--verify", "--quiet", &branch]),
        "git rev-parse",
    )?;
    checked(
        git_untrusted(dir, &["update-ref", &branch, head, &moved]),
        "git update-ref",
    )?;
    let settings = plain_settings(dir).ok_or("could not read the worktree's filters")?;
    let reset = plain(dir, &["read-tree", "--reset", "-u", head], &settings).output();
    checked(reset, "git read-tree")?;
    match changed(worktree, head) {
        Some(left) => Err(format!("afterwards it still {}", left.what())),
        None => Ok(()),
    }
}

fn sha_of(dir: &Path, name: &str) -> Result<String, String> {
    let name = format!("{name}^{{commit}}");
    checked(
        git_untrusted(dir, &["rev-parse", "--verify", &name]),
        "git rev-parse",
    )
}

/// The most of the diff a brief holds, in bytes.
fn diff_cap() -> usize {
    debug_number(DIFF_CAP_VAR).map_or(DIFF_CAP, |cap| usize::try_from(cap).unwrap_or(DIFF_CAP))
}

/// The diff from `base` to `head`, read past any diff program or text
/// conversion the session may have configured.
fn diff_of(dir: &Path, base: &str, head: &str) -> Result<String, String> {
    let range = format!("{base}..{head}");
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        &range,
        "--",
    ];
    let out = git_untrusted(dir, &args).map_err(|err| format!("could not run git diff: {err}"))?;
    if !out.status.success() {
        return Err(format!("git diff {range} failed ({})", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether the commits from `base` to `head` change anything under
/// `.github/`, in any case, since a fix could otherwise pass CI by
/// changing the checks.
fn touches_workflows(dir: &Path, base: &str, head: &str) -> Result<bool, String> {
    let range = format!("{base}..{head}");
    let args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--name-only",
        "-z",
        &range,
        "--",
    ];
    let out = git_untrusted(dir, &args).map_err(|err| format!("could not run git diff: {err}"))?;
    if !out.status.success() {
        return Err(format!("git diff {range} failed ({})", out.status));
    }
    Ok(out.stdout.split(|byte| *byte == 0).any(|path| {
        path.get(..8)
            .is_some_and(|start| start.eq_ignore_ascii_case(b".github/"))
    }))
}

impl Log {
    /// Writes a `stage` line for `sessions`; a failed write is only
    /// reported, since the attempt's own lines still price them.
    fn stage(&self, name: &str, sessions: &[String]) {
        let line = stage_line(self.stamp(), self.attempt(sessions), name);
        if let Err(err) = self.write(&[line]) {
            eprintln!("osti loop: {err}");
        }
    }
}

impl ParkIn<'_> {
    /// Starts `command`'s session as `role` and watches it until it
    /// finishes, parks or is stopped, then stops and prices it into
    /// `spent`. A session that cannot start ends the attempt and says how;
    /// the first, the builder's, removes the worktree then, as it holds
    /// nothing yet.
    fn launch(
        &self,
        command: &SessionCommand,
        watch: Watch<'_>,
        role: &str,
        spent: &mut Spent,
    ) -> Result<Ran, String> {
        let (worktree, issue) = (self.worktree, self.log.issue);
        let first = spent.sessions.is_empty();
        let left = || {
            if first {
                unmake(worktree)
            } else {
                format!(
                    "the worktree {} and the branch {} are left as they are",
                    worktree.path.display(),
                    worktree.branch
                )
            }
        };
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        if watch.interrupt.raised() {
            let why = format!("osti loop was stopped before #{issue}'s {role} started");
            return Err(self.ended(
                Outcome::Cancelled,
                sessions,
                priced,
                format!("{why}; {}", left()),
            ));
        }
        let started = now().saturating_sub(debug_number(STARTED_AGO_VAR).unwrap_or(0));
        let watch = Watch { started, ..watch };
        let id = match session::start(command, watch.claude) {
            Ok(id) => id,
            Err(err @ (SessionError::Untrusted { .. } | SessionError::NotProgram { .. })) => {
                let why = format!("{err}; {}", left());
                return Err(self.ended(Outcome::Failed, sessions, priced, why));
            }
            Err(err) if watch.interrupt.raised() => {
                let why = format!("osti loop was stopped: {err}");
                return Err(self.ended(Outcome::Cancelled, sessions, priced, why));
            }
            Err(err) => {
                let why = err.to_string();
                let code = ParkCode::SessionFailed;
                return Err(self.park(code, Opened::Not, None, Some(&why), sessions, priced));
            }
        };
        let mut own = vec![id.as_str().to_owned()];
        let watched = watch.run(&id, &mut own);
        let (stopped, priced) = stop_and_price(&watch, &id, &mut own, watch.worktree);
        spent.sessions.extend(own.iter().cloned());
        spent.priced.extend(priced);
        Ok(Ran {
            watched,
            own,
            stopped,
        })
    }

    /// The hand-over note a builder session `ran` as `role` wrote, once it
    /// finished and osti stopped it; otherwise ends the attempt and says
    /// how. One parked as `waiting` with no commit past `cut` says so.
    fn finished(
        &self,
        ran: &Ran,
        (watch, cut): (Watch<'_>, Option<&str>),
        role: &str,
        spent: &Spent,
    ) -> Result<String, String> {
        let (worktree, issue) = (self.worktree, self.log.issue);
        let (sessions, priced, stopped) = (&spent.sessions, &spent.priced, &ran.stopped);
        let left = format!(
            "the worktree {} and the branch {} are left as they are{stopped}",
            worktree.path.display(),
            worktree.branch
        );
        let said = match &ran.watched {
            Watched::Finished => match read_handover(&worktree.path) {
                Ok(note) if stopped.is_empty() => return Ok(note),
                Ok(_) => self.ended(
                    Outcome::Failed,
                    sessions,
                    priced,
                    format!(
                        "#{issue}'s {role} finished with a hand-over note, but osti {}; {left}",
                        self.at().left()
                    ),
                ),
                Err(err) => {
                    let why = err.to_string();
                    let said = self.park(
                        ParkCode::NoDraft,
                        Opened::Not,
                        None,
                        Some(&why),
                        sessions,
                        priced,
                    );
                    format!("{said}{stopped}")
                }
            },
            Watched::Park(ParkCode::UsageLimit, detail) => {
                let made = role == "builder" && stopped.is_empty();
                let fresh = made
                    && matches!(
                        no_commit(worktree, cut, (watch.dirs, None), None),
                        Some((_, Opened::Not))
                    );
                let said = self.usage_limited(detail.as_deref(), fresh, sessions, priced);
                format!("{said}{stopped}")
            }
            Watched::Park(code, detail) => {
                let watched = (*code, detail.as_deref());
                let cut = cut.filter(|_| stopped.is_empty());
                let said = self.watched(watched, (cut, &ran.own), watch.dirs, sessions, priced);
                format!("{said}{stopped}")
            }
            Watched::Interrupted => self.ended(
                Outcome::Cancelled,
                sessions,
                priced,
                format!("osti loop was stopped while #{issue}'s {role} ran; {left}"),
            ),
        };
        Err(said)
    }

    /// Runs fix round `round` as a fresh builder session in the builder's
    /// worktree, given the plan, every finding in `found` and the change
    /// past `cut`, never an earlier chat, and returns its new hand-over
    /// note once it finished with a new commit.
    fn fix(
        &self,
        round: u32,
        found: &[(u32, FindingSource, String)],
        watch: Watch<'_>,
        checking: &Checking<'_>,
        cut: Option<&str>,
        spent: &mut Spent,
    ) -> Result<String, String> {
        let (log, worktree) = (self.log, self.worktree);
        let branch = format!("refs/heads/{}", worktree.branch);
        let not_fixed = not_fixed(found.last().map(|(_, source, _)| *source), &self.at());
        let not_fixed = not_fixed.as_str();
        let refuse = |asked: &str, why: &str, spent: &Spent| {
            let asked = Some((asked, asked));
            let (sessions, priced) = (&spent.sessions, &spent.priced);
            self.park(
                ParkCode::NoDraft,
                Opened::Not,
                asked,
                Some(why),
                sessions,
                priced,
            )
        };
        let (Some(base), Ok(head)) = (cut, sha_of(&worktree.path, &branch)) else {
            let why = "could not read the builder's first or last commit";
            return Err(refuse(not_fixed, why, spent));
        };
        let diff =
            diff_of(&worktree.path, base, &head).map_err(|why| refuse(not_fixed, &why, spent))?;
        let (diff, was_cut) = capped_diff(&diff, diff_cap());
        let findings: Vec<Finding<'_>> = found
            .iter()
            .map(|(round, source, text)| Finding {
                round: *round,
                source: *source,
                text,
            })
            .collect();
        let brief = fix_brief(&FixInput {
            issue: log.issue,
            round,
            plan: checking.plan,
            project_brief: checking.brief,
            checks: checking.checks,
            findings: &findings,
            diff,
            cut_from: was_cut.then_some(base),
        });
        if watch.interrupt.raised() {
            let why = format!(
                "osti loop was stopped before #{}'s fix session in round {round} started; the \
                 worktree {} and the branch {} are left as they are",
                log.issue,
                worktree.path.display(),
                worktree.branch
            );
            return Err(self.ended(Outcome::Cancelled, &spent.sessions, &spent.priced, why));
        }
        if let Some(said) = self.at_a_limit(round, watch, spent) {
            return Err(said);
        }
        clear_handover(&worktree.path).map_err(|err| refuse(not_fixed, &err.to_string(), spent))?;
        let command = builder_command(checking.sandbox, &brief, &worktree.path, &log.run);
        let ran = self.launch(&command, watch, "fix session", spent)?;
        let note = self.finished(&ran, (watch, Some(head.as_str())), "fix session", spent)?;
        if let Some(said) = unfinished(self, &note, &spent.sessions, &spent.priced) {
            return Err(said);
        }
        log.stage("fixed", &ran.own);
        if sha_of(&worktree.path, &branch).ok().as_deref() == Some(head.as_str()) {
            let why = "the fix session made no new commit";
            let opened = if uncommitted(&worktree.path, &head) {
                Opened::NotUncommitted
            } else {
                Opened::Not
            };
            let asked = no_fix_commit(&self.at());
            let asked = Some((asked.as_str(), asked.as_str()));
            let (sessions, priced) = (&spent.sessions, &spent.priced);
            let code = ParkCode::NoDraft;
            return Err(self.park(code, opened, asked, Some(why), sessions, priced));
        }
        Ok(note)
    }

    /// Parks before fix round `round` when the spend in the record's
    /// window plus this attempt's sessions reached the spend limit, the
    /// run limit osti also checks before each issue, and stops the run
    /// with `spend_cap`. `launch` holds each fix session to the wall clock
    /// limit on its own.
    fn at_a_limit(&self, round: u32, watch: Watch<'_>, spent: &Spent) -> Option<String> {
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        let past = self.spend_reached(watch, spent)?;
        let asked = format!(
            "The loop reached its spend limit before fix round {round}, so osti started no \
             fix session, {} and stopped the run. Should the loop try again once the spend has \
             fallen?",
            self.at().left()
        );
        let why = format!("{past} before fix round {round}");
        let asked = Some((asked.as_str(), asked.as_str()));
        let code = ParkCode::NoDraft;
        let said = self.park(code, Opened::Not, asked, Some(&why), sessions, priced);
        if let Some(End::Parked) = self.log.end.get() {
            self.log.end.set(Some(End::SpendCapped));
        }
        Some(said)
    }

    /// Why the spend in the record's window plus this attempt's sessions
    /// reached the spend limit; `None` when it has not.
    fn spend_reached(&self, watch: Watch<'_>, spent: &Spent) -> Option<String> {
        let limits = watch.limits;
        let read = read_spend(&self.log.path, now(), SPEND_WINDOW_HOURS);
        let this: f64 = spent.priced.values().sum();
        match spend_gate(&read, limits.spend_24h_usd) {
            Ok(usd) if usd + this < limits.spend_24h_usd => None,
            Ok(usd) => Some(format!(
                "the spend of ${:.4} in the last {SPEND_WINDOW_HOURS} hours, this attempt \
                 included, is at or past the ${} limit",
                usd + this,
                limits.spend_24h_usd
            )),
            Err(why) => Some(why.to_string()),
        }
    }

    /// Runs the retro in the builder's worktree once the checks are done,
    /// given the plan, every finding in `found`, the change past `cut` and
    /// `end`, files its loop lessons and returns its product lessons for
    /// the draft. Anything short of a clean retro is said and skipped,
    /// never parked; a retro that changes the work is ignored and the
    /// branch put back at the commit the checkers passed.
    fn retro(
        &self,
        (found, end): (&[(u32, FindingSource, String)], &str),
        watch: Watch<'_>,
        checking: &Checking<'_>,
        cut: Option<&str>,
        spent: &mut Spent,
    ) -> Result<Option<String>, String> {
        let (log, worktree, issue) = (self.log, self.worktree, self.log.issue);
        let skip = |why: &str| {
            eprintln!("osti loop: skipped the retro for #{issue}: {why}");
            Ok(None)
        };
        if let Some(why) = self.spend_reached(watch, spent) {
            return skip(&why);
        }
        let branch = format!("refs/heads/{}", worktree.branch);
        let (Some(base), Ok(head)) = (cut, sha_of(&worktree.path, &branch)) else {
            return skip("could not read the builder's first or last commit");
        };
        if head == base {
            return skip("the branch has no commit to look back on");
        }
        let diff = match diff_of(&worktree.path, base, &head) {
            Ok(diff) => diff,
            Err(why) => return skip(&why),
        };
        let (diff, was_cut) = capped_diff(&diff, diff_cap());
        let findings: Vec<Finding<'_>> = found
            .iter()
            .map(|(round, source, text)| Finding {
                round: *round,
                source: *source,
                text,
            })
            .collect();
        let brief = retro_brief(&RetroInput {
            issue,
            plan: checking.plan,
            findings: &findings,
            diff,
            cut_from: was_cut.then_some(base),
            end,
        });
        for name in [PRODUCT_FILE, LOOP_FILE] {
            if let Err(err) = clear_retro(&worktree.path, name) {
                return skip(&err.to_string());
            }
        }
        let command = builder_command(checking.sandbox, &brief, &worktree.path, &log.run);
        let watch = Watch {
            note: false,
            ..watch
        };
        let ran = self.launch(&command, watch, "retro", spent)?;
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        if let Watched::Interrupted = ran.watched {
            let why = format!("osti loop was stopped while #{issue}'s retro ran");
            return Err(self.ended(Outcome::Cancelled, sessions, priced, why));
        }
        if !ran.stopped.is_empty() {
            let why = format!(
                "#{issue}'s retro ended, but osti {}{}",
                self.at().left(),
                ran.stopped
            );
            return Err(self.ended(Outcome::Failed, sessions, priced, why));
        }
        let parked = if let Watched::Park(code, _) = ran.watched {
            Some(code)
        } else {
            log.stage("retro", &ran.own);
            None
        };
        if let Some(change) = changed(worktree, &head) {
            eprintln!(
                "osti loop: ignored the retro for #{issue}: it {}",
                change.what()
            );
            if let Err(err) = put_back(worktree, &head) {
                let why = format!(
                    "the retro changed the work and osti could not put it back at {head}: {err}"
                );
                let code = ParkCode::NoDraft;
                return Err(self.park(code, Opened::Not, None, Some(&why), sessions, priced));
            }
            return Ok(None);
        }
        if let Some(code) = parked {
            eprintln!(
                "osti loop: ignored the retro for #{issue}: its watch stopped it with {}",
                code.as_str()
            );
            return Ok(None);
        }
        Ok(self.post_lessons())
    }

    /// Files the retro's loop lessons and returns its product lessons for
    /// the draft, posting nothing when either file looks like it holds a
    /// secret.
    fn post_lessons(&self) -> Option<String> {
        let issue = self.log.issue;
        let (product, lessons) = (self.lessons(PRODUCT_FILE), self.lessons(LOOP_FILE));
        let text = |file: Cleaned| match file {
            Cleaned::Text(text) => Some(text),
            Cleaned::Empty | Cleaned::Secret => None,
        };
        if product == Cleaned::Secret || lessons == Cleaned::Secret {
            eprintln!(
                "osti loop: the retro's files for #{issue} look like they hold a secret, so osti \
                 posts nothing from either"
            );
            return None;
        }
        if let Some(text) = text(lessons) {
            self.file_lessons(&text);
        }
        text(product).map(|text| {
            format!(
                "## Retro\n\nThe retro's product lessons, with links and mentions turned \
                 off:\n\n{text}"
            )
        })
    }

    /// The retro's file `name`, cleaned; empty, said on standard error
    /// where it matters, when it is missing or unreadable.
    fn lessons(&self, name: &str) -> Cleaned {
        let issue = self.log.issue;
        match read_retro(&self.worktree.path, name) {
            Ok(raw) => cleaned(&raw),
            Err(HandoverError::Missing(_)) => Cleaned::Empty,
            Err(err) => {
                eprintln!("osti loop: ignored the retro's {name} for #{issue}: {err}");
                Cleaned::Empty
            }
        }
    }

    /// Files the cleaned loop lessons `text` as one issue in Ostinato, as
    /// the agent; a failure is only said.
    fn file_lessons(&self, text: &str) {
        let (project, issue) = (&self.settings.project, self.log.issue);
        let body = format!("{}\n\n{text}", lessons_lead(project, issue));
        let title = format!("--title={}", lessons_title(project, issue));
        let args = [
            "issue",
            "create",
            "--repo",
            LESSONS_REPO,
            &title,
            "--body-file",
            "-",
        ];
        let failed = match self.agent() {
            Err(err) => Some(format!("could not act as the agent: {err}")),
            Ok(agent) => match agent.run(&args, &body) {
                Ok(ran) => ran.failure.map(|status| {
                    format!("gh issue create failed ({status}): {}", ran.stderr.trim())
                }),
                Err(err) => Some(format!("could not run gh issue create: {err}")),
            },
        };
        if let Some(why) = failed {
            eprintln!("osti loop: could not file the loop lessons for #{issue}: {why}");
        }
    }

    /// Runs the reviewer, then QA, on the builder's last commit past `cut`,
    /// ending the attempt unless both leave the work as it was and either
    /// comes back clean or with findings, which it returns with the
    /// checker that found them, beside the commit it checked. A branch with
    /// no commit past `cut` goes on to the draft, which refuses it.
    fn checkers(
        &self,
        note: &str,
        watch: Watch<'_>,
        checking: &Checking<'_>,
        (cut, by): (Option<&str>, Builder),
        spent: &mut Spent,
    ) -> Result<(String, Option<(Checker, String)>), String> {
        let (log, worktree) = (self.log, self.worktree);
        let branch = format!("refs/heads/{}", worktree.branch);
        let head = sha_of(&worktree.path, &branch);
        let refuse = |asked: &str, opened, why: &str, spent: &Spent| {
            let asked = Some((asked, asked));
            self.park(
                ParkCode::NoDraft,
                opened,
                asked,
                Some(why),
                &spent.sessions,
                &spent.priced,
            )
        };
        let (Some(base), Ok(head)) = (cut, head) else {
            let why = "could not read the builder's first or last commit";
            let opened = if uncommitted(&worktree.path, cut.unwrap_or("HEAD")) {
                Opened::NotUncommitted
            } else {
                Opened::Not
            };
            return Err(refuse(&not_checked(&self.at()), opened, why, spent));
        };
        if head == base {
            return Ok((head, None));
        }
        if let Some(change) = changed(worktree, &head) {
            let asked = changed_question(&by.name(), change.what(), &self.at());
            return Err(refuse(&asked, change.opened(), change.what(), spent));
        }
        self.human_change((base, &head), by, spent)?;
        let diff = diff_of(&worktree.path, base, &head)
            .map_err(|why| refuse(&not_checked(&self.at()), Opened::Not, &why, spent))?;
        let (diff, was_cut) = capped_diff(&diff, diff_cap());
        let reviewer = reviewer_brief(&ReviewerInput {
            issue: log.issue,
            plan: checking.plan,
            diff,
            handover: note,
            cut_from: was_cut.then_some(base),
        });
        let run = run_part(note);
        let qa = qa_brief(&QaInput {
            issue: log.issue,
            plan: checking.plan,
            qa: checking.qa,
            run: run.as_deref().unwrap_or(NO_RUN),
        });
        let checkers = [(Checker::Reviewer, &reviewer), (Checker::Qa, &qa)];
        for (checker, _) in checkers {
            clear_leftover(&worktree.check_path(checker))
                .map_err(|why| refuse(&no_copy(&self.at()), Opened::Not, &why, spent))?;
        }
        let done = ready::done_lines(checking.plan);
        for (checker, brief) in checkers {
            let copy = worktree.check_path(checker);
            if let Err(err) = std::fs::create_dir(&copy) {
                let why = format!("could not make the folder {}: {err}", copy.display());
                return Err(refuse(&no_copy(&self.at()), Opened::Not, &why, spent));
            }
            let ran = match self.clone_for(checking, &copy, &head) {
                Ok(sandbox) => self.check(
                    checker,
                    brief,
                    watch,
                    (&sandbox, head.as_str(), done),
                    spent,
                ),
                Err(why) => Err(refuse(&no_copy(&self.at()), Opened::Not, &why, spent)),
            };
            let found = match (ran, remove_copy(&copy)) {
                (Ok(found), Ok(())) => found,
                (Ok(found), Err(why)) => {
                    eprintln!("osti loop: {why}");
                    found
                }
                (Err(said), Ok(())) => return Err(said),
                (Err(said), Err(why)) => return Err(format!("{said}; {why}")),
            };
            if let Some(text) = found {
                return Ok((head, Some((checker, text))));
            }
        }
        Ok((head, None))
    }

    /// Parks with `needs_decision` when the change from `base` to `head`,
    /// exactly what osti would push, touches a file Claude Code loads or
    /// anything under `.github/`, either of which needs a human build.
    fn human_change(
        &self,
        (base, head): (&str, &str),
        by: Builder,
        spent: &Spent,
    ) -> Result<(), String> {
        let dir = &self.worktree.path;
        let (why, asked) = match (
            claude_in_diff(dir, base, head),
            touches_workflows(dir, base, head),
        ) {
            (Ok(false), Ok(false)) => return Ok(()),
            (Ok(true), _) => ("a file Claude Code loads", human_build(by, &self.at())),
            (_, Ok(true)) => (".github", workflows_question(by, &self.at())),
            (Err(why), _) | (_, Err(why)) => {
                let asked = not_checked(&self.at());
                let asked = Some((asked.as_str(), asked.as_str()));
                let (sessions, priced) = (&spent.sessions, &spent.priced);
                let code = ParkCode::NoDraft;
                return Err(self.park(code, Opened::Not, asked, Some(&why), sessions, priced));
            }
        };
        let why = format!("{} change {why}", by.commits());
        let asked = Some((asked.as_str(), asked.as_str()));
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        let code = ParkCode::NeedsDecision;
        Err(self.park(code, Opened::Not, asked, Some(&why), sessions, priced))
    }

    /// Fills `copy`, an empty folder, with a clone of the builder's
    /// repository that shares nothing with it, checked out detached at
    /// `head` and checked to hold it, and installs the guard there as in
    /// the builder's worktree, returning its sandbox.
    fn clone_for(
        &self,
        checking: &Checking<'_>,
        copy: &Path,
        head: &str,
    ) -> Result<SandboxValue, String> {
        let common = common_of(&self.worktree.checkout)?;
        // A file:// clone hashes every object it receives, so a replace ref or a forged object in the builder's git folder never reaches a checker.
        let url = format!("file://{}", common.to_string_lossy().replace('%', "%25"));
        let clone = [
            "clone",
            "--quiet",
            "--no-local",
            "--no-checkout",
            "--",
            &url,
            ".",
        ];
        checked(sealed(copy, &clone).output(), "git clone")?;
        std::fs::write(copy.join(".git").join(CLONE_MARK), "")
            .map_err(|err| format!("could not mark {}: {err}", copy.display()))?;
        let detach = ["checkout", "--quiet", "--detach", head, "--"];
        checked(sealed(copy, &detach).output(), "git checkout")?;
        let at = ["rev-parse", "--verify", "HEAD^{commit}"];
        let made = checked(sealed(copy, &at).output(), "git rev-parse")?;
        if made != head || changed_at(copy, head).is_some() {
            return Err(format!(
                "{} does not hold {head} as committed",
                copy.display()
            ));
        }
        let ready = &self.settings.labels.ready;
        guard(checking.osti, checking.env, copy, ready).map_err(|err| err.to_string())
    }

    /// Runs `checker`'s session from `brief` in the fresh checkout of
    /// `head`, ending the attempt unless it finishes, leaves the work as it
    /// was and comes back clean or with findings, which it returns.
    fn check(
        &self,
        checker: Checker,
        brief: &str,
        watch: Watch<'_>,
        (sandbox, head, done): (&SandboxValue, &str, usize),
        spent: &mut Spent,
    ) -> Result<Option<String>, String> {
        let (log, worktree, issue) = (self.log, self.worktree, self.log.issue);
        let copy = worktree.check_path(checker);
        let command = builder_command(sandbox, brief, &copy, &log.run);
        let watch = Watch {
            note: false,
            worktree: &copy,
            ..watch
        };
        let name = checker.name();
        let ran = self.launch(&command, watch, name, spent)?;
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        let left = format!(
            "the worktree {} and the branch {} are left as they are{}",
            worktree.path.display(),
            worktree.branch,
            ran.stopped
        );
        match ran.watched {
            Watched::Interrupted => {
                let why = format!("osti loop was stopped while #{issue}'s {name} ran; {left}");
                Err(self.ended(Outcome::Cancelled, sessions, priced, why))
            }
            Watched::Park(code, detail) => {
                let watched = (code, detail.as_deref());
                let said = self.watched(watched, (None, &ran.own), watch.dirs, sessions, priced);
                Err(format!("{said}{}", ran.stopped))
            }
            Watched::Finished if !ran.stopped.is_empty() => {
                let why = format!(
                    "#{issue}'s {name} finished, but osti {}; {left}",
                    self.at().left()
                );
                Err(self.ended(Outcome::Failed, sessions, priced, why))
            }
            Watched::Finished => self.verdict(checker, &ran.own, watch.dirs, (head, done), spent),
        }
    }

    /// Reads a finished checker's verdict from its last message, once it
    /// has left the builder's work at `head` as it was: its findings, or
    /// `None` when it came back clean.
    fn verdict(
        &self,
        checker: Checker,
        own: &[String],
        dirs: &ClaudeDirs,
        (head, done): (&str, usize),
        spent: &Spent,
    ) -> Result<Option<String>, String> {
        let (sessions, priced) = (&spent.sessions, &spent.priced);
        let copy = self.worktree.check_path(checker);
        let change = changed(self.worktree, head)
            .map(|change| (change.opened(), change.what()))
            .or_else(|| {
                changed_at(&copy, head).map(|change| match change {
                    Changed::Uncommitted => (Opened::Not, UNCOMMITTED_COPY),
                    _ => (Opened::Not, change.what()),
                })
            });
        if let Some((opened, what)) = change {
            let asked = changed_question(checker.subject(), what, &self.at());
            let asked = Some((asked.as_str(), asked.as_str()));
            return Err(self.park(
                ParkCode::NoDraft,
                opened,
                asked,
                Some(what),
                sessions,
                priced,
            ));
        }
        self.log.stage(checker.stage(), own);
        let said = own
            .last()
            .and_then(|id| said_in(session::final_said, dirs, &copy, id));
        let verdict = read_verdict(checker, said.as_deref(), done);
        if let Checked::Found(text) = verdict {
            return Ok(Some(text));
        }
        let Some(parked) = verdict_question(checker, &verdict, &self.at()) else {
            return Ok(None);
        };
        let why = format!("{} did not come back clean", checker.name());
        let asked = Some((parked.told.as_str(), parked.recorded.as_str()));
        Err(self.park(
            parked.code,
            Opened::Not,
            asked,
            Some(&why),
            sessions,
            priced,
        ))
    }
}

/// The last message of session `id`, run in `dir`, looked for under its
/// path as given and as resolved.
fn last_said_in(dirs: &ClaudeDirs, dir: &Path, id: &str) -> Option<String> {
    said_in(session::last_said, dirs, dir, id)
}

/// What `read` finds in session `id`'s transcript, run in `dir`, looked
/// for under its path as given and as resolved.
fn said_in(
    reader: fn(&ClaudeDirs, &Path, &str) -> Option<String>,
    dirs: &ClaudeDirs,
    dir: &Path,
    id: &str,
) -> Option<String> {
    reader(dirs, dir, id).or_else(|| {
        let real = std::fs::canonicalize(dir).ok()?;
        reader(dirs, &real, id)
    })
}

/// Parks with `no_draft` when the hand-over note lacks a line the builder's
/// brief asks for, saying what it parked with.
fn unfinished(
    park_in: &ParkIn<'_>,
    note: &str,
    sessions: &[String],
    priced: &BTreeMap<String, f64>,
) -> Option<String> {
    let missing = missing_lines(note);
    if missing.is_empty() {
        return None;
    }
    let asked = unfinished_question(&missing, note, &park_in.at());
    Some(park_in.park(
        ParkCode::NoDraft,
        Opened::Not,
        Some((&asked, &asked)),
        Some("the hand-over note is unfinished"),
        sessions,
        priced,
    ))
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
/// local path. A draft that may be open keeps its branch on GitHub, since
/// deleting the branch would close an unreviewed draft.
fn leftovers(worktree: &Worktree, opened: Opened) -> String {
    leftovers_before(worktree, opened, "Before adding the ready label again")
}

/// [`leftovers`], led by `before` in place of re-adding the ready label.
fn leftovers_before(worktree: &Worktree, opened: Opened, before: &str) -> String {
    let folder = worktree
        .path
        .strip_prefix(&worktree.checkout)
        .unwrap_or(&worktree.path)
        .display();
    let branch = &worktree.branch;
    match opened {
        Opened::Draft(pr) => format!(
            "The draft pull request #{pr} is left open for review. {before}, close the draft, delete the branch `{branch}` on GitHub, and remove \
             the worktree `{folder}` and the branch `{branch}` in the checkout, or the next run \
             cannot start."
        ),
        Opened::Unknown => format!(
            "{before}, remove the worktree `{folder}` and the branch \
             `{branch}` in the checkout, or the next run cannot start."
        ),
        Opened::Not | Opened::Fresh => format!(
            "{before}, remove the worktree `{folder}` in the checkout \
             and the branch `{branch}`, there and on GitHub, or the next run cannot start."
        ),
        Opened::NotUncommitted => format!(
            "{} {}",
            uncommitted_work(worktree),
            leftovers_before(worktree, Opened::Not, before)
        ),
    }
}

/// The fixed words for a worktree left holding uncommitted work.
fn uncommitted_work(worktree: &Worktree) -> String {
    let folder = worktree
        .path
        .strip_prefix(&worktree.checkout)
        .unwrap_or(&worktree.path)
        .display();
    format!(
        "The worktree `{folder}` holds uncommitted work: commit or copy it before removing the \
         worktree."
    )
}

/// When a session parked as `waiting` made no commit past `cut`: the
/// issue's question and the record's, which alone quotes its last message
/// beside the watch's `detail`, and where the draft stands; `None` when it
/// committed or git cannot tell.
fn no_commit(
    worktree: &Worktree,
    cut: Option<&str>,
    (dirs, transcript): (&ClaudeDirs, Option<&str>),
    detail: Option<&str>,
) -> Option<(Asked, Opened)> {
    let cut = cut?;
    let branch = format!("refs/heads/{}", worktree.branch);
    let not_cut = format!("^{cut}");
    let counted = git_untrusted(
        &worktree.path,
        &["rev-list", "--count", &not_cut, &branch, "HEAD", "--"],
    )
    .ok()?;
    if !counted.status.success() {
        return None;
    }
    let count: u64 = String::from_utf8(counted.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if count != 0 {
        return None;
    }
    let uncommitted = uncommitted(&worktree.path, cut);
    let said = transcript.and_then(|id| last_said_in(dirs, &worktree.path, id));
    let opened = if uncommitted {
        Opened::NotUncommitted
    } else {
        Opened::Not
    };
    let asked = Asked {
        told: no_commit_question(&worktree.branch, uncommitted),
        recorded: no_commit_record(&worktree.branch, uncommitted, detail, said.as_deref()),
    };
    Some((asked, opened))
}

/// Whether the worktree at `dir` holds work not committed past `cut`:
/// edited tracked files, staged changes or untracked files. It runs no
/// fsmonitor and no filter the session may have configured, and counts a
/// failed read as work, so the owner is told to keep it.
fn uncommitted(dir: &Path, cut: &str) -> bool {
    let Some(settings) = plain_settings(dir) else {
        return true;
    };
    let reads: [&[&str]; 3] = [
        &["diff-files", "--name-only"],
        &["diff-index", "--cached", "--name-only", cut, "--"],
        &["ls-files", "--others", "--exclude-standard"],
    ];
    reads.iter().any(|args| {
        plain(dir, args, &settings).output().map_or(true, |out| {
            !out.status.success() || !out.stdout.trim_ascii().is_empty()
        })
    })
}

/// The settings that keep a git read in `dir` from running a fsmonitor,
/// untracked cache or filter the session may have configured; `None` when
/// its filters cannot be read.
fn plain_settings(dir: &Path) -> Option<Vec<(String, &'static str)>> {
    let mut settings = vec![
        ("core.fsmonitor".to_owned(), "false"),
        ("core.untrackedCache".to_owned(), "false"),
    ];
    let filters = git_untrusted(
        dir,
        &["config", "--name-only", "--get-regexp", r"^filter\."],
    )
    .ok()?;
    let names: BTreeSet<String> = String::from_utf8_lossy(&filters.stdout)
        .lines()
        .filter_map(|key| Some(key.strip_prefix("filter.")?.rsplit_once('.')?.0.to_owned()))
        .collect();
    for name in names {
        for (key, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "false"),
        ] {
            settings.push((format!("filter.{name}.{key}"), value));
        }
    }
    Some(settings)
}

fn plain(dir: &Path, args: &[&str], settings: &[(String, &'static str)]) -> Command {
    let mut command = untrusted(dir, args);
    command.env("GIT_CONFIG_COUNT", settings.len().to_string());
    for (at, (key, value)) in settings.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{at}"), key)
            .env(format!("GIT_CONFIG_VALUE_{at}"), value);
    }
    command
}

// The guard's install writes these two into every worktree (crates/guard/src/install.rs).
const GUARD_FILES: [&str; 2] = [".claude/settings.local.json", ostinato_guard::MARKER];

/// Whether Claude Code loads `path`, relative to the worktree, as its own
/// instructions or settings: a `CLAUDE*.md` file at any depth, or anything
/// in a `.claude` folder, or a `.claude` entry itself. Case is ignored, as
/// macOS opens files.
fn claude_loaded(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let Some(name) = parts.last() else {
        return false;
    };
    let claude_md = name
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("claude"))
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    claude_md
        || parts
            .iter()
            .any(|part| part.eq_ignore_ascii_case(".claude"))
}

/// Whether the worktree at `dir` holds an untracked file, ignored or not,
/// that Claude Code would load, other than the guard's own; a failed read
/// counts as one.
fn stray_claude_files(dir: &Path) -> bool {
    let Some(settings) = plain_settings(dir) else {
        return true;
    };
    let args = [
        "ls-files",
        "--others",
        "-z",
        "--",
        ":(glob,icase)**/claude*.md",
        ":(glob,icase)**/.claude/**",
    ];
    plain(dir, &args, &settings).output().map_or(true, |out| {
        !out.status.success()
            || out
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(String::from_utf8_lossy)
                .any(|path| !GUARD_FILES.contains(&path.as_ref()) && claude_loaded(&path))
    })
}

/// Whether the commits from `base` to `head` add, change or remove a file
/// Claude Code would load, or leave a symbolic link added or changed, which
/// could point a harmless name at one.
fn claude_in_diff(dir: &Path, base: &str, head: &str) -> Result<bool, String> {
    let range = format!("{base}..{head}");
    let args = [
        "diff",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        &range,
        "--",
    ];
    let out = git_untrusted(dir, &args).map_err(|err| format!("could not run git diff: {err}"))?;
    if !out.status.success() {
        return Err(format!("git diff {range} failed ({})", out.status));
    }
    Ok(raw_touches_claude(&out.stdout))
}

/// Whether `git diff --raw -z` output names a file Claude Code would load,
/// gives any path the symbolic link mode 120000 after the change, or
/// touches a submodule: the gitlink mode 160000 or `.gitmodules`.
fn raw_touches_claude(raw: &[u8]) -> bool {
    let mut fields = raw.split(|byte| *byte == 0).filter(|part| !part.is_empty());
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let meta = String::from_utf8_lossy(meta);
        let modes: Vec<&str> = meta.trim_start_matches(':').split(' ').take(2).collect();
        let linked = modes.get(1) == Some(&"120000") || modes.contains(&"160000");
        let path = String::from_utf8_lossy(path);
        if linked || path.eq_ignore_ascii_case(".gitmodules") || claude_loaded(&path) {
            return true;
        }
    }
    false
}

/// osti's question for a park, as the issue is told it and as the run
/// record keeps it.
struct Asked {
    told: String,
    recorded: String,
}

fn head_of(dir: &Path) -> Option<String> {
    let out = git_in(dir, &["rev-parse", "--verify", "HEAD"]).ok()?;
    let sha = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| sha.trim().to_owned())
}

// The draft and the wait for its CI

const NOT_OPENED: &str = "osti could not open the draft pull request for this issue. Should the \
                          loop try again, or will you open it by hand?";

/// The question for a push osti refused or could not make, with the draft at `draft`.
fn not_pushed(draft: &DraftAt) -> String {
    match draft {
        DraftAt::None => NOT_OPENED.to_owned(),
        DraftAt::Open(_) => format!(
            "osti could not push the fix round's commits to the draft pull request, so it {}. \
             Should the loop try again, or will you take it from here?",
            draft.left()
        ),
    }
}

const MAY_BE_OPEN: &str = "osti asked GitHub to open the draft pull request for this issue but \
                           could not read the answer, so a draft may be open. Will you look for \
                           it on GitHub and review it or close it by hand?";

/// What the builder left: the issue's title, its note, and the sessions behind them.
struct Built<'a> {
    title: &'a str,
    note: &'a str,
    sessions: &'a [String],
    priced: &'a BTreeMap<String, f64>,
    /// The retro's product lessons, cleaned, for the draft's description.
    retro: Option<&'a str>,
}

/// Where the draft stands when an attempt ends: not tried, not tried
/// with uncommitted work in the worktree, tried with no number known, or
/// open as this number.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Opened {
    Not,
    /// Not tried, and the attempt left nothing worth keeping.
    Fresh,
    NotUncommitted,
    Unknown,
    Draft(u64),
}

/// The fixed question for a draft whose commits osti could not confirm on GitHub.
fn unconfirmed(pr: u64) -> String {
    format!(
        "osti opened the draft pull request #{pr}, but could not confirm from GitHub that its \
         commits are the ones osti checked and close no issue, so it did not wait for CI. The \
         draft is left open: review it or close it by hand."
    )
}

impl ParkIn<'_> {
    /// Ends the attempt as parked with `code` and osti's fixed question
    /// `asked`, or as cancelled on a signal; once a draft may be open, the
    /// issue is told either way.
    fn stop_or_park(
        &self,
        built: &Built<'_>,
        interrupt: &Interrupt,
        opened: Opened,
        (cause, asked, detail): (impl Into<Cause>, &str, &str),
    ) -> Box<dyn Error> {
        if !interrupt.raised() {
            return self
                .park(
                    cause,
                    opened,
                    Some((asked, asked)),
                    Some(detail),
                    built.sessions,
                    built.priced,
                )
                .into();
        }
        let log = self.log;
        let why = format!(
            "osti loop was stopped while it finished #{}: {detail}",
            log.issue
        );
        let told = match opened {
            Opened::Not | Opened::Fresh | Opened::NotUncommitted => None,
            Opened::Unknown => Some(
                "osti loop was stopped while it opened the draft pull request for this issue, \
                 so a draft may be open. Review it or close it by hand."
                    .to_owned(),
            ),
            Opened::Draft(pr) => Some(format!(
                "osti loop was stopped after it opened the draft pull request #{pr}, so it did \
                 not finish checking it. The draft is left open: review it or close it by hand."
            )),
        };
        let mut untold = Told::default();
        if let Some(told) = told {
            let comment = format!("{told}\n\n{}", leftovers(self.worktree, opened));
            untold = self.tell(Some(&self.settings.labels.needs_owner), &comment);
        }
        let ended = log.ended(Outcome::Cancelled, built.sessions, built.priced, why);
        not_told(&untold, ended).into()
    }

    /// Pushes `checked`, the commit the reviewer and QA checked, opens the
    /// draft as the agent and confirms its commits on GitHub, returning
    /// the agent and the draft's number.
    fn draft(
        &self,
        built: &Built<'_>,
        checked: &str,
        interrupt: &Interrupt,
    ) -> Result<(AgentGh, u64), Box<dyn Error>> {
        let (log, settings) = (self.log, self.settings);
        let park = |opened, code: ParkCode, asked: &str, detail: &str| {
            self.stop_or_park(built, interrupt, opened, (code, asked, detail))
        };
        let no_draft = |opened, whole_run, asked: &str, detail: &str| {
            let cause = Cause {
                code: ParkCode::NoDraft,
                whole_run,
            };
            self.stop_or_park(built, interrupt, opened, (cause, asked, detail))
        };
        let agent = match self.agent() {
            Ok(agent) => agent,
            Err(err) => {
                let why = format!("could not act as the agent: {err}");
                return Err(no_draft(Opened::Not, true, NOT_OPENED, &why));
            }
        };
        if let Err((asked, detail, whole_run)) = self.push_branch(&agent, checked) {
            return Err(no_draft(Opened::Not, whole_run, &asked, &detail));
        }
        let head = checked;
        let branches = Branches {
            base: BASE,
            head: &self.worktree.branch,
        };
        if interrupt.raised() {
            let why = "stopped before the draft opened";
            return Err(park(Opened::Not, ParkCode::NoDraft, NOT_OPENED, why));
        }
        let title = draft_title(log.issue, built.title);
        let body = draft_body_with(built.note, built.retro.unwrap_or_default());
        let draft = match create_draft_pr(&agent, &settings.project, branches, &title, &body) {
            Ok(draft) => draft,
            Err(err) => {
                let why = format!("could not open the draft: {err}");
                return Err(no_draft(Opened::Unknown, true, MAY_BE_OPEN, &why));
            }
        };
        let pr = draft.pr.number;
        let opened = Opened::Draft(pr);
        self.draft.set(Some(pr));
        let event = draft_event(
            &settings.project,
            log.issue,
            &draft.pr,
            log.attempt,
            built.sessions.to_vec(),
        );
        if let Err(err) = log.write(&[Line::new(format_utc(now()), log.run.as_str(), event)]) {
            let asked = format!(
                "osti opened the draft pull request #{pr}, but could not record it, so it did not \
                 wait for CI. The draft is left open: review it or close it by hand."
            );
            let why = format!("osti opened the draft #{pr}, but {err}");
            return Err(park(opened, ParkCode::NeedsDecision, &asked, &why));
        }
        if let Ok(sha) = &draft.head_sha
            && *sha != head
        {
            let why = format!("draft #{pr} is at {sha}, not {head}");
            return Err(park(
                opened,
                ParkCode::NeedsDecision,
                &unconfirmed(pr),
                &why,
            ));
        }
        if let Err(why) = self.github_commits(&agent, pr, head) {
            return Err(park(
                opened,
                ParkCode::NeedsDecision,
                &unconfirmed(pr),
                &why,
            ));
        }
        Ok((agent, pr))
    }

    /// Ends the attempt on what the CI wait found: passed, stopped or parked.
    fn settle(
        &self,
        built: &Built<'_>,
        agent: &AgentGh,
        (pr, head): (u64, &str),
        waited: Result<CiResult, String>,
        interrupt: &Interrupt,
    ) -> CmdResult {
        let opened = Opened::Draft(pr);
        if waited == Ok(CiResult::Passed) {
            let (what, why) = match pr_head_with(agent, &self.settings.project, pr) {
                Ok(now) if now.sha == head => return self.passed(built, pr),
                Ok(now) => (
                    "its branch moved while osti waited",
                    format!("draft #{pr} moved from {head} to {}", now.sha),
                ),
                Err(err) => (
                    "osti could not read its branch again",
                    format!("could not read draft #{pr}'s head again: {err}"),
                ),
            };
            let asked = format!(
                "CI passed on the draft pull request #{pr}, but {what}, so osti did not record \
                 it as done. The draft is left open: review it or close it by hand."
            );
            let parked = (ParkCode::NeedsDecision, asked.as_str(), why.as_str());
            return Err(self.stop_or_park(built, interrupt, opened, parked));
        }
        let (code, why, detail) = ci_park(waited);
        let asked = format!("osti opened the draft pull request #{pr}. {why}");
        Err(self.stop_or_park(built, interrupt, opened, (code, &asked, &detail)))
    }
}

/// The park code, fixed question and detail for a CI wait that did not pass.
fn ci_park(waited: Result<CiResult, String>) -> (ParkCode, &'static str, String) {
    match waited {
        Ok(CiResult::Failed) => (
            ParkCode::FailedRounds,
            "CI failed on its last commit after two fix rounds. Should the plan change, or \
                 should someone take this by hand?",
            "CI failed".to_owned(),
        ),
        Ok(CiResult::NoRequiredChecks) => (
            ParkCode::NeedsDecision,
            "main requires no checks the agent can read, so nothing can say it passed. \
                 Should main require the project's checks?",
            "main requires no checks".to_owned(),
        ),
        Ok(_) => (
            ParkCode::Waiting,
            "CI had not finished on its last commit when osti stopped waiting. Should the \
                 loop try again, or will you take it from here?",
            "CI did not finish in time".to_owned(),
        ),
        Err(err) => (
            ParkCode::Waiting,
            "osti could not read CI on its last commit. Should the loop try again, or will \
                 you take it from here?",
            err,
        ),
    }
}

impl ParkIn<'_> {
    /// Checks the builder's local branch past main is still at `checked`,
    /// the commit the reviewer and QA checked, and pushes exactly that
    /// commit to GitHub as the agent, or says why not. Nothing is pushed
    /// for an empty branch, a commit that would close an issue, or a branch
    /// GitHub already holds at another commit. The flag says the failure
    /// would meet every later issue too: git or GitHub, not the builder's
    /// branch.
    fn push_branch(&self, agent: &AgentGh, head: &str) -> Result<(), (String, String, bool)> {
        let (checkout, branch) = (self.checkout, &self.worktree.branch);
        let unreadable = |why: String| (not_pushed(&self.at()), why, true);
        let builders = |why: String| (not_pushed(&self.at()), why, false);
        let git = |args: &[&str], what: &str| checked(git_untrusted(checkout, args), what);
        let shallow =
            git(&["rev-parse", "--is-shallow-repository"], "git rev-parse").map_err(unreadable)?;
        if shallow != "false" {
            return Err(unreadable(format!(
                "the checkout is shallow ({shallow}), so its history cannot be read whole"
            )));
        }
        let sha = |name: &str| {
            git(
                &["rev-parse", "--verify", &format!("{name}^{{commit}}")],
                "git rev-parse",
            )
            .map_err(unreadable)
        };
        let local = sha(&format!("refs/heads/{branch}")).map_err(|(_, why, _)| builders(why))?;
        if local != head {
            return Err(moved(branch, &local, head, &self.at()));
        }
        // The session can write this repo's refs, so main is fetched afresh by full name.
        let base_ref = format!("refs/remotes/origin/{BASE}");
        git(
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "origin",
                &format!("+refs/heads/{BASE}:{base_ref}"),
            ],
            "git fetch",
        )
        .map_err(unreadable)?;
        let base = sha(&base_ref)?;
        let range = format!("{base}..{local}");
        let log =
            git(&["log", "-z", "--format=%H%x00%B", &range], "git log").map_err(unreadable)?;
        let commits = commits(&log).map_err(builders)?;
        if commits.is_empty() {
            let asked = format!(
                "The builder finished with a hand-over note but made no commits on `{branch}`, \
                 so osti opened no draft. Should the loop try again, or does the plan need a \
                 change?"
            );
            return Err((asked, format!("{range} holds no commits"), false));
        }
        let closing = short_shas(&closing_commits(&commits));
        if !closing.is_empty() {
            let asked = format!(
                "The builder's commits {closing} on `{branch}` hold a closing keyword before an \
                 issue reference, which would close that issue on merge, so osti opened no \
                 draft. Should the loop try again, or will you reword them by hand?"
            );
            return Err((
                asked,
                format!("commits {closing} would close an issue"),
                false,
            ));
        }
        self.push_ff(agent, None, head)
    }

    /// Fast-forwards the branch on GitHub from `expected`, the commit osti
    /// pushed last or none, to exactly `head`, as the agent, never
    /// forcing, and only while the local branch is still at `head`, so
    /// a program left running cannot move what is pushed. The commits past
    /// `expected` must be its descendants with no merge and close no issue.
    /// GitHub already at `head` needs no push.
    fn push_ff(
        &self,
        agent: &AgentGh,
        expected: Option<&str>,
        head: &str,
    ) -> Result<(), (String, String, bool)> {
        let (checkout, branch) = (self.checkout, &self.worktree.branch);
        let unreadable = |why: String| (not_pushed(&self.at()), why, true);
        let git = |args: &[&str], what: &str| checked(git_untrusted(checkout, args), what);
        let wanted = format!("refs/heads/{branch}");
        let on_github = || -> Result<Option<String>, (String, String, bool)> {
            let remote =
                git(&["ls-remote", "origin", &wanted], "git ls-remote").map_err(unreadable)?;
            Ok(remote
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(_, name)| name.trim() == wanted)
                .map(|(sha, _)| sha.trim().to_owned()))
        };
        let remote = on_github()?;
        let local = git(
            &["rev-parse", "--verify", &format!("{wanted}^{{commit}}")],
            "git rev-parse",
        )
        .map_err(|why| (not_pushed(&self.at()), why, false))?;
        if local != head {
            return Err(moved(branch, &local, head, &self.at()));
        }
        let now = remote.as_deref().unwrap_or("nothing");
        if remote.as_deref() != expected && remote.as_deref() != Some(head) {
            let asked = format!(
                "`{branch}` on GitHub is at another commit than the one osti last checked or \
                 pushed, so osti pushed nothing and {}. Should the loop try again, or will you \
                 look at the branch by hand?",
                self.at().left()
            );
            return Err((asked, format!("origin's {branch} is at {now}"), false));
        }
        if let Some(pushed) = expected {
            self.fix_commits(pushed, head)?;
        }
        if remote.as_deref() != Some(head) {
            self.push(agent, head)?;
        }
        match on_github()? {
            Some(found) if found == head => Ok(()),
            found => Err(unreadable(format!(
                "origin's {branch} is at {}, not {head}, after the push",
                found.as_deref().unwrap_or("nothing")
            ))),
        }
    }

    /// Checks the commits from `pushed` to `head` are fix commits made
    /// on top of it: `head` descends from `pushed`, with no merge
    /// between, and none would close an issue.
    fn fix_commits(&self, pushed: &str, head: &str) -> Result<(), (String, String, bool)> {
        let (checkout, branch) = (self.checkout, &self.worktree.branch);
        let refused = |why: String| (not_pushed(&self.at()), why, false);
        let git = |args: &[&str], what: &str| checked(git_untrusted(checkout, args), what);
        let range = format!("{pushed}..{head}");
        let ancestor = git_untrusted(checkout, &["merge-base", "--is-ancestor", pushed, head])
            .map_err(|err| refused(format!("could not run git merge-base: {err}")))?;
        let merges = git(
            &["rev-list", "--min-parents=2", &range, "--"],
            "git rev-list",
        )
        .map_err(refused)?;
        if !ancestor.status.success() || !merges.is_empty() {
            return Err(refused(format!(
                "{head} is not a plain descendant of {pushed}"
            )));
        }
        let log = git(&["log", "-z", "--format=%H%x00%B", &range], "git log").map_err(refused)?;
        let commits = commits(&log).map_err(refused)?;
        if commits.is_empty() {
            return Err(refused(format!("{range} holds no commits")));
        }
        let closing = short_shas(&closing_commits(&commits));
        if !closing.is_empty() {
            let asked = format!(
                "The fix commits {closing} on `{branch}` hold a closing keyword before an issue \
                 reference, which would close that issue on merge, so osti pushed nothing and \
                 {}. Should the loop try again, or will you reword them by hand?",
                self.at().left()
            );
            return Err((
                asked,
                format!("commits {closing} would close an issue"),
                false,
            ));
        }
        Ok(())
    }

    /// Reads the draft's commits from GitHub until it shows `head`, with a
    /// few short tries, since GitHub may lag just after a push.
    fn github_caught_up(
        &self,
        agent: &AgentGh,
        pr: u64,
        head: &str,
        interrupt: &Interrupt,
    ) -> Result<(), String> {
        let mut tries = 1;
        loop {
            match self.github_commits(agent, pr, head) {
                Err(_) if tries < PUSH_LAG_TRIES && !interrupt.raised() => {
                    tries += 1;
                    pause(interrupt, Duration::from_secs(PUSH_LAG_SECS));
                }
                done => return done,
            }
        }
    }

    /// Pushes `local` to the builder's branch on GitHub as the agent; any
    /// failure would meet every later issue too.
    fn push(&self, agent: &AgentGh, local: &str) -> Result<(), (String, String, bool)> {
        let branch = &self.worktree.branch;
        let url = format!("https://github.com/{}.git", self.settings.project);
        let objects =
            objects_of(self.checkout).map_err(|why| (not_pushed(&self.at()), why, true))?;
        let failed = match agent.push(self.git, &objects, &url, (local, branch)) {
            Ok(ran) => ran
                .failure
                .map(|status| format!("git push failed ({status}): {}", ran.stderr.trim())),
            Err(err) => Some(format!("could not run git push: {err}")),
        };
        if let Some(why) = failed {
            let asked = format!(
                "osti could not push the builder's last commit to `{branch}` on GitHub, so it \
                 {}. Should the loop try again?",
                self.at().left()
            );
            return Err((asked, why, true));
        }
        Ok(())
    }

    /// Reads the draft's own commits from GitHub as the agent: the head
    /// must be `head` before and after the pages are read, and the commits
    /// must all be listed, include `head`, and close no issue.
    fn github_commits(&self, agent: &AgentGh, pr: u64, head: &str) -> Result<(), String> {
        let project = &self.settings.project;
        let read_head = || {
            let now = pr_head_with(agent, project, pr)
                .map_err(|err| format!("could not read draft #{pr}'s head: {err}"))?;
            if now.sha == head {
                Ok(now)
            } else {
                Err(format!("draft #{pr} is at {}, not {head}", now.sha))
            }
        };
        let before = read_head()?;
        let listed = pr_commits_with(agent, project, pr)
            .map_err(|err| format!("could not read draft #{pr}'s commits: {err}"))?;
        let after = read_head()?;
        let count = u64::try_from(listed.len()).unwrap_or(u64::MAX);
        let has_head = listed.iter().any(|commit| commit.sha == head);
        if count != before.commits || count != after.commits || !has_head {
            return Err(format!(
                "draft #{pr} lists {count} commits, with {head} among them: {has_head}, but holds {}",
                before.commits
            ));
        }
        let commits: Vec<Commit> = listed
            .into_iter()
            .map(|commit| Commit {
                sha: commit.sha,
                message: commit.message,
            })
            .collect();
        let closing = short_shas(&closing_commits(&commits));
        if !closing.is_empty() {
            return Err(format!(
                "draft #{pr}'s commits {closing} on GitHub would close an issue"
            ));
        }
        Ok(())
    }

    /// Reads the draft's checks on `sha` until CI answers, the limit, or a signal.
    fn wait(&self, agent: &AgentGh, sha: &str, interrupt: &Interrupt) -> Result<CiResult, String> {
        let every = ci_secs(CI_POLL_VAR, CI_POLL_SECS).max(Duration::from_secs(1));
        let limit = ci_secs(CI_LIMIT_VAR, CI_LIMIT_SECS);
        let clock = Stoppable {
            start: Instant::now(),
            interrupt,
        };
        wait_for_ci(&clock, limit, every, || {
            if interrupt.raised() {
                return Err("osti loop was stopped".to_owned());
            }
            commit_checks(agent, &self.settings.project, BASE, sha, true)
                .map_err(|err| err.to_string())
        })
        .map_err(|err| err.to_string())
    }

    fn passed(&self, built: &Built<'_>, pr: u64) -> CmdResult {
        let log = self.log;
        let written = log.write(&[attempt_ended(
            log.stamp(),
            log.attempt(built.sessions),
            Outcome::Draft,
            built.priced,
        )]);
        if let Err(err) = written {
            log.end.set(Some(End::Failed));
            return Err(err.into());
        }
        log.end.set(Some(End::Draft));
        eprintln!(
            "osti loop: {}'s draft pull request #{pr} passed CI; the worktree {} and the branch \
             {} stay for the owner",
            log.item,
            self.worktree.path.display(),
            self.worktree.branch
        );
        Ok(ExitCode::SUCCESS)
    }
}

/// How many times, and how many seconds apart, osti reads a draft's
/// commits after a fix push before GitHub's answer counts.
const PUSH_LAG_TRIES: u32 = 4;
const PUSH_LAG_SECS: u64 = 5;

/// The refusal for a local branch at `local` once osti checked `head`.
fn moved(branch: &str, local: &str, head: &str, draft: &DraftAt) -> (String, String, bool) {
    let asked = format!(
        "`{branch}` moved after the reviewer and QA checked it, so osti pushed nothing and {}. \
         Should the loop try again, or will you look at the branch by hand?",
        draft.left()
    );
    (asked, format!("{branch} is at {local}, not {head}"), false)
}

/// The commits' short shas, joined with commas.
fn short_shas(commits: &[&Commit]) -> String {
    commits
        .iter()
        .map(|commit| commit.sha.get(..12).unwrap_or(&commit.sha))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The commits in `git log -z --format=%H%x00%B`'s output. Anything in
/// place of a sha that is not 40 hex digits, such as a message holding a
/// NUL, makes the whole output unreadable.
fn commits(log: &str) -> Result<Vec<Commit>, String> {
    let mut parts = log.split('\0').peekable();
    let mut commits = Vec::new();
    while let Some(sha) = parts.next() {
        let sha = sha.trim();
        if sha.is_empty() && parts.peek().is_none() {
            break;
        }
        if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("git log gave something other than a full sha where one belongs".into());
        }
        let message = parts
            .next()
            .ok_or_else(|| format!("git log gave no message for {sha}"))?;
        commits.push(Commit {
            sha: sha.to_owned(),
            message: message.to_owned(),
        });
    }
    Ok(commits)
}

fn ci_secs(var: &str, default: i64) -> Duration {
    Duration::from_secs(debug_number(var).unwrap_or(default).unsigned_abs())
}

/// The CI wait's clock, whose pause ends early on a signal.
struct Stoppable<'a> {
    start: Instant,
    interrupt: &'a Interrupt,
}

impl Clock for Stoppable<'_> {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&self, every: Duration) {
        pause(self.interrupt, every);
    }
}

/// The run's record: one file per project, this run's name in it, and
/// whether `run_started` is written, which waits for the first issue that
/// gets as far as the spend limit.
struct RunLog {
    path: PathBuf,
    run: String,
    started: Cell<bool>,
}

impl RunLog {
    fn open(project: &str) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            path: record_path(&records_dir()?, project)?,
            run: format!("r-{}-{}", now(), std::process::id()),
            started: Cell::new(false),
        })
    }

    fn begin(&self, project: &str, limits: &Limits) -> Result<(), String> {
        if !self.started.get() {
            self.write(&[run_started(self.stamp(), project, limits)])?;
            self.started.set(true);
        }
        Ok(())
    }

    fn stamp(&self) -> Stamp<'_> {
        Stamp {
            at: now(),
            run: &self.run,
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

    /// Writes `run_ended` once the run has started, and returns `result`
    /// with any write failure added.
    fn end(&self, attempts: u32, stop: Option<Stop>, result: CmdResult) -> CmdResult {
        if !self.started.get() {
            return result;
        }
        let Err(err) = self.write(&[run_ended(self.stamp(), attempts, stop)]) else {
            return result;
        };
        match result {
            Ok(_) => Err(err.into()),
            Err(said) => Err(format!("{said}; {err}").into()),
        }
    }
}

/// How an attempt ended, for the run to go on or stop: a draft, a park,
/// a park whose cause would meet every later issue too, no attempt at all
/// (a leftover worktree), or a failure or a signal.
#[derive(Clone, Copy)]
enum End {
    Draft,
    Parked,
    Halted(ParkCode),
    SpendCapped,
    NoAttempt,
    Failed,
}

struct Log {
    path: PathBuf,
    run: String,
    issue: u64,
    item: String,
    url: String,
    attempt: u32,
    picked: Cell<bool>,
    end: Cell<Option<End>>,
}

impl Log {
    fn open(project: &str, issue: u64, record: &RunLog) -> Result<Self, Box<dyn Error>> {
        let path = record.path.clone();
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
            run: record.run.clone(),
            issue,
            item,
            url: format!("https://github.com/{project}/issues/{issue}"),
            attempt,
            picked: Cell::new(false),
            end: Cell::new(None),
        })
    }

    fn pick(&self) -> Result<(), String> {
        self.write(&[picked(self.stamp(), self.attempt(&[]))])?;
        self.picked.set(true);
        Ok(())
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

    /// Marks a park as one that ends the run, with its code.
    fn halt(&self, code: ParkCode) {
        if let Some(End::Parked) = self.end.get() {
            self.end.set(Some(End::Halted(code)));
        }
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
        self.end.set(Some(End::Failed));
        let lines = [attempt_ended(
            self.stamp(),
            self.attempt(sessions),
            outcome,
            priced,
        )];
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
    gh: &'a Pinned,
    git: &'a Pinned,
    checkout: &'a Path,
    worktree: &'a Worktree,
    /// `--issue N`: a leftover worktree is told on the issue, not skipped quietly.
    one: bool,
    /// The draft osti opened, once it has: a later park leaves it open.
    draft: Cell<Option<u64>>,
}

impl ParkIn<'_> {
    // Error text holds local paths and child output, so the public comment gets only fixed words.
    /// `asked`, when given, is osti's own question as the issue is told
    /// it, in fixed words, and as the record keeps it; the two replace the
    /// code's. `opened` is where the draft stands.
    fn park(
        &self,
        cause: impl Into<Cause>,
        opened: Opened,
        asked: Option<(&str, &str)>,
        detail: Option<&str>,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
    ) -> String {
        let log = self.log;
        let Cause { code, whole_run } = cause.into();
        log.end.set(Some(End::Parked));
        if whole_run || code.ends_run() {
            log.halt(code);
        }
        let mut lines = park_lines(log.stamp(), log.attempt(sessions), code, detail, priced);
        let (open, at) = (self.draft.get(), self.at());
        let recorded =
            asked.map_or_else(|| code.question(detail, &at), |(_, kept)| kept.to_owned());
        for line in &mut lines {
            if let Event::Parked { question, .. } = &mut line.event {
                question.clone_from(&recorded);
            }
        }
        let asked = asked.map_or_else(|| code.question(None, &at), |(told, _)| told.to_owned());
        let (before, label) = if code.keeps_ready() {
            ("Before the next run", None)
        } else {
            (
                "Before adding the ready label again",
                Some(self.settings.labels.needs_owner.as_str()),
            )
        };
        let left = |opened| leftovers_before(self.worktree, opened, before);
        let left = match (open, opened) {
            (Some(pr), Opened::NotUncommitted) => format!(
                "{} {}",
                uncommitted_work(self.worktree),
                left(Opened::Draft(pr))
            ),
            (Some(pr), _) => left(Opened::Draft(pr)),
            (None, _) => left(opened),
        };
        let cleared =
            (open.is_none() && opened == Opened::Fresh).then(|| unmake_all(self.worktree));
        let question = match &cleared {
            Some((true, _)) => asked,
            _ => format!("{asked}\n\n{left}"),
        };
        let untold = self.tell(label, &question);
        if !untold.reached {
            for line in &mut lines {
                if matches!(line.event, Event::Parked { .. }) {
                    *line = line.clone().with_extra(unannounced());
                }
            }
        }
        let problems = log.write(&lines).err();
        if problems.is_some() {
            log.end.set(Some(End::Failed));
        }
        let mut said = if code == ParkCode::NoWorktree {
            format!("{} parked with {}", log.item, code.as_str())
        } else if let Some((_, removed)) = cleared {
            format!("{} parked with {}; {removed}", log.item, code.as_str())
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
        not_told(&untold, said)
    }

    /// Parks a session the watch stopped with `code`; one parked as
    /// `waiting` with no commit past `cut` gets the question that says so.
    fn watched(
        &self,
        (code, detail): (ParkCode, Option<&str>),
        (cut, own): (Option<&str>, &[String]),
        dirs: &ClaudeDirs,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
    ) -> String {
        if code == ParkCode::UsageLimit {
            return self.usage_limited(detail, false, sessions, priced);
        }
        let transcript = (dirs, own.first().map(String::as_str));
        let (asked, opened) = (code == ParkCode::Waiting)
            .then(|| no_commit(self.worktree, cut, transcript, detail))
            .flatten()
            .map_or((None, Opened::Not), |(asked, opened)| (Some(asked), opened));
        let asked = asked
            .as_ref()
            .map(|asked| (asked.told.as_str(), asked.recorded.as_str()));
        self.park(code, opened, asked, detail, sessions, priced)
    }

    /// Parks a session Claude's usage limit stopped, asking `asked`. Only a
    /// `fresh` attempt, whose first builder made nothing and was stopped,
    /// loses its worktree and branch; any other keeps them for the owner.
    fn usage_limited(
        &self,
        asked: Option<&str>,
        fresh: bool,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
    ) -> String {
        let opened = if fresh {
            Opened::Fresh
        } else if uncommitted(&self.worktree.path, "HEAD") {
            Opened::NotUncommitted
        } else {
            Opened::Not
        };
        let asked = asked.map(|asked| (asked, asked));
        self.park(ParkCode::UsageLimit, opened, asked, None, sessions, priced)
    }

    /// A worktree or branch left by an earlier attempt: no attempt starts,
    /// and under `--issue N` the issue says what to remove. A bare run
    /// skips it quietly, since an open draft awaiting review leaves one
    /// and every run would say so again.
    fn left_over(&self, err: &WorktreeError) -> String {
        let log = self.log;
        let comment = format!(
            "osti found the worktree or the branch of an earlier attempt at this issue, so it \
             did not start. {}",
            leftovers(self.worktree, Opened::Not)
        );
        let said = format!(
            "{err}, left by an earlier attempt at #{}; remove the worktree {} and the branch {} \
             before trying again",
            log.issue,
            self.worktree.path.display(),
            self.worktree.branch
        );
        log.end.set(Some(End::NoAttempt));
        if !self.one {
            return said;
        }
        let untold = self.tell(None, &comment);
        not_told(&untold, said)
    }

    /// The pinned gh as the agent, each call run from a new private folder
    /// in [`ostinato_guard::AGENT_WORKDIR`], which no session may read.
    fn agent(&self) -> Result<AgentGh, String> {
        agent_as(self.security, self.gh, self.settings)
    }

    /// Where the draft stands: open at its address once osti opened it.
    fn at(&self) -> DraftAt {
        self.draft.get().map_or(DraftAt::None, |pr| {
            DraftAt::Open(format!(
                "https://github.com/{}/pull/{pr}",
                self.settings.project
            ))
        })
    }

    /// Ends the attempt with `outcome` on a stop or a failure; once the
    /// draft is open, the issue is told it is left open first, as
    /// [`Self::stop_or_park`] does.
    fn ended(
        &self,
        outcome: Outcome,
        sessions: &[String],
        priced: &BTreeMap<String, f64>,
        why: String,
    ) -> String {
        let Some(pr) = self.draft.get() else {
            return self.log.ended(outcome, sessions, priced, why);
        };
        let how = if matches!(outcome, Outcome::Cancelled) {
            "osti loop was stopped after it opened"
        } else {
            "A session failed after osti opened"
        };
        let comment = format!(
            "{how} the draft pull request #{pr}, so it did not finish checking it. The draft is \
             left open: review it or close it by hand.\n\n{}",
            leftovers(self.worktree, Opened::Draft(pr))
        );
        let untold = self.tell(Some(&self.settings.labels.needs_owner), &comment);
        not_told(&untold, self.log.ended(outcome, sessions, priced, why))
    }

    /// Adds `label`, if any, and posts `comment` as the agent; says what failed.
    fn tell(&self, label: Option<&str>, comment: &str) -> Told {
        let mut problems = Vec::new();
        let mut reached = false;
        let issue = IssueRef::new(&self.settings.project, self.log.issue);
        match self.agent() {
            Err(err) => problems.push(format!("could not act as the agent: {err}")),
            Ok(agent) => {
                if let Some(label) = label
                    && let Err(err) = add_label_with(&agent, &issue, label)
                {
                    problems.push(format!("could not add the {label} label: {err}"));
                }
                match comment_with(&agent, &issue, comment) {
                    Ok(()) => reached = true,
                    Err(err) => problems.push(format!("could not post the comment: {err}")),
                }
            }
        }
        Told { problems, reached }
    }
}

/// The `parked` line's extra field for a park the issue does not show.
fn unannounced() -> Map<String, Value> {
    let mut extra = Map::new();
    extra.insert("unannounced".to_owned(), Value::String("true".to_owned()));
    extra
}

/// What telling the owner on the issue managed: `reached` once the comment posted.
struct Told {
    problems: Vec<String>,
    reached: bool,
}

impl Default for Told {
    fn default() -> Self {
        Self {
            problems: Vec::new(),
            reached: true,
        }
    }
}

/// `said`, led by a one-line warning naming what failed when telling the owner did.
fn not_told(told: &Told, said: String) -> String {
    if told.problems.is_empty() {
        return said;
    }
    let failed = told
        .problems
        .iter()
        .map(|problem| {
            problem
                .lines()
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("; ");
    if told.reached {
        format!("the comment reached the owner, but {failed}\n{said}")
    } else {
        format!("the owner has not been told: {failed}\n{said}")
    }
}

enum Watched {
    Finished,
    Park(ParkCode, Option<String>),
    Interrupted,
}

/// What a session is watched against; `note` says it finishes only once
/// the hand-over note is written, as the builder does.
#[derive(Clone, Copy)]
struct Watch<'a> {
    claude: &'a Path,
    worktree: &'a Path,
    dirs: &'a ClaudeDirs,
    limits: &'a Limits,
    started: i64,
    interrupt: &'a Interrupt,
    every: Duration,
    note: bool,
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
            let ended = match look.said {
                Ok(Verdict::Running) => {
                    misses = 0;
                    None
                }
                Ok(Verdict::Finished) if self.note => return Watched::Finished,
                Ok(Verdict::Finished) => Some(Watched::Finished),
                Ok(Verdict::Park(code)) => Some(Watched::Park(code, look.waiting_for)),
                Err((code, why)) => {
                    misses += 1;
                    (misses > POLL_ERRORS_TOLERATED).then_some(Watched::Park(code, Some(why)))
                }
            };
            if let Some(ended) = ended {
                return self.limited(sessions).unwrap_or(ended);
            }
        }
    }

    /// A `usage_limit` park, with its question, when Claude's usage limit
    /// stopped the session; checked whenever the session stops, before
    /// what its state says.
    fn limited(&self, sessions: &[String]) -> Option<Watched> {
        let id = sessions.first()?;
        let limit = session::usage_limit(self.dirs, self.worktree, id)?;
        let asked = usage_limit_question(limit.resets_at);
        Some(Watched::Park(ParkCode::UsageLimit, Some(asked)))
    }

    fn pause(&self) {
        pause(self.interrupt, self.every);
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
            SessionState::NoProcess => Some((ParkCode::NoProcess, "has no process".to_owned())),
            SessionState::Unknown => Some((
                ParkCode::Waiting,
                format!("is in a state osti does not know ({})", listed.reported),
            )),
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
        let hand_over =
            if !self.note || self.worktree.join(HANDOVER_FILE).symlink_metadata().is_ok() {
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

/// Waits for `every`, or until a signal is caught.
fn pause(interrupt: &Interrupt, every: Duration) {
    let until = Instant::now() + every;
    while !interrupt.raised() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(200)));
    }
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
                 itself, not a script or shell shim in front of it (docs/loop.md in the \
                 Ostinato repository, First run)"
            )
        })?;
    session::check_program(&path).map_err(|err| format!("{CLAUDE_VAR}: {err}"))?;
    Ok(path)
}

/// The pinned gh as the agent, each call run from a new private folder
/// in [`ostinato_guard::AGENT_WORKDIR`], which no session may read.
fn agent_as(
    security: &Path,
    gh: &Pinned,
    settings: &ostinato_project::Settings,
) -> Result<AgentGh, String> {
    let token = &settings.agent_token;
    let home = ostinato_guard::home_folder().ok_or("HOME is not set")?;
    let workdir = ostinato_guard::agent_workdir(&home)?;
    agent_gh(
        security,
        (&token.keychain_service, &token.keychain_account),
        Duration::from_secs(30),
        (gh, &workdir),
    )
    .map_err(|err| err.to_string())
}

/// Closes the issues whose loop pull request merged, and refuses `issue`
/// if it was one of them, without a comment, as its closing said why.
fn reaped(
    gh: &OsStr,
    agent: (&Path, &Pinned),
    settings: &ostinato_project::Settings,
    issue: u64,
) -> Result<(), String> {
    if reap_merged(gh, agent, settings).contains(&issue) {
        return Err(format!(
            "#{issue} is not ready: its loop pull request merged, so osti closed it"
        ));
    }
    Ok(())
}

/// Closes, as the agent, each open issue whose loop pull request merged,
/// once its ready and in-flight labels are off, and gives the issues it
/// closed. A failure is said and the run carries on: the ready check
/// refuses such an issue anyway, and the next run tries again.
fn reap_merged(
    gh: &OsStr,
    (security, agent): (&Path, &Pinned),
    settings: &ostinato_project::Settings,
) -> Vec<u64> {
    let mut closed = Vec::new();
    let Some((owner, name)) = settings.project.split_once('/') else {
        return closed;
    };
    let read = [
        "api".to_owned(),
        "graphql".to_owned(),
        "-f".to_owned(),
        format!("query={REAP_QUERY}"),
        "-f".to_owned(),
        format!("owner={owner}"),
        "-f".to_owned(),
        format!("name={name}"),
        "-f".to_owned(),
        format!("base={BASE}"),
    ];
    let read: Vec<&str> = read.iter().map(String::as_str).collect();
    let found = answer(gh, &read, "the merged loop pull requests")
        .and_then(|json| reap::merged(&json, &settings.agent, &settings.owner));
    let found = match found {
        Ok(found) if found.is_empty() => return closed,
        Ok(found) => found,
        Err(why) => {
            eprintln!("osti loop: could not look for merged loop pull requests: {why}");
            return closed;
        }
    };
    let agent = match agent_as(security, agent, settings) {
        Ok(agent) => agent,
        Err(why) => {
            eprintln!(
                "osti loop: could not close the issues whose loop pull request merged: {why}"
            );
            return closed;
        }
    };
    let labels = [
        settings.labels.ready.as_str(),
        settings.labels.in_flight.as_str(),
    ];
    'issues: for merged in &found {
        let at = IssueRef::new(&settings.project, merged.issue);
        for label in merged.carried(&labels) {
            if let Err(err) = remove_label_with(&agent, &at, label) {
                eprintln!(
                    "osti loop: could not take the {label} label off #{}, so it stays open: {err}",
                    merged.issue
                );
                continue 'issues;
            }
        }
        if let Err(err) = close_with(&agent, &at, &merged.comment()) {
            eprintln!(
                "osti loop: could not close #{}, whose loop pull request #{} merged: {err}",
                merged.issue, merged.pr
            );
            continue;
        }
        eprintln!(
            "osti loop: closed #{}, whose loop pull request #{} merged",
            merged.issue, merged.pr
        );
        closed.push(merged.issue);
    }
    closed
}

/// The issue's plan text and title, once it is ready by every rule; a
/// refusal is said once on the issue, as the agent.
fn trusted_plan(
    (gh, (security, agent)): (&OsStr, (&Path, &Pinned)),
    settings: &ostinato_project::Settings,
    issue: u64,
) -> Result<(String, String), Unready> {
    let (owner, name) = settings
        .project
        .split_once('/')
        .ok_or_else(|| Unready::Unread(format!("{:?} is not owner/repo", settings.project)))?;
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
        "-f".to_owned(),
        format!("head={}", branch_for(issue)),
        "-f".to_owned(),
        format!("base={BASE}"),
    ];
    let read: Vec<&str> = read.iter().map(String::as_str).collect();
    let unread = |why| Unready::Unread(format!("could not read the issue's plan text: {why}"));
    let json = answer(gh, &read, "the issue's plan text").map_err(Unready::Unread)?;
    let (plan, title, facts) = issue_facts(&json).map_err(unread)?;
    if plan.is_empty() {
        return Err(Unready::Refused(
            "GitHub gave nothing for the issue's plan text".into(),
        ));
    }
    let mut extra = ready::extra(&json, &settings.project).map_err(unread)?;
    extra.merged =
        reap::merged_for(&json, &settings.agent, &settings.owner, issue).map_err(unread)?;
    let rules = Rules::of(settings);
    let failed = ready::check(&facts, &plan, &extra, &rules);
    if !failed.is_empty() {
        let said = ready::said(issue, &failed);
        let told = match ready::tell(&facts, &failed, &extra, &rules) {
            Tell::Silent => String::new(),
            Tell::AlreadySaid => "; the issue already says so".to_owned(),
            Tell::Post(text) => agent_as(security, agent, settings)
                .and_then(|agent| {
                    let at = IssueRef::new(&settings.project, issue);
                    comment_with(&agent, &at, &text).map_err(|err| err.to_string())
                })
                .map_or_else(
                    |err| format!("; could not say so on the issue: {err}"),
                    |()| "; osti said so on the issue".to_owned(),
                ),
        };
        return Err(Unready::Refused(format!("{said}{told}")));
    }
    Ok((plan, title))
}

fn issue_facts(json: &str) -> Result<(String, String, IssueFacts), String> {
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
    let whole = |path: &str, what: &str| -> Result<&Vec<Value>, String> {
        let list = nodes(&format!("{path}/nodes"))?;
        let total = issue
            .pointer(&format!("{path}/totalCount"))
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("GitHub's answer has no {path}/totalCount"))?;
        if u64::try_from(list.len()).map_err(|err| err.to_string())? < total {
            return Err(format!(
                "GitHub gave {} of the issue's {total} {what}; the rest cannot be checked",
                list.len()
            ));
        }
        Ok(list)
    };
    let edits = whole("/userContentEdits", "edits")?;
    let mut renamed = Vec::new();
    let mut labelled = Vec::new();
    for n in whole("/timelineItems", "label and title events")? {
        match n.pointer("/__typename").and_then(Value::as_str) {
            Some("RenamedTitleEvent") => {
                text(n, "/currentTitle")?;
                renamed.push(act(n, "/actor/login")?);
            }
            Some("LabeledEvent") => labelled.push(Labelled {
                label: Some(text(n, "/label/name")?),
                by: maybe(n, "/actor/login"),
                at: maybe(n, "/createdAt"),
            }),
            Some(other) => {
                return Err(format!(
                    "GitHub gave a {other} among the label and title events"
                ));
            }
            None => return Err("GitHub gave a label or title event with no __typename".into()),
        }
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
        labels: whole("/labels", "labels")?
            .iter()
            .map(|n| text(n, "/name"))
            .collect::<Result<_, _>>()?,
        renamed,
        labelled,
    };
    Ok((
        text(issue, "/body")?.trim().to_owned(),
        text(issue, "/title")?,
        facts,
    ))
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
    unmake_all(worktree).1
}

/// [`unmake`], first saying whether both the worktree and the branch went.
fn unmake_all(worktree: &Worktree) -> (bool, String) {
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
    let said = match (&folder, &deleted) {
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
    };
    (folder.is_ok() && deleted.is_ok(), said)
}

/// The file osti leaves in a checker's clone's git folder, so a leftover
/// clone can be told from a folder someone else put there.
const CLONE_MARK: &str = "ostinato-checker";

/// Removes the checker's clone `copy`, which osti made, without
/// following a link.
fn remove_copy(copy: &Path) -> Result<(), String> {
    let removed = match std::fs::symlink_metadata(copy) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(copy),
        _ => std::fs::remove_file(copy),
    };
    removed.map_err(|err| {
        format!(
            "could not remove the checker's clone {}: {err}",
            copy.display()
        )
    })
}

/// Removes a checker's clone that an earlier attempt left at `copy`, and
/// refuses anything else there.
fn clear_leftover(copy: &Path) -> Result<(), String> {
    let real_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    match std::fs::symlink_metadata(copy) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_)
            if real_dir(copy)
                && real_dir(&copy.join(".git"))
                && std::fs::symlink_metadata(copy.join(".git").join(CLONE_MARK))
                    .is_ok_and(|meta| meta.is_file()) =>
        {
            remove_copy(copy)
        }
        _ => Err(format!("the folder {} is already there", copy.display())),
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

/// The objects folder of the repository `checkout` belongs to.
fn objects_of(checkout: &Path) -> Result<PathBuf, String> {
    Ok(common_of(checkout)?.join("objects"))
}

/// The git folder the repository `checkout` belongs to shares with its
/// worktrees.
fn common_of(checkout: &Path) -> Result<PathBuf, String> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = checked(git_untrusted(checkout, &args), "git rev-parse")?;
    Ok(PathBuf::from(common.trim()))
}

/// git in a checker's clone `dir`, or cloning into it, as
/// [`untrusted`] runs it, with no hook, fsmonitor or filter, and without
/// the owner's global or system config or a repository above `dir`.
fn sealed(dir: &Path, args: &[&str]) -> Command {
    let settings = [
        ("core.hooksPath".to_owned(), "/dev/null"),
        ("core.fsmonitor".to_owned(), "false"),
    ];
    let mut command = plain(dir, args, &settings);
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir));
    command
}

/// The gh and git osti runs as the agent, pinned from `PATH`.
fn agent_programs() -> Result<(Pinned, Pinned), String> {
    let path = std::env::var_os("PATH");
    let pin = |name: &str| {
        Pinned::find(name, path.as_deref())
            .map_err(|err| format!("{name}, which osti runs as the agent: {err}"))
    };
    Ok((pin("gh")?, pin("git")?))
}

// The GitHub commit list is the real gate; reading past local replace refs, grafts and commit graphs is extra protection.
pub(crate) fn git_untrusted(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    untrusted(dir, args).output()
}

fn untrusted(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .arg("--no-replace-objects")
        .args(["-c", "core.commitGraph=false"])
        .args(args)
        .stdin(Stdio::null());
    clear_git_vars(&mut command);
    command
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null");
    command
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
    fn claude_files_are_found_at_any_depth_and_in_any_case() {
        for loaded in [
            "CLAUDE.md",
            "a/b/CLAUDE.local.md",
            "claude.md",
            "docs/CLAUDE-x.md",
            "docs/Claude.MD",
            ".claude/agents/x.md",
            ".Claude/settings.json",
            "sub/.claude/skills/a/SKILL.md",
            ".claude/worktrees/x/",
            ".claude",
            "sub/.Claude",
        ] {
            assert!(claude_loaded(loaded), "{loaded}");
        }
        for plain in ["src/claude.rs", "CLAUDE", "notes.md", "my.claude/x"] {
            assert!(!claude_loaded(plain), "{plain}");
        }
    }

    #[test]
    fn a_raw_diff_with_a_link_or_a_claude_file_touches_claude() {
        let entry = |old: &str, new: &str, path: &str| {
            format!(":{old} {new} {0} {0} M\0{path}\0", "0".repeat(40))
        };
        let plain = entry("100644", "100644", "src/a.rs");
        assert!(!raw_touches_claude(plain.as_bytes()));
        for touched in [
            entry("000000", "120000", "docs/notes"),
            entry("100644", "120000", "src/a.rs"),
            entry("000000", "120000", ".claude"),
            entry("100644", "000000", "CLAUDE.md"),
            entry("000000", "160000", "vendor/lib"),
            entry("160000", "000000", "vendor/lib"),
            entry("100644", "100644", ".GitModules"),
        ] {
            let raw = format!("{plain}{touched}");
            assert!(raw_touches_claude(raw.as_bytes()), "{touched}");
        }
    }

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
    fn a_message_leads_with_the_owner_not_told_only_when_telling_failed() {
        assert_eq!(not_told(&Told::default(), "parked".to_owned()), "parked");
        let untold = Told {
            problems: vec!["a".to_owned(), "b".to_owned()],
            reached: false,
        };
        let said = not_told(&untold, "parked".to_owned());
        assert_eq!(said, "the owner has not been told: a; b\nparked");
    }

    #[test]
    fn a_label_only_failure_gets_the_weaker_warning() {
        let unlabelled = Told {
            problems: vec!["could not add the label".to_owned()],
            reached: true,
        };
        let said = not_told(&unlabelled, "parked".to_owned());
        assert_eq!(
            said,
            "the comment reached the owner, but could not add the label\nparked"
        );
    }

    #[test]
    fn a_multi_line_failure_keeps_the_warning_on_one_line() {
        let untold = Told {
            problems: vec!["gh: no\n  such repo\n".to_owned()],
            reached: false,
        };
        let said = not_told(&untold, "parked".to_owned());
        assert_eq!(
            said,
            "the owner has not been told: gh: no such repo\nparked"
        );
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
