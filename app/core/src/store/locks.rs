//! d197, VC's no-trace condition 3: the connections Whisper keeps open to a database file behind
//! a lock (store::Db's writer and reader, MeetingDb's writer and reader), so a meeting's delete can
//! run its checkpoint holding all of them. No read on those outlives its call (VB), so with their
//! locks held none has a read open. Not noted (vb-d197-L1): the agent's own connections to
//! whisper.db (`agent::open_db`, the agent host's), which it owns outright; a read open on one
//! of them, or another program's, can still keep the checkpoint busy, and then the clean-up is
//! owed and retried (d199).
//!
//! One fixed order everywhere: writers, then readers, each in the order they were opened. They are
//! taken all at once or none: one that is held lets go of those taken and tries again a moment
//! later, so the delete never holds some while it waits for the rest (no thread holding one and
//! waiting for another can deadlock with it), and gives up after its wait.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::time::{Duration, Instant};

/// Which a connection is: writers are taken before readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Writer,
    Reader,
}

/// A connection kept open, while it is.
struct Open {
    file: PathBuf,
    rank: Rank,
    conn: Weak<Mutex<Connection>>,
}

static OPEN: Mutex<Vec<Open>> = Mutex::new(Vec::new());

fn open() -> MutexGuard<'static, Vec<Open>> {
    OPEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// The file as one name, so two paths to it match.
fn file_of(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Notes `conn`, a connection to the database at `path` kept open, until it is dropped.
pub(crate) fn register(path: &Path, rank: Rank, conn: &Arc<Mutex<Connection>>) {
    let file = file_of(path);
    let mut open = open();
    open.retain(|o| o.conn.strong_count() > 0);
    open.push(Open {
        file,
        rank,
        conn: Arc::downgrade(conn),
    });
}

/// Runs `f` holding every connection noted for the database at `path`: writers, then readers,
/// each in the order they were noted. Taken all at once: if one is held, those taken are let go
/// and it tries again a moment later. `None`, with `f` not run, once `wait` is over. The caller
/// holds none of them (one it held would only make this wait out `wait`).
pub(crate) fn holding_all<T>(path: &Path, wait: Duration, f: impl FnOnce() -> T) -> Option<T> {
    let file = file_of(path);
    let mut conns: Vec<(Rank, Arc<Mutex<Connection>>)> = open()
        .iter()
        .filter(|o| o.file == file)
        .filter_map(|o| Some((o.rank, o.conn.upgrade()?)))
        .collect();
    // Stable: the order they were noted, within a rank.
    conns.sort_by_key(|(rank, _)| *rank);
    let until = Instant::now() + wait;
    loop {
        let mut held = Vec::with_capacity(conns.len());
        for (_, conn) in &conns {
            match conn.try_lock() {
                Ok(guard) => held.push(guard),
                // A panic while holding it leaves the connection usable (each call is one
                // statement or a transaction SQLite rolls back).
                Err(TryLockError::Poisoned(p)) => held.push(p.into_inner()),
                Err(TryLockError::WouldBlock) => break,
            }
        }
        if held.len() == conns.len() {
            return Some(f());
        }
        drop(held);
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(path: &Path, rank: Rank) -> Arc<Mutex<Connection>> {
        let conn = Arc::new(Mutex::new(Connection::open(path).unwrap()));
        register(path, rank, &conn);
        conn
    }

    /// Held by another thread for `secs`, from once this returns.
    fn held_for(conn: &Arc<Mutex<Connection>>, secs: f64) -> std::thread::JoinHandle<()> {
        let conn = conn.clone();
        let (locked, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let held = conn.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_secs_f64(secs));
            drop(held);
        });
        wait.recv().unwrap();
        holder
    }

    /// The work runs once every connection to the file is let go, and holds them all while it runs.
    #[test]
    fn the_work_waits_for_every_connection_to_the_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("whisper.db");
        let writer = opened(&path, Rank::Writer);
        let reader = opened(&path, Rank::Reader);
        let holder = held_for(&reader, 0.3);
        let began = Instant::now();
        let ran = holding_all(&path, Duration::from_secs(5), || {
            (
                began.elapsed(),
                writer.try_lock().is_err(),
                reader.try_lock().is_err(),
            )
        });
        let (waited, writer_held, reader_held) = ran.expect("it ran");
        assert!(
            waited >= Duration::from_millis(250),
            "it ran after {waited:?}"
        );
        assert!(writer_held && reader_held, "{writer_held} {reader_held}");
        holder.join().unwrap();
    }

    /// One held past the wait: the work doesn't run, and none of the others stays held.
    #[test]
    fn the_work_does_not_run_while_a_connection_stays_held() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("whisper.db");
        let writer = opened(&path, Rank::Writer);
        let reader = opened(&path, Rank::Reader);
        let holder = held_for(&reader, 1.5);
        let ran = holding_all(&path, Duration::from_millis(300), || ());
        assert_eq!(ran, None);
        assert!(writer.try_lock().is_ok(), "the writer was let go");
        holder.join().unwrap();
    }

    /// Another file's connections are neither waited for nor held.
    #[test]
    fn another_files_connections_are_not_held() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("whisper.db");
        let other = tmp.path().join("other.db");
        let _writer = opened(&path, Rank::Writer);
        let theirs = opened(&other, Rank::Writer);
        let _held = theirs.lock().unwrap();
        let ran = holding_all(&path, Duration::from_millis(300), || ());
        assert_eq!(ran, Some(()));
    }
}
