//! The dashboard store: tabs, blocks and pins, changed only through typed ops checked by the
//! registry. Ruling R1: adding is free; changing or removing a block the user made, or one the
//! user edited, needs an approved request.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

use super::approvals;
use super::blocks::{OpError, Registry};
use crate::ipc::agent::{BlockOrigin, BlockRow, Dashboard, DashboardOp, TabRow};

/// Who sends an op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor<'a> {
    /// The user, through the dashboard UI.
    User,
    /// The agent, for a job; `request_id` is the approved request a gated op carries.
    Agent {
        job: &'a str,
        request_id: Option<&'a str>,
    },
}

/// What an op did: the id it created (a tab or a block) and the tab it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub tab_id: Option<i64>,
    pub block_id: Option<i64>,
    pub changed_tab: i64,
}

fn db_err(e: impl std::fmt::Display) -> OpError {
    // Storage failures are rare; the agent gets a plain reason and nothing half-written stays.
    OpError::Storage(e.to_string())
}

/// The list inside `fields` that an append op adds to: the catalogue's `append` path for the type.
/// "rows" takes `append_rows`; any other path takes `append_items`. A path like "columns[].cards"
/// picks the entry whose `name` is `column` (a kanban column).
fn append_target<'a>(
    reg: &Registry,
    block_type: &str,
    fields: &'a mut Value,
    rows: bool,
    column: Option<&str>,
) -> Result<&'a mut Vec<Value>, OpError> {
    let path = reg.append_path(block_type).ok_or(OpError::WrongBlockType)?;
    if (path == "rows") != rows {
        return Err(OpError::WrongBlockType);
    }
    let (holder, key) = match path.split_once("[].") {
        None => (fields, path),
        Some((list, key)) => {
            let name = column
                .ok_or_else(|| OpError::Invalid(format!("column: name the {block_type} column")))?;
            let entry = fields[list]
                .as_array_mut()
                .ok_or(OpError::WrongBlockType)?
                .iter_mut()
                .find(|c| {
                    c["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
                .ok_or_else(|| OpError::Invalid(format!("column: no column named {name}")))?;
            (entry, key)
        }
    };
    if holder.get(key).is_none() {
        holder[key] = Value::Array(Vec::new());
    }
    holder[key].as_array_mut().ok_or(OpError::WrongBlockType)
}

/// A canonical path without Windows' verbatim prefix, so it compares with the folders' paths.
fn plain(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// An absolute path with `.` and `..` folded away and its longest existing part resolved through
/// links and junctions. None for a relative path or one that climbs above its root.
fn resolve(p: &Path) -> Option<PathBuf> {
    if !p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    let (mut existing, mut rest) = (out, Vec::new());
    while !existing.exists() {
        rest.push(existing.file_name()?.to_owned());
        existing.pop();
    }
    let mut real = plain(std::fs::canonicalize(&existing).ok()?);
    real.extend(rest.iter().rev());
    Some(real)
}

/// Decision 15: whether a file card's path is inside one of Whisper's folders, after resolving
/// `..` and links (component by component, so `Docs2` is not inside `Docs`).
pub fn inside_whisper(path: &str, roots: &[PathBuf]) -> bool {
    let Some(p) = resolve(Path::new(path.trim())) else {
        return false;
    };
    roots
        .iter()
        .any(|r| resolve(r).is_some_and(|r| p.starts_with(r)))
}

/// A file card points only inside `user_docs_dir()` or `user_data_dir()`, whoever adds it.
fn check_file(block_type: &str, fields: &Value) -> Result<(), OpError> {
    if block_type != "file" {
        return Ok(());
    }
    let path = fields["path"].as_str().unwrap_or_default();
    let roots = [crate::store::user_docs_dir(), crate::store::user_data_dir()];
    if inside_whisper(path, &roots) {
        Ok(())
    } else {
        Err(OpError::PathOutsideWhisper)
    }
}

/// t8-vf-21: update_block is a partial merge, a top-level JSON merge patch: given keys replace,
/// null removes, the rest stay. A non-object patch or base is taken whole.
fn merge_patch(base: &Value, patch: &Value) -> Value {
    match (base.as_object(), patch.as_object()) {
        (Some(base), Some(patch)) => {
            let mut out = base.clone();
            for (k, v) in patch {
                if v.is_null() {
                    out.remove(k);
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            Value::Object(out)
        }
        _ => patch.clone(),
    }
}

/// Decisions 14 and 19: whether new fields carry job text the old ones didn't (a new button, a
/// changed template), at the type's `job_text` fields.
fn adds_jobs(reg: &Registry, block_type: &str, old: &Value, new: &Value) -> bool {
    let had = reg.job_texts(block_type, old);
    reg.job_texts(block_type, new)
        .iter()
        .any(|j| !had.contains(j))
}

fn read_block(r: &rusqlite::Row) -> rusqlite::Result<BlockRow> {
    let fields: String = r.get(3)?;
    let origin: String = r.get(5)?;
    Ok(BlockRow {
        id: r.get(0)?,
        tab: r.get(1)?,
        block_type: r.get(2)?,
        // Old or hand-edited rows still load; the UI shows what it can.
        fields: serde_json::from_str(&fields).unwrap_or(Value::Null),
        pinned: r.get(4)?,
        origin: if origin == "user" {
            BlockOrigin::User
        } else {
            BlockOrigin::Agent
        },
        user_edited: r.get(6)?,
        version: r.get(7)?,
    })
}

const BLOCK_COLS: &str = "id, tab, block_type, fields_json, pinned, origin, user_edited, version";

/// Changing or removing an existing block: free for the user, and for the agent on its own
/// unedited blocks that aren't pinned (d326: a pinned block is the user's to keep); otherwise it
/// takes the approved request the op carries (used once).
/// `always_ask`: the change needs a yes even on the agent's own block (it adds job text, decision 14).
/// `change`: vb-hunt-a-M6, the op's own fields the yes must have named (`{"fields": ...}`), so a yes
/// is used only for the change the user saw.
fn may_change(
    conn: &Connection,
    row: &BlockRow,
    op: &str,
    change: &Value,
    actor: Actor,
    now: DateTime<Utc>,
    always_ask: bool,
) -> Result<(), OpError> {
    match actor {
        Actor::User => Ok(()),
        Actor::Agent { .. }
            if !always_ask
                && row.origin == BlockOrigin::Agent
                && !row.user_edited
                && !row.pinned =>
        {
            Ok(())
        }
        Actor::Agent {
            job,
            request_id: Some(id),
        } => match approvals::consume_change(conn, id, job, op, row.id, change, now) {
            Ok(true) => Ok(()),
            Ok(false) => Err(OpError::NeedsApproval),
            Err(e) => Err(db_err(e)),
        },
        Actor::Agent {
            request_id: None, ..
        } => Err(OpError::NeedsApproval),
    }
}

fn store_fields(
    conn: &Connection,
    id: i64,
    fields: &Value,
    edited_by_user: bool,
) -> Result<(), OpError> {
    conn.execute(
        "UPDATE blocks SET fields_json = ?2, user_edited = user_edited OR ?3, version = version + 1 WHERE id = ?1",
        rusqlite::params![id, fields.to_string(), edited_by_user],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn apply(
    conn: &Connection,
    reg: &Registry,
    op: &DashboardOp,
    actor: Actor,
    now: DateTime<Utc>,
) -> Result<Applied, OpError> {
    let by_user = actor == Actor::User;
    let existing = |id: i64| block(conn, id).map_err(db_err)?.ok_or(OpError::NotFound);
    match op {
        DashboardOp::AddTab { name } => {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 40 {
                return Err(OpError::Invalid("name: 1 to 40 characters".into()));
            }
            let found: Option<i64> = conn
                .query_row("SELECT id FROM tabs WHERE name = ?1", [name], |r| r.get(0))
                .optional()
                .map_err(db_err)?;
            let id = match found {
                Some(id) => id,
                None => {
                    conn.execute(
                        "INSERT INTO tabs (name, position) VALUES (?1, (SELECT coalesce(max(position) + 1, 0) FROM tabs))",
                        [name],
                    )
                    .map_err(db_err)?;
                    conn.last_insert_rowid()
                }
            };
            Ok(Applied {
                tab_id: Some(id),
                block_id: None,
                changed_tab: id,
            })
        }
        DashboardOp::AddBlock {
            tab,
            block_type,
            fields,
        } => {
            let has_tab: bool = conn
                .query_row("SELECT count(*) FROM tabs WHERE id = ?1", [tab], |r| {
                    r.get(0)
                })
                .map_err(db_err)?;
            if !has_tab {
                return Err(OpError::NotFound);
            }
            reg.check(block_type, fields)?;
            check_file(block_type, fields)?;
            // Decisions 14 and 19: a block that sets job text needs the user's yes for exactly it.
            if let Actor::Agent { job, request_id } = actor {
                if !reg.job_texts(block_type, fields).is_empty() {
                    let ok = match request_id {
                        Some(id) => approvals::consume_add(conn, id, job, block_type, fields, now)
                            .map_err(db_err)?,
                        None => false,
                    };
                    if !ok {
                        return Err(OpError::NeedsApproval);
                    }
                }
            }
            let (origin, job) = match actor {
                Actor::User => ("user", None),
                Actor::Agent { job, .. } => ("agent", Some(job)),
            };
            conn.execute(
                "INSERT INTO blocks (tab, block_type, fields_json, origin, job) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![tab, block_type, fields.to_string(), origin, job],
            )
            .map_err(db_err)?;
            Ok(Applied {
                tab_id: None,
                block_id: Some(conn.last_insert_rowid()),
                changed_tab: *tab,
            })
        }
        DashboardOp::UpdateBlock {
            block_id,
            fields,
            base_version,
        } => {
            let row = existing(*block_id)?;
            if base_version.is_some_and(|v| v != row.version) {
                return Err(OpError::Stale);
            }
            // vb-hunt-a-M9: the agent's update names the version it read (or the gate saw when it
            // asked), so a change made meanwhile is never dropped; none at all is refused.
            if matches!(actor, Actor::Agent { .. }) && base_version.is_none() {
                return Err(OpError::Stale);
            }
            // A partial merge into the latest fields; the merged block is what's checked and stored.
            let merged = merge_patch(&row.fields, fields);
            reg.check(&row.block_type, &merged)?;
            check_file(&row.block_type, &merged)?;
            let new_jobs = adds_jobs(reg, &row.block_type, &row.fields, &merged);
            // vb-hunt-a-M6: the yes binds the fields the user saw.
            let change = serde_json::json!({ "fields": fields });
            may_change(conn, &row, "update_block", &change, actor, now, new_jobs)?;
            store_fields(conn, row.id, &merged, by_user)?;
            Ok(Applied {
                tab_id: None,
                block_id: None,
                changed_tab: row.tab,
            })
        }
        DashboardOp::RemoveBlock { block_id } => {
            let row = existing(*block_id)?;
            may_change(conn, &row, "remove_block", &Value::Null, actor, now, false)?;
            crate::store::migrations::drop_backup_of(conn).map_err(db_err)?;
            conn.execute("DELETE FROM blocks WHERE id = ?1", [row.id])
                .map_err(db_err)?;
            Ok(Applied {
                tab_id: None,
                block_id: None,
                changed_tab: row.tab,
            })
        }
        DashboardOp::AppendRows {
            block_id,
            rows: new,
        }
        | DashboardOp::AppendItems {
            block_id,
            items: new,
            ..
        } => {
            let row = existing(*block_id)?;
            let column = match op {
                DashboardOp::AppendItems { column, .. } => column.as_deref(),
                _ => None,
            };
            let mut fields = row.fields.clone();
            let list = append_target(
                reg,
                &row.block_type,
                &mut fields,
                matches!(op, DashboardOp::AppendRows { .. }),
                column,
            )?;
            list.extend(new.iter().cloned());
            reg.check(&row.block_type, &fields)?;
            // Adding job text by appending asks like any other job text (decision 19).
            if adds_jobs(reg, &row.block_type, &row.fields, &fields) {
                let name = match op {
                    DashboardOp::AppendRows { .. } => "append_rows",
                    _ => "append_items",
                };
                let change = match op {
                    DashboardOp::AppendRows { .. } => serde_json::json!({ "rows": new }),
                    _ => serde_json::json!({ "items": new, "column": column }),
                };
                may_change(conn, &row, name, &change, actor, now, true)?;
            }
            store_fields(conn, row.id, &fields, by_user)?;
            Ok(Applied {
                tab_id: None,
                block_id: None,
                changed_tab: row.tab,
            })
        }
        DashboardOp::PinBlock { block_id, pinned } => {
            // Pinning isn't an edit, but the agent pins a block of the user's only with a yes (t8.md).
            let row = existing(*block_id)?;
            let change = serde_json::json!({ "pinned": pinned });
            may_change(conn, &row, "pin_block", &change, actor, now, false)?;
            conn.execute(
                "UPDATE blocks SET pinned = ?2 WHERE id = ?1",
                rusqlite::params![row.id, pinned],
            )
            .map_err(db_err)?;
            Ok(Applied {
                tab_id: None,
                block_id: None,
                changed_tab: row.tab,
            })
        }
    }
}

pub fn tabs(conn: &Connection) -> anyhow::Result<Vec<TabRow>> {
    let mut stmt = conn.prepare("SELECT id, name, position FROM tabs ORDER BY position, id")?;
    let rows = stmt.query_map([], |r| {
        Ok(TabRow {
            id: r.get(0)?,
            name: r.get(1)?,
            position: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn blocks(conn: &Connection, tab: i64) -> anyhow::Result<Vec<BlockRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {BLOCK_COLS} FROM blocks WHERE tab = ?1 ORDER BY id"
    ))?;
    let rows = stmt.query_map([tab], read_block)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The pinned blocks, for the HUD window.
pub fn pinned(conn: &Connection) -> anyhow::Result<Vec<BlockRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {BLOCK_COLS} FROM blocks WHERE pinned = 1 ORDER BY id"
    ))?;
    let rows = stmt.query_map([], read_block)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn block(conn: &Connection, id: i64) -> anyhow::Result<Option<BlockRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {BLOCK_COLS} FROM blocks WHERE id = ?1"),
            [id],
            read_block,
        )
        .optional()?)
}

/// The tabs, plus one tab's blocks when asked.
pub fn get(conn: &Connection, tab: Option<i64>) -> anyhow::Result<Dashboard> {
    Ok(Dashboard {
        tabs: tabs(conn)?,
        blocks: match tab {
            Some(t) => blocks(conn, t)?,
            None => Vec::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approvals::{
        self,
        tests::{db, req, t0},
    };
    use serde_json::json;

    fn reg() -> &'static Registry {
        Registry::current()
    }

    const J1: Actor = Actor::Agent {
        job: "j1",
        request_id: None,
    };
    const J2: Actor = Actor::Agent {
        job: "j2",
        request_id: None,
    };

    fn tab(conn: &Connection, name: &str, by: Actor) -> i64 {
        apply(
            conn,
            reg(),
            &DashboardOp::AddTab { name: name.into() },
            by,
            t0(),
        )
        .unwrap()
        .tab_id
        .unwrap()
    }

    fn add(conn: &Connection, tab: i64, t: &str, fields: serde_json::Value, by: Actor) -> i64 {
        apply(
            conn,
            reg(),
            &DashboardOp::AddBlock {
                tab,
                block_type: t.into(),
                fields,
            },
            by,
            t0(),
        )
        .unwrap()
        .block_id
        .unwrap()
    }

    fn update(
        conn: &Connection,
        id: i64,
        fields: serde_json::Value,
        by: Actor,
    ) -> Result<Applied, OpError> {
        apply(
            conn,
            reg(),
            &DashboardOp::UpdateBlock {
                block_id: id,
                fields,
                // vb-hunt-a-M9: based on the block as it is now (the agent's update must name one).
                base_version: block(conn, id).ok().flatten().map(|b| b.version),
            },
            by,
            t0(),
        )
    }

    fn remove(conn: &Connection, id: i64, by: Actor) -> Result<Applied, OpError> {
        apply(
            conn,
            reg(),
            &DashboardOp::RemoveBlock { block_id: id },
            by,
            t0(),
        )
    }

    #[test]
    fn ops_build_the_dashboard() {
        let conn = db();
        let notes = tab(&conn, "Notes", J1);
        // Same name again (any case) gives the same tab.
        assert_eq!(tab(&conn, "notes", J1), notes);
        let actions = tab(&conn, "Actions", J1);
        let b = add(
            &conn,
            notes,
            "notes_table",
            json!({"columns": ["Note"], "rows": [["Dentist Tuesday 3pm"]]}),
            J1,
        );
        let d = get(&conn, Some(notes)).unwrap();
        assert_eq!(
            d.tabs,
            vec![
                TabRow {
                    id: notes,
                    name: "Notes".into(),
                    position: 0
                },
                TabRow {
                    id: actions,
                    name: "Actions".into(),
                    position: 1
                }
            ]
        );
        assert_eq!(d.blocks.len(), 1);
        let row = &d.blocks[0];
        assert_eq!(
            (row.id, row.tab, row.block_type.as_str()),
            (b, notes, "notes_table")
        );
        assert_eq!(row.origin, BlockOrigin::Agent);
        assert!(!row.user_edited && !row.pinned);
        assert_eq!(row.fields["rows"][0][0], "Dentist Tuesday 3pm");
        assert!(get(&conn, None).unwrap().blocks.is_empty());
    }

    #[test]
    fn registry_refuses_unknown_and_stores_nothing() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let err = apply(
            &conn,
            reg(),
            &DashboardOp::AddBlock {
                tab: t,
                block_type: "iframe".into(),
                fields: json!({}),
            },
            J1,
            t0(),
        )
        .unwrap_err();
        assert_eq!(err, OpError::UnknownType);
        assert!(blocks(&conn, t).unwrap().is_empty());
        // A missing tab is refused too.
        let err = apply(
            &conn,
            reg(),
            &DashboardOp::AddBlock {
                tab: 999,
                block_type: "text".into(),
                fields: json!({"body": "x"}),
            },
            J1,
            t0(),
        )
        .unwrap_err();
        assert_eq!(err, OpError::NotFound);
    }

    #[test]
    fn agent_block_change_free_across_jobs() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(&conn, t, "text", json!({"body": "a"}), J1);
        update(&conn, b, json!({"body": "b"}), J2).unwrap();
        assert_eq!(block(&conn, b).unwrap().unwrap().fields["body"], "b");
        assert!(
            !block(&conn, b).unwrap().unwrap().user_edited,
            "agent edits don't count as the user's"
        );
        remove(&conn, b, J2).unwrap();
        assert!(block(&conn, b).unwrap().is_none());
    }

    #[test]
    fn user_block_change_needs_approval() {
        let conn = db();
        let t = tab(&conn, "Mine", Actor::User);
        let b = add(&conn, t, "text", json!({"body": "mine"}), Actor::User);
        assert_eq!(block(&conn, b).unwrap().unwrap().origin, BlockOrigin::User);
        assert_eq!(
            update(&conn, b, json!({"body": "x"}), J1),
            Err(OpError::NeedsApproval)
        );
        assert_eq!(remove(&conn, b, J1), Err(OpError::NeedsApproval));
        assert_eq!(OpError::NeedsApproval.code(), "needs_approval");
        assert_eq!(block(&conn, b).unwrap().unwrap().fields["body"], "mine");
        // With an approved request for that exact block, once.
        approvals::open(
            &conn,
            &req(
                "r1",
                "j1",
                "mcp__whisper__remove_block",
                json!({"block_id": b}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "r1", true, t0()).unwrap();
        let with = Actor::Agent {
            job: "j1",
            request_id: Some("r1"),
        };
        assert_eq!(
            update(&conn, b, json!({"body": "x"}), with),
            Err(OpError::NeedsApproval),
            "a remove yes is not an update yes"
        );
        remove(&conn, b, with).unwrap();
        assert!(block(&conn, b).unwrap().is_none());
    }

    #[test]
    fn user_edited_agent_block_change_needs_approval() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(&conn, t, "text", json!({"body": "a"}), J1);
        update(&conn, b, json!({"body": "the user's words"}), Actor::User).unwrap();
        assert!(block(&conn, b).unwrap().unwrap().user_edited);
        assert_eq!(
            update(&conn, b, json!({"body": "x"}), J1),
            Err(OpError::NeedsApproval)
        );
        assert_eq!(remove(&conn, b, J1), Err(OpError::NeedsApproval));
    }

    /// d326 (2): the user pinned it, so the agent's change, removal or unpin needs a yes, on a block
    /// the agent made too. Adding to it doesn't.
    #[test]
    fn a_pinned_block_asks_before_it_is_changed_or_removed() {
        let conn = db();
        let t = tab(&conn, "Shopping", J1);
        let b = add(
            &conn,
            t,
            "list",
            json!({"title": "Shop", "items": ["milk"]}),
            J1,
        );
        let pin = |on: bool| DashboardOp::PinBlock {
            block_id: b,
            pinned: on,
        };
        apply(&conn, reg(), &pin(true), Actor::User, t0()).unwrap();
        assert_eq!(
            update(&conn, b, json!({"title": "x"}), J1),
            Err(OpError::NeedsApproval),
            "d326: update"
        );
        assert_eq!(
            remove(&conn, b, J1),
            Err(OpError::NeedsApproval),
            "d326: remove"
        );
        assert_eq!(
            apply(&conn, reg(), &pin(false), J1, t0()),
            Err(OpError::NeedsApproval),
            "d326: unpin"
        );
        apply(
            &conn,
            reg(),
            &DashboardOp::AppendItems {
                block_id: b,
                items: vec![json!("eggs")],
                column: None,
            },
            J1,
            t0(),
        )
        .unwrap();
        let row = block(&conn, b).unwrap().unwrap();
        assert_eq!(
            row.fields,
            json!({"title": "Shop", "items": ["milk", "eggs"]})
        );
        assert!(row.pinned);
        apply(&conn, reg(), &pin(false), Actor::User, t0()).unwrap();
        remove(&conn, b, J1).unwrap();
    }

    /// t8.md (planner, 6772422): pinning, like update and remove, is free for the agent on a block it
    /// made that the user hasn't edited, and asks otherwise. Pinning is never an edit.
    #[test]
    fn pinning_follows_r1_and_does_not_count_as_an_edit() {
        let conn = db();
        let t = tab(&conn, "Actions", J1);
        let b = add(
            &conn,
            t,
            "timer",
            json!({"label": "Tea", "seconds": 600}),
            J1,
        );
        let pin = |id: i64, on: bool| DashboardOp::PinBlock {
            block_id: id,
            pinned: on,
        };
        apply(&conn, reg(), &pin(b, true), Actor::User, t0()).unwrap();
        let row = block(&conn, b).unwrap().unwrap();
        assert!(row.pinned && !row.user_edited);
        assert_eq!(
            pinned(&conn)
                .unwrap()
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![b]
        );
        // d326 (2): pinned, so the agent's unpin needs a yes; the user's own is free.
        assert_eq!(
            apply(&conn, reg(), &pin(b, false), J2, t0()),
            Err(OpError::NeedsApproval)
        );
        apply(&conn, reg(), &pin(b, false), Actor::User, t0()).unwrap();
        // Not pinned: the agent's own unedited block is free again, from any job.
        apply(&conn, reg(), &pin(b, true), J2, t0()).unwrap();
        assert!(block(&conn, b).unwrap().unwrap().pinned);
        apply(&conn, reg(), &pin(b, false), Actor::User, t0()).unwrap();
        assert!(!block(&conn, b).unwrap().unwrap().pinned);
        assert!(!block(&conn, b).unwrap().unwrap().user_edited);
        // The user's block: needs an approved pin_block request for that block.
        let mine = add(&conn, t, "text", json!({"body": "mine"}), Actor::User);
        assert_eq!(
            apply(&conn, reg(), &pin(mine, true), J1, t0()),
            Err(OpError::NeedsApproval)
        );
        approvals::open(
            &conn,
            &req(
                "rp",
                "j1",
                "mcp__whisper__pin_block",
                json!({"block_id": mine, "pinned": true}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "rp", true, t0()).unwrap();
        let with = Actor::Agent {
            job: "j1",
            request_id: Some("rp"),
        };
        apply(&conn, reg(), &pin(mine, true), with, t0()).unwrap();
        assert!(block(&conn, mine).unwrap().unwrap().pinned);
        assert_eq!(
            apply(&conn, reg(), &pin(mine, false), with, t0()),
            Err(OpError::NeedsApproval),
            "a yes is used once"
        );
    }

    /// The block catalogue's `append` key decides which types take appends, and where: never a
    /// hard-coded list. Each append type takes one more of its own example's entries.
    #[test]
    fn append_follows_the_catalogue() {
        let cat: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/src/blocks/catalogue.json")).unwrap();
        let conn = db();
        let t = tab(&conn, "All", J1);
        let mut takes = 0;
        for b in cat["blocks"].as_array().unwrap() {
            let ty = b["type"].as_str().unwrap();
            let mut example = b["example"].clone();
            if ty == "file" {
                // The catalogue's example path is a placeholder; a file card must sit in Whisper's folders.
                example["path"] = json!(crate::store::user_docs_dir()
                    .join("notes")
                    .join("x.md")
                    .to_string_lossy());
            }
            // The user adds them (an actions block from the agent would need a yes); the agent appends.
            let id = add(&conn, t, ty, example.clone(), Actor::User);
            let rows = b["append"] == "rows";
            let op = |items: Vec<serde_json::Value>, column: Option<String>| {
                if rows {
                    DashboardOp::AppendRows {
                        block_id: id,
                        rows: items,
                    }
                } else {
                    DashboardOp::AppendItems {
                        block_id: id,
                        items,
                        column,
                    }
                }
            };
            match b["append"].as_str() {
                None => {
                    for o in [
                        DashboardOp::AppendRows {
                            block_id: id,
                            rows: vec![json!(["x"])],
                        },
                        DashboardOp::AppendItems {
                            block_id: id,
                            items: vec![json!("x")],
                            column: None,
                        },
                    ] {
                        assert_eq!(
                            apply(&conn, reg(), &o, J1, t0()),
                            Err(OpError::WrongBlockType),
                            "{ty}"
                        );
                    }
                }
                Some("columns[].cards") => {
                    let col = &example["columns"][0];
                    let card = col["cards"][0].clone();
                    let name = col["name"].as_str().unwrap().to_string();
                    apply(&conn, reg(), &op(vec![card.clone()], Some(name)), J1, t0())
                        .unwrap_or_else(|e| panic!("{ty}: {e:?}"));
                    let got = &block(&conn, id).unwrap().unwrap().fields["columns"][0]["cards"];
                    assert_eq!(got.as_array().unwrap().last(), Some(&card), "{ty}");
                    takes += 1;
                }
                Some(key) => {
                    let entry = example[key][0].clone();
                    apply(&conn, reg(), &op(vec![entry.clone()], None), J1, t0())
                        .unwrap_or_else(|e| panic!("{ty}: {e:?}"));
                    let got = &block(&conn, id).unwrap().unwrap().fields[key];
                    assert_eq!(got.as_array().unwrap().last(), Some(&entry), "{ty}");
                    // The other op is the wrong one for this type.
                    let wrong = if rows {
                        DashboardOp::AppendItems {
                            block_id: id,
                            items: vec![entry],
                            column: None,
                        }
                    } else {
                        DashboardOp::AppendRows {
                            block_id: id,
                            rows: vec![entry],
                        }
                    };
                    assert_eq!(
                        apply(&conn, reg(), &wrong, J1, t0()),
                        Err(OpError::WrongBlockType),
                        "{ty}"
                    );
                    takes += 1;
                }
            }
        }
        assert!(takes >= 10, "the catalogue lists the append types");
    }

    #[test]
    fn append_is_free_even_on_user_edited_blocks() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(
            &conn,
            t,
            "notes_table",
            json!({"columns": ["Note"], "rows": [["one"]]}),
            J1,
        );
        update(
            &conn,
            b,
            json!({"columns": ["Note"], "rows": [["one (edited)"]]}),
            Actor::User,
        )
        .unwrap();
        apply(
            &conn,
            reg(),
            &DashboardOp::AppendRows {
                block_id: b,
                rows: vec![json!(["two"])],
            },
            J2,
            t0(),
        )
        .unwrap();
        let row = block(&conn, b).unwrap().unwrap();
        assert_eq!(row.fields["rows"], json!([["one (edited)"], ["two"]]));
        let l = add(&conn, t, "list", json!({"items": ["milk"]}), Actor::User);
        apply(
            &conn,
            reg(),
            &DashboardOp::AppendItems {
                block_id: l,
                items: vec![json!("eggs")],
                column: None,
            },
            J1,
            t0(),
        )
        .unwrap();
        assert_eq!(
            block(&conn, l).unwrap().unwrap().fields["items"],
            json!(["milk", "eggs"])
        );
        assert!(!block(&conn, l).unwrap().unwrap().user_edited);
    }

    #[test]
    fn append_checks_type_shape_and_limits() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let text = add(&conn, t, "text", json!({"body": "a"}), J1);
        assert_eq!(
            apply(
                &conn,
                reg(),
                &DashboardOp::AppendRows {
                    block_id: text,
                    rows: vec![json!(["x"])]
                },
                J1,
                t0()
            ),
            Err(OpError::WrongBlockType)
        );
        let l = add(&conn, t, "list", json!({"items": ["a"]}), J1);
        let many: Vec<serde_json::Value> = (0..200).map(|i| json!(format!("i{i}"))).collect();
        assert_eq!(
            apply(
                &conn,
                reg(),
                &DashboardOp::AppendItems {
                    block_id: l,
                    items: many,
                    column: None
                },
                J1,
                t0()
            ),
            Err(OpError::TooLarge)
        );
        assert!(matches!(
            apply(
                &conn,
                reg(),
                &DashboardOp::AppendItems {
                    block_id: l,
                    items: vec![json!({"x": 1})],
                    column: None
                },
                J1,
                t0()
            ),
            Err(OpError::Invalid(_))
        ));
        assert_eq!(
            block(&conn, l).unwrap().unwrap().fields["items"],
            json!(["a"])
        );
        assert_eq!(
            apply(
                &conn,
                reg(),
                &DashboardOp::AppendItems {
                    block_id: 999,
                    items: vec![json!("x")],
                    column: None
                },
                J1,
                t0()
            ),
            Err(OpError::NotFound)
        );
    }

    #[test]
    fn append_to_a_kanban_column() {
        let conn = db();
        let t = tab(&conn, "Plan", J1);
        let k = add(
            &conn,
            t,
            "kanban",
            json!({"columns": [{"name": "To do", "cards": []}, {"name": "Done", "cards": []}]}),
            J1,
        );
        let op = DashboardOp::AppendItems {
            block_id: k,
            items: vec![json!({"title": "Report"})],
            column: Some("done".into()),
        };
        apply(&conn, reg(), &op, J1, t0()).unwrap();
        assert_eq!(
            block(&conn, k).unwrap().unwrap().fields["columns"][1]["cards"][0]["title"],
            "Report"
        );
        let op = DashboardOp::AppendItems {
            block_id: k,
            items: vec![json!({"title": "x"})],
            column: Some("Later".into()),
        };
        assert!(matches!(
            apply(&conn, reg(), &op, J1, t0()),
            Err(OpError::Invalid(_))
        ));
        let op = DashboardOp::AppendItems {
            block_id: k,
            items: vec![json!({"title": "x"})],
            column: None,
        };
        assert!(matches!(
            apply(&conn, reg(), &op, J1, t0()),
            Err(OpError::Invalid(_))
        ));
    }

    fn actions(jobs: &[&str]) -> serde_json::Value {
        json!({"buttons": jobs.iter().enumerate().map(|(i, j)| json!({"label": format!("B{i}"), "job": j})).collect::<Vec<_>>()})
    }

    /// Decision 14: an actions block stores job text a click runs later. The agent adds one only with
    /// an approved add_block request for exactly that block (used once); the user's own add is free.
    #[test]
    fn actions_add_needs_approval() {
        let conn = db();
        let t = tab(&conn, "Jobs", J1);
        let f = actions(&["open my club inbox and list unread"]);
        let op = DashboardOp::AddBlock {
            tab: t,
            block_type: "actions".into(),
            fields: f.clone(),
        };
        assert_eq!(
            apply(&conn, reg(), &op, J1, t0()),
            Err(OpError::NeedsApproval)
        );
        approvals::open(
            &conn,
            &req(
                "ra",
                "j1",
                "mcp__whisper__add_block",
                json!({"tab": "Jobs", "block_type": "actions", "fields": f}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "ra", true, t0()).unwrap();
        let with = Actor::Agent {
            job: "j1",
            request_id: Some("ra"),
        };
        let other = DashboardOp::AddBlock {
            tab: t,
            block_type: "actions".into(),
            fields: actions(&["something else"]),
        };
        assert_eq!(
            apply(&conn, reg(), &other, with, t0()),
            Err(OpError::NeedsApproval),
            "the yes is for those jobs only"
        );
        apply(&conn, reg(), &op, with, t0()).unwrap();
        assert_eq!(
            apply(&conn, reg(), &op, with, t0()),
            Err(OpError::NeedsApproval),
            "a yes is used once"
        );
        // The user's own actions block needs no request.
        apply(&conn, reg(), &op, Actor::User, t0()).unwrap();
        // Any other block type stays free for the agent.
        add(&conn, t, "list", json!({"items": ["milk"]}), J1);
    }

    /// Decision 14: changing an actions block so it carries a job it didn't have needs a yes, even
    /// on the agent's own unedited block. A change that adds no job (a new label) follows R1.
    #[test]
    fn actions_update_adding_a_job_needs_approval() {
        let conn = db();
        let t = tab(&conn, "Jobs", Actor::User);
        let b = add(
            &conn,
            t,
            "actions",
            actions(&["list unread mail"]),
            Actor::User,
        );
        // Make it the agent's own, unedited (as if approved earlier).
        conn.execute(
            "UPDATE blocks SET origin = 'agent', user_edited = 0 WHERE id = ?1",
            [b],
        )
        .unwrap();
        let relabel = json!({"buttons": [{"label": "Mail", "job": "list unread mail"}]});
        update(&conn, b, relabel, J1).unwrap();
        let more = actions(&["list unread mail", "send my notes to someone"]);
        assert_eq!(
            update(&conn, b, more.clone(), J1),
            Err(OpError::NeedsApproval)
        );
        approvals::open(
            &conn,
            &req(
                "ru",
                "j1",
                "mcp__whisper__update_block",
                json!({"block_id": b, "fields": more}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "ru", true, t0()).unwrap();
        update(
            &conn,
            b,
            more,
            Actor::Agent {
                job: "j1",
                request_id: Some("ru"),
            },
        )
        .unwrap();
        // Appending to an actions block is refused outright: the catalogue gives it no append.
        assert_eq!(
            apply(
                &conn,
                reg(),
                &DashboardOp::AppendItems {
                    block_id: b,
                    items: vec![json!({"label": "x", "job": "y"})],
                    column: None
                },
                J1,
                t0()
            ),
            Err(OpError::WrongBlockType)
        );
    }

    /// vb-hunt-a-M6: a yes to a change is a yes to the change the user saw: an approved update_block
    /// applies only with the fields the card showed, and a pin yes only pins as it said. Another
    /// change under the same yes asks again, and the yes stays unused.
    #[test]
    fn a_yes_binds_the_change_the_user_saw() {
        let conn = db();
        let t = tab(&conn, "Mine", Actor::User);
        let b = add(&conn, t, "text", json!({"body": "mine"}), Actor::User);
        let with = |id| Actor::Agent {
            job: "j1",
            request_id: Some(id),
        };
        approvals::open(
            &conn,
            &req(
                "ru",
                "j1",
                "mcp__whisper__update_block",
                json!({"block_id": b, "fields": {"body": "fix the typo"}}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "ru", true, t0()).unwrap();
        assert_eq!(
            update(&conn, b, json!({"body": "delete everything"}), with("ru")),
            Err(OpError::NeedsApproval)
        );
        assert_eq!(block(&conn, b).unwrap().unwrap().fields["body"], "mine");
        update(&conn, b, json!({"body": "fix the typo"}), with("ru")).unwrap();
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields["body"],
            "fix the typo"
        );
        approvals::open(
            &conn,
            &req(
                "rp",
                "j1",
                "mcp__whisper__pin_block",
                json!({"block_id": b, "pinned": false}),
            ),
            t0(),
        )
        .unwrap();
        approvals::answer(&conn, "rp", true, t0()).unwrap();
        let pin = |pinned| DashboardOp::PinBlock {
            block_id: b,
            pinned,
        };
        assert_eq!(
            apply(&conn, reg(), &pin(true), with("rp"), t0()),
            Err(OpError::NeedsApproval)
        );
        apply(&conn, reg(), &pin(false), with("rp"), t0()).unwrap();
    }

    /// Decision 19: any job_text field, not only actions: a form's submit_job template needs a yes
    /// from the agent; a form without one stays free.
    #[test]
    fn form_submit_job_needs_approval() {
        let conn = db();
        let t = tab(&conn, "Forms", J1);
        let shown = json!([{"key": "kind", "label": "Workout", "kind": "text"}]);
        let with_job = json!({"fields": shown, "submit_job": "Add a {kind} workout"});
        let op = DashboardOp::AddBlock {
            tab: t,
            block_type: "form".into(),
            fields: with_job.clone(),
        };
        assert_eq!(
            apply(&conn, reg(), &op, J1, t0()),
            Err(OpError::NeedsApproval)
        );
        let b = add(&conn, t, "form", json!({"fields": shown}), J1);
        // Giving the agent's own form a template later needs a yes too.
        assert_eq!(update(&conn, b, with_job, J1), Err(OpError::NeedsApproval));
    }

    /// Compare-and-swap (Verification B, M3): an edit names the version it was based on, and a stale
    /// one is refused instead of overwriting a newer change (an agent append, another window's edit).
    #[test]
    fn a_stale_edit_is_refused() {
        let conn = db();
        let t = tab(&conn, "Notes", Actor::User);
        let b = add(&conn, t, "list", json!({"items": ["milk"]}), Actor::User);
        assert_eq!(block(&conn, b).unwrap().unwrap().version, 0);
        let edit = |base: Option<i64>, items: serde_json::Value| DashboardOp::UpdateBlock {
            block_id: b,
            fields: json!({ "items": items }),
            base_version: base,
        };
        apply(
            &conn,
            reg(),
            &edit(Some(0), json!(["milk", "eggs"])),
            Actor::User,
            t0(),
        )
        .unwrap();
        assert_eq!(block(&conn, b).unwrap().unwrap().version, 1);
        // An agent append bumps the version too.
        apply(
            &conn,
            reg(),
            &DashboardOp::AppendItems {
                block_id: b,
                items: vec![json!("bread")],
                column: None,
            },
            J1,
            t0(),
        )
        .unwrap();
        assert_eq!(block(&conn, b).unwrap().unwrap().version, 2);
        // An edit still based on version 1 would drop "bread": refused.
        assert_eq!(
            apply(
                &conn,
                reg(),
                &edit(Some(1), json!(["milk"])),
                Actor::User,
                t0()
            ),
            Err(OpError::Stale)
        );
        assert_eq!(OpError::Stale.code(), "stale");
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields["items"],
            json!(["milk", "eggs", "bread"])
        );
        // Without a base (the agent's own update), the R1 rules alone apply.
        apply(
            &conn,
            reg(),
            &edit(Some(2), json!(["milk", "eggs", "bread", "jam"])),
            Actor::User,
            t0(),
        )
        .unwrap();
    }

    /// vb-hunt-a-M9: the agent's update names the version it read too. One without it is refused (fail
    /// closed), and one based on a version older than a change made while its yes waited (a row
    /// another job appended) is refused instead of dropping that row.
    #[test]
    fn an_agent_update_names_the_version_it_read() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(&conn, t, "list", json!({"items": ["milk"]}), J1);
        let edit = |base: Option<i64>| DashboardOp::UpdateBlock {
            block_id: b,
            fields: json!({"items": ["milk", "eggs"]}),
            base_version: base,
        };
        assert_eq!(
            apply(&conn, reg(), &edit(None), J1, t0()),
            Err(OpError::Stale)
        );
        apply(
            &conn,
            reg(),
            &DashboardOp::AppendItems {
                block_id: b,
                items: vec![json!("bread")],
                column: None,
            },
            J1,
            t0(),
        )
        .unwrap();
        assert_eq!(
            apply(&conn, reg(), &edit(Some(0)), J1, t0()),
            Err(OpError::Stale)
        );
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields["items"],
            json!(["milk", "bread"])
        );
        apply(&conn, reg(), &edit(Some(1)), J1, t0()).unwrap();
    }

    /// t8-vf-21 (chief of staff): update_block is a partial merge, a top-level JSON merge patch (given
    /// keys replace, null removes, the rest stay), and the merged block is what's checked and stored.
    #[test]
    fn update_is_a_partial_merge() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(
            &conn,
            t,
            "list",
            json!({"title": "Shop", "items": ["milk"]}),
            J1,
        );
        update(&conn, b, json!({"title": "Shopping"}), J1).unwrap();
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields,
            json!({"title": "Shopping", "items": ["milk"]})
        );
        update(&conn, b, json!({"title": null}), J1).unwrap();
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields,
            json!({"items": ["milk"]})
        );
        assert!(
            matches!(
                update(&conn, b, json!({"items": null}), J1),
                Err(OpError::Invalid(_))
            ),
            "the merged block must fit"
        );
        assert_eq!(
            block(&conn, b).unwrap().unwrap().fields,
            json!({"items": ["milk"]})
        );
    }

    /// Decision 15: a file card's path must resolve (`..` and links) inside Whisper's folders.
    #[test]
    fn file_paths_stay_inside_whisper_folders() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("Docs");
        let data = dir.path().join("Data");
        std::fs::create_dir_all(docs.join("notes")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(docs.join("notes").join("a.md"), "x").unwrap();
        let roots = [docs.clone(), data.clone()];
        let s = |p: &std::path::Path| p.to_string_lossy().to_string();
        assert!(inside_whisper(&s(&docs.join("notes").join("a.md")), &roots));
        assert!(
            inside_whisper(&s(&data.join("new").join("b.pdf")), &roots),
            "a file not made yet"
        );
        assert!(!inside_whisper(r"C:\Windows\System32\cmd.exe", &roots));
        assert!(!inside_whisper(
            &format!(r"{}\notes\..\..\escape.txt", docs.display()),
            &roots
        ));
        assert!(!inside_whisper(r"notes\a.md", &roots), "a relative path");
        assert!(
            !inside_whisper(&s(&dir.path().join("Docs2").join("x.md")), &roots),
            "a sibling with the same prefix"
        );
        // A junction inside Docs that points outside is resolved, then refused.
        let outside = dir.path().join("Outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = docs.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "mklink /J: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        assert!(!inside_whisper(&s(&link.join("x.txt")), &roots));
    }

    #[test]
    fn a_file_card_outside_whisper_is_refused() {
        let conn = db();
        let t = tab(&conn, "Files", J1);
        let op = |path: String| DashboardOp::AddBlock {
            tab: t,
            block_type: "file".into(),
            fields: json!({"name": "x", "path": path}),
        };
        let bad = apply(
            &conn,
            reg(),
            &op(r"C:\Windows\System32\cmd.exe".into()),
            J1,
            t0(),
        );
        assert_eq!(bad, Err(OpError::PathOutsideWhisper));
        assert_eq!(OpError::PathOutsideWhisper.code(), "path_outside_whisper");
        assert_eq!(
            apply(
                &conn,
                reg(),
                &op(r"C:\Windows\System32\cmd.exe".into()),
                Actor::User,
                t0()
            ),
            Err(OpError::PathOutsideWhisper)
        );
        let ok = crate::store::user_docs_dir().join("notes").join("x.md");
        apply(
            &conn,
            reg(),
            &op(ok.to_string_lossy().to_string()),
            J1,
            t0(),
        )
        .unwrap();
    }

    #[test]
    fn update_is_checked_by_the_registry() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        let b = add(
            &conn,
            t,
            "link",
            json!({"title": "a", "url": "https://a.example"}),
            J1,
        );
        assert_eq!(
            update(
                &conn,
                b,
                json!({"title": "a", "url": "javascript:alert(1)"}),
                J1
            ),
            Err(OpError::BadUrl)
        );
        assert_eq!(
            update(
                &conn,
                b,
                json!({"title": "a", "url": "javascript:alert(1)"}),
                Actor::User
            ),
            Err(OpError::BadUrl)
        );
        assert_eq!(
            update(&conn, 999, json!({"body": "x"}), Actor::User),
            Err(OpError::NotFound)
        );
    }

    #[test]
    fn removing_a_tab_is_not_an_op_and_blocks_keep_their_tab() {
        let conn = db();
        let t = tab(&conn, "Notes", J1);
        add(&conn, t, "text", json!({"body": "a"}), J1);
        assert_eq!(blocks(&conn, t).unwrap().len(), 1);
    }
}
