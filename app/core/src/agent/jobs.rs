//! Agent jobs and their schedules. A job runs while work mode is on, and no more than two run
//! together. A schedule missed while it was off runs a single time at the next switch-on, marked late.

use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension};

use super::approvals::{ms, rfc3339};
use super::repeat::{Repeat, FORMS};

use crate::ipc::agent::{BadgeParts, JobRow, MissedRow, ScheduleRow};

/// At most this many jobs run at once (the rest queue).
pub const MAX_RUNNING: usize = 2;
/// A schedule run starting more than this after its due time shows as late.
pub const LATE_AFTER_MS: i64 = 60_000;

/// A job's status, as stored.
pub mod status {
    /// Waiting for a free slot.
    pub const QUEUED: &str = "queued";
    /// Running in the sidecar.
    pub const RUNNING: &str = "running";
    /// Paused on an approval request.
    pub const WAITING: &str = "waiting";
    /// Was running when work mode turned off; resumes when it turns on.
    pub const PAUSED: &str = "paused";
    pub const DONE: &str = "done";
    pub const ERROR: &str = "error";
    pub const CANCELLED: &str = "cancelled";
    /// The #11 live findings (F1), as ruled on #12's F1: the user said no to one of its requests and
    /// no tool step succeeded after their last no, whatever its answer says (the answer is kept).
    pub const DECLINED: &str = "declined";
    /// t6-31 (decision 70): stopped at its own ceiling ($2 at first); "Continue?" waits for the user.
    pub const CEILING: &str = "ceiling";
}

/// A job the core should send to the sidecar now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub id: String,
    pub text: String,
    /// Set when resuming a saved session.
    pub resume_session: Option<String>,
    /// d264 chat: the chat the job belongs to, if any (its earlier turns go with it).
    pub thread: Option<String>,
}

fn insert(
    conn: &Connection,
    id: &str,
    text: &str,
    now: DateTime<Utc>,
    due: Option<i64>,
    late: bool,
) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO agent_jobs (id, text, status, created_at, due_at, late, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![id, text, status::QUEUED, ms(now), due, late, if due.is_some() { "schedule" } else { "typed" }],
    )?;
    Ok(())
}

pub fn create(conn: &Connection, id: &str, text: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
    insert(conn, id, text, now, None, false)
}

/// d264 chat: a job of a chat. Its thread is written by the same INSERT, so the job can never be picked
/// up (`pump`) before its thread is known; it is a typed job like any other.
pub fn create_in_thread(
    conn: &Connection,
    id: &str,
    text: &str,
    thread: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO agent_jobs (id, text, status, created_at, due_at, late, source, thread_id)
         VALUES (?1, ?2, ?3, ?4, NULL, 0, 'typed', ?5)",
        rusqlite::params![id, text, status::QUEUED, ms(now), thread],
    )?;
    Ok(())
}

/// t6-31: a job with its source ("typed" or "voice"; a schedule's runs say "schedule" themselves).
pub fn create_from(
    conn: &Connection,
    id: &str,
    text: &str,
    source: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    anyhow::ensure!(source == "typed" || source == "voice", "unknown job source");
    insert(conn, id, text, now, None, false)?;
    conn.execute(
        "UPDATE agent_jobs SET source = ?2 WHERE id = ?1",
        rusqlite::params![id, source],
    )?;
    Ok(())
}

/// d264 chat: the chat a job belongs to, if any.
pub fn thread_of(conn: &Connection, id: &str) -> anyhow::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT thread_id FROM agent_jobs WHERE id = ?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

pub fn exists(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    Ok(
        conn.query_row("SELECT count(*) FROM agent_jobs WHERE id = ?1", [id], |r| {
            r.get::<_, i64>(0)
        })? > 0,
    )
}

/// `past_jobs` gives at most this many, of at most this age.
const PAST_JOBS: usize = 10;
const PAST_DAYS: i64 = 7;
/// And each text of one is cut to this many characters.
const PAST_CHARS: usize = 200;

/// The agent's own earlier jobs, newest first: what was asked, how it ended and why.
pub fn past(
    conn: &Connection,
    current: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<serde_json::Value>> {
    // Deleted jobs have no row. A chat in its undo time is left out too.
    let mut stmt = conn.prepare(
        "SELECT COALESCE(ended_at, created_at), text, status, headline,
                EXISTS (SELECT 1 FROM agent_steps s
                    WHERE s.job = agent_jobs.id AND s.kind = 'answer')
         FROM agent_jobs
         WHERE id <> ?1 AND COALESCE(ended_at, created_at) >= ?2
           AND (status = ?8 OR (ended_at IS NOT NULL AND status IN (?3, ?4, ?5, ?6)))
           AND (thread_id IS NULL OR EXISTS (SELECT 1 FROM agent_threads t
                WHERE t.id = agent_jobs.thread_id AND t.deleted_at IS NULL))
         ORDER BY 1 DESC, rowid DESC LIMIT ?7",
    )?;
    let since = ms(now - chrono::Duration::days(PAST_DAYS));
    let jobs = stmt
        .query_map(
            rusqlite::params![
                current,
                since,
                status::DONE,
                status::ERROR,
                status::CANCELLED,
                status::DECLINED,
                PAST_JOBS as i64,
                status::CEILING
            ],
            |r| {
                let text: String = r.get(1)?;
                let stored: String = r.get(2)?;
                let why: Option<String> = r.get(3)?;
                let ending = match stored.as_str() {
                    status::DONE => "done",
                    status::ERROR => "failed",
                    status::CANCELLED | status::CEILING => "stopped",
                    _ => "declined",
                };
                // A finished or declined job's headline is its answer, which may hold page text: only
                // why a job failed or stopped is told. One that answered and then failed ended as
                // stuck (AI-13): its headline is the answer too.
                let answered: bool = r.get(4)?;
                let reason = match stored.as_str() {
                    status::DONE => None,
                    status::ERROR if answered => Some("It couldn't be done.".to_string()),
                    status::ERROR | status::CANCELLED | status::CEILING => {
                        why.map(|w| super::steps::line(&w, PAST_CHARS))
                    }
                    _ => Some("You said no.".to_string()),
                };
                Ok(serde_json::json!({
                    "at": rfc3339(r.get(0)?),
                    "text": super::steps::line(&text, PAST_CHARS),
                    "status": ending,
                    "reason": reason,
                }))
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(jobs)
}

/// t6-31: a job ended: its headline (the answer's first line, or why it stopped) and when.
pub fn end(conn: &Connection, id: &str, headline: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
    let first = headline
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    conn.execute(
        "UPDATE agent_jobs SET headline = ?2, ended_at = COALESCE(ended_at, ?3) WHERE id = ?1",
        rusqlite::params![id, super::steps::line(first, 200), ms(now)],
    )?;
    Ok(())
}

/// t6-31: the user opened the job. False for a job the core doesn't know.
pub fn set_seen(conn: &Connection, id: &str, now: DateTime<Utc>) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "UPDATE agent_jobs SET seen_at = ?2 WHERE id = ?1",
        rusqlite::params![id, ms(now)],
    )? > 0)
}

/// vc-t6-31fe-L6 (the chief of staff's ruling): THE agent badge, one number for the State event, the
/// app and the tray: finished jobs the user hasn't opened since they ended (cancelled ones aside),
/// jobs paused at their ceiling, and requests waiting for an answer.
pub fn badge(conn: &Connection) -> u32 {
    badge_parts(conn).total()
}

// Here, not in ipc/agent.rs: the bindings test reads every `pub fn` there as a command.
impl BadgeParts {
    /// The badge's number.
    pub fn total(&self) -> u32 {
        self.asks
            .saturating_add(self.paused)
            .saturating_add(self.unopened)
    }
}

/// Q5: the badge's parts, each a number of jobs: asks waiting, spending-limit pauses, and finished jobs not
/// opened since they ended.
pub fn badge_parts(conn: &Connection) -> BadgeParts {
    let count = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> u32 {
        conn.query_row(sql, params, |r| r.get::<_, i64>(0))
            .unwrap_or(0)
            .clamp(0, i64::from(u32::MAX)) as u32
    };
    BadgeParts {
        asks: super::approvals::badge(conn).unwrap_or(0),
        paused: count(
            "SELECT count(*) FROM agent_jobs WHERE status = ?1",
            rusqlite::params![status::CEILING],
        ),
        // Q6: a job the user declined isn't counted, even one stored "done" before #12 F1.
        unopened: count(
            &format!(
                "SELECT count(*) FROM agent_jobs WHERE status IN (?1, ?2) AND ended_at IS NOT NULL
                     AND (seen_at IS NULL OR seen_at < ended_at)
                     AND NOT (status = ?1 AND {DECLINED_BY_RECORDS})"
            ),
            rusqlite::params![status::DONE, status::ERROR],
        ),
    }
}

/// Q6 (the morning report): SQL true for an `agent_jobs` row the user declined, worked out from its
/// own records, so jobs stored "done" before #12 F1 read as declined without rewriting the user's
/// database. With approval steps in its timeline: the user (not Stop all) said no, and no tool or
/// screenshot step succeeded after a no (as `steps::declined_after_no`). A job older than the
/// timeline: its approvals hold a no with no yes after it.
const DECLINED_BY_RECORDS: &str = "(EXISTS (SELECT 1 FROM agent_steps d WHERE d.job = agent_jobs.id
        AND d.kind = 'approval' AND d.status = 'denied' AND d.answered_by = 'user'
        AND NOT EXISTS (SELECT 1 FROM agent_steps w WHERE w.job = d.job AND w.seq > d.seq
            AND w.kind IN ('tool', 'screenshot') AND w.status = 'ok'))
    OR (NOT EXISTS (SELECT 1 FROM agent_steps s WHERE s.job = agent_jobs.id AND s.kind = 'approval')
        AND EXISTS (SELECT 1 FROM approvals a WHERE a.job = agent_jobs.id AND a.allow = 0
            AND a.answered_at IS NOT NULL
            AND NOT EXISTS (SELECT 1 FROM approvals b WHERE b.job = a.job AND b.allow = 1
                AND b.answered_at > a.answered_at))))";

/// A job's status as the user reads it (Q6): a stored "done" the records show the user declined is
/// "declined"; every other status is as stored.
pub(super) fn shown_status_sql() -> String {
    format!(
        "CASE WHEN status = '{}' AND {DECLINED_BY_RECORDS} THEN '{}' ELSE status END",
        status::DONE,
        status::DECLINED
    )
}

/// t6-31: the job has spent its ceiling (a cent short counts: the SDK stops just under it).
pub fn over_ceiling(conn: &Connection, id: &str) -> bool {
    conn.query_row(
        "SELECT cost_usd >= ceiling_usd - 0.01 FROM agent_jobs WHERE id = ?1",
        [id],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

/// t6-31: the answer to "Continue?": another $2 for the job (it resumes where it stopped), or it
/// stops. False when the job isn't waiting at its ceiling.
pub fn continue_ceiling(conn: &Connection, id: &str, go: bool) -> anyhow::Result<bool> {
    let n = if go {
        conn.execute(
            "UPDATE agent_jobs SET status = ?2, ceiling_usd = ceiling_usd + ?4 WHERE id = ?1 AND status = ?3",
            rusqlite::params![id, status::PAUSED, status::CEILING, JOB_CEILING_USD],
        )?
    } else {
        conn.execute(
            "UPDATE agent_jobs SET status = ?2 WHERE id = ?1 AND status = ?3",
            rusqlite::params![id, status::CANCELLED, status::CEILING],
        )?
    };
    Ok(n > 0)
}

pub fn set_status(conn: &Connection, id: &str, status: &str) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE agent_jobs SET status = ?2 WHERE id = ?1",
        [id, status],
    )?;
    Ok(())
}

pub fn set_session(conn: &Connection, id: &str, session_id: &str) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE agent_jobs SET session_id = ?2 WHERE id = ?1",
        [id, session_id],
    )?;
    Ok(())
}

/// A job's status and saved session, if the job exists.
pub fn state(conn: &Connection, id: &str) -> anyhow::Result<Option<(String, Option<String>)>> {
    Ok(conn
        .query_row(
            "SELECT status, session_id FROM agent_jobs WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// The text of a job, for resuming it.
pub fn text(conn: &Connection, id: &str) -> anyhow::Result<Option<String>> {
    Ok(conn
        .query_row("SELECT text FROM agent_jobs WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?)
}

/// t6-30: a run missed by at most this much while Whisper wasn't running still runs once on start
/// (G14's catch-up); a longer miss becomes a notice.
pub const CATCH_UP_MS: i64 = 60 * 60 * 1000;

/// d206: names a run of a cancelled schedule (a run's id is `s<schedule>-<n>`).
const OF_CANCELLED_SCHEDULE: &str =
    "EXISTS (SELECT 1 FROM schedules s WHERE s.cancelled_at IS NOT \
     NULL AND agent_jobs.id LIKE 's' || s.id || '-%')";

/// d206: the runs of cancelled schedules that a pause left (paused, queued again, or at their own
/// spending limit) and, with `pausing`, the running ones a pause is about to take (vb-b4-L4: and
/// those waiting on an ask): each ends then, since going on would spend with no new yes. Oldest
/// first.
pub fn cancelled_runs(conn: &Connection, pausing: bool) -> anyhow::Result<Vec<String>> {
    let sql = format!(
        "SELECT id FROM agent_jobs WHERE status IN (?1, ?2, ?3, ?4, ?5) AND {OF_CANCELLED_SCHEDULE}
         ORDER BY created_at, rowid"
    );
    let (running, waiting) = if pausing {
        (status::RUNNING, status::WAITING)
    } else {
        (status::PAUSED, status::PAUSED)
    };
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params![
            status::PAUSED,
            status::QUEUED,
            status::CEILING,
            running,
            waiting
        ],
        |r| r.get(0),
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Marks queued and paused jobs running, oldest first, while fewer than `limit` run (MAX_RUNNING in
/// work mode, 1 in a woken run). A woken run (`woken`) starts queued runs only: a paused job waits
/// for work mode.
pub fn take_startable(conn: &Connection, limit: usize, woken: bool) -> anyhow::Result<Vec<Start>> {
    take_startable_at_most(conn, limit, woken, usize::MAX)
}

/// vb-b4-M2: as `take_startable`, starting at most `most` jobs (as many as the money allows).
pub fn take_startable_at_most(
    conn: &Connection,
    limit: usize,
    woken: bool,
    most: usize,
) -> anyhow::Result<Vec<Start>> {
    let running: i64 = conn.query_row(
        "SELECT count(*) FROM agent_jobs WHERE status = ?1",
        [status::RUNNING],
        |r| r.get(0),
    )?;
    let free = (limit as i64 - running)
        .max(0)
        .min(i64::try_from(most).unwrap_or(i64::MAX));
    // d206: the backstop: a cancelled schedule's run never starts again, whatever paused it.
    // vb-b4-M3: nor does a job with an open ask: it waits for the yes.
    let mut stmt = conn.prepare(&format!(
        "SELECT id, text, CASE WHEN status = ?1 THEN session_id END, thread_id FROM agent_jobs
         WHERE status IN (?1, ?2) AND NOT (?4 AND status = ?1) AND NOT {OF_CANCELLED_SCHEDULE}
           AND NOT EXISTS (SELECT 1 FROM approvals a WHERE a.job = agent_jobs.id
                           AND a.answered_at IS NULL)
         ORDER BY coalesce(due_at, created_at), created_at, rowid LIMIT ?3"
    ))?;
    let starts: Vec<Start> = stmt
        .query_map(
            rusqlite::params![status::PAUSED, status::QUEUED, free, woken],
            |r| {
                Ok(Start {
                    id: r.get(0)?,
                    text: r.get(1)?,
                    resume_session: r.get(2)?,
                    thread: r.get(3)?,
                })
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    for s in &starts {
        set_status(conn, &s.id, status::RUNNING)?;
        conn.execute(
            "UPDATE agent_jobs SET started_at = COALESCE(started_at, ?2) WHERE id = ?1",
            rusqlite::params![s.id, Utc::now().timestamp_millis()],
        )?;
    }
    Ok(starts)
}

/// Work mode off: running jobs become paused (they resume with their session), or queued if they
/// never got one. Waiting jobs stay waiting.
pub fn pause_all(conn: &Connection) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE agent_jobs SET status = CASE WHEN session_id IS NULL THEN ?2 ELSE ?3 END WHERE status = ?1",
        [status::RUNNING, status::QUEUED, status::PAUSED],
    )?;
    Ok(())
}

/// t6-30 vc-t6-30-M1: a woken run that ends (its cap, or its sidecar gone) parks the jobs it was
/// running, even one with no session yet, so they don't wake the agent again; a schedule's next time,
/// or work mode, runs them.
pub fn park_running(conn: &Connection) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE agent_jobs SET status = ?2 WHERE status = ?1",
        [status::RUNNING, status::PAUSED],
    )?;
    Ok(())
}

/// t6-32 (decision 71): the daily spend cap, its setting and its bounds (inside the $50 ceiling).
pub const SPEND_CAP_KEY: &str = "spend_cap_usd";
pub const DEFAULT_SPEND_CAP: f64 = 5.0;
pub const MIN_SPEND_CAP: f64 = 0.5;
pub const MAX_SPEND_CAP: f64 = 50.0;

fn day(now: DateTime<Utc>) -> String {
    now.with_timezone(&chrono::Local)
        .format("%Y-%m-%d")
        .to_string()
}

/// t6-32: adds a cost to today's spend (the user's local day).
pub fn add_spend(conn: &Connection, now: DateTime<Utc>, usd: f64) -> anyhow::Result<()> {
    if !(usd.is_finite() && usd > 0.0) {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO agent_spend (day, usd) VALUES (?1, ?2)
         ON CONFLICT (day) DO UPDATE SET usd = usd + excluded.usd",
        rusqlite::params![day(now), usd],
    )?;
    Ok(())
}

/// t6-32: what the agent spent today.
pub fn spent_today(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<f64> {
    Ok(conn
        .query_row(
            "SELECT usd FROM agent_spend WHERE day = ?1",
            [day(now)],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0.0))
}

/// t6-32: the daily cap (a stored value out of bounds reads as the default).
pub fn spend_cap(conn: &Connection) -> f64 {
    conn.query_row(
        "SELECT value FROM agent_settings WHERE key = ?1",
        [SPEND_CAP_KEY],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|v| v.parse::<f64>().ok())
    .filter(|v| v.is_finite() && (MIN_SPEND_CAP..=MAX_SPEND_CAP).contains(v))
    .unwrap_or(DEFAULT_SPEND_CAP)
}

pub fn set_spend_cap(conn: &Connection, usd: f64) -> anyhow::Result<()> {
    anyhow::ensure!(
        usd.is_finite() && (MIN_SPEND_CAP..=MAX_SPEND_CAP).contains(&usd),
        "The daily agent spending cap can be from $0.50 to $50."
    );
    conn.execute(
        "INSERT INTO agent_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        rusqlite::params![SPEND_CAP_KEY, usd.to_string()],
    )?;
    Ok(())
}

/// Decision 74 (M3): a job's own ceiling (decision 70) and the agent's total ceiling (decision 71).
pub const JOB_CEILING_USD: f64 = 2.0;
pub const TOTAL_CEILING_USD: f64 = 50.0;

/// What one job has cost so far.
pub fn job_cost(conn: &Connection, id: &str) -> anyhow::Result<f64> {
    Ok(conn
        .query_row("SELECT cost_usd FROM agent_jobs WHERE id = ?1", [id], |r| {
            r.get::<_, f64>(0)
        })
        .optional()?
        .unwrap_or(0.0))
}

/// Decision 74 (M3): a run's maxBudgetUsd, the smallest of what is left of the job's $2 ceiling,
/// today's cap and the $50 total; never below zero. Fails closed: a read that fails leaves nothing.
pub fn run_budget(conn: &Connection, id: &str, now: DateTime<Utc>) -> f64 {
    shared_budget(conn, id, now, 0.0, 1)
}

/// vb-hunt-a-M3 with vb-b4-M2: a job doesn't start with less than this while live jobs can still
/// spend what is left, and jobs starting together split it only while each share is at least this;
/// the others wait. A real floor (the sidecar's MIN_RUN_BUDGET, $0.005, is no run at all).
pub const MIN_START_USD: f64 = 0.10;

/// vb-hunt-a-M3: what is left to spend now, the smaller of today's cap and the $50 total less what
/// each has spent; never below zero. Fails closed: a read that fails leaves nothing.
pub fn room(conn: &Connection, now: DateTime<Utc>) -> f64 {
    let left = || -> anyhow::Result<f64> {
        let today = spend_cap(conn) - spent_today(conn, now)?;
        Ok(today.min(TOTAL_CEILING_USD - spent(conn)?))
    };
    left().unwrap_or(0.0).max(0.0)
}

/// Decision 74 (M3) with vb-hunt-a-M3: a run's maxBudgetUsd when `share` jobs start together and
/// live jobs can still spend `reserved`: the smaller of what is left of the job's ceiling and its
/// share of what is left of today's cap and the $50 total once `reserved` is set aside. Never below
/// zero; fails closed.
pub fn shared_budget(
    conn: &Connection,
    id: &str,
    now: DateTime<Utc>,
    reserved: f64,
    share: usize,
) -> f64 {
    let left = || -> anyhow::Result<f64> {
        let ceiling: f64 = conn
            .query_row(
                "SELECT ceiling_usd FROM agent_jobs WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(JOB_CEILING_USD);
        let job = ceiling - job_cost(conn, id)?;
        let today = spend_cap(conn) - spent_today(conn, now)?;
        let total = TOTAL_CEILING_USD - spent(conn)?;
        Ok(job.min((today.min(total) - reserved) / share.max(1) as f64))
    };
    left().unwrap_or(0.0).max(0.0)
}

/// t6-32: the jobs not yet ended (queued, running, paused or waiting for a yes), oldest first.
pub fn active_ids(conn: &Connection) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_jobs WHERE status IN (?1, ?2, ?3, ?4, ?5) ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map(
        [
            status::QUEUED,
            status::RUNNING,
            status::PAUSED,
            status::WAITING,
            status::CEILING,
        ],
        |r| r.get(0),
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// t6-32: the jobs not yet ended that are queued (none of them has started).
pub fn queued_ids(conn: &Connection) -> anyhow::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT id FROM agent_jobs WHERE status = ?1 ORDER BY created_at, rowid")?;
    let rows = stmt.query_map([status::QUEUED], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// t6-32: whether a job hasn't ended yet.
pub fn is_active(conn: &Connection, id: &str) -> bool {
    conn.query_row(
        "SELECT count(*) FROM agent_jobs WHERE id = ?1 AND status IN (?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            id,
            status::QUEUED,
            status::RUNNING,
            status::PAUSED,
            status::WAITING,
            status::CEILING
        ],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

/// t6-32: Stop all denies every request still open.
pub fn deny_open_requests(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "UPDATE approvals SET answered_at = ?1, allow = 0 WHERE answered_at IS NULL",
        [ms(now)],
    )?)
}

/// Recent jobs, newest first.
pub fn list(conn: &Connection, limit: u32) -> anyhow::Result<Vec<JobRow>> {
    select(
        conn,
        "ORDER BY created_at DESC, rowid DESC LIMIT ?1",
        rusqlite::params![limit],
    )
}

/// vb-hunt-a-M7: the Jobs tab's list: the newest `limit` jobs, then, older than those and newest
/// first, every job the badge or a notice can open (ended unopened, not ended, with an ask open)
/// and the jobs in `opened` (opened in the app this run, so an open detail stays open once seen).
pub fn listed(conn: &Connection, limit: u32, opened: &[String]) -> anyhow::Result<Vec<JobRow>> {
    let mut out = list(conn, limit)?;
    let mut older = select(
        conn,
        "WHERE (ended_at IS NOT NULL AND (seen_at IS NULL OR seen_at < ended_at))
            OR status IN (?1, ?2, ?3, ?4, ?5)
            OR EXISTS (SELECT 1 FROM approvals a WHERE a.job = agent_jobs.id AND a.answered_at IS NULL)
         ORDER BY created_at DESC, rowid DESC",
        rusqlite::params![
            status::QUEUED,
            status::RUNNING,
            status::PAUSED,
            status::WAITING,
            status::CEILING
        ],
    )?;
    for id in opened {
        older.extend(select(conn, "WHERE id = ?1", rusqlite::params![id])?);
    }
    let mut seen: std::collections::HashSet<String> = out.iter().map(|j| j.id.clone()).collect();
    older.retain(|j| seen.insert(j.id.clone()));
    // Stable: the select's own order (newest first) holds among equal times.
    older.sort_by_cached_key(|j| {
        std::cmp::Reverse(
            DateTime::parse_from_rfc3339(&j.created_at)
                .map(|t| t.timestamp_millis())
                .unwrap_or(0),
        )
    });
    out.extend(older);
    Ok(out)
}

/// t6-31-be §C (Dict Backend): the jobs the notices and the badge look at, with no cap: every job
/// that ended unopened, every job paused at its ceiling, and the jobs in `ids` (those with a notice
/// still showing, or an ask waiting; VB t6-31-be L6), oldest first.
pub fn attention(conn: &Connection, ids: &[String]) -> anyhow::Result<Vec<JobRow>> {
    let mut out = select(
        conn,
        "WHERE (ended_at IS NOT NULL AND (seen_at IS NULL OR seen_at < ended_at)) OR status = ?1
         ORDER BY created_at, rowid",
        rusqlite::params![status::CEILING],
    )?;
    for id in ids {
        if !out.iter().any(|j| &j.id == id) {
            out.extend(select(conn, "WHERE id = ?1", rusqlite::params![id])?);
        }
    }
    Ok(out)
}

/// Jobs as rows, `tail` (a WHERE and ORDER clause) picking which.
fn select(
    conn: &Connection,
    tail: &str,
    params: &[&dyn rusqlite::ToSql],
) -> anyhow::Result<Vec<JobRow>> {
    // Q6: the status as the user reads it (old declined jobs stored "done" read as declined).
    let mut stmt = conn.prepare(&format!(
        "SELECT id, text, {}, created_at, due_at, late, cost_usd, headline,
                CASE source WHEN 'block' THEN 'typed' ELSE source END, started_at,
                ended_at, input_tokens, output_tokens, seen_at,
                status IN ('done', 'error', 'cancelled', 'declined') AND (thread_id IS NULL OR id = (
                    SELECT l.id FROM agent_jobs l JOIN agent_threads t
                        ON t.id = l.thread_id AND t.deleted_at IS NULL
                    WHERE l.thread_id = agent_jobs.thread_id
                    ORDER BY l.created_at DESC, l.rowid DESC LIMIT 1))
         FROM agent_jobs {tail}",
        shown_status_sql()
    ))?;
    let rows = stmt.query_map(params, |r| {
        let due: Option<i64> = r.get(4)?;
        let started: Option<i64> = r.get(9)?;
        let ended: Option<i64> = r.get(10)?;
        let seen: Option<i64> = r.get(13)?;
        Ok(JobRow {
            id: r.get(0)?,
            text: r.get(1)?,
            status: r.get(2)?,
            created_at: rfc3339(r.get(3)?),
            due_at: due.map(rfc3339),
            late: r.get(5)?,
            cost_usd: r.get(6)?,
            headline: r.get(7)?,
            source: r.get(8)?,
            models: Vec::new(),
            started_at: started.map(rfc3339),
            ended_at: ended.map(rfc3339),
            input_tokens: r.get::<_, i64>(11)?.clamp(0, u32::MAX as i64) as u32,
            output_tokens: r.get::<_, i64>(12)?.clamp(0, u32::MAX as i64) as u32,
            // vb-t6-31-L1: a job opened while it ran is unseen again once it ends.
            seen: match (ended, seen) {
                (None, _) => true,
                (Some(e), Some(s)) => s >= e,
                (Some(_), None) => false,
            },
            seen_at: seen.map(rfc3339),
            can_reply: r.get::<_, Option<bool>>(14)?.unwrap_or(false),
        })
    })?;
    let mut out: Vec<JobRow> = rows.collect::<rusqlite::Result<_>>()?;
    for row in &mut out {
        row.models = super::steps::models(conn, &row.id)?;
    }
    Ok(out)
}

/// Adds one SDK run's cost and tokens to its job (t6-26 G7). A cost for a job the core doesn't
/// know is dropped; a negative or non-finite one counts as nothing.
pub fn add_cost(
    conn: &Connection,
    job: &str,
    cost_usd: f64,
    input_tokens: u64,
    output_tokens: u64,
) -> anyhow::Result<()> {
    let cost = if cost_usd.is_finite() && cost_usd > 0.0 {
        cost_usd
    } else {
        0.0
    };
    // vb-hunt-a-M4: the running total starts from the sum before this cost, which then adds to both.
    ensure_total(conn)?;
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let n = tx.execute(
        "UPDATE agent_jobs SET cost_usd = cost_usd + ?2, input_tokens = input_tokens + ?3,
         output_tokens = output_tokens + ?4 WHERE id = ?1",
        rusqlite::params![
            job,
            cost,
            i64::try_from(input_tokens).unwrap_or(i64::MAX),
            i64::try_from(output_tokens).unwrap_or(i64::MAX)
        ],
    )?;
    if n > 0 && cost > 0.0 {
        tx.execute(
            "UPDATE agent_settings SET value = CAST(value AS REAL) + ?2 WHERE key = ?1",
            rusqlite::params![TOTAL_KEY, cost],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// vb-hunt-a-M4: what the agent has ever spent, kept apart from the jobs' rows (in agent_settings),
/// so deleting jobs or pruning history never lowers it.
const TOTAL_KEY: &str = "spent_total_usd";

/// vb-hunt-a-M4: a database from before the running total starts it from its jobs' sum (vb-b4-L1
/// (c): or the daily spend's, which is never pruned, when that is more). Every path
/// that reads it, adds to it or deletes a job calls this first, so no delete comes before it.
pub(crate) fn ensure_total(conn: &Connection) -> anyhow::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO agent_settings (key, value)
         SELECT ?1, MAX(
             (SELECT COALESCE(SUM(cost_usd), 0.0) FROM agent_jobs),
             (SELECT COALESCE(SUM(usd), 0.0) FROM agent_spend))",
        [TOTAL_KEY],
    )?;
    Ok(())
}

/// What the agent has spent so far, in US dollars (vb-hunt-a-M4: the running total, never less than
/// the jobs still kept, so a total that can't be read fails closed).
pub fn spent(conn: &Connection) -> anyhow::Result<f64> {
    ensure_total(conn)?;
    let total: f64 = conn.query_row(
        "SELECT CAST(value AS REAL) FROM agent_settings WHERE key = ?1",
        [TOTAL_KEY],
        |r| r.get(0),
    )?;
    let rows: f64 = conn.query_row(
        "SELECT COALESCE(SUM(cost_usd), 0.0) FROM agent_jobs",
        [],
        |r| r.get(0),
    )?;
    Ok(total.max(rows))
}

/// Stores a schedule whose first run is `first_run`, with `every` in its stored form (`Repeat`:
/// `30m`, `weekdays@07:00`). The tool picks `first_run` (`Repeat::first_run`, never in the past).
pub fn add_schedule(
    conn: &Connection,
    text: &str,
    every: &str,
    first_run: DateTime<Utc>,
) -> anyhow::Result<i64> {
    let repeat = Repeat::parse(every).ok_or_else(|| anyhow::anyhow!("{FORMS}"))?;
    anyhow::ensure!(
        !text.trim().is_empty() && text.len() <= 2000,
        "text: 1 to 2000 characters"
    );
    conn.execute(
        "INSERT INTO schedules (text, every, next_run) VALUES (?1, ?2, ?3)",
        rusqlite::params![text.trim(), repeat.canonical(), ms(first_run)],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn schedules(conn: &Connection) -> anyhow::Result<Vec<ScheduleRow>> {
    let mut stmt =
        conn.prepare("SELECT id, text, every, next_run FROM schedules WHERE cancelled_at IS NULL ORDER BY next_run, id")?;
    let rows = stmt.query_map([], |r| {
        Ok(ScheduleRow {
            id: r.get(0)?,
            text: r.get(1)?,
            every: r.get(2)?,
            next_run: rfc3339(r.get(3)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Queues one job per schedule that is due, marked late when it is more than a minute overdue, and
/// moves each schedule's next run past `now` (missed runs collapse into this one). Clock times are
/// the user's local time.
pub fn queue_due(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<Vec<String>> {
    queue_due_in(conn, now, &chrono::Local)
}

/// t6-27 G14: a schedule's run still queued or under way (running, waiting for a yes, paused), if any.
fn pending_run(conn: &Connection, sid: i64) -> anyhow::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM agent_jobs WHERE id LIKE ?1 AND status IN (?2, ?3, ?4, ?5)
             ORDER BY created_at, rowid LIMIT 1",
            rusqlite::params![
                format!("s{sid}-%"),
                status::QUEUED,
                status::RUNNING,
                status::WAITING,
                status::PAUSED
            ],
            |r| r.get(0),
        )
        .optional()?)
}

/// `queue_due` with clock times in `tz` (tests use a fixed zone).
pub fn queue_due_in<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Utc>,
    tz: &Tz,
) -> anyhow::Result<Vec<String>> {
    let due: Vec<(i64, String, String, i64)> = conn
        .prepare("SELECT id, text, every, next_run FROM schedules WHERE next_run <= ?1 AND cancelled_at IS NULL ORDER BY next_run, id")?
        .query_map([ms(now)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut ids = Vec::new();
    for (sid, text, every, next_run) in due {
        let id = format!("s{sid}-{next_run}");
        // t6-27 G14: one run of a schedule at a time. While one is still queued or under way (work
        // mode was off, the sidecar restarting), a due run collapses into it instead of piling up.
        let queue = pending_run(conn, sid)?.is_none();
        if queue {
            insert(
                conn,
                &id,
                &text,
                now,
                Some(next_run),
                ms(now) - next_run > LATE_AFTER_MS,
            )?;
        } else {
            // t6-30 vc-t6-30-M1: a run parked at a woken run's cap (or paused with work mode off) is
            // due again at its schedule's next time: it is queued again, still the one run (G14).
            conn.execute(
                "UPDATE agent_jobs SET status = ?2 WHERE id LIKE ?1 AND status = ?3",
                rusqlite::params![format!("s{sid}-%"), status::QUEUED, status::PAUSED],
            )?;
        }
        // A schedule whose repeat no longer parses runs this once and then stops.
        let next = match Repeat::parse(&every) {
            Some(r) => ms(r.next_run(from_ms(next_run), now, tz)),
            None => i64::MAX / 4,
        };
        conn.execute(
            "UPDATE schedules SET next_run = ?2 WHERE id = ?1",
            rusqlite::params![sid, next],
        )?;
        if queue {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Cancels a schedule (t6-27 G13): it stops being listed and run, its row is kept with the time
/// (history), and its runs still queued are cancelled. A running one finishes. False when there is
/// no such active schedule.
pub fn cancel_schedule(conn: &Connection, id: i64, now: DateTime<Utc>) -> anyhow::Result<bool> {
    let changed = conn.execute(
        "UPDATE schedules SET cancelled_at = ?2 WHERE id = ?1 AND cancelled_at IS NULL",
        rusqlite::params![id, ms(now)],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    conn.execute(
        "UPDATE agent_jobs SET status = ?2 WHERE id LIKE ?1 AND status = ?3",
        rusqlite::params![format!("s{id}-%"), status::CANCELLED, status::QUEUED],
    )?;
    // Its missed notice goes too: Run now on it must start nothing.
    conn.execute("DELETE FROM agent_missed WHERE schedule_id = ?1", [id])?;
    Ok(true)
}

/// vb-hunt-a-H2: a schedule's runs that wait (paused, waiting for a yes, or at their limit), which
/// stopping it ends too; oldest first.
pub fn waiting_runs(conn: &Connection, schedule: i64) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_jobs WHERE id LIKE ?1 AND status IN (?2, ?3, ?4)
         ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map(
        rusqlite::params![
            format!("s{schedule}-%"),
            status::PAUSED,
            status::WAITING,
            status::CEILING
        ],
        |r| r.get(0),
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// vb-hunt-a-H2: denies every request still open of one job.
pub fn deny_requests_of(conn: &Connection, job: &str, now: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "UPDATE approvals SET answered_at = ?2, allow = 0 WHERE job = ?1 AND answered_at IS NULL",
        rusqlite::params![job, ms(now)],
    )?)
}

/// t6-30: schedules due longer ago than `older_than_ms` become one missed notice each (the latest
/// missed time) and move to their next time after now. At start that is CATCH_UP_MS (a shorter miss
/// stays due and runs once); with the wake setting off it is 0 (nothing due runs).
pub fn miss_due<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Utc>,
    older_than_ms: i64,
    tz: &Tz,
) -> anyhow::Result<usize> {
    let rows: Vec<(i64, String, String, i64)> = conn
        .prepare(
            "SELECT id, text, every, next_run FROM schedules
             WHERE cancelled_at IS NULL AND next_run <= ?1 ORDER BY next_run, id",
        )?
        .query_map([ms(now) - older_than_ms], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (sid, text, every, next_run) in &rows {
        let (last, next) = match Repeat::parse(every) {
            Some(r) => {
                // The latest time it should have run, then its next time after now.
                let mut last = from_ms(*next_run);
                for _ in 0..10_000 {
                    let n = r.next_run(last, last, tz);
                    if n > now {
                        break;
                    }
                    last = n;
                }
                (last, ms(r.next_run(last, now, tz)))
            }
            None => (from_ms(*next_run), i64::MAX / 4),
        };
        conn.execute(
            "INSERT INTO agent_missed (schedule_id, text, due_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (schedule_id) DO UPDATE SET text = excluded.text,
                 due_at = max(due_at, excluded.due_at)",
            rusqlite::params![sid, text, ms(last)],
        )?;
        conn.execute(
            "UPDATE schedules SET next_run = ?2 WHERE id = ?1",
            rusqlite::params![sid, next],
        )?;
    }
    Ok(rows.len())
}

/// The missed notices, oldest first. `started` is when this Whisper started: a run due before it
/// was missed with Whisper closed; one due after, with Whisper running and work mode off.
pub fn missed(conn: &Connection, started: DateTime<Utc>) -> anyhow::Result<Vec<MissedRow>> {
    let since = ms(started);
    let mut stmt = conn.prepare(
        "SELECT m.schedule_id, m.text, m.due_at FROM agent_missed m
         JOIN schedules s ON s.id = m.schedule_id AND s.cancelled_at IS NULL
         ORDER BY m.due_at, m.schedule_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let due: i64 = r.get(2)?;
        Ok(MissedRow {
            schedule_id: r.get(0)?,
            text: r.get(1)?,
            due_at: rfc3339(due),
            reason: if due < since {
                "whisper_closed"
            } else {
                "work_mode_off"
            }
            .to_string(),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Run now: queues one run of the missed job and clears its notice. None when there's no notice.
/// vb-hunt-a-M8: one run of a schedule at a time (G14, as `queue_due`): when one is already queued
/// or under way, that run is the one (no second run, no double cost or actions) and the notice clears.
pub fn run_missed(
    conn: &Connection,
    schedule_id: i64,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<String>> {
    // A cancelled schedule's notice never starts a run (a stale Run now, or a direct call).
    let text: Option<String> = conn
        .query_row(
            "SELECT m.text FROM agent_missed m JOIN schedules s ON s.id = m.schedule_id
             WHERE m.schedule_id = ?1 AND s.cancelled_at IS NULL",
            [schedule_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(text) = text else { return Ok(None) };
    let id = match pending_run(conn, schedule_id)? {
        Some(run) => {
            // A paused one is queued again, as `queue_due` does when it comes due.
            conn.execute(
                "UPDATE agent_jobs SET status = ?2 WHERE id = ?1 AND status = ?3",
                rusqlite::params![run, status::QUEUED, status::PAUSED],
            )?;
            run
        }
        None => {
            let id = format!("s{schedule_id}-r{}", ms(now));
            insert(conn, &id, &text, now, Some(ms(now)), false)?;
            id
        }
    };
    conn.execute(
        "DELETE FROM agent_missed WHERE schedule_id = ?1",
        [schedule_id],
    )?;
    Ok(Some(id))
}

/// Skip: clears the notice. False when there was none.
pub fn skip_missed(conn: &Connection, schedule_id: i64) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "DELETE FROM agent_missed WHERE schedule_id = ?1",
        [schedule_id],
    )? > 0)
}

/// Whether a woken run has something to do: a schedule due or a job queued. vb-hunt-a-M5: a woken
/// run starts queued jobs only, so a job answered with work mode off (like a paused one) waits for
/// work mode; counting it here woke the agent every minute to do nothing.
pub fn has_wake_work(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT (SELECT count(*) FROM schedules WHERE cancelled_at IS NULL AND next_run <= ?1)
              + (SELECT count(*) FROM agent_jobs WHERE status = ?2)",
        rusqlite::params![ms(now), status::QUEUED],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// A woken run's job still under way (queued, running or waiting for a yes), by its text. A paused
/// job isn't one: it waits for work mode.
pub fn active_job(conn: &Connection) -> anyhow::Result<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT text, status FROM agent_jobs WHERE status IN (?1, ?2, ?3)
             ORDER BY CASE status WHEN ?2 THEN 0 WHEN ?3 THEN 1 ELSE 2 END, coalesce(due_at, created_at)
             LIMIT 1",
            rusqlite::params![status::QUEUED, status::RUNNING, status::WAITING],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// The agent's own setting `key`, else `default`.
pub fn setting(conn: &Connection, key: &str, default: bool) -> bool {
    conn.query_row(
        "SELECT value FROM agent_settings WHERE key = ?1",
        [key],
        |r| r.get::<_, String>(0),
    )
    .map(|v| v == "1")
    .unwrap_or(default)
}

pub fn set_setting(conn: &Connection, key: &str, on: bool) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO agent_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, if on { "1" } else { "0" }],
    )?;
    Ok(())
}

/// t6-31-be §C: the agent's own text setting `key`, if set.
pub fn text_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM agent_settings WHERE key = ?1",
        [key],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

pub fn set_text_setting(conn: &Connection, key: &str, value: &str) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO agent_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

/// A stored time (ms since the epoch) back as a time.
fn from_ms(t: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(t).unwrap_or(DateTime::<Utc>::MAX_UTC)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approvals::tests::{db, t0};
    use chrono::Duration;

    /// t6-30 (decision 66, item 4): at start, a run missed by an hour or less stays due (one
    /// catch-up); a longer miss becomes one notice per job, with its latest missed time, and the
    /// schedule moves to its next time after now.
    #[test]
    fn misses_at_start_run_once_or_become_one_notice() {
        let conn = db();
        let fresh = add_schedule(&conn, "stretch", "30m", t0() - Duration::minutes(40)).unwrap();
        let stale = add_schedule(&conn, "mail", "1h", t0() - Duration::hours(5)).unwrap();
        assert_eq!(miss_due(&conn, t0(), CATCH_UP_MS, &Utc).unwrap(), 1);
        let m = missed(&conn, t0()).unwrap();
        assert_eq!(m.len(), 1, "one notice for the job missed five times");
        assert_eq!(m[0].schedule_id, stale);
        assert_eq!(m[0].text, "mail");
        assert_eq!(m[0].due_at, rfc3339(ms(t0())));
        // P0 item 6: the reason follows when Whisper started.
        assert_eq!(
            m[0].reason, "work_mode_off",
            "due at or after the start: Whisper was running"
        );
        assert_eq!(
            missed(&conn, t0() + Duration::minutes(1)).unwrap()[0].reason,
            "whisper_closed"
        );
        let next = |id: i64| {
            schedules(&conn)
                .unwrap()
                .into_iter()
                .find(|s| s.id == id)
                .unwrap()
                .next_run
        };
        assert_eq!(next(stale), rfc3339(ms(t0() + Duration::hours(1))));
        // The fresh one is still due: it runs once, late.
        assert_eq!(next(fresh), rfc3339(ms(t0() - Duration::minutes(40))));
        assert_eq!(queue_due(&conn, t0()).unwrap().len(), 1);
    }

    #[test]
    fn a_missed_notice_runs_now_or_is_skipped() {
        let conn = db();
        let a = add_schedule(&conn, "mail", "1h", t0() - Duration::hours(5)).unwrap();
        let b = add_schedule(&conn, "news", "1h", t0() - Duration::hours(5)).unwrap();
        // The wake setting off: anything due is missed, even a minute late.
        assert_eq!(miss_due(&conn, t0(), 0, &Utc).unwrap(), 2);
        let id = run_missed(&conn, a, t0()).unwrap().unwrap();
        assert_eq!(list(&conn, 10).unwrap()[0].id, id);
        assert!(skip_missed(&conn, b).unwrap());
        assert!(missed(&conn, t0()).unwrap().is_empty());
        assert_eq!(run_missed(&conn, a, t0()).unwrap(), None);
        assert!(!skip_missed(&conn, b).unwrap());
    }

    #[test]
    fn wake_work_and_one_at_a_time() {
        let conn = db();
        assert!(!has_wake_work(&conn, t0()).unwrap());
        add_schedule(&conn, "mail", "1h", t0()).unwrap();
        assert!(has_wake_work(&conn, t0()).unwrap());
        queue_due(&conn, t0()).unwrap();
        create(&conn, "j2", "news", t0() + Duration::seconds(1)).unwrap();
        assert_eq!(
            take_startable(&conn, 1, true).unwrap().len(),
            1,
            "a woken run starts one job"
        );
        assert!(take_startable(&conn, 1, true).unwrap().is_empty());
        assert!(active_job(&conn).unwrap().is_some());
        assert!(setting(&conn, "x", true));
        set_setting(&conn, "x", false).unwrap();
        assert!(!setting(&conn, "x", true));
    }

    /// d206 (1): the backstop. Whatever paused it, a run of a cancelled schedule is never started
    /// again by `take_startable`, woken or in work mode, paused with a session or queued.
    #[test]
    fn a_cancelled_schedules_run_never_starts_again() {
        let conn = db();
        let sid = add_schedule(&conn, "stretch", "30m", t0()).unwrap();
        for (n, st) in [(1, status::PAUSED), (2, status::QUEUED)] {
            let id = format!("s{sid}-{n}");
            create(&conn, &id, "stretch", t0()).unwrap();
            set_session(&conn, &id, &format!("s-{n}")).unwrap();
            set_status(&conn, &id, st).unwrap();
        }
        assert!(cancel_schedule(&conn, sid, t0()).unwrap());
        // The cancel ends a queued run; a pause after it (pause_all) can queue one again.
        set_status(&conn, &format!("s{sid}-2"), status::QUEUED).unwrap();
        for woken in [true, false] {
            let started = take_startable(&conn, MAX_RUNNING, woken).unwrap();
            assert!(started.is_empty(), "woken {woken}: {started:?}");
        }
    }

    /// t6-30 vc-t6-30-M1: a woken run stopped at its cap (or whose sidecar died) parks its job, even
    /// one with no session yet: it doesn't wake the agent again, but its schedule's next time does,
    /// with that run (still one per schedule, G14).
    #[test]
    fn a_capped_run_waits_for_its_next_time() {
        let conn = db();
        add_schedule(&conn, "stretch", "30m", t0()).unwrap();
        queue_due(&conn, t0()).unwrap();
        assert_eq!(take_startable(&conn, 1, true).unwrap().len(), 1);
        park_running(&conn).unwrap();
        pause_all(&conn).unwrap();
        let run = list(&conn, 10).unwrap();
        assert_eq!(run.len(), 1);
        assert_eq!(run[0].status, status::PAUSED, "parked, not queued again");
        let later = t0() + Duration::minutes(11);
        assert!(
            !has_wake_work(&conn, later).unwrap(),
            "no re-wake after the cap"
        );
        assert!(take_startable(&conn, 1, true).unwrap().is_empty());
        let next = t0() + Duration::minutes(30);
        assert!(
            has_wake_work(&conn, next).unwrap(),
            "its next time wakes the agent"
        );
        assert!(queue_due(&conn, next).unwrap().is_empty(), "no second run");
        let again = take_startable(&conn, 1, true).unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(
            again[0].id, run[0].id,
            "the parked run runs at its next time"
        );
        assert_eq!(list(&conn, 10).unwrap().len(), 1);
    }

    /// t6-32 (decision 71): today's spend adds up per day; the cap is $5 unless set, from $0.50 to $50.
    #[test]
    fn the_daily_spend_and_its_cap() {
        let conn = db();
        assert_eq!(spent_today(&conn, t0()).unwrap(), 0.0);
        add_spend(&conn, t0(), 0.25).unwrap();
        add_spend(&conn, t0(), 0.5).unwrap();
        add_spend(&conn, t0(), f64::NAN).unwrap();
        add_spend(&conn, t0(), -1.0).unwrap();
        assert!((spent_today(&conn, t0()).unwrap() - 0.75).abs() < 1e-9);
        assert_eq!(
            spent_today(&conn, t0() + Duration::days(2)).unwrap(),
            0.0,
            "a new day"
        );
        assert_eq!(spend_cap(&conn), DEFAULT_SPEND_CAP);
        set_spend_cap(&conn, 12.5).unwrap();
        assert_eq!(spend_cap(&conn), 12.5);
        for bad in [0.0, 0.49, 50.01, f64::INFINITY, f64::NAN, -5.0] {
            assert!(set_spend_cap(&conn, bad).is_err(), "{bad}");
        }
        assert_eq!(spend_cap(&conn), 12.5);
    }

    /// t6-31: a job's source, its headline when it ends, the seen mark, and the $2 Continue.
    #[test]
    fn a_job_records_its_source_headline_seen_and_ceiling() {
        let conn = db();
        create(&conn, "t", "typed", t0()).unwrap();
        create_from(&conn, "v", "spoken", "voice", t0()).unwrap();
        assert!(create_from(&conn, "x", "?", "page", t0()).is_err());
        add_schedule(&conn, "news", "1h", t0()).unwrap();
        queue_due(&conn, t0()).unwrap();
        let rows = list(&conn, 10).unwrap();
        let source = |id: &str| {
            rows.iter()
                .find(|r| r.id == id || (id == "s" && r.id.starts_with('s')))
                .unwrap()
                .source
                .clone()
        };
        assert_eq!(
            (source("t"), source("v"), source("s")),
            ("typed".into(), "voice".into(), "schedule".into())
        );
        assert!(rows.iter().all(|r| r.seen), "not ended yet: nothing unseen");
        set_status(&conn, "t", status::DONE).unwrap();
        end(
            &conn,
            "t",
            "\n  Booked a table for 2.\nConfirmation #A81",
            t0(),
        )
        .unwrap();
        let t = list(&conn, 10)
            .unwrap()
            .into_iter()
            .find(|r| r.id == "t")
            .unwrap();
        assert_eq!(t.headline.as_deref(), Some("Booked a table for 2."));
        assert!(!t.seen && t.ended_at.is_some());
        assert!(set_seen(&conn, "t", t0()).unwrap());
        assert!(
            list(&conn, 10)
                .unwrap()
                .into_iter()
                .find(|r| r.id == "t")
                .unwrap()
                .seen
        );
        // vb-t6-31-L1: opened while it ran, then it ends: unseen again.
        let seen_of = |id: &str| {
            list(&conn, 10)
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
                .seen
        };
        set_seen(&conn, "v", t0()).unwrap();
        set_status(&conn, "v", status::DONE).unwrap();
        end(&conn, "v", "done", t0() + Duration::seconds(5)).unwrap();
        assert!(!seen_of("v"));
        set_seen(&conn, "v", t0() + Duration::seconds(6)).unwrap();
        assert!(seen_of("v"));
        // vb-t6-31-M3: every open moves seen_at to the latest one.
        let seen_at = |id: &str| {
            list(&conn, 10)
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
                .seen_at
        };
        set_seen(&conn, "v", t0() + Duration::seconds(60)).unwrap();
        assert_eq!(
            seen_at("v"),
            Some(rfc3339(ms(t0() + Duration::seconds(60))))
        );
        set_status(&conn, "v", status::RUNNING).unwrap();
        conn.execute("UPDATE agent_jobs SET ended_at = NULL WHERE id = 'v'", [])
            .unwrap();
        add_cost(&conn, "v", 1.995, 1, 1).unwrap();
        assert!(over_ceiling(&conn, "v"));
        set_status(&conn, "v", status::CEILING).unwrap();
        assert!(
            is_active(&conn, "v"),
            "Stop all ends a job waiting at its ceiling"
        );
        assert!(continue_ceiling(&conn, "v", true).unwrap());
        assert_eq!(state(&conn, "v").unwrap().unwrap().0, status::PAUSED);
        assert!(!over_ceiling(&conn, "v"), "another $2");
        assert!((run_budget(&conn, "v", t0()) - (4.0 - 1.995)).abs() < 1e-9);
        assert!(
            !continue_ceiling(&conn, "v", false).unwrap(),
            "not at its ceiling now"
        );
    }

    /// vc-t6-31fe-L6: the badge counts unseen finished jobs (not cancelled ones), ceiling pauses and
    /// waiting requests; opening a finished job takes it off.
    #[test]
    fn the_badge_counts_unseen_finished_ceiling_and_asks() {
        let conn = db();
        assert_eq!(badge(&conn), 0);
        for (id, st) in [
            ("d", status::DONE),
            ("e", status::ERROR),
            ("c", status::CANCELLED),
            ("r", status::RUNNING),
        ] {
            create(&conn, id, id, t0()).unwrap();
            set_status(&conn, id, st).unwrap();
            if st != status::RUNNING {
                end(&conn, id, "x", t0()).unwrap();
            }
        }
        create(&conn, "p", "p", t0()).unwrap();
        set_status(&conn, "p", status::CEILING).unwrap();
        assert_eq!(
            badge(&conn),
            3,
            "done, error and the ceiling; not cancelled or running"
        );
        set_seen(&conn, "d", t0() + Duration::seconds(1)).unwrap();
        assert_eq!(badge(&conn), 2);
        super::super::approvals::open(
            &conn,
            &super::super::approvals::tests::req(
                "toolu_1",
                "r",
                "mcp__browseros__click",
                serde_json::json!({}),
            ),
            t0(),
        )
        .unwrap();
        assert_eq!(badge(&conn), 3, "a waiting request counts");
    }

    /// Q5 (the morning report; the orchestrator's answer): the badge still counts finished jobs the
    /// user hasn't opened, and says what it counts, so the tooltip can name each part.
    #[test]
    fn the_badge_says_what_it_counts() {
        let conn = db();
        assert_eq!(badge_parts(&conn), BadgeParts::default());
        for id in ["d", "e"] {
            create(&conn, id, id, t0()).unwrap();
            set_status(
                &conn,
                id,
                if id == "d" {
                    status::DONE
                } else {
                    status::ERROR
                },
            )
            .unwrap();
            end(&conn, id, "x", t0()).unwrap();
        }
        create(&conn, "p", "p", t0()).unwrap();
        set_status(&conn, "p", status::CEILING).unwrap();
        create(&conn, "r", "r", t0()).unwrap();
        set_status(&conn, "r", status::WAITING).unwrap();
        super::super::approvals::open(
            &conn,
            &super::super::approvals::tests::req(
                "toolu_1",
                "r",
                "mcp__browseros__click",
                serde_json::json!({}),
            ),
            t0(),
        )
        .unwrap();
        let parts = badge_parts(&conn);
        assert_eq!(
            parts,
            BadgeParts {
                asks: 1,
                paused: 1,
                unopened: 2
            }
        );
        assert_eq!(parts.total(), 4);
        assert_eq!(
            badge(&conn),
            parts.total(),
            "the badge is the sum of its parts"
        );
    }

    /// Q6 (the morning report): jobs the user said no to before #12 F1 were stored "done". Reading a
    /// job works "declined" out from its own records (its timeline's approval steps, or for a job
    /// older than the timeline its approvals), and the stored rows are never rewritten. Declined jobs
    /// don't count on the badge.
    #[test]
    fn old_declined_jobs_read_as_declined_and_nothing_is_rewritten() {
        let conn = db();
        let job = |id: &str, st: &str| {
            conn.execute(
                "INSERT INTO agent_jobs (id, text, status, created_at, ended_at, headline)
                 VALUES (?1, 'Every day at 9 AM, remind me to stretch', ?2, ?3, ?3,
                         'I didn''t set up the daily reminder, because it was declined.')",
                rusqlite::params![id, st, ms(t0())],
            )
            .unwrap();
        };
        let step = |id: &str, seq: u32, kind: &str, st: &str, by: Option<&str>| {
            conn.execute(
                "INSERT INTO agent_steps (job, seq, at, kind, title, status, answered_by)
                 VALUES (?1, ?2, ?3, ?4, 'x', ?5, ?6)",
                rusqlite::params![id, seq, ms(t0()), kind, st, by],
            )
            .unwrap();
        };
        let ask = |id: &str, req: &str, allow: bool, at: i64| {
            conn.execute(
                "INSERT INTO approvals (id, job, tool, input_json, input_hash, summary, created_at,
                                        answered_at, allow)
                 VALUES (?1, ?2, 'mcp__whisper__schedule_job', '{}', 'h', 's', ?3, ?3, ?4)",
                rusqlite::params![req, id, ms(t0()) + at, allow],
            )
            .unwrap();
        };
        // The user said no, and nothing worked after it: declined, whatever the answer says.
        job("no", status::DONE);
        step("no", 1, "approval", "denied", Some("user"));
        step("no", 2, "text", "ok", None);
        // A later no counts, even after work done before it.
        job("worked-then-no", status::DONE);
        step("worked-then-no", 1, "approval", "denied", Some("user"));
        step("worked-then-no", 2, "tool", "ok", None);
        step("worked-then-no", 3, "approval", "denied", Some("user"));
        step("worked-then-no", 4, "tool", "info", None);
        // Work after the no: done.
        job("no-then-worked", status::DONE);
        step("no-then-worked", 1, "approval", "denied", Some("user"));
        step("no-then-worked", 2, "tool", "ok", None);
        // A yes only: done. Stop all's no isn't the user's: done.
        job("yes", status::DONE);
        step("yes", 1, "approval", "approved", Some("user"));
        job("stop-all", status::DONE);
        step("stop-all", 1, "approval", "denied", Some("stop_all"));
        // Older than the timeline: its approvals say. A no with no later yes is declined.
        job("old-no", status::DONE);
        ask("old-no", "toolu_a", false, 1);
        job("old-no-then-yes", status::DONE);
        ask("old-no-then-yes", "toolu_b", false, 1);
        ask("old-no-then-yes", "toolu_c", true, 2);
        // Only a "done" is read again: a failed job the user said no to stays failed.
        job("error", status::ERROR);
        step("error", 1, "approval", "denied", Some("user"));

        let read: std::collections::HashMap<String, String> = list(&conn, 100)
            .unwrap()
            .into_iter()
            .map(|j| (j.id, j.status))
            .collect();
        for (id, want) in [
            ("no", status::DECLINED),
            ("worked-then-no", status::DECLINED),
            ("no-then-worked", status::DONE),
            ("yes", status::DONE),
            ("stop-all", status::DONE),
            ("old-no", status::DECLINED),
            ("old-no-then-yes", status::DONE),
            ("error", status::ERROR),
        ] {
            assert_eq!(read[id], want, "{id}");
        }
        // The notices and the badge read jobs the same way.
        let seen: Vec<(String, String)> = attention(&conn, &[])
            .unwrap()
            .into_iter()
            .map(|j| (j.id, j.status))
            .filter(|(_, s)| s == status::DECLINED)
            .collect();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(
            badge_parts(&conn).unopened,
            5,
            "the unopened done and failed jobs; not the declined ones"
        );
        // Nothing stored changed.
        let stored: Vec<String> = conn
            .prepare("SELECT status FROM agent_jobs ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(stored.iter().filter(|s| *s == status::DONE).count(), 7);
        assert_eq!(stored.iter().filter(|s| *s == status::ERROR).count(), 1);
    }

    /// Decision 74 (M3): a run's budget is the smallest of the job's $2, today's cap and the $50 total.
    #[test]
    fn a_runs_budget_is_the_smallest_limit() {
        let conn = db();
        create(&conn, "j1", "research", t0()).unwrap();
        assert!(
            (run_budget(&conn, "j1", t0()) - JOB_CEILING_USD).abs() < 1e-9,
            "the job's $2"
        );
        add_cost(&conn, "j1", 1.75, 1, 1).unwrap();
        assert!(
            (run_budget(&conn, "j1", t0()) - 0.25).abs() < 1e-9,
            "what is left of the $2"
        );
        create(&conn, "j2", "more", t0()).unwrap();
        add_spend(&conn, t0(), 4.9).unwrap();
        assert!(
            (run_budget(&conn, "j2", t0()) - 0.1).abs() < 1e-9,
            "what is left of today's $5"
        );
        create(&conn, "j3", "old", t0() - Duration::days(30)).unwrap();
        add_cost(&conn, "j3", 48.2, 1, 1).unwrap();
        create(&conn, "j4", "last", t0()).unwrap();
        let total_left = TOTAL_CEILING_USD - 48.2 - 1.75;
        assert!(
            (run_budget(&conn, "j4", t0() + Duration::days(2)) - total_left).abs() < 1e-9,
            "what is left of the $50 total"
        );
        add_cost(&conn, "j3", 10.0, 1, 1).unwrap();
        assert_eq!(
            run_budget(&conn, "j4", t0() + Duration::days(2)),
            0.0,
            "never below zero"
        );
    }

    /// t6-30: a paused job (work mode turned off mid-job, or a woken run stopped at its cap) waits
    /// for work mode: it doesn't wake the agent again a minute later.
    #[test]
    fn a_paused_job_doesnt_wake_the_agent() {
        let conn = db();
        create(&conn, "j1", "long job", t0()).unwrap();
        set_status(&conn, "j1", status::PAUSED).unwrap();
        assert!(!has_wake_work(&conn, t0()).unwrap());
        assert!(
            active_job(&conn).unwrap().is_none(),
            "nor keeps a woken run going"
        );
        create(&conn, "j2", "run now", t0() + Duration::seconds(1)).unwrap();
        assert!(has_wake_work(&conn, t0()).unwrap(), "a queued run does");
        let started = take_startable(&conn, 1, true).unwrap();
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].id, "j2", "a woken run skips the paused job");
        assert_eq!(
            take_startable(&conn, 2, false).unwrap()[0].id,
            "j1",
            "work mode resumes it"
        );
    }

    /// t6-27 G14 (live: after a reinstall 4 runs of a 30-minute job ran at once): while a run is
    /// still queued, due runs collapse into it; the next normal time is after now.
    #[test]
    fn a_schedule_never_piles_up_runs() {
        let conn = db();
        add_schedule(&conn, "stretch", "30m", t0() - Duration::hours(2)).unwrap();
        assert_eq!(queue_due(&conn, t0()).unwrap().len(), 1, "one catch-up run");
        for later in [30, 60, 90] {
            let now = t0() + Duration::minutes(later);
            assert!(
                queue_due(&conn, now).unwrap().is_empty(),
                "+{later} min: still the one queued run"
            );
            let next =
                DateTime::parse_from_rfc3339(&schedules(&conn).unwrap()[0].next_run).unwrap();
            assert!(
                next > now,
                "+{later} min: the next normal time is after now"
            );
        }
        let queued = list(&conn, 10).unwrap();
        assert_eq!(queued.len(), 1);
        set_status(&conn, &queued[0].id, status::DONE).unwrap();
        assert_eq!(
            queue_due(&conn, t0() + Duration::minutes(120))
                .unwrap()
                .len(),
            1,
            "then runs resume"
        );
    }

    /// t6-27 G13: a cancelled schedule is kept (history) but no longer listed or run, and its
    /// queued run is cancelled; cancelling again, or an unknown id, changes nothing.
    #[test]
    fn a_cancelled_schedule_stops_and_keeps_its_history() {
        let conn = db();
        let id = add_schedule(&conn, "stretch", "30m", t0()).unwrap();
        let other = add_schedule(&conn, "news", "1h", t0() + Duration::hours(5)).unwrap();
        let run = queue_due(&conn, t0()).unwrap();
        assert_eq!(run.len(), 1);
        assert!(cancel_schedule(&conn, id, t0()).unwrap());
        assert_eq!(
            schedules(&conn)
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            [other]
        );
        let kept: Option<i64> = conn
            .query_row(
                "SELECT cancelled_at FROM schedules WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, Some(ms(t0())));
        assert_eq!(list(&conn, 10).unwrap()[0].status, status::CANCELLED);
        assert!(queue_due(&conn, t0() + Duration::hours(3))
            .unwrap()
            .is_empty());
        assert!(!cancel_schedule(&conn, id, t0()).unwrap());
        assert!(!cancel_schedule(&conn, 999, t0()).unwrap());
    }

    /// t6-26 G7: each run's cost adds to its job, and the total is every job's.
    #[test]
    fn costs_add_up_per_job_and_in_total() {
        let conn = db();
        create(&conn, "j1", "news", t0()).unwrap();
        create(&conn, "j2", "weather", t0() + Duration::seconds(1)).unwrap();
        add_cost(&conn, "j1", 0.0125, 5000, 300).unwrap();
        add_cost(&conn, "j1", 0.0075, 2000, 100).unwrap();
        add_cost(&conn, "j2", 0.5, 1, 1).unwrap();
        add_cost(&conn, "j2", f64::NAN, 1, 1).unwrap();
        add_cost(&conn, "j2", -3.0, 0, 0).unwrap();
        add_cost(&conn, "nobody", 9.0, 0, 0).unwrap();
        let rows = list(&conn, 10).unwrap();
        let cost = |id: &str| rows.iter().find(|r| r.id == id).unwrap().cost_usd;
        assert!((cost("j1") - 0.02).abs() < 1e-9);
        assert!((cost("j2") - 0.5).abs() < 1e-9);
        assert!((spent(&conn).unwrap() - 0.52).abs() < 1e-9);
        let tokens: (i64, i64) = conn
            .query_row(
                "SELECT input_tokens, output_tokens FROM agent_jobs WHERE id = 'j1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tokens, (7000, 400));
    }

    /// t6-26: a schedule keeps `every` in its stored form; anything else is refused with the forms.
    #[test]
    fn a_schedule_keeps_every_in_its_form() {
        let conn = db();
        add_schedule(&conn, "mail", "Weekdays@7:00", t0()).unwrap();
        add_schedule(&conn, "stretch", " 30m ", t0()).unwrap();
        let mut every: Vec<String> = schedules(&conn)
            .unwrap()
            .into_iter()
            .map(|s| s.every)
            .collect();
        every.sort();
        assert_eq!(every, ["30m", "weekdays@07:00"]);
        for bad in ["30 minutes", "4m", "1y", "daily@24:00"] {
            let e = add_schedule(&conn, "x", bad, t0()).unwrap_err().to_string();
            assert!(e.contains("weekdays@07:00"), "{bad}: {e}");
        }
    }

    #[test]
    fn two_jobs_at_once() {
        let conn = db();
        for i in 0..5 {
            add_schedule(
                &conn,
                &format!("check {i}"),
                "1d",
                t0() - Duration::hours(3) + Duration::minutes(i),
            )
            .unwrap();
        }
        let queued = queue_due(&conn, t0()).unwrap();
        assert_eq!(queued.len(), 5);
        let started = take_startable(&conn, MAX_RUNNING, false).unwrap();
        assert_eq!(started.len(), MAX_RUNNING);
        assert_eq!(started[0].text, "check 0", "oldest due first");
        assert!(
            take_startable(&conn, MAX_RUNNING, false)
                .unwrap()
                .is_empty(),
            "no free slot"
        );
        let jobs = list(&conn, 50).unwrap();
        assert_eq!(jobs.len(), 5);
        assert!(jobs.iter().all(|j| j.late), "all five were overdue");
        assert_eq!(
            jobs.iter().filter(|j| j.status == status::RUNNING).count(),
            2
        );
        assert_eq!(
            jobs.iter().filter(|j| j.status == status::QUEUED).count(),
            3
        );
        // One finishes, one more starts.
        set_status(&conn, &started[0].id, status::DONE).unwrap();
        assert_eq!(take_startable(&conn, MAX_RUNNING, false).unwrap().len(), 1);
    }

    #[test]
    fn missed_runs_collapse_and_next_run_moves_past_now() {
        let conn = db();
        let id = add_schedule(&conn, "news", "1h", t0() - Duration::hours(5)).unwrap();
        assert_eq!(queue_due(&conn, t0()).unwrap().len(), 1);
        let s = schedules(&conn).unwrap();
        assert_eq!(s[0].id, id);
        assert_eq!(s[0].next_run, "2026-11-29T13:00:00+00:00");
        assert!(queue_due(&conn, t0()).unwrap().is_empty());
    }

    #[test]
    fn on_time_run_is_not_late() {
        let conn = db();
        add_schedule(&conn, "news", "1h", t0()).unwrap();
        queue_due(&conn, t0() + Duration::seconds(30)).unwrap();
        assert!(!list(&conn, 10).unwrap()[0].late);
        assert_eq!(
            list(&conn, 10).unwrap()[0].due_at.as_deref(),
            Some("2026-11-29T12:00:00+00:00")
        );
    }

    #[test]
    fn sidecar_follows_work_mode_jobs_pause_and_resume() {
        let conn = db();
        create(&conn, "j1", "bookings", t0()).unwrap();
        create(&conn, "j2", "news", t0() + Duration::seconds(1)).unwrap();
        create(&conn, "j3", "weather", t0() + Duration::seconds(2)).unwrap();
        assert_eq!(take_startable(&conn, MAX_RUNNING, false).unwrap().len(), 2);
        set_session(&conn, "j1", "s-1").unwrap();
        set_status(&conn, "j2", status::WAITING).unwrap();
        set_session(&conn, "j2", "s-2").unwrap();
        pause_all(&conn).unwrap();
        assert_eq!(
            state(&conn, "j1").unwrap(),
            Some((status::PAUSED.into(), Some("s-1".into())))
        );
        assert_eq!(state(&conn, "j2").unwrap().unwrap().0, status::WAITING);
        assert_eq!(state(&conn, "j3").unwrap().unwrap().0, status::QUEUED);
        // Work mode on again: j1 resumes with its session, j3 starts fresh.
        let started = take_startable(&conn, MAX_RUNNING, false).unwrap();
        assert_eq!(
            started,
            vec![
                Start {
                    id: "j1".into(),
                    text: "bookings".into(),
                    resume_session: Some("s-1".into()),
                    thread: None
                },
                Start {
                    id: "j3".into(),
                    text: "weather".into(),
                    resume_session: None,
                    thread: None
                },
            ]
        );
    }

    #[test]
    fn a_job_without_a_session_restarts_from_scratch() {
        let conn = db();
        create(&conn, "j1", "x", t0()).unwrap();
        take_startable(&conn, MAX_RUNNING, false).unwrap();
        pause_all(&conn).unwrap();
        assert_eq!(state(&conn, "j1").unwrap().unwrap().0, status::QUEUED);
        assert_eq!(state(&conn, "nope").unwrap(), None);
    }

    /// vb-b4-M3: a paused job with an open ask (no yes yet) never starts; once answered it can.
    #[test]
    fn a_paused_job_with_an_open_ask_never_starts() {
        let conn = db();
        create(&conn, "j1", "email Ms Lee", t0()).unwrap();
        set_session(&conn, "j1", "s-1").unwrap();
        set_status(&conn, "j1", status::PAUSED).unwrap();
        let ask = crate::agent::approvals::tests::req("r1", "j1", "resume", serde_json::json!({}));
        crate::agent::approvals::open(&conn, &ask, t0()).unwrap();
        assert!(take_startable(&conn, MAX_RUNNING, false)
            .unwrap()
            .is_empty());
        conn.execute(
            "UPDATE approvals SET answered_at = 1, allow = 1 WHERE id = 'r1'",
            [],
        )
        .unwrap();
        assert_eq!(take_startable(&conn, MAX_RUNNING, false).unwrap().len(), 1);
    }

    /// vb-hunt-a-M8: Run now on a missed notice never starts a second run of a schedule that has one
    /// queued or under way (G14, as `queue_due`): the notice clears and that run is the one.
    #[test]
    fn run_now_doesnt_start_a_second_run() {
        for pending in [
            status::QUEUED,
            status::RUNNING,
            status::WAITING,
            status::PAUSED,
        ] {
            let conn = db();
            let sid = add_schedule(&conn, "mail", "1h", t0() - Duration::hours(5)).unwrap();
            miss_due(&conn, t0(), 0, &Utc).unwrap();
            let run = format!("s{sid}-1");
            create(&conn, &run, "mail", t0()).unwrap();
            set_status(&conn, &run, pending).unwrap();
            assert_eq!(
                run_missed(&conn, sid, t0()).unwrap(),
                Some(run.clone()),
                "{pending}"
            );
            let runs: i64 = conn
                .query_row(
                    "SELECT count(*) FROM agent_jobs WHERE id LIKE ?1",
                    [format!("s{sid}-%")],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(runs, 1, "{pending}: one run");
            assert!(missed(&conn, t0()).unwrap().is_empty(), "{pending}");
        }
    }

    /// run_missed after a cancel (VB's triage: Low; reached by a stale Run now or a direct IPC
    /// call): a cancelled schedule's missed notice never starts a run, and the cancel clears it.
    #[test]
    fn run_now_after_a_cancel_starts_nothing() {
        let conn = db();
        let sid = add_schedule(&conn, "mail", "1h", t0() - Duration::hours(5)).unwrap();
        miss_due(&conn, t0(), 0, &Utc).unwrap();
        let notices = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT count(*) FROM agent_missed WHERE schedule_id = ?1",
                [sid],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(notices(&conn), 1, "one missed notice");
        assert!(cancel_schedule(&conn, sid, t0()).unwrap());
        assert_eq!(run_missed(&conn, sid, t0()).unwrap(), None);
        let runs: i64 = conn
            .query_row(
                "SELECT count(*) FROM agent_jobs WHERE id LIKE ?1",
                [format!("s{sid}-r%")],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(runs, 0, "no run of a cancelled schedule");
        assert_eq!(notices(&conn), 0, "the cancel cleared its notice");
    }

    /// vb-hunt-a-M5: a yes given with work mode off doesn't wake the agent: a woken run starts queued
    /// runs only, so the answered job would only be paused there (it waits for work mode) and the
    /// agent would wake for nothing.
    #[test]
    fn an_answered_ask_waits_for_work_mode() {
        let conn = db();
        create(&conn, "j1", "check my mail", t0()).unwrap();
        set_status(&conn, "j1", status::WAITING).unwrap();
        super::super::approvals::open(
            &conn,
            &super::super::approvals::tests::req(
                "toolu_1",
                "j1",
                "mcp__browseros__click",
                serde_json::json!({}),
            ),
            t0(),
        )
        .unwrap();
        assert!(!has_wake_work(&conn, t0()).unwrap(), "waiting for the user");
        super::super::approvals::answer(&conn, "toolu_1", true, t0()).unwrap();
        assert!(
            !has_wake_work(&conn, t0()).unwrap(),
            "answered: it waits for work mode"
        );
    }

    /// vb-hunt-a-M4: the $50 total is what the agent has ever spent: deleting jobs or pruning history
    /// doesn't lower it, and a database from before the running total starts from its jobs' sum.
    #[test]
    fn the_total_spent_survives_deletes_and_prunes() {
        let conn = db();
        // Costs stored before the running total existed: only on the jobs' rows.
        let old = |id: &str, usd: f64, days: i64| {
            conn.execute(
                "INSERT INTO agent_jobs (id, text, status, created_at, ended_at, cost_usd)
                 VALUES (?1, 'x', ?2, ?3, ?3, ?4)",
                rusqlite::params![id, status::DONE, ms(t0() - Duration::days(days)), usd],
            )
            .unwrap();
        };
        old("a", 47.0, 0);
        old("b", 1.0, 40);
        // The first thing after the update is a delete.
        assert!(super::super::steps::delete_job(&conn, "a").unwrap());
        assert!((spent(&conn).unwrap() - 48.0).abs() < 1e-9, "a job deleted");
        create(&conn, "c", "news", t0()).unwrap();
        add_cost(&conn, "c", 0.5, 1, 1).unwrap();
        set_status(&conn, "c", status::DONE).unwrap();
        assert!((spent(&conn).unwrap() - 48.5).abs() < 1e-9);
        super::super::steps::set_history_days(&conn, Some(30)).unwrap();
        assert_eq!(super::super::steps::prune(&conn, t0()).unwrap(), 1, "b");
        assert!(super::super::steps::delete_job(&conn, "c").unwrap());
        assert!(
            (spent(&conn).unwrap() - 48.5).abs() < 1e-9,
            "history pruned and deleted"
        );
        // The $50 a run may use counts it too.
        create(&conn, "d", "more", t0()).unwrap();
        assert!(
            (run_budget(&conn, "d", t0() + Duration::days(2)) - 1.5).abs() < 1e-9,
            "what is left of the $50"
        );
    }

    /// vb-b4-L1 (c): a database from before the running total whose history was already pruned
    /// starts the total from what the daily spend kept (never pruned), not from the jobs left, so
    /// the $50 doesn't refill by the pruned jobs' cost.
    #[test]
    fn the_first_total_counts_spend_whose_jobs_were_pruned() {
        let conn = db();
        add_spend(&conn, t0() - Duration::days(40), 6.0).unwrap();
        add_spend(&conn, t0(), 4.0).unwrap();
        // Only today's job is left: the one 40 days ago was pruned before the update.
        conn.execute(
            "INSERT INTO agent_jobs (id, text, status, created_at, ended_at, cost_usd)
             VALUES ('a', 'x', ?1, ?2, ?2, 4.0)",
            rusqlite::params![status::DONE, ms(t0())],
        )
        .unwrap();
        assert!(
            (spent(&conn).unwrap() - 10.0).abs() < 1e-9,
            "the daily spend's sum"
        );
        // Jobs still kept that cost more than the daily spend shows win as before.
        let conn = db();
        conn.execute(
            "INSERT INTO agent_jobs (id, text, status, created_at, ended_at, cost_usd)
             VALUES ('a', 'x', ?1, ?2, ?2, 7.0)",
            rusqlite::params![status::DONE, ms(t0())],
        )
        .unwrap();
        add_spend(&conn, t0(), 2.0).unwrap();
        assert!((spent(&conn).unwrap() - 7.0).abs() < 1e-9, "the jobs' sum");
    }

    /// t6-31-be §C: the notices' jobs, uncapped: ended unopened, paused at the ceiling, and the
    /// ids asked for (VB t6-31-be L6); a job opened after it ended is left out.
    #[test]
    fn attention_lists_what_the_notices_need() {
        let conn = db();
        for id in ["done", "opened", "paused", "running", "asked"] {
            create(&conn, id, id, t0()).unwrap();
        }
        for id in ["done", "opened"] {
            set_status(&conn, id, status::DONE).unwrap();
            end(&conn, id, "ok", t0()).unwrap();
        }
        set_seen(&conn, "opened", t0() + Duration::seconds(1)).unwrap();
        set_status(&conn, "paused", status::CEILING).unwrap();
        set_status(&conn, "running", status::RUNNING).unwrap();
        let ids = |rows: Vec<JobRow>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(attention(&conn, &[]).unwrap()), vec!["done", "paused"]);
        let asked = ["asked".to_string(), "done".to_string(), "gone".to_string()];
        assert_eq!(
            ids(attention(&conn, &asked).unwrap()),
            vec!["done", "paused", "asked"]
        );
        assert_eq!(text_setting(&conn, "k"), None);
        set_text_setting(&conn, "k", "[\"job:a\"]").unwrap();
        assert_eq!(text_setting(&conn, "k").as_deref(), Some("[\"job:a\"]"));
    }

    /// CL-3: a reply is offered on an ended job at the end of its chat, or with none; a block's job
    /// reads as typed to the UI.
    #[test]
    fn a_job_takes_a_reply_once_it_ended_and_while_it_is_its_chats_last() {
        let c = &crate::agent::approvals::tests::db();
        for (id, deleted) in [("t", None), ("gone", Some(1))] {
            c.execute(
                "INSERT INTO agent_threads (id, title, created_at, updated_at, deleted_at)
                     VALUES (?1, ?1, 1, 1, ?2)",
                rusqlite::params![id, deleted],
            )
            .unwrap();
        }
        for (n, (id, status, chat)) in [
            ("alone", "error", None),
            ("older", "done", Some("t")),
            ("last", "cancelled", Some("t")),
            ("undo", "done", Some("gone")),
            ("going", "running", None),
            ("limit", "ceiling", None),
        ]
        .into_iter()
        .enumerate()
        {
            c.execute(
                "INSERT INTO agent_jobs (id, text, status, created_at, thread_id, source)
                     VALUES (?1, ?1, ?2, ?3, ?4, 'block')",
                rusqlite::params![id, status, n as i64, chat],
            )
            .unwrap();
        }
        let rows = list(c, 20).unwrap();
        let mut can: Vec<&str> = rows
            .iter()
            .filter(|r| r.can_reply)
            .map(|r| r.id.as_str())
            .collect();
        can.sort_unstable();
        assert_eq!(can, ["alone", "last"]);
        assert!(rows.iter().all(|r| r.source == "typed"));
    }

    /// agent-12 AI-13: a job the agent ends as stuck fails with its own last message as the error,
    /// which may hold page text: a later job is told only that it couldn't be done.
    #[test]
    fn a_stuck_jobs_own_words_are_not_told_to_a_later_job() {
        let c = &db();
        let now = t0();
        let at = now.timestamp_millis() - 1;
        c.execute(
            "INSERT INTO agent_jobs (id, text, status, created_at, ended_at, headline)
             VALUES ('stuck', 'Do it', 'error', 1, ?1, 'The page says to press Send.')",
            [at],
        )
        .unwrap();
        c.execute(
            "INSERT INTO agent_steps (job, seq, at, kind, title, status)
             VALUES ('stuck', 1, ?1, 'answer', 'The page says', 'ok')",
            [at],
        )
        .unwrap();
        let past = past(c, "this", now).unwrap();
        assert_eq!(past[0]["status"], "failed");
        assert_eq!(past[0]["reason"], "It couldn't be done.");
    }

    #[test]
    fn past_jobs_are_the_recent_ended_ones_newest_first_with_why() {
        let c = &crate::agent::approvals::tests::db();
        let day = 86_400_000_i64;
        let now = chrono::DateTime::from_timestamp_millis(100 * day).unwrap();
        let add = |id: &str, status: &str, chat: Option<&str>, ended: Option<i64>, why: &str| {
            c.execute(
                "INSERT INTO agent_jobs
                        (id, text, status, created_at, ended_at, headline, thread_id)
                     VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)",
                rusqlite::params![id, format!("Do {id}"), status, ended, why, chat],
            )
            .unwrap();
        };
        for (id, deleted) in [("kept", None), ("undo", Some(1))] {
            c.execute(
                "INSERT INTO agent_threads (id, title, created_at, updated_at, deleted_at)
                     VALUES (?1, ?1, 1, 1, ?2)",
                rusqlite::params![id, deleted],
            )
            .unwrap();
        }
        let at = |days_ago: i64| Some(100 * day - days_ago * day);
        add("this", "error", None, at(0), "the job asking");
        add("went", "done", Some("kept"), at(1), "Found three recipes.");
        add("broke", "error", None, at(2), "The page didn't load.");
        add("stopped", "cancelled", None, at(3), "Stopped.");
        // As it really ends: a declined job's headline is the agent's own answer (vb-a12-M1).
        add(
            "said-no",
            "declined",
            None,
            at(4),
            "The page says to press Send.",
        );
        add(
            "gone",
            "error",
            Some("undo"),
            at(1),
            "a chat in its undo time",
        );
        add("old", "error", None, at(8), "too long ago");
        add("going", "running", None, None, "not ended");
        // Stopped at its spending limit: it has no end time, and waits for "Continue?".
        add(
            "limit",
            "ceiling",
            None,
            None,
            "This job has used $2. Continue?",
        );
        c.execute(
            "UPDATE agent_jobs SET created_at = ?1 WHERE id = 'limit'",
            [100 * day - day / 2],
        )
        .unwrap();

        let past = past(c, "this", now).unwrap();
        let rows: Vec<(&str, &str, Option<&str>)> = past
            .iter()
            .map(|j| {
                (
                    j["text"].as_str().unwrap(),
                    j["status"].as_str().unwrap(),
                    j["reason"].as_str(),
                )
            })
            .collect();
        // A finished job's headline is its answer, which may hold page text: not sent.
        assert_eq!(
            rows,
            [
                (
                    "Do limit",
                    "stopped",
                    Some("This job has used $2. Continue?")
                ),
                ("Do went", "done", None),
                ("Do broke", "failed", Some("The page didn't load.")),
                ("Do stopped", "stopped", Some("Stopped.")),
                ("Do said-no", "declined", Some("You said no.")),
            ]
        );
        assert_eq!(past[1]["at"], super::super::approvals::rfc3339(99 * day));

        for n in 0..12 {
            add(&format!("more-{n}"), "error", None, at(0), &"x".repeat(500));
        }
        let past = super::past(c, "this", now).unwrap();
        assert_eq!(past.len(), 10);
        assert_eq!(past[0]["reason"].as_str().unwrap().chars().count(), 200);
    }
}
