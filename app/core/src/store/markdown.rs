//! The Markdown folder: the notes index (FTS5) and the re-index at startup.

use super::db::Db;
use std::path::Path;

/// Adds or replaces one Markdown file in the notes index. The title is its first `# ` heading, else
/// the file name.
pub fn index_note(db: &Db, path: &Path) -> anyhow::Result<()> {
    let body = std::fs::read_to_string(path)?;
    let title = body
        .lines()
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
        .unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    db.with_conn(|c| store_note(c, path, &title, &body))
}

/// `index_note`'s write: the file's copy in the notes index, replaced by `title` and `body` as read.
/// vc-b8-reindex-L2: only if the file is still there once the write lock is held (its first
/// DELETE takes it). A meeting's delete takes its files first and then their copies, under the
/// same lock: a file gone by then gets no copy back, and one that goes later loses it to the
/// delete, which waits for this write.
pub(crate) fn store_note(
    c: &mut rusqlite::Connection,
    path: &Path,
    title: &str,
    body: &str,
) -> anyhow::Result<()> {
    let key = path.to_string_lossy();
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // d279: a note whose file is gone was deleted by the user: its indexed text goes with the copy.
    if !path.exists() {
        crate::store::migrations::drop_backup_of(&tx)?;
    }
    tx.execute("DELETE FROM notes_fts WHERE path = ?1", [&key])?;
    if path.exists() {
        tx.execute(
            "INSERT INTO notes_fts (path, title, body) VALUES (?1, ?2, ?3)",
            rusqlite::params![key, title, body],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Rebuilds the notes index from every `.md` file under `dir` (recursively), in chunks
/// (`reindex_in_chunks`).
pub fn reindex(db: &Db, dir: &Path) -> anyhow::Result<usize> {
    reindex_in_chunks(db, dir, CHUNK, &mut || {})
}

/// How long one chunk of the reindex holds the write lock and the store's connection (B8).
const CHUNK: std::time::Duration = std::time::Duration::from_millis(50);

/// B8: the reindex at work mode On holds the write lock, and the store's one connection, only in
/// short chunks: every sync command on the main thread waits on them, so a long hold would show
/// the window as not responding. The old index is set aside under another name in one short
/// step (`set_aside`), so the notes index is empty at once, then cleared a chunk of `budget` at
/// a time (`clear_chunk`), with secure_delete zeroing what it frees, and dropped. Then each note
/// is indexed in its own short write, and the log is emptied (`empty_the_log`), so no copy of a
/// removed note is left. `between` runs after each chunk and each note (a test's probe).
pub(crate) fn reindex_in_chunks(
    db: &Db,
    dir: &Path,
    budget: std::time::Duration,
    between: &mut dyn FnMut(),
) -> anyhow::Result<usize> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&p, out),
                Ok(t)
                    if t.is_file()
                        && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")) =>
                {
                    out.push(p)
                }
                _ => {}
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, &mut files);
    // An old index a crash left set aside goes first.
    while db.with_conn(|c| clear_chunk(c, budget))? {
        between();
    }
    db.with_conn(set_aside)?;
    between();
    while db.with_conn(|c| clear_chunk(c, budget))? {
        between();
    }
    between();
    let mut n = 0;
    for f in &files {
        match index_note(db, f) {
            Ok(()) => n += 1,
            // A note that isn't UTF-8 or can't be read is skipped, not fatal.
            Err(e) => log::warn!("notes index: skipping {}: {e:#}", f.display()),
        }
        between();
    }
    db.with_conn(|c| empty_the_log(c))?;
    Ok(n)
}

/// The name the old index is set aside under while it is cleared (`reindex_in_chunks`).
pub(crate) const SET_ASIDE: &str = "notes_fts_old";

/// B8: renames the notes index aside (`SET_ASIDE`) and makes a new, empty one from its own
/// definition and settings (its secure-delete among them), in one short transaction.
pub(crate) fn set_aside(c: &mut rusqlite::Connection) -> anyhow::Result<()> {
    let sql: String = c.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'notes_fts'",
        [],
        |r| r.get(0),
    )?;
    let settings: Vec<(String, rusqlite::types::Value)> = c
        .prepare("SELECT k, v FROM notes_fts_config WHERE k <> 'version'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(&format!("ALTER TABLE notes_fts RENAME TO {SET_ASIDE}"))?;
    tx.execute_batch(&sql)?;
    for (k, v) in &settings {
        tx.execute(
            "INSERT INTO notes_fts (notes_fts, rank) VALUES (?1, ?2)",
            rusqlite::params![k, v],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// B8: clears the set-aside index for at most about `budget`, a few rows of its tables per
/// statement, with secure_delete (`apply_all`) zeroing what it frees; once they are empty, drops
/// it. True while there is more to clear; false once it's gone, or if there was none.
fn clear_chunk(c: &mut rusqlite::Connection, budget: std::time::Duration) -> anyhow::Result<bool> {
    let began = std::time::Instant::now();
    // The check holds the write lock (an IMMEDIATE transaction): a meeting's delete drops the
    // set-aside on its own connection (vc-b8-delete-M1), never between the check and the clear.
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let there: bool = tx.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [SET_ASIDE],
        |r| r.get(0),
    )?;
    if !there {
        return Ok(false);
    }
    for table in ["data", "content", "docsize"] {
        let table = format!("{SET_ASIDE}_{table}");
        loop {
            if began.elapsed() >= budget {
                tx.commit()?;
                return Ok(true);
            }
            let cleared = tx.execute(
                &format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} LIMIT 4)"),
                [],
            )?;
            if cleared == 0 {
                break;
            }
        }
    }
    tx.execute_batch(&format!(
        "DELETE FROM {SET_ASIDE}_idx; DROP TABLE {SET_ASIDE};"
    ))?;
    tx.commit()?;
    Ok(false)
}

/// B8: the meeting prefs key that says the log still holds copies the reindex removed, so the
/// meetings' scrub tick (every 5 s) empties it (`MeetingDb::retry_scrub`).
pub(crate) const CHECKPOINT_PENDING: &str = "checkpoint_pending";

/// B8: empties the log (-wal), which still holds copies of the old index's pages, into the
/// database and truncates it. It waits only a moment for readers, holding the write lock as it
/// does; still busy, the meetings' scrub tick (every 5 s) does it, never waiting for a reader (`CHECKPOINT_PENDING`).
fn empty_the_log(c: &rusqlite::Connection) -> anyhow::Result<()> {
    c.busy_timeout(std::time::Duration::from_secs(1))?;
    let busy = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    });
    c.busy_timeout(super::migrations::BUSY_TIMEOUT)?;
    if busy? != 0 {
        log::warn!("notes index: the log is in use; it is emptied within a minute");
        c.execute(
            "INSERT INTO meeting_prefs (key, value) VALUES (?1, '1') \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [CHECKPOINT_PENDING],
        )?;
    }
    Ok(())
}

/// The paths of notes matching a full-text query, best match first.
pub fn search(db: &Db, query: &str) -> anyhow::Result<Vec<String>> {
    // Each word becomes a quoted FTS5 string, so user text never reaches the query syntax.
    let q = query
        .split_whitespace()
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ");
    if q.is_empty() {
        return Ok(Vec::new());
    }
    // d197 (b): on the read connection, so a search never waits for a write or the reindex.
    db.with_reader(|c| {
        let mut st =
            c.prepare("SELECT path FROM notes_fts WHERE notes_fts MATCH ?1 ORDER BY rank")?;
        let rows = st
            .query_map([q], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::tests::temp_db;

    /// vc-t17-del-M2 follow-up: with the index's secure-delete on (`apply_all`), a plain delete of
    /// the whole index takes it apart entry by entry and holds the write lock throughout (48 s for
    /// 300 meetings and 238 s for 1500, here). A reindex sets it aside and clears that instead
    /// (B8), at least five times faster, and leaves it empty with its secure-delete still on.
    #[test]
    fn a_reindex_clears_the_index_in_one_go() {
        fn filled() -> rusqlite::Connection {
            let mut c = rusqlite::Connection::open_in_memory().unwrap();
            crate::store::migrations::apply_all(&mut c).unwrap();
            let mut seed: u64 = 7;
            let mut word = || {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                format!("w{}x", (seed >> 33) % 5000)
            };
            let tx = c.transaction().unwrap();
            for i in 0..200 {
                let body: Vec<String> = (0..2000).map(|_| word()).collect();
                tx.execute(
                    "INSERT INTO notes_fts (path, title, body) VALUES (?1, 't', ?2)",
                    rusqlite::params![format!("n{i}.md"), body.join(" ")],
                )
                .unwrap();
            }
            tx.commit().unwrap();
            c
        }
        let slow = filled();
        let began = std::time::Instant::now();
        slow.execute("DELETE FROM notes_fts", []).unwrap();
        let one_by_one = began.elapsed();
        let mut fast = filled();
        let began = std::time::Instant::now();
        set_aside(&mut fast).unwrap();
        while clear_chunk(&mut fast, CHUNK).unwrap() {}
        let in_one_go = began.elapsed();
        assert!(
            in_one_go * 5 < one_by_one,
            "cleared in {in_one_go:?}; a plain delete took {one_by_one:?}"
        );
        let left: i64 = fast
            .query_row("SELECT count(*) FROM notes_fts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let on: i64 = fast
            .query_row(
                "SELECT v FROM notes_fts_config WHERE k = 'secure-delete'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(on, 1);
    }

    /// Writes `count` notes of `words` words each (no two alike) under `dir`.
    fn notes(dir: &Path, count: usize, words: usize) {
        std::fs::create_dir_all(dir).unwrap();
        let mut seed: u64 = 11;
        for i in 0..count {
            let body: Vec<String> = (0..words)
                .map(|_| {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    format!("w{}x", (seed >> 33) % 5000)
                })
                .collect();
            std::fs::write(dir.join(format!("n{i}.md")), body.join(" ")).unwrap();
        }
    }

    /// Which of the database's files hold `text`.
    fn holding(data: &Path, text: &str) -> Vec<&'static str> {
        ["whisper.db", "whisper.db-wal", "whisper.db-shm"]
            .into_iter()
            .filter(|f| {
                std::fs::read(data.join(f))
                    .is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes()))
            })
            .collect()
    }

    /// B8 (the Planner): the reindex at work mode On holds the write lock in short chunks, so a
    /// writer waiting on it (every sync command on the main thread) gets in between them. A
    /// writer that doesn't wait at all gets the lock between every two chunks, there are many
    /// chunks, and none takes 250 ms or more; the index is whole after it.
    #[test]
    fn a_reindex_lets_a_waiting_writer_in_between_chunks() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("docs").join("notes");
        notes(&dir, 120, 1500);
        reindex(&db, &dir).unwrap();
        let probe = rusqlite::Connection::open(tmp.path().join("data").join("whisper.db")).unwrap();
        probe.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut gaps = Vec::new();
        let mut last = std::time::Instant::now();
        let n = reindex_in_chunks(&db, &dir, std::time::Duration::from_millis(1), &mut || {
            gaps.push(last.elapsed());
            probe
                .execute_batch("BEGIN IMMEDIATE; COMMIT;")
                .expect("the write lock is free between chunks");
            last = std::time::Instant::now();
        })
        .unwrap();
        assert_eq!(n, 120);
        assert!(gaps.len() >= 120, "{} chunks", gaps.len());
        let longest = gaps.iter().max().unwrap();
        assert!(
            *longest < std::time::Duration::from_millis(250),
            "a chunk took {longest:?}"
        );
        assert!(
            !search(&db, "w17x").unwrap().is_empty(),
            "the index is whole"
        );
        let set_aside: i64 = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name LIKE 'notes_fts_old%'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(set_aside, 0, "the old index is gone");
    }

    /// B8 (the Planner): after a reindex, a note that was removed is in none of the database's
    /// files: not the index, not the log (-wal), not the free pages.
    #[test]
    fn a_reindex_leaves_no_copy_of_a_removed_note() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("docs").join("notes");
        notes(&dir, 30, 500);
        let gone = dir.join("gone.md");
        std::fs::write(&gone, "# Gone\nVrbltqzwmarker Quillfeather").unwrap();
        reindex(&db, &dir).unwrap();
        let data = tmp.path().join("data");
        assert!(!holding(&data, "Quillfeather").is_empty());
        std::fs::remove_file(&gone).unwrap();
        reindex(&db, &dir).unwrap();
        assert!(search(&db, "Quillfeather").unwrap().is_empty());
        assert_eq!(holding(&data, "Quillfeather"), Vec::<&str>::new());
        assert_eq!(holding(&data, "bltqzwmarker"), Vec::<&str>::new());
    }

    /// vc-b8-reindex-L2: a note read for the index, then deleted before its write (a meeting's
    /// delete takes its files, then their copies in the index), isn't put back: its words would
    /// stay in the index and the database's files after the meeting is gone.
    #[test]
    fn a_note_deleted_after_its_read_is_not_put_back() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("docs").join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("gone.md");
        std::fs::write(&note, "# Gone\nQuillfeather the aubergine").unwrap();
        let body = std::fs::read_to_string(&note).unwrap();
        std::fs::remove_file(&note).unwrap();
        db.with_conn(|c| store_note(c, &note, "Gone", &body))
            .unwrap();
        assert!(search(&db, "Quillfeather").unwrap().is_empty());
        assert_eq!(
            holding(&tmp.path().join("data"), "Quillfeather"),
            Vec::<&str>::new()
        );
    }

    /// d279: a note the user deleted takes the pre-update copy of the database with it.
    #[test]
    fn indexing_a_deleted_note_removes_the_database_copy() {
        let (db, tmp) = temp_db();
        let note = tmp.path().join("docs").join("gone.md");
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        db.with_conn(|c| store_note(c, &note, "Gone", "x")).unwrap();
        assert!(!copy.exists());
    }

    #[test]
    fn fts_finds_note() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("docs").join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("acme.md");
        std::fs::write(&note, "# Acme call\nSend the invoice by Friday.\n").unwrap();
        std::fs::write(dir.join("other.md"), "# Lunch\nTacos.\n").unwrap();

        index_note(&db, &note).unwrap();
        assert_eq!(search(&db, "invoice").unwrap(), [note.to_string_lossy()]);
        assert!(search(&db, "tacos").unwrap().is_empty(), "not indexed yet");
    }

    #[test]
    fn reindex_replaces_not_duplicates() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("docs");
        std::fs::create_dir_all(dir.join("meetings")).unwrap();
        std::fs::write(dir.join("a.md"), "invoice").unwrap();
        std::fs::write(dir.join("meetings").join("b.md"), "invoice too").unwrap();
        std::fs::write(dir.join("c.txt"), "invoice").unwrap();
        assert_eq!(reindex(&db, &dir).unwrap(), 2);
        assert_eq!(reindex(&db, &dir).unwrap(), 2);
        assert_eq!(search(&db, "invoice").unwrap().len(), 2);
    }

    /// User text reaches FTS5's query syntax; quotes or operators must not make it fail.
    #[test]
    fn search_takes_any_text() {
        let (db, _tmp) = temp_db();
        for q in ["\"", "a AND", "(x", "NEAR(", "*", ""] {
            assert!(search(&db, q).is_ok(), "{q:?}");
        }
    }

    /// vc-b8-delete-M1: a meeting's delete drops the set-aside index on its own connection, and
    /// may do so just as a clear chunk starts. The chunk sees it gone (its check is inside the
    /// write lock) rather than failing on a table that no longer exists, and the reindex finishes.
    #[test]
    fn a_clear_whose_set_aside_is_dropped_meanwhile_still_finishes() {
        let (db, tmp) = temp_db();
        let notes = tmp.path().join("docs");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("a.md"), "# A\nquillfeather notes").unwrap();
        assert_eq!(reindex(&db, &notes).unwrap(), 1);
        db.with_conn(set_aside).unwrap();
        let other = rusqlite::Connection::open(tmp.path().join("data").join("whisper.db")).unwrap();
        other
            .execute_batch(&format!("BEGIN IMMEDIATE; DROP TABLE {SET_ASIDE};"))
            .unwrap();
        std::thread::scope(|s| {
            let clear = s.spawn(|| db.with_conn(|c| clear_chunk(c, CHUNK)));
            std::thread::sleep(std::time::Duration::from_millis(300));
            other.execute_batch("COMMIT").unwrap();
            let cleared = clear.join().unwrap();
            assert!(matches!(cleared, Ok(false)), "{cleared:?}");
        });
        assert_eq!(reindex(&db, &notes).unwrap(), 1);
        assert_eq!(search(&db, "quillfeather").unwrap().len(), 1);
    }
}
