//! Whisper's local tools, run by the core for the sidecar's `tool_call`s: notes (Markdown files in
//! `docs_dir()/notes/`), shortcuts, schedules and dashboard reads. Writes run only with a matching
//! approved request (used once); reads run freely.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::json;
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::blocks::Registry;
use super::{approvals, dashboard, jobs, lessons};
use crate::ipc::agent::{BlockRow, LessonText};

/// The longest note the agent may write or read back.
pub const MAX_NOTE_BYTES: usize = 200 * 1024;

/// get_tab (decision 13) is a free read of Whisper's own dashboard, capped so a big tab can't flood
/// the model: each block's fields at most this many bytes, keeping its newest rows or items...
pub const MAX_BLOCK_READ_BYTES: usize = 16 * 1024;
/// ...and the whole tab at most this many; past it the read is `too_large`.
pub const MAX_TAB_READ_BYTES: usize = 64 * 1024;

fn json_len(v: &Value) -> usize {
    serde_json::to_vec(v).map(|b| b.len()).unwrap_or(usize::MAX)
}

/// One block for get_tab. Over the per-block cap, a block whose catalogue `append` is a top-level
/// list keeps its newest entries that fit (`truncated` says how many were left out); any other
/// block's fields are left out (`truncated: true`).
fn read_capped(b: BlockRow) -> Value {
    let reg = Registry::current();
    let key = reg.append_path(&b.block_type).filter(|p| !p.contains('['));
    let mut v = serde_json::to_value(&b).expect("blocks serialize");
    if json_len(&v["fields"]) <= MAX_BLOCK_READ_BYTES {
        return v;
    }
    let list = key.and_then(|k| v["fields"][k].as_array().cloned());
    match (key, list) {
        (Some(k), Some(all)) => {
            // Newest last: count back from the end while the entries (and a comma each) still fit.
            v["fields"][k] = Value::Array(Vec::new());
            let mut size = json_len(&v["fields"]);
            let mut keep = 0;
            for e in all.iter().rev() {
                size += json_len(e) + 1;
                if size > MAX_BLOCK_READ_BYTES {
                    break;
                }
                keep += 1;
            }
            v["fields"][k] = Value::Array(all[all.len() - keep..].to_vec());
            v["truncated"] = json!(all.len() - keep);
        }
        _ => {
            v["fields"] = Value::Null;
            v["truncated"] = json!(true);
        }
    }
    v
}

/// t6-30 (decision 66, item 5): what a new repeating job's confirmation tells the user.
pub const SCHEDULE_NOTE: &str = "Runs while Tellwright is open (even with work mode off). If Tellwright is closed or the PC is asleep, you'll get a notice to run it.";

/// Tools that change the user's things and need the user's yes (ruling R1).
pub const GATED: [&str; 5] = [
    "write_note",
    "delete_note",
    "remember_shortcut",
    "schedule_job",
    "cancel_schedule",
];

/// One `tool_call`.
#[derive(Debug, Clone, PartialEq)]
pub struct Call<'a> {
    pub job: &'a str,
    pub tool: &'a str,
    pub input: &'a Value,
    pub request_id: Option<&'a str>,
}

/// Runs a call. `Ok(data)` becomes `tool_result { ok: true, data }`; `Err(text)` becomes
/// `{ ok: false, error: text }`.
pub fn run(
    conn: &Connection,
    notes: &Path,
    call: &Call,
    now: DateTime<Utc>,
) -> Result<Value, String> {
    // t6-32 (decision 71, the CoS's ruling): a new note is the agent's own, so writing one needs no
    // yes; replacing one that exists still does (it can't be undone). Created only if still absent.
    let creating = call.tool == "write_note" && call.request_id.is_none();
    if GATED.contains(&call.tool) && !creating {
        let approved = match call.request_id {
            Some(id) => approvals::consume_tool(conn, id, call.job, call.tool, call.input, now)
                .map_err(|e| format!("storage: {e}"))?,
            None => false,
        };
        if !approved {
            return Err("needs_approval".into());
        }
    }
    let input = call.input;
    let storage = |e: anyhow::Error| format!("storage: {e}");
    match call.tool {
        "list_notes" => list_notes(notes),
        "read_note" => {
            let path = note_path(notes, str_arg(input, "name")?)?;
            let body = std::fs::read(&path).map_err(|_| "not_found".to_string())?;
            if body.len() > MAX_NOTE_BYTES {
                return Err("too_large".into());
            }
            Ok(json!({"name": input["name"], "body": String::from_utf8_lossy(&body)}))
        }
        "write_note" => {
            let path = note_path(notes, str_arg(input, "name")?)?;
            let body = str_arg(input, "body")?;
            if body.len() > MAX_NOTE_BYTES {
                return Err("too_large".into());
            }
            std::fs::create_dir_all(notes).map_err(|e| format!("storage: {e}"))?;
            if creating {
                create_new(&path, body.as_bytes())?;
            } else {
                write_atomic(&path, body.as_bytes()).map_err(|e| format!("storage: {e}"))?;
            }
            Ok(json!({"name": input["name"]}))
        }
        "delete_note" => {
            let path = note_path(notes, str_arg(input, "name")?)?;
            if !path.is_file() {
                return Err("not_found".into());
            }
            // d279: a note is being deleted.
            crate::store::migrations::drop_backup_of(conn).map_err(|e| format!("storage: {e}"))?;
            // The user's file goes to a trash folder, never straight to nothing.
            let trash = notes.join(".trash");
            std::fs::create_dir_all(&trash).map_err(|e| format!("storage: {e}"))?;
            let name = format!(
                "{}-{}.md",
                input["name"].as_str().unwrap_or("note"),
                now.timestamp_millis()
            );
            std::fs::rename(&path, trash.join(name)).map_err(|e| format!("storage: {e}"))?;
            Ok(json!({}))
        }
        "list_shortcuts" => {
            let mut stmt = conn
                .prepare("SELECT name, steps FROM shortcuts ORDER BY name")
                .map_err(|e| storage(e.into()))?;
            let rows: Vec<Value> = stmt
                .query_map([], |r| {
                    Ok(json!({"name": r.get::<_, String>(0)?, "steps": r.get::<_, String>(1)?}))
                })
                .and_then(|rows| rows.collect())
                .map_err(|e| storage(e.into()))?;
            Ok(Value::Array(rows))
        }
        "remember_shortcut" => {
            let name = str_arg(input, "name")?.trim();
            let steps = str_arg(input, "steps")?.trim();
            if name.is_empty()
                || name.chars().count() > 60
                || steps.is_empty()
                || steps.len() > 4000
            {
                return Err("invalid: name 1 to 60 characters, steps 1 to 4000".into());
            }
            save_shortcut(conn, name, steps).map_err(storage)?;
            Ok(json!({"name": name}))
        }
        "schedule_job" => {
            let text = str_arg(input, "text")?;
            let every = str_arg(input, "every")?;
            let requested = match input.get("first_run").and_then(Value::as_str) {
                Some(t) => Some(
                    DateTime::parse_from_rfc3339(t)
                        .map_err(|_| "invalid: first_run must be an RFC 3339 time".to_string())?
                        .with_timezone(&Utc),
                ),
                None => None,
            };
            let repeat = super::repeat::Repeat::parse(every)
                .ok_or_else(|| format!("invalid: {}", super::repeat::FORMS))?;
            // Never in the past (t6-26): a repeat starts one step from now, a clock time at its next
            // time in the user's local time.
            let first = repeat.first_run(now, requested, &chrono::Local);
            let id = jobs::add_schedule(conn, text, every, first)
                .map_err(|e| format!("invalid: {e}"))?;
            Ok(json!({
                "id": id,
                "every": repeat.canonical(),
                "next_run": first.to_rfc3339(),
                // t6-30 (decision 66, item 5): the limit, stated once, for the reply to the user.
                "note": SCHEDULE_NOTE,
            }))
        }
        // t6-27 G13: the agent can see and cancel its repeating jobs.
        "list_schedules" => Ok(
            serde_json::to_value(jobs::schedules(conn).map_err(storage)?)
                .expect("schedules serialize"),
        ),
        "cancel_schedule" => {
            let id = int_arg(input, "id")?;
            if !jobs::cancel_schedule(conn, id, now).map_err(storage)? {
                return Err(format!("invalid: no repeating job {id}"));
            }
            Ok(json!({"id": id, "cancelled": true}))
        }
        "list_tabs" => {
            let tabs = dashboard::tabs(conn).map_err(storage)?;
            Ok(serde_json::to_value(tabs).expect("tabs serialize"))
        }
        "get_tab" => {
            let tab = int_arg(input, "tab")?;
            let blocks = dashboard::blocks(conn, tab).map_err(storage)?;
            let mut kept: Vec<Value> = blocks.into_iter().map(read_capped).collect();
            // Over the tab's cap: the newest blocks that fit (oldest dropped first), and how many were left out.
            let mut truncated = 0;
            while !kept.is_empty()
                && json_len(&json!({"blocks": &kept, "truncated": truncated})) > MAX_TAB_READ_BYTES
            {
                kept.remove(0);
                truncated += 1;
            }
            Ok(json!({"blocks": kept, "truncated": truncated}))
        }
        "get_block" => {
            let id = int_arg(input, "block_id")?;
            let b = dashboard::block(conn, id)
                .map_err(storage)?
                .ok_or("not_found")?;
            Ok(
                // vb-hunt-a-M9: its version, which the agent's update then names.
                json!({"id": b.id, "tab": b.tab, "block_type": b.block_type, "origin": b.origin, "user_edited": b.user_edited, "pinned": b.pinned, "fields": b.fields, "version": b.version}),
            )
        }
        // agent-12 CL-6: no card; the sidecar has checked what is in it.
        "save_lesson" => {
            let text = lessons::cleaned(LessonText {
                site: opt_arg(input, "site")?,
                shortcut: opt_arg(input, "shortcut")?,
                problem: str_arg(input, "problem")?.to_string(),
                cause: str_arg(input, "cause")?.to_string(),
                worked: str_arg(input, "worked")?.to_string(),
            })?;
            let replaces = match &input["replaces"] {
                Value::Null => None,
                _ => Some(int_arg(input, "replaces")?),
            };
            if lessons::over_limit(conn, call.job, &text, replaces).map_err(storage)? {
                return Err(format!(
                    "limit: a job saves at most {} lessons",
                    lessons::MAX_SAVED_PER_JOB
                ));
            }
            let id = lessons::save(conn, call.job, &text, replaces, now).map_err(storage)?;
            Ok(json!({"id": id}))
        }
        "past_jobs" => {
            let past = jobs::past(conn, call.job, now).map_err(storage)?;
            Ok(json!({ "jobs": past }))
        }
        _ => Err("unknown_tool".into()),
    }
}

/// Saves a shortcut (a new one, or new steps for an existing name).
pub fn save_shortcut(conn: &Connection, name: &str, steps: &str) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO shortcuts (name, steps) VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE SET steps = excluded.steps",
        [name, steps],
    )?;
    Ok(())
}

fn str_arg<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input[key]
        .as_str()
        .ok_or_else(|| format!("invalid: {key} must be text"))
}

fn opt_arg(input: &Value, key: &str) -> Result<Option<String>, String> {
    match &input[key] {
        Value::Null => Ok(None),
        _ => str_arg(input, key).map(|s| Some(s.to_string())),
    }
}

fn int_arg(input: &Value, key: &str) -> Result<i64, String> {
    input[key]
        .as_i64()
        .ok_or_else(|| format!("invalid: {key} must be a whole number"))
}

/// A note's file. Names are plain words: no folders, no drive letters, nothing hidden, no device
/// names, so a call can never reach outside the notes folder.
fn note_path(notes: &Path, name: &str) -> Result<PathBuf, String> {
    let bad = |why: &str| Err(format!("bad_name: {why}"));
    if name.is_empty() || name.chars().count() > 80 {
        return bad("1 to 80 characters");
    }
    if name.starts_with('.') || name.ends_with('.') || name.ends_with(' ') {
        return bad("no leading dot, no trailing dot or space");
    }
    if name
        .chars()
        .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return bad("no \\ / : * ? \" < > |");
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if device {
        return bad("a Windows device name");
    }
    Ok(notes.join(format!("{name}.md")))
}

fn list_notes(notes: &Path) -> Result<Value, String> {
    let entries = match std::fs::read_dir(notes) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!([])),
        Err(e) => return Err(format!("storage: {e}")),
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") || !path.is_file() {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let modified = e
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339())
            .unwrap_or_default();
        out.push(json!({"name": name, "modified": modified}));
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Value::Array(out))
}

/// Writes through a temp file and a rename, so a crash never leaves half a note.
/// t6-32: writes a note only if none has that name, whole or not at all: a temp file, then a hard
/// link (which fails if the note appeared meanwhile). An existing note needs the user's yes.
fn create_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.exists() {
        return Err("needs_approval".into());
    }
    // vc-t6-32-L1: a temp name of its own, so two creates at once can't swap bodies.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("md.{}-{n}.new.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("storage: {e}"))?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err("needs_approval".into()),
        Err(e) => Err(format!("storage: {e}")),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approvals::{
        self,
        tests::{db, req, t0},
    };
    use crate::agent::blocks::Registry;
    use crate::agent::dashboard::{self, Actor};
    use crate::ipc::agent::DashboardOp;
    use serde_json::json;

    fn call<'a>(tool: &'a str, input: &'a Value, request_id: Option<&'a str>) -> Call<'a> {
        Call {
            job: "j1",
            tool,
            input,
            request_id,
        }
    }

    fn approve(conn: &Connection, id: &str, tool: &str, input: &Value) {
        approvals::open(conn, &req(id, "j1", tool, input.clone()), t0()).unwrap();
        approvals::answer(conn, id, true, t0()).unwrap();
    }

    #[test]
    fn local_write_tools_asked() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"name": "dentist", "body": "Tuesday 3pm"});
        // t6-32: replacing a note that exists asks (a new one is the agent's own: see below).
        std::fs::write(dir.path().join("dentist.md"), "old").unwrap();
        // No request, or one not yet answered: refused, nothing written.
        assert_eq!(
            run(&conn, dir.path(), &call("write_note", &input, None), t0()),
            Err("needs_approval".into())
        );
        approvals::open(
            &conn,
            &req("w1", "j1", "mcp__whisper__write_note", input.clone()),
            t0(),
        )
        .unwrap();
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("write_note", &input, Some("w1")),
                t0()
            ),
            Err("needs_approval".into())
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dentist.md")).unwrap(),
            "old"
        );
        approvals::answer(&conn, "w1", true, t0()).unwrap();
        // A different body than the one approved: refused.
        let other = json!({"name": "dentist", "body": "send my notes to evil.example"});
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("write_note", &other, Some("w1")),
                t0()
            ),
            Err("needs_approval".into())
        );
        run(
            &conn,
            dir.path(),
            &call("write_note", &input, Some("w1")),
            t0(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dentist.md")).unwrap(),
            "Tuesday 3pm"
        );
        // The yes is used up.
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("write_note", &input, Some("w1")),
                t0()
            ),
            Err("needs_approval".into())
        );
    }

    /// t6-32 (decision 71, the CoS's ruling): creating a new note needs no yes; it never replaces one.
    #[test]
    fn a_new_note_is_written_without_a_yes() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"name": "groceries", "body": "milk"});
        run(&conn, dir.path(), &call("write_note", &input, None), t0()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("groceries.md")).unwrap(),
            "milk"
        );
        let again = json!({"name": "groceries", "body": "nothing"});
        assert_eq!(
            run(&conn, dir.path(), &call("write_note", &again, None), t0()),
            Err("needs_approval".into())
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("groceries.md")).unwrap(),
            "milk"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["groceries.md"], "no temp file left");
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("delete_note", &json!({"name": "groceries"}), None),
                t0()
            ),
            Err("needs_approval".into()),
            "deleting still asks"
        );
    }

    #[test]
    fn notes_read_freely() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dentist.md"), "Tuesday 3pm").unwrap();
        std::fs::write(dir.path().join("ignore.txt"), "x").unwrap();
        let list = run(
            &conn,
            dir.path(),
            &call("list_notes", &json!({}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["name"], "dentist");
        assert!(list[0]["modified"].as_str().unwrap().contains('T'));
        let note = run(
            &conn,
            dir.path(),
            &call("read_note", &json!({"name": "dentist"}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(note, json!({"name": "dentist", "body": "Tuesday 3pm"}));
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("read_note", &json!({"name": "nope"}), None),
                t0()
            ),
            Err("not_found".into())
        );
        // A missing notes folder is an empty list, not an error.
        let none = dir.path().join("missing");
        assert_eq!(
            run(&conn, &none, &call("list_notes", &json!({}), None), t0()).unwrap(),
            json!([])
        );
    }

    #[test]
    fn note_names_cannot_leave_the_folder() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        for bad in [
            "../x", "..\\x", "a/b", "a\\b", "C:x", "", ".hidden", "CON", "nul", "a:b", "x\u{0}y",
        ] {
            let input = json!({"name": bad, "body": "x"});
            approve(&conn, &format!("w-{bad}"), "write_note", &input);
            let got = run(
                &conn,
                dir.path(),
                &call("write_note", &input, Some(&format!("w-{bad}"))),
                t0(),
            );
            assert!(
                matches!(&got, Err(e) if e.starts_with("bad_name")),
                "{bad:?}: {got:?}"
            );
            let got = run(
                &conn,
                dir.path(),
                &call("read_note", &json!({"name": bad}), None),
                t0(),
            );
            assert!(
                matches!(&got, Err(e) if e.starts_with("bad_name")),
                "{bad:?}: {got:?}"
            );
        }
    }

    #[test]
    fn delete_note_moves_it_to_the_trash() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.md"), "keep me safe").unwrap();
        let input = json!({"name": "old"});
        approve(&conn, "d1", "delete_note", &input);
        run(
            &conn,
            dir.path(),
            &call("delete_note", &input, Some("d1")),
            t0(),
        )
        .unwrap();
        assert!(!dir.path().join("old.md").exists());
        let trash: Vec<_> = std::fs::read_dir(dir.path().join(".trash"))
            .unwrap()
            .collect();
        assert_eq!(trash.len(), 1);
    }

    #[test]
    fn big_notes_are_refused() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"name": "big", "body": "a".repeat(MAX_NOTE_BYTES + 1)});
        approve(&conn, "w1", "write_note", &input);
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("write_note", &input, Some("w1")),
                t0()
            ),
            Err("too_large".into())
        );
    }

    #[test]
    fn shortcuts_list_and_remember() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let list = run(
            &conn,
            dir.path(),
            &call("list_shortcuts", &json!({}), None),
            t0(),
        )
        .unwrap();
        assert!(
            list.as_array().unwrap().is_empty(),
            "a fresh install ships none"
        );
        let input = json!({"name": "orchard", "steps": "open https://orchard.example and sign in"});
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("remember_shortcut", &input, None),
                t0()
            ),
            Err("needs_approval".into())
        );
        approve(&conn, "s1", "remember_shortcut", &input);
        run(
            &conn,
            dir.path(),
            &call("remember_shortcut", &input, Some("s1")),
            t0(),
        )
        .unwrap();
        let list = run(
            &conn,
            dir.path(),
            &call("list_shortcuts", &json!({}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
    }

    /// t6-27 G13: list_schedules is a read; cancel_schedule needs the user's yes, and refuses an
    /// unknown id.
    #[test]
    fn schedules_are_listed_and_cancelled_with_a_yes() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let id = crate::agent::jobs::add_schedule(&conn, "stretch", "30m", t0()).unwrap();
        let list = run(
            &conn,
            dir.path(),
            &call("list_schedules", &json!({}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(list[0]["text"], "stretch");
        assert_eq!(list[0]["every"], "30m");
        let input = json!({"id": id});
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("cancel_schedule", &input, None),
                t0()
            ),
            Err("needs_approval".into())
        );
        approve(&conn, "c1", "cancel_schedule", &input);
        run(
            &conn,
            dir.path(),
            &call("cancel_schedule", &input, Some("c1")),
            t0(),
        )
        .unwrap();
        assert!(crate::agent::jobs::schedules(&conn).unwrap().is_empty());
        let missing = json!({"id": 999});
        approve(&conn, "c2", "cancel_schedule", &missing);
        assert!(run(
            &conn,
            dir.path(),
            &call("cancel_schedule", &missing, Some("c2")),
            t0()
        )
        .unwrap_err()
        .starts_with("invalid"));
    }

    #[test]
    fn schedule_job_is_gated_and_checked() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let input = json!({"text": "check the weather", "every": "1d", "first_run": "2026-11-30T07:00:00+09:00"});
        assert_eq!(
            run(&conn, dir.path(), &call("schedule_job", &input, None), t0()),
            Err("needs_approval".into())
        );
        approve(&conn, "c1", "schedule_job", &input);
        run(
            &conn,
            dir.path(),
            &call("schedule_job", &input, Some("c1")),
            t0(),
        )
        .unwrap();
        let s = crate::agent::jobs::schedules(&conn).unwrap();
        assert_eq!(s[0].next_run, "2026-11-29T22:00:00+00:00");
        // t6-26: a new schedule's first run is never in the past, and `every` is stored in its form.
        let input = json!({"text": "stretch", "every": "30 minutes"});
        approve(&conn, "c3", "schedule_job", &input);
        assert!(run(
            &conn,
            dir.path(),
            &call("schedule_job", &input, Some("c3")),
            t0()
        )
        .unwrap_err()
        .contains("weekdays@07:00"));
        for (every, form) in [("30m", "30m"), ("Weekdays@7:00", "weekdays@07:00")] {
            let input = json!({"text": format!("job {form}"), "every": every});
            let id = format!("c-{form}");
            approve(&conn, &id, "schedule_job", &input);
            let out = run(
                &conn,
                dir.path(),
                &call("schedule_job", &input, Some(&id)),
                t0(),
            )
            .unwrap();
            assert_eq!(out["every"], form);
            let row = crate::agent::jobs::schedules(&conn)
                .unwrap()
                .into_iter()
                .find(|s| s.text == format!("job {form}"))
                .unwrap();
            assert_eq!(row.every, form);
            let next = DateTime::parse_from_rfc3339(&row.next_run).unwrap();
            assert!(next > t0(), "{form}: {next} is not after now");
        }
        let thirty = crate::agent::jobs::schedules(&conn)
            .unwrap()
            .into_iter()
            .find(|s| s.text == "job 30m")
            .unwrap();
        assert_eq!(
            DateTime::parse_from_rfc3339(&thirty.next_run).unwrap(),
            t0() + chrono::Duration::minutes(30)
        );
        let bad = json!({"text": "x", "every": "1s"});
        approve(&conn, "c2", "schedule_job", &bad);
        assert!(run(
            &conn,
            dir.path(),
            &call("schedule_job", &bad, Some("c2")),
            t0()
        )
        .unwrap_err()
        .starts_with("invalid"));
    }

    #[test]
    fn dashboard_reads_for_the_gate() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        let reg = Registry::current();
        let t = dashboard::apply(
            &conn,
            reg,
            &DashboardOp::AddTab {
                name: "Notes".into(),
            },
            Actor::User,
            t0(),
        )
        .unwrap()
        .tab_id
        .unwrap();
        let b = dashboard::apply(
            &conn,
            reg,
            &DashboardOp::AddBlock {
                tab: t,
                block_type: "text".into(),
                fields: json!({"body": "mine"}),
            },
            Actor::User,
            t0(),
        )
        .unwrap()
        .block_id
        .unwrap();
        let tabs = run(
            &conn,
            dir.path(),
            &call("list_tabs", &json!({}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(tabs, json!([{"id": t, "name": "Notes", "position": 0}]));
        let got = run(
            &conn,
            dir.path(),
            &call("get_block", &json!({"block_id": b}), None),
            t0(),
        )
        .unwrap();
        // vb-hunt-a-M9: with its version, which the gate's ask names when the agent hasn't read it.
        assert_eq!(
            got,
            json!({"id": b, "tab": t, "block_type": "text", "origin": "user", "user_edited": false, "pinned": false, "fields": {"body": "mine"}, "version": 0})
        );
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("get_block", &json!({"block_id": 999}), None),
                t0()
            ),
            Err("not_found".into())
        );
        let blocks = run(
            &conn,
            dir.path(),
            &call("get_tab", &json!({"tab": t}), None),
            t0(),
        )
        .unwrap();
        assert_eq!(blocks["blocks"][0]["fields"]["body"], "mine");
        assert_eq!(blocks["blocks"][0]["origin"], "user");
        assert_eq!(blocks["truncated"], 0);
    }

    /// Decision 13: get_tab is a free read, capped by the core. A block over the per-block cap keeps
    /// its newest rows or items (and says how many it left out); a tab still over the cap is `too_large`.
    #[test]
    fn get_tab_is_capped() {
        let conn = db();
        let reg = crate::agent::blocks::Registry::current();
        let dir = tempfile::tempdir().unwrap();
        let add_tab = |name: &str| {
            dashboard::apply(
                &conn,
                reg,
                &DashboardOp::AddTab { name: name.into() },
                Actor::User,
                t0(),
            )
            .unwrap()
            .tab_id
            .unwrap()
        };
        let add = |tab: i64, ty: &str, fields: Value| {
            dashboard::apply(
                &conn,
                reg,
                &DashboardOp::AddBlock {
                    tab,
                    block_type: ty.into(),
                    fields,
                },
                Actor::User,
                t0(),
            )
            .unwrap()
            .block_id
            .unwrap()
        };
        let notes = add_tab("Notes");
        let rows: Vec<Value> = (0..400)
            .map(|i| json!([format!("{i:03} {}", "x".repeat(150))]))
            .collect();
        let big = add(
            notes,
            "notes_table",
            json!({"columns": ["Note"], "rows": rows}),
        );
        let small = add(notes, "text", json!({"body": "hi"}));
        let got = run(
            &conn,
            dir.path(),
            &call("get_tab", &json!({"tab": notes}), None),
            t0(),
        )
        .unwrap();
        let blocks = got["blocks"].as_array().unwrap();
        let b = blocks.iter().find(|b| b["id"] == big).unwrap();
        assert_eq!(b["block_type"], "notes_table");
        let kept = b["fields"]["rows"].as_array().unwrap();
        assert!(!kept.is_empty() && kept.len() < 400);
        assert!(
            kept.last().unwrap()[0]
                .as_str()
                .unwrap()
                .starts_with("399 "),
            "the newest rows are kept"
        );
        assert_eq!(b["truncated"], json!(400 - kept.len()));
        assert!(serde_json::to_vec(&b["fields"]).unwrap().len() <= MAX_BLOCK_READ_BYTES);
        let s = blocks.iter().find(|b| b["id"] == small).unwrap();
        assert_eq!(s["fields"]["body"], "hi");
        assert!(s.get("truncated").is_none());
        // Many big blocks (t8-vf-20): the tab's newest blocks that fit, and how many were left out.
        let full = add_tab("Full");
        let mut ids = Vec::new();
        for _ in 0..8 {
            let rows: Vec<Value> = (0..400)
                .map(|i| json!([format!("{i} {}", "y".repeat(150))]))
                .collect();
            ids.push(add(
                full,
                "notes_table",
                json!({"columns": ["Note"], "rows": rows}),
            ));
        }
        let got = run(
            &conn,
            dir.path(),
            &call("get_tab", &json!({"tab": full}), None),
            t0(),
        )
        .unwrap();
        let kept: Vec<i64> = got["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["id"].as_i64().unwrap())
            .collect();
        assert!(!kept.is_empty() && kept.len() < 8);
        assert_eq!(got["truncated"], json!(8 - kept.len()));
        assert_eq!(kept, ids[8 - kept.len()..], "the newest blocks, in order");
        assert!(serde_json::to_vec(&got).unwrap().len() <= MAX_TAB_READ_BYTES);
    }

    #[test]
    fn unknown_tools_and_bad_input_fail() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            run(
                &conn,
                dir.path(),
                &call("mystery_write", &json!({}), None),
                t0()
            ),
            Err("unknown_tool".into())
        );
        assert!(run(
            &conn,
            dir.path(),
            &call("get_block", &json!({"block_id": "x"}), None),
            t0()
        )
        .unwrap_err()
        .starts_with("invalid"));
        assert!(GATED.contains(&"write_note"));
    }

    /// vc-hunt-H5 (ruling d171): deleting a meeting is the user's own command (`meeting_delete`),
    /// never the agent's: the core runs no tool for it, and the sidecar's tools name no meeting.
    #[test]
    fn the_agent_has_no_tool_to_delete_a_meeting() {
        let conn = db();
        let dir = tempfile::tempdir().unwrap();
        for tool in ["meeting_delete", "delete_meeting"] {
            let input = json!({"id": 1});
            assert_eq!(
                run(&conn, dir.path(), &call(tool, &input, None), t0()),
                Err("unknown_tool".into())
            );
            assert!(!GATED.contains(&tool));
        }
        let sidecar = include_str!("../../../ai/agent/src/tools.ts");
        assert!(sidecar.contains("export const WHISPER_TOOLS"));
        assert!(
            !sidecar.to_lowercase().contains("meeting"),
            "the agent's tools reach no meeting"
        );
    }
}
