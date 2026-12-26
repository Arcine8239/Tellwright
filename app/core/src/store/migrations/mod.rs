//! Per-feature schema migrations. Each feature keeps its own append-only list and its own
//! version in `schema_versions`, so one feature can add a migration without renumbering another's.

pub mod agent;
pub mod base;
pub mod meeting;
pub mod runtime;
pub mod words;

use rusqlite::{Connection, OptionalExtension};

type Feature = (&'static str, &'static [&'static str]);

fn features() -> [Feature; 5] {
    [
        ("base", base::list()),
        ("runtime", runtime::list()),
        ("meeting", meeting::list()),
        ("agent", agent::list()),
        ("words", words::list()),
    ]
}

/// Applies every feature's pending migrations in one transaction, together with the bookkeeping
/// (creating `schema_versions`, adopting Handy's `user_version`): a crash or a failing migration
/// leaves the database exactly as it was (M2, Verification B's scaffold review).
pub fn apply_all(conn: &mut Connection) -> anyhow::Result<()> {
    // d213: set first, so the migrations' own IMMEDIATE begin waits out another write too.
    conn.busy_timeout(BUSY_TIMEOUT)?;
    apply_guarded(conn, &features())
}

/// What this start found about the pre-migration copy.
enum FoundCopy {
    /// This start made one, to protect the migrations it is about to run.
    Made(std::path::PathBuf),
    /// One is left from an earlier start (a kill before a clean exit): it goes, but only once this
    /// database has opened cleanly (d282).
    Stale(std::path::PathBuf),
    None,
}

/// The open (the migrations and the connection's settings) with the pre-migration copy around it: a
/// copy is made first and, once the migrations are in, is good to remove at a clean exit; it is kept
/// (with its path in the error) if they fail. An earlier start's copy goes only after this open
/// succeeds, and never in the start that made it.
fn apply_guarded(conn: &mut Connection, features: &[Feature]) -> anyhow::Result<()> {
    let _one_open = OPENING.lock().unwrap_or_else(|p| p.into_inner());
    let copy = guard_pending(conn, features)?;
    match apply(conn, features).and_then(|()| secure_deletes(conn)) {
        Ok(()) => {
            match copy {
                FoundCopy::Made(dest) => {
                    for (path, migrated) in backed_up().iter_mut() {
                        if *path == dest {
                            *migrated = true;
                        }
                    }
                }
                FoundCopy::Stale(dest) => {
                    if let Err(e) = remove_copy(&dest) {
                        log::warn!("the previous database backup wasn't removed: {e}");
                    }
                }
                FoundCopy::None => {}
            }
            Ok(())
        }
        Err(e) => match copy {
            FoundCopy::Made(dest) | FoundCopy::Stale(dest) if dest.exists() => anyhow::bail!(
                "{e:#}. A copy of your data from before the update is kept at {}",
                dest.display()
            ),
            _ => Err(e),
        },
    }
}

/// One open at a time in this process (vc-6a-backup-L1), from looking for a pending migration to
/// having applied it. Otherwise a second opener that saw it pending could take its copy after the
/// first had migrated, replacing the old state with the new one. Not `BACKED_UP`, which is taken
/// while this is held.
static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
type Hook = Box<dyn FnOnce()>;

#[cfg(test)]
thread_local! {
    /// Run once by `guard_pending` on this thread, between finding a migration pending and making
    /// the copy.
    static BEFORE_COPY: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
}

/// The copy of whisper.db made before a pending migration is applied, beside the file.
const BACKUP_SUFFIX: &str = ".pre-migration.bak";

/// The copies this process has made, and whether the migrations they protect went in. A later
/// opener in the same start finds nothing pending and must not take the copy away (whisper.db has
/// several openers); no other process opens it through `apply_all` (the sidecar is node, not this
/// library). A copy whose migrations failed is not removed at exit.
static BACKED_UP: std::sync::Mutex<Vec<(std::path::PathBuf, bool)>> =
    std::sync::Mutex::new(Vec::new());

fn backed_up() -> std::sync::MutexGuard<'static, Vec<(std::path::PathBuf, bool)>> {
    BACKED_UP.lock().unwrap_or_else(|p| p.into_inner())
}

/// Where the copy of the database file `db` goes.
pub(crate) fn backup_of(db: &std::path::Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}{BACKUP_SUFFIX}", db.display()))
}

/// The copy's file while it is being written.
fn tmp_of(backup: &std::path::Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.tmp", backup.display()))
}

/// Removes `file`; a file that isn't there is removed already.
fn remove_copy(file: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// d279: the user is deleting something, so the copy made before an update goes NOW, before the
/// delete (a deleted meeting, note or word leaves no copy, d189). If it can't be removed this
/// fails, and the caller deletes nothing.
pub fn drop_backup(db: &std::path::Path) -> anyhow::Result<()> {
    let backup = backup_of(db);
    for file in [tmp_of(&backup), backup.clone()] {
        remove_copy(&file).map_err(|e| {
            anyhow::anyhow!(
                "Couldn't remove the copy of your data made before an update ({}), so nothing was deleted: {e}",
                file.display()
            )
        })?;
    }
    backed_up().retain(|(path, _)| *path != backup);
    Ok(())
}

/// `drop_backup` for the database `conn` has open; an in-memory one has no copy.
pub fn drop_backup_of(conn: &Connection) -> anyhow::Result<()> {
    match conn.path().filter(|p| !p.is_empty()) {
        Some(path) => drop_backup(std::path::Path::new(path)),
        None => Ok(()),
    }
}

/// d279: a clean exit removes the copies this run made whose migrations went in (a failed one's
/// copy stays for the user). What can't be removed now goes at the next start.
pub fn drop_backups_on_exit() {
    exit_drop(|_| true);
}

fn exit_drop(which: impl Fn(&std::path::Path) -> bool) {
    backed_up().retain(|(path, migrated)| {
        if !*migrated || !which(path) {
            return true;
        }
        if let Err(e) = remove_copy(path) {
            log::warn!("the database backup wasn't removed at exit: {e}");
        }
        false
    });
}

/// Whether any feature has a migration this database has not had.
fn pending(conn: &Connection, features: &[Feature]) -> anyhow::Result<bool> {
    let versions: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'schema_versions'",
        [],
        |r| r.get(0),
    )?;
    if !versions {
        return Ok(features.iter().any(|(_, list)| !list.is_empty()));
    }
    for (feature, list) in features {
        let stored: i64 = conn
            .query_row(
                "SELECT version FROM schema_versions WHERE feature = ?1",
                [feature],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if usize::try_from(stored).unwrap_or(usize::MAX) < list.len() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Returns what this start found. The user's data is only ever changed by a migration after a copy of it exists: with a migration
/// pending, a copy of the file is made first (`VACUUM INTO`, a consistent snapshot) beside it, and
/// if that fails nothing is migrated. A database with no tables yet (a new install) has nothing to
/// copy. d279/d282: the copy goes at the first clean exit (`drop_backups_on_exit`), at the next start
/// with nothing pending (only after that start opened cleanly, never in the start that made it), and
/// at once when the user deletes anything (`drop_backup`). A newer copy
/// replaces an older one only once the newer one is whole. In-memory databases have no file and are
/// left alone.
fn guard_pending(conn: &Connection, features: &[Feature]) -> anyhow::Result<FoundCopy> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else {
        return Ok(FoundCopy::None);
    };
    let dest = backup_of(std::path::Path::new(path));
    if !pending(conn, features)? {
        let made_now = backed_up().iter().any(|(p, _)| *p == dest);
        return Ok(if made_now {
            FoundCopy::None
        } else {
            FoundCopy::Stale(dest)
        });
    }
    let has_data: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    )?;
    if !has_data {
        return Ok(FoundCopy::None);
    }
    #[cfg(test)]
    if let Some(hook) = BEFORE_COPY.with(|h| h.borrow_mut().take()) {
        hook();
    }
    let tmp = tmp_of(&dest);
    let made = (|| -> anyhow::Result<()> {
        remove_copy(&tmp)?;
        conn.execute("VACUUM INTO ?1", [tmp.to_string_lossy().as_ref()])?;
        std::fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!(
            "Couldn't back up your data before updating it, so nothing was changed ({e})"
        );
    }
    let mut list = backed_up();
    list.retain(|(p, _)| *p != dest);
    list.push((dest.clone(), false));
    Ok(FoundCopy::Made(dest))
}

/// How long a whisper.db connection waits for another's write lock before its own write fails.
/// A meeting delete's one-time clean-up (`meeting::store`) holds it for seconds on a large
/// library (7.8 s for 1500 one-hour meetings, here), and a write that gives up can be lost: a
/// correction learned from dictation is only logged. Every opener sets it, and `apply_all` too.
pub const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// vc-t17-del-M2 (d189 L1): every whisper.db connection opens through `apply_all`, and each one
/// overwrites what it deletes (secure_delete) rather than leaving it in the file's free space, and
/// the notes index deletes a file's words for good (FTS5's secure-delete), not only marks them. So
/// the app's index rebuilds and a meeting's delete leave no copy of deleted text.
fn secure_deletes(conn: &Connection) -> anyhow::Result<()> {
    conn.pragma_update(None, "secure_delete", 1)?;
    let index: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'notes_fts'",
        [],
        |r| r.get(0),
    )?;
    if index {
        let on: Option<i64> = conn
            .query_row(
                "SELECT v FROM notes_fts_config WHERE k = 'secure-delete'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if on != Some(1) {
            conn.execute(
                "INSERT INTO notes_fts (notes_fts, rank) VALUES ('secure-delete', 1)",
                [],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// How many foreign-key scans this thread has run (a start with nothing pending runs none).
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A row that points at nothing: (child table, rowid, parent, which key).
type Orphan = (String, Option<i64>, String, i64);

/// The rows of the open transaction that point at nothing.
fn orphans(tx: &rusqlite::Transaction) -> anyhow::Result<std::collections::HashSet<Orphan>> {
    #[cfg(test)]
    SCANS.with(|n| n.set(n.get() + 1));
    let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    let mut found = std::collections::HashSet::new();
    while let Some(r) = rows.next()? {
        found.insert((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
    }
    Ok(found)
}

/// Applies the pending migrations with foreign keys OFF, then puts the setting back. A migration may
/// rebuild a table that others point at: with foreign keys ON, dropping the old table
/// runs an implicit DELETE that cascades to every child row. SQLite cannot change the setting inside
/// a transaction, so it is changed here, around the one the migrations run in; if it cannot be turned
/// off (a transaction is already open) nothing is applied.
fn apply(conn: &mut Connection, features: &[Feature]) -> anyhow::Result<()> {
    let was_on: bool = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    if was_on {
        conn.pragma_update(None, "foreign_keys", "OFF")?;
        let still_on: bool = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        anyhow::ensure!(
            !still_on,
            "the migrations need foreign keys off, and a transaction is already open"
        );
    }
    // A panic inside must not leave foreign keys off on a connection the app goes on using.
    let done =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply_in_tx(conn, features)));
    let restored = if was_on {
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(anyhow::Error::from)
    } else {
        Ok(())
    };
    match done {
        Ok(done) => {
            done?;
            restored
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn apply_in_tx(conn: &mut Connection, features: &[Feature]) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Looked at only once a migration is about to run (a start with nothing pending scans nothing),
    // as a set of rows, so an old orphan that is fixed cannot hide a new one.
    let mut orphans_before: Option<std::collections::HashSet<_>> = None;
    let fresh: bool = tx.query_row(
        "SELECT count(*) = 0 FROM sqlite_master WHERE type = 'table' AND name = 'schema_versions'",
        [],
        |r| r.get(0),
    )?;
    // Handy's history database tracked `base` with rusqlite_migration's user_version; adopt it once.
    let adopted: i64 = if fresh {
        tx.query_row("PRAGMA user_version", [], |r| r.get(0))?
    } else {
        0
    };
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_versions (feature TEXT PRIMARY KEY, version INTEGER NOT NULL)",
    )?;
    for (feature, list) in features {
        let stored: i64 = tx
            .query_row(
                "SELECT version FROM schema_versions WHERE feature = ?1",
                [feature],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(if *feature == "base" { adopted } else { 0 });
        let stored = usize::try_from(stored)
            .map_err(|_| anyhow::anyhow!("{feature}: negative schema version {stored}"))?;
        // A database written by a newer app would lose data if this app wrote to it.
        anyhow::ensure!(
            stored <= list.len(),
            "{feature}: database schema version {stored} is newer than this app's {}",
            list.len()
        );
        for sql in &list[stored..] {
            if orphans_before.is_none() {
                orphans_before = Some(orphans(&tx)?);
            }
            tx.execute_batch(sql)
                .map_err(|e| anyhow::anyhow!("{feature} migration failed: {e}"))?;
        }
        tx.execute(
            "INSERT INTO schema_versions (feature, version) VALUES (?1, ?2)
             ON CONFLICT (feature) DO UPDATE SET version = excluded.version",
            rusqlite::params![feature, list.len() as i64],
        )?;
    }
    // With foreign keys off nothing checked what the migrations did: a rebuild that lost or orphaned
    // rows stops here, and the transaction (the whole upgrade) is dropped. Rows that pointed at
    // nothing before this start are not this upgrade's doing and do not stop it.
    if let Some(before) = orphans_before {
        let new = orphans(&tx)?.difference(&before).count();
        anyhow::ensure!(
            new == 0,
            "a migration left {new} rows that point at nothing; the database is unchanged"
        );
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection, feature: &str) -> i64 {
        conn.query_row(
            "SELECT version FROM schema_versions WHERE feature = ?1",
            [feature],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn has_table(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    /// d213 (vc-1a2-deferred-tx-H1): migrations run while another connection holds whisper.db's
    /// write lock wait for it, on a connection that set no wait of its own, instead of failing at
    /// once with "database is locked": the wait is set before they run, and they begin IMMEDIATE.
    #[test]
    fn d213_migrations_wait_for_another_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        let (locked, wait) = std::sync::mpsc::channel();
        let file = path.clone();
        let holder = std::thread::spawn(move || {
            let c = Connection::open(&file).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            c.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        let mut conn = Connection::open(&path).unwrap();
        let applied = apply_all(&mut conn);
        holder.join().unwrap();
        assert!(applied.is_ok(), "{applied:?}");
        assert!(has_table(&conn, "schema_versions"));
    }

    /// d225: a #16 database (words at v1: no `off`, no `live_by`) upgrades through words #2 and
    /// #3. Its rows stay as they were, every form is on (off = 0) with no record of who made it
    /// live (NULL), and nothing is switched off when it opens. The one-time check then switches off
    /// only the English rule Whisper made live by itself: the name, the form kept at its first fix
    /// and the typed one stay live.
    #[test]
    fn d225_a_16_words_table_upgrades_through_2_and_3() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        {
            let mut conn = Connection::open(data.join("whisper.db")).unwrap();
            let mut sixteen = features();
            sixteen[4] = ("words", &words::list()[..1]);
            apply(&mut conn, &sixteen).unwrap();
            assert_eq!(version(&conn, "words"), 1, "a #16 words table");
            conn.execute_batch(
                "INSERT INTO lexicon (id, text, source, state, created) VALUES
                   (1, 'fifty', 'draft', 'active', '2026-11-01T00:00:00.000Z'),
                   (2, 'Tauri', 'draft', 'active', '2026-11-01T00:00:00.000Z'),
                   (3, 'dessert', 'draft', 'active', '2026-11-01T00:00:00.000Z'),
                   (4, 'affect', 'manual', 'active', '2026-11-01T00:00:00.000Z');
                 INSERT INTO lexicon_heard (entry, heard, corrections, pending, created) VALUES
                   (1, 'fifteen', 2, 0, '2026-11-01T00:00:00.000Z'),
                   (2, 'Torai', 2, 0, '2026-11-01T00:00:00.000Z'),
                   (3, 'desert', 1, 0, '2026-11-01T00:00:00.000Z'),
                   (4, 'effect', 0, 0, '2026-11-01T00:00:00.000Z');",
            )
            .unwrap();
        }
        let db = crate::store::db::Db::open(&data, &tmp.path().join("docs")).unwrap();
        type Row = (String, i64, bool, bool, Option<String>);
        let rows = |db: &crate::store::db::Db| -> Vec<Row> {
            let conn = db.conn();
            let mut st = conn
                .prepare(
                    "SELECT heard, corrections, pending, off, live_by FROM lexicon_heard
                     ORDER BY entry",
                )
                .unwrap();
            st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
        };
        assert_eq!(
            version(&db.conn(), "words"),
            3,
            "upgraded through #2 and #3"
        );
        let row = |h: &str, c: i64, off: bool| (h.to_string(), c, false, off, None);
        assert_eq!(
            rows(&db),
            vec![
                row("fifteen", 2, false),
                row("Torai", 2, false),
                row("desert", 1, false),
                row("effect", 0, false),
            ],
            "the #16 rows, unchanged, on, with no live_by"
        );
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            1,
            "only fifteen -> fifty"
        );
        assert_eq!(
            rows(&db),
            vec![
                row("fifteen", 2, true),
                row("Torai", 2, false),
                row("desert", 1, false),
                row("effect", 0, false),
            ]
        );
    }

    /// A fresh install ships no shortcut; a database that already has the old built-in one keeps it
    /// through every later migration, with the same tables and the same `user_version`.
    #[test]
    fn a_fresh_database_has_no_shortcut_and_an_old_one_keeps_its_own() {
        let shape = |conn: &Connection| -> String {
            conn.query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'shortcuts'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        let user_version = |conn: &Connection| -> i64 {
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap()
        };
        let mut fresh = Connection::open_in_memory().unwrap();
        apply_all(&mut fresh).unwrap();
        assert_eq!(count(&fresh, "shortcuts"), 0);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let before_upgrade = {
            let mut conn = Connection::open(&path).unwrap();
            let mut before = features();
            before[3] = ("agent", &agent::list()[..1]);
            apply(&mut conn, &before).unwrap();
            conn.execute(
                "INSERT INTO shortcuts (name, steps) VALUES ('bookings', 'open https://bookings.example.com')",
                [],
            )
            .unwrap();
            user_version(&conn)
        };
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        assert_eq!(count(&conn, "shortcuts"), 1);
        assert_eq!(user_version(&conn), before_upgrade);
        assert_eq!(version(&conn, "agent"), agent::list().len() as i64);
        assert_eq!(shape(&conn), shape(&fresh));
    }

    /// agent-12 CL-6: agent #12 adds the lessons table to a database at #11 and keeps what is there.
    #[test]
    fn agent_12_adds_the_lessons_table_and_keeps_the_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            let mut before = features();
            before[3] = ("agent", &agent::list()[..11]);
            apply(&mut conn, &before).unwrap();
            conn.execute(
                "INSERT INTO agent_jobs (id, text, status, created_at) VALUES ('j', 't', 'done', 1)",
                [],
            )
            .unwrap();
        }
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        assert_eq!(version(&conn, "agent"), 12);
        assert_eq!(count(&conn, "agent_jobs"), 1);
        assert_eq!(count(&conn, "agent_lessons"), 0);
    }

    #[test]
    fn migrations_apply_to_empty_db() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_all(&mut conn).unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM schema_versions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 5);
        assert_eq!(version(&conn, "base"), base::list().len() as i64);
        assert!(has_table(&conn, "transcription_history"));
        assert!(has_table(&conn, "lexicon"));
        assert!(has_table(&conn, "lexicon_heard"));
        // A second run applies nothing new and does not fail.
        apply_all(&mut conn).unwrap();
        assert_eq!(version(&conn, "base"), base::list().len() as i64);
    }

    /// vc-t17-del-M2 (d189 L1): every whisper.db connection is opened through `apply_all`, and each
    /// overwrites what it deletes (secure_delete), and the notes index deletes its words for good
    /// (FTS5's secure-delete), so the app's own index rebuilds leave no copy of a deleted meeting.
    #[test]
    fn every_connection_overwrites_what_it_deletes() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_all(&mut conn).unwrap();
        let on: i64 = conn
            .query_row("PRAGMA secure_delete", [], |r| r.get(0))
            .unwrap();
        assert_eq!(on, 1);
        let fts: i64 = conn
            .query_row(
                "SELECT v FROM notes_fts_config WHERE k = 'secure-delete'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts, 1);
        // Again on a second open, which writes nothing new.
        let mut again = conn;
        apply_all(&mut again).unwrap();
    }

    /// The CoS, on vc-t17-del-M2: a meeting delete's one-time clean-up holds the write lock for
    /// seconds on a large database (7.8 s for 1500 one-hour meetings), past the old 5 s wait, and a
    /// write that gives up is lost (a correction learned from dictation is only logged). So every
    /// whisper.db connection waits out such a clean-up.
    #[test]
    fn every_connection_waits_out_a_long_clean_up() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_all(&mut conn).unwrap();
        let ms: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert!(ms >= 30_000, "waits {ms} ms");
    }

    #[test]
    fn feature_lists_are_independent() {
        let mut conn = Connection::open_in_memory().unwrap();
        let meeting: &'static [&'static str] = &["CREATE TABLE m1 (x INTEGER);"];
        apply(
            &mut conn,
            &[
                ("meeting", meeting),
                ("runtime", &["CREATE TABLE r1 (x INTEGER);"]),
            ],
        )
        .unwrap();
        apply(
            &mut conn,
            &[
                ("meeting", meeting),
                (
                    "runtime",
                    &[
                        "CREATE TABLE r1 (x INTEGER);",
                        "CREATE TABLE r2 (x INTEGER);",
                    ],
                ),
            ],
        )
        .unwrap();
        assert_eq!(version(&conn, "meeting"), 1);
        assert_eq!(version(&conn, "runtime"), 2);
        assert!(has_table(&conn, "m1"));
        assert!(has_table(&conn, "r2"));
    }

    /// Handy's history database tracks `base` with rusqlite_migration's `user_version`. Moving it to
    /// `apply_all` must carry that version over, not rerun `ALTER TABLE ... ADD COLUMN`.
    #[test]
    fn adopts_the_base_version_from_user_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in base::list() {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", base::list().len() as i64)
            .unwrap();
        apply_all(&mut conn).unwrap();
        assert_eq!(version(&conn, "base"), base::list().len() as i64);
    }

    /// M2 (Verification B, scaffold review): a failure part-way through leaves the database as it
    /// was, so the next start adopts Handy's `user_version` again instead of re-running `base`.
    #[test]
    fn failure_mid_migration_leaves_nothing_half_done() {
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in base::list() {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", base::list().len() as i64)
            .unwrap();

        let broken: &'static [&'static str] = &["CREATE TABLE r1 (x INTEGER);", "THIS IS NOT SQL;"];
        let err = apply(&mut conn, &[("base", base::list()), ("runtime", broken)]);
        assert!(err.is_err());
        assert!(
            !has_table(&conn, "schema_versions"),
            "bookkeeping left behind"
        );
        assert!(!has_table(&conn, "r1"), "half a feature applied");

        // The next start, with a good list, adopts the old version and applies the rest.
        apply(
            &mut conn,
            &[
                ("base", base::list()),
                ("runtime", &["CREATE TABLE r1 (x INTEGER);"]),
            ],
        )
        .unwrap();
        assert_eq!(version(&conn, "base"), base::list().len() as i64);
        assert_eq!(version(&conn, "runtime"), 1);
    }

    #[test]
    fn refuses_a_database_newer_than_the_app() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply(
            &mut conn,
            &[(
                "meeting",
                &[
                    "CREATE TABLE m1 (x INTEGER);",
                    "CREATE TABLE m2 (x INTEGER);",
                ],
            )],
        )
        .unwrap();
        let err = apply(&mut conn, &[("meeting", &["CREATE TABLE m1 (x INTEGER);"])]).unwrap_err();
        assert!(err.to_string().contains("newer"), "{err}");
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn fk_on(conn: &Connection) -> bool {
        conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap()
    }

    /// A parent with two rows and their children (cascade), at version 1 of feature `t`, with
    /// foreign keys ON as every opener has them.
    const PARENT_V1: &str = "CREATE TABLE p (id INTEGER PRIMARY KEY AUTOINCREMENT, v TEXT);
         CREATE TABLE c (pid INTEGER REFERENCES p(id) ON DELETE CASCADE, n INTEGER);
         INSERT INTO p VALUES (1, 'a'), (2, 'b'), (3, 'gone');
         INSERT INTO c VALUES (1, 10), (1, 11), (2, 20);
         DELETE FROM p WHERE id = 3;";
    /// A rebuild of `p` that carries the id counter.
    const PARENT_REBUILD: &str =
        "CREATE TABLE p_new (id INTEGER PRIMARY KEY AUTOINCREMENT, v TEXT NOT NULL DEFAULT '');
         INSERT INTO p_new (id, v) SELECT id, v FROM p;
         UPDATE sqlite_sequence SET seq = max(seq,
             COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'p'), 0)) WHERE name = 'p_new';
         DROP TABLE p;
         ALTER TABLE p_new RENAME TO p;";

    fn parent_db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        apply(&mut conn, &[("t", &[PARENT_V1])]).unwrap();
        conn
    }

    #[test]
    fn the_foreign_key_setting_is_left_as_it_was() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply(&mut conn, &features()).unwrap();
        assert!(!fk_on(&conn), "off stays off");
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        apply(&mut conn, &features()).unwrap();
        assert!(fk_on(&conn), "on is back on");
    }

    #[test]
    fn a_migration_run_inside_an_open_transaction_is_refused_not_cascaded() {
        let mut conn = parent_db();
        conn.execute_batch("BEGIN").unwrap();
        let err = apply(&mut conn, &[("t", &[PARENT_V1, PARENT_REBUILD])])
            .unwrap_err()
            .to_string();
        assert!(err.contains("foreign keys off"), "{err}");
        conn.execute_batch("ROLLBACK").unwrap();
        assert!(fk_on(&conn));
        assert_eq!(count(&conn, "c"), 3, "nothing was dropped");
        assert_eq!(version(&conn, "t"), 1);
    }

    #[test]
    fn an_upgrade_that_orphans_rows_is_dropped_whole() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let bad: &[&str] = &[
            "CREATE TABLE p (id INTEGER PRIMARY KEY); CREATE TABLE c (pid INTEGER REFERENCES p(id));",
            "INSERT INTO c VALUES (5);",
        ];
        let err = apply(&mut conn, &[("t", bad)]).unwrap_err().to_string();
        assert!(err.contains("point at nothing"), "{err}");
        assert!(!has_table(&conn, "p"), "the whole upgrade was dropped");
        assert!(!has_table(&conn, "schema_versions"));
        assert!(fk_on(&conn));
    }

    #[test]
    fn rows_that_already_pointed_at_nothing_do_not_stop_an_upgrade() {
        let mut conn = Connection::open_in_memory().unwrap();
        // The bundled SQLite opens with foreign keys on; off to plant the orphan.
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(
            "CREATE TABLE p (id INTEGER PRIMARY KEY);
             CREATE TABLE c (pid INTEGER REFERENCES p(id));
             INSERT INTO c VALUES (5);",
        )
        .unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let fine: &[&str] = &["CREATE TABLE x (a INTEGER);"];
        apply(&mut conn, &[("t", fine)]).unwrap();
        assert!(has_table(&conn, "x"));
    }

    /// The orchestrator's (1) and (3): a rebuild of a parent table that has child rows keeps every
    /// child and the id counter, and the foreign-key setting is back on.
    #[test]
    fn a_rebuild_of_a_parent_table_keeps_every_child() {
        let mut conn = parent_db();
        assert_eq!((count(&conn, "p"), count(&conn, "c")), (2, 3));
        apply(&mut conn, &[("t", &[PARENT_V1, PARENT_REBUILD])]).unwrap();
        assert_eq!(
            (count(&conn, "p"), count(&conn, "c")),
            (2, 3),
            "every child kept"
        );
        assert!(fk_on(&conn), "foreign keys are back on");
        conn.execute("INSERT INTO p (v) VALUES ('d')", []).unwrap();
        assert_eq!(
            conn.last_insert_rowid(),
            4,
            "a deleted id is not handed out again"
        );
        conn.execute("DELETE FROM p WHERE id = 1", []).unwrap();
        assert_eq!(count(&conn, "c"), 1, "the cascade still works");
    }

    #[test]
    fn a_rebuild_with_foreign_keys_off_at_the_opener_keeps_every_child() {
        let mut conn = parent_db();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply(&mut conn, &[("t", &[PARENT_V1, PARENT_REBUILD])]).unwrap();
        assert!(!fk_on(&conn), "off stays off");
        assert_eq!(count(&conn, "c"), 3);
    }

    /// The orchestrator's (2) and (3): a deliberately broken rebuild (it copies only some rows, so
    /// children point at nothing) fails the foreign-key check and nothing is committed.
    #[test]
    fn a_broken_rebuild_fails_the_foreign_key_check_and_commits_nothing() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let v1: &[&str] = &["CREATE TABLE p (id INTEGER PRIMARY KEY, v TEXT);
             CREATE TABLE c (pid INTEGER REFERENCES p(id) ON DELETE CASCADE, n INTEGER);
             INSERT INTO p VALUES (1, 'a'), (2, 'b');
             INSERT INTO c VALUES (1, 10), (2, 20);"];
        apply(&mut conn, &[("t", v1)]).unwrap();
        let broken: &'static [&'static str] = Box::leak(Box::new([
            v1[0],
            "CREATE TABLE p_new (id INTEGER PRIMARY KEY, v TEXT);
             INSERT INTO p_new SELECT id, v FROM p WHERE id = 1;
             DROP TABLE p;
             ALTER TABLE p_new RENAME TO p;",
        ]));
        let err = apply(&mut conn, &[("t", broken)]).unwrap_err().to_string();
        assert!(err.contains("point at nothing"), "{err}");
        assert_eq!(
            (count(&conn, "p"), count(&conn, "c")),
            (2, 2),
            "nothing was committed"
        );
        assert!(!has_table(&conn, "p_new"));
        assert_eq!(version(&conn, "t"), 1);
        assert!(fk_on(&conn), "foreign keys are back on after a failure too");
    }

    /// vb-zoom4-fkcheck-L1: an old orphan that is fixed must not hide a new one (the sets, not the
    /// counts, are compared).
    #[test]
    fn a_fixed_old_orphan_does_not_hide_a_new_one() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(
            "CREATE TABLE p (id INTEGER PRIMARY KEY);
             CREATE TABLE c (pid INTEGER REFERENCES p(id), n INTEGER);
             INSERT INTO c VALUES (5, 1);",
        )
        .unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let m: &[&str] = &["INSERT INTO c VALUES (6, 2); DELETE FROM c WHERE n = 1;"];
        let err = apply(&mut conn, &[("t", m)]).unwrap_err().to_string();
        assert!(err.contains("point at nothing"), "{err}");
    }

    /// vb-zoom4-fkcheck-L1: a start with nothing pending scans nothing: an orphan from before is
    /// not looked at, let alone reported, and the apply returns at once.
    #[test]
    fn a_start_with_nothing_pending_does_not_scan_the_foreign_keys() {
        let mut conn = Connection::open_in_memory().unwrap();
        let m: &[&str] = &["CREATE TABLE p (id INTEGER PRIMARY KEY); CREATE TABLE c (pid INTEGER REFERENCES p(id));"];
        apply(&mut conn, &[("t", m)]).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch("INSERT INTO c VALUES (5);").unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        SCANS.with(|n| n.set(0));
        apply(&mut conn, &[("t", m)]).unwrap();
        assert_eq!(SCANS.with(|n| n.get()), 0, "no scan with nothing pending");
    }

    /// How many meeting migrations there are less one: the file database of the backup tests has had
    /// all but the last.
    fn behind() -> usize {
        meeting::list().len() - 1
    }

    fn file_db_behind(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("whisper.db");
        let mut raw = Connection::open(&path).unwrap();
        raw.pragma_update(None, "foreign_keys", "ON").unwrap();
        apply(&mut raw, &[("meeting", &meeting::list()[..behind()])]).unwrap();
        raw.execute_batch(
            "INSERT INTO meetings (started_at, dir) VALUES ('2026-01-01T00:00:00Z', 'd1');",
        )
        .unwrap();
        path
    }

    fn bak(path: &std::path::Path) -> std::path::PathBuf {
        std::path::PathBuf::from(format!("{}{BACKUP_SUFFIX}", path.display()))
    }

    /// The orchestrator's backup rule: a copy beside the database exists before a pending migration
    /// applies, and it is the state from before.
    #[test]
    fn a_backup_exists_before_a_pending_migration_applies_and_holds_the_old_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        assert_eq!(version(&conn, "meeting"), behind() as i64 + 1);
        assert!(bak(&path).exists(), "a copy was made");
        let copy = Connection::open(bak(&path)).unwrap();
        assert_eq!(
            version(&copy, "meeting"),
            behind() as i64,
            "the copy is from before"
        );
        assert_eq!(count(&copy, "meetings"), 1);
    }

    #[test]
    fn no_backup_is_made_when_nothing_is_pending_or_the_database_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        assert!(!bak(&path).exists(), "a new install has nothing to copy");
        apply_all(&mut conn).unwrap();
        assert!(!bak(&path).exists(), "nothing pending, nothing copied");
    }

    #[test]
    fn a_failed_backup_stops_the_migration() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        // A directory where the copy's temporary file must go: the copy cannot be made.
        std::fs::create_dir(format!("{}.tmp", bak(&path).display())).unwrap();
        std::fs::write(bak(&path), "an earlier copy").unwrap();
        let mut conn = Connection::open(&path).unwrap();
        let err = apply_all(&mut conn).unwrap_err().to_string();
        assert!(err.contains("back up"), "{err}");
        assert_eq!(
            version(&conn, "meeting"),
            behind() as i64,
            "nothing was migrated"
        );
        assert_eq!(count(&conn, "meetings"), 1);
        assert_eq!(
            std::fs::read_to_string(bak(&path)).unwrap(),
            "an earlier copy",
            "only a whole newer copy replaces it"
        );
    }

    /// Nothing is deleted but the previous backup, at a clean start; a later opener of the same start
    /// leaves the new copy alone.
    #[test]
    fn the_backup_is_removed_only_at_the_next_clean_start_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let other = dir.path().join("notes.txt");
        std::fs::write(&other, "keep").unwrap();
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        assert!(bak(&path).exists());
        // A second opener in the same start finds nothing pending and leaves the copy.
        apply_all(&mut conn).unwrap();
        assert!(
            bak(&path).exists(),
            "the same start's other opener keeps it"
        );
        // The next start (a new process: this process forgets what it made).
        let made = backup_of(std::path::Path::new(conn.path().unwrap()));
        backed_up().retain(|(p, _)| *p != made);
        apply_all(&mut conn).unwrap();
        assert!(!bak(&path).exists(), "the clean start removed the copy");
        assert!(path.exists() && other.exists(), "nothing else was deleted");
        assert_eq!(count(&conn, "meetings"), 1);
    }

    /// vb-zoom4-restore-L2: a migration statement that fails (not a check) also leaves foreign keys
    /// on, and the whole upgrade is dropped.
    #[test]
    fn a_failing_migration_statement_leaves_foreign_keys_on() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let bad: &[&str] = &["CREATE TABLE a (x INTEGER);", "THIS IS NOT SQL;"];
        let err = apply(&mut conn, &[("t", bad)]).unwrap_err().to_string();
        assert!(err.contains("migration failed"), "{err}");
        assert!(fk_on(&conn));
        assert!(
            !has_table(&conn, "a"),
            "the first statement was rolled back too"
        );
    }

    /// The copy `conn`'s database would have, spelled as the guard spells it.
    fn copy_of(conn: &Connection) -> std::path::PathBuf {
        backup_of(std::path::Path::new(conn.path().unwrap()))
    }

    /// d279: a user delete takes the copy away at once.
    #[test]
    fn a_user_delete_removes_the_backup_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        let copy = copy_of(&conn);
        assert!(copy.exists());
        drop_backup_of(&conn).unwrap();
        assert!(!copy.exists());
        assert!(path.exists(), "only the copy went");
        drop_backup_of(&conn).unwrap();
    }

    #[test]
    fn a_delete_that_cannot_remove_the_backup_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        // A directory where the copy would be: it cannot be removed as a file.
        std::fs::create_dir_all(backup_of(&path).join("x")).unwrap();
        let err = drop_backup(&path).unwrap_err().to_string();
        assert!(err.contains("nothing was deleted"), "{err}");
    }

    #[test]
    fn a_clean_exit_removes_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        let copy = copy_of(&conn);
        assert!(copy.exists(), "kept while the app runs");
        // Only this test's copy: other tests' run beside it.
        exit_drop(|p| p == copy);
        assert!(!copy.exists());
        assert!(path.exists());
    }

    /// d279: a failed migration keeps the copy, says where it is, and a clean exit leaves it.
    #[test]
    fn a_failed_migration_keeps_the_backup_and_names_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let mut conn = Connection::open(&path).unwrap();
        let mut list = meeting::list()[..behind()].to_vec();
        list.push("THIS IS NOT SQL;");
        let list: &'static [&'static str] = Box::leak(list.into_boxed_slice());
        let err = apply_guarded(&mut conn, &[("meeting", list)])
            .unwrap_err()
            .to_string();
        let copy = copy_of(&conn);
        assert!(err.contains(&copy.display().to_string()), "{err}");
        assert!(copy.exists(), "kept after the failure");
        exit_drop(|p| p == copy);
        assert!(copy.exists(), "and a clean exit leaves it");
        assert_eq!(version(&conn, "meeting"), behind() as i64);
    }

    /// vc-6a-backup-L1 (1): two openers both find a migration pending. The second must not take
    /// its copy after the first has migrated: that would replace the old-state copy.
    #[test]
    fn a_second_opener_cannot_replace_the_old_state_copy_with_a_migrated_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let (checked, seen) = std::sync::mpsc::channel();
        let (finished, other_done) = std::sync::mpsc::channel::<()>();
        let held = {
            let path = path.clone();
            std::thread::spawn(move || {
                BEFORE_COPY.with(|h| {
                    *h.borrow_mut() = Some(Box::new(move || {
                        checked.send(()).unwrap();
                        // Held here for the other opener. With one open at a time it can't
                        // finish meanwhile, so this gives up and goes on.
                        let _ = other_done.recv_timeout(std::time::Duration::from_secs(2));
                    }));
                });
                apply_all(&mut Connection::open(&path).unwrap()).unwrap();
            })
        };
        seen.recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        apply_all(&mut Connection::open(&path).unwrap()).unwrap();
        let _ = finished.send(());
        held.join().unwrap();
        let copy = Connection::open(bak(&path)).unwrap();
        assert_eq!(
            version(&copy, "meeting"),
            behind() as i64,
            "the copy is from before"
        );
    }

    /// d282: after a kill before a clean exit (the copy is there, no one in this process made it),
    /// a failed open keeps it; the next start that opens cleanly removes it.
    #[test]
    fn a_failed_open_keeps_an_earlier_starts_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let mut conn = Connection::open(&path).unwrap();
        apply_all(&mut conn).unwrap();
        let copy = copy_of(&conn);
        std::fs::write(&copy, "old rows").unwrap();
        // The database is from a newer app: the open fails.
        conn.execute(
            "UPDATE schema_versions SET version = 99 WHERE feature = 'meeting'",
            [],
        )
        .unwrap();
        let err = apply_all(&mut conn).unwrap_err().to_string();
        assert!(err.contains(&copy.display().to_string()), "{err}");
        assert!(copy.exists(), "a failed open keeps the copy");
        conn.execute(
            "UPDATE schema_versions SET version = ?1 WHERE feature = 'meeting'",
            [meeting::list().len() as i64],
        )
        .unwrap();
        apply_all(&mut conn).unwrap();
        assert!(!copy.exists(), "the clean open removed it");
    }

    /// d282: the start that ran the migration never removes its own copy, however many openers it has.
    #[test]
    fn the_start_that_migrated_never_removes_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_db_behind(dir.path());
        let mut first = Connection::open(&path).unwrap();
        apply_all(&mut first).unwrap();
        let copy = copy_of(&first);
        for _ in 0..3 {
            let mut other = Connection::open(&path).unwrap();
            apply_all(&mut other).unwrap();
            assert!(copy.exists(), "a later opener of the same start keeps it");
        }
        exit_drop(|p| p == copy);
    }

    // Meeting migration #10 (zoom-4).
    use rusqlite::types::Value;

    fn dump(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
        let mut st = conn.prepare(sql).unwrap();
        let n = st.column_count();
        st.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect())
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    }

    /// A database at meeting #9 with foreign keys ON, as every opener has it, holding rows of every
    /// source and a child row of each kind on meeting 1; meeting 3 is deleted again so the id
    /// counter stands at 3.
    fn at_nine() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let list = meeting::list();
        apply(&mut conn, &[("meeting", &list[..9])]).unwrap();
        conn.execute_batch(
            "INSERT INTO meetings (started_at, ended_at, platform, title, dir, status, error,
                 dropped_frames, capture_source, capture_app, echo_cancelled, mic_recorded,
                 call_silent, mic_name, mic_fallback, crash_queued, mic_blocked, mic_silent)
             VALUES
              ('2026-01-01T00:00:00Z', '2026-01-01T01:00:00Z', 'meet', 't1', 'd1', 'ready', 'e1',
               7, 'browser', 'Chrome', 1, 0, 1, 'Mic A', 1, 1, 1, 1),
              ('2026-01-02T00:00:00Z', NULL, 'zoom', '', 'd2', 'recording', NULL,
               0, 'all_but_whisper', NULL, 0, 1, 0, NULL, 0, 0, 0, 0),
              ('2026-01-03T00:00:00Z', NULL, NULL, '', 'd3', 'unfinished', NULL,
               0, 'none', NULL, 0, 1, 0, NULL, 0, 0, 0, 0);
             INSERT INTO speakers (meeting_id, label, name, source) VALUES (1, 'S1', 'Ann', 'user');
             INSERT INTO segments (meeting_id, label, start_ms, end_ms, text) VALUES (1, 'S1', 0, 900, 'hi');
             INSERT INTO flags (meeting_id, at_ms) VALUES (1, 500);
             INSERT INTO meeting_queue (meeting_id) VALUES (1);
             INSERT INTO mic_gaps (meeting_id, lost_ms, back_ms) VALUES (1, 100, NULL);
             DELETE FROM meetings WHERE id = 3;",
        )
        .unwrap();
        conn
    }

    #[test]
    fn migration_10_is_the_tenth_meeting_entry_and_the_runner_applies_it_once() {
        // The registry (planner-migrations.md, d225): meeting #10 is the app capture source.
        assert!(meeting::list()[9].contains("'app'"));
        let mut conn = at_nine();
        apply(&mut conn, &features()).unwrap();
        assert_eq!(version(&conn, "meeting"), meeting::list().len() as i64);
        let before = dump(&conn, "SELECT * FROM meetings ORDER BY id");
        apply(&mut conn, &features()).unwrap();
        assert_eq!(dump(&conn, "SELECT * FROM meetings ORDER BY id"), before);
    }

    #[test]
    fn migration_10_keeps_every_old_row_and_column() {
        let mut conn = at_nine();
        let rows = dump(&conn, "SELECT * FROM meetings ORDER BY id");
        let columns = dump(&conn, "SELECT * FROM pragma_table_info('meetings')");
        assert_eq!(rows.len(), 2);
        // #10 alone: it rebuilds the table. Later entries add their own columns.
        apply(&mut conn, &[("meeting", &meeting::list()[..10])]).unwrap();
        assert_eq!(dump(&conn, "SELECT * FROM meetings ORDER BY id"), rows);
        assert_eq!(
            dump(&conn, "SELECT * FROM pragma_table_info('meetings')"),
            columns,
            "same names, types, not-nulls, defaults, key, in the same order"
        );
    }

    #[test]
    fn migration_10_accepts_app_and_still_refuses_a_bad_source() {
        let mut conn = at_nine();
        assert!(
            conn.execute(
                "UPDATE meetings SET capture_source = 'app' WHERE id = 1",
                []
            )
            .is_err(),
            "#9 has no 'app'"
        );
        apply(&mut conn, &features()).unwrap();
        conn.execute(
            "UPDATE meetings SET capture_source = 'app', capture_app = 'Zoom' WHERE id = 1",
            [],
        )
        .unwrap();
        for ok in ["browser", "all_but_whisper", "none"] {
            conn.execute("UPDATE meetings SET capture_source = ?1 WHERE id = 2", [ok])
                .unwrap();
        }
        assert!(conn
            .execute(
                "UPDATE meetings SET capture_source = 'screen' WHERE id = 1",
                []
            )
            .is_err());
        conn.execute(
            "INSERT INTO meetings (started_at, dir) VALUES ('2026-02-01T00:00:00Z', 'd9')",
            [],
        )
        .unwrap();
        let source: String = conn
            .query_row(
                "SELECT capture_source FROM meetings WHERE dir = 'd9'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(source, "none", "the default is kept");
    }

    #[test]
    fn migration_10_keeps_the_children_of_meetings() {
        let mut conn = at_nine();
        apply(&mut conn, &features()).unwrap();
        for table in ["speakers", "segments", "flags", "meeting_queue", "mic_gaps"] {
            assert_eq!(count(&conn, table), 1, "{table} kept its row");
        }
        assert!(fk_on(&conn), "foreign keys are back on");
        conn.execute("DELETE FROM meetings WHERE id = 1", [])
            .unwrap();
        for table in ["speakers", "segments", "flags", "meeting_queue", "mic_gaps"] {
            assert_eq!(count(&conn, table), 0, "{table}: the delete still cascades");
        }
        assert!(
            conn.execute("INSERT INTO flags (meeting_id, at_ms) VALUES (99, 1)", [])
                .is_err(),
            "a child of no meeting is still refused"
        );
    }

    #[test]
    fn migration_10_keeps_the_id_counter() {
        let mut conn = at_nine();
        apply(&mut conn, &features()).unwrap();
        conn.execute(
            "INSERT INTO meetings (started_at, dir) VALUES ('2026-02-01T00:00:00Z', 'd9')",
            [],
        )
        .unwrap();
        let id: i64 = conn
            .query_row("SELECT id FROM meetings WHERE dir = 'd9'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, 4, "the deleted id 3 is not handed out again");
    }

    /// vb-zoom4: #10 with foreign keys OFF at the opener loses nothing either.
    #[test]
    fn migration_10_with_foreign_keys_off_at_the_opener_keeps_the_children() {
        let mut conn = at_nine();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        apply(&mut conn, &features()).unwrap();
        assert!(!fk_on(&conn), "off stays off");
        for table in ["speakers", "segments", "flags", "meeting_queue", "mic_gaps"] {
            assert_eq!(count(&conn, table), 1, "{table}");
        }
    }

    /// vb-zoom4: through the app's own opener (it sets foreign keys ON, then runs the migrations) a
    /// database at #9 comes out at #10 with every child row, on temp data.
    #[test]
    fn the_meeting_opener_upgrades_a_nine_database_without_losing_children() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        {
            let mut raw = Connection::open(&path).unwrap();
            raw.pragma_update(None, "foreign_keys", "ON").unwrap();
            apply(&mut raw, &[("meeting", &meeting::list()[..9])]).unwrap();
            raw.execute_batch(
                "INSERT INTO meetings (started_at, dir) VALUES ('2026-01-01T00:00:00Z', 'd1');
                 INSERT INTO flags (meeting_id, at_ms) VALUES (1, 5);
                 INSERT INTO speakers (meeting_id, label, name, source) VALUES (1, 'S1', 'Ann', 'user');",
            )
            .unwrap();
        }
        let db = crate::meeting::store::MeetingDb::open(&path).unwrap();
        drop(db);
        let raw = Connection::open(&path).unwrap();
        assert_eq!(version(&raw, "meeting"), meeting::list().len() as i64);
        assert_eq!(
            (
                count(&raw, "meetings"),
                count(&raw, "flags"),
                count(&raw, "speakers")
            ),
            (1, 1, 1)
        );
    }

    /// vb-zoom4: the REAL #10 with a broken copy (it leaves out meeting 1, which has children) is
    /// refused by the check and the database stays at #9, nothing lost.
    #[test]
    fn the_real_migration_10_with_a_copy_that_loses_a_row_is_refused() {
        let mut conn = at_nine();
        let entry = meeting::list()[9];
        assert_eq!(
            entry.matches("FROM meetings;").count(),
            1,
            "the copy's SELECT"
        );
        let broken: &'static str = Box::leak(
            entry
                .replace("FROM meetings;", "FROM meetings WHERE id <> 1;")
                .into_boxed_str(),
        );
        let list: &'static [&'static str] = Box::leak(
            meeting::list()[..9]
                .iter()
                .copied()
                .chain([broken])
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let err = apply(&mut conn, &[("meeting", list)])
            .unwrap_err()
            .to_string();
        assert!(err.contains("point at nothing"), "{err}");
        assert_eq!(version(&conn, "meeting"), 9);
        assert_eq!(count(&conn, "meetings"), 2, "no meeting lost");
        for table in ["speakers", "segments", "flags", "meeting_queue", "mic_gaps"] {
            assert_eq!(count(&conn, table), 1, "{table}");
        }
        assert!(!has_table(&conn, "meetings_new"));
        assert!(fk_on(&conn));
    }

    /// The lists as the released 0.2.0 has them (main 51d8ac6c).
    const V020: [(&str, usize); 5] = [
        ("base", 4),
        ("runtime", 3),
        ("meeting", 9),
        ("agent", 10),
        ("words", 3),
    ];

    /// The registry of a build that has, past 0.2.0, only the entries of the features in `newer`.
    fn build_with(newer: &[&str]) -> [Feature; 5] {
        let mut f = features();
        for (i, (name, entries)) in V020.into_iter().enumerate() {
            assert_eq!(f[i].0, name, "the registry order");
            if !newer.contains(&name) {
                f[i].1 = &f[i].1[..entries];
            }
        }
        f
    }

    /// `quote()` of every column `table` has now, joined: later columns are not in it.
    fn columns_of(conn: &Connection, table: &str) -> String {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap();
        let names = stmt.query_map([table], |r| r.get::<_, String>(0)).unwrap();
        names
            .map(|n| format!("quote({})", n.unwrap()))
            .collect::<Vec<_>>()
            .join(" || ',' || ")
    }

    fn rows(conn: &Connection, table: &str, columns: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("SELECT {columns} FROM {table} ORDER BY 1"))
            .unwrap();
        let found = stmt.query_map([], |r| r.get(0)).unwrap();
        found.map(Result::unwrap).collect()
    }

    /// d304: a 0.2.0 database takes meeting #10 and nothing else: every row and value in every
    /// meeting table stays, the foreign keys hold, and the copy made before it has the old state.
    #[test]
    fn d304_a_0_2_0_database_takes_meeting_10_alone() {
        const TABLES: [&str; 6] = [
            "meetings",
            "speakers",
            "segments",
            "flags",
            "meeting_queue",
            "mic_gaps",
        ];
        assert!(meeting::list().len() > 9, "meeting #10 is not in the list");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whisper.db");
        let (columns, before) = {
            let mut conn = Connection::open(&path).unwrap();
            apply(&mut conn, &build_with(&[])).unwrap();
            conn.execute_batch(
                "INSERT INTO meetings (started_at, ended_at, platform, title, dir, status, error,
                     dropped_frames, capture_source, capture_app, echo_cancelled, mic_recorded,
                     call_silent, mic_name, mic_fallback, crash_queued, mic_blocked, mic_silent)
                 VALUES
                  ('2026-12-01T09:00:00Z', '2026-12-01T10:00:00Z', 'meet', 't1', 'd1', 'ready', 'e1',
                   7, 'browser', 'Chrome', 1, 0, 1, 'Mic A', 1, 1, 1, 1),
                  ('2026-12-02T09:00:00Z', NULL, 'zoom', '', 'd2', 'recording', NULL,
                   0, 'all_but_whisper', NULL, 0, 1, 0, NULL, 0, 0, 0, 0);
                 INSERT INTO speakers (meeting_id, label, name, source)
                   VALUES (1, 'S1', 'Priya', 'user');
                 INSERT INTO segments (meeting_id, label, start_ms, end_ms, text)
                   VALUES (1, 'S1', 0, 900, 'hello');
                 INSERT INTO flags (meeting_id, at_ms) VALUES (1, 500), (2, 700);
                 INSERT INTO meeting_queue (meeting_id) VALUES (1);
                 INSERT INTO mic_gaps (meeting_id, lost_ms, back_ms) VALUES (1, 100, 200), (2, 5, NULL);",
            )
            .unwrap();
            let columns = TABLES.map(|t| columns_of(&conn, t));
            let before: Vec<_> = TABLES
                .iter()
                .zip(&columns)
                .map(|(t, c)| rows(&conn, t, c))
                .collect();
            (columns, before)
        };
        let mut only_10 = build_with(&["meeting"]);
        only_10[2].1 = &only_10[2].1[..10];
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        apply_guarded(&mut conn, &only_10).unwrap();
        for (feature, list) in only_10 {
            assert_eq!(version(&conn, feature), list.len() as i64, "{feature}");
        }
        for ((table, c), old) in TABLES.iter().zip(&columns).zip(&before) {
            assert!(!old.is_empty(), "{table} has no row to keep");
            assert_eq!(&rows(&conn, table, c), old, "d304: {table} after #10");
        }
        assert!(fk_on(&conn));
        assert_eq!(count(&conn, "pragma_foreign_key_check"), 0);
        assert!(bak(&path).exists(), "d304: no pre-migration copy");
        let copy = Connection::open(bak(&path)).unwrap();
        assert_eq!(
            version(&copy, "meeting"),
            9,
            "d304: the copy is from before #10"
        );
        for ((table, c), old) in TABLES.iter().zip(&columns).zip(&before) {
            assert_eq!(&rows(&copy, table, c), old, "d304: {table} in the copy");
        }
    }

    /// d293: a 0.2.0 database upgrades through the guarded open and the next migrations (meeting
    /// #10, agent #11) in whichever order the builds carrying them arrive: every old row and column
    /// stays, the copy made before each step is the state from before it, the foreign keys hold and
    /// cascade, and a deleted meeting's id is not used again. It lands with the second of the two,
    /// so both must be here: without them it would upgrade nothing and still pass.
    #[test]
    fn d293_a_0_2_0_database_upgrades_in_either_order() {
        const TABLES: [&str; 6] = [
            "meetings",
            "speakers",
            "segments",
            "flags",
            "mic_gaps",
            "agent_jobs",
        ];
        assert!(meeting::list().len() > 9, "meeting #10 is not in the list");
        assert!(agent::list().len() > 10, "agent #11 is not in the list");
        for order in [["meeting", "agent"], ["agent", "meeting"]] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("whisper.db");
            let (columns, before) = {
                let mut conn = Connection::open(&path).unwrap();
                apply(&mut conn, &build_with(&[])).unwrap();
                conn.execute_batch(
                    "INSERT INTO meetings (id, started_at, dir, platform, status, capture_source)
                       VALUES (1, '2026-12-01T09:00:00Z', 'd1', 'meet', 'ready', 'browser');
                     INSERT INTO meetings (id, started_at, dir) VALUES (7, '2026-12-02T09:00:00Z', 'd7');
                     DELETE FROM meetings WHERE id = 7;
                     INSERT INTO speakers (meeting_id, label, name, source)
                       VALUES (1, 'S1', 'Priya', 'user');
                     INSERT INTO segments (meeting_id, label, start_ms, end_ms, text)
                       VALUES (1, 'S1', 0, 900, 'hello');
                     INSERT INTO flags (meeting_id, at_ms) VALUES (1, 500);
                     INSERT INTO mic_gaps (meeting_id, lost_ms, back_ms) VALUES (1, 100, 200);
                     INSERT INTO agent_jobs (id, text, status, created_at)
                       VALUES ('j1', 'water the plants', 'done', 1);",
                )
                .unwrap();
                let columns = TABLES.map(|t| columns_of(&conn, t));
                let before: Vec<_> = TABLES
                    .iter()
                    .zip(&columns)
                    .map(|(t, c)| rows(&conn, t, c))
                    .collect();
                (columns, before)
            };
            let mut arrived = Vec::new();
            for next in order {
                let was = build_with(&arrived);
                arrived.push(next);
                let now = build_with(&arrived);
                let mut conn = Connection::open(&path).unwrap();
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
                apply_guarded(&mut conn, &now)
                    .unwrap_or_else(|e| panic!("{order:?} at {next}: {e:#}"));
                for (feature, list) in now {
                    assert_eq!(version(&conn, feature), list.len() as i64, "{feature}");
                }
                if now
                    .iter()
                    .map(|f| f.1.len())
                    .ne(was.iter().map(|f| f.1.len()))
                {
                    let copy = Connection::open(bak(&path)).unwrap();
                    for (feature, list) in was {
                        assert_eq!(version(&copy, feature), list.len() as i64, "the copy");
                    }
                }
                for ((table, c), old) in TABLES.iter().zip(&columns).zip(&before) {
                    assert_eq!(&rows(&conn, table, c), old, "{order:?} at {next}: {table}");
                }
                assert!(fk_on(&conn));
                assert_eq!(count(&conn, "pragma_foreign_key_check"), 0);
            }
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            conn.execute_batch(
                "INSERT INTO meetings (started_at, dir) VALUES ('2026-12-03T09:00:00Z', 'd8');",
            )
            .unwrap();
            assert_eq!(conn.last_insert_rowid(), 8, "{order:?}: id 7 is not reused");
            conn.execute_batch("DELETE FROM meetings WHERE id = 1;")
                .unwrap();
            for table in ["speakers", "segments", "flags", "mic_gaps"] {
                assert_eq!(
                    count(&conn, table),
                    0,
                    "{order:?}: {table} follows its meeting"
                );
            }
        }
    }
}
