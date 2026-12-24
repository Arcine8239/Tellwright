//! Decision 67 point 3: a live miss's capture on disk, as the chief of staff ruled it on VB's
//! LM-M1/M2. Only the user's own switch captures: Settings' "Keep my last dictations for 7 days to
//! help fix mistakes" (`ipc::settings::KEEP_DICTATIONS_KEY`), off by default, set only by the user's
//! click; `debug_mode` and Ctrl+Shift+D never do. Each draft then writes one JSON file under the
//! data folder's `debug\`. Captures are deleted after 7 days at every app start, and all of them at
//! once when the switch goes off (and at any start or draft while it is off). The files hold what
//! was said, so they stay local and nothing of them is logged.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use whisper_ai::rewrite::capture::Capture;

/// How long a capture is kept.
pub const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Capture files start with this, so pruning never touches anything else in `debug\`.
const PREFIX: &str = "dictation-";

/// The capture folder under the data folder.
pub fn dir(data: &Path) -> PathBuf {
    data.join("debug")
}

/// The capture folder for this app (portable or installed data folder).
pub fn folder() -> PathBuf {
    let data = crate::store::user_data_dir();
    dir(&data)
}

/// Whether drafts are captured, from the user's switch as stored: only an explicit "on".
pub fn capturing(keep_setting: Option<&str>) -> bool {
    keep_setting == Some("on")
}

/// Whether the start-up sweep treats capturing as on, from the switch as read at start: `None`
/// when the store isn't up yet (it may be on, so only those past `KEEP` go), else the read. A read
/// that failed (vb-hunt-cr-L6: whisper.db busy, damaged or newer) is not "off" either: the user
/// may have turned keeping on, so it prunes only, as with the store not up.
pub fn keep_at_start(read: Option<anyhow::Result<bool>>) -> bool {
    match read {
        Some(Ok(on)) => on,
        Some(Err(e)) => {
            log::warn!(
                "dictation: the keep switch couldn't be read at start, so only kept dictations past 7 days go: {e:#}"
            );
            true
        }
        None => true,
    }
}

/// At app start (VB LM-M1): with capturing off every capture goes; with it on, those past `KEEP`.
/// Returns how many were deleted.
pub fn on_start(dir: &Path, capturing: bool, now: SystemTime) -> usize {
    if capturing {
        prune(dir, now)
    } else {
        clear(dir)
    }
}

/// Deletes every capture file (and nothing else) in `dir`.
pub fn clear(dir: &Path) -> usize {
    let _captures = CAPTURES.lock().unwrap_or_else(|p| p.into_inner());
    sweep(dir, |_| true)
}

/// Writes one capture into `dir` (created if needed), after deleting captures older than `KEEP`.
/// Returns the new file's path.
pub fn write(dir: &Path, c: &Capture, now: SystemTime) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    prune(dir, now);
    let stamp = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("{PREFIX}{stamp}.json"));
    std::fs::write(&path, serde_json::to_vec_pretty(c)?)?;
    Ok(path)
}

/// Deletes capture files modified more than `KEEP` before `now`. Errors are skipped: a file in use
/// goes next time.
pub fn prune(dir: &Path, now: SystemTime) -> usize {
    sweep(dir, |e| {
        e.metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > KEEP)
    })
}

/// Deletes the capture files in `dir` that `doomed` picks; anything else there is left alone.
fn sweep(dir: &Path, doomed: impl Fn(&std::fs::DirEntry) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut gone = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(PREFIX) || !name.ends_with(".json") {
            continue;
        }
        if doomed(&e) && std::fs::remove_file(e.path()).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// d197 (Planner 1b, keep off is honoured): writes the capture only if `kept` (the user's switch,
/// read now) says so; true when written. The check and the write hold one lock that [`clear`]
/// also takes, so a turn-off's deletion can't fall between them and miss this file.
pub fn write_if_kept(
    dir: &Path,
    c: &Capture,
    now: SystemTime,
    kept: impl FnOnce() -> anyhow::Result<bool>,
) -> anyhow::Result<bool> {
    let _captures = CAPTURES.lock().unwrap_or_else(|p| p.into_inner());
    if !kept()? {
        return Ok(false);
    }
    write(dir, c, now)?;
    Ok(true)
}

/// Held across [`write_if_kept`]'s check and write, and by [`clear`].
static CAPTURES: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use whisper_ai::rewrite::capture::{CapturedInput, VERSION};
    use whisper_ai::rewrite::{Kind, RewriteInput};

    pub(crate) fn capture() -> Capture {
        Capture {
            version: VERSION,
            at: "2026-12-01T13:00:00+00:00".into(),
            build: "test".into(),
            model: None,
            segments: vec!["one".into()],
            pass: None,
            input: CapturedInput::from(&RewriteInput {
                mode: "basic".into(),
                rules: String::new(),
                comments: vec![],
                context: None,
                dictation: "one".into(),
                kind: Kind::Basic,
            }),
            prompts: vec![],
            sampling: "light".into(),
            stepped: false,
            draft: "One.".into(),
            missing: serde_json::json!([]),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("live-miss-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_capture_is_written_and_read_back() {
        let d = temp("write");
        let path = write(&d, &capture(), SystemTime::now()).unwrap();
        assert!(path.starts_with(&d));
        assert_eq!(Capture::read(&path).unwrap(), capture());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// VB LM-M2 as ruled: only the user's switch, stored as "on", captures; unset or anything else
    /// is off (debug_mode isn't an input at all).
    #[test]
    fn only_the_users_switch_captures() {
        assert!(capturing(Some("on")));
        assert!(!capturing(None), "off by default");
        assert!(!capturing(Some("off")));
        assert!(!capturing(Some("true")));
    }

    /// VB LM-M1: a capture, then the switch off: the next start deletes it at once; with it on, a
    /// start 8 days later does.
    #[test]
    fn a_start_deletes_captures_when_capturing_is_off_and_old_ones_when_on() {
        let d = temp("start");
        let path = write(&d, &capture(), SystemTime::now()).unwrap();
        let other = d.join("notes.txt");
        std::fs::write(&other, "not a capture").unwrap();
        let day = Duration::from_secs(24 * 60 * 60);
        assert_eq!(on_start(&d, true, SystemTime::now() + day), 0);
        assert!(path.exists(), "capturing, a day old: kept");
        assert_eq!(on_start(&d, true, SystemTime::now() + 8 * day), 1);
        assert!(!path.exists(), "capturing, 8 days old: gone");
        let path = write(&d, &capture(), SystemTime::now()).unwrap();
        assert_eq!(on_start(&d, false, SystemTime::now()), 1);
        assert!(!path.exists(), "not capturing: gone at once");
        assert!(other.exists(), "nothing else is touched");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// vb-hunt-cr-L6: a switch that couldn't be read at start (whisper.db busy past its wait,
    /// damaged, or newer) is not "off": only captures past 7 days go, as with the store not up.
    #[test]
    fn a_switch_that_cant_be_read_at_start_keeps_the_recent_captures() {
        assert!(keep_at_start(None), "store not up: prune only");
        assert!(keep_at_start(Some(Ok(true))));
        assert!(
            !keep_at_start(Some(Ok(false))),
            "switch off: everything goes"
        );
        let failed = || Some(Err(anyhow::anyhow!("database is locked")));
        assert!(keep_at_start(failed()), "a failed read prunes only");
        let d = temp("start-unread");
        let path = write(&d, &capture(), SystemTime::now()).unwrap();
        assert_eq!(on_start(&d, keep_at_start(failed()), SystemTime::now()), 0);
        assert!(path.exists(), "a day-old capture survives a failed read");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn captures_older_than_seven_days_are_deleted_and_nothing_else() {
        let d = temp("prune");
        std::fs::create_dir_all(&d).unwrap();
        let path = write(&d, &capture(), SystemTime::now()).unwrap();
        let other = d.join("notes.txt");
        std::fs::write(&other, "not a capture").unwrap();
        // Six days on, it stays; eight days on, it goes, and the other file never does.
        let day = Duration::from_secs(24 * 60 * 60);
        assert_eq!(prune(&d, SystemTime::now() + 6 * day), 0);
        assert!(path.exists());
        assert_eq!(prune(&d, SystemTime::now() + 8 * day), 1);
        assert!(!path.exists());
        assert!(other.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
