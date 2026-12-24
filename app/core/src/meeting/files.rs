//! Where a meeting's files live: `docs_dir()/meetings/<yyyy-mm-dd-hhmm>/{notes,transcript,summary}.md`
//! for the user, and `data_dir()/meetings/<id>/{mic,call}.wav` until the audio is deleted.

use anyhow::Context;
use chrono::{DateTime, FixedOffset};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const NOTES: &str = "notes.md";
pub const TRANSCRIPT: &str = "transcript.md";
pub const SUMMARY: &str = "summary.md";

/// A new meeting's folder name under `<docs>/meetings`, from its local start time. Two meetings
/// started in the same minute get `-2`, `-3`.
pub fn new_folder(meetings_dir: &Path, started_local: DateTime<FixedOffset>) -> String {
    let base = started_local.format("%Y-%m-%d-%H%M").to_string();
    let mut name = base.clone();
    let mut n = 2;
    while meetings_dir.join(&name).exists() {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

pub fn meetings_dir(docs: &Path) -> PathBuf {
    docs.join("meetings")
}

/// Where every meeting's audio folder is (`audio_dir`).
pub fn audio_root(data: &Path) -> PathBuf {
    data.join("meetings")
}

pub fn audio_dir(data: &Path, id: i64) -> PathBuf {
    audio_root(data).join(id.to_string())
}

/// The end of a meeting audio folder's name once its saved summary marked it for deletion.
pub const PENDING: &str = ".delete";

/// Meeting `id`'s audio folder once its saved summary marked it for deletion (d170): the name is
/// the mark, so a crash before the delete leaves it for the sweep (vb-hunt-cr-L2).
pub fn audio_pending(data: &Path, id: i64) -> PathBuf {
    audio_root(data).join(format!("{id}{PENDING}"))
}

/// What a meeting audio folder's name says: its meeting, and whether a saved summary marked it
/// for deletion (`audio_pending`). `None` for any other name.
pub fn audio_folder(name: &str) -> Option<(i64, bool)> {
    match name.strip_suffix(PENDING) {
        Some(id) => Some((id.parse().ok()?, true)),
        None => Some((name.parse().ok()?, false)),
    }
}

/// The temporary file `write_atomic` writes `path` through.
pub fn temp_of(path: &Path) -> PathBuf {
    path.with_extension("md.tmp")
}

/// Writes `text` to `path` through a temporary file and a rename, so a crash never leaves half a file.
/// The temporary file is synced to disk before the rename, so a power cut can't leave the renamed
/// file empty (vb-hunt-cr-L5).
pub fn write_atomic(path: &Path, text: &str) -> anyhow::Result<()> {
    let dir = path.parent().context("a meeting file needs a folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = temp_of(path);
    std::fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.sync_all()
        })
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}

/// The file's text, or "" when it doesn't exist yet.
pub fn read_or_empty(path: &Path) -> anyhow::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Deletes the file at `path` for good; one already gone counts as deleted. The error names the
/// file (vc-hunt-H5).
pub fn remove_if_present(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!(
            "Couldn't delete {}, so the meeting is kept: {e}",
            path.display()
        )),
    }
}

/// Removes the folder `dir` if nothing is left in it. A folder that holds anything else is left as
/// it is, and one already gone counts as removed (vc-hunt-H5).
pub fn remove_dir_if_empty(dir: &Path) -> anyhow::Result<()> {
    let empty = match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => anyhow::bail!("Couldn't read the folder {}: {e}", dir.display()),
    };
    if !empty {
        return Ok(());
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) => Err(anyhow::anyhow!(
            "Couldn't delete the folder {}, so the meeting is kept: {e}",
            dir.display()
        )),
    }
}

/// What `recycle` did with a file (vc-hunt-H5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recycled {
    /// It is in the Recycle Bin.
    Moved,
    /// Its drive has no Recycle Bin (removable, network or unknown), so it was left where it is:
    /// there the shell would delete it for good.
    NoBin,
    /// The Recycle Bin is off for its drive; Windows asked before deleting it for good and the
    /// user said No, so it is where it was (d189).
    Declined,
    /// The Recycle Bin is off for its drive; Windows asked and the user said Yes, so it is
    /// deleted for good (d189).
    Destroyed,
}

/// The flags of the Recycle Bin call: undo (the Recycle Bin), no window or question, except that
/// Windows asks before deleting a file for good, when the Recycle Bin is off for its drive (d189).
#[cfg(windows)]
pub(crate) fn recycle_flags() -> u16 {
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    };
    (FOF_ALLOWUNDO.0
        | FOF_NOCONFIRMATION.0
        | FOF_SILENT.0
        | FOF_NOERRORUI.0
        | FOF_WANTNUKEWARNING.0) as u16
}

/// Moves the file at `path` to the Recycle Bin (`MeetingsConfig::recycle`), with no window or
/// question: the user already said yes in the app (vc-hunt-H5, ruling d171: a deleted meeting's
/// notes may hold the user's edits). Only a fixed drive has one: on any other the file is left
/// where it is (`Recycled::NoBin`). If the Recycle Bin is off for the drive, Windows asks before
/// deleting it for good, over the window `owner` (d189): on No it stays (`Recycled::Declined`), on
/// Yes it is gone (`Recycled::Destroyed`, told apart from a move by the Recycle Bin's count). Tests
/// pass a fake, never this.
#[cfg(windows)]
pub fn recycle(path: &Path, owner: Option<isize>) -> anyhow::Result<Recycled> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        SHFileOperationW, SHQueryRecycleBinW, FO_DELETE, SHFILEOPSTRUCTW, SHQUERYRBINFO,
    };
    // Without a full path the shell can't undo the delete, so it wouldn't recycle.
    anyhow::ensure!(
        path.is_absolute(),
        "{} isn't a full path, so it wasn't moved to the Recycle Bin.",
        path.display()
    );
    if !on_fixed_drive(path) {
        return Ok(Recycled::NoBin);
    }
    // A list of paths, each ending in a NUL, the list ending in one more.
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0u16, 0]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND(owner.unwrap_or(0) as *mut _),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: recycle_flags(),
        ..Default::default()
    };
    // How many items the drive's Recycle Bin holds: a file deleted for good leaves it as it was.
    let root: Option<Vec<u16>> = drive_root(path);
    let in_bin = || -> Option<i64> {
        let root = root.as_ref()?;
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `root` is a NUL-ended path that outlives the call; `info` is sized as asked.
        unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) }.ok()?;
        Some(info.i64NumItems)
    };
    let before = in_bin();
    // SAFETY: COM is set up for this call on this thread and undone only if it was set up here;
    // `op` points at `from`, which outlives the call. The only window it may show is Windows's
    // question before deleting for good, over `owner`.
    let code = unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let code = SHFileOperationW(&mut op);
        if com.is_ok() {
            CoUninitialize();
        }
        code
    };
    let aborted = op.fAnyOperationsAborted;
    // Windows asked to delete it for good and the user said No: it is where it was.
    if aborted.as_bool() && path.exists() {
        return Ok(Recycled::Declined);
    }
    anyhow::ensure!(
        code == 0 && !aborted.as_bool(),
        "Couldn't move {} to the Recycle Bin (error {code:#x}).",
        path.display()
    );
    // Gone, but the Recycle Bin didn't take it: deleted for good, as the user said.
    match (before, in_bin()) {
        (Some(b), Some(a)) if a <= b && !path.exists() => Ok(Recycled::Destroyed),
        _ => Ok(Recycled::Moved),
    }
}

/// The root of `path`'s drive (`C:` and a backslash, or a share's), NUL-ended.
#[cfg(windows)]
fn drive_root(path: &Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Component;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let mut root: Vec<u16> = prefix.as_os_str().encode_wide().collect();
    root.extend([u16::from(b'\\'), 0]);
    Some(root)
}

/// Whether `path` is on a fixed drive, the only kind with a Recycle Bin (vc-hunt-H5). The windows
/// feature that has GetDriveTypeW (Win32_Storage_FileSystem) isn't enabled, so it is looked up in
/// kernel32 at run time, as `utils` does for IsWow64Process2. If that fails, the answer is no and
/// the file is kept.
#[cfg(windows)]
fn on_fixed_drive(path: &Path) -> bool {
    use windows::core::{s, w, PCWSTR};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type GetDriveTypeW = unsafe extern "system" fn(PCWSTR) -> u32;
    const DRIVE_FIXED: u32 = 3;
    // The drive's root: its prefix (a letter such as C:, or a share) and a backslash.
    let Some(root) = drive_root(path) else {
        return false;
    };
    // SAFETY: GetProcAddress returned kernel32's documented GetDriveTypeW, whose one argument is
    // a NUL-ended path; `root` outlives the call.
    unsafe {
        let Ok(kernel32) = GetModuleHandleW(w!("kernel32.dll")) else {
            return false;
        };
        let Some(address) = GetProcAddress(kernel32, s!("GetDriveTypeW")) else {
            return false;
        };
        let get_drive_type: GetDriveTypeW = std::mem::transmute(address);
        get_drive_type(PCWSTR(root.as_ptr())) == DRIVE_FIXED
    }
}

/// No Recycle Bin off Windows: the file is left where it is (vc-hunt-H5).
#[cfg(not(windows))]
pub fn recycle(_path: &Path, _owner: Option<isize>) -> anyhow::Result<Recycled> {
    Ok(Recycled::NoBin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_follow_local_start_and_never_collide() {
        let dir = tempfile::tempdir().unwrap();
        let t = DateTime::parse_from_rfc3339("2026-11-29T21:05:30+09:00").unwrap();
        let first = new_folder(dir.path(), t);
        assert_eq!(first, "2026-11-29-2105");
        std::fs::create_dir(dir.path().join(&first)).unwrap();
        assert_eq!(new_folder(dir.path(), t), "2026-11-29-2105-2");
    }

    /// d189 L3: the Recycle Bin call lets Windows ask before it deletes a file for good (the Recycle
    /// Bin off for its drive), and otherwise asks nothing: the user already said yes in the app.
    #[cfg(windows)]
    #[test]
    fn the_recycle_bin_call_asks_before_deleting_for_good() {
        use windows::Win32::UI::Shell::{
            FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
        };
        let flags = u32::from(recycle_flags());
        for (name, flag) in [
            ("FOF_ALLOWUNDO", FOF_ALLOWUNDO.0),
            ("FOF_WANTNUKEWARNING", FOF_WANTNUKEWARNING.0),
            ("FOF_NOCONFIRMATION", FOF_NOCONFIRMATION.0),
            ("FOF_SILENT", FOF_SILENT.0),
            ("FOF_NOERRORUI", FOF_NOERRORUI.0),
        ] {
            assert_eq!(flags & flag, flag, "{name}");
        }
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m").join(NOTES);
        write_atomic(&path, "one").unwrap();
        write_atomic(&path, "two").unwrap();
        assert_eq!(read_or_empty(&path).unwrap(), "two");
        assert!(!path.with_extension("md.tmp").exists());
        assert_eq!(read_or_empty(&dir.path().join("none.md")).unwrap(), "");
    }
}
