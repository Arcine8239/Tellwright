//! d264 chat: a chat is a thread of jobs. A message is one ordinary job that knows its thread
//! (`agent_jobs.thread_id`, written by the same INSERT that makes the job, so nothing can start the job
//! before its thread is known). A thread has one job in flight at a time; its earlier turns for the
//! model are its ended jobs, each with how it ended. Deleting a chat is a mark first (30 seconds to undo),
//! then its jobs go through `Host::delete_job` and the thread row with them.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::approvals::{ms, rfc3339};
use super::jobs::{self, status};
use super::protocol::{HistoryStep, HistoryTurn};
use crate::ipc::agent::{ThreadMessage, ThreadRow, ThreadView};

/// How long a deleted chat can be brought back.
pub const UNDO_MS: i64 = 30_000;
/// A chat's automatic title: its first message cut at this many characters.
pub const TITLE_CHARS: usize = 60;
/// The longest title the user can give one.
pub const MAX_TITLE_CHARS: usize = 80;
/// The title of a chat whose first message has no words.
pub const UNTITLED: &str = "New chat";

/// Why a message could not be added to a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadError {
    /// No such chat, or it was deleted.
    Missing,
    /// A job of the chat is still in flight: the next message waits for it.
    Busy,
    /// A reply to a job the chat has gone on from.
    Past,
    /// The store failed.
    Storage(String),
}

impl std::fmt::Display for ThreadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "That chat isn't there any more."),
            Self::Busy => write!(f, "That chat is still working on your last message."),
            Self::Past => write!(f, "That chat has gone on since. Reply at its end."),
            Self::Storage(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ThreadError {}

fn storage(e: impl std::fmt::Display) -> ThreadError {
    ThreadError::Storage(e.to_string())
}

/// d213: every whisper.db write begins IMMEDIATE.
fn begin(conn: &Connection) -> Result<Transaction<'_>, ThreadError> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(storage)
}

/// The statuses of a job that has not ended.
pub(super) fn in_flight() -> String {
    [
        status::QUEUED,
        status::RUNNING,
        status::PAUSED,
        status::WAITING,
        status::CEILING,
    ]
    .map(|s| format!("'{s}'"))
    .join(", ")
}

/// The chat's title for its first message: the first line with words, trimmed, cut at `TITLE_CHARS`
/// characters (never in the middle of one), or `UNTITLED` when there are none.
pub fn title_from(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return UNTITLED.into();
    }
    let cut: String = line.chars().take(TITLE_CHARS).collect();
    cut.trim_end().to_string()
}

/// A new chat and its first message's job, together or not at all. The job's text is the message alone.
pub fn start(
    conn: &Connection,
    thread: &str,
    job: &str,
    text: &str,
    now: DateTime<Utc>,
) -> Result<(), ThreadError> {
    let tx = begin(conn)?;
    tx.execute(
        "INSERT INTO agent_threads (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
        rusqlite::params![thread, title_from(text), ms(now)],
    )
    .map_err(storage)?;
    jobs::create_in_thread(&tx, job, text, thread, now).map_err(storage)?;
    tx.commit().map_err(storage)
}

/// A follow-up message: one job of the chat, with its thread written in the INSERT. `Busy` while a job of
/// the chat is queued, running, waiting, paused or at its spending limit; `Missing` for an unknown or
/// deleted chat. Nothing is written when it is refused.
pub fn send(
    conn: &Connection,
    thread: &str,
    job: &str,
    text: &str,
    now: DateTime<Utc>,
) -> Result<(), ThreadError> {
    let tx = begin(conn)?;
    let there: i64 = tx
        .query_row(
            "SELECT count(*) FROM agent_threads WHERE id = ?1 AND deleted_at IS NULL",
            [thread],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if there == 0 {
        return Err(ThreadError::Missing);
    }
    if busy(&tx, thread).map_err(storage)? {
        return Err(ThreadError::Busy);
    }
    jobs::create_in_thread(&tx, job, text, thread, now).map_err(storage)?;
    tx.execute(
        "UPDATE agent_threads SET updated_at = ?2 WHERE id = ?1",
        rusqlite::params![thread, ms(now)],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)
}

/// CL-3: a reply to the ended job `answered`: a new job `job` in its chat. A job without a chat gets
/// `new_thread`, holding both. Returns the chat. Refused (nothing written) for a job that has not ended,
/// one its chat has gone on from, and an unknown job or deleted chat.
pub fn reply(
    conn: &Connection,
    answered: &str,
    new_thread: &str,
    job: &str,
    text: &str,
    now: DateTime<Utc>,
) -> Result<String, ThreadError> {
    let tx = begin(conn)?;
    let (was, ended_as, thread, created): (String, String, Option<String>, i64) = tx
        .query_row(
            "SELECT text, status, thread_id, created_at FROM agent_jobs WHERE id = ?1",
            [answered],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or(ThreadError::Missing)?;
    if ![
        status::DONE,
        status::ERROR,
        status::CANCELLED,
        status::DECLINED,
    ]
    .contains(&ended_as.as_str())
    {
        return Err(ThreadError::Busy);
    }
    let thread = match thread {
        Some(t) => {
            let there: i64 = tx
                .query_row(
                    "SELECT count(*) FROM agent_threads WHERE id = ?1 AND deleted_at IS NULL",
                    [&t],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if there == 0 {
                return Err(ThreadError::Missing);
            }
            if busy(&tx, &t).map_err(storage)? {
                return Err(ThreadError::Busy);
            }
            let last: String = tx
                .query_row(
                    "SELECT id FROM agent_jobs WHERE thread_id = ?1
                     ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    [&t],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if last != answered {
                return Err(ThreadError::Past);
            }
            t
        }
        None => {
            tx.execute(
                "INSERT INTO agent_threads (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                rusqlite::params![new_thread, title_from(&was), created],
            )
            .map_err(storage)?;
            tx.execute(
                "UPDATE agent_jobs SET thread_id = ?2 WHERE id = ?1",
                [answered, new_thread],
            )
            .map_err(storage)?;
            new_thread.to_string()
        }
    };
    jobs::create_in_thread(&tx, job, text, &thread, now).map_err(storage)?;
    tx.execute(
        "UPDATE agent_threads SET updated_at = ?2 WHERE id = ?1",
        rusqlite::params![thread, ms(now)],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(thread)
}

/// A job of the chat has not ended.
pub fn busy(conn: &Connection, thread: &str) -> anyhow::Result<bool> {
    let n: i64 = conn.query_row(
        &format!(
            "SELECT count(*) FROM agent_jobs WHERE thread_id = ?1 AND status IN ({})",
            in_flight()
        ),
        [thread],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// The chats (or the one named), the one used last first; deleted ones are left out.
fn rows(conn: &Connection, only: Option<&str>) -> anyhow::Result<Vec<ThreadRow>> {
    let sql = format!(
        "SELECT t.id, t.title, t.created_at, t.updated_at,
            (SELECT count(*) FROM agent_jobs j WHERE j.thread_id = t.id),
            (SELECT count(*) FROM agent_jobs j WHERE j.thread_id = t.id AND j.status IN ({})),
            (SELECT count(*) FROM agent_jobs j WHERE j.thread_id = t.id AND j.status IN ('{}', '{}'))
         FROM agent_threads t
         WHERE t.deleted_at IS NULL AND (?1 IS NULL OR t.id = ?1)
         ORDER BY t.updated_at DESC, t.created_at DESC, t.rowid DESC",
        in_flight(),
        status::WAITING,
        status::CEILING
    );
    let mut stmt = conn.prepare(&sql)?;
    let out = stmt
        .query_map([only], |r| {
            Ok(ThreadRow {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: rfc3339(r.get(2)?),
                updated_at: rfc3339(r.get(3)?),
                messages: r.get::<_, i64>(4)?.clamp(0, i64::from(u32::MAX)) as u32,
                busy: r.get::<_, i64>(5)? > 0,
                waiting: r.get::<_, i64>(6)? > 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// The chats, the one used last first; deleted ones are left out.
pub fn list(conn: &Connection) -> anyhow::Result<Vec<ThreadRow>> {
    rows(conn, None)
}

/// One chat and its messages, oldest first; `None` for an unknown or deleted one.
pub fn get(conn: &Connection, thread: &str) -> anyhow::Result<Option<ThreadView>> {
    let Some(row) = rows(conn, Some(thread))?.into_iter().next() else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT id, text, status, created_at, headline FROM agent_jobs
         WHERE thread_id = ?1 ORDER BY created_at, rowid",
    )?;
    let messages = stmt
        .query_map([thread], |r| {
            Ok(ThreadMessage {
                job: r.get(0)?,
                text: r.get(1)?,
                status: r.get(2)?,
                created_at: rfc3339(r.get(3)?),
                headline: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(ThreadView {
        thread: row,
        messages,
    }))
}

/// The user's own title (trimmed, at most `MAX_TITLE_CHARS` characters). An empty one is refused. False
/// for an unknown or deleted chat. The chat keeps its place in the list.
pub fn rename(
    conn: &Connection,
    thread: &str,
    title: &str,
    _now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let title = title.trim_end();
    anyhow::ensure!(!title.is_empty(), "A chat needs a name.");
    Ok(conn.execute(
        "UPDATE agent_threads SET title = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![thread, title],
    )? == 1)
}

/// Hides a chat for `UNDO_MS`. False for an unknown or already deleted one. The caller stops its jobs.
pub fn mark_deleted(conn: &Connection, thread: &str, now: DateTime<Utc>) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "UPDATE agent_threads SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        rusqlite::params![thread, ms(now)],
    )? == 1)
}

/// Brings a deleted chat back, only within `UNDO_MS` of its deletion. False otherwise.
pub fn undelete(conn: &Connection, thread: &str, now: DateTime<Utc>) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "UPDATE agent_threads SET deleted_at = NULL
         WHERE id = ?1 AND deleted_at IS NOT NULL AND ?2 - deleted_at <= ?3",
        rusqlite::params![thread, ms(now), UNDO_MS],
    )? == 1)
}

/// The deleted chats whose time to undo has run out.
pub fn expired(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_threads WHERE deleted_at IS NOT NULL AND ?1 - deleted_at > ?2
         ORDER BY deleted_at, rowid",
    )?;
    let ids = stmt
        .query_map(rusqlite::params![ms(now), UNDO_MS], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// d305: every deleted chat, its time to undo over or not. For a start: no Undo outlives its run.
pub fn deleted(conn: &Connection) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_threads WHERE deleted_at IS NOT NULL ORDER BY deleted_at, rowid",
    )?;
    let ids = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// The ids of a chat's jobs (deleted or not), oldest first.
pub fn jobs_of(conn: &Connection, thread: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT id FROM agent_jobs WHERE thread_id = ?1 ORDER BY created_at, rowid")?;
    let ids = stmt
        .query_map([thread], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Removes a chat's row, only once it has no jobs left. False when jobs remain or it is unknown.
pub fn remove(conn: &Connection, thread: &str) -> anyhow::Result<bool> {
    Ok(conn.execute(
        "DELETE FROM agent_threads WHERE id = ?1
         AND NOT EXISTS (SELECT 1 FROM agent_jobs WHERE thread_id = ?1)",
        [thread],
    )? == 1)
}

/// What the model is shown of the chat so far, for the job `before_job`: the ended jobs of the chat that
/// came before it, oldest first, each as the user's message, the job's final answer (else why it ended)
/// and how it ended. The newest of them, the job being answered, brings all it did; older ones bring the
/// calls the user declined. Jobs still in flight and jobs of other chats are left out, as is a finished
/// job with nothing to tell (its answer gone). An unknown `before_job` means every job of the chat.
/// Not yet cut to the history budget (`history::cap`).
pub fn history(
    conn: &Connection,
    thread: &str,
    before_job: &str,
) -> anyhow::Result<Vec<HistoryTurn>> {
    let before: Option<(i64, i64)> = conn
        .query_row(
            "SELECT created_at, rowid FROM agent_jobs WHERE id = ?1",
            [before_job],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (at, row) = before.unwrap_or((i64::MAX, i64::MAX));
    struct Earlier {
        id: String,
        text: String,
        status: String,
        source: String,
        headline: Option<String>,
        answer: Option<String>,
    }
    let mut stmt = conn.prepare(
        "SELECT j.id, j.text, j.status, j.source, j.headline,
                (SELECT s.result_full FROM agent_steps s
                 WHERE s.job = j.id AND s.kind = 'answer' ORDER BY s.seq DESC LIMIT 1)
         FROM agent_jobs j
         WHERE j.thread_id = ?1 AND j.status IN (?2, ?3, ?4, ?5)
           AND (j.created_at < ?6 OR (j.created_at = ?6 AND j.rowid < ?7))
         ORDER BY j.created_at, j.rowid",
    )?;
    let ended = stmt
        .query_map(
            rusqlite::params![
                thread,
                status::DONE,
                status::ERROR,
                status::CANCELLED,
                status::DECLINED,
                at,
                row
            ],
            |r| {
                Ok(Earlier {
                    id: r.get(0)?,
                    text: r.get(1)?,
                    status: r.get(2)?,
                    source: r.get(3)?,
                    headline: r.get(4)?,
                    answer: r.get(5)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let count = ended.len();
    let mut turns = Vec::new();
    for (n, job) in ended.into_iter().enumerate() {
        let steps = replayed(conn, &job.id, n + 1 == count)?;
        let ending = match job.status.as_str() {
            status::DONE => "done",
            status::ERROR => "failed",
            status::CANCELLED => "stopped",
            _ => "declined",
        };
        let answer = job
            .answer
            .map(|a| {
                // The core's own line about left-out messages is not part of the reply (d268).
                match a.strip_prefix(super::history::CUT_LINE) {
                    Some(rest) => rest.trim_start().to_string(),
                    None => a,
                }
            })
            .filter(|a| !a.trim().is_empty() && !a.starts_with("(dropped"));
        let answer = match answer {
            Some(a) => a,
            None if ending != "done" => job.headline.unwrap_or_default(),
            None if !steps.is_empty() => String::new(),
            None => continue,
        };
        turns.push(HistoryTurn {
            user: job.text,
            // A schedule's or a block's words are not the user's.
            typed: Some(matches!(job.source.as_str(), "typed" | "voice")),
            answer,
            ending: Some(ending.into()),
            steps,
        });
    }
    Ok(turns)
}

/// The steps of an earlier job that are told again: what the agent said and did for the job being
/// answered (`all`), else only the calls the user declined.
fn replayed(conn: &Connection, job: &str, all: bool) -> anyhow::Result<Vec<HistoryStep>> {
    let mut stmt = conn.prepare(
        "SELECT kind, title, status, input_json, COALESCE(result_full, result_summary)
         FROM agent_steps
         WHERE job = ?1 AND kind IN ('text', 'tool', 'approval', 'error') AND (?2 OR status = 'denied')
         ORDER BY seq",
    )?;
    let steps = stmt
        .query_map(rusqlite::params![job, all], |r| {
            Ok(HistoryStep {
                kind: r.get(0)?,
                title: r.get(1)?,
                status: r.get(2)?,
                input: r.get(3)?,
                result: r
                    .get::<_, Option<String>>(4)?
                    .filter(|t| !t.starts_with("(dropped")),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approvals::tests::{db, t0};
    use crate::agent::jobs::{self, status};
    use crate::agent::steps::{self, StepIn};
    use chrono::Duration;

    fn at(secs: i64) -> DateTime<Utc> {
        t0() + Duration::seconds(secs)
    }

    fn thread_of(conn: &Connection, job: &str) -> Option<String> {
        conn.query_row(
            "SELECT thread_id FROM agent_jobs WHERE id = ?1",
            [job],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// A chat whose first job has ended with `answer` (a Done job with an answer step).
    fn answered(conn: &Connection, thread: &str, job: &str, text: &str, answer: &str, secs: i64) {
        if count(conn, "agent_threads") == 0 || get(conn, thread).unwrap().is_none() {
            start(conn, thread, job, text, at(secs)).unwrap();
        } else {
            send(conn, thread, job, text, at(secs)).unwrap();
        }
        finish(conn, job, status::DONE, Some(answer));
    }

    fn finish(conn: &Connection, job: &str, st: &str, answer: Option<&str>) {
        jobs::set_status(conn, job, st).unwrap();
        if let Some(a) = answer {
            let step = StepIn {
                kind: "answer".into(),
                title: a.chars().take(300).collect(),
                result_full: Some(a.into()),
                status: Some("ok".into()),
                ..Default::default()
            };
            steps::add(conn, job, &step, t0()).unwrap();
        }
    }

    // ---- the title

    #[test]
    fn the_title_is_the_first_line_with_words() {
        assert_eq!(
            title_from("\n  \n  what is the date?  \nand more"),
            "what is the date?"
        );
    }

    #[test]
    fn a_long_first_message_is_cut_at_60_characters_never_in_the_middle_of_one() {
        let long = "x".repeat(100);
        assert_eq!(title_from(&long), "x".repeat(60));
        let astral = "😀".repeat(70);
        assert_eq!(title_from(&astral), "😀".repeat(60));
        assert_eq!(title_from(&"y".repeat(60)), "y".repeat(60));
    }

    #[test]
    fn a_message_without_words_gets_the_untitled_title() {
        assert_eq!(title_from(""), UNTITLED);
        assert_eq!(title_from(" \n\t "), UNTITLED);
    }

    // ---- start and send

    #[test]
    fn start_makes_the_chat_and_its_first_job_with_the_thread_written() {
        let conn = db();
        start(&conn, "t1", "j1", "what is the date?", at(0)).unwrap();
        assert_eq!(thread_of(&conn, "j1").as_deref(), Some("t1"));
        assert_eq!(
            jobs::text(&conn, "j1").unwrap().as_deref(),
            Some("what is the date?")
        );
        let v = get(&conn, "t1").unwrap().unwrap();
        assert_eq!(v.thread.title, "what is the date?");
        assert_eq!(v.messages.len(), 1);
        assert_eq!(v.messages[0].job, "j1");
        assert_eq!(v.messages[0].status, status::QUEUED);
    }

    #[test]
    fn start_is_all_or_nothing() {
        let conn = db();
        jobs::create(&conn, "j1", "an existing job", at(0)).unwrap();
        assert!(start(&conn, "t1", "j1", "same id", at(1)).is_err());
        assert_eq!(count(&conn, "agent_threads"), 0, "no chat without its job");
        assert_eq!(count(&conn, "agent_jobs"), 1);
    }

    #[test]
    fn a_follow_up_is_a_job_of_the_same_chat_with_the_message_alone_as_its_text() {
        let conn = db();
        answered(&conn, "t1", "j1", "what is the date?", "It is the 3rd.", 0);
        send(&conn, "t1", "j2", "and tomorrow?", at(10)).unwrap();
        assert_eq!(thread_of(&conn, "j2").as_deref(), Some("t1"));
        assert_eq!(
            jobs::text(&conn, "j2").unwrap().as_deref(),
            Some("and tomorrow?")
        );
    }

    #[test]
    fn a_job_that_is_not_part_of_a_chat_has_no_thread() {
        let conn = db();
        jobs::create(&conn, "j9", "do a thing", at(0)).unwrap();
        assert_eq!(thread_of(&conn, "j9"), None);
        assert!(list(&conn).unwrap().is_empty());
    }

    #[test]
    fn one_job_in_flight_per_chat() {
        for st in [
            status::QUEUED,
            status::RUNNING,
            status::WAITING,
            status::PAUSED,
            status::CEILING,
        ] {
            let conn = db();
            start(&conn, "t1", "j1", "first", at(0)).unwrap();
            jobs::set_status(&conn, "j1", st).unwrap();
            assert_eq!(
                send(&conn, "t1", "j2", "second", at(5)),
                Err(ThreadError::Busy),
                "{st}"
            );
            assert!(
                !jobs::exists(&conn, "j2").unwrap(),
                "nothing written for a refused message: {st}"
            );
            assert!(busy(&conn, "t1").unwrap(), "{st}");
        }
    }

    #[test]
    fn a_chat_takes_the_next_message_once_its_job_has_ended() {
        for st in [
            status::DONE,
            status::ERROR,
            status::CANCELLED,
            status::DECLINED,
        ] {
            let conn = db();
            start(&conn, "t1", "j1", "first", at(0)).unwrap();
            jobs::set_status(&conn, "j1", st).unwrap();
            assert!(!busy(&conn, "t1").unwrap(), "{st}");
            send(&conn, "t1", "j2", "second", at(5)).unwrap();
        }
    }

    #[test]
    fn a_busy_chat_does_not_hold_another_chat() {
        let conn = db();
        start(&conn, "t1", "j1", "first", at(0)).unwrap();
        start(&conn, "t2", "j2", "other", at(1)).unwrap();
        assert!(busy(&conn, "t1").unwrap() && busy(&conn, "t2").unwrap());
        finish(&conn, "j2", status::DONE, None);
        send(&conn, "t2", "j3", "next", at(2)).unwrap();
    }

    #[test]
    fn a_message_for_an_unknown_or_deleted_chat_is_refused_and_writes_nothing() {
        let conn = db();
        assert_eq!(
            send(&conn, "nope", "j1", "hi", at(0)),
            Err(ThreadError::Missing)
        );
        answered(&conn, "t1", "j1", "first", "ok", 1);
        assert!(mark_deleted(&conn, "t1", at(2)).unwrap());
        assert_eq!(
            send(&conn, "t1", "j2", "hi", at(3)),
            Err(ThreadError::Missing)
        );
        assert!(!jobs::exists(&conn, "j2").unwrap());
    }

    // ---- the list and one chat

    #[test]
    fn the_chat_used_last_is_listed_first_with_its_counts_and_flags() {
        let conn = db();
        answered(&conn, "t1", "j1", "first chat", "ok", 0);
        start(&conn, "t2", "j2", "second chat", at(10)).unwrap();
        answered(&conn, "t1", "j3", "first chat again", "ok", 20);
        let l = list(&conn).unwrap();
        assert_eq!(
            l.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t1", "t2"]
        );
        assert_eq!(l[0].messages, 2);
        assert!(!l[0].busy && !l[0].waiting);
        assert!(
            l[1].busy && !l[1].waiting,
            "queued is in flight, not waiting for the user"
        );
    }

    #[test]
    fn a_chat_waiting_on_a_request_or_at_its_limit_says_waiting() {
        for st in [status::WAITING, status::CEILING] {
            let conn = db();
            start(&conn, "t1", "j1", "hi", at(0)).unwrap();
            jobs::set_status(&conn, "j1", st).unwrap();
            let l = list(&conn).unwrap();
            assert!(l[0].busy && l[0].waiting, "{st}");
        }
    }

    #[test]
    fn a_deleted_chat_is_not_listed_or_opened() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        mark_deleted(&conn, "t1", at(1)).unwrap();
        assert!(list(&conn).unwrap().is_empty());
        assert!(get(&conn, "t1").unwrap().is_none());
        assert!(get(&conn, "nope").unwrap().is_none());
    }

    #[test]
    fn a_chat_shows_its_messages_oldest_first_with_the_users_words_alone() {
        let conn = db();
        answered(
            &conn,
            "t1",
            "j1",
            "what is the date?",
            "It is the 3rd.\nMore.",
            0,
        );
        jobs::end(&conn, "j1", "It is the 3rd.\nMore.", at(1)).unwrap();
        send(&conn, "t1", "j2", "and tomorrow?", at(10)).unwrap();
        let v = get(&conn, "t1").unwrap().unwrap();
        assert_eq!(
            v.messages
                .iter()
                .map(|m| m.job.as_str())
                .collect::<Vec<_>>(),
            ["j1", "j2"]
        );
        assert_eq!(v.messages[0].text, "what is the date?");
        assert_eq!(v.messages[0].status, status::DONE);
        assert_eq!(v.messages[0].headline.as_deref(), Some("It is the 3rd."));
        assert_eq!(v.messages[1].text, "and tomorrow?");
        assert_eq!(v.messages[1].headline, None);
        assert_eq!(v.thread.messages, 2);
    }

    // ---- rename

    #[test]
    fn rename_trims_and_keeps_the_users_title() {
        let conn = db();
        start(&conn, "t1", "j1", "first message", at(0)).unwrap();
        assert!(rename(&conn, "t1", "  Trip plans  ", at(5)).unwrap());
        assert_eq!(
            get(&conn, "t1").unwrap().unwrap().thread.title,
            "Trip plans"
        );
        // A later message never overwrites the user's title.
        finish(&conn, "j1", status::DONE, None);
        send(&conn, "t1", "j2", "something else entirely", at(9)).unwrap();
        assert_eq!(
            get(&conn, "t1").unwrap().unwrap().thread.title,
            "Trip plans"
        );
    }

    #[test]
    fn an_empty_title_is_refused_and_a_long_one_is_cut() {
        let conn = db();
        start(&conn, "t1", "j1", "first", at(0)).unwrap();
        assert!(rename(&conn, "t1", "   ", at(1)).is_err());
        assert_eq!(get(&conn, "t1").unwrap().unwrap().thread.title, "first");
        assert!(rename(&conn, "t1", &"z".repeat(200), at(2)).unwrap());
        assert_eq!(
            get(&conn, "t1").unwrap().unwrap().thread.title,
            "z".repeat(MAX_TITLE_CHARS)
        );
        assert!(!rename(&conn, "nope", "x", at(3)).unwrap());
    }

    // ---- delete and undo

    #[test]
    fn a_deleted_chat_comes_back_within_30_seconds_and_not_after() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        assert!(mark_deleted(&conn, "t1", at(100)).unwrap());
        assert!(
            !mark_deleted(&conn, "t1", at(101)).unwrap(),
            "already deleted"
        );
        assert!(undelete(&conn, "t1", at(129)).unwrap());
        assert!(get(&conn, "t1").unwrap().is_some());
        assert!(mark_deleted(&conn, "t1", at(200)).unwrap());
        assert!(
            !undelete(&conn, "t1", at(231)).unwrap(),
            "31 seconds is too late"
        );
        assert!(get(&conn, "t1").unwrap().is_none());
    }

    #[test]
    fn undo_is_exactly_30_seconds() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        mark_deleted(&conn, "t1", at(100)).unwrap();
        assert!(undelete(&conn, "t1", at(130)).unwrap());
    }

    #[test]
    fn a_chat_that_is_not_deleted_cannot_be_undeleted() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        assert!(!undelete(&conn, "t1", at(1)).unwrap());
        assert!(!undelete(&conn, "nope", at(1)).unwrap());
    }

    #[test]
    fn expired_chats_are_the_deleted_ones_past_their_time() {
        let conn = db();
        answered(&conn, "t1", "j1", "a", "ok", 0);
        answered(&conn, "t2", "j2", "b", "ok", 1);
        answered(&conn, "t3", "j3", "c", "ok", 2);
        mark_deleted(&conn, "t1", at(100)).unwrap();
        mark_deleted(&conn, "t2", at(120)).unwrap();
        assert_eq!(expired(&conn, at(129)).unwrap(), Vec::<String>::new());
        assert_eq!(expired(&conn, at(131)).unwrap(), vec!["t1".to_string()]);
        let mut both = expired(&conn, at(151)).unwrap();
        both.sort();
        assert_eq!(both, vec!["t1".to_string(), "t2".to_string()]);
    }

    #[test]
    fn a_chat_row_goes_only_once_its_jobs_have_gone() {
        let conn = db();
        answered(&conn, "t1", "j1", "a", "ok", 0);
        send(&conn, "t1", "j2", "b", at(5)).unwrap();
        assert_eq!(jobs_of(&conn, "t1").unwrap(), ["j1", "j2"]);
        assert!(!remove(&conn, "t1").unwrap(), "jobs remain");
        finish(&conn, "j2", status::CANCELLED, None);
        for j in ["j1", "j2"] {
            assert!(steps::delete_job(&conn, j).unwrap());
        }
        assert!(remove(&conn, "t1").unwrap());
        assert_eq!(count(&conn, "agent_threads"), 0);
        assert!(!remove(&conn, "t1").unwrap());
    }

    // ---- the earlier turns

    #[test]
    fn history_is_the_done_jobs_of_the_chat_before_this_one_oldest_first() {
        let conn = db();
        answered(&conn, "t1", "j1", "what is the date?", "It is the 3rd.", 0);
        answered(&conn, "t1", "j2", "and tomorrow?", "The 4th.", 10);
        send(&conn, "t1", "j3", "and the day after?", at(20)).unwrap();
        assert_eq!(
            history(&conn, "t1", "j3").unwrap(),
            vec![
                done("what is the date?", "It is the 3rd."),
                done("and tomorrow?", "The 4th."),
            ]
        );
    }

    fn done(user: &str, answer: &str) -> HistoryTurn {
        HistoryTurn {
            user: user.into(),
            typed: Some(true),
            answer: answer.into(),
            ending: Some("done".into()),
            steps: Vec::new(),
        }
    }

    #[test]
    fn an_earlier_job_is_told_with_how_it_ended() {
        for (st, ending) in [
            (status::ERROR, "failed"),
            (status::CANCELLED, "stopped"),
            (status::DECLINED, "declined"),
        ] {
            let conn = db();
            start(&conn, "t1", "j1", "first", at(0)).unwrap();
            finish(&conn, "j1", st, None);
            jobs::end(&conn, "j1", "The page didn't load.", at(1)).unwrap();
            // "j9" is no job: every job of the chat counts as earlier.
            let h = history(&conn, "t1", "j9").unwrap();
            assert_eq!(
                (h[0].answer.as_str(), h[0].ending.as_deref()),
                ("The page didn't load.", Some(ending)),
                "{st}"
            );
        }
        for st in [status::RUNNING, status::QUEUED] {
            let conn = db();
            start(&conn, "t1", "j1", "first", at(0)).unwrap();
            finish(&conn, "j1", st, Some("not ended"));
            assert!(history(&conn, "t1", "j9").unwrap().is_empty(), "{st}");
        }
    }

    #[test]
    fn only_the_users_own_words_are_typed() {
        let conn = db();
        for (n, source) in ["typed", "voice", "schedule", "block"].iter().enumerate() {
            let job = format!("j{n}");
            answered(&conn, "t1", &job, source, "ok", n as i64);
            conn.execute(
                "UPDATE agent_jobs SET source = ?2 WHERE id = ?1",
                rusqlite::params![job, source],
            )
            .unwrap();
        }
        let typed: Vec<Option<bool>> = history(&conn, "t1", "j9")
            .unwrap()
            .iter()
            .map(|t| t.typed)
            .collect();
        assert_eq!(typed, [Some(true), Some(true), Some(false), Some(false)]);
    }

    fn add_step(conn: &Connection, job: &str, kind: &str, title: &str, status: &str) {
        let step = StepIn {
            kind: kind.into(),
            title: title.into(),
            input: Some(format!("in {title}")),
            result_full: Some(format!("out {title}")),
            status: Some(status.into()),
            ..Default::default()
        };
        steps::add(conn, job, &step, t0()).unwrap();
    }

    #[test]
    fn the_job_being_answered_brings_its_steps_and_older_ones_only_what_was_declined() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        add_step(&conn, "j1", "tool", "Opened the shop", "ok");
        add_step(&conn, "j1", "approval", "Send the form", "denied");
        send(&conn, "t1", "j2", "second", at(10)).unwrap();
        add_step(&conn, "j2", "reasoning", "Thinking", "ok");
        add_step(&conn, "j2", "text", "I'll press Download", "ok");
        add_step(&conn, "j2", "tool", "Pressed Download", "error");
        add_step(&conn, "j2", "route", "Model", "info");
        finish(&conn, "j2", status::ERROR, None);
        let h = history(&conn, "t1", "j9").unwrap();
        let titles =
            |n: usize| -> Vec<&str> { h[n].steps.iter().map(|s| s.title.as_str()).collect() };
        assert_eq!(titles(0), ["Send the form"]);
        assert_eq!(h[0].steps[0].status, "denied");
        assert_eq!(titles(1), ["I'll press Download", "Pressed Download"]);
        assert_eq!(
            h[1].steps[1],
            HistoryStep {
                kind: "tool".into(),
                title: "Pressed Download".into(),
                status: "error".into(),
                input: Some("in Pressed Download".into()),
                result: Some("out Pressed Download".into()),
            }
        );
    }

    // ---- CL-3 replying to a job

    #[test]
    fn a_reply_to_a_job_without_a_chat_makes_one_holding_both() {
        let conn = db();
        jobs::create(&conn, "j1", "find the price list\nplease", at(0)).unwrap();
        finish(&conn, "j1", status::ERROR, None);
        let t = reply(&conn, "j1", "c9", "j2", "try the other page", at(10)).unwrap();
        assert_eq!(t, "c9");
        assert_eq!(thread_of(&conn, "j1").as_deref(), Some("c9"));
        assert_eq!(thread_of(&conn, "j2").as_deref(), Some("c9"));
        let v = get(&conn, "c9").unwrap().unwrap();
        assert_eq!(v.thread.title, "find the price list");
        let jobs: Vec<&str> = v.messages.iter().map(|m| m.job.as_str()).collect();
        assert_eq!(jobs, ["j1", "j2"]);
    }

    #[test]
    fn a_reply_in_a_chat_goes_to_that_chat() {
        let conn = db();
        answered(&conn, "t1", "j1", "first", "ok", 0);
        assert_eq!(
            reply(&conn, "j1", "unused", "j2", "more", at(10)),
            Ok("t1".into())
        );
        assert_eq!(thread_of(&conn, "j2").as_deref(), Some("t1"));
        assert_eq!(count(&conn, "agent_threads"), 1);
    }

    #[test]
    fn a_reply_is_refused_in_flight_older_deleted_or_unknown_and_writes_nothing() {
        let conn = db();
        let no = |job: &str, why: ThreadError| {
            let before = (count(&conn, "agent_jobs"), count(&conn, "agent_threads"));
            assert_eq!(
                reply(&conn, job, "c9", "new", "hi", at(50)),
                Err(why),
                "{job}"
            );
            assert_eq!(
                (count(&conn, "agent_jobs"), count(&conn, "agent_threads")),
                before
            );
        };
        no("nope", ThreadError::Missing);
        jobs::create(&conn, "q", "still queued", at(0)).unwrap();
        no("q", ThreadError::Busy);
        answered(&conn, "t1", "j1", "first", "ok", 1);
        answered(&conn, "t1", "j2", "second", "ok", 2);
        no("j1", ThreadError::Past);
        mark_deleted(&conn, "t1", at(3)).unwrap();
        no("j2", ThreadError::Missing);
    }

    #[test]
    fn history_never_holds_another_chats_turns_or_a_job_after_this_one() {
        let conn = db();
        answered(&conn, "t1", "j1", "mine", "my answer", 0);
        answered(&conn, "t2", "j2", "theirs", "their answer", 5);
        send(&conn, "t1", "j3", "next", at(10)).unwrap();
        finish(&conn, "j3", status::DONE, Some("later answer"));
        send(&conn, "t1", "j4", "after", at(20)).unwrap();
        let h = history(&conn, "t1", "j3").unwrap();
        assert_eq!(h, vec![done("mine", "my answer")]);
    }

    #[test]
    fn history_leaves_out_a_turn_whose_answer_is_gone() {
        let conn = db();
        answered(&conn, "t1", "j1", "kept", "fine", 0);
        // Done, but no answer step was stored.
        start_follow_up_without_answer(&conn);
        send(&conn, "t1", "j3", "next", at(30)).unwrap();
        let h = history(&conn, "t1", "j3").unwrap();
        assert_eq!(h.len(), 1, "{h:?}");
        assert_eq!(h[0].user, "kept");
    }

    fn start_follow_up_without_answer(conn: &Connection) {
        send(conn, "t1", "j2", "no answer stored", at(10)).unwrap();
        finish(conn, "j2", status::DONE, None);
    }

    #[test]
    fn history_leaves_out_an_answer_dropped_for_size() {
        let conn = db();
        answered(&conn, "t1", "j1", "big", steps::DROPPED_ALL, 0);
        send(&conn, "t1", "j2", "next", at(10)).unwrap();
        assert!(history(&conn, "t1", "j2").unwrap().is_empty());
    }

    #[test]
    fn history_takes_the_full_answer_not_its_headline() {
        let conn = db();
        let full = "line one\nline two\nline three";
        answered(&conn, "t1", "j1", "q", full, 0);
        jobs::end(&conn, "j1", full, at(1)).unwrap();
        send(&conn, "t1", "j2", "next", at(10)).unwrap();
        assert_eq!(history(&conn, "t1", "j2").unwrap()[0].answer, full);
    }
}
