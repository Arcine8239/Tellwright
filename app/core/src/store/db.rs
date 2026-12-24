//! The SQLite database (WAL, FTS5) and the rulesheet files. Implements `whisper_ai::Store`.

use crate::ipc::settings::{CommentRow, Keybind, ModeRow};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use whisper_ai::store::{Comment, Store};

/// The database handle. Cheap to clone; every clone shares one connection.
#[derive(Clone)]
pub struct Db {
    /// Writes, one at a time.
    conn: Arc<Mutex<Connection>>,
    /// d197 (b): reads, on their own query-only connection, so a write waiting for the database
    /// (or holding `conn` through a long change) never holds up the dictation session's reads,
    /// the tray or the window. whisper.db is in WAL mode, where a reader sees the last committed
    /// state and waits for no writer.
    reader: Arc<Mutex<Connection>>,
    /// The Markdown folder; the user may change it (settings, planner #27).
    docs: Arc<Mutex<PathBuf>>,
    /// d197: the writes committed, and who to signal (`changes`, `on_change`).
    changes: Arc<Changes>,
}

/// d197 (vb-pf-M1): a count of the connection's commits (and rulesheet file writes), and the
/// channels signalled after each.
#[derive(Default)]
struct Changes {
    count: std::sync::atomic::AtomicU64,
    listeners: Mutex<Vec<crossbeam_channel::Sender<()>>>,
}

impl Changes {
    fn bump(&self) {
        self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut listeners = self.listeners.lock().unwrap_or_else(|p| p.into_inner());
        listeners.retain(|tx| tx.send(()).is_ok());
    }
}

/// Refuses a mode name that could leave the rulesheet folder or isn't a valid Windows file name.
pub fn check_mode_name(name: &str) -> anyhow::Result<&str> {
    let n = name.trim();
    anyhow::ensure!(!n.is_empty(), "a mode needs a name");
    anyhow::ensure!(
        n.chars().count() <= 64,
        "mode names are at most 64 characters"
    );
    anyhow::ensure!(
        !n.chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)),
        "a mode name can't contain < > : \" / \\ | ? * or control characters: {n:?}"
    );
    anyhow::ensure!(
        !n.starts_with('.') && !n.ends_with('.'),
        "a mode name can't start or end with a dot: {n:?}"
    );
    let stem = n.split('.').next().unwrap_or(n).to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    anyhow::ensure!(
        !reserved.contains(&stem.as_str()) && !numbered,
        "{n:?} is a reserved Windows name"
    );
    Ok(n)
}

pub(crate) fn ts(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn parse_ts(s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
}

/// The stored keybinds, on `conn`.
fn keybinds_on(conn: &Connection) -> rusqlite::Result<Vec<Keybind>> {
    let mut st = conn.prepare("SELECT action, binding FROM keybinds ORDER BY rowid")?;
    let rows = st
        .query_map([], |r| {
            Ok(Keybind {
                action: r.get(0)?,
                binding: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// A setting's stored value, on `conn`.
fn setting_on(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
}

impl Db {
    pub fn open(dir: &Path, docs: &Path) -> anyhow::Result<Db> {
        std::fs::create_dir_all(dir)?;
        let mut conn = Connection::open(dir.join("whisper.db"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(super::migrations::BUSY_TIMEOUT)?;
        super::migrations::apply_all(&mut conn)?;
        let changes = Arc::new(Changes::default());
        let hook = Arc::clone(&changes);
        // Runs inside each commit of a write (never for a read): it only counts and signals. The
        // reader is query-only, so only this connection's writes are counted.
        conn.commit_hook(Some(move || {
            hook.bump();
            false
        }));
        // d197 (VB): the same file as the writer, with its PRAGMAs (WAL is the file's), and
        // query-only.
        let reader = Connection::open(dir.join("whisper.db"))?;
        reader.pragma_update(None, "foreign_keys", "ON")?;
        reader.busy_timeout(super::migrations::BUSY_TIMEOUT)?;
        reader.pragma_update(None, "query_only", true)?;
        let db = Db {
            conn: Arc::new(Mutex::new(conn)),
            reader: Arc::new(Mutex::new(reader)),
            docs: Arc::new(Mutex::new(docs.to_path_buf())),
            changes,
        };
        // VC no-trace 3: a meeting's delete runs its checkpoint holding both.
        let file = dir.join("whisper.db");
        super::locks::register(&file, super::locks::Rank::Writer, &db.conn);
        super::locks::register(&file, super::locks::Rank::Reader, &db.reader);
        // d168's one-time check (d225) runs at app start on its own thread, with its notice
        // (`start_runtime`), so opening the database never waits for it (d197).
        Ok(db)
    }

    /// d197 (vb-pf-M1): how many writes this database has committed since it opened (a rulesheet
    /// file write counts too). Lock-free: the dictation session compares it with its snapshot's
    /// and never touches the connection.
    pub fn changes(&self) -> u64 {
        self.changes.count.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// op-snap-M1/M2: [`Db::changes`] with every write it counts committed. SQLite counts a write
    /// in its commit hook, before the commit is written, and each write holds the writer's guard
    /// until its commit is done, so the count is read under that guard. It waits for a write in
    /// progress: only a worker thread calls it, never the dictation session.
    pub(crate) fn changes_landed(&self) -> u64 {
        let _writer = self.conn();
        self.changes()
    }

    /// d197: a channel that gets a signal after each counted write, for the dictation store
    /// worker's refresh.
    pub(crate) fn on_change(&self) -> crossbeam_channel::Receiver<()> {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.changes
            .listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx);
        rx
    }

    /// op-snap-M1 (tests): a listener that is already full, so the next counted write's commit
    /// hook blocks on it (after the listeners before it were signalled, before the commit is
    /// written) until the receiver takes one signal.
    #[cfg(test)]
    pub(crate) fn on_change_full(&self) -> crossbeam_channel::Receiver<()> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        tx.send(()).unwrap();
        self.changes
            .listeners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx);
        rx
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves SQLite consistent (each call is one statement or a
        // transaction), so a poisoned lock is safe to reuse.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Mode names compare case-insensitively ("Email" is "email"): their rulesheet files live on
    /// NTFS, where the two would be one file (VB L3).
    pub fn ensure_mode(&self, name: &str) -> anyhow::Result<bool> {
        let name = check_mode_name(name)?;
        let conn = self.conn();
        let exists: bool = conn.query_row(
            "SELECT count(*) > 0 FROM modes WHERE lower(name) = lower(?1)",
            [name],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO modes (name, created_at) VALUES (?1, ?2)",
            rusqlite::params![name, ts(&Utc::now())],
        )?;
        Ok(true)
    }

    pub fn list_modes(&self) -> anyhow::Result<Vec<String>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT name FROM modes ORDER BY created_at, rowid")?;
        let rows = st
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn comment_rows(&self, mode: &str) -> anyhow::Result<Vec<CommentRow>> {
        let conn = self.conn();
        let mut st = conn
            .prepare("SELECT id, at, draft, text FROM comments WHERE mode = ?1 ORDER BY at, id")?;
        let rows = st
            .query_map([mode], |r| {
                Ok(CommentRow {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    draft: r.get(2)?,
                    text: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn delete_comment(&self, mode: &str, id: i64) -> anyhow::Result<()> {
        let conn = self.conn();
        super::migrations::drop_backup_of(&conn)?;
        conn.execute(
            "DELETE FROM comments WHERE mode = ?1 AND id = ?2",
            rusqlite::params![mode, id],
        )?;
        Ok(())
    }

    pub fn mode_table(&self) -> anyhow::Result<Vec<ModeRow>> {
        let conn = self.conn();
        let mut st =
            conn.prepare("SELECT exe, title_contains, mode, priority FROM mode_table ORDER BY id")?;
        let rows = st
            .query_map([], |r| {
                Ok(ModeRow {
                    exe: r.get(0)?,
                    title_contains: r.get(1)?,
                    mode: r.get(2)?,
                    priority: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Replaces the whole table, creating any new mode it names. All or nothing.
    pub fn set_mode_table(&self, rows: &[ModeRow]) -> anyhow::Result<()> {
        for r in rows {
            check_mode_name(&r.mode)?;
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM mode_table", [])?;
        for r in rows {
            let mode = r.mode.trim();
            tx.execute(
                "INSERT INTO mode_table (exe, title_contains, mode, priority) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![r.exe.trim(), r.title_contains.trim(), mode, r.priority],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO modes (name, created_at) VALUES (?1, ?2)",
                rusqlite::params![mode, ts(&Utc::now())],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn keybinds(&self) -> anyhow::Result<Vec<Keybind>> {
        Ok(keybinds_on(&self.conn())?)
    }

    /// d197 (VB): `keybinds` on the read connection, for a reader that must not wait for a write.
    pub fn read_keybinds(&self) -> anyhow::Result<Vec<Keybind>> {
        self.with_reader(keybinds_on)
    }

    pub fn set_keybinds(&self, binds: &[Keybind]) -> anyhow::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for b in binds {
            tx.execute(
                "INSERT INTO keybinds (action, binding) VALUES (?1, ?2)
                 ON CONFLICT (action) DO UPDATE SET binding = excluded.binding",
                rusqlite::params![b.action, b.binding],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A runtime setting's stored value, if any.
    pub fn setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(setting_on(&self.conn(), key)?)
    }

    /// d197 (VB): `setting` on the read connection, for a reader that must not wait for a write.
    pub fn read_setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.with_reader(|c| setting_on(c, key))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    pub fn docs(&self) -> PathBuf {
        self.docs.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Points the Markdown folder somewhere else (files already written stay where they are).
    pub fn set_docs(&self, dir: &Path) {
        *self.docs.lock().unwrap_or_else(|p| p.into_inner()) = dir.to_path_buf();
        self.changes.bump();
    }

    pub fn job(&self, kind: &str) -> anyhow::Result<Option<JobRow>> {
        let row = self
            .conn()
            .query_row(
                "SELECT kind, next_run, last_run, late FROM jobs WHERE kind = ?1",
                [kind],
                |r| {
                    let opt = |s: Option<String>| s.as_deref().map(parse_ts).transpose();
                    Ok(JobRow {
                        kind: r.get(0)?,
                        next_run: opt(r.get(1)?)?,
                        last_run: opt(r.get(2)?)?,
                        late: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn set_job(&self, row: &JobRow) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO jobs (kind, next_run, last_run, late) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (kind) DO UPDATE SET next_run = excluded.next_run,
                last_run = excluded.last_run, late = excluded.late",
            rusqlite::params![
                row.kind,
                row.next_run.as_ref().map(ts),
                row.last_run.as_ref().map(ts),
                row.late as i64
            ],
        )?;
        Ok(())
    }

    fn rulesheet_path(&self, mode: &str) -> anyhow::Result<PathBuf> {
        Ok(self
            .docs()
            .join("rulesheet")
            .join(format!("{}.md", check_mode_name(mode)?)))
    }

    /// d197 (b): the read connection. A read that must not wait for a write (the dictation
    /// session's, the tray's, any command's) goes here; writes stay on `conn`, and so does a read
    /// that must see a change being made (read-after-write, inside the change). VB: no statement
    /// or transaction of its outlives the call that took it (no `BEGIN` left open, no statement
    /// kept), so it never holds a snapshot that keeps a checkpoint from emptying the log.
    pub(crate) fn reader(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.reader.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// d197 (b): this database with the read connection in the writer's place, so every method on
    /// it reads there: a batch of reads written against `Db` (the dictation snapshot's) never
    /// waits for a write. A write through it fails at once: the read connection is query-only.
    ///
    /// VB: on it `conn()` and `reader()` are the same lock, so a method that takes one and, while
    /// still holding it, takes the other (`conn()` then `reader()`, `with_reader` or a `read_`
    /// method) never returns. No `Db` method nests them;
    /// `tests::d197_no_db_method_takes_the_reader_while_it_holds_the_writer` keeps it so.
    pub(crate) fn reading(&self) -> Db {
        Db {
            conn: Arc::clone(&self.reader),
            reader: Arc::clone(&self.reader),
            docs: Arc::clone(&self.docs),
            changes: Arc::clone(&self.changes),
        }
    }

    /// d197 (b): runs a read on the read connection, never the one writes hold.
    pub(crate) fn with_reader<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        Ok(f(&self.reader())?)
    }

    /// Runs `f` on the connection (for the notes index in `markdown.rs`).
    pub(crate) fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        f(&mut self.conn())
    }
}

impl Store for Db {
    fn comments(&self, mode: &str) -> anyhow::Result<Vec<Comment>> {
        let conn = self.conn();
        let mut st =
            conn.prepare("SELECT at, draft, text FROM comments WHERE mode = ?1 ORDER BY at, id")?;
        let rows = st
            .query_map([mode], |r| {
                Ok(Comment {
                    at: parse_ts(&r.get::<_, String>(0)?)?,
                    draft: r.get(1)?,
                    text: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    fn add_comment(&self, mode: &str, c: Comment) -> anyhow::Result<()> {
        let mode = check_mode_name(mode)?;
        self.conn().execute(
            "INSERT INTO comments (mode, at, draft, text) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![mode, ts(&c.at), c.draft, c.text],
        )?;
        Ok(())
    }

    fn rulesheet(&self, mode: &str) -> anyhow::Result<String> {
        match std::fs::read_to_string(self.rulesheet_path(mode)?) {
            Ok(s) => Ok(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes through a temp file and a rename, so a crash never leaves a half-written rulesheet.
    fn set_rulesheet(&self, mode: &str, text: &str) -> anyhow::Result<()> {
        let path = self.rulesheet_path(mode)?;
        let dir = path.parent().expect("rulesheet path has a folder");
        std::fs::create_dir_all(dir)?;
        let tmp = path.with_extension("md.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        self.changes.bump();
        Ok(())
    }
}

/// One scheduled job's times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub kind: String,
    pub next_run: Option<DateTime<Utc>>,
    pub last_run: Option<DateTime<Utc>>,
    pub late: bool,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use tempfile::TempDir;

    pub(crate) fn temp_db() -> (Db, TempDir) {
        let tmp = TempDir::new().unwrap();
        let db = Db::open(&tmp.path().join("data"), &tmp.path().join("docs")).unwrap();
        (db, tmp)
    }

    /// d197 (b): a read through `with_reader` doesn't wait for a write holding the store's
    /// connection (the dictation session's reads, the tray's), and sees what was committed.
    #[test]
    fn a_read_does_not_wait_for_a_write_holding_the_store() {
        let (db, _tmp) = temp_db();
        assert!(db.ensure_mode("cover letter").unwrap());
        let held = db.conn();
        let reader = db.clone();
        let (sent, got) = std::sync::mpsc::channel();
        // Left running if it waits (the RED state): the test fails on the timeout below.
        std::thread::spawn(move || {
            let n = reader.with_reader(|c| {
                c.query_row(
                    "SELECT count(*) FROM modes WHERE name = 'cover letter'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            });
            let _ = sent.send(n.map_err(|e| e.to_string()));
        });
        let read = got.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        assert_eq!(read.expect("the read waited for the held store"), Ok(1));
    }

    /// VB: the reads made through `reading()` (the tray's store lines, the dictation snapshot's)
    /// return while the writer is held, so none of them takes the one lock twice.
    #[test]
    fn d197_reads_through_reading_return_while_the_writer_is_held() {
        let (db, _tmp) = temp_db();
        db.set_setting(crate::ipc::settings::KEEP_DICTATIONS_KEY, "on")
            .unwrap();
        let held = db.conn();
        let reading = db.reading();
        let (sent, got) = std::sync::mpsc::channel();
        // Left running if a read locks twice: the test fails on the timeout below.
        std::thread::spawn(move || {
            let read = (|| -> anyhow::Result<(usize, bool, i64)> {
                let binds = crate::ipc::settings::keybinds_of(&reading)?;
                let keep = crate::ipc::settings::keep_dictations_of(&reading)?;
                let modes = reading
                    .with_reader(|c| c.query_row("SELECT count(*) FROM modes", [], |r| r.get(0)))?;
                Ok((binds.len(), keep, modes))
            })();
            let _ = sent.send(read.map_err(|e| format!("{e:#}")));
        });
        let read = got.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        let (binds, keep, _) = read
            .expect("a read through reading() locked twice")
            .unwrap();
        assert!(binds > 0);
        assert!(keep);
    }

    /// VB: on a `reading()` copy the writer and the reader are one lock, so a `Db` method that
    /// takes `conn()` and then the reader would never return there. No method body here may do
    /// both (a method that needs both takes them one after the other, in separate methods).
    #[test]
    fn d197_no_db_method_takes_the_reader_while_it_holds_the_writer() {
        let src = include_str!("db.rs").replace("\r\n", "\n");
        let code = src
            .split("#[cfg(test)]\npub(crate) mod tests")
            .next()
            .unwrap();
        let mut both = Vec::new();
        let mut name = String::new();
        let mut body = String::new();
        let mut check = |name: &str, body: &str| {
            let writer = body.contains("self.conn()") || body.contains("self.with_conn(");
            let reader = body.contains("self.reader()")
                || body.contains("self.with_reader(")
                || body.contains("self.read_");
            if writer && reader {
                both.push(name.to_string());
            }
        };
        for line in code.lines() {
            let t = line.trim_start();
            let is_fn = line.starts_with("    ")
                && !line.starts_with("     ")
                && (t.starts_with("fn ")
                    || t.starts_with("pub fn ")
                    || t.starts_with("pub(crate) fn "));
            if is_fn {
                check(&name, &body);
                name = t.to_string();
                body.clear();
            } else if !line.starts_with(' ') && !line.is_empty() {
                check(&name, &body);
                name.clear();
                body.clear();
            } else {
                body.push_str(line);
                body.push('\n');
            }
        }
        check(&name, &body);
        assert!(
            both.is_empty(),
            "these take the writer and the reader: {both:?}"
        );
    }

    /// d197 (b): the read connection can't write, so no write slips past the writer's lock.
    #[test]
    fn the_read_connection_refuses_writes() {
        let (db, _tmp) = temp_db();
        let wrote = db.with_reader(|c| {
            c.execute("INSERT INTO modes (name, created_at) VALUES ('x', 'y')", [])
        });
        assert!(wrote.is_err(), "{wrote:?}");
    }

    #[test]
    fn ensure_mode_creates_once() {
        let (db, _tmp) = temp_db();
        assert!(db.ensure_mode("cover letter").unwrap());
        assert!(!db.ensure_mode("cover letter").unwrap());
        assert!(!db.ensure_mode("Cover Letter").unwrap(), "case-insensitive");
        assert!(
            !db.ensure_mode("EMAIL").unwrap(),
            "a seeded mode in another case"
        );
        assert!(db
            .list_modes()
            .unwrap()
            .contains(&"cover letter".to_string()));
    }

    #[test]
    fn migrations_runtime_seed() {
        let (db, _tmp) = temp_db();
        let rows = db.mode_table().unwrap();
        let pairs: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.title_contains.as_str(), r.mode.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("gmail", "email"),
                ("discord", "chill message"),
                ("chatgpt", "AI prompt"),
                ("notion|obsidian|onenote", "notes"),
            ]
        );
        for m in ["basic", "email", "chill message", "AI prompt", "notes"] {
            assert!(db.list_modes().unwrap().contains(&m.to_string()), "{m}");
        }
    }

    #[test]
    fn db_store_roundtrip() {
        let (db, tmp) = temp_db();
        let c = Comment {
            at: Utc.with_ymd_and_hms(2026, 11, 29, 10, 0, 0).unwrap(),
            draft: "Hi prof".into(),
            text: "more formal".into(),
        };
        db.add_comment("email", c.clone()).unwrap();
        assert_eq!(db.comments("email").unwrap(), vec![c]);
        assert!(db.comments("notes").unwrap().is_empty());

        db.set_rulesheet("email", "- keep it short\n").unwrap();
        let file = tmp.path().join("docs").join("rulesheet").join("email.md");
        assert_eq!(std::fs::read_to_string(file).unwrap(), "- keep it short\n");
        assert_eq!(db.rulesheet("email").unwrap(), "- keep it short\n");
        assert_eq!(db.rulesheet("notes").unwrap(), "");
    }

    #[test]
    fn data_survives_reopen() {
        let tmp = TempDir::new().unwrap();
        let (data, docs) = (tmp.path().join("data"), tmp.path().join("docs"));
        Db::open(&data, &docs)
            .unwrap()
            .ensure_mode("cover letter")
            .unwrap();
        let db = Db::open(&data, &docs).unwrap();
        assert!(!db.ensure_mode("cover letter").unwrap());
    }

    #[test]
    fn delete_comment_removes_the_database_copy() {
        let (db, tmp) = temp_db();
        let c = Comment {
            at: Utc::now(),
            draft: "d".into(),
            text: "t".into(),
        };
        db.add_comment("email", c).unwrap();
        let id = db.comment_rows("email").unwrap()[0].id;
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        db.delete_comment("email", id).unwrap();
        assert!(!copy.exists());
    }

    #[test]
    fn delete_comment_only_in_its_mode() {
        let (db, _tmp) = temp_db();
        let c = Comment {
            at: Utc::now(),
            draft: "d".into(),
            text: "t".into(),
        };
        db.add_comment("email", c).unwrap();
        let id = db.comment_rows("email").unwrap()[0].id;
        db.delete_comment("notes", id).unwrap();
        assert_eq!(db.comment_rows("email").unwrap().len(), 1);
        db.delete_comment("email", id).unwrap();
        assert!(db.comment_rows("email").unwrap().is_empty());
    }

    /// Mode names reach file paths through IPC; anything that could leave the rulesheet folder is refused.
    #[test]
    fn mode_names_cannot_escape_the_folder() {
        let (db, _tmp) = temp_db();
        for bad in [
            "..", "../x", "a\\b", "a/b", "C:x", "", "  ", "con", "a\0b", "x?",
        ] {
            assert!(db.set_rulesheet(bad, "x").is_err(), "{bad:?}");
            assert!(db.ensure_mode(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn settings_roundtrip() {
        let (db, _tmp) = temp_db();
        assert_eq!(db.setting("work_mode_idle").unwrap(), None);
        db.set_setting("work_mode_idle", "60").unwrap();
        db.set_setting("work_mode_idle", "never").unwrap();
        assert_eq!(
            db.setting("work_mode_idle").unwrap().as_deref(),
            Some("never")
        );
    }

    #[test]
    fn mode_table_and_keybinds_roundtrip() {
        let (db, _tmp) = temp_db();
        let rows = vec![ModeRow {
            exe: "slack.exe".into(),
            title_contains: "".into(),
            mode: "chill message".into(),
            priority: 3,
        }];
        db.set_mode_table(&rows).unwrap();
        assert_eq!(db.mode_table().unwrap(), rows);

        let binds = vec![Keybind {
            action: "dictation".into(),
            binding: "Ctrl+Alt+D".into(),
        }];
        db.set_keybinds(&binds).unwrap();
        assert_eq!(db.keybinds().unwrap(), binds);
    }
}
