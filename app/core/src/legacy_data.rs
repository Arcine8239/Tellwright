//! What Handy's dictation history left in Whisper's data folder (VB R-M1, t6 legacy-audio).
//!
//! Handy kept every dictation's text in `history.db` and its audio in `recordings/*.wav`, in the app
//! data folder. Whisper keeps no dictation (D1-FLOW removed the history), but deleting the user's
//! own data is the user's call (CoS ruling on VB F1): each start only looks, and logs counts and
//! sizes once (no content); nothing is deleted. d173: Settings shows a "Delete old dictation
//! history" line while some is left, and only that click (after its confirm) deletes it, for good.
//! Only paths that resolve inside Whisper's own data folder are counted or removed.
//!
//! d191: Whisper's own early builds (c17931f2..68895fc6) kept the same history in their Tauri app
//! data folder, `%APPDATA%/local.whisper.app`. There only `history.db` (with its side files) and
//! `recordings/` are looked at and deleted, under the same rules; the folder is never listed, and a
//! portable copy skips it.

use serde::Serialize;
use specta::Type;
use std::path::{Path, PathBuf};

/// Handy's history database and SQLite's side files.
const HISTORY_FILES: [&str; 4] = [
    "history.db",
    "history.db-wal",
    "history.db-shm",
    "history.db-journal",
];
/// The earlier builds' folder under the roaming app data folder: Tauri's app_data_dir for the
/// identifier local.whisper.app (d191).
const EARLIER_DIR: &str = "local.whisper.app";
/// How a file in the earlier folder is named to the user.
const EARLIER_LABEL: &str = "%APPDATA%/local.whisper.app";
/// Handy's recordings folder; only its `.wav` files are removed.
const RECORDINGS_DIR: &str = "recordings";

/// The old dictation history left in Whisper's data folder (d173).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Type)]
pub struct OldHistory {
    // History database files: history.db and SQLite's side files.
    pub history_files: u32,
    pub history_bytes: u64,
    // Recordings: recordings/*.wav.
    pub recordings: u32,
    pub recording_bytes: u64,
}

impl OldHistory {
    /// Nothing left: Settings shows no line and no notice.
    pub fn is_empty(&self) -> bool {
        self.history_files == 0 && self.recordings == 0
    }
}

/// What a delete did in one folder: what is still there, and the files that couldn't be deleted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OldHistoryDeleted {
    // A fresh look after the delete: empty only when everything went.
    pub left: OldHistory,
    // Files that couldn't be deleted, relative to the data folder ("recordings/a.wav").
    pub failed: Vec<String>,
}

/// Whisper's data folder with links followed (d173): the survey counts, and the delete removes,
/// only what resolves inside it.
struct Root(PathBuf);

impl Root {
    /// `None` when the folder isn't there.
    fn of(data_dir: &Path) -> Option<Root> {
        std::fs::canonicalize(data_dir).ok().map(Root)
    }

    /// Whether `path` resolves inside the folder (not the folder itself). A path that doesn't
    /// resolve is refused.
    fn holds(&self, path: &Path) -> bool {
        std::fs::canonicalize(path).is_ok_and(|p| p != self.0 && p.starts_with(&self.0))
    }

    /// `holds`, and a path that is there but resolves outside is logged as left alone.
    fn allows(&self, path: &Path) -> bool {
        let held = self.holds(path);
        if !held && std::fs::symlink_metadata(path).is_ok() {
            log::warn!(
                "legacy data: left {}: it resolves outside the data folder",
                path.display()
            );
        }
        held
    }
}

/// Whether `path` resolves (links followed) to somewhere inside `root`.
#[cfg(test)]
fn inside(root: &Path, path: &Path) -> bool {
    Root::of(root).is_some_and(|r| r.holds(path))
}

fn is_wav(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

/// What's there, read only. Nothing there gives `OldHistory::default()`. Only files that resolve
/// inside `data_dir` count (d173).
pub fn survey_old_history(data_dir: &Path) -> OldHistory {
    let mut found = OldHistory::default();
    let Some(root) = Root::of(data_dir) else {
        return found;
    };
    for name in HISTORY_FILES {
        let path = data_dir.join(name);
        if !root.holds(&path) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.is_file() {
                found.history_files += 1;
                found.history_bytes += meta.len();
            }
        }
    }
    let recordings = data_dir.join(RECORDINGS_DIR);
    if !root.holds(&recordings) {
        return found;
    }
    if let Ok(entries) = std::fs::read_dir(&recordings) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_wav(&path) || !root.holds(&path) {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(&path) {
                if meta.is_file() {
                    found.recordings += 1;
                    found.recording_bytes += meta.len();
                }
            }
        }
    }
    found
}

/// At start: logs what's left of Handy's history (counts and sizes, never content), once per start,
/// and leaves it where it is.
pub fn report_old_history(data_dir: &Path) -> OldHistory {
    let found = survey_old_history(data_dir);
    if !found.is_empty() {
        log::info!(
            "legacy data: the old dictation history is still in {} ({} database file(s), {} bytes; \
             {} recording(s), {} bytes); left in place, the user decides",
            data_dir.display(),
            found.history_files,
            found.history_bytes,
            found.recordings,
            found.recording_bytes
        );
    }
    found
}

/// What a prune removed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    pub history_files: usize,
    pub recordings: usize,
    pub recordings_dir: bool,
    /// Files that couldn't be removed, relative to the data folder.
    pub failed: Vec<String>,
}

/// Removes Handy's history and recordings from `data_dir`: only on the user's request (nothing
/// calls it at start; CoS ruling on VB F1, d173). Nothing there is a no-op. Only what resolves
/// inside `data_dir` is removed. A file that can't be removed is logged, named in `failed` and left.
pub fn prune_old_history(data_dir: &Path) -> Pruned {
    let mut pruned = Pruned::default();
    let Some(root) = Root::of(data_dir) else {
        return pruned;
    };
    for name in HISTORY_FILES {
        let path = data_dir.join(name);
        if root.allows(&path) && path.is_file() {
            match std::fs::remove_file(&path) {
                Ok(()) => pruned.history_files += 1,
                Err(e) => {
                    log::warn!("legacy data: couldn't remove {name}: {e}");
                    pruned.failed.push(name.to_string());
                }
            }
        }
    }
    let recordings = data_dir.join(RECORDINGS_DIR);
    if root.allows(&recordings) {
        if let Ok(entries) = std::fs::read_dir(&recordings) {
            for entry in entries.flatten() {
                let path = entry.path();
                if is_wav(&path) && root.allows(&path) && path.is_file() {
                    let name = format!("{RECORDINGS_DIR}/{}", entry.file_name().to_string_lossy());
                    match std::fs::remove_file(&path) {
                        Ok(()) => pruned.recordings += 1,
                        Err(e) => {
                            log::warn!("legacy data: couldn't remove {name}: {e}");
                            pruned.failed.push(name);
                        }
                    }
                }
            }
            // Only an empty folder goes: anything else in it isn't Handy's to remove.
            pruned.recordings_dir = std::fs::remove_dir(&recordings).is_ok();
        }
    }
    if pruned != Pruned::default() {
        log::info!(
            "legacy data: removed the old dictation history ({} database file(s), {} recording(s)); \
             {} file(s) couldn't be removed",
            pruned.history_files,
            pruned.recordings,
            pruned.failed.len()
        );
    }
    pruned
}

/// Settings' "Delete old dictation history", after its confirm (d173): removes it for good, then
/// looks again, so the UI says done only when nothing is left.
pub fn delete_old_history(data_dir: &Path) -> OldHistoryDeleted {
    let pruned = prune_old_history(data_dir);
    OldHistoryDeleted {
        left: survey_old_history(data_dir),
        failed: pruned.failed,
    }
}

/// The old dictation history in both places (d191): Whisper's data folder, and the earlier builds'
/// Tauri app data folder.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Type)]
pub struct OldHistoryPlaces {
    // Whisper's data folder.
    pub current: OldHistory,
    // The earlier builds' folder, %APPDATA%/local.whisper.app.
    pub earlier: OldHistory,
}

/// What the Settings delete did in both places (d173, d191).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Type)]
pub struct OldHistoryPlacesDeleted {
    // A fresh look after the delete: empty only when everything went.
    pub left: OldHistoryPlaces,
    // Files that couldn't be deleted ("recordings/a.wav", "%APPDATA%/local.whisper.app/history.db").
    pub failed: Vec<String>,
}

/// The earlier builds' folder (d191): the roaming app data folder joined with local.whisper.app,
/// none in portable mode (a portable copy never touches the user profile).
pub fn earlier_dir_from(portable: bool, roaming: Option<PathBuf>) -> Option<PathBuf> {
    if portable {
        return None;
    }
    roaming.map(|r| r.join(EARLIER_DIR))
}

/// The earlier builds' folder for this app: `%APPDATA%/local.whisper.app`, unless portable.
pub fn earlier_dir() -> Option<PathBuf> {
    let roaming = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    earlier_dir_from(crate::portable::is_portable(), roaming)
}

/// Both places, read only. A missing earlier folder contributes nothing.
pub fn survey_places(current: &Path, earlier: Option<&Path>) -> OldHistoryPlaces {
    OldHistoryPlaces {
        current: survey_old_history(current),
        earlier: earlier.map(survey_old_history).unwrap_or_default(),
    }
}

/// Settings' delete in both places (d173, d191), then a fresh look at both. A file in the earlier
/// folder that couldn't be deleted is named with that folder.
pub fn delete_places(current: &Path, earlier: Option<&Path>) -> OldHistoryPlacesDeleted {
    let here = delete_old_history(current);
    let there = earlier.map(delete_old_history).unwrap_or_default();
    let mut failed = here.failed;
    failed.extend(there.failed.iter().map(|f| format!("{EARLIER_LABEL}/{f}")));
    OldHistoryPlacesDeleted {
        left: OldHistoryPlaces {
            current: here.left,
            earlier: there.left,
        },
        failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_the_old_history_and_recordings_only() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for f in [
            "history.db",
            "history.db-wal",
            "whisper.db",
            "settings_store.json",
        ] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        std::fs::create_dir(d.join("recordings")).unwrap();
        for f in ["rec-1.wav", "rec-2.WAV"] {
            std::fs::write(d.join("recordings").join(f), b"x").unwrap();
        }
        let pruned = prune_old_history(d);
        assert_eq!(
            pruned,
            Pruned {
                history_files: 2,
                recordings: 2,
                recordings_dir: true,
                failed: vec![],
            }
        );
        assert!(!d.join("history.db").exists() && !d.join("recordings").exists());
        assert!(
            d.join("whisper.db").exists(),
            "Whisper's own database stays"
        );
        assert!(d.join("settings_store.json").exists());
    }

    #[test]
    fn a_recordings_folder_with_other_files_stays() {
        let dir = tempfile::tempdir().unwrap();
        let rec = dir.path().join("recordings");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("a.wav"), b"x").unwrap();
        std::fs::write(rec.join("notes.txt"), b"x").unwrap();
        let pruned = prune_old_history(dir.path());
        assert_eq!(pruned.recordings, 1);
        assert!(!pruned.recordings_dir);
        assert!(rec.join("notes.txt").exists());
    }

    /// CoS ruling on VB F1: what runs at start reports and deletes nothing.
    #[test]
    fn start_reports_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("history.db"), b"12345").unwrap();
        std::fs::create_dir(d.join("recordings")).unwrap();
        std::fs::write(d.join("recordings").join("rec-1.wav"), b"123").unwrap();
        std::fs::write(d.join("recordings").join("notes.txt"), b"x").unwrap();
        let found = report_old_history(d);
        assert_eq!(
            found,
            OldHistory {
                history_files: 1,
                history_bytes: 5,
                recordings: 1,
                recording_bytes: 3,
            }
        );
        assert!(d.join("history.db").exists(), "the history stays");
        assert!(
            d.join("recordings").join("rec-1.wav").exists(),
            "the recordings stay"
        );
        assert_eq!(
            report_old_history(&d.join("missing")),
            OldHistory::default()
        );
    }

    #[test]
    fn nothing_there_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(prune_old_history(dir.path()), Pruned::default());
        assert_eq!(delete_old_history(dir.path()), OldHistoryDeleted::default());
    }

    /// d173: the Settings delete removes the history database and the recordings for good, leaves
    /// Whisper's own files, and reports nothing left.
    #[test]
    fn delete_removes_the_old_history_and_reports_nothing_left() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for f in [
            "history.db",
            "history.db-wal",
            "whisper.db",
            "settings_store.json",
        ] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        std::fs::create_dir(d.join("recordings")).unwrap();
        for f in ["rec-1.wav", "rec-2.WAV"] {
            std::fs::write(d.join("recordings").join(f), b"12").unwrap();
        }
        let before = survey_old_history(d);
        assert_eq!(
            before,
            OldHistory {
                history_files: 2,
                history_bytes: 2,
                recordings: 2,
                recording_bytes: 4,
            }
        );
        assert!(!before.is_empty());

        let deleted = delete_old_history(d);
        assert_eq!(
            deleted,
            OldHistoryDeleted::default(),
            "nothing left, nothing failed"
        );
        assert!(deleted.left.is_empty());
        assert!(!d.join("history.db").exists() && !d.join("history.db-wal").exists());
        assert!(!d.join("recordings").exists());
        assert!(
            d.join("whisper.db").exists(),
            "Whisper's own database stays"
        );
        assert!(d.join("settings_store.json").exists());
    }

    /// d173 (as d171): a file that can't be deleted is named, and the history is never reported
    /// gone while it remains.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cant_be_deleted_is_named_and_still_counted() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("history.db"), b"12345").unwrap();
        let rec = d.join("recordings");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("a.wav"), b"1").unwrap();
        std::fs::write(rec.join("locked.wav"), b"123").unwrap();
        // Held open with no sharing, so Windows refuses to delete it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(rec.join("locked.wav"))
            .unwrap();

        let deleted = delete_old_history(d);
        assert_eq!(deleted.failed, vec!["recordings/locked.wav".to_string()]);
        assert_eq!(
            deleted.left,
            OldHistory {
                history_files: 0,
                history_bytes: 0,
                recordings: 1,
                recording_bytes: 3,
            }
        );
        assert!(!deleted.left.is_empty(), "not reported gone");
        assert!(!d.join("history.db").exists() && !rec.join("a.wav").exists());
        drop(held);
        assert!(rec.join("locked.wav").exists(), "left where it was");
    }

    /// d173: only paths inside Whisper's own data folder. A path that resolves outside it (here
    /// through `..`) is refused; one inside is allowed; the folder itself and a missing path aren't.
    #[test]
    fn a_path_that_resolves_outside_the_data_folder_is_refused() {
        let top = tempfile::tempdir().unwrap();
        let data = top.path().join("data");
        let other = top.path().join("other");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(data.join("history.db"), b"x").unwrap();
        std::fs::write(other.join("history.db"), b"x").unwrap();

        assert!(inside(&data, &data.join("history.db")));
        assert!(!inside(
            &data,
            &data.join("..").join("other").join("history.db")
        ));
        assert!(!inside(&data, &other.join("history.db")));
        assert!(!inside(&data, &data), "not the folder itself");
        assert!(
            !inside(&data, &data.join("missing.db")),
            "nothing that doesn't resolve"
        );
    }

    /// d173: a recordings folder that is a junction to a folder outside the data folder is neither
    /// counted nor emptied; the outside files and the junction stay.
    #[cfg(windows)]
    #[test]
    fn a_recordings_junction_to_outside_is_refused() {
        let top = tempfile::tempdir().unwrap();
        let data = top.path().join("data");
        let outside = top.path().join("outside");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.wav"), b"123").unwrap();
        std::fs::write(data.join("history.db"), b"12345").unwrap();
        let link = data.join("recordings");
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed: {made:?}");
        assert!(link.join("keep.wav").exists(), "the junction leads outside");

        assert_eq!(
            survey_old_history(&data),
            OldHistory {
                history_files: 1,
                history_bytes: 5,
                recordings: 0,
                recording_bytes: 0,
            },
            "the outside recording isn't counted"
        );
        let deleted = delete_old_history(&data);
        assert_eq!(deleted, OldHistoryDeleted::default());
        assert!(outside.join("keep.wav").exists(), "outside files stay");
        assert!(link.exists(), "the junction stays");
        assert!(!data.join("history.db").exists());
    }

    /// d191: the earlier builds' folder is the roaming app data folder joined with
    /// local.whisper.app; a portable copy never looks in the user profile.
    #[test]
    fn the_earlier_folder_is_roaming_local_whisper_app_and_skipped_when_portable() {
        let roaming = tempfile::tempdir().unwrap();
        let r = roaming.path().to_path_buf();
        assert_eq!(
            earlier_dir_from(false, Some(r.clone())),
            Some(r.join("local.whisper.app"))
        );
        assert_eq!(earlier_dir_from(true, Some(r)), None, "portable: skipped");
        assert_eq!(earlier_dir_from(false, None), None, "no roaming folder");
    }

    /// A test's two places: Whisper's data folder and a roaming folder with local.whisper.app in it.
    fn places() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let top = tempfile::tempdir().unwrap();
        let current = top.path().join("Whisper");
        let earlier = top.path().join("Roaming").join("local.whisper.app");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(&earlier).unwrap();
        (top, current, earlier)
    }

    /// d191: in the earlier folder only history.db (with -wal, -shm, -journal) and recordings/*.wav
    /// are counted and deleted; everything else there stays, and an emptied recordings folder goes.
    #[test]
    fn only_the_history_and_recordings_go_from_the_earlier_folder() {
        let (_top, current, earlier) = places();
        std::fs::write(earlier.join("history.db"), b"12345").unwrap();
        std::fs::write(earlier.join("history.db-journal"), b"12").unwrap();
        std::fs::write(earlier.join("settings_store.json"), b"{}").unwrap();
        std::fs::write(earlier.join("other.db"), b"123456789").unwrap();
        std::fs::create_dir(earlier.join("logs")).unwrap();
        std::fs::write(earlier.join("logs").join("app.log"), b"x").unwrap();
        std::fs::create_dir(earlier.join("recordings")).unwrap();
        std::fs::write(earlier.join("recordings").join("a.wav"), b"123").unwrap();

        let found = survey_places(&current, Some(earlier.as_path()));
        assert_eq!(
            found,
            OldHistoryPlaces {
                current: OldHistory::default(),
                earlier: OldHistory {
                    history_files: 2,
                    history_bytes: 7,
                    recordings: 1,
                    recording_bytes: 3,
                },
            }
        );

        let deleted = delete_places(&current, Some(earlier.as_path()));
        assert_eq!(deleted, OldHistoryPlacesDeleted::default());
        assert!(!earlier.join("history.db").exists());
        assert!(!earlier.join("history.db-journal").exists());
        assert!(!earlier.join("recordings").exists(), "emptied, so it goes");
        assert!(earlier.join("settings_store.json").exists());
        assert!(earlier.join("other.db").exists());
        assert!(earlier.join("logs").join("app.log").exists());
    }

    /// d191: history in both places is counted apart and deleted from both.
    #[test]
    fn both_places_are_surveyed_and_deleted() {
        let (_top, current, earlier) = places();
        std::fs::write(current.join("history.db"), b"1234").unwrap();
        std::fs::create_dir(earlier.join("recordings")).unwrap();
        std::fs::write(earlier.join("recordings").join("b.WAV"), b"12").unwrap();

        let found = survey_places(&current, Some(earlier.as_path()));
        assert_eq!(
            found.current,
            OldHistory {
                history_files: 1,
                history_bytes: 4,
                recordings: 0,
                recording_bytes: 0,
            }
        );
        assert_eq!(
            found.earlier,
            OldHistory {
                history_files: 0,
                history_bytes: 0,
                recordings: 1,
                recording_bytes: 2,
            }
        );

        assert_eq!(
            delete_places(&current, Some(earlier.as_path())),
            OldHistoryPlacesDeleted::default()
        );
        assert!(!current.join("history.db").exists());
        assert!(!earlier.join("recordings").exists());
        assert!(earlier.exists(), "the earlier folder itself stays");
    }

    /// d191: with no earlier folder (missing, or none in portable mode) and nothing in Whisper's
    /// folder, the survey and the delete are empty.
    #[test]
    fn nothing_in_either_place_contributes_nothing() {
        let (top, current, _earlier) = places();
        let missing = top.path().join("Roaming2").join("local.whisper.app");
        assert_eq!(
            survey_places(&current, Some(missing.as_path())),
            OldHistoryPlaces::default()
        );
        assert_eq!(survey_places(&current, None), OldHistoryPlaces::default());
        assert_eq!(
            delete_places(&current, Some(missing.as_path())),
            OldHistoryPlacesDeleted::default()
        );
        assert!(!missing.exists(), "nothing is created");
    }

    /// d191 (as d171): a file in the earlier folder that can't be deleted is named with its place.
    #[cfg(windows)]
    #[test]
    fn a_locked_file_in_the_earlier_folder_is_named_with_its_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_top, current, earlier) = places();
        std::fs::write(earlier.join("history.db"), b"12345").unwrap();
        let rec = earlier.join("recordings");
        std::fs::create_dir(&rec).unwrap();
        std::fs::write(rec.join("locked.wav"), b"123").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(rec.join("locked.wav"))
            .unwrap();

        let deleted = delete_places(&current, Some(earlier.as_path()));
        assert_eq!(
            deleted.failed,
            vec!["%APPDATA%/local.whisper.app/recordings/locked.wav".to_string()]
        );
        assert_eq!(
            deleted.left.earlier,
            OldHistory {
                history_files: 0,
                history_bytes: 0,
                recordings: 1,
                recording_bytes: 3,
            }
        );
        assert!(!earlier.join("history.db").exists());
        drop(held);
        assert!(rec.join("locked.wav").exists());
    }

    /// d191: a recordings junction in the earlier folder that leads outside it is neither counted
    /// nor emptied.
    #[cfg(windows)]
    #[test]
    fn an_earlier_recordings_junction_to_outside_is_refused() {
        let (top, current, earlier) = places();
        let outside = top.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.wav"), b"123").unwrap();
        let link = earlier.join("recordings");
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed: {made:?}");

        assert_eq!(
            survey_places(&current, Some(earlier.as_path())),
            OldHistoryPlaces::default()
        );
        assert_eq!(
            delete_places(&current, Some(earlier.as_path())),
            OldHistoryPlacesDeleted::default()
        );
        assert!(outside.join("keep.wav").exists(), "outside files stay");
        assert!(link.exists(), "the junction stays");
    }
}
