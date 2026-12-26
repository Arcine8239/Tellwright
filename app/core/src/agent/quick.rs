//! Daylight: the one read behind the agent's quick select: the jobs not ended (title, live step),
//! the chats used last, and how many jobs wait on the user. It reads only; nothing here answers a
//! request.

use super::{approvals, jobs, threads};
use crate::ipc::agent::{QuickChat, QuickRead, QuickStatus, QuickTask};
use rusqlite::{Connection, OptionalExtension};

/// How many chats the quick select lists.
const CHATS: u32 = 3;

/// SQL true for a job with a request the user hasn't answered.
const ASKS: &str = "EXISTS (SELECT 1 FROM approvals a WHERE a.job = agent_jobs.id
    AND a.answered_at IS NULL)";

pub fn read(conn: &Connection) -> anyhow::Result<QuickRead> {
    // The badge's asks and pauses (`jobs::badge_parts`), without its scan of every finished job:
    // this runs with every event.
    let paused: u32 = conn.query_row(
        "SELECT count(*) FROM agent_jobs WHERE status = ?1",
        [jobs::status::CEILING],
        |r| r.get(0),
    )?;
    Ok(QuickRead {
        running: running(conn)?,
        recent: recent(conn)?,
        waiting: approvals::badge(conn)?.saturating_add(paused),
        clean_end: clean_end(conn)?,
    })
}

/// The job that ended last went through: done, with no step failed or denied and no request
/// refused. False when no job has ended.
fn clean_end(conn: &Connection) -> anyhow::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT status = ?1
                AND NOT EXISTS (SELECT 1 FROM agent_steps s WHERE s.job = agent_jobs.id
                    AND s.status IN ('error', 'denied'))
                AND NOT EXISTS (SELECT 1 FROM approvals a WHERE a.job = agent_jobs.id
                    AND a.allow = 0)
             FROM agent_jobs WHERE ended_at IS NOT NULL
             ORDER BY ended_at DESC, rowid DESC LIMIT 1",
            [jobs::status::DONE],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// A job's stored status in the quick select's words. `asks`: it has an open request. A job paused
/// by work mode going off reads as stopped: nothing runs until it goes on again.
fn words(stored: &str, asks: bool) -> QuickStatus {
    use jobs::status::{CEILING, DONE, ERROR, QUEUED, RUNNING, WAITING};
    match stored {
        _ if asks => QuickStatus::NeedsYou,
        WAITING | CEILING => QuickStatus::NeedsYou,
        QUEUED | RUNNING => QuickStatus::Working,
        DONE => QuickStatus::Done,
        ERROR => QuickStatus::Failed,
        _ => QuickStatus::Stopped,
    }
}

/// Newest first.
fn running(conn: &Connection) -> anyhow::Result<Vec<QuickTask>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT agent_jobs.id, t.id, t.title, agent_jobs.text, agent_jobs.status,
            COALESCE(
                (SELECT s.title FROM agent_steps s WHERE s.job = agent_jobs.id
                    AND s.kind = 'text' ORDER BY s.seq DESC LIMIT 1),
                (SELECT s.title FROM agent_steps s WHERE s.job = agent_jobs.id
                    ORDER BY s.seq DESC LIMIT 1)),
            {ASKS},
            (SELECT s.status = 'error'
                    AND IFNULL(s.result_summary, '') NOT LIKE 'The user said no%'
                FROM agent_steps s WHERE s.job = agent_jobs.id
                AND s.kind NOT IN ('text', 'reasoning', 'route') ORDER BY s.seq DESC LIMIT 1)
         FROM agent_jobs
         LEFT JOIN agent_threads t ON t.id = agent_jobs.thread_id AND t.deleted_at IS NULL
         WHERE agent_jobs.status IN ({})
         ORDER BY agent_jobs.created_at DESC, agent_jobs.rowid DESC",
        threads::in_flight()
    ))?;
    let tasks = stmt
        .query_map([], |r| {
            let chat: Option<String> = r.get(2)?;
            let text: String = r.get(3)?;
            let status: String = r.get(4)?;
            Ok(QuickTask {
                job: r.get(0)?,
                thread: r.get(1)?,
                title: chat.unwrap_or_else(|| threads::title_from(&text)),
                step: r.get(5)?,
                step_failed: r.get::<_, Option<bool>>(7)?.unwrap_or(false),
                waiting: words(&status, r.get(6)?) == QuickStatus::NeedsYou,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(tasks)
}

/// The chats used last, each as its job in flight stands, else its last one.
fn recent(conn: &Connection) -> anyhow::Result<Vec<QuickChat>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, updated_at FROM agent_threads WHERE deleted_at IS NULL
         ORDER BY updated_at DESC, created_at DESC, rowid DESC LIMIT ?1",
    )?;
    let used: Vec<(String, String, i64)> = stmt
        .query_map([CHATS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut last = conn.prepare(&format!(
        "SELECT {}, {ASKS} FROM agent_jobs WHERE thread_id = ?1
         ORDER BY status IN ({}) DESC, created_at DESC, rowid DESC LIMIT 1",
        jobs::shown_status_sql(),
        threads::in_flight()
    ))?;
    used.into_iter()
        .map(|(thread, title, at)| -> anyhow::Result<QuickChat> {
            let status = last
                .query_row([&thread], |r| Ok(words(&r.get::<_, String>(0)?, r.get(1)?)))
                .optional()?;
            Ok(QuickChat {
                thread,
                title,
                status: status.unwrap_or(QuickStatus::Done),
                at: approvals::rfc3339(at),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::AgentState;
    use rusqlite::params;

    /// A database with the app's own schema.
    fn state() -> (AgentState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let s = AgentState::at(&dir.path().join("data"), &dir.path().join("docs")).unwrap();
        (s, dir)
    }

    fn thread(conn: &Connection, id: &str, used: i64) {
        conn.execute(
            "INSERT INTO agent_threads (id, title, created_at, updated_at) VALUES (?1, ?2, 1, ?3)",
            params![id, format!("Chat {id}"), used],
        )
        .unwrap();
    }

    fn job(conn: &Connection, id: &str, chat: Option<&str>, status: &str, at: i64) {
        conn.execute(
            "INSERT INTO agent_jobs (id, text, status, created_at, thread_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, format!("\n  Do {id}  \nand more"), status, at, chat],
        )
        .unwrap();
    }

    fn step(conn: &Connection, job: &str, seq: u32, title: &str) {
        conn.execute(
            "INSERT INTO agent_steps (job, seq, at, kind, title, status)
             VALUES (?1, ?2, ?2, 'tool', ?3, 'ok')",
            params![job, seq, title],
        )
        .unwrap();
    }

    fn ask(conn: &Connection, id: &str, job: &str) {
        conn.execute(
            "INSERT INTO approvals (id, job, tool, input_json, input_hash, summary, created_at)
             VALUES (?1, ?2, 'write_note', '{}', 'h', 'Write a note', 1)",
            params![id, job],
        )
        .unwrap();
    }

    /// The icon spins for a clean finish only.
    #[test]
    fn only_a_job_done_with_nothing_failed_refused_or_stopped_ended_cleanly() {
        let (s, _d) = state();
        s.with(|i| {
            let c = i.host.conn();
            let end = |id: &str, status: &str, step: &str, at: i64| {
                job(c, id, None, status, at);
                c.execute(
                    "UPDATE agent_jobs SET ended_at = ?2 WHERE id = ?1",
                    params![id, at],
                )
                .unwrap();
                c.execute(
                    "INSERT INTO agent_steps (job, seq, at, kind, title, status)
                     VALUES (?1, 1, ?2, 'tool', 'x', ?3)",
                    params![id, at, step],
                )
                .unwrap();
            };
            let clean = || read(c).unwrap().clean_end;
            assert!(!clean(), "no job has ended");
            end("went", "done", "ok", 1);
            assert!(clean());
            end("failed-step", "done", "error", 2);
            assert!(!clean());
            end("said-no", "done", "denied", 3);
            assert!(!clean());
            end("stopped", "cancelled", "ok", 4);
            assert!(!clean());
            end("broke", "error", "ok", 5);
            assert!(!clean());
            end("refused", "done", "ok", 6);
            ask(c, "tool-9", "refused");
            c.execute("UPDATE approvals SET allow = 0, answered_at = 6", [])
                .unwrap();
            assert!(!clean());
            end("went-again", "done", "approved", 7);
            assert!(clean());
        })
        .unwrap();
    }

    #[test]
    fn jobs_not_ended_come_newest_first_with_their_title_and_live_step() {
        let (s, _d) = state();
        s.with(|i| {
            let c = i.host.conn();
            thread(c, "a", 10);
            job(c, "old", Some("a"), "running", 1);
            step(c, "old", 1, "Read the inbox");
            step(c, "old", 2, "Writing the reply");
            job(c, "asks", None, "waiting", 2);
            ask(c, "tool-1", "asks");
            job(c, "over", None, "done", 3);
            job(c, "cap", None, "ceiling", 4);

            let q = read(c).unwrap();
            let jobs: Vec<(&str, bool)> = q
                .running
                .iter()
                .map(|t| (t.job.as_str(), t.waiting))
                .collect();
            assert_eq!(jobs, [("cap", true), ("asks", true), ("old", false)]);
            let old = &q.running[2];
            assert_eq!(old.thread.as_deref(), Some("a"));
            assert_eq!(old.title, "Chat a");
            assert_eq!(old.step.as_deref(), Some("Writing the reply"));
            let asks = &q.running[1];
            assert_eq!(
                (asks.thread.as_deref(), asks.title.as_str()),
                (None, "Do asks")
            );
            assert_eq!(asks.step, None);
            // The ask and the spending limit wait on the user; a finished, unopened job doesn't.
            assert_eq!(q.waiting, 2);
        })
        .unwrap();
    }

    #[test]
    fn a_live_step_is_the_agents_own_line_and_says_when_the_last_step_failed() {
        let (s, _d) = state();
        s.with(|i| {
            let c = i.host.conn();
            job(c, "j", None, "running", 1);
            let add = |seq: u32, kind: &str, title: &str, status: &str| {
                c.execute(
                    "INSERT INTO agent_steps (job, seq, at, kind, title, status)
                     VALUES ('j', ?1, ?1, ?2, ?3, ?4)",
                    params![seq, kind, title, status],
                )
                .unwrap();
            };
            let now = || {
                let task = read(c).unwrap().running.remove(0);
                (task.step.unwrap(), task.step_failed)
            };
            let is = |step: &str, failed: bool| assert_eq!(now(), (step.to_string(), failed));
            // Before the agent has said anything: the step itself.
            add(1, "tool", "Opened the shop", "ok");
            is("Opened the shop", false);
            add(2, "text", "I'll look for the price list", "ok");
            add(3, "tool", "Pressed Prices", "ok");
            is("I'll look for the price list", false);
            add(4, "tool", "Pressed Download", "error");
            is("I'll look for the price list", true);
            // Why, and what next: the failure stays marked until something else is done.
            add(5, "text", "The button moved, so I'll search the page", "ok");
            add(6, "reasoning", "Thinking", "ok");
            is("The button moved, so I'll search the page", true);
            add(7, "tool", "Searched the page", "ok");
            is("The button moved, so I'll search the page", false);
            // A model switch is not something the job did: the failure stays marked.
            add(8, "tool", "Pressed Download", "error");
            add(9, "route", "Switched to Sonnet: a step failed", "ok");
            is("The button moved, so I'll search the page", true);
            // The user's no is no failed step, though the call comes back as an error.
            c.execute(
                "INSERT INTO agent_steps (job, seq, at, kind, title, status, result_summary)
                 VALUES ('j', 10, 10, 'tool', 'Did not press Send', 'error',
                     'The user said no to this.')",
                [],
            )
            .unwrap();
            is("The button moved, so I'll search the page", false);
        })
        .unwrap();
    }

    #[test]
    fn three_chats_used_last_each_with_its_job_in_flight_or_its_last() {
        let (s, _d) = state();
        s.with(|i| {
            let c = i.host.conn();
            for (id, used) in [("a", 1), ("b", 4), ("c", 3), ("d", 2), ("gone", 9)] {
                thread(c, id, used);
            }
            c.execute(
                "UPDATE agent_threads SET deleted_at = 5 WHERE id = 'gone'",
                [],
            )
            .unwrap();
            // The one in flight counts even with a newer finished one.
            job(c, "b1", Some("b"), "waiting", 1);
            job(c, "b2", Some("b"), "done", 2);
            ask(c, "tool-b", "b1");
            job(c, "c1", Some("c"), "error", 1);
            job(c, "c2", Some("c"), "done", 2);

            let q = read(c).unwrap();
            let rows: Vec<_> = q
                .recent
                .iter()
                .map(|t| (t.thread.as_str(), t.status))
                .collect();
            assert_eq!(
                rows,
                [
                    ("b", QuickStatus::NeedsYou),
                    ("c", QuickStatus::Done),
                    ("d", QuickStatus::Done),
                ]
            );
            assert_eq!(q.recent[0].at, approvals::rfc3339(4));
        })
        .unwrap();
    }

    #[test]
    fn a_job_reads_in_the_quick_selects_words() {
        use QuickStatus::*;
        for (stored, word) in [
            ("queued", Working),
            ("running", Working),
            ("waiting", NeedsYou),
            ("ceiling", NeedsYou),
            ("done", Done),
            ("error", Failed),
            ("cancelled", Stopped),
            ("declined", Stopped),
            ("paused", Stopped),
        ] {
            assert_eq!(words(stored, false), word, "{stored}");
        }
        assert_eq!(words("running", true), NeedsYou);
    }
}
