//! Approval requests in SQLite (defer-first, option A). A request waits until the user answers:
//! it never times out into a no. One request per job is shown at a time; later ones are held.
//! A yes is used once: the call it approved must match the stored tool, job and input.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::ipc::agent::{ElementInfo, PageInfo, RequestRow};

/// A request is listed as stale after a day open. It stays pending.
pub const STALE_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

/// An `approval_request` from the sidecar. `id` is the SDK's `tool_use_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRequest {
    pub id: String,
    pub job: String,
    pub tool: String,
    pub input: Value,
    pub summary: String,
    /// The whole action, escaped (t8-vf-90); the panel shows it in full before Allow.
    pub detail: Option<String>,
    /// t6-26 G12: the element a browser action targets, and whether it is unknown.
    pub element: Option<ElementInfo>,
    pub element_unknown: bool,
    /// t6-26 G12: the page it is on.
    pub page: Option<PageInfo>,
    /// t6-26 G12: it could send, pay, post or delete, or its element is unknown.
    pub risky: bool,
    /// t6-27 G15: "script" for a page script, and its code.
    pub action: Option<String>,
    pub code: Option<String>,
    /// t6-32 (decision 71): the class of action that made it ask.
    pub rule: Option<String>,
}

/// What `open` did with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// New and shown on the badge.
    Shown,
    /// New, but its job already has one shown; it shows when that one is answered.
    Held,
    /// Seen before (a resumed session re-sends it). `answered` is the stored answer, if any.
    Duplicate { answered: Option<bool> },
}

/// What `answer` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    pub job: String,
    /// The job's next held request, now shown.
    pub next_shown: Option<String>,
}

/// Canonical JSON (object keys sorted at every level), so the same input always hashes the same.
pub fn canonical(v: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                let mut m = serde_json::Map::new();
                for k in keys {
                    m.insert(k.clone(), sorted(&o[k]));
                }
                Value::Object(m)
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    // serde_json keeps insertion order when `preserve_order` is on and sorts otherwise; inserting
    // sorted gives the same text either way.
    serde_json::to_string(&sorted(v)).expect("a JSON value serializes")
}

/// SHA-256 of `canonical(v)`, in hex.
pub fn input_hash(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(canonical(v).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn ms(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

pub(crate) fn rfc3339(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339()
}

/// The shown request of a job: its oldest unanswered one.
fn shown_for_job(conn: &Connection, job: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT id FROM approvals WHERE job = ?1 AND answered_at IS NULL
         ORDER BY created_at, rowid LIMIT 1",
        [job],
        |r| r.get(0),
    )
    .optional()
}

pub fn open(conn: &Connection, req: &NewRequest, now: DateTime<Utc>) -> anyhow::Result<Opened> {
    let seen: Option<Option<bool>> = conn
        .query_row(
            "SELECT allow FROM approvals WHERE id = ?1",
            [&req.id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(answered) = seen {
        return Ok(Opened::Duplicate { answered });
    }
    let held = shown_for_job(conn, &req.job)?.is_some();
    conn.execute(
        "INSERT INTO approvals (id, job, tool, input_json, input_hash, summary, created_at, detail,
             element_json, element_unknown, page_json, risky, action, code, rule)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        rusqlite::params![
            req.id,
            req.job,
            req.tool,
            canonical(&req.input),
            input_hash(&req.input),
            req.summary,
            ms(now),
            req.detail,
            req.element
                .as_ref()
                .and_then(|e| serde_json::to_string(e).ok()),
            req.element_unknown,
            req.page
                .as_ref()
                .and_then(|p| serde_json::to_string(p).ok()),
            req.risky,
            req.action,
            req.code,
            req.rule
        ],
    )?;
    Ok(if held { Opened::Held } else { Opened::Shown })
}

/// Records the user's answer. Fails if the request is unknown, already answered, or still held.
pub fn answer(
    conn: &Connection,
    id: &str,
    allow: bool,
    now: DateTime<Utc>,
) -> anyhow::Result<Answered> {
    let job: Option<String> = conn
        .query_row(
            "SELECT job FROM approvals WHERE id = ?1 AND answered_at IS NULL",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let job = job.ok_or_else(|| anyhow::anyhow!("no open request {id}"))?;
    anyhow::ensure!(
        shown_for_job(conn, &job)?.as_deref() == Some(id),
        "request {id} is waiting behind another request of its job"
    );
    conn.execute(
        "UPDATE approvals SET answered_at = ?2, allow = ?3 WHERE id = ?1",
        rusqlite::params![id, ms(now), allow],
    )?;
    let next_shown = shown_for_job(conn, &job)?;
    Ok(Answered { job, next_shown })
}

/// The shown, unanswered requests, oldest first, stale ones marked.
pub fn pending(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<Vec<RequestRow>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.job, a.tool, a.summary, a.created_at, a.detail, a.element_json,
                a.element_unknown, a.page_json, a.risky, a.action, a.code, a.rule, a.input_json FROM approvals a
         WHERE a.answered_at IS NULL AND a.id = (
             SELECT b.id FROM approvals b WHERE b.job = a.job AND b.answered_at IS NULL
             ORDER BY b.created_at, b.rowid LIMIT 1)
         ORDER BY a.created_at, a.rowid",
    )?;
    let rows = stmt.query_map([], |r| {
        let created: i64 = r.get(4)?;
        let tool: String = r.get(2)?;
        let input: String = r.get(13)?;
        Ok(RequestRow {
            id: r.get(0)?,
            job: r.get(1)?,
            save: super::save::save_info(&tool, &input),
            tool,
            summary: r.get(3)?,
            created_at: rfc3339(created),
            stale: ms(now) - created > STALE_AFTER_MS,
            detail: r.get(5)?,
            element: r
                .get::<_, Option<String>>(6)?
                .and_then(|j| serde_json::from_str(&j).ok()),
            element_unknown: r.get(7)?,
            page: r
                .get::<_, Option<String>>(8)?
                .and_then(|j| serde_json::from_str(&j).ok()),
            risky: r.get(9)?,
            action: r.get(10)?,
            code: r.get(11)?,
            rule: r.get(12)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The badge number: shown, unanswered requests (one per job at most).
pub fn badge(conn: &Connection) -> anyhow::Result<u32> {
    Ok(conn.query_row(
        "SELECT count(DISTINCT job) FROM approvals WHERE answered_at IS NULL",
        [],
        |r| r.get(0),
    )?)
}

/// Ids of shown requests open for over a day.
pub fn stale(conn: &Connection, now: DateTime<Utc>) -> anyhow::Result<Vec<String>> {
    Ok(pending(conn, now)?
        .into_iter()
        .filter(|r| r.stale)
        .map(|r| r.id)
        .collect())
}

/// An answered-yes, unused request of this job, as (tool, input_json, input_hash).
fn approved(
    conn: &Connection,
    id: &str,
    job: &str,
) -> anyhow::Result<Option<(String, String, String)>> {
    Ok(conn
        .query_row(
            "SELECT tool, input_json, input_hash FROM approvals
             WHERE id = ?1 AND job = ?2 AND allow = 1 AND used_at IS NULL",
            [id, job],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// A whisper tool's name as the sidecar calls it, against the SDK's full MCP name.
fn same_tool(stored: &str, call: &str) -> bool {
    stored == call || stored.strip_prefix("mcp__whisper__") == Some(call)
}

fn mark_used(conn: &Connection, id: &str, now: DateTime<Utc>) -> anyhow::Result<bool> {
    // Only one caller can win the yes, even if two calls race.
    Ok(conn.execute(
        "UPDATE approvals SET used_at = ?2 WHERE id = ?1 AND used_at IS NULL",
        rusqlite::params![id, ms(now)],
    )? == 1)
}

/// Uses the yes for a gated whisper tool call: the request must be answered yes, unused, for this
/// job, for this tool (`write_note` or `mcp__whisper__write_note`), with the same input.
pub fn consume_tool(
    conn: &Connection,
    request_id: &str,
    job: &str,
    tool: &str,
    input: &Value,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    match approved(conn, request_id, job)? {
        Some((stored, _, hash)) if same_tool(&stored, tool) && hash == input_hash(input) => {
            mark_used(conn, request_id, now)
        }
        _ => Ok(false),
    }
}

/// Uses the yes for a gated dashboard op (`update_block` or `remove_block`) on `block_id`.
pub fn consume_op(
    conn: &Connection,
    request_id: &str,
    job: &str,
    op: &str,
    block_id: i64,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    consume_change(conn, request_id, job, op, block_id, &Value::Null, now)
}

/// vb-hunt-a-M6: as `consume_op`, and the change must be the one the user saw: each field of
/// `change` (an object, e.g. `{"fields": ...}` for update_block) equals the approved input's.
pub fn consume_change(
    conn: &Connection,
    request_id: &str,
    job: &str,
    op: &str,
    block_id: i64,
    change: &Value,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    match approved(conn, request_id, job)? {
        Some((stored, input, _)) if same_tool(&stored, op) => {
            let input: Value = serde_json::from_str(&input)?;
            let same = change
                .as_object()
                .is_none_or(|c| c.iter().all(|(k, v)| &input[k] == v));
            if input["block_id"].as_i64() == Some(block_id) && same {
                mark_used(conn, request_id, now)
            } else {
                Ok(false)
            }
        }
        _ => Ok(false),
    }
}

/// Uses an approved `add_block` request (decision 14: an actions block) for exactly this block:
/// the same job, the same type and the same fields the user saw. Once.
pub fn consume_add(
    conn: &Connection,
    request_id: &str,
    job: &str,
    block_type: &str,
    fields: &Value,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    match approved(conn, request_id, job)? {
        Some((stored, input, _)) if same_tool(&stored, "add_block") => {
            let input: Value = serde_json::from_str(&input)?;
            if input["block_type"].as_str() == Some(block_type) && &input["fields"] == fields {
                mark_used(conn, request_id, now)
            } else {
                Ok(false)
            }
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Duration;
    use serde_json::json;

    pub(crate) fn db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::store::migrations::apply_all(&mut conn).unwrap();
        conn
    }

    pub(crate) fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-29T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    pub(crate) fn req(id: &str, job: &str, tool: &str, input: Value) -> NewRequest {
        NewRequest {
            detail: None,
            element: None,
            element_unknown: false,
            page: None,
            risky: false,
            action: None,
            code: None,
            rule: None,
            id: id.into(),
            job: job.into(),
            tool: tool.into(),
            input,
            summary: format!("{tool} {id}"),
        }
    }

    #[test]
    fn canonical_sorts_keys_at_every_level() {
        let a = json!({"b": 1, "a": {"y": [1, {"d": 2, "c": 3}], "x": null}});
        assert_eq!(
            canonical(&a),
            r#"{"a":{"x":null,"y":[1,{"c":3,"d":2}]},"b":1}"#
        );
        let b: Value =
            serde_json::from_str(r#"{"a":{"x":null,"y":[1,{"d":2,"c":3}]},"b":1}"#).unwrap();
        assert_eq!(input_hash(&a), input_hash(&b));
        assert_ne!(input_hash(&a), input_hash(&json!({"b": 2})));
        assert_eq!(input_hash(&a).len(), 64);
    }

    #[test]
    fn request_lights_badge() {
        let conn = db();
        assert_eq!(badge(&conn).unwrap(), 0);
        let r = req(
            "toolu_1",
            "j1",
            "mcp__browseros__click",
            json!({"uid": "4"}),
        );
        assert_eq!(open(&conn, &r, t0()).unwrap(), Opened::Shown);
        assert_eq!(badge(&conn).unwrap(), 1);
        let rows = pending(&conn, t0()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "toolu_1");
        assert_eq!(rows[0].job, "j1");
        assert_eq!(rows[0].summary, "mcp__browseros__click toolu_1");
        assert!(!rows[0].stale);
        let a = answer(&conn, "toolu_1", true, t0()).unwrap();
        assert_eq!(a.job, "j1");
        assert_eq!(badge(&conn).unwrap(), 0);
        assert!(pending(&conn, t0()).unwrap().is_empty());
    }

    #[test]
    fn duplicate_is_dropped_and_reports_the_answer() {
        let conn = db();
        let r = req("toolu_1", "j1", "mcp__browseros__click", json!({}));
        open(&conn, &r, t0()).unwrap();
        assert_eq!(
            open(&conn, &r, t0()).unwrap(),
            Opened::Duplicate { answered: None }
        );
        assert_eq!(badge(&conn).unwrap(), 1);
        answer(&conn, "toolu_1", false, t0()).unwrap();
        assert_eq!(
            open(&conn, &r, t0()).unwrap(),
            Opened::Duplicate {
                answered: Some(false)
            }
        );
        assert_eq!(badge(&conn).unwrap(), 0);
    }

    #[test]
    fn answering_twice_or_unknown_fails() {
        let conn = db();
        assert!(answer(&conn, "nope", true, t0()).is_err());
        open(&conn, &req("toolu_1", "j1", "x", json!({})), t0()).unwrap();
        answer(&conn, "toolu_1", true, t0()).unwrap();
        assert!(answer(&conn, "toolu_1", false, t0()).is_err());
    }

    #[test]
    fn one_pending_per_job() {
        let conn = db();
        assert_eq!(
            open(&conn, &req("a", "j1", "x", json!({})), t0()).unwrap(),
            Opened::Shown
        );
        assert_eq!(
            open(
                &conn,
                &req("b", "j1", "x", json!({})),
                t0() + Duration::seconds(1)
            )
            .unwrap(),
            Opened::Held
        );
        // Another job's request still shows.
        assert_eq!(
            open(&conn, &req("c", "j2", "x", json!({})), t0()).unwrap(),
            Opened::Shown
        );
        assert_eq!(badge(&conn).unwrap(), 2);
        let ids: Vec<String> = pending(&conn, t0())
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert!(
            ids.contains(&"a".to_string()) && ids.contains(&"c".to_string()),
            "{ids:?}"
        );
        let a = answer(&conn, "a", true, t0()).unwrap();
        assert_eq!(a.next_shown.as_deref(), Some("b"));
        assert_eq!(badge(&conn).unwrap(), 2);
        // A held request can't be answered before it shows.
        open(
            &conn,
            &req("d", "j2", "x", json!({})),
            t0() + Duration::seconds(2),
        )
        .unwrap();
        assert!(answer(&conn, "d", true, t0()).is_err());
    }

    #[test]
    fn stale_after_a_day_still_pending() {
        let conn = db();
        open(&conn, &req("a", "j1", "x", json!({})), t0()).unwrap();
        let later = t0() + Duration::hours(25);
        assert_eq!(stale(&conn, later).unwrap(), vec!["a".to_string()]);
        assert!(stale(&conn, t0() + Duration::hours(23)).unwrap().is_empty());
        let rows = pending(&conn, later).unwrap();
        assert!(rows[0].stale);
        assert_eq!(badge(&conn).unwrap(), 1, "stale is never denied");
        assert_eq!(rows[0].created_at, "2026-11-29T12:00:00+00:00");
    }

    #[test]
    fn request_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            crate::store::migrations::apply_all(&mut conn).unwrap();
            open(&conn, &req("toolu_1", "j1", "x", json!({"a": 1})), t0()).unwrap();
        }
        let mut conn = Connection::open(&path).unwrap();
        crate::store::migrations::apply_all(&mut conn).unwrap();
        assert_eq!(pending(&conn, t0()).unwrap()[0].id, "toolu_1");
        assert_eq!(badge(&conn).unwrap(), 1);
    }

    #[test]
    fn local_write_tools_need_a_matching_yes() {
        let conn = db();
        let input = json!({"name": "dentist", "body": "Tuesday 3pm"});
        open(
            &conn,
            &req("w1", "j1", "mcp__whisper__write_note", input.clone()),
            t0(),
        )
        .unwrap();
        // Not answered yet.
        assert!(!consume_tool(&conn, "w1", "j1", "write_note", &input, t0()).unwrap());
        answer(&conn, "w1", true, t0()).unwrap();
        // Wrong input, tool, job or id.
        assert!(!consume_tool(
            &conn,
            "w1",
            "j1",
            "write_note",
            &json!({"name": "dentist", "body": "x"}),
            t0()
        )
        .unwrap());
        assert!(!consume_tool(&conn, "w1", "j1", "delete_note", &input, t0()).unwrap());
        assert!(!consume_tool(&conn, "w1", "j2", "write_note", &input, t0()).unwrap());
        assert!(!consume_tool(&conn, "w9", "j1", "write_note", &input, t0()).unwrap());
        // Same input with keys in another order matches; then the yes is used up.
        let reordered: Value =
            serde_json::from_str(r#"{"body":"Tuesday 3pm","name":"dentist"}"#).unwrap();
        assert!(consume_tool(&conn, "w1", "j1", "write_note", &reordered, t0()).unwrap());
        assert!(!consume_tool(&conn, "w1", "j1", "write_note", &input, t0()).unwrap());
    }

    #[test]
    fn a_no_never_runs() {
        let conn = db();
        let input = json!({"name": "x"});
        open(&conn, &req("d1", "j1", "delete_note", input.clone()), t0()).unwrap();
        answer(&conn, "d1", false, t0()).unwrap();
        assert!(!consume_tool(&conn, "d1", "j1", "delete_note", &input, t0()).unwrap());
    }

    #[test]
    fn gated_ops_need_a_matching_yes() {
        let conn = db();
        open(
            &conn,
            &req(
                "r1",
                "j1",
                "mcp__whisper__remove_block",
                json!({"block_id": 17}),
            ),
            t0(),
        )
        .unwrap();
        answer(&conn, "r1", true, t0()).unwrap();
        assert!(!consume_op(&conn, "r1", "j1", "update_block", 17, t0()).unwrap());
        assert!(!consume_op(&conn, "r1", "j1", "remove_block", 18, t0()).unwrap());
        assert!(!consume_op(&conn, "r1", "j2", "remove_block", 17, t0()).unwrap());
        assert!(consume_op(&conn, "r1", "j1", "remove_block", 17, t0()).unwrap());
        assert!(
            !consume_op(&conn, "r1", "j1", "remove_block", 17, t0()).unwrap(),
            "used once"
        );
    }

    /// t8-vf-90: a 2 kB action's approval keeps its whole detail for the panel.
    #[test]
    fn the_whole_detail_is_kept() {
        let conn = db();
        let detail = format!("{{\"text\":\"{}end\"}}", "write this out ".repeat(140));
        assert!(detail.len() > 2_000);
        let mut r = req(
            "rd",
            "j1",
            "mcp__browseros__fill",
            json!({"page": 1, "element": 7}),
        );
        r.detail = Some(detail.clone());
        open(&conn, &r, t0()).unwrap();
        let rows = pending(&conn, t0()).unwrap();
        assert_eq!(rows[0].detail.as_deref(), Some(detail.as_str()));
    }
}
