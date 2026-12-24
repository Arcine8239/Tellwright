//! d264 chat: Save a table from an answer, the core's half. The core opens the native dialog first (a
//! CSV), then an approval card for the exact target, rows and size (`save_table`, one yes used once on
//! the WRITE), and writes only what it derives again from the stored answer: the file text never comes
//! from the UI. A change since the card (the answer's table, its target, its size) refuses the write.
//! A table the user sorted arrives as a row order (d326): row numbers only, taken when they are exactly
//! the table's rows, kept in the card's input so the yes is for that order.
//! A note goes through the notes path (`tools::run write_note`), never a second writer.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

use super::approvals::NewRequest;
use super::table::{csv_cell, tables, to_csv, Table};
use crate::ipc::agent::{SaveInfo, SaveKind};

/// The approval card's tool name.
pub const TOOL: &str = "save_table";

/// What the card shows and what the write must match: the target (a path for a CSV, the note's name for a
/// note), the table number (0 is the first), its rows counting the header, and the CSV's size in bytes.
pub fn card_input(
    kind: SaveKind,
    target: &str,
    table_no: usize,
    table: &Table,
    replaces: bool,
) -> Value {
    let (name, bytes) = match kind {
        SaveKind::Csv => ("csv", to_csv(table).len()),
        SaveKind::Note => (
            "note",
            note_input(target, table)["body"]
                .as_str()
                .map_or(0, str::len),
        ),
    };
    // Only the CSV is guarded: a note is Markdown and keeps the cells as they are.
    let guarded = match kind {
        SaveKind::Csv => table
            .rows
            .iter()
            .flatten()
            .filter(|c| csv_cell(c).1)
            .count(),
        SaveKind::Note => 0,
    };
    json!({
        "kind": name,
        "target": target,
        "table": table_no,
        "rows": table.rows.len(),
        "columns": table.rows.first().map_or(0, Vec::len),
        "bytes": bytes,
        "guarded_cells": guarded,
        "replaces": replaces,
    })
}

/// The approval request the core opens: tool `save_table`, a summary that names the file, the data rows
/// and the size, and the input above.
pub fn card(
    request_id: &str,
    job: &str,
    kind: SaveKind,
    target: &str,
    table_no: usize,
    table: &Table,
    replaces: bool,
) -> NewRequest {
    let input = card_input(kind, target, table_no, table, replaces);
    let data_rows = table.rows.len().saturating_sub(1);
    let rows = format!(
        "{data_rows} {}",
        if data_rows == 1 { "row" } else { "rows" }
    );
    let bytes = input["bytes"].as_u64().unwrap_or(0);
    let what = match kind {
        SaveKind::Csv => format!("as a CSV file: {target}"),
        SaveKind::Note => format!("as a note named {target}"),
    };
    NewRequest {
        id: request_id.into(),
        job: job.into(),
        tool: TOOL.into(),
        input,
        summary: format!("Save table {} {what} ({rows}, {bytes} bytes)", table_no + 1),
        detail: None,
        element: None,
        element_unknown: false,
        page: None,
        risky: false,
        action: Some(match kind {
            SaveKind::Csv => "save_csv".into(),
            SaveKind::Note => "save_note".into(),
        }),
        code: None,
        rule: None,
    }
}

/// What a Save card shows, read from the approval's stored input (JSON text): `Some` only for the
/// `save_table` tool with a well-formed input, else `None`.
pub fn save_info(tool: &str, input_json: &str) -> Option<SaveInfo> {
    if tool != TOOL {
        return None;
    }
    let v: Value = serde_json::from_str(input_json).ok()?;
    let kind = match v["kind"].as_str()? {
        "csv" => SaveKind::Csv,
        "note" => SaveKind::Note,
        _ => return None,
    };
    let n = |key: &str| v[key].as_u64().map(|n| n.min(u64::from(u32::MAX)) as u32);
    Some(SaveInfo {
        kind,
        path: v["target"].as_str()?.to_string(),
        rows: n("rows")?.saturating_sub(1),
        columns: n("columns")?,
        bytes: n("bytes")?,
        guarded_cells: n("guarded_cells")?,
        replaces: v["replaces"].as_bool().unwrap_or(false),
        synced: v["synced"].as_bool().unwrap_or(false),
    })
}

/// Table number `table_no` of `answer`, made again from the stored text, with its CSV. `order` is the
/// data rows as the user sorted them (0 is the first row under the header). An error says why there is
/// no such table, or why the order isn't one of its rows.
pub fn derive(
    answer: &str,
    table_no: usize,
    order: Option<&[u32]>,
) -> Result<(Table, String), String> {
    let mut table = tables(answer)
        .into_iter()
        .nth(table_no)
        .ok_or_else(|| format!("table {} isn't in that answer", table_no + 1))?;
    if let Some(order) = order {
        table.rows = reordered(table.rows, order)?;
    }
    let csv = to_csv(&table);
    Ok((table, csv))
}

/// `rows` with the data rows (all but the first, the header) in `order`: every data row, each once.
fn reordered(mut rows: Vec<Vec<String>>, order: &[u32]) -> Result<Vec<Vec<String>>, String> {
    let refuse = || "that row order isn't this table's rows".to_string();
    let mut data: Vec<Option<Vec<String>>> = rows
        .split_off(rows.len().min(1))
        .into_iter()
        .map(Some)
        .collect();
    if order.len() != data.len() {
        return Err(refuse());
    }
    for &i in order {
        // A row already taken, or one the table doesn't have.
        let row = data.get_mut(i as usize).and_then(Option::take);
        rows.push(row.ok_or_else(refuse)?);
    }
    Ok(rows)
}

/// The row order on the card `approved`, if it has one; anything but a list of row numbers is refused.
fn card_order(approved: &Value) -> Result<Option<Vec<u32>>, String> {
    let Some(order) = approved.get("order") else {
        return Ok(None);
    };
    order
        .as_array()
        .and_then(|a| {
            a.iter()
                .map(|n| n.as_u64().and_then(|n| u32::try_from(n).ok()))
                .collect::<Option<Vec<u32>>>()
        })
        .map(Some)
        .ok_or_else(|| "the card's row order can't be read".to_string())
}

/// At the write: the text to write for `approved` (the card's input), made again from `answer`. Refuses
/// when the table, its size or its row count is not what the user saw on the card.
pub fn text_for_write(answer: &str, approved: &Value) -> Result<String, String> {
    if approved["kind"] != "csv" {
        return Err("that card is not for a CSV file".into());
    }
    let table_no = approved["table"]
        .as_u64()
        .ok_or("the card has no table number")? as usize;
    let (table, csv) = derive(answer, table_no, card_order(approved)?.as_deref())?;
    if approved["rows"].as_u64() != Some(table.rows.len() as u64)
        || approved["bytes"].as_u64() != Some(csv.len() as u64)
    {
        return Err("the table changed since you were asked".into());
    }
    Ok(csv)
}

/// At the write of a note: the `write_note` input made again from `answer`, refused when the table, its
/// row count or its size is not what the user saw on the card.
pub fn note_for_write(answer: &str, approved: &Value) -> Result<Value, String> {
    if approved["kind"] != "note" {
        return Err("that card is not for a note".into());
    }
    let table_no = approved["table"]
        .as_u64()
        .ok_or("the card has no table number")? as usize;
    let name = approved["target"]
        .as_str()
        .ok_or("the card has no note name")?;
    let (table, _) = derive(answer, table_no, card_order(approved)?.as_deref())?;
    let input = note_input(name, &table);
    let bytes = input["body"].as_str().map_or(0, str::len) as u64;
    if approved["rows"].as_u64() != Some(table.rows.len() as u64)
        || approved["bytes"].as_u64() != Some(bytes)
    {
        return Err("the table changed since you were asked".into());
    }
    Ok(input)
}

/// Writes `text` to `path` (a `.csv` name only) through a temp file in the same folder and a rename, so
/// a failed write never leaves half a file and an existing file the user chose to replace is replaced
/// whole. The temp file is removed on failure.
pub fn write_csv(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let is_csv = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    if !is_csv {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "a CSV file name ends in .csv",
        ));
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{n}.new.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    std::fs::write(&tmp, text.as_bytes())?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The input of `tools::run write_note` for a table: a pipe table (`|` in a cell escaped), under `name`.
pub fn note_input(name: &str, table: &Table) -> Value {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let cell = |c: &String| c.replace('|', "\\|").replace(['\r', '\n'], " ");
    let mut body = String::new();
    for (i, row) in table.rows.iter().enumerate() {
        body.push_str(&line(row.iter().map(cell).collect()));
        if i == 0 {
            body.push_str(&line(vec!["---".to_string(); row.len()]));
        }
    }
    json!({"name": name, "body": body})
}

/// `base` if no note has that name, else `base (2)`, `base (3)`...
pub fn unique_note_name(existing: &[String], base: &str) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while existing.contains(&name) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str =
        "Totals:\n\n| Name | Total |\n|---|---|\n| Ann | 3 |\n| =Bo | 5 |\n\nDone.";

    fn first() -> Table {
        tables(ANSWER).remove(0)
    }

    // ---- the card

    #[test]
    fn the_card_input_holds_target_table_rows_and_size() {
        let t = first();
        let csv = to_csv(&t);
        let v = card_input(SaveKind::Csv, "C:\\Users\\a\\totals.csv", 0, &t, false);
        assert_eq!(v["kind"], "csv");
        assert_eq!(v["target"], "C:\\Users\\a\\totals.csv");
        assert_eq!(v["table"], 0);
        assert_eq!(v["rows"], 3);
        assert_eq!(v["bytes"], csv.len());
    }

    #[test]
    fn the_card_is_a_save_table_request_that_names_file_rows_and_size() {
        let t = first();
        let r = card(
            "save-1",
            "j1",
            SaveKind::Csv,
            "C:\\x\\totals.csv",
            0,
            &t,
            false,
        );
        assert_eq!(r.id, "save-1");
        assert_eq!(r.job, "j1");
        assert_eq!(r.tool, TOOL);
        assert_eq!(r.tool, "save_table");
        assert_eq!(
            r.input,
            card_input(SaveKind::Csv, "C:\\x\\totals.csv", 0, &t, false)
        );
        assert!(r.summary.contains("C:\\x\\totals.csv"), "{}", r.summary);
        assert!(
            r.summary.contains("2 rows"),
            "data rows, not the header: {}",
            r.summary
        );
        assert!(
            r.summary.contains(&format!("{} bytes", to_csv(&t).len())),
            "{}",
            r.summary
        );
        assert!(!r.risky, "a save the user just picked is not risky");
    }

    #[test]
    fn a_note_card_says_note_and_names_the_note() {
        let t = first();
        let r = card(
            "save-2",
            "j1",
            SaveKind::Note,
            "Saved table 1",
            0,
            &t,
            false,
        );
        assert_eq!(r.input["kind"], "note");
        assert!(r.summary.to_lowercase().contains("note"), "{}", r.summary);
        assert!(r.summary.contains("Saved table 1"), "{}", r.summary);
    }

    #[test]
    fn the_card_input_counts_columns_guarded_cells_and_says_whether_it_replaces() {
        let t = first();
        let v = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(v["columns"], 2);
        assert_eq!(
            v["guarded_cells"], 1,
            "only =Bo is guarded; 3 and 5 are plain numbers"
        );
        assert_eq!(v["replaces"], false);
        assert_eq!(
            card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, true)["replaces"],
            true
        );
    }

    #[test]
    fn the_card_names_its_kind_in_its_action() {
        let t = first();
        let csv = card("s1", "j1", SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(csv.action.as_deref(), Some("save_csv"));
        let note = card("s2", "j1", SaveKind::Note, "Saved table 1", 0, &t, false);
        assert_eq!(note.action.as_deref(), Some("save_note"));
    }

    #[test]
    fn save_info_reads_the_facts_from_the_stored_input() {
        let t = first();
        let r = card("s1", "j1", SaveKind::Csv, "C:\\x\\a.csv", 0, &t, true);
        let info = save_info(TOOL, &r.input.to_string()).unwrap();
        assert_eq!(
            info,
            SaveInfo {
                kind: SaveKind::Csv,
                path: "C:\\x\\a.csv".into(),
                rows: 2,
                columns: 2,
                bytes: to_csv(&t).len() as u32,
                guarded_cells: 1,
                replaces: true,
                // A card stored without the flag claims no upload; only unreleased builds made one.
                synced: false,
            }
        );
        let n = card("s2", "j1", SaveKind::Note, "Saved table 1", 0, &t, false);
        assert_eq!(
            save_info(TOOL, &n.input.to_string()).unwrap().kind,
            SaveKind::Note
        );
    }

    #[test]
    fn save_info_is_none_for_other_tools_and_for_bad_input() {
        let t = first();
        let r = card("s1", "j1", SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(save_info("write_note", &r.input.to_string()), None);
        assert_eq!(save_info(TOOL, "not json"), None);
        assert_eq!(save_info(TOOL, "{\"kind\":\"csv\"}"), None);
        assert_eq!(save_info(TOOL, "{\"kind\":\"zip\",\"target\":\"x\"}"), None);
    }

    /// The pending list carries it: the UI draws the Save card from `RequestRow.save`.
    #[test]
    fn a_pending_save_request_carries_its_save_facts_and_others_do_not() {
        use crate::agent::approvals::{
            self,
            tests::{db, req, t0},
        };
        let conn = db();
        let t = first();
        let r = card("s1", "j1", SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        approvals::open(&conn, &r, t0()).unwrap();
        approvals::open(
            &conn,
            &req("w1", "j2", "write_note", json!({"name": "n"})),
            t0(),
        )
        .unwrap();
        let rows = approvals::pending(&conn, t0()).unwrap();
        let save = rows.iter().find(|x| x.id == "s1").unwrap();
        assert_eq!(save.save.as_ref().map(|s| s.rows), Some(2));
        assert_eq!(save.action.as_deref(), Some("save_csv"));
        assert!(rows.iter().find(|x| x.id == "w1").unwrap().save.is_none());
    }

    // ---- derive and the write check

    #[test]
    fn derive_finds_the_table_again_and_its_csv() {
        let (t, csv) = derive(ANSWER, 0, None).unwrap();
        assert_eq!(t, first());
        assert_eq!(csv, "\u{FEFF}Name,Total\r\nAnn,3\r\n'=Bo,5\r\n");
    }

    #[test]
    fn derive_refuses_a_table_that_is_not_there() {
        assert!(derive(ANSWER, 1, None).is_err());
        assert!(derive("no tables", 0, None).is_err());
    }

    #[test]
    fn the_write_text_is_made_again_from_the_answer_and_matches_the_card() {
        let t = first();
        let approved = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(
            text_for_write(ANSWER, &approved).unwrap(),
            "\u{FEFF}Name,Total\r\nAnn,3\r\n'=Bo,5\r\n"
        );
    }

    #[test]
    fn a_changed_table_is_not_written() {
        let t = first();
        let approved = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        let changed = ANSWER.replace("| Ann | 3 |", "| Ann | 4000000 |");
        assert!(text_for_write(&changed, &approved).is_err());
        let fewer = ANSWER.replace("| =Bo | 5 |\n", "");
        assert!(text_for_write(&fewer, &approved).is_err());
    }

    #[test]
    fn a_card_that_lies_about_its_size_is_not_written() {
        let t = first();
        let mut approved = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        approved["bytes"] = json!(1);
        assert!(text_for_write(ANSWER, &approved).is_err());
    }

    #[test]
    fn a_card_without_a_table_number_is_not_written() {
        assert!(text_for_write(ANSWER, &json!({"kind": "csv"})).is_err());
    }

    #[test]
    fn the_note_text_is_made_again_from_the_answer_and_matches_the_card() {
        let t = first();
        let approved = card_input(SaveKind::Note, "Saved table 1", 0, &t, false);
        let v = note_for_write(ANSWER, &approved).unwrap();
        assert_eq!(v, note_input("Saved table 1", &t));
    }

    #[test]
    fn a_changed_table_or_a_csv_card_is_not_written_as_a_note() {
        let t = first();
        let approved = card_input(SaveKind::Note, "Saved table 1", 0, &t, false);
        let changed = ANSWER.replace("| Ann | 3 |", "| Ann | 4000000 |");
        assert!(note_for_write(&changed, &approved).is_err());
        let csv = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert!(note_for_write(ANSWER, &csv).is_err());
        assert!(note_for_write(ANSWER, &json!({"kind": "note"})).is_err());
    }

    #[test]
    fn the_card_counts_guarded_cells_not_cells_that_start_like_a_formula() {
        let t = tables("| a | b | c |\n|---|---|---|\n| -5 | +3 | =x |").remove(0);
        let v = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(v["guarded_cells"], 1);
    }

    #[test]
    fn a_note_card_counts_no_guarded_cells_because_a_note_is_not_guarded() {
        let v = card_input(SaveKind::Note, "Saved table 1", 0, &first(), false);
        assert_eq!(v["guarded_cells"], 0);
    }

    #[test]
    fn the_csv_file_starts_with_the_utf8_mark_and_the_card_size_counts_it() {
        let t = tables("| Name |\n|---|\n| Zo\u{eb} |").remove(0);
        let v = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv");
        write_csv(&path, &to_csv(&t)).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(&bytes[3..], "Name\r\nZo\u{eb}\r\n".as_bytes());
        assert_eq!(v["bytes"], bytes.len());
    }

    #[test]
    fn a_note_keeps_the_raw_markdown_and_the_csv_holds_the_words_on_screen() {
        let answer = "| h |\n|---|\n| **=1+1** |\n| [t](u) |";
        let t = tables(answer).remove(0);
        let note = note_input("n", &t);
        assert_eq!(note["body"], "| h |\n| --- |\n| **=1+1** |\n| [t](u) |\n");
        assert_eq!(to_csv(&t), "\u{FEFF}h\r\n'=1+1\r\nt (u)\r\n");
        let v = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        assert_eq!(v["guarded_cells"], 1, "counted on the text that is written");
    }

    // ---- d326: the order the user sees

    const SWAPPED: &str = "\u{FEFF}Name,Total\r\n'=Bo,5\r\nAnn,3\r\n";

    #[test]
    fn a_row_order_moves_the_data_rows_and_leaves_the_header() {
        let (t, csv) = derive(ANSWER, 0, Some(&[1, 0])).unwrap();
        assert_eq!(t.rows[0], ["Name", "Total"]);
        assert_eq!(csv, SWAPPED);
    }

    #[test]
    fn only_an_exact_reordering_of_the_rows_is_taken() {
        let bad: [&[u32]; 8] = [
            &[],
            &[0],
            &[0, 0],
            &[1, 1],
            &[0, 2],
            &[0, 1, 0],
            &[0, 1, 2],
            &[u32::MAX, 0],
        ];
        for order in bad {
            assert!(derive(ANSWER, 0, Some(order)).is_err(), "{order:?}");
        }
        assert_eq!(
            derive(ANSWER, 0, Some(&[0, 1])).unwrap(),
            derive(ANSWER, 0, None).unwrap()
        );
    }

    #[test]
    fn the_write_follows_the_order_on_the_card() {
        let t = first();
        let mut approved = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
        approved["order"] = json!([1, 0]);
        assert_eq!(text_for_write(ANSWER, &approved).unwrap(), SWAPPED);
        let mut note = card_input(SaveKind::Note, "Saved table 1", 0, &t, false);
        note["order"] = json!([1, 0]);
        assert_eq!(
            note_for_write(ANSWER, &note).unwrap()["body"],
            "| Name | Total |\n| --- | --- |\n| =Bo | 5 |\n| Ann | 3 |\n"
        );
    }

    #[test]
    fn a_card_with_a_bad_order_writes_nothing() {
        let t = first();
        for bad in [
            json!([0, 0]),
            json!([0]),
            json!("1,0"),
            json!([-1, 0]),
            json!([0.5, 1]),
        ] {
            let mut approved = card_input(SaveKind::Csv, "C:\\x\\a.csv", 0, &t, false);
            approved["order"] = bad.clone();
            assert!(text_for_write(ANSWER, &approved).is_err(), "{bad}");
        }
    }

    // ---- the file

    #[test]
    fn write_csv_writes_the_exact_text_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("totals.csv");
        write_csv(&p, "a,b\r\n1,2\r\n").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"a,b\r\n1,2\r\n");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["totals.csv".to_string()]);
    }

    #[test]
    fn write_csv_replaces_a_file_the_user_chose_to_replace_whole() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("totals.csv");
        std::fs::write(&p, "old old old old old old old old").unwrap();
        write_csv(&p, "new\r\n").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new\r\n");
    }

    #[test]
    fn write_csv_only_writes_csv_names() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["totals.txt", "totals", "totals.csv.exe", "totals.CSV.lnk"] {
            let p = dir.path().join(name);
            assert!(write_csv(&p, "x").is_err(), "{name}");
            assert!(!p.exists(), "{name}");
        }
        assert!(write_csv(&dir.path().join("UPPER.CSV"), "x").is_ok());
    }

    #[test]
    fn write_csv_into_a_missing_folder_fails_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nope").join("a.csv");
        assert!(write_csv(&p, "x").is_err());
        assert!(!dir.path().join("nope").exists());
    }

    // ---- the note path

    #[test]
    fn a_note_holds_the_table_as_a_pipe_table_with_pipes_escaped() {
        let t = Table {
            rows: vec![
                vec!["Cmd".into(), "Note".into()],
                vec!["a | b".into(), "ok".into()],
            ],
        };
        let v = note_input("Saved table 1", &t);
        assert_eq!(v["name"], "Saved table 1");
        assert_eq!(
            v["body"],
            "| Cmd | Note |\n| --- | --- |\n| a \\| b | ok |\n"
        );
        // It reads back as the same table.
        let again = tables(v["body"].as_str().unwrap());
        assert_eq!(again, vec![t]);
    }

    #[test]
    fn a_note_name_is_made_unique_with_a_number() {
        let none: Vec<String> = vec![];
        assert_eq!(unique_note_name(&none, "Saved table 1"), "Saved table 1");
        let one = vec!["Saved table 1".to_string()];
        assert_eq!(unique_note_name(&one, "Saved table 1"), "Saved table 1 (2)");
        let two = vec!["Saved table 1".to_string(), "Saved table 1 (2)".to_string()];
        assert_eq!(unique_note_name(&two, "Saved table 1"), "Saved table 1 (3)");
    }
}
