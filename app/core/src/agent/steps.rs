//! t6-31 (decision 70): the job timeline. Every step the agent took, kept in whisper.db beside
//! `agent_jobs` and nowhere else. Each text field has its own cap, and the job and the whole table
//! have size limits; nothing is dropped silently: a cut is marked "(cut at N KB)", and a dropped full
//! result or reasoning text says so. Titles and summaries always stay.
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::approvals::{ms, rfc3339};
use crate::ipc::agent::{JobStep, StepDecision};

pub const MAX_TITLE: usize = 300;
pub const MAX_INPUT: usize = 4 * 1024;
pub const MAX_SUMMARY: usize = 300;
pub const MAX_FULL: usize = 32 * 1024;
pub const MAX_THINKING: usize = 16 * 1024;
pub const MAX_JOB_BYTES: i64 = 2 * 1024 * 1024;
pub const MAX_ALL_BYTES: i64 = 200 * 1024 * 1024;
pub const DROPPED_JOB: &str = "(dropped: this job's steps passed 2 MB)";
pub const DROPPED_ALL: &str = "(dropped: all agent history passed 200 MB)";

const KINDS: [&str; 8] = [
    "reasoning",
    "text",
    "tool",
    "approval",
    "error",
    "route",
    "answer",
    "screenshot",
];
const STATUSES: [&str; 6] = ["ok", "error", "waiting", "approved", "denied", "info"];

/// A step as the sidecar (or the core itself) reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct StepIn {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_full: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// The #11 live findings (F5): how long the call waited for the user's yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u32>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<StepDecision>,
    /// An approval step's request (the tool_use_id), so its answer updates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `text` within `max` bytes, cut on a character boundary and marked when cut.
pub fn capped(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mark = format!(" (cut at {} KB)", max / 1024);
    let mut end = max.saturating_sub(mark.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{mark}", &text[..end])
}

/// `text` within `max` characters, with an ellipsis when cut (summaries and titles: one line).
pub fn line(text: &str, max: usize) -> String {
    let one: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one = one.trim();
    if one.chars().count() <= max {
        return one.to_string();
    }
    let mut out: String = one.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Appends a step to a job's timeline, with every cap applied; returns its number.
pub fn add(conn: &Connection, job: &str, step: &StepIn, now: DateTime<Utc>) -> anyhow::Result<u32> {
    add_with(conn, job, step, now, MAX_JOB_BYTES, MAX_ALL_BYTES)
}

pub(crate) fn add_with(
    conn: &Connection,
    job: &str,
    step: &StepIn,
    now: DateTime<Utc>,
    job_cap: i64,
    all_cap: i64,
) -> anyhow::Result<u32> {
    let seq: u32 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM agent_steps WHERE job = ?1",
        [job],
        |r| r.get(0),
    )?;
    let kind = if KINDS.contains(&step.kind.as_str()) {
        step.kind.as_str()
    } else {
        "text"
    };
    let status = step
        .status
        .as_deref()
        .filter(|s| STATUSES.contains(s))
        .unwrap_or("ok");
    let finite = |v: f64| if v.is_finite() && v > 0.0 { v } else { 0.0 };
    let title = line(&step.title, MAX_TITLE);
    let input = step.input.as_deref().map(|t| capped(t, MAX_INPUT));
    let summary = step.result_summary.as_deref().map(|t| line(t, MAX_SUMMARY));
    let full = step.result_full.as_deref().map(|t| capped(t, MAX_FULL));
    let thinking = step.thinking.as_deref().map(|t| capped(t, MAX_THINKING));
    let bytes = step_bytes(&[
        Some(title.as_str()),
        input.as_deref(),
        summary.as_deref(),
        full.as_deref(),
        thinking.as_deref(),
    ]);
    conn.execute(
        "INSERT INTO agent_steps (job, seq, at, kind, model, title, input_json, result_summary,
             result_full, thinking, status, duration_ms, input_tokens, output_tokens, cost_usd,
             decided_auto, decided_rule, request_id, bytes, wait_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        rusqlite::params![
            job,
            seq,
            ms(now),
            kind,
            step.model.as_deref().map(|m| line(m, 80)),
            title,
            input,
            summary,
            full,
            thinking,
            status,
            step.duration_ms,
            step.input_tokens as i64,
            step.output_tokens as i64,
            finite(step.cost_usd),
            step.decided.as_ref().map(|d| d.auto),
            step.decided.as_ref().map(|d| line(&d.rule, 60)),
            step.request_id,
            bytes,
            step.wait_ms,
        ],
    )?;
    add_job_bytes(conn, job, bytes)?;
    trim_job(conn, job, job_cap)?;
    trim_all(conn, all_cap)?;
    Ok(seq)
}

// vb-t6-31-M1: each step's stored size is kept on the step (bytes) and summed per job in
// agent_step_bytes, so a step's insert never scans the table; trims read only the rows they change.
fn step_bytes(parts: &[Option<&str>]) -> i64 {
    parts.iter().flatten().map(|t| t.len() as i64).sum()
}

fn add_job_bytes(conn: &Connection, job: &str, delta: i64) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO agent_step_bytes (job, bytes) VALUES (?1, ?2)
         ON CONFLICT (job) DO UPDATE SET bytes = bytes + excluded.bytes",
        rusqlite::params![job, delta],
    )?;
    Ok(())
}

fn job_bytes(conn: &Connection, job: &str) -> anyhow::Result<i64> {
    Ok(conn
        .query_row(
            "SELECT bytes FROM agent_step_bytes WHERE job = ?1",
            [job],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// Replaces one step's `column` with `marker`, keeping the byte counts right.
fn drop_text(
    conn: &Connection,
    job: &str,
    seq: u32,
    column: &str,
    marker: &str,
) -> anyhow::Result<()> {
    let old: Option<String> = conn.query_row(
        &format!("SELECT {column} FROM agent_steps WHERE job = ?1 AND seq = ?2"),
        rusqlite::params![job, seq],
        |r| r.get(0),
    )?;
    let Some(old) = old else { return Ok(()) };
    let delta = marker.len() as i64 - old.len() as i64;
    conn.execute(
        &format!(
            "UPDATE agent_steps SET {column} = ?3, bytes = bytes + ?4 WHERE job = ?1 AND seq = ?2"
        ),
        rusqlite::params![job, seq, marker, delta],
    )?;
    add_job_bytes(conn, job, delta)
}

/// Past the per-job limit, the oldest full results go first, then the oldest reasoning text.
fn trim_job(conn: &Connection, job: &str, cap: i64) -> anyhow::Result<()> {
    for column in ["result_full", "thinking"] {
        while job_bytes(conn, job)? > cap {
            let oldest: Option<u32> = conn
                .query_row(
                    &format!(
                        "SELECT seq FROM agent_steps WHERE job = ?1 AND {column} IS NOT NULL
                         AND {column} NOT IN (?2, ?3) ORDER BY seq LIMIT 1"
                    ),
                    rusqlite::params![job, DROPPED_JOB, DROPPED_ALL],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(seq) = oldest else { break };
            drop_text(conn, job, seq, column, DROPPED_JOB)?;
        }
    }
    Ok(())
}

/// Past the limit for all jobs, the oldest jobs lose their full results and reasoning text first;
/// their step list, summaries, cost and headline stay. The total is one row per job.
fn trim_all(conn: &Connection, cap: i64) -> anyhow::Result<()> {
    loop {
        let total: i64 = conn.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM agent_step_bytes",
            [],
            |r| r.get(0),
        )?;
        if total <= cap {
            return Ok(());
        }
        let oldest: Option<String> = conn
            .query_row(
                "SELECT s.job FROM agent_steps s LEFT JOIN agent_jobs j ON j.id = s.job
                 WHERE (s.result_full IS NOT NULL AND s.result_full NOT IN (?1, ?2))
                    OR (s.thinking IS NOT NULL AND s.thinking NOT IN (?1, ?2))
                 ORDER BY COALESCE(j.created_at, s.at), s.job LIMIT 1",
                rusqlite::params![DROPPED_JOB, DROPPED_ALL],
                |r| r.get(0),
            )
            .optional()?;
        let Some(job) = oldest else { return Ok(()) };
        let seqs: Vec<(u32, bool, bool)> = conn
            .prepare(
                "SELECT seq, result_full IS NOT NULL AND result_full NOT IN (?2, ?3),
                        thinking IS NOT NULL AND thinking NOT IN (?2, ?3)
                 FROM agent_steps WHERE job = ?1",
            )?
            .query_map(rusqlite::params![job, DROPPED_JOB, DROPPED_ALL], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (seq, full, thinking) in seqs {
            if full {
                drop_text(conn, &job, seq, "result_full", DROPPED_ALL)?;
            }
            if thinking {
                drop_text(conn, &job, seq, "thinking", DROPPED_ALL)?;
            }
        }
    }
}

/// An approval step's answer: approved or denied, by the user or by Stop all.
pub fn answer(
    conn: &Connection,
    request_id: &str,
    allow: bool,
    by: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<(String, u32)>> {
    let step: Option<(String, u32)> = conn
        .query_row(
            "SELECT job, seq FROM agent_steps WHERE request_id = ?1 AND kind = 'approval'
             ORDER BY seq DESC LIMIT 1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((job, seq)) = &step {
        conn.execute(
            "UPDATE agent_steps SET status = ?3, answered_by = ?4, answered_at = ?5
             WHERE job = ?1 AND seq = ?2",
            rusqlite::params![
                job,
                seq,
                if allow { "approved" } else { "denied" },
                by,
                ms(now)
            ],
        )?;
    }
    Ok(step)
}

/// d264 chat: a job's final answer, whole (the sidecar's `answer` step). None when it has none, or when it
/// was dropped for size.
pub fn final_answer(conn: &Connection, job: &str) -> anyhow::Result<Option<String>> {
    let answer: Option<Option<String>> = conn
        .query_row(
            "SELECT result_full FROM agent_steps WHERE job = ?1 AND kind = 'answer'
             ORDER BY seq DESC LIMIT 1",
            [job],
            |r| r.get(0),
        )
        .optional()?;
    Ok(answer
        .flatten()
        .filter(|a| !a.trim().is_empty() && !a.starts_with("(dropped")))
}

/// The #11 live findings (F1), with the CoS's ruling on VB's LS-L2: the user (not Stop all) said no
/// to one of the job's requests, and no tool step succeeded after their last no. Work done after a
/// no makes the job "done", whatever its text.
pub fn declined_after_no(conn: &Connection, job: &str) -> bool {
    let last: Option<u32> = conn
        .query_row(
            "SELECT max(seq) FROM agent_steps WHERE job = ?1 AND kind = 'approval'
                 AND status = 'denied' AND answered_by = 'user'",
            [job],
            |r| r.get(0),
        )
        .unwrap_or(None);
    let Some(last) = last else {
        return false;
    };
    let worked: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM agent_steps WHERE job = ?1 AND seq > ?2
                 AND kind IN ('tool', 'screenshot') AND status = 'ok')",
            rusqlite::params![job, last],
            |r| r.get(0),
        )
        .unwrap_or(true);
    !worked
}

/// Stop all: every approval step still waiting is denied by it.
pub fn deny_waiting(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "UPDATE agent_steps SET status = 'denied', answered_by = 'stop_all', answered_at = ?1
         WHERE kind = 'approval' AND status = 'waiting'",
        [ms(now)],
    )?)
}

/// vb-hunt-a-H2: one job's approval steps still waiting end because the user cancelled its
/// repeating job. d186 (a-H2 (b)): their cause is "schedule", so they never read "You denied" (the
/// user denied nothing) and don't count as the user's no (`declined_after_no`).
pub fn deny_waiting_of(conn: &Connection, job: &str, now: DateTime<Utc>) -> anyhow::Result<usize> {
    deny_waiting_by(conn, job, "schedule", now)
}

/// One job's approval steps still waiting end, with their cause (`by`): "schedule", or d195's
/// "stop" (the user stopped the job itself, so not "You denied").
pub fn deny_waiting_by(
    conn: &Connection,
    job: &str,
    by: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "UPDATE agent_steps SET status = 'denied', answered_by = ?3, answered_at = ?2
         WHERE job = ?1 AND kind = 'approval' AND status = 'waiting'",
        rusqlite::params![job, ms(now), by],
    )?)
}

/// A job's timeline, in order, nothing filtered out.
pub fn list(conn: &Connection, job: &str) -> anyhow::Result<Vec<JobStep>> {
    let mut stmt = conn.prepare(
        "SELECT seq, at, kind, model, title, input_json, result_summary, result_full, thinking,
                status, duration_ms, input_tokens, output_tokens, cost_usd, decided_auto,
                decided_rule, answered_by, answered_at, request_id, wait_ms
         FROM agent_steps WHERE job = ?1 ORDER BY seq",
    )?;
    let rows = stmt.query_map([job], |r| {
        let auto: Option<bool> = r.get(14)?;
        let rule: Option<String> = r.get(15)?;
        let answered: Option<i64> = r.get(17)?;
        Ok(JobStep {
            seq: r.get(0)?,
            at: rfc3339(r.get(1)?),
            kind: r.get(2)?,
            model: r.get(3)?,
            title: r.get(4)?,
            input: r.get(5)?,
            result_summary: r.get(6)?,
            result_full: r.get(7)?,
            thinking: r.get(8)?,
            status: r.get(9)?,
            duration_ms: r.get(10)?,
            wait_ms: r.get(19)?,
            input_tokens: r.get::<_, i64>(11)? as u32,
            output_tokens: r.get::<_, i64>(12)? as u32,
            cost_usd: r.get(13)?,
            decided: auto.map(|auto| StepDecision {
                auto,
                rule: rule.unwrap_or_default(),
            }),
            answered_by: r.get(16)?,
            answered_at: answered.map(rfc3339),
            request_id: r.get(18)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The models a job used, in the order it first used them.
pub fn models(conn: &Connection, job: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT model FROM agent_steps WHERE job = ?1 AND model IS NOT NULL ORDER BY seq",
    )?;
    let mut out: Vec<String> = Vec::new();
    for m in stmt.query_map([job], |r| r.get::<_, String>(0))? {
        let m = m?;
        if !out.contains(&m) {
            out.push(m);
        }
    }
    Ok(out)
}

/// The user's delete of an ended job: it, its steps, log lines, requests and lessons. False when it
/// hasn't ended (or doesn't exist).
pub fn delete_job(conn: &Connection, job: &str) -> anyhow::Result<bool> {
    remove_job(conn, job, true)
}

/// `lessons`: whether what it learned goes too (agent-12: the history's age limit keeps it).
fn remove_job(conn: &Connection, job: &str, lessons: bool) -> anyhow::Result<bool> {
    if !super::jobs::exists(conn, job)? || super::jobs::is_active(conn, job) {
        return Ok(false);
    }
    // vb-hunt-a-M4: the running total is started (from the sum, this job included) before any delete.
    super::jobs::ensure_total(conn)?;
    // vb-t6-31-L4: all of it or none of it.
    // d213: IMMEDIATE, as every whisper.db write begins (the store's transaction guard).
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM agent_steps WHERE job = ?1", [job])?;
    tx.execute("DELETE FROM agent_step_bytes WHERE job = ?1", [job])?;
    tx.execute("DELETE FROM agent_log WHERE job = ?1", [job])?;
    tx.execute("DELETE FROM approvals WHERE job = ?1", [job])?;
    tx.execute("DELETE FROM agent_jobs WHERE id = ?1", [job])?;
    if lessons {
        super::lessons::delete_of_job(&tx, job)?;
    }
    tx.commit()?;
    Ok(true)
}

/// History kept: None (never deleted, the default), or 30 or 90 days.
pub const HISTORY_KEY: &str = "history_days";

pub fn history_days(conn: &Connection) -> Option<u32> {
    conn.query_row(
        "SELECT value FROM agent_settings WHERE key = ?1",
        [HISTORY_KEY],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|v| v.parse::<u32>().ok())
    .filter(|d| *d == 30 || *d == 90)
}

pub fn set_history_days(conn: &Connection, days: Option<u32>) -> anyhow::Result<()> {
    match days {
        None => {
            conn.execute("DELETE FROM agent_settings WHERE key = ?1", [HISTORY_KEY])?;
        }
        Some(d) => {
            anyhow::ensure!(
                d == 30 || d == 90,
                "Agent history can be kept for 30 or 90 days, or always."
            );
            conn.execute(
                "INSERT INTO agent_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                rusqlite::params![HISTORY_KEY, d.to_string()],
            )?;
        }
    }
    Ok(())
}

/// Deletes ended jobs older than the history setting; returns how many.
pub fn prune(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<usize> {
    Ok(prune_ended(conn, now)?.len())
}

/// As `prune`; vc-hunt-H6: returns each deleted job with its saved session, so the caller can delete
/// what it left on disk.
pub fn prune_ended(
    conn: &Connection,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let Some(days) = history_days(conn) else {
        return Ok(Vec::new());
    };
    let before = ms(now) - i64::from(days) * 24 * 3_600_000;
    let old: Vec<(String, Option<String>)> = conn
        .prepare("SELECT id, session_id FROM agent_jobs WHERE created_at < ?1")?
        .query_map([before], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut gone = Vec::new();
    for (id, session) in old {
        if remove_job(conn, &id, false)? {
            gone.push((id, session));
        }
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approvals::tests::{db, t0};
    use crate::agent::jobs;
    use chrono::Duration;

    fn step(kind: &str, title: &str) -> StepIn {
        StepIn {
            kind: kind.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    /// Decision 70: every step is kept, in order, with each field's cap marked when cut.
    #[test]
    fn steps_keep_order_and_mark_every_cut() {
        let conn = db();
        jobs::create(&conn, "j1", "book a table", t0()).unwrap();
        let mut a = step("reasoning", "Reasoning (Claude's summary)");
        a.thinking = Some("x".repeat(MAX_THINKING + 10));
        a.model = Some("claude-haiku-5-5".into());
        a.input_tokens = 120;
        a.output_tokens = 40;
        a.cost_usd = 0.0001;
        assert_eq!(add(&conn, "j1", &a, t0()).unwrap(), 1);
        let mut b = step("tool", "Opened sono.example/book");
        b.input = Some("i".repeat(MAX_INPUT * 2));
        b.result_summary = Some(format!("line one\nline two {}", "s".repeat(400)));
        b.result_full = Some("f".repeat(MAX_FULL + 1));
        b.decided = Some(StepDecision {
            auto: true,
            rule: "opening_page".into(),
        });
        b.duration_ms = Some(1900);
        b.wait_ms = Some(29_000);
        assert_eq!(add(&conn, "j1", &b, t0()).unwrap(), 2);
        let mut odd = step("mystery", "?");
        odd.status = Some("weird".into());
        add(&conn, "j1", &odd, t0()).unwrap();
        let s = list(&conn, "j1").unwrap();
        assert_eq!(s.iter().map(|x| x.seq).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(s[0].thinking.as_ref().unwrap().ends_with("(cut at 16 KB)"));
        assert!(s[0].thinking.as_ref().unwrap().len() <= MAX_THINKING);
        assert_eq!((s[0].input_tokens, s[0].output_tokens), (120, 40));
        assert!(s[1].input.as_ref().unwrap().ends_with("(cut at 4 KB)"));
        // The #11 live findings (F5): the run time and the wait for the yes, apart.
        assert_eq!((s[1].duration_ms, s[1].wait_ms), (Some(1900), Some(29_000)));
        assert_eq!(s[0].wait_ms, None);
        assert!(s[1]
            .result_full
            .as_ref()
            .unwrap()
            .ends_with("(cut at 32 KB)"));
        let summary = s[1].result_summary.as_ref().unwrap();
        assert!(!summary.contains('\n') && summary.chars().count() <= MAX_SUMMARY);
        assert_eq!(
            s[1].decided,
            Some(StepDecision {
                auto: true,
                rule: "opening_page".into()
            })
        );
        assert_eq!((s[2].kind.as_str(), s[2].status.as_str()), ("text", "ok"));
        assert_eq!(models(&conn, "j1").unwrap(), ["claude-haiku-5-5"]);
    }

    /// Past the per-job limit the oldest full results go first (marked), titles and summaries stay;
    /// past the limit for all jobs, the oldest job loses its full results and reasoning first.
    #[test]
    fn the_size_limits_drop_the_oldest_full_text_first() {
        let conn = db();
        jobs::create(&conn, "old", "old job", t0() - Duration::days(3)).unwrap();
        jobs::create(&conn, "new", "new job", t0()).unwrap();
        let big = |title: &str| {
            let mut s = step("tool", title);
            s.result_summary = Some("summary".into());
            s.result_full = Some("r".repeat(1000));
            s
        };
        for i in 0..3 {
            add_with(
                &conn,
                "new",
                &big(&format!("step {i}")),
                t0(),
                2500,
                1_000_000,
            )
            .unwrap();
        }
        let s = list(&conn, "new").unwrap();
        assert_eq!(s[0].result_full.as_deref(), Some(DROPPED_JOB));
        assert_eq!(s[2].result_full.as_ref().unwrap().len(), 1000);
        assert!(s
            .iter()
            .all(|x| x.result_summary.as_deref() == Some("summary")));
        let mut r = step("reasoning", "Reasoning (Claude's summary)");
        r.thinking = Some("t".repeat(800));
        add_with(&conn, "old", &r, t0(), 1_000_000, 1_000_000).unwrap();
        add_with(&conn, "new", &big("step 3"), t0(), 1_000_000, 3200).unwrap();
        let old = list(&conn, "old").unwrap();
        assert_eq!(old[0].thinking.as_deref(), Some(DROPPED_ALL));
        assert_eq!(old[0].title, "Reasoning (Claude's summary)");
        // vb-t6-31-M1: the kept byte counts match what is stored, after every insert and trim.
        for job in ["old", "new"] {
            let stored: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(length(CAST(title AS BLOB)) + length(CAST(COALESCE(input_json, '') AS BLOB))
                         + length(CAST(COALESCE(result_summary, '') AS BLOB)) + length(CAST(COALESCE(result_full, '') AS BLOB))
                         + length(CAST(COALESCE(thinking, '') AS BLOB))), 0) FROM agent_steps WHERE job = ?1",
                    [job],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(job_bytes(&conn, job).unwrap(), stored, "{job}");
        }
    }

    /// An approval step records who answered and when; Stop all denies what still waits.
    #[test]
    fn approval_steps_record_the_answer() {
        let conn = db();
        jobs::create(&conn, "j1", "x", t0()).unwrap();
        let mut a = step("approval", "Wants to: click \"Send\" on mail.example.com");
        a.status = Some("waiting".into());
        a.request_id = Some("toolu_1".into());
        add(&conn, "j1", &a, t0()).unwrap();
        let mut b = a.clone();
        b.request_id = Some("toolu_2".into());
        add(&conn, "j1", &b, t0()).unwrap();
        assert_eq!(
            answer(&conn, "toolu_1", true, "user", t0()).unwrap(),
            Some(("j1".into(), 1))
        );
        assert_eq!(deny_waiting(&conn, t0()).unwrap(), 1);
        let s = list(&conn, "j1").unwrap();
        assert_eq!(
            (s[0].status.as_str(), s[0].answered_by.as_deref()),
            ("approved", Some("user"))
        );
        assert_eq!(
            (s[1].status.as_str(), s[1].answered_by.as_deref()),
            ("denied", Some("stop_all"))
        );
        assert!(s[0].answered_at.is_some());
    }

    /// Deleting a job deletes its steps; a job still running can't be deleted. History can be kept
    /// for 30 or 90 days.
    #[test]
    fn deleting_a_job_deletes_its_steps_and_history_prunes() {
        let conn = db();
        jobs::create(&conn, "j1", "x", t0() - Duration::days(40)).unwrap();
        add(&conn, "j1", &step("text", "hello"), t0()).unwrap();
        assert!(!delete_job(&conn, "j1").unwrap(), "still queued");
        jobs::set_status(&conn, "j1", jobs::status::DONE).unwrap();
        jobs::create(&conn, "j2", "y", t0()).unwrap();
        jobs::set_status(&conn, "j2", jobs::status::DONE).unwrap();
        assert_eq!(prune(&conn, t0()).unwrap(), 0, "kept by default");
        assert!(set_history_days(&conn, Some(7)).is_err());
        set_history_days(&conn, Some(30)).unwrap();
        assert_eq!(history_days(&conn), Some(30));
        assert_eq!(prune(&conn, t0()).unwrap(), 1);
        assert!(list(&conn, "j1").unwrap().is_empty());
        assert!(!jobs::exists(&conn, "j1").unwrap());
        assert_eq!(
            job_bytes(&conn, "j1").unwrap(),
            0,
            "its byte count goes with it"
        );
        assert!(jobs::exists(&conn, "j2").unwrap());
        set_history_days(&conn, None).unwrap();
        assert_eq!(history_days(&conn), None);
    }
}
