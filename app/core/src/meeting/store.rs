//! The meeting tables (store/migrations/meeting.rs) behind one connection.

use crate::ipc::meeting::{
    CaptureSource, MeetingRow, MeetingStatus, MicGap, Platform, Segment, SpeakerRow,
};
use anyhow::Context;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// The meeting tables. Opened on the app's database file, so it shares the schema with D1-RUNTIME.
pub struct MeetingDb {
    /// Writes, one at a time.
    conn: Arc<Mutex<Connection>>,
    /// d197: reads, on their own connection, so a write waiting for the database (or holding
    /// `conn` through a long change) never holds up the Meetings list or a meeting's view. The
    /// file is in WAL mode, where a reader sees the last committed state and waits for no writer.
    /// A read that must see a change being made stays on `conn` (VB). No statement or transaction
    /// of its outlives the call that took it, so it never keeps a checkpoint from emptying the log.
    reader: Arc<Mutex<Connection>>,
    /// The database file: a delete's clean-up opens its own connection to it (d197).
    path: PathBuf,
    /// d176: this start created the meeting tables (a new, damaged or replaced database).
    created: bool,
    /// d197: the service tick's tries at a clean-up still owed. Held while a clean-up runs, so two
    /// never run at once; never while the meetings' connection is held.
    retries: Mutex<Retries>,
    /// d199 tests: when set, writing the owed clean-up's marker fails, as on a busy database.
    #[cfg(test)]
    marker_fails: std::sync::atomic::AtomicBool,
    /// vb-d199-M1 tests: when set, a delete stops right after its rows are gone, before its
    /// clean-up, as a quit or a crash there would.
    #[cfg(test)]
    quits_before_clean_up: std::sync::atomic::AtomicBool,
}

/// What a meeting's capture recorded (`MeetingDb::capture`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRow {
    pub source: CaptureSource,
    pub app: Option<String>,
    pub echo_cancelled: bool,
    pub mic_recorded: bool,
    pub call_silent: bool,
    /// The mic recorded (decision 78 (d)), and whether it stood in for the one picked in Settings.
    pub mic_name: Option<String>,
    pub mic_fallback: bool,
    /// Windows' privacy switches kept the mic closed; the mic sent only exact zeros (vc-hunt-M8).
    pub mic_blocked: bool,
    pub mic_silent: bool,
}

/// Where a speaker's name came from (`speakers.source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameSource {
    Page,
    Voice,
    Rename,
    User,
    Unknown,
}

impl NameSource {
    fn as_str(self) -> &'static str {
        match self {
            NameSource::Page => "page",
            NameSource::Voice => "voice",
            NameSource::Rename => "rename",
            NameSource::User => "user",
            NameSource::Unknown => "unknown",
        }
    }
}

pub(crate) fn status_str(s: MeetingStatus) -> &'static str {
    match s {
        MeetingStatus::Recording => "recording",
        MeetingStatus::Processing => "processing",
        MeetingStatus::Waiting => "processing",
        MeetingStatus::Ready => "ready",
        MeetingStatus::Failed => "failed",
        MeetingStatus::Unfinished => "unfinished",
    }
}

fn status_from(s: &str) -> MeetingStatus {
    match s {
        "recording" => MeetingStatus::Recording,
        "processing" => MeetingStatus::Processing,
        "failed" => MeetingStatus::Failed,
        "unfinished" => MeetingStatus::Unfinished,
        "waiting" => MeetingStatus::Waiting,
        _ => MeetingStatus::Ready,
    }
}

fn platform_str(p: Platform) -> &'static str {
    match p {
        Platform::Meet => "meet",
        Platform::Zoom => "zoom",
    }
}

fn platform_from(s: Option<String>) -> Option<Platform> {
    match s.as_deref() {
        Some("meet") => Some(Platform::Meet),
        Some("zoom") => Some(Platform::Zoom),
        _ => None,
    }
}

/// An embedding as little-endian f32 bytes.
pub(crate) fn emb_to_blob(emb: &[f32]) -> Vec<u8> {
    emb.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub(crate) fn blob_to_emb(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// d189 L1: the prefs key that says a delete's clean-up couldn't finish, so the service tick
/// tries it again (`MeetingDb::retry_scrub`).
const SCRUB_PENDING: &str = "scrub_pending";

/// vc-t17-del-M2: the prefs key that says the one-time clean-up of an older version's data is done.
const SCRUBBED_ONCE: &str = "scrubbed_once";

/// d189 L1 and vc-t17-del-M2: after a meeting's delete, no copy of its text is left in whisper.db
/// or its -wal and -shm files. Every connection overwrites what it deletes (`apply_all`), so the
/// log is emptied into the database and truncated (a TRUNCATE checkpoint). The first time only,
/// the copies an older version's index rebuilds left are cleaned up first: the notes index is
/// merged (its optimize) and the file rewritten (VACUUM). A reader holding the log keeps the
/// checkpoint from running; too little disk space for the rewrite has the free pages overwritten
/// in place instead (`wipe_free_pages`, vc-t17-del-L4). Either way the rest is owed
/// (`SCRUB_PENDING`), and the service tick tries it again after a growing wait
/// (`MeetingDb::retry_scrub`), never the next start: d197, the start must not wait on it. Never
/// fails the delete, which is done. Returns why it isn't finished, if it isn't.
fn scrub_or_owe(conn: &Connection, path: &Path) -> Option<String> {
    let why = match scrub(conn, path) {
        Ok(None) => return None,
        Ok(Some(why)) => why,
        Err(e) => e.to_string(),
    };
    log::warn!("meeting delete: clean-up not finished ({why}); the service tick tries it again");
    Some(why)
}

/// Notes that a delete's clean-up is owed (`SCRUB_PENDING`).
fn owe_scrub(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meeting_prefs (key, value) VALUES (?1, '1') \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [SCRUB_PENDING],
    )?;
    Ok(())
}

/// `scrub_or_owe`'s work: `None` when all of it is done, else why not.
fn scrub(conn: &Connection, path: &Path) -> rusqlite::Result<Option<String>> {
    let mut why = None;
    if !scrubbed_once(conn)? {
        conn.execute("INSERT INTO notes_fts (notes_fts) VALUES ('optimize')", [])?;
        match conn.execute_batch("VACUUM") {
            Ok(()) => {
                conn.execute(
                    "INSERT INTO meeting_prefs (key, value) VALUES (?1, '1') \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    [SCRUBBED_ONCE],
                )?;
            }
            // vc-t17-del-L4: the rewrite needs about the file's size again in free disk space.
            Err(e) => {
                log::warn!(
                    "meeting delete: the database wasn't rewritten ({e}); its free pages are \
                     overwritten instead, and the service tick rewrites it later"
                );
                wipe_free_pages(conn)?;
                why = Some(format!("the database couldn't be rewritten: {e}"));
            }
        }
    }
    if !checkpoint_holding_all(conn, path)? && why.is_none() {
        why = Some(
            "the database was in use (another program reading it, or a read of Tellwright's that \
             didn't end in time)"
                .to_string(),
        );
    }
    // d199: the marker goes only once it is done, so a quit or a crash before then leaves it owed.
    if why.is_none() {
        conn.execute("DELETE FROM meeting_prefs WHERE key = ?1", [SCRUB_PENDING])?;
    }
    Ok(why)
}

/// Whether the one-time clean-up's rewrite is done (`SCRUBBED_ONCE`).
fn scrubbed_once(conn: &Connection) -> rusqlite::Result<bool> {
    noted(conn, SCRUBBED_ONCE)
}

/// Whether prefs key `key` is set.
fn noted(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) > 0 FROM meeting_prefs WHERE key = ?1",
        [key],
        |r| r.get(0),
    )
}

/// B8: the reindex's log is emptied (`CHECKPOINT_PENDING` cleared).
fn forget_reindex(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM meeting_prefs WHERE key = ?1",
        [crate::store::markdown::CHECKPOINT_PENDING],
    )?;
    Ok(())
}

/// The TRUNCATE checkpoint, waiting at most `wait` for readers. VC no-trace 2: done only when
/// SQLite says so, from its result (busy, log, checkpointed): not busy, and every page of the log
/// written to the database.
fn checkpoint_waiting(conn: &Connection, wait: std::time::Duration) -> rusqlite::Result<bool> {
    conn.busy_timeout(wait)?;
    let result = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    });
    conn.busy_timeout(crate::store::migrations::BUSY_TIMEOUT)?;
    let (busy, log, checkpointed) = result?;
    Ok(busy == 0 && log == checkpointed)
}

/// VC no-trace 3: a delete's checkpoint, holding the connections `store::locks` notes for the file
/// (store::Db's writer and reader, the meetings' writer and reader). No read on those outlives its
/// call, so none has a snapshot open while they are held. A read on a connection it doesn't hold
/// (the agent's own, vb-d197-L1, or another program's) can still keep it busy: then it waits for
/// none (that read won't end in a moment), and the rest is owed and retried (d199). Most of the log is written to the database first, holding
/// nothing (a PASSIVE checkpoint, which waits for no one), so what is held is short. Whisper's
/// own reads that don't end within `HOLD_WAIT` leave it owed too.
fn checkpoint_holding_all(conn: &Connection, path: &Path) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
    crate::store::locks::holding_all(path, HOLD_WAIT, || {
        checkpoint_waiting(conn, std::time::Duration::ZERO)
    })
    .unwrap_or(Ok(false))
}

/// How long a delete's checkpoint waits for Whisper's own connections to be let go.
const HOLD_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What a meeting delete's clean-up did (`MeetingDb::delete_meeting`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanUp {
    Done,
    /// Not finished, for this reason: the service tick tries it again (`MeetingDb::retry_scrub`).
    Owed(String),
}

/// What the service tick's `MeetingDb::retry_scrub` did about a delete's clean-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// None is owed.
    NothingOwed,
    /// One is owed, but its wait isn't over.
    NotYet,
    /// It ran and finished.
    Finished,
    /// It ran and still isn't finished: tried again after a longer wait.
    StillOwed,
}

/// d197, d199: when the service tick next tries a delete's clean-up still owed, and the wait after
/// a try that fails (`MeetingDb::retry_scrub`).
struct Retries {
    /// `None`: not set yet (owed since before this start); the tick that first sees it sets it,
    /// `AFTER_START` on.
    next: Option<DateTime<Utc>>,
    wait: chrono::TimeDelta,
    /// d199 (VC): owed, but its marker (`SCRUB_PENDING`) couldn't be written (a busy database):
    /// owed here instead, and every tick writes the marker again until it is, so the clean-up
    /// still survives a quit or a crash after that.
    unmarked: bool,
}

impl Default for Retries {
    fn default() -> Self {
        Self {
            next: None,
            wait: FIRST_WAIT,
            unmarked: false,
        }
    }
}

/// d199: the first wait before a clean-up still owed is tried again, and the longest (`longer`).
const FIRST_WAIT: chrono::TimeDelta = chrono::TimeDelta::seconds(10);
const LONGEST_WAIT: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

/// d199: a clean-up owed from before this start is first tried this long after the service tick
/// first sees it: within a few minutes of the start, never during the start itself.
const AFTER_START: chrono::TimeDelta = chrono::TimeDelta::minutes(1);

/// The wait after a clean-up try that failed, given the one before it: twice as long, so a
/// reader that keeps the log for long isn't fought every few seconds, at most 5 minutes (d199).
fn longer(wait: chrono::TimeDelta) -> chrono::TimeDelta {
    (wait * 2).min(LONGEST_WAIT)
}

/// vc-t17-del-L4: overwrites the database's free pages in place, without the extra disk space a
/// rewrite (VACUUM) needs. A scratch table of zero-filled blobs takes every free page, a few
/// hundred at a time, and dropping it with secure_delete on (`apply_all`) leaves them zeroed: the
/// copies an older version's index rebuilds freed are gone, and the file grows a page or so at
/// most. Text left in the unused part of a page still in use waits for the rewrite.
fn wipe_free_pages(conn: &Connection) -> rusqlite::Result<()> {
    let page: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    conn.execute_batch("DROP TABLE IF EXISTS scrub_scratch; CREATE TABLE scrub_scratch (b BLOB);")?;
    let filled = fill_free_pages(conn, page);
    conn.execute_batch("DROP TABLE IF EXISTS scrub_scratch")?;
    filled
}

/// `wipe_free_pages`'s fill: blobs into the scratch table until no page is free.
fn fill_free_pages(conn: &Connection, page: i64) -> rusqlite::Result<()> {
    loop {
        let free: i64 = conn.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
        if free == 0 {
            return Ok(());
        }
        conn.execute(
            "INSERT INTO scrub_scratch (b) VALUES (zeroblob(?1))",
            [free.min(256) * (page - 64)],
        )?;
    }
}

/// One meeting's row plus its folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Meeting {
    pub row: MeetingRow,
    /// Its folder in full (vc-hunt-M1); a meeting stored before has its name only, under the
    /// default notes folder's `meetings`.
    pub dir: String,
}

impl MeetingDb {
    /// Opens (or creates) the database at `path` and applies every pending migration.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut conn =
            Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(crate::store::migrations::BUSY_TIMEOUT)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // d176: no meetings table yet means this start creates the meeting tables.
        let had: bool = conn.query_row(
            "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'meetings'",
            [],
            |r| r.get(0),
        )?;
        crate::store::migrations::apply_all(&mut conn)?;
        // d197: a clean-up a delete left owed isn't run here, where it would hold up the start:
        // the service tick runs it (`retry_scrub`).
        // d197 (VB): the same file as the writer, with its PRAGMAs (WAL is the file's), and
        // query-only.
        let reader =
            Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        reader.busy_timeout(crate::store::migrations::BUSY_TIMEOUT)?;
        reader.pragma_update(None, "foreign_keys", "ON")?;
        reader.pragma_update(None, "query_only", true)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            reader: Arc::new(Mutex::new(reader)),
            path: path.to_path_buf(),
            created: !had,
            retries: Mutex::new(Retries::default()),
            #[cfg(test)]
            marker_fails: Default::default(),
            #[cfg(test)]
            quits_before_clean_up: Default::default(),
        };
        // VC no-trace 3: a delete runs its checkpoint holding both.
        use crate::store::locks::{register, Rank};
        register(path, Rank::Writer, &db.conn);
        register(path, Rank::Reader, &db.reader);
        Ok(db)
    }

    /// d197, d199: the service's scrub tick, every few seconds (vc-t17-del-L4: Whisper is rarely
    /// restarted). A delete's clean-up still owed (a reader kept its checkpoint busy, or there was
    /// too little disk space for its rewrite) is tried again once its wait is over: 10 s after the
    /// delete, or `AFTER_START` after the first tick that sees one owed from before this start,
    /// then twice as long after each try that fails, at most 5 minutes (`longer`). Its marker, if
    /// the delete couldn't write it, is written first (`note_owed`). It runs on its own
    /// connection, as a delete's does, and only logs; once it is done the caller lets the user's
    /// notice go (`Meetings::retry_scrub`). B8: a reindex's log a reader kept busy
    /// (`CHECKPOINT_PENDING`) is emptied on every tick.
    pub fn retry_scrub(&self, now: DateTime<Utc>) -> anyhow::Result<Retry> {
        let mut retries = self.retries();
        if retries.unmarked {
            self.note_owed(&self.conn(), &mut retries);
        }
        let (pending, reindexed) = {
            let conn = self.conn();
            let reindexed = noted(&conn, crate::store::markdown::CHECKPOINT_PENDING)?;
            (noted(&conn, SCRUB_PENDING)? || retries.unmarked, reindexed)
        };
        if !pending {
            *retries = Retries::default();
            if reindexed {
                self.checkpoint_reindex()?;
            }
            return Ok(Retry::NothingOwed);
        }
        let due = *retries.next.get_or_insert(now + AFTER_START);
        if now < due {
            if reindexed {
                self.checkpoint_reindex()?;
            }
            return Ok(Retry::NotYet);
        }
        let owed = match self.open_apart() {
            Ok(conn) => {
                let owed = scrub_or_owe(&conn, &self.path);
                if owed.is_none() {
                    // Its checkpoint emptied the reindex's log too.
                    forget_reindex(&conn)?;
                }
                owed
            }
            Err(e) => {
                log::warn!("meeting delete: the clean-up still owed not tried: {e:#}");
                Some(format!("{e:#}"))
            }
        };
        if owed.is_none() {
            *retries = Retries::default();
            return Ok(Retry::Finished);
        }
        retries.wait = longer(retries.wait);
        retries.next = Some(now + retries.wait);
        Ok(Retry::StillOwed)
    }

    /// B8: empties a reindex's log a reader kept busy, on its own connection: what it can without
    /// waiting for anyone (PASSIVE), then the TRUNCATE only if no reader holds the log, never
    /// waiting for one (vc-d197-reindex-tick-L5: it runs every tick, and a TRUNCATE that waited
    /// would hold up whisper.db's writes for as long). Still busy, the next tick tries again.
    fn checkpoint_reindex(&self) -> anyhow::Result<()> {
        let conn = self.open_apart()?;
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        if checkpoint_waiting(&conn, std::time::Duration::ZERO)? {
            forget_reindex(&conn)?;
        }
        Ok(())
    }

    /// d197 tests: holds the connection writes use, as a long write would.
    #[cfg(test)]
    pub(crate) fn hold_writer(&self) -> MutexGuard<'_, Connection> {
        self.conn()
    }

    /// d199 (VC): notes a delete's clean-up owed (`SCRUB_PENDING`), so it survives a quit or a
    /// crash. If that write fails (a busy database), it is owed here instead (`Retries::unmarked`)
    /// and the next tick writes it again.
    fn note_owed(&self, conn: &Connection, retries: &mut Retries) {
        match self.write_marker(conn) {
            Ok(()) => retries.unmarked = false,
            Err(e) => {
                log::warn!(
                    "meeting delete: the clean-up still owed not noted ({e}); the next tick notes it"
                );
                retries.unmarked = true;
            }
        }
    }

    /// Notes that a delete's clean-up is owed (`SCRUB_PENDING`).
    fn write_marker(&self, conn: &Connection) -> rusqlite::Result<()> {
        #[cfg(test)]
        if self.marker_fails.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some("database is locked (a test's)".into()),
            ));
        }
        owe_scrub(conn)
    }

    /// vb-d199-M1 tests: makes a delete stop after its rows, before its clean-up (`on`).
    #[cfg(test)]
    pub(crate) fn quit_before_clean_up(&self, on: bool) {
        self.quits_before_clean_up
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// d199 tests: makes writing the owed clean-up's marker fail (`on`), as a busy database would.
    #[cfg(test)]
    pub(crate) fn fail_marker(&self, on: bool) {
        self.marker_fails
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// VC no-trace 4 tests: holds the connection reads use, as a read with its snapshot open
    /// would.
    #[cfg(test)]
    pub(crate) fn hold_reader(&self) -> MutexGuard<'_, Connection> {
        self.reader()
    }

    /// d197: a connection of its own to the database file, for a clean-up, so the meetings'
    /// connection isn't held for its seconds. Set up as `apply_all` sets every connection: its
    /// writes wait `BUSY_TIMEOUT` for the write lock, and what it deletes is overwritten
    /// (secure_delete; the notes index's own secure-delete is kept in the file). The file is
    /// already in WAL mode (`open`).
    fn open_apart(&self) -> anyhow::Result<Connection> {
        let conn = Connection::open(&self.path)
            .with_context(|| format!("opening {}", self.path.display()))?;
        conn.busy_timeout(crate::store::migrations::BUSY_TIMEOUT)?;
        conn.pragma_update(None, "secure_delete", 1)?;
        Ok(conn)
    }

    fn retries(&self) -> MutexGuard<'_, Retries> {
        self.retries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves the connection usable; SQLite rolls back on its own.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The connection reads use (d197): never the one writes wait for.
    fn reader(&self) -> MutexGuard<'_, Connection> {
        self.reader.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// d176: whether this start created the meeting tables. Such a database knows none of the
    /// meeting audio folders, so the audio sweep deletes nothing.
    pub fn created_now(&self) -> bool {
        self.created
    }

    pub fn create(&self, started_at: DateTime<Utc>, dir: &str) -> anyhow::Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meetings (started_at, dir, status) VALUES (?1, ?2, 'recording')",
            params![started_at.to_rfc3339(), dir],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_platform(&self, id: i64, platform: Platform) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET platform = ?2 WHERE id = ?1",
            params![id, platform_str(platform)],
        )?;
        Ok(())
    }

    pub fn end(&self, id: i64, ended_at: DateTime<Utc>) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET ended_at = ?2, status = 'processing' WHERE id = ?1",
            params![id, ended_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_status(
        &self,
        id: i64,
        status: MeetingStatus,
        error: Option<&str>,
    ) -> anyhow::Result<()> {
        let n = self.conn().execute(
            "UPDATE meetings SET status = ?2, error = ?3 WHERE id = ?1",
            params![id, status_str(status), error],
        )?;
        anyhow::ensure!(n == 1, "There's no meeting {id}.");
        Ok(())
    }

    /// Queues every meeting a crash left `recording` (Whisper closed mid-meeting) or `processing`
    /// (closed before its summary was saved) to be finished on this start: its audio and notes so far
    /// are transcribed and summed up once work mode is on (t7 Task 8 `crash_meeting_finishes`). Once
    /// per meeting: one already queued after a crash is left to `mark_unfinished` (that crash may
    /// have been its own summary), so it can't take Whisper down on every start. Returns them.
    pub fn queue_crashed(&self) -> anyhow::Result<Vec<i64>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ids: Vec<i64> = tx
            .prepare(
                "SELECT id FROM meetings WHERE status IN ('recording', 'processing') \
                 AND crash_queued = 0 AND id NOT IN (SELECT meeting_id FROM meeting_queue) \
                 ORDER BY id",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for id in &ids {
            tx.execute(
                "UPDATE meetings SET status = 'processing', crash_queued = 1 WHERE id = ?1",
                [id],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO meeting_queue (meeting_id) VALUES (?1)",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Marks every meeting still `recording` (Whisper closed mid-meeting) or `processing` (closed
    /// before its summary was saved: that job lived in memory) as `unfinished`; returns them.
    pub fn mark_unfinished(&self) -> anyhow::Result<Vec<i64>> {
        let conn = self.conn();
        let ids: Vec<i64> = conn
            .prepare(
                "SELECT id FROM meetings WHERE status IN ('recording', 'processing') \
                 AND id NOT IN (SELECT meeting_id FROM meeting_queue) ORDER BY id",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        conn.execute(
            "UPDATE meetings SET status = 'unfinished' WHERE status IN ('recording', 'processing') \
             AND id NOT IN (SELECT meeting_id FROM meeting_queue)",
            [],
        )?;
        Ok(ids)
    }

    /// A retry by hand starts the once-per-meeting crash rule (`queue_crashed`) again (vc-hunt-L17).
    pub fn reset_crash_queued(&self, id: i64) -> anyhow::Result<()> {
        self.conn()
            .execute("UPDATE meetings SET crash_queued = 0 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Meetings still `recording` and not queued, with their folders: at open, each is one a crash
    /// cut off (vb-hunt-cr-L3).
    pub fn cut_off_recordings(&self) -> anyhow::Result<Vec<(i64, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, dir FROM meetings WHERE status = 'recording' \
             AND id NOT IN (SELECT meeting_id FROM meeting_queue) ORDER BY id",
        )?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Meetings with no end that aren't recording, with their starts: ones a crash cut off
    /// (vb-hunt-cr-M1).
    pub fn unended(&self) -> anyhow::Result<Vec<(i64, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, started_at FROM meetings WHERE ended_at IS NULL \
             AND status <> 'recording' ORDER BY id",
        )?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Sets a meeting's end if it has none; its status is left alone (vb-hunt-cr-M1).
    pub fn set_ended_if_unset(&self, id: i64, ended_at: DateTime<Utc>) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL",
            params![id, ended_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn rename(&self, id: i64, title: &str) -> anyhow::Result<()> {
        let n = self.conn().execute(
            "UPDATE meetings SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        anyhow::ensure!(n == 1, "There's no meeting {id}.");
        Ok(())
    }

    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Meeting> {
        let status = status_from(&r.get::<_, String>(5)?);
        // vc-hunt-L1: why it failed or was cut off, as stored; none for any other status (a retry
        // queued for work mode reads as waiting).
        let failed = matches!(status, MeetingStatus::Failed | MeetingStatus::Unfinished);
        let error: Option<String> = r.get(7)?;
        Ok(Meeting {
            row: MeetingRow {
                id: r.get(0)?,
                started_at: r.get(1)?,
                ended_at: r.get(2)?,
                platform: platform_from(r.get(3)?),
                title: r.get(4)?,
                status,
                failure: error.filter(|_| failed),
                people: Vec::new(),
            },
            dir: r.get(6)?,
        })
    }

    // A queued meeting reads as `waiting`; the table keeps `processing` (its CHECK predates the queue).
    const COLUMNS: &'static str = "id, started_at, ended_at, platform, title, \
        CASE WHEN id IN (SELECT meeting_id FROM meeting_queue) THEN 'waiting' ELSE status END, \
        dir, error";

    /// The newest `limit` meetings whose transcript holds `text` (ASCII letters in any case), each
    /// with the first line that does.
    pub fn transcript_matches(
        &self,
        text: &str,
        limit: usize,
    ) -> anyhow::Result<HashMap<i64, String>> {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT s.meeting_id, s.text FROM segments s JOIN meetings m ON m.id = s.meeting_id \
             WHERE s.text LIKE ?1 ESCAPE '\\' \
             ORDER BY m.started_at DESC, m.id DESC, s.start_ms, s.rowid",
        )?;
        let mut rows = stmt.query([format!("%{escaped}%")])?;
        let mut found = HashMap::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            if found.len() == limit && !found.contains_key(&id) {
                break;
            }
            if let Entry::Vacant(first) = found.entry(id) {
                first.insert(r.get(1)?);
            }
        }
        Ok(found)
    }

    /// Every meeting, newest first.
    pub fn list(&self) -> anyhow::Result<Vec<Meeting>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM meetings ORDER BY started_at DESC, id DESC",
            Self::COLUMNS
        ))?;
        let rows = stmt.query_map([], Self::row)?.collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn get(&self, id: i64) -> anyhow::Result<Meeting> {
        self.reader()
            .query_row(
                &format!("SELECT {} FROM meetings WHERE id = ?1", Self::COLUMNS),
                [id],
                Self::row,
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("There's no meeting {id}."))
    }

    pub fn add_flag(&self, id: i64, at_ms: u64) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO flags (meeting_id, at_ms) VALUES (?1, ?2)",
            params![id, at_ms as i64],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_capture(
        &self,
        id: i64,
        source: CaptureSource,
        app: Option<&str>,
        echo_cancelled: bool,
        mic_recorded: bool,
        mic_name: Option<&str>,
        mic_fallback: bool,
        mic_blocked: bool,
    ) -> anyhow::Result<()> {
        let source = match source {
            CaptureSource::Browser => "browser",
            CaptureSource::AllButWhisper => "all_but_whisper",
            // The column's CHECK takes it only after migration meeting #10 (d264, zoom-4); nothing
            // records an app before then.
            CaptureSource::App => "app",
            CaptureSource::None => "none",
        };
        self.conn().execute(
            "UPDATE meetings SET capture_source = ?2, capture_app = ?3, echo_cancelled = ?4,
             mic_recorded = ?5, mic_name = ?6, mic_fallback = ?7, mic_blocked = ?8 WHERE id = ?1",
            params![
                id,
                source,
                app,
                echo_cancelled,
                mic_recorded,
                mic_name,
                mic_fallback,
                mic_blocked
            ],
        )?;
        Ok(())
    }

    pub fn capture(&self, id: i64) -> anyhow::Result<CaptureRow> {
        let row = self.reader().query_row(
            "SELECT capture_source, capture_app, echo_cancelled, mic_recorded, call_silent,
                    mic_name, mic_fallback, mic_blocked, mic_silent
             FROM meetings WHERE id = ?1",
            [id],
            |r| {
                let source = match r.get::<_, String>(0)?.as_str() {
                    "browser" => CaptureSource::Browser,
                    "all_but_whisper" => CaptureSource::AllButWhisper,
                    "app" => CaptureSource::App,
                    _ => CaptureSource::None,
                };
                Ok(CaptureRow {
                    source,
                    app: r.get(1)?,
                    echo_cancelled: r.get(2)?,
                    mic_recorded: r.get(3)?,
                    call_silent: r.get(4)?,
                    mic_name: r.get(5)?,
                    mic_fallback: r.get(6)?,
                    mic_blocked: r.get(7)?,
                    mic_silent: r.get(8)?,
                })
            },
        )?;
        Ok(row)
    }

    /// The call went silent while the mic heard speech (VB M-2).
    pub fn set_call_silent(&self, id: i64) -> anyhow::Result<()> {
        self.conn()
            .execute("UPDATE meetings SET call_silent = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The mic sent only exact zeros (vc-hunt-M8).
    pub fn set_mic_silent(&self, id: i64, silent: bool) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET mic_silent = ?2 WHERE id = ?1",
            params![id, silent],
        )?;
        Ok(())
    }

    /// The mic was lost at `lost_ms` (vc-hunt-H1): a gap opens, until `mic_back` closes it.
    pub fn add_mic_gap(&self, id: i64, lost_ms: u64) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO mic_gaps (meeting_id, lost_ms) VALUES (?1, ?2)",
            params![id, i64::try_from(lost_ms).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// The mic came back at `back_ms`: the open gap closes.
    pub fn mic_back(&self, id: i64, back_ms: u64) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE mic_gaps SET back_ms = ?2 WHERE meeting_id = ?1 AND back_ms IS NULL",
            params![id, i64::try_from(back_ms).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// vc-mrec-M2: the mic now recorded, after one was reopened: its name and echo state. It is no
    /// longer the start's stand-in (PR-1).
    pub fn set_mic_device(
        &self,
        id: i64,
        name: Option<&str>,
        echo_cancelled: bool,
    ) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET mic_name = ?2, echo_cancelled = ?3, mic_fallback = 0 WHERE id = ?1",
            params![id, name, echo_cancelled],
        )?;
        Ok(())
    }

    /// When the meeting's mic wasn't recorded, oldest first.
    pub fn mic_gaps(&self, id: i64) -> anyhow::Result<Vec<MicGap>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT lost_ms, back_ms FROM mic_gaps WHERE meeting_id = ?1 ORDER BY lost_ms, rowid",
        )?;
        let gaps = stmt
            .query_map([id], |r| {
                Ok(MicGap {
                    lost_ms: r.get::<_, i64>(0)?.max(0) as u64,
                    back_ms: r.get::<_, Option<i64>>(1)?.map(|v| v.max(0) as u64),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(gaps)
    }

    /// Runs raw SQL on the test database (to make a write fail on purpose).
    #[cfg(test)]
    pub(crate) fn exec_for_test(&self, sql: &str) {
        self.conn().execute_batch(sql).unwrap();
    }

    pub fn set_dropped_frames(&self, id: i64, frames: u64) -> anyhow::Result<()> {
        let frames = i64::try_from(frames).unwrap_or(i64::MAX);
        self.conn().execute(
            "UPDATE meetings SET dropped_frames = ?2 WHERE id = ?1",
            params![id, frames],
        )?;
        Ok(())
    }

    pub fn dropped_frames(&self, id: i64) -> anyhow::Result<u64> {
        let frames: i64 = self.reader().query_row(
            "SELECT dropped_frames FROM meetings WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(frames.max(0) as u64)
    }

    pub fn flags(&self, id: i64) -> anyhow::Result<Vec<u64>> {
        let conn = self.reader();
        let mut stmt =
            conn.prepare("SELECT at_ms FROM flags WHERE meeting_id = ?1 ORDER BY at_ms")?;
        let flags = stmt
            .query_map([id], |r| r.get::<_, i64>(0))?
            .map(|r| r.map(|v| v.max(0) as u64))
            .collect::<Result<_, _>>()?;
        Ok(flags)
    }

    /// Adds or replaces one speaker. `emb` is kept so a later rename can be remembered.
    pub fn set_speaker(
        &self,
        id: i64,
        label: &str,
        name: &str,
        source: NameSource,
        emb: Option<&[f32]>,
    ) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO speakers (meeting_id, label, name, source, embedding) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (meeting_id, label) DO UPDATE SET name = excluded.name, source = excluded.source,
                 embedding = COALESCE(excluded.embedding, speakers.embedding)",
            params![id, label, name, source.as_str(), emb.map(emb_to_blob)],
        )?;
        Ok(())
    }

    pub fn speakers(&self, id: i64) -> anyhow::Result<Vec<SpeakerRow>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT label, name, source FROM speakers WHERE meeting_id = ?1 ORDER BY rowid",
        )?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(SpeakerRow {
                    label: r.get(0)?,
                    name: r.get(1)?,
                    source: r.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Renames one speaker (source `rename`); returns their saved embedding, if any.
    pub fn rename_speaker(
        &self,
        id: i64,
        label: &str,
        name: &str,
    ) -> anyhow::Result<Option<Vec<f32>>> {
        let conn = self.conn();
        let emb: Option<Option<Vec<u8>>> = conn
            .query_row(
                "SELECT embedding FROM speakers WHERE meeting_id = ?1 AND label = ?2",
                params![id, label],
                |r| r.get(0),
            )
            .optional()?;
        let Some(emb) = emb else {
            anyhow::bail!("Meeting {id} has no speaker {label}.");
        };
        conn.execute(
            "UPDATE speakers SET name = ?3, source = 'rename' WHERE meeting_id = ?1 AND label = ?2",
            params![id, label, name],
        )?;
        Ok(emb.map(|b| blob_to_emb(&b)))
    }

    /// Every meeting's named speakers other than the user, each name once, in the order they were
    /// first stored.
    pub fn named_speakers(&self) -> anyhow::Result<HashMap<i64, Vec<String>>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT meeting_id, name FROM speakers \
             WHERE source IN ('page', 'voice', 'rename') ORDER BY rowid",
        )?;
        let mut rows = stmt.query([])?;
        let mut people: HashMap<i64, Vec<String>> = HashMap::new();
        while let Some(r) = rows.next()? {
            let names = people.entry(r.get(0)?).or_default();
            let name: String = r.get(1)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        Ok(people)
    }

    /// Where the transcript and the summary were made: a provider's name, or `None` for this PC.
    pub fn ran_on(&self, id: i64) -> anyhow::Result<(Option<String>, Option<String>)> {
        Ok(self.reader().query_row(
            "SELECT transcript_ran_on, summary_ran_on FROM meetings WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    pub fn set_transcript_ran_on(&self, id: i64, on: Option<&str>) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET transcript_ran_on = ?2 WHERE id = ?1",
            params![id, on],
        )?;
        Ok(())
    }

    pub fn set_summary_ran_on(&self, id: i64, on: Option<&str>) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE meetings SET summary_ran_on = ?2 WHERE id = ?1",
            params![id, on],
        )?;
        Ok(())
    }

    /// Replaces the meeting's named transcript segments.
    pub fn set_segments(&self, id: i64, segments: &[Segment]) -> anyhow::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM segments WHERE meeting_id = ?1", [id])?;
        for s in segments {
            tx.execute(
                "INSERT INTO segments (meeting_id, label, start_ms, end_ms, text) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, s.label, s.start_ms as i64, s.end_ms as i64, s.text],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn segments(&self, id: i64) -> anyhow::Result<Vec<Segment>> {
        let conn = self.reader();
        let mut stmt =
            conn.prepare("SELECT label, start_ms, end_ms, text FROM segments WHERE meeting_id = ?1 ORDER BY start_ms, rowid")?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(Segment {
                    label: r.get(0)?,
                    start_ms: r.get::<_, i64>(1)?.max(0) as u64,
                    end_ms: r.get::<_, i64>(2)?.max(0) as u64,
                    text: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn pref(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .reader()
            .query_row(
                "SELECT value FROM meeting_prefs WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Sets `key` only if it has no value yet; returns the value that is stored either way.
    pub fn pref_or_insert(&self, key: &str, value: &str) -> anyhow::Result<String> {
        let conn = self.conn();
        conn.execute(
            "INSERT OR IGNORE INTO meeting_prefs (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(conn.query_row(
            "SELECT value FROM meeting_prefs WHERE key = ?1",
            [key],
            |r| r.get(0),
        )?)
    }

    /// Queues a stopped meeting's summary until work mode is on.
    pub fn queue(&self, id: i64) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO meeting_queue (meeting_id) VALUES (?1)",
            [id],
        )?;
        Ok(())
    }

    /// Takes a meeting off the queue; true if it was on it.
    pub fn unqueue(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self
            .conn()
            .execute("DELETE FROM meeting_queue WHERE meeting_id = ?1", [id])?
            == 1)
    }

    pub fn queued(&self) -> anyhow::Result<Vec<i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT meeting_id FROM meeting_queue ORDER BY meeting_id")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// Forgets a meeting that never recorded (its start failed).
    pub fn delete(&self, id: i64) -> anyhow::Result<()> {
        self.conn()
            .execute("DELETE FROM meetings WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Deletes meeting `id`'s rows, in one transaction (vc-hunt-H5, ruling d171): the meeting, its
    /// speakers, transcript segments, flags and queue entry, and the voice data it alone taught. A
    /// remembered voice holding one of this meeting's samples, and no other meeting's, falls back
    /// to the newest other meeting's sample under its name, or is forgotten when there is none. A
    /// voice holding another meeting's sample is kept as it is. The notes search index's copies of
    /// the files that went go too (vc-t17-del-M1): every entry whose path, with forward slashes,
    /// ends with one of `unindex` (`/meetings/<folder>/<file>`), letter case aside.
    ///
    /// What it removes is overwritten, not left in the database's free space (d189 L1: every
    /// connection's secure_delete and the notes index's own secure-delete, `apply_all`), and then
    /// the log is emptied, after a one-time clean-up of an older version's copies the first time
    /// (`scrub_or_owe`), so no copy of the meeting's text is left in whisper.db or its -wal and
    /// -shm files. d197: that clean-up runs before this returns, but after the meetings'
    /// connection is let go, on its own (`open_apart`), so the meetings' other calls don't wait
    /// for its seconds. One that couldn't finish is owed (`note_owed`), tried again by the service
    /// tick 10 s from `now` (`retry_scrub`, d199), and returned with why, for the user to be told.
    /// d279: removes the copy of whisper.db made before an update, before the user's delete.
    pub fn drop_backup(&self) -> anyhow::Result<()> {
        crate::store::migrations::drop_backup(&self.path)
    }

    pub fn delete_meeting(
        &self,
        id: i64,
        now: DateTime<Utc>,
        unindex: &[String],
    ) -> anyhow::Result<CleanUp> {
        {
            let mut conn = self.conn();
            Self::delete_meeting_rows(&mut conn, id, now, unindex)?;
        }
        #[cfg(test)]
        if self
            .quits_before_clean_up
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            anyhow::bail!("quit before the clean-up (a test's)");
        }
        let mut retries = self.retries();
        let owed = match self.open_apart() {
            Ok(conn) => {
                let owed = scrub_or_owe(&conn, &self.path);
                if owed.is_some() {
                    self.note_owed(&conn, &mut retries);
                }
                owed
            }
            Err(e) => {
                let why = format!("{e:#}");
                log::warn!("meeting delete: clean-up not started ({why}); tried again later");
                self.note_owed(&self.conn(), &mut retries);
                Some(why)
            }
        };
        Ok(match owed {
            None => {
                *retries = Retries::default();
                CleanUp::Done
            }
            Some(why) => {
                retries.next = Some(now + FIRST_WAIT);
                retries.wait = FIRST_WAIT;
                CleanUp::Owed(why)
            }
        })
    }

    fn delete_meeting_rows(
        conn: &mut Connection,
        id: i64,
        now: DateTime<Utc>,
        unindex: &[String],
    ) -> anyhow::Result<()> {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let taught: Vec<(i64, String)> = tx
            .prepare(
                "SELECT v.id, v.name FROM voices v \
                 WHERE EXISTS (SELECT 1 FROM speakers s \
                     WHERE s.meeting_id = ?1 AND s.embedding = v.embedding) \
                 AND NOT EXISTS (SELECT 1 FROM speakers s \
                     WHERE s.meeting_id <> ?1 AND s.embedding = v.embedding) \
                 ORDER BY v.id",
            )?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (voice, name) in taught {
            let other: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT s.embedding FROM speakers s JOIN meetings m ON m.id = s.meeting_id \
                     WHERE s.meeting_id <> ?1 AND s.name = ?2 AND length(s.embedding) > 0 \
                     ORDER BY m.started_at DESC, m.id DESC LIMIT 1",
                    params![id, name],
                    |r| r.get(0),
                )
                .optional()?;
            match other {
                Some(emb) => tx.execute(
                    "UPDATE voices SET embedding = ?2, updated_at = ?3 WHERE id = ?1",
                    params![voice, emb, now.to_rfc3339()],
                )?,
                None => tx.execute("DELETE FROM voices WHERE id = ?1", [voice])?,
            };
        }
        for table in ["speakers", "segments", "flags", "meeting_queue"] {
            tx.execute(&format!("DELETE FROM {table} WHERE meeting_id = ?1"), [id])?;
        }
        for end in unindex {
            tx.execute(
                "DELETE FROM notes_fts \
                 WHERE substr(lower(replace(path, char(92), '/')), -length(?1)) = lower(?1)",
                [end],
            )?;
        }
        // vc-b8-reindex-L1: an old index the reindex set aside (a running one, or one a crash
        // left) holds the meeting's text too until the reindex has cleared it. FTS5 can read it
        // only until a clear chunk has touched it (vc-b8-delete-M1: "database disk image is
        // malformed" after), so it is dropped whole: dead data the reindex is clearing anyway,
        // with secure_delete (`apply_all`) zeroing the pages it frees. The reindex's next chunk
        // finds it gone (`clear_chunk` checks inside the write lock).
        let set_aside: bool = tx.query_row(
            "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [crate::store::markdown::SET_ASIDE],
            |r| r.get(0),
        )?;
        if set_aside {
            tx.execute_batch(&format!("DROP TABLE {}", crate::store::markdown::SET_ASIDE))?;
        }
        let n = tx.execute("DELETE FROM meetings WHERE id = ?1", [id])?;
        anyhow::ensure!(n == 1, "There's no meeting {id}.");
        // vb-d199-M1 (d199): the clean-up is owed from the moment the rows go, in the same
        // commit, so a quit or a crash before it has run leaves it owed; `scrub` lets it go once
        // it is done.
        owe_scrub(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_pref(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn().execute(
            "INSERT INTO meeting_prefs (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Remembers `name`'s voice, replacing an older embedding under the same name.
    pub fn remember_voice(&self, name: &str, emb: &[f32], at: DateTime<Utc>) -> anyhow::Result<()> {
        anyhow::ensure!(
            !emb.is_empty(),
            "an empty voice embedding can't be remembered"
        );
        self.conn().execute(
            "INSERT INTO voices (name, embedding, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET embedding = excluded.embedding, updated_at = excluded.updated_at",
            params![name, emb_to_blob(emb), at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn voices(&self) -> anyhow::Result<Vec<(String, Vec<f32>)>> {
        let conn = self.reader();
        let mut stmt = conn.prepare("SELECT name, embedding FROM voices ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    blob_to_emb(&r.get::<_, Vec<u8>>(1)?),
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

/// Remembered voices for speaker naming (t7 Task 5 part 2). Here rather than in `store/` so the
/// shared store module stays D1-RUNTIME's.
impl whisper_ai::meeting::VoiceStore for MeetingDb {
    fn voices(&self) -> anyhow::Result<Vec<(String, Vec<f32>)>> {
        MeetingDb::voices(self)
    }

    fn remember(&self, name: &str, emb: &[f32]) -> anyhow::Result<()> {
        self.remember_voice(name, emb, Utc::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implements_the_ai_crates_voice_store() {
        let (_d, db) = db();
        let store: &dyn whisper_ai::meeting::VoiceStore = &db;
        store.remember("Ada", &[0.25, 0.75]).unwrap();
        assert_eq!(
            store.voices().unwrap(),
            vec![("Ada".to_string(), vec![0.25, 0.75])]
        );
    }

    /// vc-t17-del-L4: when there's no disk space for the rewrite (VACUUM), the free pages, where an
    /// older version's index rebuilds left copies of deleted text, are overwritten in place: none
    /// of the text is left in the file, which grows by a page or so at most, and the rows in use
    /// stay.
    #[test]
    fn free_pages_are_overwritten_without_room_for_a_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE keep (x TEXT); INSERT INTO keep VALUES ('kept row');")
            .unwrap();
        conn.execute_batch("CREATE TABLE old (x TEXT)").unwrap();
        let text = "Zanzibarmarker ".repeat(60);
        for _ in 0..300 {
            conn.execute("INSERT INTO old VALUES (?1)", [&text])
                .unwrap();
        }
        // As an older version left it: freed without being overwritten.
        conn.pragma_update(None, "secure_delete", 0).unwrap();
        conn.execute_batch("DROP TABLE old").unwrap();
        let hits = || {
            let bytes = std::fs::read(&path).unwrap();
            bytes
                .windows(14)
                .filter(|w| *w == b"Zanzibarmarker")
                .count()
        };
        assert!(hits() > 0, "the dropped rows are still in the file");
        let before = std::fs::metadata(&path).unwrap().len();
        conn.pragma_update(None, "secure_delete", 1).unwrap();
        wipe_free_pages(&conn).unwrap();
        assert_eq!(hits(), 0);
        let grew = std::fs::metadata(&path)
            .unwrap()
            .len()
            .saturating_sub(before);
        assert!(grew <= 4 * 4096, "the file grew {grew} bytes");
        let kept: String = conn
            .query_row("SELECT x FROM keep", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "kept row");
        let scratch: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'scrub_scratch'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(scratch, 0, "the scratch table is gone");
    }

    /// d199 (in place of d197's minute doubling up to an hour): a clean-up that keeps failing is
    /// tried again after 10 s, then 20, 40 ... and at most 5 minutes apart.
    #[test]
    fn the_wait_between_clean_up_tries_doubles_up_to_5_minutes() {
        let s = chrono::TimeDelta::seconds;
        assert_eq!(FIRST_WAIT, s(10));
        assert_eq!(longer(s(10)), s(20));
        assert_eq!(longer(s(20)), s(40));
        assert_eq!(longer(s(160)), s(300));
        assert_eq!(longer(s(300)), s(300));
    }

    fn db() -> (tempfile::TempDir, MeetingDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = MeetingDb::open(&dir.path().join("whisper.db")).unwrap();
        (dir, db)
    }

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    /// d213 (vc-1a2-deferred-tx-H1): another connection holds whisper.db's write lock from before
    /// `write` starts, for a second. `write` must wait for it (busy_timeout) and then succeed. A
    /// deferred transaction that reads first gets no wait when it turns into a write: SQLite
    /// returns "database is locked" at once.
    fn waits_for_a_held_write_lock<T>(path: &Path, write: impl FnOnce() -> anyhow::Result<T>) -> T {
        let path = path.to_path_buf();
        let (locked, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(1));
            c.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        let done = write();
        holder.join().unwrap();
        done.unwrap_or_else(|e| panic!("the write didn't wait for the held lock: {e:#}"))
    }

    /// d213: queue_crashed reads the meetings a crash cut off, then marks and queues them. It
    /// waits for another connection's write instead of failing at start.
    #[test]
    fn d213_queue_crashed_waits_for_a_held_write_lock() {
        let (d, db) = db();
        let id = db.create(t("2026-12-05T08:00:00Z"), "m1").unwrap();
        let queued =
            waits_for_a_held_write_lock(&d.path().join("whisper.db"), || db.queue_crashed());
        assert_eq!(queued, vec![id]);
        assert_eq!(db.queued().unwrap(), vec![id]);
    }

    /// d213: a meeting's delete reads the voices it alone taught, then deletes. It waits for
    /// another connection's write instead of failing with the meeting still there.
    #[test]
    fn d213_a_meeting_delete_waits_for_a_held_write_lock() {
        let (d, db) = db();
        let id = db.create(t("2026-12-05T08:00:00Z"), "m1").unwrap();
        waits_for_a_held_write_lock(&d.path().join("whisper.db"), || {
            db.delete_meeting(id, t("2026-12-05T09:00:00Z"), &[])
        });
        assert!(db.list().unwrap().is_empty(), "the meeting is gone");
    }

    #[test]
    fn meetings_list_newest_first_with_status() {
        let (_d, db) = db();
        let a = db.create(t("2026-11-27T09:00:00Z"), "a").unwrap();
        let b = db.create(t("2026-11-29T09:00:00Z"), "b").unwrap();
        db.end(a, t("2026-11-27T09:30:00Z")).unwrap();
        db.set_status(a, MeetingStatus::Ready, None).unwrap();
        let rows = db.list().unwrap();
        assert_eq!(
            rows.iter().map(|m| m.row.id).collect::<Vec<_>>(),
            vec![b, a]
        );
        assert_eq!(rows[0].row.status, MeetingStatus::Recording);
        assert_eq!(rows[1].row.status, MeetingStatus::Ready);
        assert_eq!(
            rows[1].row.ended_at.as_deref(),
            Some("2026-11-27T09:30:00+00:00")
        );
    }

    #[test]
    fn unfinished_meetings_are_marked_once() {
        let (_d, db) = db();
        let live = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        let stopped = db.create(t("2026-11-29T10:00:00Z"), "b").unwrap();
        db.end(stopped, t("2026-11-29T10:30:00Z")).unwrap();
        let done = db.create(t("2026-11-29T11:00:00Z"), "c").unwrap();
        db.end(done, t("2026-11-29T11:30:00Z")).unwrap();
        db.set_status(done, MeetingStatus::Ready, None).unwrap();
        assert_eq!(db.mark_unfinished().unwrap(), vec![live, stopped]);
        assert_eq!(db.get(live).unwrap().row.status, MeetingStatus::Unfinished);
        assert_eq!(
            db.get(stopped).unwrap().row.status,
            MeetingStatus::Unfinished
        );
        assert_eq!(db.get(done).unwrap().row.status, MeetingStatus::Ready);
        assert!(db.mark_unfinished().unwrap().is_empty());
    }

    /// t7 Task 8: a meeting a crash cut off is queued to finish, once; a second crash leaves it to
    /// `mark_unfinished`, for a retry by hand.
    #[test]
    fn crashed_meetings_are_queued_to_finish_once() {
        let (_d, db) = db();
        let live = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        let stopped = db.create(t("2026-11-29T10:00:00Z"), "b").unwrap();
        db.end(stopped, t("2026-11-29T10:30:00Z")).unwrap();
        let done = db.create(t("2026-11-29T11:00:00Z"), "c").unwrap();
        db.end(done, t("2026-11-29T11:30:00Z")).unwrap();
        db.set_status(done, MeetingStatus::Ready, None).unwrap();
        assert_eq!(db.queue_crashed().unwrap(), vec![live, stopped]);
        assert_eq!(db.queued().unwrap(), vec![live, stopped]);
        assert_eq!(db.get(live).unwrap().row.status, MeetingStatus::Waiting);
        assert!(
            db.mark_unfinished().unwrap().is_empty(),
            "queued, not unfinished"
        );
        assert!(db.queue_crashed().unwrap().is_empty(), "already queued");

        // Its finishing starts, and Whisper dies again.
        assert!(db.unqueue(live).unwrap());
        db.set_status(live, MeetingStatus::Processing, None)
            .unwrap();
        assert!(db.queue_crashed().unwrap().is_empty(), "once");
        assert_eq!(db.mark_unfinished().unwrap(), vec![live]);
        assert_eq!(db.get(live).unwrap().row.status, MeetingStatus::Unfinished);
        assert_eq!(db.get(done).unwrap().row.status, MeetingStatus::Ready);
    }

    #[test]
    fn speaker_rename_returns_the_kept_embedding() {
        let (_d, db) = db();
        let id = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        db.set_speaker(
            id,
            "S1",
            "Speaker 1",
            NameSource::Unknown,
            Some(&[0.5, -1.25]),
        )
        .unwrap();
        assert_eq!(
            db.rename_speaker(id, "S1", "Priya").unwrap(),
            Some(vec![0.5, -1.25])
        );
        let s = &db.speakers(id).unwrap()[0];
        assert_eq!((s.name.as_str(), s.source.as_str()), ("Priya", "rename"));
        assert!(db.rename_speaker(id, "S9", "Nobody").is_err());
    }

    #[test]
    fn voices_upsert_by_name() {
        let (_d, db) = db();
        db.remember_voice("Priya", &[1.0], t("2026-11-29T09:00:00Z"))
            .unwrap();
        db.remember_voice("Priya", &[2.0, 3.0], t("2026-11-29T10:00:00Z"))
            .unwrap();
        assert_eq!(
            db.voices().unwrap(),
            vec![("Priya".to_string(), vec![2.0, 3.0])]
        );
    }

    #[test]
    fn segments_and_flags_round_trip_in_order() {
        let (_d, db) = db();
        let id = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        db.add_flag(id, 90_000).unwrap();
        db.add_flag(id, 30_000).unwrap();
        assert_eq!(db.flags(id).unwrap(), vec![30_000, 90_000]);
        let segs = vec![
            Segment {
                label: "S2".into(),
                start_ms: 5_000,
                end_ms: 6_000,
                text: "Two".into(),
            },
            Segment {
                label: "S1".into(),
                start_ms: 1_000,
                end_ms: 2_000,
                text: "One".into(),
            },
        ];
        db.set_segments(id, &segs).unwrap();
        assert_eq!(
            db.segments(id)
                .unwrap()
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>(),
            vec!["One", "Two"]
        );
    }

    /// vc-hunt-L1: a failed or unfinished meeting's row carries the reason stored with it, so the
    /// user can see why; any other meeting's carries none, a queued retry's included.
    #[test]
    fn ux_a_failed_meetings_row_carries_why() {
        let (_d, db) = db();
        let failed = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        db.end(failed, t("2026-11-29T09:30:00Z")).unwrap();
        let why = Some("The notes model didn't load");
        db.set_status(failed, MeetingStatus::Failed, why).unwrap();
        let cut = db.create(t("2026-11-29T10:00:00Z"), "b").unwrap();
        let never = Some("Recording never started");
        db.set_status(cut, MeetingStatus::Unfinished, never)
            .unwrap();
        let ready = db.create(t("2026-11-29T11:00:00Z"), "c").unwrap();
        db.end(ready, t("2026-11-29T11:30:00Z")).unwrap();
        db.set_status(ready, MeetingStatus::Ready, None).unwrap();
        let failure = |id: i64| db.get(id).unwrap().row.failure;
        assert_eq!(failure(failed).as_deref(), why);
        assert_eq!(failure(cut).as_deref(), never);
        assert_eq!(failure(ready), None);
        // The list carries it too, newest first.
        let listed = db.list().unwrap();
        let listed: Vec<Option<String>> = listed.into_iter().map(|m| m.row.failure).collect();
        assert_eq!(
            listed,
            [None, never.map(String::from), why.map(String::from)]
        );
        // A retry queued for work mode reads as waiting: no failure shown while it waits.
        db.queue(failed).unwrap();
        assert_eq!(db.get(failed).unwrap().row.status, MeetingStatus::Waiting);
        assert_eq!(failure(failed), None);
    }

    #[test]
    fn the_schema_rejects_a_bad_status_or_source() {
        let (_d, db) = db();
        let id = db.create(t("2026-11-29T09:00:00Z"), "a").unwrap();
        let conn = db.conn();
        assert!(conn
            .execute("UPDATE meetings SET status = 'bogus' WHERE id = ?1", [id])
            .is_err());
        assert!(conn
            .execute("INSERT INTO speakers (meeting_id, label, name, source) VALUES (?1, 'x', 'y', 'bogus')", [id])
            .is_err());
    }

    /// d264 (zoom-4): with migration meeting #10 the CHECK on `capture_source` takes `app`: the
    /// write succeeds, and the row reads back as `App` with the app's name.
    #[test]
    fn an_app_capture_source_is_stored_and_read_back() {
        let (_d, db) = db();
        let id = db.create(t("2026-12-10T08:00:00Z"), "m1").unwrap();
        db.set_capture(
            id,
            CaptureSource::App,
            Some("Zoom"),
            false,
            true,
            None,
            false,
            false,
        )
        .unwrap();
        let row = db.capture(id).unwrap();
        assert_eq!(row.source, CaptureSource::App);
        assert_eq!(row.app.as_deref(), Some("Zoom"));
    }
}
