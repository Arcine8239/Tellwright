//! d200: a portable Whisper says, once, that this PC's own Whisper folder holds meetings.
//!
//! Before d200 a portable run kept its meetings (and the agent's data) in this PC's Whisper folder
//! (`store::data_dir()`, `%LOCALAPPDATA%\Whisper`), while its settings and dictations stayed in the
//! portable `Data` folder. Those meetings stay where they are: nothing is moved or copied on a
//! guess about whose they are (d200 Q1: A). The notice says the folder may hold meetings from
//! earlier portable runs, some perhaps an installed Whisper's, and names no meeting.
//!
//! The check only looks: a read-only, immutable open of that folder's whisper.db (no lock, no
//! journal, no -wal or -shm file made), which asks whether a meeting row exists and never what is
//! in one, and the names of the folders under `meetings`. It runs in portable mode only, off the
//! start-up thread, and once: the portable database keeps that it ran.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::store::db::Db;

/// Whether the folder's database has a meeting: a row exists, and nothing of it is read (no
/// title, no text, not even its id).
pub(crate) const HAS_MEETINGS_SQL: &str = "SELECT EXISTS (SELECT 1 FROM meetings)";

/// The portable database's setting that the check ran (d200: the notice shows once at most).
pub(crate) const CHECKED_KEY: &str = "portable_host_meetings_checked";

/// This PC's Whisper folder, the one an installed Whisper uses: the one deliberate use of
/// `store::data_dir()` outside the resolver (`store::user_data_dir()`), and only ever read here.
pub(crate) fn host_folder() -> PathBuf {
    crate::store::data_dir()
}

/// d202: this PC's notes folder, the default an installed Whisper (and earlier portable runs)
/// saved meeting notes to: named in the notice and opened by its button when it is there. Only
/// whether it is a folder is read.
pub(crate) fn host_notes_folder() -> Option<PathBuf> {
    let dir = crate::store::docs_dir();
    dir.is_dir().then_some(dir)
}

/// The notes folder the check found (`host_notes_folder`), for the notice's button.
pub(crate) static HOST_NOTES: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// d202: opens the notes folder the check found (`found`) with `open` (File Explorer); reads and
/// moves nothing.
pub(crate) fn open_host_notes(
    found: Option<&Path>,
    open: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let Some(dir) = found else {
        return Err("No notes folder was found on this PC.".to_string());
    };
    if !dir.is_dir() {
        return Err(format!("{} isn't there anymore.", dir.display()));
    }
    open(dir)
}

/// "Has meetings" (d200, defined here): the folder's whisper.db has at least one row in
/// `meetings`, whatever its state (a recording cut off, a failed summary and a finished meeting
/// all count), or `meetings` holds at least one meeting's audio folder (`files::audio_dir`, named
/// by the meeting's id). A database that won't open, or has no `meetings` table, counts as none.
pub(crate) fn host_has_meetings(host: &Path) -> bool {
    db_has_meetings(&host.join("whisper.db"))
        || has_audio_folders(&crate::meeting::files::audio_root(host))
}

/// The database's answer, from a read-only, immutable open: SQLite then takes no lock and makes no
/// journal, -wal or -shm file. A running Whisper's -wal is left as it is, so a meeting it holds
/// only there may be missed here; the meeting's audio folder still counts. Any error is no meeting.
fn db_has_meetings(db: &Path) -> bool {
    if !db.is_file() {
        return false;
    }
    let Some(uri) = immutable_uri(db) else {
        return false;
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(uri, flags)
        .and_then(|conn| conn.query_row(HAS_MEETINGS_SQL, [], |r| r.get::<_, bool>(0)))
        .unwrap_or(false)
}

/// The `file:` URI of a local file, opened immutable; `None` for a network path (the check then
/// goes by the audio folders alone).
fn immutable_uri(path: &Path) -> Option<String> {
    let text = path.to_str()?.replace('\\', "/");
    if text.starts_with("//") {
        return None;
    }
    let mut uri = String::from("file:///");
    for c in text.chars() {
        match c {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            c => uri.push(c),
        }
    }
    uri.push_str("?immutable=1");
    Some(uri)
}

/// Whether the database has a -wal with something in it.
fn has_wal(db: &Path) -> bool {
    std::fs::metadata(db.with_extension("db-wal")).is_ok_and(|m| m.len() > 0)
}

/// Whether `meetings` holds a meeting's audio folder. Only the folders' names are read.
fn has_audio_folders(meetings: &Path) -> bool {
    std::fs::read_dir(meetings).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.file_name()
                    .to_str()
                    .is_some_and(|n| n.parse::<u64>().is_ok())
        })
    })
}

/// The d200 check, in a portable copy only (`portable`: its own data folder), and once: its answer
/// is kept in the portable database (`CHECKED_KEY`), so the notice shows once at most, dismissed or
/// not, and meetings that turn up in this PC's Whisper folder after that (an installed Whisper's
/// own: this copy no longer writes there) bring none. Nothing is read when `host` is the portable
/// folder itself. Run it off the start-up thread. Returns whether `raise` ran.
pub(crate) fn check(db: &Db, portable: Option<&Path>, host: &Path, raise: impl FnOnce()) -> bool {
    let Some(here) = portable else {
        return false;
    };
    if same_folder(here, host) {
        return false;
    }
    match db.read_setting(CHECKED_KEY) {
        Ok(None) => {}
        Ok(Some(_)) => return false,
        Err(e) => {
            log::warn!("portable: unknown whether this PC's Whisper folder was checked: {e:#}");
            return false;
        }
    }
    let found = host_has_meetings(host);
    // vc-d200-L2: a running installed Whisper may hold its only meeting in a -wal the immutable
    // open doesn't read, so "none" isn't kept while one is there: the next start looks again.
    if !found && has_wal(&host.join("whisper.db")) {
        return false;
    }
    let kept = if found { "meetings" } else { "none" };
    if let Err(e) = db.set_setting(CHECKED_KEY, kept) {
        log::warn!("portable: the check of this PC's Whisper folder wasn't kept: {e:#}");
    }
    if found {
        log::info!("portable: this PC's Whisper folder has meetings; the notice is up");
        raise();
    }
    found
}

/// A portable copy's one look at this PC's own folders: the check above, and the notes folder the
/// notice can open. Never in a trial copy, which looks at nothing of the installed app's: neither
/// `host` nor `notes` is then asked for.
pub(crate) fn look(
    trial: bool,
    db: &Db,
    here: &Path,
    docs: &Path,
    host: impl FnOnce() -> PathBuf,
    notes: impl FnOnce() -> Option<PathBuf>,
    raise: impl FnOnce(&Path, Option<&Path>),
) -> bool {
    if trial {
        return false;
    }
    let host = host();
    let notes = notes().filter(|n| n != docs);
    check(db, Some(here), &host, || {
        if let Some(notes) = &notes {
            let _ = HOST_NOTES.set(notes.clone());
        }
        raise(&host, notes.as_deref());
    })
}

/// Whether two paths are the same folder (the same path when either isn't there).
fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::time::SystemTime;

    /// An installed Whisper's folder: its whisper.db made by the app's own migrations, holding one
    /// meeting whose title the check must never read, and that meeting's audio if `audio`.
    fn host_with_meeting(host: &Path, docs: &Path, audio: bool) {
        let db = Db::open(host, docs).unwrap();
        db.conn()
            .execute(
                "INSERT INTO meetings (started_at, title, dir) \
                 VALUES ('2026-12-01T10:00:00Z', 'Board pay review', 'meetings/1')",
                [],
            )
            .unwrap();
        drop(db);
        if audio {
            let dir = crate::meeting::files::audio_dir(host, 1);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("mic.wav"), b"RIFF....WAVE").unwrap();
        }
    }

    /// Every file under `dir`: its bytes and when it last changed.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
        let mut files = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for entry in std::fs::read_dir(&d).unwrap().flatten() {
                let path = entry.path();
                let meta = entry.metadata().unwrap();
                if meta.is_dir() {
                    todo.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    files.insert(path, (bytes, meta.modified().unwrap()));
                }
            }
        }
        files
    }

    fn portable_db(root: &Path) -> Db {
        Db::open(&root.join("Data"), &root.join("docs")).unwrap()
    }

    /// d200: the check writes nothing in this PC's Whisper folder, closed or in use by an installed
    /// Whisper (its -wal and -shm there): every file is byte for byte as it was, none is added.
    #[test]
    fn the_check_leaves_this_pcs_whisper_folder_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        host_with_meeting(&host, &root.path().join("host-docs"), true);
        let before = snapshot(&host);
        assert!(host_has_meetings(&host), "the folder has a meeting");
        assert_eq!(snapshot(&host), before, "the closed folder changed");

        // An installed Whisper running: its connection open, a second meeting still in its -wal.
        let running = rusqlite::Connection::open(host.join("whisper.db")).unwrap();
        running
            .execute(
                "INSERT INTO meetings (started_at, title, dir) \
                 VALUES ('2026-12-02T10:00:00Z', 'Second', 'meetings/2')",
                [],
            )
            .unwrap();
        let before = snapshot(&host);
        assert!(
            before.keys().any(|p| p.to_string_lossy().ends_with("-wal")),
            "the running Whisper's -wal is there"
        );
        assert!(host_has_meetings(&host));
        assert_eq!(snapshot(&host), before, "the folder in use changed");
        drop(running);
    }

    /// d200: a meeting in the database alone, or its audio alone, counts; the check asks whether a
    /// meeting row exists and reads nothing of it (no title, no text, not even its id).
    #[test]
    fn the_check_reads_no_title_or_text() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("db-only");
        host_with_meeting(&host, &root.path().join("docs"), false);
        assert!(host_has_meetings(&host), "a meeting in the database alone");
        let audio_only = root.path().join("audio-only");
        std::fs::create_dir_all(crate::meeting::files::audio_dir(&audio_only, 4)).unwrap();
        assert!(host_has_meetings(&audio_only), "a meeting's audio alone");

        let conn = rusqlite::Connection::open(host.join("whisper.db")).unwrap();
        let mut explain = conn
            .prepare(&format!("EXPLAIN {HAS_MEETINGS_SQL}"))
            .unwrap();
        let opcodes: Vec<String> = explain
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for read in ["Column", "RowData", "Rowid"] {
            assert!(
                !opcodes.iter().any(|op| op == read),
                "the check reads a meeting's {read}: {opcodes:?}"
            );
        }
    }

    /// Trial mode: a planted installed database holding a meeting raises nothing, keeps no "checked"
    /// and is not even located.
    #[test]
    fn a_trial_copy_never_looks_at_this_pcs_folders() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        host_with_meeting(&host, &root.path().join("host-docs"), true);
        let here = root.path().join("Data");
        let db = portable_db(root.path());
        assert!(!look(
            true,
            &db,
            &here,
            &here.join("docs"),
            || panic!("this PC's folder was asked for"),
            || panic!("this PC's notes folder was asked for"),
            |_, _| panic!("a notice was raised"),
        ));
        assert_eq!(db.read_setting(CHECKED_KEY).unwrap(), None);
        // The same database, out of a trial, is found: the planted meeting is one the check sees.
        let found = || host.clone();
        assert!(look(
            false,
            &db,
            &here,
            &here.join("docs"),
            found,
            || None,
            |_, _| {}
        ));
    }

    /// d200: the notice shows once: not again in the same run, nor after a restart, once raised
    /// (dismissed or not).
    #[test]
    fn the_notice_shows_once() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        host_with_meeting(&host, &root.path().join("host-docs"), true);
        let portable = root.path().join("Data");
        let raised = Cell::new(0);
        let db = portable_db(root.path());
        assert!(check(&db, Some(portable.as_path()), &host, || raised
            .set(raised.get() + 1)));
        assert!(!check(&db, Some(portable.as_path()), &host, || raised
            .set(raised.get() + 1)));
        drop(db);
        let restarted = portable_db(root.path());
        assert!(!check(&restarted, Some(portable.as_path()), &host, || {
            raised.set(raised.get() + 1)
        }));
        assert_eq!(raised.get(), 1);
    }

    /// d200: no notice when this PC's Whisper folder has no meeting: missing, empty, a database
    /// with no meeting, or a `meetings` folder with no meeting's audio in it. The check still ran:
    /// meetings that turn up there later are an installed Whisper's own, never this copy's, so
    /// they bring no notice either.
    #[test]
    fn no_notice_when_this_pcs_whisper_folder_has_no_meetings() {
        let root = tempfile::tempdir().unwrap();
        let empty_db = root.path().join("empty-db");
        drop(Db::open(&empty_db, &root.path().join("docs")).unwrap());
        let stray = root.path().join("stray");
        std::fs::create_dir_all(stray.join("meetings")).unwrap();
        std::fs::write(stray.join("meetings").join("notes.txt"), b"x").unwrap();
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        for host in [root.path().join("missing"), empty, empty_db, stray] {
            assert!(!host_has_meetings(&host), "{}", host.display());
            let at = root
                .path()
                .join(format!("p-{}", host.file_name().unwrap().to_string_lossy()));
            let portable = at.join("Data");
            let db = portable_db(&at);
            let raised = Cell::new(false);
            assert!(!check(&db, Some(portable.as_path()), &host, || raised.set(true)));
            assert!(!raised.get(), "{}", host.display());
            // Later, an installed Whisper records a meeting there: still no notice.
            host_with_meeting(&host, &root.path().join("later-docs"), true);
            assert!(!check(&db, Some(portable.as_path()), &host, || raised.set(true)));
            assert!(!raised.get(), "later: {}", host.display());
        }
    }

    /// d202: the notice's button opens the notes folder the check found, and only it; with none
    /// found, or gone since, it says so and opens nothing.
    #[test]
    fn the_button_opens_the_notes_folder_found_or_says_why_not() {
        let root = tempfile::tempdir().unwrap();
        let notes = root.path().join("Whisper");
        std::fs::create_dir_all(&notes).unwrap();
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |p: &Path| {
            opened.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        assert_eq!(open_host_notes(Some(notes.as_path()), open), Ok(()));
        assert_eq!(*opened.borrow(), vec![notes.clone()]);
        assert!(open_host_notes(None, |_| Ok(())).is_err(), "none found");
        std::fs::remove_dir(&notes).unwrap();
        let reopen = |p: &Path| {
            opened.borrow_mut().push(p.to_path_buf());
            Ok(())
        };
        assert!(
            open_host_notes(Some(notes.as_path()), reopen).is_err(),
            "gone since"
        );
        assert_eq!(opened.borrow().len(), 1, "nothing more opened");
    }

    /// d200: an installed Whisper never runs the check (this PC's folder is its own), and a
    /// portable copy whose folder is this PC's Whisper folder has nothing elsewhere to tell of.
    #[test]
    fn no_notice_in_installed_mode() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        host_with_meeting(&host, &root.path().join("host-docs"), true);
        let db = Db::open(&host, &root.path().join("docs")).unwrap();
        let raised = Cell::new(false);
        assert!(!check(&db, None, &host, || raised.set(true)));
        assert!(!check(&db, Some(host.as_path()), &host, || raised.set(true)));
        assert!(!raised.get());
        assert_eq!(
            db.read_setting(CHECKED_KEY).unwrap(),
            None,
            "installed: nothing kept"
        );
    }

    /// vc-d200-L2: an installed Whisper running with its only meeting still in the -wal, and no
    /// audio: the check can't see it, so it keeps no "none" and the next start finds it.
    #[test]
    fn a_meeting_only_in_a_running_whispers_wal_is_found_at_a_later_start() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        drop(Db::open(&host, &root.path().join("host-docs")).unwrap());
        let running = rusqlite::Connection::open(host.join("whisper.db")).unwrap();
        running
            .execute(
                "INSERT INTO meetings (started_at, title, dir) \
                 VALUES ('2026-12-02T10:00:00Z', 'Only', 'meetings/1')",
                [],
            )
            .unwrap();
        let portable = root.path().join("Data");
        let db = portable_db(root.path());
        let raised = Cell::new(0);
        let up = || raised.set(raised.get() + 1);
        assert!(
            !check(&db, Some(portable.as_path()), &host, up),
            "the immutable open misses it"
        );
        // The installed Whisper quits: its -wal goes into the database.
        drop(running);
        assert!(
            check(&db, Some(portable.as_path()), &host, up),
            "found at the next start"
        );
        assert_eq!(raised.get(), 1);
    }
}
