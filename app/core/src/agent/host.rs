//! The agent host: routes the sidecar's messages to the stores, answers its ops and tool calls,
//! starts jobs (two at a time) and keeps the icon's state. Owns no process: the caller starts the
//! sidecar and hands it in as a `Link`, so tests drive the host with the protocol fixtures.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::blocks::{OpError, Registry};
use super::browser_app::BrowserApp;
use super::dashboard::{self, Actor};
use super::protocol::{FromSidecar, HistoryTurn, LessonHint, ToSidecar};
use super::{approvals, history, jobs, lessons, save, session_files, steps, threads, tools};
use crate::ipc::agent::{
    AgentEvent, AgentStateBadge, AgentStatus, DashboardOp, ElementInfo, PageInfo, Shortcut,
    StepDecision,
};
use serde_json::Value;

/// Where the host sends messages to the running sidecar.
pub trait Link: Send {
    fn send(&mut self, msg: &ToSidecar) -> anyhow::Result<()>;
}

/// The longest log line (and request summary) kept.
pub const MAX_LOG_CHARS: usize = 2000;
/// The largest approval detail, in bytes (the sidecar's MAX_DETAIL). The detail is the panel's only full
/// copy of the action, so it is never cut: one past this is refused (VB t8-core-89c7f55 D1).
pub const MAX_DETAIL_BYTES: usize = 20 * 1024;

/// t6-31 (decision 70): what a job stopped at its own ceiling asks.
/// The job's actual spend, so a stop after a Continue says $4.00, $6.00 and so on.
pub fn ceiling_ask(spent: f64) -> String {
    format!("This job has used ${spent:.2}. Continue?")
}

/// t6-32 (decision 71): what a job stopped by Stop all says.
pub const STOPPED_ALL: &str = "Stopped: you pressed Stop all.";

/// vb-b4-M1: the error code a late tool call or dashboard op of an ended job gets back.
const JOB_ENDED: &str = "job_ended";
/// vb-hunt-a-H2: what a run says when the user cancels its repeating job.
pub const STOPPED_SCHEDULE: &str = "Stopped: you cancelled its repeating job.";

/// vb-b4-M2: what a job stopped by its share of the money says while it waits for more.
pub const SHARE_PAUSED: &str =
    "Paused: other jobs are using what is left of today's spending. It goes on when they finish.";

/// d195: what a job says when the user stops it (its own Stop, e.g. while it isn't responding).
pub const STOPPED_BY_USER: &str = "Stopped: you stopped this job.";

/// d186 (a-H1 limit): the core's own ask for a job stopped mid-action (its tool, and its id's start
/// before the unfinished call's id), and what a no to it says.
pub const RESUME_TOOL: &str = "resume_after_stop";
const RESUME_ASK: &str = "resume-";
pub const RESUME_DECLINED: &str =
    "Stopped: you said no to going on after Tellwright stopped in the middle of an action.";

/// t6-32: what a job stopped at the daily spend cap says.
pub fn cap_message(cap: f64) -> String {
    format!(
        "Today's agent spending reached your ${cap:.2} cap. Raise it on the Agent page, or it resets at midnight."
    )
}

pub struct Host {
    conn: Connection,
    notes: PathBuf,
    reg: &'static Registry,
    /// The API key's text, only to scrub it from anything stored or shown.
    secret: Option<String>,
    link: Option<Box<dyn Link>>,
    /// Jobs the running sidecar knows (sent since it started).
    live: HashSet<String>,
    /// Why the agent can't run, in plain words.
    error: Option<String>,
    /// t6-30: a woken run (work mode off): one job at a time, queued runs only.
    woken: bool,
    /// vb-t6-31-M2: the day history was last pruned (startup, then once a day).
    pruned_on: Option<chrono::NaiveDate>,
    /// vc-hunt-H6: the folder the sidecar keeps its files in (`<data>/agent`), so a job that ends
    /// without the sidecar's own end-of-job step leaves nothing there. None: no files (tests).
    data: Option<PathBuf>,
    /// vb-hunt-a-M3: each live job's run budget and its cost when it got it, so a job starting
    /// meanwhile gets only what the others can't still spend.
    grants: HashMap<String, (f64, f64)>,
    /// vb-a12 L1: the lessons each job was sent with; it may replace those and its own.
    given: HashMap<String, HashSet<i64>>,
    /// d186 (a-H1 limit): the jobs found running when the host opened, checked for an unfinished
    /// call once the data folder is known (`with_data`).
    left_running: Vec<String>,
    /// d195: each live job's last sign of life (any sidecar message about it, its start, or the
    /// user's answer to its ask).
    life: HashMap<String, DateTime<Utc>>,
    /// d195: the jobs the panel was last told are not responding.
    silent_told: Vec<String>,
    /// vb-b4-L1 (b): jobs whose session the sidecar couldn't keep at a spending limit (`NotKept`,
    /// just before their error): they can't continue.
    not_kept: HashSet<String>,
    /// vb-b4-L2 (b): work mode is on and a new sidecar starts once the old one has gone.
    starting: bool,
    /// vb-b4-L1 (a): what couldn't be saved or deleted, not yet told (`take_lost`).
    lost: std::cell::RefCell<Vec<(String, String)>>,
    /// BrowserOS on this PC, shared with work mode's start of it.
    browser: Arc<BrowserApp>,
}

/// vb-b4-L1 (a): the write-failed notice's words for the agent's failures.
const PAUSE_LOST: &str = "The agent's running jobs weren't saved to go on later";
const PARK_LOST: &str = "A scheduled run's jobs weren't put back to wait for work mode";
const FILES_LOST: &str = "An ended agent job's saved files weren't all deleted";

/// d195: a running job the sidecar says nothing about for this long is Not responding. Nothing
/// fails on it; the panel offers Stop.
pub const SILENT_AFTER: chrono::Duration = chrono::Duration::minutes(3);

/// The jobs marked running.
fn running_ids(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT id FROM agent_jobs WHERE status = ?1 ORDER BY created_at, rowid")
        .and_then(|mut s| {
            s.query_map([jobs::status::RUNNING], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap_or_default()
}

/// The longest job text, in characters, typed or spoken (d194). It fits Haiku 5.5's 100K-token
/// prompt with the system prompt, the tools, room for history and an output reserve, even at one
/// token a character. The voice agent checks it before sending and keeps the words to copy; the
/// panel's ask box (app/ui/src/agent/jobLimit.ts) holds the same number.
pub const MAX_JOB_CHARS: usize = 16_000;

/// A new id for a job (`j`) or a chat (`c`): the time and a counter, so two made in one millisecond differ.
fn new_id(prefix: &str, now: DateTime<Utc>) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{prefix}{}-{}",
        now.timestamp_millis(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// vc-t6-26-L2: the BrowserOS tools that act on one element of the page, the fields that name one,
/// and the page-script tools (which never do), as the sidecar's target.ts has them.
const ELEMENT_TOOLS: [&str; 12] = [
    "act",
    "click",
    "fill",
    "type",
    "select",
    "select_option",
    "fill_form",
    "upload_file",
    "drag",
    "hover",
    "check",
    "uncheck",
];

/// A chat message's or a reply's words: trimmed, not empty, within the limit of one message.
fn message(text: &str) -> anyhow::Result<&str> {
    let text = text.trim();
    anyhow::ensure!(!text.is_empty(), "say what the agent should do");
    anyhow::ensure!(
        text.chars().count() <= MAX_JOB_CHARS,
        "a message is at most 16,000 characters"
    );
    Ok(text)
}
const REF_KEYS: [&str; 4] = ["ref", "element", "uid", "sourceElement"];
const SCRIPT_TOOLS: [&str; 3] = ["evaluate", "evaluate_script", "run"];

/// vc-t6-26-L2: whether a call acts on one element of the page (target.ts's isElementAction, page
/// scripts aside).
fn acts_on_an_element(tool: &str, input: &Value) -> bool {
    let Some(name) = tool.strip_prefix("mcp__browseros__") else {
        return false;
    };
    if SCRIPT_TOOLS.contains(&name) {
        return false;
    }
    ELEMENT_TOOLS.contains(&name)
        || REF_KEYS.iter().any(|k| match &input[*k] {
            Value::String(s) => !s.trim().is_empty(),
            Value::Number(n) => n.as_f64().is_some_and(|f| f.fract() == 0.0),
            _ => false,
        })
}

impl Host {
    pub fn new(conn: Connection, notes: PathBuf, secret: Option<String>) -> Host {
        let left_running = running_ids(&conn);
        // vb-hunt-a-H1: jobs left running by a Quit, a kill or a crash run nowhere now: they are saved
        // to resume, as work mode off saves them, so they don't hold both slots forever.
        let lost = match jobs::pause_all(&conn) {
            Ok(_) => Vec::new(),
            Err(e) => {
                log::error!("agent: saving jobs left running failed: {e}");
                vec![(PAUSE_LOST.to_string(), format!("{e:#}"))]
            }
        };
        Host {
            conn,
            notes,
            reg: Registry::current(),
            secret: secret.filter(|s| !s.is_empty()),
            link: None,
            live: HashSet::new(),
            error: None,
            woken: false,
            pruned_on: None,
            data: None,
            grants: HashMap::new(),
            given: HashMap::new(),
            left_running,
            life: HashMap::new(),
            silent_told: Vec::new(),
            not_kept: HashSet::new(),
            starting: false,
            lost: std::cell::RefCell::new(lost),
            browser: Arc::new(BrowserApp::system()),
        }
    }

    /// The PC's browser, as the app's other users of it see it.
    pub fn set_browser(&mut self, browser: Arc<BrowserApp>) {
        self.browser = browser;
    }

    /// vc-hunt-H6: the data folder the sidecar runs in (its `--data`).
    pub fn with_data(mut self, data: &Path) -> Host {
        self.data = Some(data.to_path_buf());
        // d186 (a-H1 limit): a job the app left mid-action asks before it goes on.
        let left = std::mem::take(&mut self.left_running);
        // d206: a cancelled schedule's run left running ends now, without the ask.
        self.end_cancelled_runs(true, Utc::now());
        self.hold_unsure(&left, Utc::now());
        self
    }

    /// d186 (a-H1 limit): of `ids` (jobs that were running when their sidecar stopped), each whose
    /// saved session ends on a call with no result (a message sent, a form submitted, a file changed:
    /// nobody can tell whether it happened) waits on an ask instead of resuming by itself. A yes
    /// resumes it; a no ends it. The ask is named for that call, so the same stop asks once.
    fn hold_unsure(&mut self, ids: &[String], now: DateTime<Utc>) -> Vec<AgentEvent> {
        let Some(data) = self.data.clone() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for job in ids {
            // Ended meanwhile (d206: a cancelled schedule's run ends at the pause): nothing to ask.
            if !jobs::is_active(&self.conn, job) {
                continue;
            }
            let session = jobs::state(&self.conn, job)
                .ok()
                .flatten()
                .and_then(|(_, s)| s);
            let Some(call) = session.and_then(|s| session_files::unfinished_call(&data, &s)) else {
                continue;
            };
            let tool = call
                .tool
                .rsplit("__")
                .next()
                .unwrap_or(&call.tool)
                .to_string();
            let detail = serde_json::to_string_pretty(&call.input)
                .ok()
                .map(|d| steps::capped(&self.unkeyed(&d), MAX_DETAIL_BYTES));
            let req = approvals::NewRequest {
                id: format!("{RESUME_ASK}{}", call.id),
                job: job.clone(),
                tool: RESUME_TOOL.into(),
                input: serde_json::json!({"tool": call.tool, "tool_use_id": call.id}),
                summary: self.scrub(&format!(
                    "go on, though Tellwright stopped while it was using {tool}: that may or may not \
                     have happened, and going on may do it again"
                )),
                detail,
                element: None,
                element_unknown: false,
                page: None,
                risky: true,
                action: None,
                code: None,
                rule: Some("stopped mid-action".into()),
            };
            let asked = steps::StepIn {
                kind: "approval".into(),
                title: req.summary.clone(),
                input: req.detail.clone(),
                status: Some("waiting".into()),
                decided: Some(StepDecision {
                    auto: false,
                    rule: req.rule.clone().unwrap_or_default(),
                }),
                request_id: Some(req.id.clone()),
                ..Default::default()
            };
            match self.store_ask(job, &req, now) {
                Ok(approvals::Opened::Shown) => {
                    events.extend(self.step_event(job, &asked, now));
                    events.push(AgentEvent::Request { id: req.id });
                }
                Ok(approvals::Opened::Held) => {
                    events.extend(self.step_event(job, &asked, now));
                }
                Ok(approvals::Opened::Duplicate { answered: None }) => {}
                // Already answered yes for this very call: it goes on (a no ended the job).
                Ok(approvals::Opened::Duplicate { answered: Some(_) }) => {}
                Err(e) => {
                    // Fail closed: never resumed without the ask.
                    log::error!("agent: storing the ask for a job stopped mid-action failed: {e}");
                    if let Err(e) = self.end_unasked(job, now) {
                        log::error!("agent: ending a job stopped mid-action failed: {e}");
                    }
                    self.drop_job_files(job);
                }
            }
        }
        events
    }

    /// vb-b4-M3: an unsure job's ask and its waiting status are stored together or not at all, so a
    /// busy db never leaves an ask open on a paused job (take_startable skips those too).
    fn store_ask(
        &self,
        job: &str,
        req: &approvals::NewRequest,
        now: DateTime<Utc>,
    ) -> anyhow::Result<approvals::Opened> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let opened = approvals::open(&tx, req, now)?;
        // Already answered yes for this very call: it goes on (a no ended the job).
        if !matches!(opened, approvals::Opened::Duplicate { answered: Some(_) }) {
            jobs::set_status(&tx, job, jobs::status::WAITING)?;
        }
        tx.commit()?;
        Ok(opened)
    }

    /// Fail closed when that ask can't be stored: the job ends as an error, in one write.
    fn end_unasked(&self, job: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        jobs::set_status(&tx, job, jobs::status::ERROR)?;
        jobs::end(
            &tx,
            job,
            "Tellwright stopped in the middle of an action and couldn't ask you about \
             going on, so the job was stopped.",
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// t6-30: a woken run (work mode off) runs one queued run at a time; work mode, the usual number,
    /// and resumes paused jobs. B4b: the change can start jobs, or end queued ones at today's cap, so it
    /// returns the State that leaves, for the caller to emit.
    #[must_use = "the State it returns tells the icon what the change started or ended"]
    pub fn set_one_at_a_time(&mut self, one: bool) -> Vec<AgentEvent> {
        self.woken = one;
        self.pump(Utc::now());
        vec![self.state_event()]
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The icon's state now.
    pub fn state(&self) -> AgentStateBadge {
        // Waiting comes from the requests; the badge is the one shared number (vc-t6-31fe-L6), with
        // its parts for the tooltip (Q5).
        let parts = jobs::badge_parts(&self.conn);
        let asks = parts.asks;
        let badge = parts.total();
        let (state, detail) = match (&self.link, &self.error) {
            (None, Some(why)) => (AgentStatus::Error, Some(why.clone())),
            // vb-b4-L2 (b): ready for a job, queued until the new sidecar is up.
            (None, None) if self.starting => (AgentStatus::Idle, None),
            (None, None) => (AgentStatus::Off, None),
            (Some(_), _) if asks > 0 => (AgentStatus::Waiting, None),
            (Some(_), _) => {
                let running: i64 = self
                    .conn
                    .query_row(
                        "SELECT count(*) FROM agent_jobs WHERE status = ?1",
                        [jobs::status::RUNNING],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                (
                    if running > 0 {
                        AgentStatus::Busy
                    } else {
                        AgentStatus::Idle
                    },
                    None,
                )
            }
        };
        AgentStateBadge {
            state,
            badge,
            detail,
            parts,
        }
    }

    fn state_event(&self) -> AgentEvent {
        AgentEvent::State(self.state())
    }

    /// Work mode on, the sidecar running: catch up schedules, resend answers given while it was
    /// off, and start jobs.
    pub fn started(&mut self, link: Box<dyn Link>, now: DateTime<Utc>) -> Vec<AgentEvent> {
        self.link = Some(link);
        self.starting = false;
        self.live.clear();
        self.life.clear();
        self.silent_told.clear();
        self.grants.clear();
        self.error = None;
        // vb-hunt-a-H1: a new sidecar runs nothing yet, so no job is still running; d186: one left
        // mid-action asks first.
        let running = running_ids(&self.conn);
        // d206: a cancelled schedule's run ends at this pause instead.
        let mut events = self.end_cancelled_runs(true, now);
        events.extend(self.hold_unsure(&running, now));
        if let Err(e) = jobs::pause_all(&self.conn) {
            self.note_lost(PAUSE_LOST, e);
        }
        if let Err(e) = jobs::queue_due(&self.conn, now) {
            self.store_log("-", &format!("schedules: {e}"), now);
        }
        for (request_id, allow, job) in self.answered_while_off() {
            self.send(&ToSidecar::Approval { request_id, allow });
            let _ = jobs::set_status(&self.conn, &job, jobs::status::PAUSED);
        }
        self.pump(now);
        events.push(self.state_event());
        events
    }

    /// Waiting jobs whose requests are all answered: the latest answer of each.
    fn answered_while_off(&self) -> Vec<(String, bool, String)> {
        let rows = self
            .conn
            .prepare(
                "SELECT a.id, a.allow, a.job FROM approvals a JOIN agent_jobs j ON j.id = a.job
                 WHERE j.status = ?1 AND a.answered_at IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM approvals b WHERE b.job = a.job AND b.answered_at IS NULL)
                   AND a.answered_at = (SELECT max(c.answered_at) FROM approvals c WHERE c.job = a.job)",
            )
            .and_then(|mut s| {
                s.query_map([jobs::status::WAITING], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            });
        rows.unwrap_or_default()
    }

    /// vb-b4-L1 (a): what couldn't be saved or deleted since the last call, in the user's words with
    /// its cause, for the write-failed notice (`AgentState` raises it).
    pub fn take_lost(&mut self) -> Vec<(String, String)> {
        self.lost.take()
    }

    /// vb-b4-L1 (a): logs a failure and keeps it for the write-failed notice.
    fn note_lost(&self, what: &str, cause: impl std::fmt::Display) {
        let cause = format!("{cause:#}");
        log::error!("agent: {what}: {cause}");
        self.lost.borrow_mut().push((what.to_string(), cause));
    }

    /// vb-b4-L2 (b): work mode is on and a new sidecar starts once the old one has gone.
    pub fn set_starting(&mut self, on: bool) {
        self.starting = on;
    }

    /// Work mode on, but the sidecar can't start (`why` is shown on the icon).
    /// vb-hunt-a-H1: also when it died: its running jobs are saved to resume at the next start.
    pub fn failed(&mut self, why: &str) -> Vec<AgentEvent> {
        let running = running_ids(&self.conn);
        self.starting = false;
        self.link = None;
        self.live.clear();
        self.life.clear();
        self.silent_told.clear();
        self.grants.clear();
        // d206: a cancelled schedule's run ends at this pause. d186 (a-H1 limit): a job it left
        // mid-action asks before it goes on.
        let mut events = self.end_cancelled_runs(true, Utc::now());
        events.extend(self.hold_unsure(&running, Utc::now()));
        if let Err(e) = jobs::pause_all(&self.conn) {
            self.note_lost(PAUSE_LOST, e);
        }
        self.error = Some(why.to_string());
        events.push(self.state_event());
        events
    }

    /// t6-30: a woken run ends (its cap, or its sidecar gone). vb-b4-H1 (d186 item 1): a job it
    /// left mid-action asks before it goes on, first; then the jobs it was running are parked
    /// (vc-t6-30-M1), so one that never got going doesn't wake the agent again. The caller then
    /// stops the process (`stopped`).
    pub fn park_woken(&mut self, now: DateTime<Utc>) -> Vec<AgentEvent> {
        let running = running_ids(&self.conn);
        // d206: a cancelled schedule's run ends at this pause.
        let mut events = self.end_cancelled_runs(true, now);
        events.extend(self.hold_unsure(&running, now));
        if let Err(e) = jobs::park_running(&self.conn) {
            self.note_lost(PARK_LOST, e);
        }
        events
    }

    /// Work mode off: running jobs are saved to resume later. The caller then stops the process.
    pub fn stopped(&mut self) -> Vec<AgentEvent> {
        let running = running_ids(&self.conn);
        self.starting = false;
        // d206: a cancelled schedule's run ends at this pause. vb-b4-L3: while the stopping sidecar
        // still has it, so it is told to end it and its files aren't deleted under it.
        let mut events = self.end_cancelled_runs(true, Utc::now());
        self.link = None;
        self.live.clear();
        self.life.clear();
        self.silent_told.clear();
        self.grants.clear();
        // d186 (a-H1 limit): a job stopped mid-action asks before it goes on.
        events.extend(self.hold_unsure(&running, Utc::now()));
        if let Err(e) = jobs::pause_all(&self.conn) {
            self.note_lost(PAUSE_LOST, e);
        }
        self.error = None;
        events.push(self.state_event());
        events
    }

    /// vb-b4-M1: a job that exists and has ended (done, failed, stopped, cancelled, declined). A
    /// job id the store doesn't know isn't "ended" here.
    fn ended(&self, job: &str) -> bool {
        jobs::exists(&self.conn, job).unwrap_or(false) && !jobs::is_active(&self.conn, job)
    }

    /// vc-hunt-H6: deletes what a job left in the sidecar's folders, for a job that ended without the
    /// sidecar's own end-of-job step. Never for a job the running sidecar still has.
    fn drop_files(&self, job: &str, session: Option<&str>) {
        let Some(data) = &self.data else {
            return;
        };
        if self.live.contains(job) {
            return;
        }
        if !session_files::drop_job(data, job, session) {
            self.note_lost(
                FILES_LOST,
                format!("some of job {job}'s files couldn't be deleted yet"),
            );
        }
    }

    /// vb-b4-L3: marks the saved session of `job`, which the sidecar still has, for deletion at the
    /// sidecar's next start (main.ts `forgetDir`).
    fn forget_session(&self, job: &str) {
        let Some(data) = &self.data else {
            return;
        };
        let session = jobs::state(&self.conn, job)
            .ok()
            .flatten()
            .and_then(|(_, s)| s);
        if let Some(s) = session {
            session_files::forget(data, &s);
        }
    }

    /// vc-hunt-H6: as `drop_files`, with the job's saved session from its row.
    fn drop_job_files(&self, job: &str) {
        let session = jobs::state(&self.conn, job)
            .ok()
            .flatten()
            .and_then(|(_, s)| s);
        self.drop_files(job, session.as_deref());
    }

    /// t6-31: deletes an ended job with its steps; vc-hunt-H6: and what it left on disk. False when
    /// it hasn't ended (or doesn't exist).
    pub fn delete_job(&mut self, job: &str) -> anyhow::Result<bool> {
        let session = jobs::state(&self.conn, job)?.and_then(|(_, s)| s);
        // d279: before the delete; the history prune is the app's own, not the user's delete.
        crate::store::migrations::drop_backup_of(&self.conn)?;
        if !steps::delete_job(&self.conn, job)? {
            return Ok(false);
        }
        self.drop_files(job, session.as_deref());
        Ok(true)
    }

    /// Deletes history past the user's setting; vc-hunt-H6: with what its jobs left on disk.
    pub fn prune(&mut self, now: DateTime<Utc>) -> anyhow::Result<usize> {
        let gone = steps::prune_ended(&self.conn, now)?;
        for (job, session) in &gone {
            self.drop_files(job, session.as_deref());
        }
        Ok(gone.len())
    }

    /// vb-hunt-a-M3: what the live jobs can still spend of their run budgets. Fails closed: a cost
    /// that can't be read counts as nothing spent.
    fn reserved(&self) -> f64 {
        self.reserved_but("")
    }

    /// What the live jobs other than `job` can still spend of their run budgets.
    fn reserved_but(&self, job: &str) -> f64 {
        self.grants
            .iter()
            .filter(|(id, _)| id.as_str() != job)
            .map(|(id, (budget, at))| {
                let since = (jobs::job_cost(&self.conn, id).unwrap_or(*at) - at).max(0.0);
                (budget - since).max(0.0)
            })
            .sum()
    }

    fn send(&mut self, msg: &ToSidecar) {
        if let Some(link) = self.link.as_mut() {
            if let Err(e) = link.send(msg) {
                log::warn!("agent: sending to the sidecar failed: {e}");
            }
        }
    }

    fn shortcuts(&self) -> Vec<Shortcut> {
        self.conn
            .prepare("SELECT name, steps FROM shortcuts ORDER BY name")
            .and_then(|mut s| {
                s.query_map([], |r| {
                    Ok(Shortcut {
                        name: r.get(0)?,
                        steps: r.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default()
    }

    /// Starts what may start, while a sidecar runs. `at`: the caller's clock, the started jobs' first
    /// sign of life (d195); the money checks keep the wall clock.
    fn pump(&mut self, at: DateTime<Utc>) {
        if self.link.is_none() {
            return;
        }
        // t6-32 (decision 71): at the daily spend cap, no job starts; queued ones end saying why.
        if self.over_cap(Utc::now()) {
            let text = cap_message(jobs::spend_cap(&self.conn));
            for id in jobs::queued_ids(&self.conn).unwrap_or_default() {
                let _ = jobs::set_status(&self.conn, &id, jobs::status::ERROR);
                self.store_log(&id, &text, Utc::now());
            }
            return;
        }
        // vb-hunt-a-M3: while live jobs can still spend what is left of today's cap (or the $50), a
        // new job waits for them instead of being given the same money again.
        let now = Utc::now();
        let reserved = self.reserved();
        let left = jobs::room(&self.conn, now) - reserved;
        if reserved > 0.0 && left < jobs::MIN_START_USD {
            return;
        }
        // vb-b4-M2: jobs starting together split what is left only while each share is at least the
        // floor. Alone (nothing else live), a job may start with less: the cap then ends it.
        let most =
            ((left / jobs::MIN_START_USD).floor() as usize).max(usize::from(reserved <= 0.0));
        let starts = match jobs::take_startable_at_most(
            &self.conn,
            if self.woken { 1 } else { jobs::MAX_RUNNING },
            self.woken,
            most,
        ) {
            Ok(s) => s,
            Err(e) => {
                log::error!("agent: reading jobs failed: {e}");
                return;
            }
        };
        let shortcuts = self.shortcuts();
        let share = starts.len();
        // Decision 74 (M3): every run stays under the smallest of what is left of the job's $2, today's
        // cap and the $50 total (the SDK's maxBudgetUsd). vb-hunt-a-M3: jobs starting together split
        // what the live ones can't still spend.
        for s in starts {
            self.live.insert(s.id.clone());
            self.life.insert(s.id.clone(), at);
            let budget = jobs::shared_budget(&self.conn, &s.id, now, reserved, share);
            // A cost that can't be read holds the whole budget (nothing counts as spent from it).
            let cost = jobs::job_cost(&self.conn, &s.id).unwrap_or(f64::INFINITY);
            self.grants.insert(s.id.clone(), (budget, cost));
            let (history, history_cut) = self.history_for(&s);
            let lessons = self.lessons_for(&s.text, &history, &shortcuts, now);
            let ids = lessons.iter().map(|l| l.id);
            self.given.entry(s.id.clone()).or_default().extend(ids);
            self.send(&ToSidecar::Job {
                id: s.id,
                text: s.text,
                shortcuts: shortcuts.clone(),
                resume_session: s.resume_session,
                budget_usd: Some(budget),
                history,
                history_cut,
                lessons,
            });
        }
    }

    /// d264 chat: the earlier turns of the chat a starting job belongs to, cut to their own budget (apart
    /// from the message's 16,000 characters). None for a job that is not part of a chat and for one that
    /// resumes its saved session (that session already holds them). A history that can't be read is sent as
    /// no history: the job still runs, and the failure is logged.
    fn history_for(&self, s: &jobs::Start) -> (Vec<HistoryTurn>, bool) {
        let Some(thread) = s.thread.as_deref() else {
            return (Vec::new(), false);
        };
        if s.resume_session.is_some() {
            return (Vec::new(), false);
        }
        match threads::history(&self.conn, thread, &s.id) {
            Ok(turns) => history::cap(turns, history::MAX_HISTORY_CHARS),
            Err(e) => {
                log::warn!("agent: reading a chat's earlier turns failed: {e}");
                (Vec::new(), false)
            }
        }
    }

    /// agent-12 CL-6: the lessons for a starting job, picked by the user's own words for it. One that
    /// can't be read is sent without: the job still runs.
    fn lessons_for(
        &self,
        text: &str,
        history: &[HistoryTurn],
        shortcuts: &[Shortcut],
        now: DateTime<Utc>,
    ) -> Vec<LessonHint> {
        let mut said = text.to_string();
        for turn in history {
            said.push('\n');
            said.push_str(&turn.user);
        }
        lessons::fitting(&self.conn, &said, shortcuts, now).unwrap_or_else(|e| {
            log::warn!("agent: reading lessons failed: {e}");
            Vec::new()
        })
    }

    /// d268: whether `job`'s chat has more before it than the history it was sent could hold.
    fn history_was_cut(&self, job: &str) -> bool {
        let Ok(Some(thread)) = jobs::thread_of(&self.conn, job) else {
            return false;
        };
        threads::history(&self.conn, &thread, job)
            .is_ok_and(|turns| history::cap(turns, history::MAX_HISTORY_CHARS).1)
    }

    /// The key to scrub from now on: the one this start read (the user may have changed it).
    pub fn set_secret(&mut self, secret: Option<String>) {
        self.secret = secret.filter(|s| !s.is_empty());
    }

    /// The text with the API key replaced, and nothing else changed.
    pub(crate) fn unkeyed(&self, text: &str) -> String {
        match &self.secret {
            Some(key) => text.replace(key.as_str(), "[key]"),
            None => text.to_string(),
        }
    }

    /// Unkeyed, then capped: replacing first means no key prefix survives at the cut (D1-b).
    fn scrub(&self, text: &str) -> String {
        self.unkeyed(text).chars().take(MAX_LOG_CHARS).collect()
    }

    /// Stores a log line (scrubbed, capped) and returns it as shown.
    fn store_log(&self, job: &str, text: &str, now: DateTime<Utc>) -> String {
        let t = self.scrub(text);
        if let Err(e) = self.conn.execute(
            "INSERT INTO agent_log (job, at, text) VALUES (?1, ?2, ?3)",
            rusqlite::params![job, now.timestamp_millis(), t],
        ) {
            log::warn!("agent: storing a log line failed: {e}");
        }
        t
    }

    /// One message from the sidecar.
    pub fn handle(&mut self, msg: FromSidecar, now: DateTime<Utc>) -> Vec<AgentEvent> {
        // d195: any message about a live job is a sign of life.
        let about = match &msg {
            FromSidecar::Session { job, .. }
            | FromSidecar::ApprovalRequest { job, .. }
            | FromSidecar::Log { job, .. }
            | FromSidecar::Op { job, .. }
            | FromSidecar::ToolCall { job, .. }
            | FromSidecar::Done { job, .. }
            | FromSidecar::Error { job, .. }
            | FromSidecar::NotKept { job }
            | FromSidecar::Step { job, .. }
            | FromSidecar::Cost { job, .. } => job,
        };
        if self.live.contains(about.as_str()) {
            self.life.insert(about.clone(), now);
        }
        match msg {
            FromSidecar::Session { job, session_id } => {
                // vb-b4: a run queued again starts a new session (the sidecar names one only then):
                // the old one's files go now, as the job's end deletes only the session it has then.
                let old = jobs::state(&self.conn, &job)
                    .ok()
                    .flatten()
                    .and_then(|(_, s)| s)
                    .filter(|s| *s != session_id);
                if let Err(e) = jobs::set_session(&self.conn, &job, &session_id) {
                    log::warn!("agent: saving session failed: {e}");
                } else if let (Some(old), Some(data)) = (old, &self.data) {
                    if !session_files::drop_session(data, &old) {
                        self.note_lost(
                            FILES_LOST,
                            format!("an earlier session of {job} isn't all deleted yet"),
                        );
                    }
                }
                Vec::new()
            }
            FromSidecar::ApprovalRequest {
                request_id,
                job,
                tool,
                input,
                summary,
                detail,
                element,
                page,
                risky,
                action,
                code,
                rule,
            } => {
                // vb-hunt-a-M2: an ask for a job already ended (Stop all came while the sidecar
                // prepared it) is refused: never shown, and the job stays ended.
                if !jobs::is_active(&self.conn, &job) {
                    let text = self.store_log(
                        &job,
                        &format!("{tool}: asked after the job ended; refused, not shown"),
                        now,
                    );
                    self.send(&ToSidecar::Approval {
                        request_id,
                        allow: false,
                    });
                    return vec![AgentEvent::Log { job, text }];
                }
                // The whole action: only the key replaced, never cut (an approval never hides what it
                // approves). One too large to show in full is refused, not shown in part.
                let detail = detail.map(|d| self.unkeyed(&d));
                if let Some(d) = detail.as_ref().filter(|d| d.len() > MAX_DETAIL_BYTES) {
                    let text = self.store_log(
                        &job,
                        &format!(
                            "{tool}: approval detail is {} bytes, over 20 kB; refused, not shown",
                            d.len()
                        ),
                        now,
                    );
                    self.send(&ToSidecar::Approval {
                        request_id,
                        allow: false,
                    });
                    return vec![AgentEvent::Log { job, text }];
                }
                // t6-26 G12: the element as the sidecar named it ("unknown" stays unknown, and risky).
                // vc-t6-26-L2: an element action that comes with no element is unknown too.
                let (element, element_unknown) = match element {
                    None => (None, acts_on_an_element(&tool, &input)),
                    Some(Value::String(s)) if s == "unknown" => (None, true),
                    Some(v) => match serde_json::from_value::<ElementInfo>(v) {
                        Ok(e) => (
                            Some(ElementInfo {
                                role: self.scrub(&e.role),
                                name: self.scrub(&e.name),
                                label: e.label.map(|l| self.scrub(&l)),
                            }),
                            false,
                        ),
                        Err(_) => (None, true),
                    },
                };
                let page = page.map(|p| PageInfo {
                    title: self.scrub(&p.title),
                    url: self.scrub(&p.url),
                });
                let req = approvals::NewRequest {
                    id: request_id.clone(),
                    job: job.clone(),
                    tool,
                    input,
                    summary: self.scrub(&summary),
                    detail,
                    element,
                    element_unknown,
                    page,
                    risky: risky || element_unknown,
                    action: action.map(|a| self.scrub(&a)),
                    code: code.map(|c| self.unkeyed(&c)),
                    rule: rule.map(|r| self.scrub(&r).chars().take(80).collect()),
                };
                let asked = steps::StepIn {
                    kind: "approval".into(),
                    // The #11 live findings (F2, agreed with Dict FE): the plain effect; the card adds "Wants to".
                    title: req.summary.clone(),
                    input: req.detail.clone(),
                    status: Some("waiting".into()),
                    decided: Some(StepDecision {
                        auto: false,
                        rule: req.rule.clone().unwrap_or_default(),
                    }),
                    request_id: Some(request_id.clone()),
                    ..Default::default()
                };
                match approvals::open(&self.conn, &req, now) {
                    Ok(approvals::Opened::Shown) => {
                        let _ = jobs::set_status(&self.conn, &job, jobs::status::WAITING);
                        let mut ev = self.step_event(&job, &asked, now);
                        ev.extend([AgentEvent::Request { id: request_id }, self.state_event()]);
                        ev
                    }
                    Ok(approvals::Opened::Held) => {
                        let _ = jobs::set_status(&self.conn, &job, jobs::status::WAITING);
                        self.step_event(&job, &asked, now)
                    }
                    Ok(approvals::Opened::Duplicate { answered: None }) => {
                        let _ = jobs::set_status(&self.conn, &job, jobs::status::WAITING);
                        Vec::new()
                    }
                    Ok(approvals::Opened::Duplicate {
                        answered: Some(allow),
                    }) => {
                        // A resumed session asked again for something already answered.
                        self.send(&ToSidecar::Approval { request_id, allow });
                        Vec::new()
                    }
                    Err(e) => {
                        log::error!("agent: storing a request failed: {e}");
                        Vec::new()
                    }
                }
            }
            FromSidecar::Log { job, text } => {
                let text = self.store_log(&job, &text, now);
                vec![AgentEvent::Log { job, text }]
            }
            FromSidecar::Op {
                op_id,
                job,
                op,
                request_id,
            } => {
                // vb-b4-M1: a hung turn of a job already ended (Stop, Stop all, the cap) changes
                // nothing of the user's.
                if self.ended(&job) {
                    self.send(&ToSidecar::OpResult {
                        op_id,
                        ok: false,
                        error: Some(JOB_ENDED.into()),
                        block_id: None,
                        tab_id: None,
                    });
                    return Vec::new();
                }
                let actor = Actor::Agent {
                    job: &job,
                    request_id: request_id.as_deref(),
                };
                match dashboard::apply(&self.conn, self.reg, &op, actor, now) {
                    Ok(a) => {
                        self.send(&ToSidecar::OpResult {
                            op_id,
                            ok: true,
                            error: None,
                            block_id: a.block_id,
                            tab_id: a.tab_id,
                        });
                        vec![AgentEvent::TabChanged { id: a.changed_tab }]
                    }
                    Err(e) => {
                        self.send(&ToSidecar::OpResult {
                            op_id,
                            ok: false,
                            error: Some(e.code()),
                            block_id: None,
                            tab_id: None,
                        });
                        Vec::new()
                    }
                }
            }
            FromSidecar::ToolCall {
                call_id,
                job,
                tool,
                input,
                request_id,
            } => {
                // vb-b4-M1: as for an op, an ended job's late call runs nothing.
                if self.ended(&job) {
                    self.send(&ToSidecar::ToolResult {
                        call_id,
                        ok: false,
                        data: None,
                        error: Some(JOB_ENDED.into()),
                    });
                    return Vec::new();
                }
                let call = tools::Call {
                    job: &job,
                    tool: &tool,
                    input: &input,
                    request_id: request_id.as_deref(),
                };
                let ran = match tool.as_str() {
                    // About the PC, not the database.
                    "browser_status" => Ok(serde_json::json!(self.browser.status())),
                    "open_browser" => self
                        .browser
                        .open()
                        .map(|opened| serde_json::json!({"state": opened.word()}))
                        .map_err(|why| why.code().to_string()),
                    // A lesson is kept for good: the key never goes into one.
                    "save_lesson" => {
                        let mut clean = input.clone();
                        if let Some(fields) = clean.as_object_mut() {
                            // vb-a12 L1: it takes over only a lesson it was given or saved itself.
                            if let Some(id) = fields.get("replaces").and_then(Value::as_i64) {
                                let given = self.given.get(&job).is_some_and(|g| g.contains(&id));
                                let own = lessons::saved_by(&self.conn, id)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|by| by == job);
                                if !given && !own {
                                    fields.remove("replaces");
                                }
                            }
                            for field in fields.values_mut() {
                                if let Value::String(text) = field {
                                    *text = self.unkeyed(text);
                                }
                            }
                        }
                        let call = tools::Call {
                            input: &clean,
                            ..call
                        };
                        tools::run(&self.conn, &self.notes, &call, now)
                    }
                    _ => tools::run(&self.conn, &self.notes, &call, now),
                };
                // vb-hunt-a-H2: the agent's approved cancel ends the schedule's waiting runs too.
                let mut events = Vec::new();
                if let (true, Ok(data)) = (tool == "cancel_schedule", &ran) {
                    if let Some(id) = data["id"].as_i64() {
                        events = self.stop_schedule_runs(id, now).unwrap_or_else(|e| {
                            log::error!("agent: stopping a schedule's runs failed: {e}");
                            Vec::new()
                        });
                    }
                }
                let reply = match ran {
                    Ok(data) => ToSidecar::ToolResult {
                        call_id,
                        ok: true,
                        data: Some(data),
                        error: None,
                    },
                    Err(e) => ToSidecar::ToolResult {
                        call_id,
                        ok: false,
                        data: None,
                        error: Some(e),
                    },
                };
                self.send(&reply);
                events
            }
            // t6-31: one step of the timeline, the key scrubbed from every text.
            FromSidecar::Step { job, mut step } => {
                if !jobs::exists(&self.conn, &job).unwrap_or(false) {
                    return Vec::new();
                }
                step.title = self.scrub(&step.title);
                for t in [
                    &mut step.input,
                    &mut step.result_summary,
                    &mut step.result_full,
                    &mut step.thinking,
                ]
                .into_iter()
                .flatten()
                {
                    *t = self.unkeyed(t);
                }
                if step.kind == "answer" && self.history_was_cut(&job) {
                    if let Some(full) = &mut step.result_full {
                        *full = format!("{}\n\n{full}", history::CUT_LINE);
                    }
                }
                match steps::add(&self.conn, &job, &step, now) {
                    Ok(seq) => vec![AgentEvent::Step { job, seq }],
                    Err(e) => {
                        log::error!("agent: saving a step failed: {e}");
                        Vec::new()
                    }
                }
            }
            FromSidecar::Done { job, result } => {
                // The #11 live findings (F1), with the CoS's ruling on #12's F1: the user said no and
                // no tool step succeeded after their last no, whatever the answer says (an answer
                // explaining the no isn't work). The answer is kept and shows under "Declined".
                let status = if steps::declined_after_no(&self.conn, &job) {
                    jobs::status::DECLINED
                } else {
                    jobs::status::DONE
                };
                self.finish(&job, status, &result, now)
            }
            FromSidecar::NotKept { job } => {
                self.not_kept.insert(job);
                Vec::new()
            }
            FromSidecar::Error { job, message } => {
                self.finish(&job, jobs::status::ERROR, &message, now)
            }
            FromSidecar::Cost {
                job,
                cost_usd,
                input_tokens,
                output_tokens,
            } => {
                if let Err(e) =
                    jobs::add_cost(&self.conn, &job, cost_usd, input_tokens, output_tokens)
                {
                    log::warn!("agent: recording a job's cost failed: {e}");
                }
                if let Err(e) = jobs::add_spend(&self.conn, now, cost_usd) {
                    log::warn!("agent: recording today's spend failed: {e}");
                }
                // t6-32 (decision 71): past the daily cap, every job stops.
                if self.over_cap(now) {
                    let text = cap_message(jobs::spend_cap(&self.conn));
                    return self.end_all(now, jobs::status::ERROR, &text).0;
                }
                Vec::new()
            }
        }
    }

    fn finish(
        &mut self,
        job: &str,
        status: &str,
        text: &str,
        now: DateTime<Utc>,
    ) -> Vec<AgentEvent> {
        // A job already ended (Stop all, the spend cap) keeps how it ended; the sidecar's last word is logged.
        let mut text = text.to_string();
        let mut share_paused = false;
        // vb-b4-L1 (b): without its kept session it can't go on, so it never waits to.
        let can_go_on = !self.not_kept.remove(job);
        if jobs::is_active(&self.conn, job) {
            // t6-31: a job stopped by its own ceiling waits for "Continue?" instead of failing.
            if status == jobs::status::ERROR && can_go_on && jobs::over_ceiling(&self.conn, job) {
                text = ceiling_ask(jobs::job_cost(&self.conn, job).unwrap_or(0.0));
                let _ = jobs::set_status(&self.conn, job, jobs::status::CEILING);
                let _ = jobs::end(&self.conn, job, &text, now);
                let _ = self
                    .conn
                    .execute("UPDATE agent_jobs SET ended_at = NULL WHERE id = ?1", [job]);
            } else if status == jobs::status::ERROR
                && can_go_on
                && self.share_ran_out(job, Utc::now())
            {
                // vb-b4-M2: stopped by its share of the money only: it pauses with its session and
                // goes on (pump) when the other jobs free some up.
                share_paused = jobs::set_status(&self.conn, job, jobs::status::PAUSED).is_ok();
                if share_paused {
                    text = SHARE_PAUSED.into();
                } else {
                    let _ = jobs::set_status(&self.conn, job, status);
                    let _ = jobs::end(&self.conn, job, &text, now);
                }
            } else {
                let _ = jobs::set_status(&self.conn, job, status);
                let _ = jobs::end(&self.conn, job, &text, now);
            }
        }
        let text = text.as_str();
        self.live.remove(job);
        self.grants.remove(job);
        self.life.remove(job);
        // vb-hunt-a-M1 with vc-hunt-H6: the sidecar keeps the session of a job a spending limit
        // stopped. Unless the job waits at its own "Continue?", it won't run again (another limit, or
        // Stop all or the cap came first), so nothing of it stays on disk.
        let waits = share_paused
            || jobs::state(&self.conn, job)
                .ok()
                .flatten()
                .is_some_and(|(s, _)| s == jobs::status::CEILING);
        if !waits {
            self.drop_job_files(job);
        }
        let text = self.store_log(job, text, now);
        // d206: a cancelled schedule's run stopped at its own spending limit ends instead of asking
        // "Continue?".
        let ended = self.end_cancelled_runs(false, now);
        self.pump(now);
        let mut events = vec![AgentEvent::Log {
            job: job.to_string(),
            text,
        }];
        events.extend(ended);
        events.push(self.state_event());
        events
    }

    /// t6-32 (decision 71): Stop all: every job not yet ended is cancelled (the sidecar told to stop
    /// the live ones) and every open request is denied. Also says how many of both, for the UI.
    /// d204: a write that failed means not every job really stopped (a queued one would still run):
    /// that is an error, never a count, so nothing says stopped and the user is told. The events
    /// come back either way, for the caller to emit.
    pub fn stop_all(&mut self, now: DateTime<Utc>) -> (Vec<AgentEvent>, anyhow::Result<u32>) {
        match self.end_all(now, jobs::status::CANCELLED, STOPPED_ALL) {
            (events, count, None) => (events, Ok(count)),
            (events, _, Some(e)) => (events, Err(e)),
        }
    }

    /// vb-b4-M2: whether a job's run stopped at its share of the money only: it spent its run budget,
    /// while neither its own ceiling, today's cap nor the $50 is reached, and there is money to go on
    /// with (what the other live jobs hold, or the floor now).
    fn share_ran_out(&self, job: &str, now: DateTime<Utc>) -> bool {
        let Some((budget, at)) = self.grants.get(job) else {
            return false;
        };
        let spent = jobs::job_cost(&self.conn, job).map_or(0.0, |c| c - at);
        let room = jobs::room(&self.conn, now);
        spent >= budget - 1e-9
            && !self.over_cap(now)
            && room > 0.0
            && (self.reserved_but(job) > 0.0 || room >= jobs::MIN_START_USD)
    }

    /// t6-32: whether today's spend has reached the daily cap.
    fn over_cap(&self, now: DateTime<Utc>) -> bool {
        jobs::spent_today(&self.conn, now).unwrap_or(0.0) >= jobs::spend_cap(&self.conn)
    }

    /// Ends every job not yet ended with `status` and `text`, and denies the open requests; returns
    /// the events, how many jobs and requests it ended, and the first write or read that failed (it
    /// still ends all it can).
    fn end_all(
        &mut self,
        now: DateTime<Utc>,
        status: &str,
        text: &str,
    ) -> (Vec<AgentEvent>, u32, Option<anyhow::Error>) {
        let mut failed = None;
        let mut fail = |e: anyhow::Error| {
            failed.get_or_insert(e);
        };
        let ids = jobs::active_ids(&self.conn).unwrap_or_else(|e| {
            fail(e);
            Vec::new()
        });
        let mut count = ids.len() as u32;
        let mut events = Vec::new();
        for id in ids {
            self.grants.remove(&id);
            if self.live.remove(&id) {
                self.send(&ToSidecar::Cancel { id: id.clone() });
            } else {
                // vc-hunt-H6: no sidecar runs it, so no end-of-job step deletes its files.
                self.drop_job_files(&id);
            }
            if let Err(e) = jobs::set_status(&self.conn, &id, status) {
                fail(e);
            }
            if let Err(e) = jobs::end(&self.conn, &id, text, now) {
                fail(e);
            }
            let text = self.store_log(&id, text, now);
            events.push(AgentEvent::Log { job: id, text });
        }
        if let Err(e) = steps::deny_waiting(&self.conn, now) {
            log::error!("agent: marking waiting approval steps failed: {e}");
            fail(e);
        }
        match jobs::deny_open_requests(&self.conn, now) {
            Ok(n) => count += n as u32,
            Err(e) => {
                log::error!("agent: denying open requests failed: {e}");
                fail(e);
            }
        }
        events.push(self.state_event());
        (events, count, failed)
    }

    /// t6-27 G13: the user cancels a repeating job (their own click: no approval); its queued runs are
    /// cancelled and a running one finishes. vb-hunt-a-H2: its runs that wait (paused, waiting for a
    /// yes, or at their limit) end too, as Stop all ends them: the sidecar is told to stop the ones it
    /// has, and their asks are denied. False when there is no such schedule.
    pub fn cancel_schedule(
        &mut self,
        id: i64,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(bool, Vec<AgentEvent>)> {
        if !jobs::cancel_schedule(&self.conn, id, now)? {
            return Ok((false, Vec::new()));
        }
        Ok((true, self.stop_schedule_runs(id, now)?))
    }

    /// vb-hunt-a-H2: ends the runs that wait of a cancelled schedule (see `cancel_schedule`).
    fn stop_schedule_runs(
        &mut self,
        id: i64,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<AgentEvent>> {
        let mut events = Vec::new();
        for run in jobs::waiting_runs(&self.conn, id)? {
            events.push(self.end_schedule_run(&run, now)?);
        }
        self.pump(now);
        events.push(self.state_event());
        Ok(events)
    }

    /// Ends one run of a cancelled schedule: the sidecar told to stop it if it has it, its asks
    /// denied (by the schedule, not the user), and "Stopped: you cancelled its repeating job." as
    /// how it ended. What it did so far (its steps, cost and log) is kept.
    fn end_schedule_run(&mut self, run: &str, now: DateTime<Utc>) -> anyhow::Result<AgentEvent> {
        self.grants.remove(run);
        if self.live.remove(run) {
            self.send(&ToSidecar::Cancel {
                id: run.to_string(),
            });
            // vb-b4-L3: its session goes at the sidecar's next start too, in case this one is
            // killed before its own end of the job deletes it (vc-hunt-H6).
            self.forget_session(run);
        } else {
            // vc-hunt-H6: no sidecar runs it, so no end-of-job step deletes its files.
            self.drop_job_files(run);
        }
        jobs::set_status(&self.conn, run, jobs::status::CANCELLED)?;
        jobs::end(&self.conn, run, STOPPED_SCHEDULE, now)?;
        steps::deny_waiting_of(&self.conn, run, now)?;
        jobs::deny_requests_of(&self.conn, run, now)?;
        let text = self.store_log(run, STOPPED_SCHEDULE, now);
        Ok(AgentEvent::Log {
            job: run.to_string(),
            text,
        })
    }

    /// d206: a cancelled schedule's run ends at its first pause (work mode off, its sidecar gone, a
    /// woken run's end, its own spending limit, a restart or a crash): `pausing` takes the running
    /// ones the pause is about to stop, and any the pause left paused end too. Resuming would spend
    /// with no new yes. One that can't be ended now still never starts (`take_startable`).
    fn end_cancelled_runs(&mut self, pausing: bool, now: DateTime<Utc>) -> Vec<AgentEvent> {
        let runs = match jobs::cancelled_runs(&self.conn, pausing) {
            Ok(runs) => runs,
            Err(e) => {
                log::error!("agent: reading a cancelled repeating job's runs failed: {e}");
                return Vec::new();
            }
        };
        let mut events = Vec::new();
        for run in runs {
            match self.end_schedule_run(&run, now) {
                Ok(e) => events.push(e),
                Err(e) => log::error!("agent: ending a cancelled repeating job's run failed: {e}"),
            }
        }
        events
    }

    /// The user's answer to a request.
    pub fn decide(
        &mut self,
        id: &str,
        allow: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<AgentEvent>> {
        let a = approvals::answer(&self.conn, id, allow, now)?;
        let mut ev = Vec::new();
        // t6-31: the approval step says who answered and when.
        if let Ok(Some((job, seq))) = steps::answer(&self.conn, id, allow, "user", now) {
            ev.push(AgentEvent::Step { job, seq });
        }
        // d186 (a-H1 limit): the core's own ask for a job stopped mid-action. The sidecar never
        // asked it, so no answer goes there: a yes resumes the job, a no ends it.
        let tool: Option<String> = self
            .conn
            .query_row("SELECT tool FROM approvals WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .ok();
        if tool.as_deref() == Some(RESUME_TOOL) {
            if jobs::is_active(&self.conn, &a.job) {
                if !allow {
                    jobs::deny_requests_of(&self.conn, &a.job, now)?;
                    ev.extend(self.finish(&a.job, jobs::status::DECLINED, RESUME_DECLINED, now));
                } else if a.next_shown.is_none() {
                    jobs::set_status(&self.conn, &a.job, jobs::status::PAUSED)?;
                    self.pump(now);
                }
            }
            if let (true, Some(next)) = (allow, a.next_shown) {
                ev.push(AgentEvent::Request { id: next });
            }
            ev.push(self.state_event());
            return Ok(ev);
        }
        // d264 chat: the core's own Save card. The sidecar never asked it, so no answer goes there: a yes
        // writes the file (or the note), a no writes nothing.
        if tool.as_deref() == Some(save::TOOL) {
            if allow {
                self.write_saved(id, &a.job, now)?;
            }
            ev.push(self.state_event());
            return Ok(ev);
        }
        // vb-hunt-a-M2: an answer never resumes a job already ended (Stop all).
        if self.link.is_some() && jobs::is_active(&self.conn, &a.job) {
            self.send(&ToSidecar::Approval {
                request_id: id.to_string(),
                allow,
            });
            if a.next_shown.is_none() {
                if self.live.contains(&a.job) {
                    // The sidecar resumes the paused session itself.
                    jobs::set_status(&self.conn, &a.job, jobs::status::RUNNING)?;
                    // d195: the wait for the answer wasn't silence; the 3 minutes start now.
                    self.life.insert(a.job.clone(), now);
                } else {
                    // A sidecar started after the job paused: resume its session when a slot is free.
                    jobs::set_status(&self.conn, &a.job, jobs::status::PAUSED)?;
                    self.pump(now);
                }
            }
        }
        if let Some(next) = a.next_shown {
            ev.push(AgentEvent::Request { id: next });
        }
        ev.push(self.state_event());
        Ok(ev)
    }

    /// A new job from the user (voice or the panel). Runs now in work mode, else when it turns on.
    pub fn send_job(
        &mut self,
        text: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, Vec<AgentEvent>)> {
        let text = text.trim();
        anyhow::ensure!(!text.is_empty(), "say what the agent should do");
        anyhow::ensure!(
            text.chars().count() <= MAX_JOB_CHARS,
            "a job is at most 16,000 characters"
        );
        let id = new_id("j", now);
        jobs::create(&self.conn, &id, text, now)?;
        self.pump(now);
        Ok((id, vec![self.state_event()]))
    }

    /// d264 chat: a message from the user in a chat (`None` starts one). One ordinary job, made like
    /// `send_job` (the same limits on its text, the same pump, so the spend cap, the ceiling, MAX_RUNNING
    /// and Stop all apply), with its thread written in the INSERT. The chat's earlier turns go to the sidecar
    /// as their own field when the job starts, never in the job's text. Refused while a job of the chat is
    /// in flight. Returns the chat and the job.
    pub fn chat_send(
        &mut self,
        thread: Option<&str>,
        text: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, String, Vec<AgentEvent>)> {
        let text = message(text)?;
        let job = new_id("j", now);
        let thread = match thread {
            Some(t) => {
                threads::send(&self.conn, t, &job, text, now)?;
                t.to_string()
            }
            None => {
                let t = new_id("c", now);
                threads::start(&self.conn, &t, &job, text, now)?;
                t
            }
        };
        self.pump(now);
        Ok((thread, job, vec![self.state_event()]))
    }

    /// CL-3: a reply to an ended job, as a new job in its chat (made for a job without one). The job's
    /// steps go with it. Returns the chat and the new job.
    pub fn job_reply(
        &mut self,
        job: &str,
        text: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, String, Vec<AgentEvent>)> {
        let text = message(text)?;
        let id = new_id("j", now);
        let thread = threads::reply(&self.conn, job, &new_id("c", now), &id, text, now)?;
        self.pump(now);
        Ok((thread, id, vec![self.state_event()]))
    }

    /// d264 chat: deletes a chat: it is hidden for 30 seconds (`thread_undelete`) and every job of it that
    /// has not ended is stopped now.
    pub fn thread_delete(
        &mut self,
        thread: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<AgentEvent>> {
        // d279: before the delete; if the pre-update copy can't go, the chat stays.
        crate::store::migrations::drop_backup_of(&self.conn)?;
        // Marked first: from here no message is taken, and the list leaves it out.
        let jobs_of = threads::jobs_of(&self.conn, thread)?;
        anyhow::ensure!(
            threads::mark_deleted(&self.conn, thread, now)?,
            "That chat isn't there any more."
        );
        let mut events = Vec::new();
        for job in jobs_of {
            if jobs::is_active(&self.conn, &job) {
                events.extend(self.stop_job(&job, now)?);
            }
        }
        Ok(events)
    }

    /// d264 chat: brings a deleted chat back within its 30 seconds (its stopped jobs stay stopped).
    pub fn thread_undelete(&mut self, thread: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        anyhow::ensure!(
            threads::undelete(&self.conn, thread, now)?,
            "That chat can't be brought back any more."
        );
        Ok(())
    }

    /// d264 chat: the deleted chats whose 30 seconds are over go for good, jobs, steps and files
    /// (`delete_job`; what was spent stays counted) and then their rows. Returns how many chats went.
    pub fn threads_purge(&mut self, now: DateTime<Utc>) -> anyhow::Result<usize> {
        let due = threads::expired(&self.conn, now)?;
        self.purge_chats(due, now)
    }

    /// d305: a chat deleted just before a close or a crash goes at the next start, its 30 seconds
    /// over or not: the Undo it was waiting for went with the run that offered it.
    pub fn threads_purge_at_start(&mut self, now: DateTime<Utc>) -> anyhow::Result<usize> {
        let due = threads::deleted(&self.conn)?;
        self.purge_chats(due, now)
    }

    fn purge_chats(&mut self, chats: Vec<String>, now: DateTime<Utc>) -> anyhow::Result<usize> {
        let mut gone = 0;
        for thread in chats {
            let mut all_gone = true;
            for job in threads::jobs_of(&self.conn, &thread)? {
                if jobs::is_active(&self.conn, &job) {
                    // A job a failed stop left running: it ends now, so it can be deleted.
                    if let Err(e) = self.stop_job(&job, now) {
                        log::warn!("agent: stopping a deleted chat's job failed: {e}");
                    }
                }
                match self.delete_job(&job) {
                    Ok(true) => {}
                    Ok(false) => all_gone = false,
                    Err(e) => {
                        log::warn!("agent: deleting a chat's job failed: {e}");
                        all_gone = false;
                    }
                }
            }
            if all_gone && threads::remove(&self.conn, &thread)? {
                gone += 1;
            }
        }
        Ok(gone)
    }

    /// d264 chat: before the native dialog: the answer of `job` has table number `table` (0 is the first),
    /// and `order`, if the user sorted it, is exactly its rows. Returns the file name to offer in the dialog.
    pub fn save_prepare(
        &self,
        job: &str,
        table: usize,
        order: Option<&[u32]>,
    ) -> anyhow::Result<String> {
        let answer = steps::final_answer(&self.conn, job)?
            .ok_or_else(|| anyhow::anyhow!("That job has no answer to save a table from."))?;
        save::derive(&answer, table, order).map_err(anyhow::Error::msg)?;
        Ok(format!("table-{}.csv", table + 1))
    }

    /// d264 chat: opens the Save card for table `table` of `job`'s final answer. A CSV needs the path the
    /// user picked (`.csv`; its folder must exist); a note needs none (its name is chosen here). Nothing is
    /// written until the user says yes (`decide`). Asking again for the same card returns the one that is
    /// open. Returns the request's id.
    pub fn save_open(
        &mut self,
        job: &str,
        table: usize,
        kind: crate::ipc::agent::SaveKind,
        target: Option<&Path>,
        order: Option<&[u32]>,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, Vec<AgentEvent>)> {
        use crate::ipc::agent::SaveKind;
        let answer = steps::final_answer(&self.conn, job)?
            .ok_or_else(|| anyhow::anyhow!("That job has no answer to save a table from."))?;
        let (picked, _) = save::derive(&answer, table, order).map_err(anyhow::Error::msg)?;
        let (target, replaces) = match kind {
            SaveKind::Csv => {
                let path = target.ok_or_else(|| anyhow::anyhow!("Pick where to save the file."))?;
                anyhow::ensure!(
                    path.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("csv")),
                    "Pick a file name that ends in .csv."
                );
                anyhow::ensure!(
                    path.parent().is_some_and(|d| d.is_dir()),
                    "That folder isn't there."
                );
                (path.display().to_string(), path.is_file())
            }
            SaveKind::Note => (self.free_note_name(table), false),
        };
        let id = new_id("s", now);
        let mut request = save::card(&id, job, kind, &target, table, &picked, replaces);
        // d319: a folder that syncs uploads what is written in it, so the card says so. The folder, not
        // the file: a file named "Dropbox costs.csv" is not in a synced folder.
        let folder = match kind {
            SaveKind::Csv => Path::new(&target).parent().unwrap_or(Path::new("")),
            SaveKind::Note => self.notes.as_path(),
        };
        request.input["synced"] = crate::store::is_synced(folder).into();
        // d326: the order the user sees is part of the card, so the yes writes that order only.
        if let Some(order) = order {
            request.input["order"] = order.into();
        }
        // The same card asked for again is the card that is open.
        let open: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM approvals WHERE job = ?1 AND tool = ?2 AND input_hash = ?3
                 AND answered_at IS NULL ORDER BY created_at, rowid LIMIT 1",
                rusqlite::params![job, save::TOOL, approvals::input_hash(&request.input)],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = open {
            return Ok((id, Vec::new()));
        }
        let mut events = Vec::new();
        if approvals::open(&self.conn, &request, now)? == approvals::Opened::Shown {
            events.push(AgentEvent::Request { id: id.clone() });
        }
        events.push(self.state_event());
        Ok((id, events))
    }

    /// d264 chat: the first "Saved table N" (or "Saved table N (2)"...) no note has.
    fn free_note_name(&self, table: usize) -> String {
        let existing: Vec<String> = std::fs::read_dir(&self.notes)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                (p.extension().is_some_and(|x| x == "md"))
                    .then(|| p.file_stem().map(|s| s.to_string_lossy().to_string()))
                    .flatten()
            })
            .collect();
        save::unique_note_name(&existing, &format!("Saved table {}", table + 1))
    }

    /// d264 chat: the yes to a Save card: the yes is used (once), the text is made again from the
    /// job's stored answer and checked against the card, then written: a CSV through a temp file and a
    /// rename, a note through the notes path.
    fn write_saved(&mut self, id: &str, job: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        let stored: String = self.conn.query_row(
            "SELECT input_json FROM approvals WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let input: Value = serde_json::from_str(&stored)?;
        anyhow::ensure!(
            approvals::consume_tool(&self.conn, id, job, save::TOOL, &input, now)?,
            "That Save request was already used."
        );
        let answer = steps::final_answer(&self.conn, job)?
            .ok_or_else(|| anyhow::anyhow!("That job's answer is gone, so nothing was saved."))?;
        match input["kind"].as_str() {
            Some("csv") => {
                let text = save::text_for_write(&answer, &input).map_err(anyhow::Error::msg)?;
                let path = input["target"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("The Save request has no file."))?;
                save::write_csv(Path::new(path), &text)
                    .map_err(|e| anyhow::anyhow!("The file wasn't saved: {e}"))?;
            }
            Some("note") => {
                let write = save::note_for_write(&answer, &input).map_err(anyhow::Error::msg)?;
                tools::run(
                    &self.conn,
                    &self.notes,
                    &tools::Call {
                        job,
                        tool: "write_note",
                        input: &write,
                        request_id: None,
                    },
                    now,
                )
                .map_err(|e| anyhow::anyhow!("The note wasn't saved: {e}"))?;
            }
            _ => anyhow::bail!("The Save request is not for a file or a note."),
        }
        Ok(())
    }

    /// t6-31: a job from voice (the agent key), a dashboard block's button or typed, recorded with its
    /// source.
    pub fn send_job_from(
        &mut self,
        text: &str,
        source: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, Vec<AgentEvent>)> {
        let (id, ev) = self.send_job(text, now)?;
        self.conn.execute(
            "UPDATE agent_jobs SET source = ?2 WHERE id = ?1",
            rusqlite::params![
                id,
                match source {
                    "voice" | "block" => source,
                    _ => "typed",
                }
            ],
        )?;
        Ok((id, ev))
    }

    /// t6-31: the answer to "This job has used $2. Continue?".
    pub fn continue_job(
        &mut self,
        id: &str,
        go: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<AgentEvent>> {
        anyhow::ensure!(
            jobs::continue_ceiling(&self.conn, id, go)?,
            "This job isn't waiting at its spending limit."
        );
        let text = if go {
            "Continuing with another $2."
        } else {
            "Stopped at the job's spending limit."
        };
        if !go {
            jobs::end(&self.conn, id, text, now)?;
            // vc-hunt-H6: it won't run again, so nothing of it stays on disk.
            self.drop_job_files(id);
        } else {
            self.conn
                .execute("UPDATE agent_jobs SET headline = NULL WHERE id = ?1", [id])?;
        }
        let text = self.store_log(id, text, now);
        self.pump(now);
        Ok(vec![
            AgentEvent::Log {
                job: id.to_string(),
                text,
            },
            self.state_event(),
        ])
    }

    /// Stores a step the core itself records (approvals) and names it for the UI.
    fn step_event(&self, job: &str, step: &steps::StepIn, now: DateTime<Utc>) -> Vec<AgentEvent> {
        match steps::add(&self.conn, job, step, now) {
            Ok(seq) => vec![AgentEvent::Step {
                job: job.to_string(),
                seq,
            }],
            Err(e) => {
                log::error!("agent: saving a step failed: {e}");
                Vec::new()
            }
        }
    }

    /// Decision 19: Retry names a job, never job text. The job's own original text, which the user
    /// started before, runs again as a new job.
    pub fn retry_job(
        &mut self,
        block_id: i64,
        job_id: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(String, Vec<AgentEvent>)> {
        // Only the job that failed in this block: the block must name it, and it must have failed.
        let block = dashboard::block(&self.conn, block_id)?
            .ok_or_else(|| anyhow::anyhow!("no block {block_id}"))?;
        anyhow::ensure!(
            block.fields["status"]["job_id"].as_str() == Some(job_id),
            "block {block_id} didn't fail on job {job_id}"
        );
        let (status, _) = jobs::state(&self.conn, job_id)?
            .ok_or_else(|| anyhow::anyhow!("no job {job_id} to retry"))?;
        anyhow::ensure!(status == jobs::status::ERROR, "job {job_id} didn't fail");
        let text = jobs::text(&self.conn, job_id)?
            .ok_or_else(|| anyhow::anyhow!("no job {job_id} to retry"))?;
        // d264 chat: a job of a chat is retried in its chat.
        let (id, ev) = if let Some(thread) = jobs::thread_of(&self.conn, job_id)? {
            let (_, id, ev) = self.chat_send(Some(&thread), &text, now)?;
            (id, ev)
        } else {
            self.send_job(&text, now)?
        };
        // Run again, a schedule's or a block's words are still not the user's.
        self.conn.execute(
            "UPDATE agent_jobs SET source = (SELECT source FROM agent_jobs WHERE id = ?2) WHERE id = ?1",
            [id.as_str(), job_id],
        )?;
        Ok((id, ev))
    }

    /// The minute tick in work mode: due schedules start.
    /// vb-t6-31-M2: deletes history past the user's setting, at most once a (local) day.
    pub fn prune_due(&mut self, now: DateTime<Utc>) -> usize {
        let day = now.with_timezone(&chrono::Local).date_naive();
        if self.pruned_on == Some(day) {
            return 0;
        }
        self.pruned_on = Some(day);
        self.prune(now).unwrap_or_else(|e| {
            log::warn!("agent: pruning history failed: {e}");
            0
        })
    }

    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<AgentEvent> {
        self.prune_due(now);
        if let Err(e) = self.threads_purge(now) {
            log::warn!("agent: removing deleted chats failed: {e}");
        }
        if self.link.is_none() {
            return Vec::new();
        }
        let mut events = match jobs::queue_due(&self.conn, now) {
            Ok(ids) if !ids.is_empty() => {
                self.pump(now);
                vec![self.state_event()]
            }
            Ok(_) => Vec::new(),
            Err(e) => {
                log::error!("agent: schedules failed: {e}");
                Vec::new()
            }
        };
        // d195: a change in which jobs aren't responding is told once (the panel re-reads its jobs).
        let silent = self.not_responding(now);
        if silent != self.silent_told {
            self.silent_told = silent;
            if events.is_empty() {
                events.push(self.state_event());
            }
        }
        events
    }

    /// d195: the running jobs the sidecar has said nothing about for SILENT_AFTER. A job waiting
    /// for the user's answer isn't running, so its wait is never silence.
    pub fn not_responding(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut ids: Vec<String> = self
            .live
            .iter()
            .filter(|id| {
                let running = jobs::state(&self.conn, id)
                    .ok()
                    .flatten()
                    .is_some_and(|(s, _)| s == jobs::status::RUNNING);
                running
                    && self
                        .life
                        .get(id.as_str())
                        .is_some_and(|at| now - *at >= SILENT_AFTER)
            })
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// d195: the user's Stop for one job, enforced here without the sidecar's answer: the job ends
    /// cancelled, its asks are denied, its slot and budget are freed for the next job, and the
    /// sidecar is told to cancel it (a dead or hung one just doesn't hear). Its late messages change
    /// nothing (an ended job keeps how it ended). Errs for a job that has already ended.
    pub fn stop_job(&mut self, job: &str, now: DateTime<Utc>) -> anyhow::Result<Vec<AgentEvent>> {
        anyhow::ensure!(
            jobs::is_active(&self.conn, job),
            "This job has already ended."
        );
        self.grants.remove(job);
        self.life.remove(job);
        if self.live.remove(job) {
            self.send(&ToSidecar::Cancel {
                id: job.to_string(),
            });
        } else {
            // vc-hunt-H6: no sidecar runs it, so no end-of-job step deletes its files.
            self.drop_job_files(job);
        }
        jobs::set_status(&self.conn, job, jobs::status::CANCELLED)?;
        jobs::end(&self.conn, job, STOPPED_BY_USER, now)?;
        steps::deny_waiting_by(&self.conn, job, "stop", now)?;
        jobs::deny_requests_of(&self.conn, job, now)?;
        let text = self.store_log(job, STOPPED_BY_USER, now);
        self.silent_told.retain(|j| j != job);
        self.pump(now);
        Ok(vec![
            AgentEvent::Log {
                job: job.to_string(),
                text,
            },
            self.state_event(),
        ])
    }

    /// The user's own dashboard edit from the UI. Errors are the op codes.
    pub fn ui_op(
        &mut self,
        op: &DashboardOp,
        now: DateTime<Utc>,
    ) -> Result<(Option<i64>, Vec<AgentEvent>), String> {
        self.ui_op_typed(op, now).map_err(|e| e.code())
    }

    /// d197: `ui_op` with its error as the op error, so the command can tell the database failing
    /// (`OpError::Storage`: the user's change wasn't saved) from a refusal.
    pub fn ui_op_typed(
        &mut self,
        op: &DashboardOp,
        now: DateTime<Utc>,
    ) -> Result<(Option<i64>, Vec<AgentEvent>), OpError> {
        let a = dashboard::apply(&self.conn, self.reg, op, Actor::User, now)?;
        Ok((
            a.tab_id.or(a.block_id),
            vec![AgentEvent::TabChanged { id: a.changed_tab }],
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agent::approvals::tests::{db, t0};
    use crate::agent::browser_app::fake;
    use crate::ipc::agent::BlockOrigin;
    use chrono::Duration;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// Records what the host sends.
    #[derive(Clone, Default)]
    pub(crate) struct Rec(pub Arc<Mutex<Vec<ToSidecar>>>);

    impl Link for Rec {
        fn send(&mut self, msg: &ToSidecar) -> anyhow::Result<()> {
            self.0.lock().unwrap().push(msg.clone());
            Ok(())
        }
    }

    impl Rec {
        fn take(&self) -> Vec<ToSidecar> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    fn fixture(name: &str) -> FromSidecar {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../ai/agent/protocol/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn host() -> (Host, Rec, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let h = Host::new(db(), dir.path().join("notes"), Some("sk-test-123".into()));
        (h, Rec::default(), dir)
    }

    fn on(h: &mut Host, rec: &Rec) -> Vec<AgentEvent> {
        h.started(Box::new(rec.clone()), t0())
    }

    /// The State event; `parts` are the badge's asks, spending-limit pauses and unopened finished jobs (Q5).
    fn badge(state: AgentStatus, (asks, paused, unopened): (u32, u32, u32)) -> AgentEvent {
        let parts = crate::ipc::agent::BadgeParts {
            asks,
            paused,
            unopened,
        };
        AgentEvent::State(AgentStateBadge {
            state,
            badge: parts.total(),
            detail: None,
            parts,
        })
    }

    fn jobs_sent(msgs: &[ToSidecar]) -> Vec<(String, Option<String>)> {
        msgs.iter()
            .filter_map(|m| match m {
                ToSidecar::Job {
                    id, resume_session, ..
                } => Some((id.clone(), resume_session.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn off_until_work_mode_then_idle() {
        let (mut h, rec, _d) = host();
        assert_eq!(h.state().state, AgentStatus::Off);
        let ev = on(&mut h, &rec);
        assert_eq!(
            h.state(),
            AgentStateBadge {
                state: AgentStatus::Idle,
                badge: 0,
                detail: None,
                parts: Default::default()
            }
        );
        assert!(ev.contains(&badge(AgentStatus::Idle, (0, 0, 0))));
        assert!(rec.take().is_empty());
    }

    /// B4b: a pace change can start a job (or end queued ones at today's cap) with no other event to
    /// tell the icon, so it returns the new State for its caller to emit.
    #[test]
    fn a_pace_change_returns_the_state_for_the_icon() {
        let (mut h, rec, _d) = host();
        let _ = h.set_one_at_a_time(true);
        let (a, _) = h.send_job("tidy my notes", t0()).unwrap();
        let (b, _) = h.send_job("check the weather", t0()).unwrap();
        let _ = on(&mut h, &rec);
        assert_eq!(
            jobs_sent(&rec.take()).len(),
            1,
            "a woken run starts one job"
        );
        let ev = h.set_one_at_a_time(false);
        let sent = jobs_sent(&rec.take());
        assert_eq!(sent.len(), 1, "work mode starts the other");
        assert!(sent[0].0 == a || sent[0].0 == b);
        assert_eq!(h.state().state, AgentStatus::Busy);
        assert_eq!(ev, vec![badge(AgentStatus::Busy, (0, 0, 0))]);
    }

    #[test]
    fn node_missing_is_clear() {
        let (mut h, _rec, _d) = host();
        let ev = h.failed("Node not found");
        let s = AgentStateBadge {
            state: AgentStatus::Error,
            badge: 0,
            detail: Some("Node not found".into()),
            parts: Default::default(),
        };
        assert_eq!(h.state(), s);
        assert_eq!(ev, vec![AgentEvent::State(s)]);
        // A job sent now waits for a working sidecar.
        let (id, _) = h.send_job("remember the dentist", t0()).unwrap();
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::QUEUED
        );
    }

    /// Decision 19: Retry carries no job text; it names the failed job, and the core runs that job's
    /// own text again as a new job (the user started it before, so nothing new to approve).
    /// Verification B (t9 round 2/3): Retry re-runs only the block's own failed job, so a block can't
    /// bait the user into re-running some other past job by naming its id.
    #[test]
    fn retry_reruns_the_original_text() {
        let (mut h, _rec, _d) = host();
        let (id, _) = h.send_job("check my club inbox", t0()).unwrap();
        let (other, _) = h.send_job("pay the electricity bill", t0()).unwrap();
        jobs::set_status(h.conn(), &id, jobs::status::ERROR).unwrap();
        jobs::set_status(h.conn(), &other, jobs::status::ERROR).unwrap();
        let reg = crate::agent::blocks::Registry::current();
        let tab = dashboard::apply(
            h.conn(),
            reg,
            &DashboardOp::AddTab {
                name: "Mail".into(),
            },
            Actor::User,
            t0(),
        )
        .unwrap()
        .tab_id
        .unwrap();
        let failed = json!({"body": "x", "status": {"state": "error", "message": "The page didn't load", "job_id": id}});
        let b = dashboard::apply(
            h.conn(),
            reg,
            &DashboardOp::AddBlock {
                tab,
                block_type: "text".into(),
                fields: failed,
            },
            Actor::Agent {
                job: &id,
                request_id: None,
            },
            t0(),
        )
        .unwrap()
        .block_id
        .unwrap();
        // A schedule's or a block's words don't become the user's by being run again.
        h.conn()
            .execute(
                "UPDATE agent_jobs SET source = 'schedule' WHERE id = ?1",
                [&id],
            )
            .unwrap();
        let (again, _) = h.retry_job(b, &id, t0()).unwrap();
        assert_ne!(again, id);
        let source: String = h
            .conn()
            .query_row(
                "SELECT source FROM agent_jobs WHERE id = ?1",
                [&again],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(source, "schedule");
        assert_eq!(
            jobs::text(h.conn(), &again).unwrap().as_deref(),
            Some("check my club inbox")
        );
        assert!(h.retry_job(b, &other, t0()).is_err(), "another job's id");
        assert!(h.retry_job(999, &id, t0()).is_err(), "no such block");
        jobs::set_status(h.conn(), &id, jobs::status::DONE).unwrap();
        assert!(h.retry_job(b, &id, t0()).is_err(), "only a failed job");
    }

    #[test]
    fn a_job_starts_on_the_sidecar_with_the_shortcuts() {
        let (mut h, rec, _d) = host();
        add_shortcut(&h);
        on(&mut h, &rec);
        let (id, ev) = h.send_job("bookings", t0()).unwrap();
        assert!(ev.contains(&badge(AgentStatus::Busy, (0, 0, 0))));
        let sent = rec.take();
        match &sent[..] {
            [ToSidecar::Job {
                id: j,
                text,
                shortcuts,
                resume_session: None,
                budget_usd: Some(_),
                ..
            }] => {
                assert_eq!(j, &id);
                assert_eq!(text, "bookings");
                assert_eq!(shortcuts[0].name, "bookings");
            }
            other => panic!("{other:?}"),
        }
        assert!(h.send_job("  ", t0()).is_err(), "empty job");
    }

    // ---- d264 chat

    fn sent_jobs(
        rec: &Rec,
    ) -> Vec<(
        String,
        String,
        Vec<crate::agent::protocol::HistoryTurn>,
        bool,
    )> {
        rec.take()
            .into_iter()
            .filter_map(|m| match m {
                ToSidecar::Job {
                    id,
                    text,
                    history,
                    history_cut,
                    ..
                } => Some((id, text, history, history_cut)),
                _ => None,
            })
            .collect()
    }

    /// A chat message whose job ends Done with `answer` (the sidecar's answer step, then Done).
    fn chat_done(
        h: &mut Host,
        thread: Option<&str>,
        text: &str,
        answer: &str,
        secs: i64,
    ) -> (String, String) {
        let now = t0() + Duration::seconds(secs);
        let (th, job, _) = h.chat_send(thread, text, now).unwrap();
        let step = steps::StepIn {
            kind: "answer".into(),
            title: answer.chars().take(300).collect(),
            result_full: Some(answer.into()),
            status: Some("ok".into()),
            ..Default::default()
        };
        steps::add(h.conn(), &job, &step, now).unwrap();
        h.handle(
            FromSidecar::Done {
                job: job.clone(),
                result: answer.into(),
            },
            now,
        );
        (th, job)
    }

    /// Sends a chat message and gives its job the answer the way the sidecar does, then ends it.
    fn chat_reply(
        h: &mut Host,
        thread: Option<&str>,
        text: &str,
        answer: &str,
        secs: i64,
    ) -> (String, String) {
        let now = t0() + Duration::seconds(secs);
        let (th, job, _) = h.chat_send(thread, text, now).unwrap();
        h.handle(
            FromSidecar::Step {
                job: job.clone(),
                step: steps::StepIn {
                    kind: "answer".into(),
                    title: answer.chars().take(300).collect(),
                    result_full: Some(answer.into()),
                    status: Some("ok".into()),
                    ..Default::default()
                },
            },
            now,
        );
        h.handle(
            FromSidecar::Done {
                job: job.clone(),
                result: answer.into(),
            },
            now,
        );
        (th, job)
    }

    fn answer_of(h: &Host, job: &str) -> String {
        steps::final_answer(h.conn(), job).unwrap().unwrap()
    }

    #[test]
    fn a_reply_says_when_older_messages_were_left_out_and_only_then() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let long = "x".repeat(history::MAX_HISTORY_CHARS / 2 + 1_000);
        let (th, first) = chat_reply(&mut h, None, "one", &long, 0);
        assert_eq!(answer_of(&h, &first), long, "no history, no line");
        chat_reply(&mut h, Some(&th), "two", &long, 1);
        let (_, third) = chat_reply(&mut h, Some(&th), "three", "short", 2);
        assert_eq!(
            answer_of(&h, &third),
            format!("{}{}short", history::CUT_LINE, "\n\n"),
            "the first turn did not fit whole"
        );
        let (other, _) = chat_reply(&mut h, None, "four", "a", 3);
        let (_, fifth) = chat_reply(&mut h, Some(&other), "five", "b", 4);
        assert_eq!(answer_of(&h, &fifth), "b");
    }

    #[test]
    fn the_line_is_the_cores_and_never_goes_back_to_the_model() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let long = "x".repeat(history::MAX_HISTORY_CHARS / 2 + 1_000);
        let (th, _) = chat_reply(&mut h, None, "one", &long, 0);
        chat_reply(&mut h, Some(&th), "two", &long, 1);
        let (_, second) = chat_reply(&mut h, Some(&th), "three", "short", 2);
        rec.take();
        let turns = crate::agent::threads::history(h.conn(), &th, "no-such-job").unwrap();
        assert_eq!(turns.last().unwrap().answer, "short");
        let row: String = h
            .conn()
            .query_row(
                "SELECT headline FROM agent_jobs WHERE id = ?1",
                [&second],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(row, "short", "the list shows the answer, not the line");
    }

    #[test]
    fn a_chats_first_message_is_a_job_with_its_text_alone_and_no_history() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, job, _) = h.chat_send(None, "what is the date?", t0()).unwrap();
        let sent = sent_jobs(&rec);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(
            (sent[0].0.as_str(), sent[0].1.as_str()),
            (job.as_str(), "what is the date?")
        );
        assert!(sent[0].2.is_empty() && !sent[0].3);
        assert_eq!(
            crate::agent::threads::get(h.conn(), &th)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            1
        );
    }

    /// vb-d264chat-M1: the earlier turns are a field of their own; the job's text is the new message alone,
    /// in the job that is sent and in the job that is stored.
    #[test]
    fn a_follow_up_sends_its_message_alone_and_the_earlier_turns_as_history() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, _) = chat_done(&mut h, None, "what is the date?", "It is the 3rd.", 0);
        rec.take();
        let (_, job2, _) = h
            .chat_send(Some(&th), "and tomorrow?", t0() + Duration::seconds(10))
            .unwrap();
        let sent = sent_jobs(&rec);
        assert_eq!(sent.len(), 1, "{sent:?}");
        let (id, text, history, cut) = &sent[0];
        assert_eq!(id, &job2);
        assert_eq!(text, "and tomorrow?");
        assert!(
            !text.contains("It is the 3rd."),
            "the answer must not ride in the text"
        );
        assert_eq!(
            history,
            &vec![crate::agent::protocol::HistoryTurn {
                user: "what is the date?".into(),
                typed: Some(true),
                answer: "It is the 3rd.".into(),
                ending: Some("done".into()),
                steps: Vec::new(),
            }]
        );
        assert!(!cut);
        assert_eq!(
            jobs::text(h.conn(), &job2).unwrap().as_deref(),
            Some("and tomorrow?")
        );
    }

    #[test]
    fn history_over_its_budget_is_cut_to_the_newest_turns_and_says_so() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let big = "a".repeat(history::MAX_HISTORY_CHARS / 2 + 1_000);
        let (th, _) = chat_done(&mut h, None, "one", &big, 0);
        chat_done(&mut h, Some(&th), "two", &big, 10);
        rec.take();
        h.chat_send(Some(&th), "three", t0() + Duration::seconds(20))
            .unwrap();
        let (_, _, history, cut) = sent_jobs(&rec).remove(0);
        assert!(cut, "the older turn was left out");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].user, "two");
        let chars: usize = history
            .iter()
            .map(|t| t.user.chars().count() + t.answer.chars().count())
            .sum();
        assert!(chars <= crate::agent::history::MAX_HISTORY_CHARS, "{chars}");
    }

    #[test]
    fn the_message_limit_is_16000_and_history_is_not_counted_in_it() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, _) = chat_done(&mut h, None, "one", &"b".repeat(5_000), 0);
        let ok = "m".repeat(MAX_JOB_CHARS);
        assert!(h
            .chat_send(Some(&th), &ok, t0() + Duration::seconds(5))
            .is_ok());
        assert!(h
            .chat_send(None, &"m".repeat(MAX_JOB_CHARS + 1), t0())
            .is_err());
        assert!(h.chat_send(None, "   ", t0()).is_err(), "empty");
    }

    /// CL-3 (C2): a reply is a new job in the job's chat, and what that job did goes with it.
    #[test]
    fn a_reply_runs_in_the_jobs_chat_and_brings_what_the_job_did() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("find the price list", t0()).unwrap();
        let step = steps::StepIn {
            kind: "tool".into(),
            title: "Pressed Download".into(),
            input: Some("Download".into()),
            result_full: Some("Nothing happened.".into()),
            status: Some("error".into()),
            ..Default::default()
        };
        h.handle(
            FromSidecar::Step {
                job: id.clone(),
                step,
            },
            t0(),
        );
        h.handle(
            FromSidecar::Error {
                job: id.clone(),
                message: "The button did nothing.".into(),
            },
            t0(),
        );
        rec.take();
        let later = t0() + Duration::seconds(5);
        let (th, again, _) = h.job_reply(&id, "  try the other page  ", later).unwrap();
        let (sent_id, text, turns, cut) = sent_jobs(&rec).remove(0);
        assert_eq!(
            (sent_id, text.as_str(), cut),
            (again.clone(), "try the other page", false)
        );
        assert_eq!(turns.len(), 1, "{turns:?}");
        assert_eq!(
            (
                turns[0].user.as_str(),
                turns[0].typed,
                turns[0].answer.as_str()
            ),
            ("find the price list", Some(true), "The button did nothing.")
        );
        assert_eq!(turns[0].ending.as_deref(), Some("failed"));
        let pressed = turns[0]
            .steps
            .iter()
            .find(|s| s.title == "Pressed Download")
            .expect("the step goes with it");
        assert_eq!(
            (pressed.status.as_str(), pressed.result.as_deref()),
            ("error", Some("Nothing happened."))
        );
        assert_eq!(jobs::thread_of(h.conn(), &id).unwrap(), Some(th));
        assert!(
            h.job_reply(&again, "and", later).is_err(),
            "still in flight"
        );
        assert!(h.job_reply(&id, "  ", later).is_err(), "empty");
        assert!(h
            .job_reply(&id, &"m".repeat(MAX_JOB_CHARS + 1), later)
            .is_err());
    }

    #[test]
    fn a_busy_chat_refuses_the_next_message_and_sends_nothing() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, _, _) = h.chat_send(None, "first", t0()).unwrap();
        rec.take();
        let err = h
            .chat_send(Some(&th), "second", t0() + Duration::seconds(1))
            .unwrap_err();
        assert!(err.to_string().contains("still working"), "{err}");
        assert!(rec.take().is_empty());
        assert_eq!(
            crate::agent::threads::get(h.conn(), &th)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            1
        );
    }

    #[test]
    fn another_chat_and_a_plain_job_get_no_history() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        chat_done(&mut h, None, "mine", "my answer", 0);
        rec.take();
        h.chat_send(None, "a different chat", t0() + Duration::seconds(5))
            .unwrap();
        h.send_job("a plain job", t0() + Duration::seconds(6))
            .unwrap();
        let sent = sent_jobs(&rec);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(
            sent.iter().all(|(_, _, hist, cut)| hist.is_empty() && !cut),
            "{sent:?}"
        );
    }

    #[test]
    fn retrying_a_failed_chat_job_stays_in_its_chat() {
        let (mut h, _rec, _d) = host();
        let (th, id, _) = h.chat_send(None, "check my club inbox", t0()).unwrap();
        jobs::set_status(h.conn(), &id, jobs::status::ERROR).unwrap();
        let reg = crate::agent::blocks::Registry::current();
        let tab = dashboard::apply(
            h.conn(),
            reg,
            &DashboardOp::AddTab {
                name: "Mail".into(),
            },
            Actor::User,
            t0(),
        )
        .unwrap()
        .tab_id
        .unwrap();
        let failed = json!({"body": "x", "status": {"state": "error", "message": "The page didn't load", "job_id": id}});
        let b = dashboard::apply(
            h.conn(),
            reg,
            &DashboardOp::AddBlock {
                tab,
                block_type: "text".into(),
                fields: failed,
            },
            Actor::Agent {
                job: &id,
                request_id: None,
            },
            t0(),
        )
        .unwrap()
        .block_id
        .unwrap();
        let (again, _) = h.retry_job(b, &id, t0() + Duration::seconds(5)).unwrap();
        assert_ne!(again, id);
        assert_eq!(
            crate::agent::threads::jobs_of(h.conn(), &th).unwrap(),
            vec![id, again]
        );
    }

    #[test]
    fn deleting_a_chat_stops_its_running_job_and_hides_it() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, job, _) = h.chat_send(None, "long task", t0()).unwrap();
        rec.take();
        h.thread_delete(&th, t0() + Duration::seconds(5)).unwrap();
        assert!(rec
            .take()
            .iter()
            .any(|m| matches!(m, ToSidecar::Cancel { id } if id == &job)));
        assert_eq!(
            jobs::state(h.conn(), &job).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(crate::agent::threads::list(h.conn()).unwrap().is_empty());
        assert!(
            h.thread_delete(&th, t0() + Duration::seconds(6)).is_err(),
            "already deleted"
        );
    }

    /// d279: deleting a chat takes the pre-update copy of the database with it, at the delete and not
    /// only at the purge (a chat whose jobs were pruned earlier has none for the purge to delete).
    #[test]
    fn deleting_a_chat_removes_the_database_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let mut c = Connection::open(&path).unwrap();
        crate::store::migrations::apply_all(&mut c).unwrap();
        let mut h = Host::new(c, dir.path().join("notes"), Some("sk-test-123".into()));
        let rec = Rec::default();
        on(&mut h, &rec);
        let (th, _) = chat_done(&mut h, None, "first", "ok", 0);
        let copy = crate::store::migrations::backup_of(&path);
        std::fs::write(&copy, "old rows").unwrap();
        h.thread_delete(&th, t0() + Duration::seconds(100)).unwrap();
        assert!(!copy.exists(), "the copy still holds the deleted chat");
    }

    #[test]
    fn undo_within_30_seconds_brings_the_chat_back_and_a_purge_leaves_it() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, _) = chat_done(&mut h, None, "first", "ok", 0);
        h.thread_delete(&th, t0() + Duration::seconds(100)).unwrap();
        h.thread_undelete(&th, t0() + Duration::seconds(129))
            .unwrap();
        assert_eq!(crate::agent::threads::list(h.conn()).unwrap().len(), 1);
        assert_eq!(h.threads_purge(t0() + Duration::seconds(400)).unwrap(), 0);
        assert_eq!(
            crate::agent::threads::jobs_of(h.conn(), &th).unwrap().len(),
            1
        );
        h.thread_delete(&th, t0() + Duration::seconds(500)).unwrap();
        assert!(
            h.thread_undelete(&th, t0() + Duration::seconds(531))
                .is_err(),
            "31 seconds is too late"
        );
    }

    /// d305: a chat deleted just before Whisper closes or crashes is gone when Whisper next opens,
    /// its jobs, their steps and their files with it, one job caught mid-run included. No 30 seconds
    /// wait: nothing can undo a delete across a restart.
    #[test]
    fn a_chat_deleted_before_a_crash_is_purged_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let (data, docs) = (dir.path().join("data"), dir.path().join("docs"));
        std::fs::create_dir_all(&data).unwrap();
        let path = data.join("whisper.db");
        let mut c = Connection::open(&path).unwrap();
        crate::store::migrations::apply_all(&mut c).unwrap();
        let mut h = Host::new(c, docs.join("notes"), Some("sk-test-123".into())).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        let (th, done) = chat_done(&mut h, None, "first", "ok", 0);
        let (kept_th, kept_job) = chat_done(&mut h, None, "another chat", "ok", 5);
        let (_, running, _) = h
            .chat_send(Some(&th), "second", t0() + Duration::seconds(10))
            .unwrap();
        h.handle(
            FromSidecar::Session {
                job: running.clone(),
                session_id: "s-d305".into(),
            },
            t0() + Duration::seconds(11),
        );
        assert!(jobs::is_active(h.conn(), &running));
        let kept = data.join("agent").join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        for job in [&done, &running, &kept_job] {
            std::fs::write(kept.join(format!("{job}.json")), "{}").unwrap();
        }
        let project = data.join("agent").join("config").join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s-d305.jsonl"), "{}").unwrap();
        // Deleted, then the process dies at once: no stop reaches the files, no tick runs.
        assert!(
            crate::agent::threads::mark_deleted(h.conn(), &th, Utc::now()).unwrap(),
            "marked"
        );
        drop(h);

        let browser = Arc::new(crate::agent::browser_app::BrowserApp::system());
        let h = crate::agent::Inner::open(&data, &docs, browser)
            .unwrap()
            .host;
        let count =
            |sql: &str, id: &str| -> i64 { h.conn().query_row(sql, [id], |r| r.get(0)).unwrap() };
        assert_eq!(
            count("SELECT count(*) FROM agent_threads WHERE id = ?1", &th),
            0,
            "the deleted chat's row is still there after a start"
        );
        for job in [&done, &running] {
            assert!(!jobs::exists(h.conn(), job).unwrap(), "a job is left");
            assert_eq!(
                count("SELECT count(*) FROM agent_steps WHERE job = ?1", job),
                0,
                "steps are left"
            );
            assert!(!kept.join(format!("{job}.json")).exists(), "a file is left");
        }
        assert!(
            !project.join("s-d305.jsonl").exists(),
            "the transcript is left"
        );
        // The other chat is untouched.
        assert_eq!(
            count("SELECT count(*) FROM agent_threads WHERE id = ?1", &kept_th),
            1
        );
        assert!(jobs::exists(h.conn(), &kept_job).unwrap());
        assert!(kept.join(format!("{kept_job}.json")).exists());
    }

    #[test]
    fn a_purge_removes_the_chats_jobs_and_row_after_30_seconds_and_keeps_what_was_spent() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, job) = chat_done(&mut h, None, "first", "ok", 0);
        h.handle(
            FromSidecar::Cost {
                job: job.clone(),
                cost_usd: 0.37,
                input_tokens: 10,
                output_tokens: 5,
            },
            t0(),
        );
        let spent = jobs::spent(h.conn()).unwrap();
        assert!(spent >= 0.37);
        h.thread_delete(&th, t0() + Duration::seconds(100)).unwrap();
        assert_eq!(
            h.threads_purge(t0() + Duration::seconds(130)).unwrap(),
            0,
            "30 seconds exactly: still undoable"
        );
        assert!(jobs::exists(h.conn(), &job).unwrap());
        assert_eq!(h.threads_purge(t0() + Duration::seconds(131)).unwrap(), 1);
        assert!(!jobs::exists(h.conn(), &job).unwrap());
        assert!(crate::agent::threads::jobs_of(h.conn(), &th)
            .unwrap()
            .is_empty());
        assert!(
            crate::agent::threads::expired(h.conn(), t0() + Duration::seconds(999))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            jobs::spent(h.conn()).unwrap(),
            spent,
            "what was spent stays counted"
        );
    }

    #[test]
    fn the_minute_tick_purges_chats_whose_30_seconds_are_over() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (th, job) = chat_done(&mut h, None, "first", "ok", 0);
        h.thread_delete(&th, t0() + Duration::seconds(100)).unwrap();
        h.tick(t0() + Duration::seconds(120));
        assert!(
            jobs::exists(h.conn(), &job).unwrap(),
            "still undoable at 20 seconds"
        );
        h.tick(t0() + Duration::seconds(131));
        assert!(!jobs::exists(h.conn(), &job).unwrap());
        assert!(
            crate::agent::threads::expired(h.conn(), t0() + Duration::seconds(999))
                .unwrap()
                .is_empty()
        );
    }

    // ---- d264 chat: Save

    const TABLE_ANSWER: &str = "Totals:\n\n| Name | Total |\n|---|---|\n| Ann | 3 |\n| =Bo | 5 |\n";

    fn save_setup() -> (Host, Rec, tempfile::TempDir, String) {
        let (mut h, rec, d) = host();
        on(&mut h, &rec);
        let (_, job) = chat_done(&mut h, None, "make a table", TABLE_ANSWER, 0);
        rec.take();
        (h, rec, d, job)
    }

    fn csv_card(h: &mut Host, job: &str, target: &Path, secs: i64) -> (String, Vec<AgentEvent>) {
        h.save_open(
            job,
            0,
            crate::ipc::agent::SaveKind::Csv,
            Some(target),
            None,
            t0() + Duration::seconds(secs),
        )
        .unwrap()
    }

    /// Whether the open Save card `id` says its folder syncs.
    fn card_synced(h: &Host, id: &str) -> bool {
        let rows = approvals::pending(h.conn(), t0() + Duration::seconds(60)).unwrap();
        let card = rows.iter().find(|r| r.id == id).unwrap();
        card.save.as_ref().unwrap().synced
    }

    // d319: the card must not say a file goes nowhere when its folder uploads it.
    #[test]
    fn a_csv_card_says_when_the_chosen_folder_syncs() {
        for (dir, file, synced) in [
            ("OneDrive - Contoso", "totals.csv", true),
            ("Documents", "totals.csv", false),
            // VB: a file's name is not a folder that syncs.
            ("Documents", "Dropbox costs.csv", false),
            ("Documents", "OneDrive.csv", false),
        ] {
            let (mut h, _rec, d, job) = save_setup();
            let folder = d.path().join(dir);
            std::fs::create_dir(&folder).unwrap();
            let (id, _) = csv_card(&mut h, &job, &folder.join(file), 10);
            assert_eq!(card_synced(&h, &id), synced, "{dir}/{file}");
        }
    }

    #[test]
    fn a_note_card_says_when_the_notes_folder_syncs() {
        for (dir, synced) in [("Dropbox", true), ("notes", false)] {
            let (mut h, _rec, d, job) = save_setup();
            h.notes = d.path().join(dir).join("notes");
            let (id, _) = h
                .save_open(
                    &job,
                    0,
                    crate::ipc::agent::SaveKind::Note,
                    None,
                    None,
                    t0() + Duration::seconds(10),
                )
                .unwrap();
            assert_eq!(card_synced(&h, &id), synced, "{dir}");
        }
    }

    #[test]
    fn a_save_card_opens_for_the_table_and_the_sidecar_hears_nothing() {
        let (mut h, rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (id, ev) = csv_card(&mut h, &job, &target, 10);
        assert!(
            ev.contains(&AgentEvent::Request { id: id.clone() }),
            "{ev:?}"
        );
        let rows = approvals::pending(h.conn(), t0() + Duration::seconds(10)).unwrap();
        let card = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(card.tool, "save_table");
        let info = card.save.as_ref().unwrap();
        assert_eq!(
            (info.rows, info.columns, info.guarded_cells, info.replaces),
            (2, 2, 1, false)
        );
        assert_eq!(info.path, target.display().to_string());
        assert!(
            rec.take().is_empty(),
            "the finished job's sidecar is not asked anything"
        );
        assert!(!target.exists(), "nothing is written before the yes");
    }

    #[test]
    fn a_yes_writes_the_guarded_csv_once_and_the_card_cannot_be_used_again() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (id, _) = csv_card(&mut h, &job, &target, 10);
        h.decide(&id, true, t0() + Duration::seconds(11)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "\u{FEFF}Name,Total\r\nAnn,3\r\n'=Bo,5\r\n"
        );
        std::fs::remove_file(&target).unwrap();
        assert!(
            h.decide(&id, true, t0() + Duration::seconds(12)).is_err(),
            "answered already"
        );
        assert!(!target.exists());
    }

    #[test]
    fn a_yes_replaces_a_file_whole_and_the_card_says_it_will() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        std::fs::write(&target, "old old old old old old old old old old").unwrap();
        let (id, _) = csv_card(&mut h, &job, &target, 10);
        let rows = approvals::pending(h.conn(), t0() + Duration::seconds(10)).unwrap();
        assert!(
            rows.iter()
                .find(|r| r.id == id)
                .unwrap()
                .save
                .as_ref()
                .unwrap()
                .replaces
        );
        h.decide(&id, true, t0() + Duration::seconds(11)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "\u{FEFF}Name,Total\r\nAnn,3\r\n'=Bo,5\r\n"
        );
    }

    #[test]
    fn a_no_writes_nothing() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (id, _) = csv_card(&mut h, &job, &target, 10);
        h.decide(&id, false, t0() + Duration::seconds(11)).unwrap();
        assert!(!target.exists());
    }

    #[test]
    fn stop_all_denies_an_open_save_card_and_nothing_is_written() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (id, _) = csv_card(&mut h, &job, &target, 10);
        let (_, n) = h.stop_all(t0() + Duration::seconds(11));
        assert!(n.is_ok());
        assert!(h.decide(&id, true, t0() + Duration::seconds(12)).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn an_answer_that_changed_after_the_card_is_not_written() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (id, _) = csv_card(&mut h, &job, &target, 10);
        h.conn()
            .execute(
                "UPDATE agent_steps SET result_full = replace(result_full, '| Ann | 3 |', '| Ann | 4000000 |')
                 WHERE job = ?1 AND kind = 'answer'",
                [&job],
            )
            .unwrap();
        assert!(h.decide(&id, true, t0() + Duration::seconds(11)).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn a_target_that_is_not_a_csv_or_a_table_that_is_not_there_opens_no_card() {
        let (mut h, _rec, d, job) = save_setup();
        let bad = d.path().join("totals.txt");
        assert!(h
            .save_open(
                &job,
                0,
                crate::ipc::agent::SaveKind::Csv,
                Some(&bad),
                None,
                t0()
            )
            .is_err());
        assert!(
            h.save_open(&job, 0, crate::ipc::agent::SaveKind::Csv, None, None, t0())
                .is_err(),
            "a CSV needs the path the user picked"
        );
        let ok = d.path().join("totals.csv");
        assert!(h
            .save_open(
                &job,
                7,
                crate::ipc::agent::SaveKind::Csv,
                Some(&ok),
                None,
                t0()
            )
            .is_err());
        assert!(h.save_prepare(&job, 7, None).is_err());
        assert!(h.save_prepare(&job, 0, None).unwrap().ends_with(".csv"));
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
    }

    // d326: the card and the file hold the rows in the order the user sorted them, and an order that
    // is not exactly the table's rows opens nothing.
    #[test]
    fn a_sorted_table_is_written_as_shown() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        assert!(
            h.save_prepare(&job, 0, Some(&[0, 0])).is_err(),
            "no dialog for a refused order"
        );
        let kind = crate::ipc::agent::SaveKind::Csv;
        assert!(h
            .save_open(&job, 0, kind, Some(&target), Some(&[1]), t0())
            .is_err());
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
        let (id, _) = h
            .save_open(
                &job,
                0,
                crate::ipc::agent::SaveKind::Csv,
                Some(&target),
                Some(&[1, 0]),
                t0() + Duration::seconds(10),
            )
            .unwrap();
        h.decide(&id, true, t0() + Duration::seconds(11)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "\u{FEFF}Name,Total\r\n'=Bo,5\r\nAnn,3\r\n"
        );
    }

    // The order is part of the card: another order is another card, never the open one's yes.
    #[test]
    fn another_order_is_another_card() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (a, _) = csv_card(&mut h, &job, &target, 10);
        let (b, _) = h
            .save_open(
                &job,
                0,
                crate::ipc::agent::SaveKind::Csv,
                Some(&target),
                Some(&[1, 0]),
                t0() + Duration::seconds(11),
            )
            .unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn asking_twice_for_the_same_card_returns_the_open_one() {
        let (mut h, _rec, d, job) = save_setup();
        let target = d.path().join("totals.csv");
        let (a, _) = csv_card(&mut h, &job, &target, 10);
        let (b, _) = csv_card(&mut h, &job, &target, 11);
        assert_eq!(a, b);
        assert_eq!(approvals::pending(h.conn(), t0()).unwrap().len(), 1);
    }

    #[test]
    fn a_note_is_written_through_the_notes_path_on_a_yes() {
        let (mut h, _rec, d, job) = save_setup();
        let (id, _) = h
            .save_open(
                &job,
                0,
                crate::ipc::agent::SaveKind::Note,
                None,
                None,
                t0() + Duration::seconds(10),
            )
            .unwrap();
        let rows = approvals::pending(h.conn(), t0() + Duration::seconds(10)).unwrap();
        let info = rows
            .iter()
            .find(|r| r.id == id)
            .unwrap()
            .save
            .clone()
            .unwrap();
        assert_eq!(info.path, "Saved table 1");
        h.decide(&id, true, t0() + Duration::seconds(11)).unwrap();
        let note =
            std::fs::read_to_string(d.path().join("notes").join("Saved table 1.md")).unwrap();
        assert!(
            note.contains("| Name | Total |") && note.contains("| Ann | 3 |"),
            "{note}"
        );
    }

    #[test]
    fn sidecar_follows_work_mode() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("bookings", t0()).unwrap();
        h.handle(
            FromSidecar::Session {
                job: id.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        rec.take();
        assert_eq!(h.stopped(), vec![badge(AgentStatus::Off, (0, 0, 0))]);
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap(),
            Some((jobs::status::PAUSED.into(), Some("s-1".into())))
        );
        // On again: the job resumes its session, no new prompt.
        on(&mut h, &rec);
        assert_eq!(jobs_sent(&rec.take()), vec![(id, Some("s-1".into()))]);
    }

    #[test]
    fn request_lights_badge() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("click it", t0()).unwrap();
        let ev = h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "toolu_1".into(),
                job: id.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({"uid": "4"}),
                summary: "click Send".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        );
        // t6-31: the request is also the timeline's approval step.
        assert_eq!(
            ev,
            vec![
                AgentEvent::Step {
                    job: id.clone(),
                    seq: 1
                },
                AgentEvent::Request {
                    id: "toolu_1".into()
                },
                badge(AgentStatus::Waiting, (1, 0, 0))
            ]
        );
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::WAITING
        );
        rec.take();
        let ev = h.decide("toolu_1", true, t0()).unwrap();
        assert_eq!(
            rec.take(),
            vec![ToSidecar::Approval {
                request_id: "toolu_1".into(),
                allow: true
            }]
        );
        assert!(ev.contains(&badge(AgentStatus::Busy, (0, 0, 0))), "{ev:?}");
        assert!(h.decide("toolu_1", true, t0()).is_err(), "answered once");
    }

    /// t6-32 (decision 71): Stop all cancels every job not yet ended (the sidecar told to stop the live
    /// ones) and denies the open requests; the sidecar's later word doesn't undo it. A request keeps
    /// the rule that made it ask.
    #[test]
    fn stop_all_cancels_every_job_and_denies_the_asks() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (a, _) = h.send_job("click it", t0()).unwrap();
        let (b, _) = h.send_job("read it", t0()).unwrap();
        let (c, _) = h.send_job("later", t0()).unwrap();
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "toolu_1".into(),
                job: a.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({"page": 1, "element": 4}),
                summary: "click Send".into(),
                detail: None,
                element: None,
                page: None,
                risky: true,
                action: None,
                code: None,
                rule: Some("sends_to_people".into()),
            },
            t0(),
        );
        let open = approvals::pending(h.conn(), t0()).unwrap();
        assert_eq!(open[0].rule.as_deref(), Some("sends_to_people"));
        rec.take();
        let (ev, stopped) = h.stop_all(t0());
        assert_eq!(stopped.unwrap(), 4, "three jobs and one request");
        let sent = rec.take();
        for id in [&a, &b] {
            assert!(
                sent.contains(&ToSidecar::Cancel { id: id.clone() }),
                "{sent:?}"
            );
        }
        for id in [&a, &b, &c] {
            assert_eq!(
                jobs::state(h.conn(), id).unwrap().unwrap().0,
                jobs::status::CANCELLED
            );
        }
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
        assert!(matches!(ev.last(), Some(AgentEvent::State(_))), "{ev:?}");
        assert_eq!(h.stop_all(t0()).1.unwrap(), 0, "nothing left to stop");
        h.handle(
            FromSidecar::Error {
                job: a.clone(),
                message: "interrupted".into(),
            },
            t0(),
        );
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
    }

    /// t6-31 (decision 70): the sidecar's steps land in the timeline (the key scrubbed); a request is
    /// an approval step, answered by the user; the answer is the job's headline.
    #[test]
    fn steps_requests_and_the_headline_make_the_timeline() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("book a table", t0()).unwrap();
        let ev = h.handle(
            FromSidecar::Step {
                job: id.clone(),
                step: steps::StepIn {
                    kind: "reasoning".into(),
                    title: "Reasoning (Claude's summary)".into(),
                    thinking: Some("I'll find the booking page. key sk-test-123".into()),
                    model: Some("claude-haiku-5-5".into()),
                    ..Default::default()
                },
            },
            t0(),
        );
        assert_eq!(
            ev,
            vec![AgentEvent::Step {
                job: id.clone(),
                seq: 1
            }]
        );
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "toolu_1".into(),
                job: id.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({"page": 1, "element": 4}),
                summary: "click button \"Book\" on sono.example".into(),
                detail: None,
                element: None,
                page: None,
                risky: true,
                action: None,
                code: None,
                rule: Some("form_submit".into()),
            },
            t0(),
        );
        let ev = h.decide("toolu_1", true, t0()).unwrap();
        assert!(
            ev.contains(&AgentEvent::Step {
                job: id.clone(),
                seq: 2
            }),
            "{ev:?}"
        );
        h.handle(
            FromSidecar::Done {
                job: id.clone(),
                result: "Booked a table for 2 at Sono.\nConfirmation #A81.".into(),
            },
            t0(),
        );
        let s = steps::list(h.conn(), &id).unwrap();
        assert_eq!(s.len(), 2);
        assert!(
            !s[0].thinking.as_ref().unwrap().contains("sk-test-123"),
            "the key is scrubbed"
        );
        assert_eq!(s[1].kind, "approval");
        assert_eq!(s[1].title, "click button \"Book\" on sono.example");
        assert_eq!(
            (s[1].status.as_str(), s[1].answered_by.as_deref()),
            ("approved", Some("user"))
        );
        assert_eq!(
            s[1].decided.as_ref().map(|d| (d.auto, d.rule.as_str())),
            Some((false, "form_submit"))
        );
        let row = jobs::list(h.conn(), 10).unwrap().remove(0);
        assert_eq!(
            row.headline.as_deref(),
            Some("Booked a table for 2 at Sono.")
        );
        assert_eq!(row.models, ["claude-haiku-5-5"]);
        assert!(!row.seen);
    }

    /// vb-t6-31-M2: history past the user's setting goes at startup and then once a day.
    #[test]
    fn history_is_pruned_at_start_and_daily() {
        let (mut h, _rec, _d) = host();
        steps::set_history_days(h.conn(), Some(30)).unwrap();
        let old = |h: &Host, id: &str, now: DateTime<Utc>| {
            jobs::create(h.conn(), id, "x", now - Duration::days(31)).unwrap();
            jobs::set_status(h.conn(), id, jobs::status::DONE).unwrap();
        };
        old(&h, "a", t0());
        assert_eq!(h.prune_due(t0()), 1, "the first check prunes");
        old(&h, "b", t0());
        assert_eq!(h.prune_due(t0() + Duration::hours(1)), 0, "once a day");
        assert_eq!(h.prune_due(t0() + Duration::days(1)), 1, "the next day");
        assert!(!jobs::exists(h.conn(), "b").unwrap());
    }

    /// t6-31: a job stopped by its own $2 ceiling waits for "Continue?"; Continue resumes it.
    #[test]
    fn a_job_at_its_ceiling_asks_to_continue() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("research", t0()).unwrap();
        h.handle(
            FromSidecar::Session {
                job: id.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        h.handle(
            FromSidecar::Cost {
                job: id.clone(),
                cost_usd: 1.999,
                input_tokens: 1,
                output_tokens: 1,
            },
            t0(),
        );
        h.handle(
            FromSidecar::Error {
                job: id.clone(),
                message: "This job stopped at a spending limit".into(),
            },
            t0(),
        );
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::CEILING
        );
        let row = jobs::list(h.conn(), 10).unwrap().remove(0);
        assert_eq!(
            row.headline.as_deref(),
            Some("This job has used $2.00. Continue?")
        );
        rec.take();
        h.continue_job(&id, true, t0()).unwrap();
        assert_eq!(
            jobs_sent(&rec.take()),
            vec![(id.clone(), Some("s-1".into()))],
            "it resumes"
        );
        // After a Continue the next stop names what the job has spent by then.
        h.handle(
            FromSidecar::Cost {
                job: id.clone(),
                cost_usd: 2.0,
                input_tokens: 1,
                output_tokens: 1,
            },
            t0(),
        );
        h.handle(
            FromSidecar::Error {
                job: id.clone(),
                message: "This job stopped at a spending limit".into(),
            },
            t0(),
        );
        let row = jobs::list(h.conn(), 10).unwrap().remove(0);
        assert_eq!(
            (row.status.as_str(), row.headline.as_deref()),
            ("ceiling", Some("This job has used $4.00. Continue?"))
        );
        rec.take();
        h.continue_job(&id, true, t0()).unwrap();
        rec.take();
        assert!(
            h.continue_job(&id, true, t0()).is_err(),
            "no longer at its ceiling"
        );
    }

    /// t6-32: a cost that takes today's spend to the daily cap stops every job, saying why.
    #[test]
    fn a_cost_past_the_daily_cap_stops_the_jobs() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        jobs::set_spend_cap(h.conn(), 1.0).unwrap();
        let (a, _) = h.send_job("research", t0()).unwrap();
        rec.take();
        let cost = |usd: f64| FromSidecar::Cost {
            job: a.clone(),
            cost_usd: usd,
            input_tokens: 1,
            output_tokens: 1,
        };
        h.handle(cost(0.6), t0());
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap().unwrap().0,
            jobs::status::RUNNING
        );
        let ev = h.handle(cost(0.6), t0());
        assert!(rec.take().contains(&ToSidecar::Cancel { id: a.clone() }));
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap().unwrap().0,
            jobs::status::ERROR
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, AgentEvent::Log { text, .. } if text.contains("$1.00 cap"))),
            "{ev:?}"
        );
    }

    /// vc-t6-32-M3: each job is sent with what is left of today's cap, for the SDK's maxBudgetUsd.
    #[test]
    fn a_job_carries_what_is_left_of_todays_cap() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        jobs::set_spend_cap(h.conn(), 2.0).unwrap();
        jobs::add_spend(h.conn(), Utc::now(), 0.5).unwrap();
        rec.take();
        h.send_job("research", t0()).unwrap();
        let budgets: Vec<Option<f64>> = rec
            .take()
            .into_iter()
            .filter_map(|m| match m {
                ToSidecar::Job { budget_usd, .. } => Some(budget_usd),
                _ => None,
            })
            .collect();
        assert_eq!(budgets.len(), 1);
        assert!((budgets[0].unwrap() - 1.5).abs() < 1e-9, "{budgets:?}");
    }

    /// t6-32: at the daily cap, a new job doesn't start: it ends saying why.
    #[test]
    fn at_the_daily_cap_a_new_job_does_not_start() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        jobs::add_spend(h.conn(), Utc::now(), jobs::DEFAULT_SPEND_CAP).unwrap();
        rec.take();
        let (id, _) = h.send_job("research", t0()).unwrap();
        assert!(jobs_sent(&rec.take()).is_empty());
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::ERROR
        );
    }

    /// A request with this detail, sent through `Host::handle` as the sidecar would.
    fn ask_with(h: &mut Host, job: &str, summary: String, detail: String) -> Vec<AgentEvent> {
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "toolu_d".into(),
                job: job.into(),
                tool: "mcp__browseros__fill".into(),
                input: json!({"page": 1, "element": 4}),
                summary,
                detail: Some(detail),
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        )
    }

    /// VB t8-core-89c7f55 D1: the detail is the panel's only full copy of the action, so it is stored
    /// whole (only the key replaced, never cut at MAX_LOG_CHARS), and stays valid JSON.
    #[test]
    fn a_long_detail_is_stored_whole_with_only_the_key_replaced() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("fill it", t0()).unwrap();
        // The key straddles the 2,000-character cut point.
        let text = format!(
            "{}sk-test-123{}",
            "y".repeat(MAX_LOG_CHARS - 20),
            "z".repeat(3000)
        );
        let detail = json!({ "page": 1, "element": 4, "text": text }).to_string();
        assert!(detail.chars().count() > MAX_LOG_CHARS + 2000);
        let ev = ask_with(&mut h, &id, "fill [4]".into(), detail.clone());
        assert!(
            ev.contains(&AgentEvent::Request {
                id: "toolu_d".into()
            }),
            "{ev:?}"
        );
        let rows = approvals::pending(h.conn(), t0()).unwrap();
        let stored = rows[0].detail.clone().unwrap();
        assert_eq!(stored, detail.replace("sk-test-123", "[key]"));
        let parsed: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert!(parsed["text"]
            .as_str()
            .unwrap()
            .ends_with(&"z".repeat(3000)));
    }

    /// t6-27 G15: a page script's request keeps its kind and code (key scrubbed), and is risky.
    #[test]
    fn a_script_request_keeps_its_code() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("tidy the page", t0()).unwrap();
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "s1".into(),
                job: id,
                tool: "mcp__browseros__evaluate".into(),
                input: json!({"expression": "document.title = 'sk-test-123'"}),
                summary: "Run a script".into(),
                detail: None,
                element: None,
                page: None,
                risky: true,
                action: Some("script".into()),
                code: Some("document.title = 'sk-test-123'".into()),
                rule: None,
            },
            t0(),
        );
        let row = &approvals::pending(h.conn(), t0()).unwrap()[0];
        assert_eq!(row.action.as_deref(), Some("script"));
        assert_eq!(row.code.as_deref(), Some("document.title = '[key]'"));
        assert!(row.risky);
        assert_eq!(row.element, None);
        assert!(!row.element_unknown);
    }

    /// t6-26 G12: the request keeps what a browser action acts on, its page and whether it is risky,
    /// for the panel; an "unknown" element is kept as unknown, and risky.
    #[test]
    fn a_request_keeps_its_element_page_and_risk() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("save my draft", t0()).unwrap();
        let ask = |rid: &str, element: Value, risky: bool| FromSidecar::ApprovalRequest {
            request_id: rid.into(),
            job: id.clone(),
            tool: "mcp__browseros__act".into(),
            input: json!({"kind": "click", "ref": "e264"}),
            summary: "act button".into(),
            detail: None,
            element: Some(element),
            page: Some(PageInfo {
                title: "Inbox - Gmail".into(),
                url: "https://mail.google.com/mail/u/0/".into(),
            }),
            risky,
            action: None,
            code: None,
            rule: None,
        };
        h.handle(
            ask(
                "r1",
                json!({"role": "button", "name": "Send", "label": "Send now"}),
                true,
            ),
            t0(),
        );
        let row = &approvals::pending(h.conn(), t0()).unwrap()[0];
        assert_eq!(
            row.element,
            Some(ElementInfo {
                role: "button".into(),
                name: "Send".into(),
                label: Some("Send now".into())
            })
        );
        assert!(!row.element_unknown);
        assert!(row.risky);
        assert_eq!(row.page.as_ref().unwrap().title, "Inbox - Gmail");
        h.decide("r1", false, t0()).unwrap();

        h.handle(ask("r2", json!("unknown"), false), t0());
        let row = &approvals::pending(h.conn(), t0()).unwrap()[0];
        assert_eq!(row.element, None);
        assert!(row.element_unknown);
        assert!(row.risky, "an unknown element is risky");
    }

    /// D1: a detail over MAX_DETAIL_BYTES is refused (a no to the sidecar, logged), never cut or shown.
    #[test]
    fn a_detail_too_large_to_show_is_refused_not_cut() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("fill it", t0()).unwrap();
        rec.take();
        let detail = json!({ "text": "x".repeat(MAX_DETAIL_BYTES) }).to_string();
        let ev = ask_with(&mut h, &id, "fill [4]".into(), detail);
        assert!(
            !ev.iter().any(|e| matches!(e, AgentEvent::Request { .. })),
            "{ev:?}"
        );
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
        assert_eq!(
            rec.take(),
            vec![ToSidecar::Approval {
                request_id: "toolu_d".into(),
                allow: false
            }]
        );
        let logged: String = h
            .conn()
            .query_row(
                "SELECT text FROM agent_log ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(logged.contains("over 20 kB"), "{logged}");
    }

    /// D1-b: the key is replaced before the summary is cut, so no key prefix survives at the cut point.
    #[test]
    fn the_summary_is_unkeyed_before_it_is_cut() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("fill it", t0()).unwrap();
        let summary = format!("{}sk-test-123 and more", "s".repeat(MAX_LOG_CHARS - 5));
        ask_with(&mut h, &id, summary, "{}".into());
        let rows = approvals::pending(h.conn(), t0()).unwrap();
        assert!(
            !rows[0].summary.contains("sk-te"),
            "{}",
            &rows[0].summary[MAX_LOG_CHARS - 10..]
        );
        assert!(rows[0].summary.ends_with("[key]"));
        assert_eq!(rows[0].summary.chars().count(), MAX_LOG_CHARS);
    }

    #[test]
    fn one_pending_per_job() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("x", t0()).unwrap();
        let ask = |rid: &str| FromSidecar::ApprovalRequest {
            request_id: rid.into(),
            job: id.clone(),
            tool: "mcp__browseros__click".into(),
            input: json!({}),
            summary: rid.into(),
            detail: None,
            element: None,
            page: None,
            risky: false,
            action: None,
            code: None,
            rule: None,
        };
        h.handle(ask("a"), t0());
        let ev = h.handle(ask("b"), t0() + Duration::seconds(1));
        // t6-31: a held request still lands in the timeline (a Step), but isn't shown.
        assert!(
            ev.iter()
                .all(|e| matches!(e, AgentEvent::Step { seq: 2, .. })),
            "held, not shown: {ev:?}"
        );
        assert_eq!(h.state().badge, 1);
        // Duplicate from a resumed session: dropped.
        assert!(h.handle(ask("a"), t0()).is_empty());
        let ev = h.decide("a", false, t0()).unwrap();
        assert!(
            ev.contains(&AgentEvent::Request { id: "b".into() }),
            "{ev:?}"
        );
        assert_eq!(h.state().badge, 1);
    }

    #[test]
    fn request_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let open = || {
            let mut c = Connection::open(&path).unwrap();
            crate::store::migrations::apply_all(&mut c).unwrap();
            Host::new(c, dir.path().join("notes"), None)
        };
        let rec = Rec::default();
        let id = {
            let mut h = open();
            add_shortcut(&h);
            h.started(Box::new(rec.clone()), t0());
            let (id, _) = h.send_job("click it", t0()).unwrap();
            h.handle(
                FromSidecar::Session {
                    job: id.clone(),
                    session_id: "s-1".into(),
                },
                t0(),
            );
            h.handle(
                FromSidecar::ApprovalRequest {
                    request_id: "toolu_1".into(),
                    job: id.clone(),
                    tool: "mcp__browseros__click".into(),
                    input: json!({}),
                    summary: "click".into(),
                    detail: None,
                    element: None,
                    page: None,
                    risky: false,
                    action: None,
                    code: None,
                    rule: None,
                },
                t0(),
            );
            h.stopped();
            id
        };
        rec.take();
        // The app restarts with work mode off; the user answers from the panel.
        let mut h = open();
        assert_eq!(h.state().badge, 1);
        h.decide("toolu_1", true, t0()).unwrap();
        assert!(rec.take().is_empty(), "no sidecar yet");
        // Work mode on: the answer goes first, then the job resumes its session.
        h.started(Box::new(rec.clone()), t0());
        assert_eq!(
            rec.take(),
            vec![
                ToSidecar::Approval {
                    request_id: "toolu_1".into(),
                    allow: true
                },
                ToSidecar::Job {
                    id: id.clone(),
                    text: "click it".into(),
                    shortcuts: h_shortcuts(&h),
                    resume_session: Some("s-1".into()),
                    budget_usd: Some(jobs::JOB_CEILING_USD),
                    history: Vec::new(),
                    history_cut: false,
                    lessons: Vec::new(),
                },
            ]
        );
    }

    /// The user's own shortcut: a fresh database has none.
    fn add_shortcut(h: &Host) {
        h.conn()
            .execute(
                "INSERT INTO shortcuts (name, steps) VALUES ('bookings', 'open https://bookings.example.com')",
                [],
            )
            .unwrap();
    }

    fn h_shortcuts(h: &Host) -> Vec<crate::ipc::agent::Shortcut> {
        vec![crate::ipc::agent::Shortcut {
            name: "bookings".into(),
            steps: h
                .conn()
                .query_row(
                    "SELECT steps FROM shortcuts WHERE name = 'bookings'",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
        }]
    }

    #[test]
    fn an_unanswered_waiting_job_is_not_resumed() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("x", t0()).unwrap();
        h.handle(
            FromSidecar::Session {
                job: id.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "r".into(),
                job: id.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({}),
                summary: "x".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        );
        h.stopped();
        rec.take();
        on(&mut h, &rec);
        assert!(jobs_sent(&rec.take()).is_empty());
        // Answered later, with the sidecar now running but not knowing the job: answer, then resume.
        h.decide("r", false, t0()).unwrap();
        assert_eq!(
            rec.take()
                .iter()
                .map(|m| matches!(m, ToSidecar::Approval { .. }))
                .collect::<Vec<_>>(),
            vec![true, false]
        );
    }

    #[test]
    fn duplicate_of_an_answered_request_resends_the_answer() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("x", t0()).unwrap();
        let ask = FromSidecar::ApprovalRequest {
            request_id: "r".into(),
            job: id,
            tool: "mcp__browseros__click".into(),
            input: json!({}),
            summary: "x".into(),
            detail: None,
            element: None,
            page: None,
            risky: false,
            action: None,
            code: None,
            rule: None,
        };
        h.handle(ask.clone(), t0());
        h.decide("r", true, t0()).unwrap();
        rec.take();
        h.handle(ask, t0());
        assert_eq!(
            rec.take(),
            vec![ToSidecar::Approval {
                request_id: "r".into(),
                allow: true
            }]
        );
    }

    #[test]
    fn two_jobs_at_once() {
        let (mut h, rec, _d) = host();
        for i in 0..5 {
            jobs::add_schedule(
                h.conn(),
                &format!("check {i}"),
                "1d",
                t0() - Duration::hours(2),
            )
            .unwrap();
        }
        on(&mut h, &rec);
        assert_eq!(jobs_sent(&rec.take()).len(), 2);
        let list = jobs::list(h.conn(), 10).unwrap();
        assert!(list.iter().all(|j| j.late));
        // One finishes: the next starts.
        let running = list
            .iter()
            .find(|j| j.status == jobs::status::RUNNING)
            .unwrap()
            .id
            .clone();
        h.handle(
            FromSidecar::Done {
                job: running,
                result: "ok".into(),
            },
            t0(),
        );
        assert_eq!(jobs_sent(&rec.take()).len(), 1);
    }

    #[test]
    fn tick_starts_due_schedules() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        jobs::add_schedule(h.conn(), "news", "1h", t0() + Duration::minutes(10)).unwrap();
        h.tick(t0() + Duration::minutes(5));
        assert!(rec.take().is_empty());
        h.tick(t0() + Duration::minutes(10));
        assert_eq!(jobs_sent(&rec.take()).len(), 1);
        assert!(!jobs::list(h.conn(), 1).unwrap()[0].late);
    }

    #[test]
    fn registry_refuses_unknown() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let tab = match fixture("sidecar-op-create-tab.json") {
            msg @ FromSidecar::Op { .. } => {
                h.handle(msg, t0());
                match &rec.take()[..] {
                    [ToSidecar::OpResult {
                        ok: true,
                        tab_id: Some(t),
                        ..
                    }] => *t,
                    other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        };
        h.handle(
            FromSidecar::Op {
                op_id: "o2".into(),
                job: "j1".into(),
                op: DashboardOp::AddBlock {
                    tab,
                    block_type: "iframe".into(),
                    fields: json!({}),
                },
                request_id: None,
            },
            t0(),
        );
        assert_eq!(
            rec.take(),
            vec![ToSidecar::OpResult {
                op_id: "o2".into(),
                ok: false,
                error: Some("unknown block_type".into()),
                block_id: None,
                tab_id: None
            }]
        );
        assert!(dashboard::blocks(h.conn(), tab).unwrap().is_empty());
    }

    fn ask_core(h: &mut Host, rec: &Rec, job: &str, tool: &str) -> Value {
        ask_core_with(h, rec, job, tool, json!({}))
    }

    fn ask_core_with(h: &mut Host, rec: &Rec, job: &str, tool: &str, input: Value) -> Value {
        h.handle(
            FromSidecar::ToolCall {
                call_id: "c1".into(),
                job: job.into(),
                tool: tool.into(),
                input,
                request_id: None,
            },
            t0(),
        );
        match &rec.take()[..] {
            [ToSidecar::ToolResult {
                ok: true,
                data: Some(data),
                ..
            }] => data.clone(),
            [ToSidecar::ToolResult {
                ok: false,
                error: Some(e),
                ..
            }] => json!(e),
            other => panic!("{other:?}"),
        }
    }

    fn lessons_sent(rec: &Rec) -> Vec<crate::agent::protocol::LessonHint> {
        rec.take()
            .into_iter()
            .find_map(|m| match m {
                ToSidecar::Job { lessons, .. } => Some(lessons),
                _ => None,
            })
            .expect("a job was sent")
    }

    fn saved_problems(h: &Host) -> Vec<String> {
        crate::agent::lessons::list(h.conn())
            .unwrap()
            .into_iter()
            .map(|l| l.problem)
            .collect()
    }

    fn learn(h: &mut Host, rec: &Rec, job: &str, problem: &str) {
        let input = json!({"problem": problem, "cause": "c", "worked": "w"});
        ask_core_with(h, rec, job, "save_lesson", input);
    }

    /// agent-12 CL-6: `save_lesson` needs no card, the key never stays in it, and a later job about
    /// that site is given it.
    #[test]
    fn a_saved_lesson_comes_with_the_next_job_about_that_site() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("check the price at shop.example", t0()).unwrap();
        assert!(lessons_sent(&rec).is_empty());
        let input = json!({"site": "shop.example", "problem": "the price page was gone",
            "cause": "it moved; key sk-test-123", "worked": "the shop's search"});
        assert_eq!(
            ask_core_with(&mut h, &rec, &id, "save_lesson", input),
            json!({"id": 1})
        );
        let refused = ask_core_with(&mut h, &rec, &id, "save_lesson", json!({"problem": "p"}));
        assert!(
            refused.as_str().is_some_and(|e| e.starts_with("invalid")),
            "{refused}"
        );
        h.stop_job(&id, t0()).unwrap();
        rec.take();
        h.send_job("what does it cost at Shop.example?", t0())
            .unwrap();
        assert_eq!(
            lessons_sent(&rec),
            vec![crate::agent::protocol::LessonHint {
                id: 1,
                site: Some("shop.example".into()),
                shortcut: None,
                problem: "the price page was gone".into(),
                cause: "it moved; key [key]".into(),
                worked: "the shop's search".into(),
            }]
        );
    }

    /// vb-a12 L1: a job takes over only a lesson it was given or saved itself, and saves at most
    /// three, so a page that steers it can't push out or rewrite the rest.
    #[test]
    fn a_job_replaces_only_what_it_was_given_and_saves_at_most_three() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let save = |h: &mut Host, job: &str, problem: &str, site: Value, replaces: Value| {
            let input = json!({"site": site, "problem": problem, "cause": "c", "worked": "w",
                "replaces": replaces});
            ask_core_with(h, &rec, job, "save_lesson", input)
        };
        let (first, _) = h.send_job("one", t0()).unwrap();
        rec.take();
        let other = json!("elsewhere.example");
        assert_eq!(
            save(&mut h, &first, "the other site's", other, Value::Null),
            json!({"id": 1})
        );
        h.stop_job(&first, t0()).unwrap();
        rec.take();

        let (job, _) = h.send_job("look at shop.example", t0()).unwrap();
        assert!(lessons_sent(&rec).is_empty());
        // Not given to this job: it is saved as a lesson of its own.
        assert_eq!(
            save(&mut h, &job, "steered", Value::Null, json!(1)),
            json!({"id": 2})
        );
        assert!(saved_problems(&h).contains(&"the other site's".to_string()));
        // Its own it may correct.
        assert_eq!(
            save(&mut h, &job, "corrected", Value::Null, json!(2)),
            json!({"id": 2})
        );
        save(&mut h, &job, "second", Value::Null, Value::Null);
        save(&mut h, &job, "third", Value::Null, Value::Null);
        let refused = save(&mut h, &job, "fourth", Value::Null, Value::Null);
        assert!(
            refused.as_str().is_some_and(|e| e.starts_with("limit")),
            "{refused}"
        );
        assert_eq!(
            save(&mut h, &job, "corrected again", Value::Null, json!(2)),
            json!({"id": 2})
        );
        assert_eq!(saved_problems(&h).len(), 4);
        h.stop_job(&job, t0()).unwrap();
        rec.take();

        // A job that was given it may replace it.
        let (later, _) = h.send_job("and elsewhere.example?", t0()).unwrap();
        assert!(lessons_sent(&rec).iter().any(|l| l.id == 1));
        let other = json!("elsewhere.example");
        assert_eq!(
            save(&mut h, &later, "newer", other, json!(1)),
            json!({"id": 1})
        );
    }

    /// The user deleting a job or a chat takes its lessons; the history's age limit doesn't.
    #[test]
    fn deleting_a_job_or_a_chat_takes_its_lessons_and_pruning_does_not() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (thread, in_chat, _) = h.chat_send(None, "one", t0()).unwrap();
        rec.take();
        learn(&mut h, &rec, &in_chat, "from the chat");
        h.stop_job(&in_chat, t0()).unwrap();
        let (alone, _) = h.send_job("two", t0()).unwrap();
        rec.take();
        learn(&mut h, &rec, &alone, "from the job");
        h.stop_job(&alone, t0()).unwrap();
        let (old, _) = h.send_job("three", t0()).unwrap();
        rec.take();
        learn(&mut h, &rec, &old, "from an old job");
        h.stop_job(&old, t0()).unwrap();
        assert_eq!(saved_problems(&h).len(), 3);

        assert!(h.delete_job(&alone).unwrap());
        assert!(!saved_problems(&h).contains(&"from the job".to_string()));

        h.thread_delete(&thread, t0()).unwrap();
        assert_eq!(h.threads_purge(t0() + Duration::days(1)).unwrap(), 1);
        assert_eq!(saved_problems(&h), ["from an old job"]);

        steps::set_history_days(h.conn(), Some(30)).unwrap();
        assert_eq!(h.prune(t0() + Duration::days(40)).unwrap(), 1);
        assert_eq!(saved_problems(&h), ["from an old job"]);
    }

    /// `browser_status` and `past_jobs` are answered by the core, with no card.
    #[test]
    fn the_browsers_state_and_the_past_jobs_are_answered_without_a_card() {
        let (mut h, rec, _d) = host();
        let pc = fake::pc(&[("BrowserOS", "BrowserOS", r"C:\Apps\BrowserOS\Application")]);
        h.set_browser(Arc::new(BrowserApp::new(Box::new(pc.clone()), None)));
        on(&mut h, &rec);
        let (id, _) = h.send_job("open the shop", t0()).unwrap();
        rec.take();
        assert_eq!(
            ask_core(&mut h, &rec, &id, "browser_status"),
            json!({"installed": true, "running": false, "neo_open": false, "can_start": true})
        );
        assert_eq!(
            ask_core(&mut h, &rec, &id, "past_jobs"),
            json!({"jobs": []})
        );
        assert!(fake::started(&pc).is_empty());
    }

    /// A3: a job that needs the browser has it started, with no card; an ended job's late call
    /// starts nothing.
    #[test]
    fn open_browser_starts_it_for_a_live_job_only() {
        let (mut h, rec, _d) = host();
        let pc = fake::pc(&[("BrowserOS", "BrowserOS", r"C:\Apps\BrowserOS\Application")]);
        h.set_browser(Arc::new(BrowserApp::new(Box::new(pc.clone()), None)));
        on(&mut h, &rec);
        let (id, _) = h.send_job("open the shop", t0()).unwrap();
        rec.take();
        let open = |h: &mut Host| ask_core(h, &rec, &id, "open_browser");
        assert_eq!(open(&mut h), json!({"state": "started"}));
        assert_eq!(open(&mut h), json!({"state": "running"}));
        assert_eq!(fake::started(&pc).len(), 1);

        pc.0.lock().unwrap().running.clear();
        h.stop_job(&id, t0()).unwrap();
        rec.take();
        assert_eq!(open(&mut h), json!(JOB_ENDED));
        assert_eq!(fake::started(&pc).len(), 1);

        h.set_browser(Arc::new(BrowserApp::new(
            Box::<fake::FakePc>::default(),
            None,
        )));
        let (id, _) = h.send_job("open the shop again", t0()).unwrap();
        rec.take();
        assert_eq!(
            ask_core(&mut h, &rec, &id, "open_browser"),
            json!("not_installed")
        );
    }

    /// vb-b4-M1: once a job has ended (Stop here; Stop all or the cap alike), a hung turn's late
    /// tool call or dashboard op changes nothing of the user's: each is refused and the sidecar is
    /// told why. Here a new note (no yes needed while the job runs) and a new block.
    #[test]
    fn an_ended_jobs_late_calls_change_nothing() {
        let (mut h, rec, d) = host();
        on(&mut h, &rec);
        h.handle(fixture("sidecar-op-create-tab.json"), t0());
        let tab = match &rec.take()[..] {
            [ToSidecar::OpResult {
                tab_id: Some(t), ..
            }] => *t,
            other => panic!("{other:?}"),
        };
        let (id, _) = h.send_job("tidy my notes", t0()).unwrap();
        h.stop_job(&id, t0()).unwrap();
        rec.take();
        h.handle(
            FromSidecar::ToolCall {
                call_id: "late".into(),
                job: id.clone(),
                tool: "write_note".into(),
                input: json!({"name": "late", "body": "written after Stop"}),
                request_id: None,
            },
            t0(),
        );
        h.handle(
            FromSidecar::Op {
                op_id: "late-op".into(),
                job: id.clone(),
                op: DashboardOp::AddBlock {
                    tab,
                    block_type: "text".into(),
                    fields: json!({"body": "added after Stop"}),
                },
                request_id: None,
            },
            t0(),
        );
        let sent = rec.take();
        assert!(
            sent.iter()
                .any(|m| matches!(m, ToSidecar::ToolResult { ok: false, .. })),
            "{sent:?}"
        );
        assert!(
            sent.iter()
                .any(|m| matches!(m, ToSidecar::OpResult { ok: false, .. })),
            "{sent:?}"
        );
        assert!(
            !d.path().join("notes").join("late.md").exists(),
            "a note after Stop"
        );
        assert!(
            dashboard::blocks(h.conn(), tab).unwrap().is_empty(),
            "a block after Stop"
        );
    }

    #[test]
    fn ops_build_the_dashboard() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let ev = h.handle(fixture("sidecar-op-create-tab.json"), t0());
        let tab = match &rec.take()[..] {
            [ToSidecar::OpResult {
                tab_id: Some(t), ..
            }] => *t,
            other => panic!("{other:?}"),
        };
        assert_eq!(ev, vec![AgentEvent::TabChanged { id: tab }]);
        // The fixture's add_block names tab 3; point it at the tab just made.
        let msg = match fixture("sidecar-op.json") {
            FromSidecar::Op {
                op_id,
                job,
                op:
                    DashboardOp::AddBlock {
                        block_type, fields, ..
                    },
                request_id,
            } => FromSidecar::Op {
                op_id,
                job,
                op: DashboardOp::AddBlock {
                    tab,
                    block_type,
                    fields,
                },
                request_id,
            },
            other => panic!("{other:?}"),
        };
        h.handle(msg, t0());
        let block = match &rec.take()[..] {
            [ToSidecar::OpResult {
                ok: true,
                block_id: Some(b),
                op_id,
                ..
            }] => {
                assert_eq!(op_id, "4f6a2c1e-0b7d-4e7f-9a51-3c2d1e0f9a8b");
                *b
            }
            other => panic!("{other:?}"),
        };
        let d = dashboard::get(h.conn(), Some(tab)).unwrap();
        assert_eq!(d.tabs[0].name, "Notes");
        assert_eq!(d.blocks[0].id, block);
        assert_eq!(d.blocks[0].origin, BlockOrigin::Agent);
    }

    #[test]
    fn gated_op_without_a_yes_is_refused() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (tab, _) = h
            .ui_op(
                &DashboardOp::AddTab {
                    name: "Mine".into(),
                },
                t0(),
            )
            .unwrap();
        let (b, ev) = h
            .ui_op(
                &DashboardOp::AddBlock {
                    tab: tab.unwrap(),
                    block_type: "text".into(),
                    fields: json!({"body": "mine"}),
                },
                t0(),
            )
            .unwrap();
        assert_eq!(ev, vec![AgentEvent::TabChanged { id: tab.unwrap() }]);
        h.handle(
            FromSidecar::Op {
                op_id: "o".into(),
                job: "j1".into(),
                op: DashboardOp::RemoveBlock {
                    block_id: b.unwrap(),
                },
                request_id: None,
            },
            t0(),
        );
        match &rec.take()[..] {
            [ToSidecar::OpResult {
                ok: false,
                error: Some(e),
                ..
            }] => assert_eq!(e, "needs_approval"),
            other => panic!("{other:?}"),
        }
        assert!(dashboard::block(h.conn(), b.unwrap()).unwrap().is_some());
    }

    #[test]
    fn ui_edits_mark_user_edited_and_refuse_bad_fields() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let t = h.handle(fixture("sidecar-op-create-tab.json"), t0());
        let tab = match t[..] {
            [AgentEvent::TabChanged { id }] => id,
            _ => panic!(),
        };
        rec.take();
        h.handle(
            FromSidecar::Op {
                op_id: "o".into(),
                job: "j1".into(),
                op: DashboardOp::AddBlock {
                    tab,
                    block_type: "text".into(),
                    fields: json!({"body": "a"}),
                },
                request_id: None,
            },
            t0(),
        );
        let b = dashboard::blocks(h.conn(), tab).unwrap()[0].id;
        h.ui_op(
            &DashboardOp::UpdateBlock {
                block_id: b,
                fields: json!({"body": "mine now"}),
                base_version: None,
            },
            t0(),
        )
        .unwrap();
        assert!(dashboard::block(h.conn(), b).unwrap().unwrap().user_edited);
        let err = h
            .ui_op(
                &DashboardOp::UpdateBlock {
                    block_id: b,
                    fields: json!({"html": "x"}),
                    base_version: None,
                },
                t0(),
            )
            .unwrap_err();
        assert!(err.starts_with("invalid_fields"), "{err}");
    }

    #[test]
    fn local_write_tools_asked() {
        let (mut h, rec, dir) = host();
        on(&mut h, &rec);
        // The fixture's write_note carries request toolu_01WrNote, which was never approved.
        h.handle(fixture("sidecar-tool-call.json"), t0());
        assert_eq!(
            rec.take(),
            vec![ToSidecar::ToolResult {
                call_id: "8d1c0e2a-5b3f-4c6d-8e7f-0a1b2c3d4e5f".into(),
                ok: false,
                data: None,
                error: Some("needs_approval".into())
            }]
        );
        assert!(!dir.path().join("notes").join("dentist.md").exists());
        // Approved with the same input, it runs.
        approvals::open(
            h.conn(),
            &approvals::tests::req(
                "toolu_01WrNote",
                "j1",
                "mcp__whisper__write_note",
                json!({"name": "dentist", "body": "Tuesday 3pm"}),
            ),
            t0(),
        )
        .unwrap();
        h.decide("toolu_01WrNote", true, t0()).unwrap();
        rec.take();
        h.handle(fixture("sidecar-tool-call.json"), t0());
        assert!(matches!(
            &rec.take()[..],
            [ToSidecar::ToolResult { ok: true, .. }]
        ));
        assert!(dir.path().join("notes").join("dentist.md").exists());
    }

    #[test]
    fn list_tabs_tool_call_answers_with_rows() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        h.ui_op(
            &DashboardOp::AddTab {
                name: "Notes".into(),
            },
            t0(),
        )
        .unwrap();
        h.handle(fixture("sidecar-tool-call-list-tabs.json"), t0());
        match &rec.take()[..] {
            [ToSidecar::ToolResult {
                ok: true,
                data: Some(d),
                call_id,
                ..
            }] => {
                assert_eq!(call_id, "1b2c3d4e-5f60-4718-92a3-b4c5d6e7f809");
                assert_eq!(d[0]["name"], "Notes");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn logs_are_stored_and_scrubbed_of_the_key() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let ev = h.handle(
            FromSidecar::Log {
                job: "j1".into(),
                text: "oops sk-test-123 leaked".into(),
            },
            t0(),
        );
        assert_eq!(
            ev,
            vec![AgentEvent::Log {
                job: "j1".into(),
                text: "oops [key] leaked".into()
            }]
        );
        h.handle(
            FromSidecar::Error {
                job: "j1".into(),
                message: "bad key sk-test-123".into(),
            },
            t0(),
        );
        let all: Vec<String> = h
            .conn()
            .prepare("SELECT text FROM agent_log")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(all.iter().all(|t| !t.contains("sk-test-123")), "{all:?}");
        assert_eq!(all.len(), 2);
        let long = "x".repeat(MAX_LOG_CHARS + 50);
        h.handle(
            FromSidecar::Log {
                job: "j1".into(),
                text: long,
            },
            t0(),
        );
        let last: String = h
            .conn()
            .query_row(
                "SELECT text FROM agent_log ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(last.chars().count(), MAX_LOG_CHARS);
    }

    #[test]
    fn a_job_the_user_said_no_to_ends_declined_unless_it_worked() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let mut ended = Vec::new();
        // #12 live (F1): the user said no to the schedule ask and the model then explained why
        // nothing was set up. An explanation isn't work, so the job is still declined.
        let explained =
            "I didn't set up the daily reminder, because the schedule request was declined.";
        // (request, a step after the no: None or Some(its status), the result)
        for (req, after, result) in [
            ("toolu_nothing", None, ""),
            ("toolu_failed", Some("error"), ""),
            ("toolu_worked", Some("ok"), ""),
            ("toolu_said", None, explained),
            ("toolu_failed_said", Some("error"), explained),
            (
                "toolu_worked_said",
                Some("ok"),
                "I opened the drafts instead.",
            ),
        ] {
            let (id, _) = h
                .send_job("Every day at 9 AM, remind me to stretch", t0())
                .unwrap();
            h.handle(
                FromSidecar::ApprovalRequest {
                    request_id: req.into(),
                    job: id.clone(),
                    tool: "mcp__whisper__schedule_job".into(),
                    input: json!({"text": "remind me to stretch", "every": "day at 9:00"}),
                    summary: "Set up a job that runs every day at 9:00".into(),
                    detail: None,
                    element: None,
                    page: None,
                    risky: false,
                    action: None,
                    code: None,
                    rule: None,
                },
                t0(),
            );
            h.decide(req, false, t0()).unwrap();
            if let Some(status) = after {
                h.handle(
                    FromSidecar::Step {
                        job: id.clone(),
                        step: steps::StepIn {
                            kind: "tool".into(),
                            title: "Opened mail.example.com/drafts".into(),
                            status: Some(status.into()),
                            ..Default::default()
                        },
                    },
                    t0(),
                );
            }
            h.handle(
                FromSidecar::Done {
                    job: id.clone(),
                    result: result.into(),
                },
                t0(),
            );
            let (status, _) = jobs::state(h.conn(), &id).unwrap().unwrap();
            // The answer is kept, whatever the status, so it can show under the Declined label.
            let headline: String = h
                .conn()
                .query_row(
                    "SELECT headline FROM agent_jobs WHERE id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(headline, result, "{req}");
            ended.push(status);
        }
        // The CoS's ruling on #12 F1 (refining LS-L2): declined when the user said no and no tool
        // step succeeded after their last no, whatever the answer text says.
        assert_eq!(
            ended,
            [
                jobs::status::DECLINED,
                jobs::status::DECLINED,
                jobs::status::DONE,
                jobs::status::DECLINED,
                jobs::status::DECLINED,
                jobs::status::DONE
            ]
        );
    }

    #[test]
    fn done_and_error_end_the_job() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (a, _) = h.send_job("a", t0()).unwrap();
        let (b, _) = h.send_job("b", t0()).unwrap();
        h.handle(
            FromSidecar::Done {
                job: a.clone(),
                result: "Saved the dentist note.".into(),
            },
            t0(),
        );
        let ev = h.handle(
            FromSidecar::Error {
                job: b.clone(),
                message: "This page needs your sign-in.".into(),
            },
            t0(),
        );
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap().unwrap().0,
            jobs::status::DONE
        );
        assert_eq!(
            jobs::state(h.conn(), &b).unwrap().unwrap().0,
            jobs::status::ERROR
        );
        // vc-t6-31fe-L6: two finished jobs the user hasn't opened yet.
        assert!(ev.contains(&badge(AgentStatus::Idle, (0, 0, 2))), "{ev:?}");
    }

    #[test]
    fn session_fixture_is_stored() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        jobs::create(h.conn(), "j1", "bookings", t0()).unwrap();
        h.handle(fixture("sidecar-session.json"), t0());
        assert_eq!(
            jobs::state(h.conn(), "j1").unwrap().unwrap().1.as_deref(),
            Some("9e33d87c-5a82-49dd-a0c7-1a5619219170")
        );
    }

    /// vb-hunt-a-H1: jobs left running by a Quit, a kill or a crash run nowhere once the app opens
    /// again: they are saved to resume (paused with their session, else queued), so they resume when
    /// work mode turns on and don't hold both slots forever.
    #[test]
    fn a_host_opened_on_running_rows_resumes_them() {
        let dir = tempfile::tempdir().unwrap();
        let c = db();
        for (id, session) in [("a", Some("s-a")), ("b", None)] {
            jobs::create(&c, id, id, t0()).unwrap();
            jobs::set_status(&c, id, jobs::status::RUNNING).unwrap();
            if let Some(s) = session {
                jobs::set_session(&c, id, s).unwrap();
            }
        }
        let mut h = Host::new(c, dir.path().join("notes"), None);
        assert_eq!(
            jobs::state(h.conn(), "a").unwrap(),
            Some((jobs::status::PAUSED.into(), Some("s-a".into())))
        );
        assert_eq!(
            jobs::state(h.conn(), "b").unwrap().unwrap().0,
            jobs::status::QUEUED
        );
        let rec = Rec::default();
        on(&mut h, &rec);
        assert_eq!(
            jobs_sent(&rec.take()),
            vec![("a".into(), Some("s-a".into())), ("b".into(), None)]
        );
    }

    /// d204 (VB's Low): a Stop all that fails part-way is an error, and still returns the events of
    /// the jobs it did end, so the job list shows them at once rather than at the next refresh.
    #[test]
    fn a_stop_all_that_fails_part_way_still_returns_what_it_ended() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (a, _) = h.send_job("click it", t0()).unwrap();
        let (b, _) = h.send_job("read it", t0()).unwrap();
        h.conn()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER no_stop BEFORE UPDATE OF status ON agent_jobs
                 WHEN OLD.id = '{b}' BEGIN SELECT RAISE(ABORT, 'database is locked'); END;"
            ))
            .unwrap();
        let (ev, stopped) = h.stop_all(t0());
        assert!(stopped.is_err(), "not every job stopped");
        assert!(!jobs::is_active(h.conn(), &a));
        assert!(
            ev.iter()
                .any(|e| matches!(e, AgentEvent::Log { job, .. } if *job == a)),
            "{ev:?}"
        );
        assert!(matches!(ev.last(), Some(AgentEvent::State(_))), "{ev:?}");
    }

    /// vb-hunt-a-M2: an ask the sidecar was still preparing when Stop all came is refused (a no to the
    /// sidecar): the stopped job stays cancelled, nothing is shown, and no yes can start it again.
    #[test]
    fn an_ask_for_a_stopped_job_is_refused() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("click it", t0()).unwrap();
        h.stop_all(t0()).1.unwrap();
        rec.take();
        let ev = h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "late".into(),
                job: id.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({"page": 1, "element": 4}),
                summary: "click Send".into(),
                detail: None,
                element: None,
                page: None,
                risky: true,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        );
        assert!(
            !ev.iter().any(|e| matches!(e, AgentEvent::Request { .. })),
            "{ev:?}"
        );
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert_eq!(
            rec.take(),
            vec![ToSidecar::Approval {
                request_id: "late".into(),
                allow: false
            }]
        );
        assert!(h.decide("late", true, t0()).is_err(), "nothing to answer");
        assert!(jobs_sent(&rec.take()).is_empty());
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
    }

    /// vb-hunt-a-H2: a repeating job stopped while one of its runs waits for a yes the sidecar holds:
    /// the sidecar is told to stop that run, and its ask is denied.
    #[test]
    fn a_stopped_schedule_cancels_its_run_in_the_sidecar() {
        let (mut h, rec, _d) = host();
        let sid = jobs::add_schedule(h.conn(), "stretch", "30m", t0()).unwrap();
        jobs::queue_due(h.conn(), t0()).unwrap();
        on(&mut h, &rec);
        let id = jobs_sent(&rec.take())[0].0.clone();
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "ask".into(),
                job: id.clone(),
                tool: "mcp__whisper__write_note".into(),
                input: json!({"name": "x", "body": "y"}),
                summary: "write a note".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        );
        assert!(h.cancel_schedule(sid, t0()).unwrap().0);
        assert_eq!(rec.take(), vec![ToSidecar::Cancel { id: id.clone() }]);
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(approvals::pending(h.conn(), t0()).unwrap().is_empty());
    }

    /// vb-hunt-a-H2: the agent's own cancel (with the user's yes) ends the schedule's waiting runs
    /// too, as the user's click does.
    #[test]
    fn the_agents_cancel_ends_the_waiting_runs_too() {
        let (mut h, rec, _d) = host();
        let sid =
            jobs::add_schedule(h.conn(), "stretch", "30m", t0() + Duration::hours(1)).unwrap();
        let run = format!("s{sid}-1");
        jobs::create(h.conn(), &run, "stretch", t0()).unwrap();
        jobs::set_status(h.conn(), &run, jobs::status::WAITING).unwrap();
        jobs::set_session(h.conn(), &run, "s-run").unwrap();
        on(&mut h, &rec);
        let (agent, _) = h.send_job("stop my stretch reminder", t0()).unwrap();
        let input = json!({"id": sid});
        approvals::open(
            h.conn(),
            &approvals::tests::req(
                "yes",
                &agent,
                "mcp__whisper__cancel_schedule",
                input.clone(),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(h.conn(), "yes", true, t0()).unwrap();
        rec.take();
        h.handle(
            FromSidecar::ToolCall {
                call_id: "c1".into(),
                job: agent.clone(),
                tool: "cancel_schedule".into(),
                input,
                request_id: Some("yes".into()),
            },
            t0(),
        );
        assert!(
            rec.take()
                .iter()
                .any(|m| matches!(m, ToSidecar::ToolResult { ok: true, .. })),
            "the cancel ran"
        );
        assert_eq!(
            jobs::state(h.conn(), &run).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(jobs::is_active(h.conn(), &agent), "the asking job goes on");
    }

    /// Each job sent, with its budget.
    fn budgets(msgs: Vec<ToSidecar>) -> Vec<(String, f64)> {
        msgs.into_iter()
            .filter_map(|m| match m {
                ToSidecar::Job { id, budget_usd, .. } => Some((id, budget_usd.unwrap_or(-1.0))),
                _ => None,
            })
            .collect()
    }

    /// vb-hunt-a-M3: jobs running at once share what is left of today's cap, so together they can't
    /// spend past it. Two starting together split it; one sent while a running job can still spend
    /// all of it waits, and starts with what that job left when it ends.
    #[test]
    fn running_jobs_share_what_is_left_of_todays_cap() {
        let (mut h, rec, _d) = host();
        jobs::set_spend_cap(h.conn(), 5.0).unwrap();
        jobs::add_spend(h.conn(), Utc::now(), 4.0).unwrap();
        let cost = |job: &str, usd: f64| FromSidecar::Cost {
            job: job.into(),
            cost_usd: usd,
            input_tokens: 1,
            output_tokens: 1,
        };
        let done = |job: &str| FromSidecar::Done {
            job: job.into(),
            result: "ok".into(),
        };
        // Queued while the sidecar was off, they start together: $1 left, so at most $1 between them.
        let (a, _) = h.send_job("research a", t0()).unwrap();
        let (b, _) = h.send_job("research b", t0()).unwrap();
        on(&mut h, &rec);
        let sent = budgets(rec.take());
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(
            sent.iter().map(|(_, usd)| usd).sum::<f64>() <= 1.0 + 1e-9,
            "{sent:?}"
        );
        h.handle(cost(&a, 0.3), Utc::now());
        h.handle(done(&a), Utc::now());
        h.handle(done(&b), Utc::now());
        // Alone, a job may use all of what is left ($0.70).
        let (c, _) = h.send_job("research c", Utc::now()).unwrap();
        let sent = budgets(rec.take());
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, c);
        assert!((sent[0].1 - 0.7).abs() < 1e-9, "{sent:?}");
        // c can still spend all of it: d waits.
        let (d, _) = h.send_job("research d", Utc::now()).unwrap();
        assert!(budgets(rec.take()).is_empty(), "d waits for c");
        assert_eq!(
            jobs::state(h.conn(), &d).unwrap().unwrap().0,
            jobs::status::QUEUED
        );
        // c ends having spent $0.20: d starts with the $0.50 left.
        h.handle(cost(&c, 0.2), Utc::now());
        h.handle(done(&c), Utc::now());
        let sent = budgets(rec.take());
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, d);
        assert!((sent[0].1 - 0.5).abs() < 1e-9, "{sent:?}");
    }

    /// vb-b4-M2: jobs starting together split what is left only while each share is at least the
    /// start floor; the rest wait. $0.15 left starts one job, not two with $0.075 each.
    #[test]
    fn jobs_starting_together_each_get_at_least_the_start_floor() {
        let (mut h, rec, _d) = host();
        jobs::set_spend_cap(h.conn(), 5.0).unwrap();
        jobs::add_spend(h.conn(), Utc::now(), 4.85).unwrap();
        let (a, _) = h.send_job("research a", t0()).unwrap();
        let (b, _) = h.send_job("research b", t0()).unwrap();
        on(&mut h, &rec);
        let sent = budgets(rec.take());
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, a);
        assert!(sent[0].1 >= jobs::MIN_START_USD, "{sent:?}");
        assert_eq!(
            jobs::state(h.conn(), &b).unwrap().unwrap().0,
            jobs::status::QUEUED
        );
    }

    /// vb-b4-M2: a job stopped by its share of the money (not its own $2, today's cap or the $50)
    /// pauses with its session kept, and goes on when the others free some up. It doesn't fail.
    #[test]
    fn a_job_whose_share_runs_out_pauses_and_goes_on_later() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h = Host::new(db(), dir.path().join("notes"), None).with_data(&data);
        let rec = Rec::default();
        jobs::set_spend_cap(h.conn(), 5.0).unwrap();
        jobs::add_spend(h.conn(), Utc::now(), 4.0).unwrap();
        let (a, _) = h.send_job("research a", t0()).unwrap();
        let (b, _) = h.send_job("research b", t0()).unwrap();
        on(&mut h, &rec);
        let sent = budgets(rec.take());
        assert_eq!(sent.len(), 2, "{sent:?}");
        let share = sent[0].1;
        h.handle(
            FromSidecar::Session {
                job: a.clone(),
                session_id: "s-a".into(),
            },
            Utc::now(),
        );
        let file = transcript(&data, "s-a", true);
        h.handle(
            FromSidecar::Cost {
                job: a.clone(),
                cost_usd: share,
                input_tokens: 1,
                output_tokens: 1,
            },
            Utc::now(),
        );
        h.handle(
            FromSidecar::Error {
                job: a.clone(),
                message: "This job stopped at a spending limit.".into(),
            },
            Utc::now(),
        );
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap(),
            Some((jobs::status::PAUSED.into(), Some("s-a".into()))),
            "paused, not failed"
        );
        assert!(file.exists(), "its session is kept");
        assert!(jobs_sent(&rec.take()).is_empty(), "b still holds the rest");
        // b ends: a goes on with its session.
        h.handle(
            FromSidecar::Done {
                job: b.clone(),
                result: "ok".into(),
            },
            Utc::now(),
        );
        assert_eq!(
            jobs_sent(&rec.take()),
            vec![(a.clone(), Some("s-a".into()))]
        );
    }

    /// vb-b4 (VB's open question): a paused run queued again (its schedule came due, or Run now)
    /// starts a new session; the old one's transcript and screenshots don't stay on disk.
    #[test]
    fn a_requeued_run_leaves_nothing_of_its_old_session() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h = Host::new(db(), dir.path().join("notes"), None).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        let (a, _) = h.send_job("read the news", t0()).unwrap();
        h.handle(
            FromSidecar::Session {
                job: a.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        let old = transcript(&data, "s-1", true);
        h.stopped();
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap(),
            Some((jobs::status::PAUSED.into(), Some("s-1".into())))
        );
        // Queued again, as queue_due and run_missed do: it starts afresh.
        jobs::set_status(h.conn(), &a, jobs::status::QUEUED).unwrap();
        rec.take();
        on(&mut h, &rec);
        assert_eq!(jobs_sent(&rec.take()), vec![(a.clone(), None)]);
        h.handle(
            FromSidecar::Session {
                job: a.clone(),
                session_id: "s-2".into(),
            },
            t0(),
        );
        let new = transcript(&data, "s-2", false);
        assert!(!old.exists(), "the old session is deleted");
        assert!(new.exists(), "the new one stays");
    }

    /// vb-hunt-a-H1: a sidecar that dies leaves no job marked running: its jobs are saved to resume at
    /// the next start, like work mode off.
    #[test]
    fn a_sidecar_that_dies_leaves_no_job_running() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (a, _) = h.send_job("research", t0()).unwrap();
        h.handle(
            FromSidecar::Session {
                job: a.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        let (b, _) = h.send_job("read the news", t0()).unwrap();
        h.failed("The agent stopped unexpectedly");
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap(),
            Some((jobs::status::PAUSED.into(), Some("s-1".into())))
        );
        assert_eq!(
            jobs::state(h.conn(), &b).unwrap().unwrap().0,
            jobs::status::QUEUED
        );
        rec.take();
        on(&mut h, &rec);
        assert_eq!(
            jobs_sent(&rec.take()),
            vec![(a, Some("s-1".into())), (b, None)]
        );
    }

    /// d186 (a-H1 limit): a saved session whose last call has no result (the app stopped mid-action:
    /// a message may or may not have been sent).
    pub(crate) fn transcript(data: &Path, session: &str, finished: bool) -> PathBuf {
        let dir = data.join("agent/config/projects/C--work");
        std::fs::create_dir_all(&dir).unwrap();
        let mut lines = vec![
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "toolu_read", "name": "mcp__browseros__get_page", "input": {}}]}}),
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "toolu_read", "content": "Inbox"}]}}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": format!("toolu_send_{session}"), "name": "mcp__browseros__click",
                 "input": {"page": 1, "element": 7}}]}}),
        ];
        if finished {
            lines.push(json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": format!("toolu_send_{session}"), "content": "Clicked"}]}}));
        }
        let path = dir.join(format!("{session}.jsonl"));
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(&path, text.join("\n") + "\n").unwrap();
        path
    }

    /// d186 (a-H1 limit): a job left running mid-action (its last call has no result, so nobody can
    /// tell whether it happened) is not resumed by itself: it waits on an ask to the user. A job
    /// whose calls all finished resumes as before.
    #[test]
    fn a_job_stopped_mid_action_asks_before_it_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let c = db();
        for (id, session, finished) in [("a", "s-a", false), ("b", "s-b", true)] {
            jobs::create(&c, id, "email Ms Lee", t0()).unwrap();
            jobs::set_status(&c, id, jobs::status::RUNNING).unwrap();
            jobs::set_session(&c, id, session).unwrap();
            transcript(&data, session, finished);
        }
        let mut h = Host::new(c, dir.path().join("notes"), None).with_data(&data);
        assert_eq!(
            jobs::state(h.conn(), "a").unwrap().unwrap().0,
            jobs::status::WAITING
        );
        assert_eq!(
            jobs::state(h.conn(), "b").unwrap().unwrap().0,
            jobs::status::PAUSED
        );
        let asks = approvals::pending(h.conn(), t0()).unwrap();
        assert_eq!(asks.len(), 1, "one ask");
        assert_eq!(asks[0].job, "a");
        let rec = Rec::default();
        on(&mut h, &rec);
        assert_eq!(
            jobs_sent(&rec.take()),
            vec![("b".into(), Some("s-b".into()))],
            "the unsure job isn't resumed"
        );
        h.decide(&asks[0].id, true, t0()).unwrap();
        // b may hold what is left of today's cap (vb-hunt-a-M3): a goes on once b is done, if not now.
        let mut sent = rec.take();
        h.handle(
            FromSidecar::Done {
                job: "b".into(),
                result: "Sent.".into(),
            },
            t0(),
        );
        sent.extend(rec.take());
        assert!(
            !sent.iter().any(|m| matches!(m, ToSidecar::Approval { .. })),
            "the sidecar never asked this: {sent:?}"
        );
        assert_eq!(
            jobs_sent(&sent),
            vec![("a".into(), Some("s-a".into()))],
            "a yes lets it go on"
        );
    }

    /// d186 (a-H1 limit): a no to that ask ends the job (no resume, none of its files left).
    #[test]
    fn a_no_to_an_unsure_job_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let c = db();
        jobs::create(&c, "a", "email Ms Lee", t0()).unwrap();
        jobs::set_status(&c, "a", jobs::status::RUNNING).unwrap();
        jobs::set_session(&c, "a", "s-a").unwrap();
        let file = transcript(&data, "s-a", false);
        let mut h = Host::new(c, dir.path().join("notes"), None).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        let ask = approvals::pending(h.conn(), t0()).unwrap().remove(0);
        h.decide(&ask.id, false, t0()).unwrap();
        let status = jobs::state(h.conn(), "a").unwrap().unwrap().0;
        assert!(!jobs::is_active(h.conn(), "a"), "ended, not {status}");
        assert!(jobs_sent(&rec.take()).is_empty(), "never resumed");
        assert!(!file.exists(), "its saved session is deleted");
    }

    /// d186 (a-H1 limit): the same when the sidecar dies or work mode turns off mid-action.
    #[test]
    fn a_sidecar_stopped_mid_action_leaves_the_job_asking() {
        for died in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let mut h = Host::new(db(), dir.path().join("notes"), None).with_data(&data);
            let rec = Rec::default();
            on(&mut h, &rec);
            let (a, _) = h.send_job("email Ms Lee", t0()).unwrap();
            h.handle(
                FromSidecar::Session {
                    job: a.clone(),
                    session_id: "s-1".into(),
                },
                t0(),
            );
            transcript(&data, "s-1", false);
            if died {
                h.failed("The agent stopped unexpectedly");
            } else {
                h.stopped();
            }
            assert_eq!(
                jobs::state(h.conn(), &a).unwrap().unwrap().0,
                jobs::status::WAITING,
                "died: {died}"
            );
            assert_eq!(approvals::pending(h.conn(), t0()).unwrap().len(), 1);
            rec.take();
            on(&mut h, &rec);
            assert!(jobs_sent(&rec.take()).is_empty(), "died: {died}");
        }
    }

    /// d186 H1: when the ask can't be stored, the unsure job fails closed: it ends as an error with
    /// its files dropped, and is never resumed without the ask. At start, and when the sidecar dies
    /// or work mode turns off.
    #[test]
    fn an_unsure_job_whose_ask_cant_be_stored_ends_and_never_resumes() {
        const NO_ASKS: &str = "CREATE TRIGGER no_asks BEFORE INSERT ON approvals
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
        let ended_as_error = |h: &Host, job: &str, file: &Path, case: &str| {
            assert_eq!(
                jobs::state(h.conn(), job).unwrap().unwrap().0,
                jobs::status::ERROR,
                "{case}"
            );
            assert!(!jobs::is_active(h.conn(), job), "{case}");
            let ended: Option<i64> = h
                .conn()
                .query_row(
                    "SELECT ended_at FROM agent_jobs WHERE id = ?1",
                    [job],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(ended.is_some(), "{case}: it has ended");
            assert!(
                approvals::pending(h.conn(), t0()).unwrap().is_empty(),
                "{case}"
            );
            assert!(!file.exists(), "{case}: its saved session is deleted");
        };

        // At start (with_data).
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let c = db();
        jobs::create(&c, "a", "email Ms Lee", t0()).unwrap();
        jobs::set_status(&c, "a", jobs::status::RUNNING).unwrap();
        jobs::set_session(&c, "a", "s-a").unwrap();
        let file = transcript(&data, "s-a", false);
        c.execute_batch(NO_ASKS).unwrap();
        let mut h = Host::new(c, dir.path().join("notes"), None).with_data(&data);
        ended_as_error(&h, "a", &file, "at start");
        let rec = Rec::default();
        on(&mut h, &rec);
        assert!(jobs_sent(&rec.take()).is_empty(), "at start: never resumed");

        // When the sidecar dies or work mode turns off.
        for died in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let mut h = Host::new(db(), dir.path().join("notes"), None).with_data(&data);
            let rec = Rec::default();
            on(&mut h, &rec);
            let (a, _) = h.send_job("email Ms Lee", t0()).unwrap();
            h.handle(
                FromSidecar::Session {
                    job: a.clone(),
                    session_id: "s-1".into(),
                },
                t0(),
            );
            let file = transcript(&data, "s-1", false);
            h.conn().execute_batch(NO_ASKS).unwrap();
            if died {
                h.failed("The agent stopped unexpectedly");
            } else {
                h.stopped();
            }
            let case = format!("died: {died}");
            ended_as_error(&h, &a, &file, &case);
            rec.take();
            on(&mut h, &rec);
            assert!(jobs_sent(&rec.take()).is_empty(), "{case}: never resumed");
        }
    }

    /// vb-b4-M3: the ask and the job's waiting status are stored together or not at all. When the
    /// status can't be stored (the db busy), no ask is left open on a paused job and the job never
    /// resumes without a yes: it fails closed, as when the ask can't be stored.
    #[test]
    fn an_unsure_job_whose_waiting_status_cant_be_stored_leaves_no_ask_and_never_resumes() {
        const NO_WAITING: &str =
            "CREATE TEMP TRIGGER no_waiting BEFORE UPDATE OF status ON agent_jobs
             WHEN NEW.status = 'waiting' BEGIN SELECT RAISE(ABORT, 'database is locked'); END;";
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let c = db();
        jobs::create(&c, "a", "email Ms Lee", t0()).unwrap();
        jobs::set_status(&c, "a", jobs::status::RUNNING).unwrap();
        jobs::set_session(&c, "a", "s-a").unwrap();
        let file = transcript(&data, "s-a", false);
        c.execute_batch(NO_WAITING).unwrap();
        let mut h = Host::new(c, dir.path().join("notes"), None).with_data(&data);
        assert!(
            approvals::pending(h.conn(), t0()).unwrap().is_empty(),
            "no ask left open"
        );
        assert_eq!(
            jobs::state(h.conn(), "a").unwrap().unwrap().0,
            jobs::status::ERROR
        );
        assert!(!jobs::is_active(h.conn(), "a"));
        assert!(!file.exists(), "its saved session is deleted");
        let rec = Rec::default();
        on(&mut h, &rec);
        assert!(jobs_sent(&rec.take()).is_empty(), "never resumed");
    }

    /// d186 (a-H2 (a) and (b)): cancelling a repeating job cancels its runs waiting for a yes and
    /// those stopped at their spending limit; a waiting run's ask reads as ended by the schedule's
    /// cancel, never "You denied" (the user denied nothing).
    #[test]
    fn a_cancelled_schedule_ends_its_runs_without_saying_you_denied() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let sid =
            jobs::add_schedule(h.conn(), "stretch", "30m", t0() + Duration::hours(1)).unwrap();
        let waiting = format!("s{sid}-1");
        let limit = format!("s{sid}-2");
        for (id, status) in [
            (&waiting, jobs::status::WAITING),
            (&limit, jobs::status::CEILING),
        ] {
            jobs::create(h.conn(), id, "stretch", t0()).unwrap();
            jobs::set_status(h.conn(), id, status).unwrap();
            jobs::set_session(h.conn(), id, &format!("session-{id}")).unwrap();
        }
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "ask".into(),
                job: waiting.clone(),
                tool: "mcp__whisper__write_note".into(),
                input: json!({"name": "x", "body": "y"}),
                summary: "write a note".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0(),
        );
        assert!(h.cancel_schedule(sid, t0()).unwrap().0);
        for id in [&waiting, &limit] {
            assert_eq!(
                jobs::state(h.conn(), id).unwrap().unwrap().0,
                jobs::status::CANCELLED,
                "{id}"
            );
        }
        let step = steps::list(h.conn(), &waiting)
            .unwrap()
            .into_iter()
            .find(|s| s.kind == "approval")
            .unwrap();
        assert_eq!(step.status, "denied");
        assert_eq!(step.answered_by.as_deref(), Some("schedule"));
        assert!(
            !steps::declined_after_no(h.conn(), &waiting),
            "not a no from the user"
        );
    }

    /// vb-b4-L1 (a): saving the running jobs at work mode off failing is told to the user (the
    /// write-failed notice), not only logged; once.
    #[test]
    fn a_failed_pause_is_told() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        h.send_job("research", t0()).unwrap();
        // Any save of the running job fails: pause_all makes it paused, or queued while it has no
        // session yet (this one), so the trigger matches the old status, not the new one.
        h.conn()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER no_pause BEFORE UPDATE OF status ON agent_jobs
                 WHEN OLD.status = '{}' BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
                jobs::status::RUNNING
            ))
            .unwrap();
        h.stopped();
        let lost = h.take_lost();
        assert_eq!(lost.len(), 1, "{lost:?}");
        assert!(lost[0].1.contains("database is locked"), "{lost:?}");
        assert!(h.take_lost().is_empty(), "told once");
    }

    /// vb-b4-L1 (a): an ended job's files not all deleted (one held open) is told too.
    #[cfg(windows)]
    #[test]
    fn an_ended_jobs_files_not_all_deleted_is_told() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h =
            Host::new(db(), dir.path().join("notes"), Some("sk-test-123".into())).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        let (id, _) = h.send_job("research", t0()).unwrap();
        let session = FromSidecar::Session {
            job: id.clone(),
            session_id: "s-1".into(),
        };
        h.handle(session, t0());
        let file = transcript(&data, "s-1", true);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let failed = FromSidecar::Error {
            job: id.clone(),
            message: "The agent stopped (error_during_execution).".into(),
        };
        h.handle(failed, t0());
        drop(held);
        let lost = h.take_lost();
        assert_eq!(lost.len(), 1, "{lost:?}");
    }

    /// vb-b4-L2 (b): while a new sidecar waits for the old one to go (up to STOP_GRACE), work mode
    /// is on: the agent reads as ready for a job (one sent then is queued and starts with the new
    /// sidecar), never Off with "Turn on work mode". Work mode off, or a failed start, ends that.
    #[test]
    fn a_sidecar_waiting_for_the_old_one_reads_as_ready() {
        let (mut h, _rec, _d) = host();
        assert_eq!(h.state().state, AgentStatus::Off);
        h.set_starting(true);
        assert_eq!(h.state().state, AgentStatus::Idle, "work mode is on");
        h.stopped();
        assert_eq!(h.state().state, AgentStatus::Off, "work mode off");
        h.set_starting(true);
        h.failed("The agent couldn't start");
        assert_eq!(h.state().state, AgentStatus::Error);
    }

    /// vb-b4-L1 (b): a job a spending limit stopped whose session the sidecar couldn't keep can't
    /// continue: it ends as stopped at its limit instead of asking "Continue?", and nothing of it
    /// stays on disk.
    #[test]
    fn a_limit_stop_whose_session_wasnt_kept_ends_without_continue() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h =
            Host::new(db(), dir.path().join("notes"), Some("sk-test-123".into())).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        let (id, _) = h.send_job("research", t0()).unwrap();
        let session = FromSidecar::Session {
            job: id.clone(),
            session_id: "s-1".into(),
        };
        h.handle(session, t0());
        let file = transcript(&data, "s-1", true);
        let cost = FromSidecar::Cost {
            job: id.clone(),
            cost_usd: 1.999,
            input_tokens: 1,
            output_tokens: 1,
        };
        h.handle(cost, t0());
        h.handle(FromSidecar::NotKept { job: id.clone() }, t0());
        let stop = FromSidecar::Error {
            job: id.clone(),
            message: "This job stopped at a spending limit".into(),
        };
        h.handle(stop, t0());
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::ERROR
        );
        assert!(h.continue_job(&id, true, t0()).is_err(), "no Continue");
        assert!(!file.exists(), "its session is deleted");
    }

    /// d206: a run of a repeating job, started by its schedule and given a session, whose schedule
    /// the user then cancels while it runs ("a running one finishes").
    fn a_cancelled_run(h: &mut Host, rec: &Rec) -> String {
        let sid = jobs::add_schedule(h.conn(), "stretch", "30m", t0()).unwrap();
        jobs::queue_due(h.conn(), t0()).unwrap();
        on(h, rec);
        let id = jobs_sent(&rec.take())[0].0.clone();
        h.handle(
            FromSidecar::Session {
                job: id.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        assert!(h.cancel_schedule(sid, t0()).unwrap().0);
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::RUNNING,
            "a running one finishes"
        );
        id
    }

    fn ended_by_its_cancel(h: &Host, id: &str, case: &str) {
        assert_eq!(
            jobs::state(h.conn(), id).unwrap().unwrap().0,
            jobs::status::CANCELLED,
            "{case}"
        );
    }

    /// d206 (1, 3): a cancelled schedule's run ends at its first pause, whatever the pause: work
    /// mode off, its sidecar gone, a woken run's end, its own spending limit, or a new sidecar
    /// after one that left it running. It never resumes (that would spend without a yes).
    #[test]
    fn a_cancelled_schedules_run_ends_at_any_pause() {
        let pauses = [
            "work mode off",
            "sidecar gone",
            "woken run's end",
            "its spending limit",
            "a new sidecar",
        ];
        for case in pauses {
            let (mut h, rec, _d) = host();
            let id = a_cancelled_run(&mut h, &rec);
            match case {
                "work mode off" => drop(h.stopped()),
                "sidecar gone" => drop(h.failed("The agent stopped unexpectedly")),
                "woken run's end" => {
                    h.park_woken(t0());
                    h.stopped();
                }
                "its spending limit" => {
                    let cost = FromSidecar::Cost {
                        job: id.clone(),
                        cost_usd: 1.999,
                        input_tokens: 1,
                        output_tokens: 1,
                    };
                    h.handle(cost, t0());
                    let stop = FromSidecar::Error {
                        job: id.clone(),
                        message: "This job stopped at a spending limit".into(),
                    };
                    h.handle(stop, t0());
                }
                _ => drop(on(&mut h, &rec)),
            }
            ended_by_its_cancel(&h, &id, case);
            rec.take();
            on(&mut h, &rec);
            assert!(jobs_sent(&rec.take()).is_empty(), "{case}: resumed");
        }
    }

    /// d206 (1, 3): a restart or a crash: a cancelled schedule's run the app left running (even mid-
    /// action) ends when the app starts again, with no resume ask, and never resumes.
    #[test]
    fn a_cancelled_schedules_run_left_running_ends_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let c = db();
        let sid = jobs::add_schedule(&c, "stretch", "30m", t0()).unwrap();
        let id = format!("s{sid}-1");
        jobs::create(&c, &id, "stretch", t0()).unwrap();
        jobs::set_status(&c, &id, jobs::status::RUNNING).unwrap();
        jobs::set_session(&c, &id, "s-a").unwrap();
        transcript(&data, "s-a", false);
        assert!(jobs::cancel_schedule(&c, sid, t0()).unwrap());
        let mut h = Host::new(c, dir.path().join("notes"), None).with_data(&data);
        ended_by_its_cancel(&h, &id, "restart");
        assert!(
            approvals::pending(h.conn(), t0()).unwrap().is_empty(),
            "no resume ask"
        );
        let rec = Rec::default();
        on(&mut h, &rec);
        assert!(jobs_sent(&rec.take()).is_empty(), "resumed after a restart");
    }

    /// d206 (2): the job list shows a cancelled schedule's run that ended at a pause as stopped
    /// because its repeating job was cancelled, and keeps what it did so far: its cost and its log.
    #[test]
    fn a_cancelled_schedules_run_shows_why_it_stopped_and_keeps_its_work() {
        let (mut h, rec, _d) = host();
        let id = a_cancelled_run(&mut h, &rec);
        let cost = FromSidecar::Cost {
            job: id.clone(),
            cost_usd: 0.25,
            input_tokens: 1,
            output_tokens: 1,
        };
        h.handle(cost, t0());
        h.handle(log_of(&id), t0());
        h.stopped();
        let rows = jobs::list(h.conn(), 10).unwrap();
        let row = rows.into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(row.status, jobs::status::CANCELLED);
        assert_eq!(row.headline.as_deref(), Some(STOPPED_SCHEDULE));
        assert!(
            (row.cost_usd - 0.25).abs() < 1e-9,
            "its cost so far is kept"
        );
        let logged: i64 = h
            .conn()
            .query_row(
                "SELECT count(*) FROM agent_log WHERE job = ?1 AND text = 'still working'",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, 1, "its log is kept");
    }

    /// vb-b4-L3: work mode off ends a cancelled schedule's run while the sidecar still has it: the
    /// sidecar is told to stop it (its own end deletes the session), and the session is marked in
    /// `forget/` too, so a sidecar killed before that end still leaves nothing (vc-hunt-H6). Nothing
    /// is deleted under the sidecar meanwhile.
    #[test]
    fn work_mode_off_tells_the_sidecar_to_end_a_cancelled_run_and_marks_its_session() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h =
            Host::new(db(), dir.path().join("notes"), Some("sk-test-123".into())).with_data(&data);
        let rec = Rec::default();
        let id = a_cancelled_run(&mut h, &rec);
        let file = transcript(&data, "s-1", true);
        rec.take();
        h.stopped();
        ended_by_its_cancel(&h, &id, "work mode off");
        assert!(
            rec.take().contains(&ToSidecar::Cancel { id: id.clone() }),
            "the stopping sidecar is told"
        );
        assert!(file.exists(), "deleted while the sidecar still had it");
        assert!(
            data.join("agent/forget/s-1").exists(),
            "marked for the next start"
        );
    }

    /// vb-b4-L4: a cancelled schedule's run that asked after the cancel (waiting on the user) ends at
    /// the next pause too, its ask with it, so a later yes can't leave it paused for good.
    #[test]
    fn a_cancelled_run_waiting_on_an_ask_ends_at_the_pause() {
        for case in ["work mode off", "sidecar gone", "woken run's end"] {
            let (mut h, rec, _d) = host();
            let id = a_cancelled_run(&mut h, &rec);
            let ask = FromSidecar::ApprovalRequest {
                request_id: "toolu_1".into(),
                job: id.clone(),
                tool: "mcp__browseros__click".into(),
                input: json!({"uid": "4"}),
                summary: "click Send".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            };
            h.handle(ask, t0());
            assert_eq!(
                jobs::state(h.conn(), &id).unwrap().unwrap().0,
                jobs::status::WAITING,
                "{case}"
            );
            match case {
                "work mode off" => drop(h.stopped()),
                "sidecar gone" => drop(h.failed("The agent stopped unexpectedly")),
                _ => {
                    h.park_woken(t0());
                    h.stopped();
                }
            }
            ended_by_its_cancel(&h, &id, case);
            assert!(
                approvals::pending(h.conn(), t0()).unwrap().is_empty(),
                "{case}: its ask is still open"
            );
        }
    }

    /// d206 (1, 3): a run already paused (work mode off) when its schedule is cancelled ends at the
    /// cancel. (This already held, vb-hunt-a-H2; kept here with the other pauses.)
    #[test]
    fn a_paused_run_ends_at_its_schedules_cancel() {
        let (mut h, rec, _d) = host();
        let sid = jobs::add_schedule(h.conn(), "stretch", "30m", t0()).unwrap();
        jobs::queue_due(h.conn(), t0()).unwrap();
        on(&mut h, &rec);
        let id = jobs_sent(&rec.take())[0].0.clone();
        h.handle(
            FromSidecar::Session {
                job: id.clone(),
                session_id: "s-1".into(),
            },
            t0(),
        );
        h.stopped();
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::PAUSED
        );
        assert!(h.cancel_schedule(sid, t0()).unwrap().0);
        ended_by_its_cancel(&h, &id, "paused at the cancel");
        on(&mut h, &rec);
        assert!(jobs_sent(&rec.take()).is_empty());
    }

    /// d186 (H6 (a), as built): the daily cap ends every job; one no sidecar runs (here waiting for
    /// a yes since before this sidecar started) leaves none of its files. The other non-live ends are
    /// covered in mod.rs (Stop all, Continue? no, delete, prune, a schedule's cancel, a job left
    /// running then stopped) and here (a no to going on after a stop mid-action).
    #[test]
    fn the_daily_cap_leaves_no_files_of_a_job_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut h = Host::new(db(), dir.path().join("notes"), None).with_data(&data);
        let rec = Rec::default();
        on(&mut h, &rec);
        jobs::set_spend_cap(h.conn(), 5.0).unwrap();
        jobs::add_spend(h.conn(), Utc::now(), 4.9).unwrap();
        jobs::create(h.conn(), "w", "email Ms Lee", t0()).unwrap();
        jobs::set_status(h.conn(), "w", jobs::status::WAITING).unwrap();
        jobs::set_session(h.conn(), "w", "s-w").unwrap();
        let file = transcript(&data, "s-w", true);
        let (a, _) = h.send_job("read the news", t0()).unwrap();
        h.handle(
            FromSidecar::Cost {
                job: a,
                cost_usd: 0.2,
                input_tokens: 1,
                output_tokens: 1,
            },
            Utc::now(),
        );
        assert_eq!(
            jobs::state(h.conn(), "w").unwrap().unwrap().0,
            jobs::status::ERROR
        );
        assert!(!file.exists(), "its saved session is deleted");
    }

    /// vc-t6-26-L2: a BrowserOS action on an element that comes without its element is unknown and
    /// risky, so an act is never shown as safe without what it acts on. A page script, a navigation
    /// and the agent's own tools act on no element.
    #[test]
    fn an_element_action_without_its_element_is_unknown_and_risky() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("save my draft", t0()).unwrap();
        let ask = |rid: &str, tool: &str, input: Value| FromSidecar::ApprovalRequest {
            request_id: rid.into(),
            job: id.clone(),
            tool: tool.into(),
            input,
            summary: "act".into(),
            detail: None,
            element: None,
            page: None,
            risky: false,
            action: None,
            code: None,
            rule: None,
        };
        for (rid, tool, input, unknown) in [
            (
                "r1",
                "mcp__browseros__act",
                json!({"kind": "click", "ref": "e264"}),
                true,
            ),
            (
                "r2",
                "mcp__browseros__click",
                json!({"page": 1, "element": 4}),
                true,
            ),
            ("r3", "mcp__browseros__hover", json!({"page": 1}), true),
            (
                "r4",
                "mcp__browseros__scroll",
                json!({"page": 1, "element": 7}),
                true,
            ),
            (
                "s1",
                "mcp__browseros__evaluate",
                json!({"expression": "1", "element": 3}),
                false,
            ),
            (
                "s2",
                "mcp__browseros__navigate_page",
                json!({"page": 1, "url": "https://a.example/"}),
                false,
            ),
            (
                "s3",
                "mcp__whisper__write_note",
                json!({"name": "x", "body": "y"}),
                false,
            ),
        ] {
            h.handle(ask(rid, tool, input), t0());
            let row = &approvals::pending(h.conn(), t0()).unwrap()[0];
            assert_eq!(row.id, rid);
            assert_eq!(row.element, None, "{tool}");
            assert_eq!(row.element_unknown, unknown, "{tool}");
            assert_eq!(row.risky, unknown, "{tool}");
            h.decide(rid, false, t0()).unwrap();
        }
    }

    /// d194: one job limit, 16,000 characters, for typed and spoken jobs alike (both come through
    /// send_job): a job exactly at it is taken, one over it is refused, saying the limit.
    #[test]
    fn a_job_at_the_limit_is_taken_and_one_over_is_refused() {
        let (mut h, _rec, _d) = host();
        let at = "a".repeat(16_000);
        let (id, _) = h.send_job(&at, t0()).unwrap();
        assert_eq!(
            jobs::text(h.conn(), &id).unwrap().as_deref(),
            Some(at.as_str())
        );
        let over = "a".repeat(16_001);
        let e = h.send_job(&over, t0()).unwrap_err().to_string();
        assert!(e.contains("16,000"), "{e}");
        let e = h
            .send_job_from(&over, "voice", t0())
            .unwrap_err()
            .to_string();
        assert!(e.contains("16,000"), "{e}");
    }

    fn log_of(job: &str) -> FromSidecar {
        FromSidecar::Log {
            job: job.into(),
            text: "still working".into(),
        }
    }

    /// d195: a job the sidecar has said nothing about for 3 minutes is Not responding. Nothing
    /// fails on a timer: the job stays running, and the tick tells the panel (a State event).
    #[test]
    fn a_silent_job_is_not_responding_at_three_minutes() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("tidy my notes", t0()).unwrap();
        h.handle(log_of(&id), t0());
        assert!(h.not_responding(t0() + Duration::seconds(179)).is_empty());
        assert!(h.tick(t0() + Duration::seconds(179)).is_empty());
        assert_eq!(
            h.not_responding(t0() + Duration::minutes(3)),
            vec![id.clone()]
        );
        let ev = h.tick(t0() + Duration::minutes(3));
        assert!(
            ev.iter().any(|e| matches!(e, AgentEvent::State(_))),
            "the panel hears of it: {ev:?}"
        );
        assert!(h.tick(t0() + Duration::minutes(4)).is_empty(), "said once");
        assert_eq!(
            jobs::state(h.conn(), &id).unwrap().unwrap().0,
            jobs::status::RUNNING,
            "nothing fails on a timer"
        );
        // A sign of life brings it back.
        h.handle(log_of(&id), t0() + Duration::minutes(5));
        assert!(h.not_responding(t0() + Duration::minutes(5)).is_empty());
    }

    /// d195: a slow job that keeps sending signs of life (any message about it) never shows it.
    #[test]
    fn a_slow_job_with_signs_of_life_is_never_not_responding() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("compare three flights", t0()).unwrap();
        for m in (0..30).step_by(2) {
            let now = t0() + Duration::minutes(m);
            let msg = match m % 6 {
                0 => log_of(&id),
                2 => FromSidecar::Session {
                    job: id.clone(),
                    session_id: "s-1".into(),
                },
                _ => FromSidecar::Cost {
                    job: id.clone(),
                    cost_usd: 0.0,
                    input_tokens: 1,
                    output_tokens: 1,
                },
            };
            h.handle(msg, now);
            assert!(
                h.not_responding(now + Duration::seconds(179)).is_empty(),
                "{m}"
            );
        }
    }

    /// d195: waiting for the user's yes is not silence; the 3 minutes start again at the answer.
    #[test]
    fn an_approval_wait_is_never_not_responding() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let (id, _) = h.send_job("send the report", t0()).unwrap();
        h.handle(
            FromSidecar::ApprovalRequest {
                request_id: "toolu_w".into(),
                job: id.clone(),
                tool: "mcp__whisper__write_note".into(),
                input: json!({"name": "x", "body": "y"}),
                summary: "write a note".into(),
                detail: None,
                element: None,
                page: None,
                risky: false,
                action: None,
                code: None,
                rule: None,
            },
            t0() + Duration::minutes(1),
        );
        assert!(h.not_responding(t0() + Duration::minutes(30)).is_empty());
        assert!(h.tick(t0() + Duration::minutes(30)).is_empty());
        h.decide("toolu_w", true, t0() + Duration::minutes(30))
            .unwrap();
        assert!(h
            .not_responding(t0() + Duration::seconds(30 * 60 + 179))
            .is_empty());
        assert_eq!(
            h.not_responding(t0() + Duration::minutes(33)),
            vec![id.clone()]
        );
    }

    /// d195: Stop works in the core without the sidecar's answer: the job ends, its ask is
    /// denied, its slot is free for the next job and the panel's state no longer counts it.
    #[test]
    fn stop_frees_the_panel_and_the_slot_when_the_sidecar_never_answers() {
        let (mut h, rec, _d) = host();
        on(&mut h, &rec);
        let ids: Vec<String> = (0..=jobs::MAX_RUNNING)
            .map(|i| h.send_job(&format!("job {i}"), t0()).unwrap().0)
            .collect();
        let queued = ids.last().unwrap().clone();
        assert_eq!(
            jobs::state(h.conn(), &queued).unwrap().unwrap().0,
            jobs::status::QUEUED
        );
        rec.take();
        let later = t0() + Duration::minutes(3);
        assert!(h.not_responding(later).contains(&ids[0]));
        let ev = h.stop_job(&ids[0], later).unwrap();
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::State(_))));
        assert_eq!(
            jobs::state(h.conn(), &ids[0]).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(!h.not_responding(later).contains(&ids[0]));
        let sent = rec.take();
        assert!(sent
            .iter()
            .any(|m| matches!(m, ToSidecar::Cancel { id } if id == &ids[0])));
        assert_eq!(
            jobs_sent(&sent),
            vec![(queued.clone(), None)],
            "the slot is free"
        );
        // The sidecar's late word changes nothing.
        h.handle(
            FromSidecar::Done {
                job: ids[0].clone(),
                result: "done after all".into(),
            },
            later + Duration::minutes(1),
        );
        assert_eq!(
            jobs::state(h.conn(), &ids[0]).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(
            h.stop_job(&ids[0], later).is_err(),
            "an ended job can't be stopped"
        );
    }

    /// A sidecar whose process is gone: every send fails.
    struct Dead;
    impl Link for Dead {
        fn send(&mut self, _msg: &ToSidecar) -> anyhow::Result<()> {
            anyhow::bail!("the pipe is closed")
        }
    }

    /// d195: Stop works when the sidecar's process is already dead, before or after the core
    /// noticed.
    #[test]
    fn stop_works_when_the_sidecar_is_dead() {
        let (mut h, _rec, _d) = host();
        h.started(Box::new(Dead), t0());
        let (a, _) = h.send_job("job a", t0()).unwrap();
        let (b, _) = h.send_job("job b", t0()).unwrap();
        let later = t0() + Duration::minutes(3);
        h.stop_job(&a, later).unwrap();
        assert_eq!(
            jobs::state(h.conn(), &a).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(!h.not_responding(later).contains(&a));
        // The core noticed the process gone: b is held (paused or asking); Stop still ends it.
        h.failed("The agent stopped unexpectedly");
        h.stop_job(&b, later).unwrap();
        assert_eq!(
            jobs::state(h.conn(), &b).unwrap().unwrap().0,
            jobs::status::CANCELLED
        );
        assert!(approvals::pending(h.conn(), later).unwrap().is_empty());
        assert_eq!(h.state().parts.asks, 0);
    }

    /// vc-t6-26-L2: the core's element tools, ref fields and page-script tools are the sidecar's
    /// (app/ai/agent/src/target.ts), so the two never disagree on what acts on an element.
    #[test]
    fn the_element_tools_match_the_sidecars() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/agent/src/target.ts");
        let ts = std::fs::read_to_string(path).unwrap();
        let set = |name: &str| -> Vec<String> {
            let start = format!("const {name} = new Set([");
            let line = ts
                .lines()
                .find(|l| l.trim_start().starts_with(&start))
                .unwrap_or_else(|| panic!("{name} not found"));
            let inner = &line[line.find('[').unwrap() + 1..line.rfind(']').unwrap()];
            let mut names: Vec<String> = inner
                .split(',')
                .map(|s| s.trim().trim_matches('"').to_string())
                .collect();
            names.sort();
            names
        };
        let ours = |names: &[&str]| {
            let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        assert_eq!(set("ELEMENT_ACTIONS"), ours(&ELEMENT_TOOLS));
        assert_eq!(set("SCRIPT_TOOLS"), ours(&SCRIPT_TOOLS));
        let keys = REF_KEYS
            .iter()
            .map(|k| format!("\"{k}\""))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(
            ts.contains(&format!("for (const k of [{keys}])")),
            "refOf's fields"
        );
    }
}
