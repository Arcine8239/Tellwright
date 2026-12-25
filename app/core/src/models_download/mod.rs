//! Downloads the speech and writing models on a click (1.1): the manifest built into the app, the
//! publishers only, over https, each file checked against its SHA-256 before it gets its name.

pub mod extension;
pub mod fetch;
pub mod manifest;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fetch::{fetch_file, matches, part_of, Failure};
use manifest::{size_is, Member, Model};

/// Left free beyond the download itself.
const MARGIN: u64 = 500_000_000;
/// RAM beside a writing model: the 1.5 GB the model server leaves free and 4 GB for Windows.
const RAM_BESIDES: u64 = 5_500_000_000;
/// The least time between two progress events while bytes arrive.
const REPORT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelSet {
    /// Dictation and meetings' speech recognition.
    #[default]
    Speech,
    /// Speech and the writing models.
    Full,
    /// The agent's program.
    Agent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    #[default]
    Idle,
    Running,
    Paused,
    Checking,
    Unpacking,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFail {
    NoSpace,
    /// No connection, or it stalled or was cut off.
    Offline,
    /// The server said no, or sent the download somewhere that isn't the publisher.
    Refused,
    /// Failed its size or hash check, or would not unpack.
    BadFile,
    /// It could not be written.
    Disk,
    /// Another download is filling the folder.
    Busy,
}

/// Where a download stands: the `models-download` event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModelsDownload {
    /// The set being downloaded, or downloaded last.
    pub set: Option<ModelSet>,
    pub state: DownloadState,
    /// With `failed` only.
    pub reason: Option<DownloadFail>,
    pub done_bytes: u64,
    pub total_bytes: u64,
    /// Every speech file of this download is in place: dictation works.
    pub speech_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelPlanRow {
    pub name: String,
    pub bytes: u64,
    pub licence: String,
    pub source_page: String,
    pub present: bool,
}

/// What a download of a set would take.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelsPlan {
    pub set: ModelSet,
    /// The whole set.
    pub total_bytes: u64,
    /// Still to download.
    pub left_bytes: u64,
    /// Free space needed to finish, unpacking included.
    pub need_bytes: u64,
    /// `None` when Windows would not say.
    pub free_bytes: Option<u64>,
    /// The free space covers `need_bytes`, or Windows would not say how much there is.
    pub space_enough: bool,
    /// The PC's memory holds the writing models.
    pub memory_enough: bool,
    pub folder: String,
    pub models: Vec<ModelPlanRow>,
    /// Where a download stands, for a panel opened in the middle of one.
    pub download: ModelsDownload,
}

fn part_bytes(path: &Path, whole: u64) -> u64 {
    std::fs::metadata(part_of(path)).map_or(0, |m| m.len().min(whole))
}

/// Room for what unpacking will still write: twice an archive is enough for these models, and the
/// one file taken from a package is as big as the pin says.
fn unpack_room(models: &[Model]) -> u64 {
    models
        .iter()
        .filter(|m| !m.present())
        .map(|m| match &m.member {
            Some(member) => member.bytes,
            None if m.unpack_to.is_some() => 2 * m.bytes(),
            None => 0,
        })
        .sum()
}

fn need(download: u64, unpack: u64) -> u64 {
    match download + unpack {
        0 => 0,
        some => some + MARGIN,
    }
}

/// What a download of `set` would take, from names and sizes alone.
pub fn plan(set: ModelSet, models: &[Model], dir: &Path, free: Option<u64>) -> ModelsPlan {
    let mut done: u64 = 0;
    let rows: Vec<ModelPlanRow> = models
        .iter()
        .map(|m| {
            let present = m.present();
            done += if present {
                m.bytes()
            } else {
                m.files
                    .iter()
                    .map(|f| {
                        if size_is(&f.path, f.bytes) {
                            f.bytes
                        } else {
                            part_bytes(&f.path, f.bytes)
                        }
                    })
                    .sum()
            };
            ModelPlanRow {
                name: m.name.clone(),
                bytes: m.bytes(),
                licence: m.licence.clone(),
                source_page: m.source_page.clone(),
                present,
            }
        })
        .collect();
    let total: u64 = models.iter().map(Model::bytes).sum();
    ModelsPlan {
        set,
        total_bytes: total,
        left_bytes: total - done,
        need_bytes: need(total - done, unpack_room(models)),
        free_bytes: free,
        space_enough: free.is_none_or(|f| f >= need(total - done, unpack_room(models))),
        memory_enough: false,
        folder: dir.display().to_string(),
        models: rows,
        download: ModelsDownload::default(),
    }
}

/// Whether a PC with `total_ram` holds a writing model that needs `need` bytes of memory.
pub fn memory_enough(total_ram: Option<u64>, need: u64) -> bool {
    total_ram.is_some_and(|ram| ram >= need.saturating_add(RAM_BESIDES))
}

/// The PC's physical memory.
#[cfg(windows)]
pub fn total_ram() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the length is set and the struct outlives the call.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullTotalPhys)
}

#[cfg(not(windows))]
pub fn total_ram() -> Option<u64> {
    None
}

/// The free space where `dir` is, or will be.
#[cfg(windows)]
pub fn free_bytes(dir: &Path) -> Option<u64> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let there = dir.ancestors().find(|p| p.is_dir())?;
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and one out-value that outlives the call.
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(there),
            Some(&mut free as *mut u64),
            None,
            None,
        )
    }
    .ok()
    .map(|()| free)
}

#[cfg(not(windows))]
pub fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// fetch-models.ps1's lock on the folder, so the two never write it at once.
fn lock(dir: &Path) -> std::io::Result<std::fs::File> {
    let mut how = std::fs::OpenOptions::new();
    how.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut how, 0);
    how.open(dir.join(".fetch-models.lock"))
}

fn tmp_of(path: &Path) -> std::io::Result<PathBuf> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let tmp = PathBuf::from(name);
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir_all(&tmp)?;
    Ok(tmp)
}

/// Unpacks `archive`, or only `member` of it, into `into`.
fn tar(archive: &Path, into: &Path, member: Option<&str>) -> std::io::Result<()> {
    // Windows' own bsdtar, by full path; it reads bz2 and gz.
    let tar = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(r"System32\tar.exe"))
        .unwrap_or_else(|| "tar".into());
    let mut run = std::process::Command::new(tar);
    run.arg("-xf").arg(archive).arg("-C").arg(into);
    run.args(member);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut run, 0x0800_0000); // no console window
    let status = run.status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("tar failed: {status}")));
    }
    Ok(())
}

fn unpack_failed(archive: &Path, e: std::io::Error) -> Failure {
    Failure {
        reason: DownloadFail::BadFile,
        detail: format!("{}: {e}", archive.display()),
    }
}

/// The whole archive, into a `.tmp` folder that gets its name when all of it is there.
fn unpack(archive: &Path, folder: &Path) -> Result<(), Failure> {
    let tmp = tmp_of(folder).map_err(disk)?;
    if let Err(e) = tar(archive, &tmp, None) {
        std::fs::remove_dir_all(&tmp).map_err(disk)?;
        return Err(unpack_failed(archive, e));
    }
    std::fs::rename(&tmp, folder).map_err(disk)
}

/// One file of the archive: taken into a `.tmp` folder, checked, then given its name. The archive
/// goes once the file is out, or when the file in it is the wrong one; an archive that would not
/// unpack has passed its own check and stays. `false`: paused.
fn extract(archive: &Path, member: &Member, pause: &AtomicBool) -> Result<bool, Failure> {
    let tmp = tmp_of(&member.path).map_err(disk)?;
    let unpacked = tar(archive, &tmp, Some(&member.inside));
    let took = tmp.join(&member.inside);
    let right = match unpacked {
        Ok(()) if size_is(&took, member.bytes) => {
            matches(&took, &member.hash, pause).map_err(disk)?
        }
        Ok(()) => Some(false),
        Err(e) => {
            std::fs::remove_dir_all(&tmp).map_err(disk)?;
            return Err(unpack_failed(archive, e));
        }
    };
    if right == Some(true) {
        std::fs::rename(&took, &member.path).map_err(disk)?;
    }
    std::fs::remove_dir_all(&tmp).map_err(disk)?;
    let Some(right) = right else {
        return Ok(false);
    };
    std::fs::remove_file(archive).map_err(disk)?;
    if !right {
        return Err(Failure {
            reason: DownloadFail::BadFile,
            detail: format!("{} is not the pinned file", member.inside),
        });
    }
    Ok(true)
}

fn disk(e: std::io::Error) -> Failure {
    Failure {
        reason: DownloadFail::Disk,
        detail: e.to_string(),
    }
}

/// `true` when everything is there, `false` when paused.
async fn download(
    models: &[Model],
    dir: &Path,
    rules: &fetch::Rules,
    pause: &AtomicBool,
    free: &dyn Fn(&Path) -> u64,
    at: &mut ModelsDownload,
    emit: &mut dyn FnMut(ModelsDownload),
) -> Result<bool, Failure> {
    std::fs::create_dir_all(dir).map_err(disk)?;
    let _lock = lock(dir).map_err(|e| Failure {
        reason: DownloadFail::Busy,
        detail: format!("{} is being filled by another download: {e}", dir.display()),
    })?;

    at.state = DownloadState::Checking;
    emit(*at);
    // What is there is read through; a wrong file goes, as fetch-models.ps1 removes it.
    let mut missing = Vec::new();
    for m in models {
        let mut want = Vec::new();
        if let Some(member) = m.member.as_ref().filter(|w| w.path.is_file()) {
            let Some(right) = matches(&member.path, &member.hash, pause).map_err(disk)? else {
                return Ok(false);
            };
            if right && size_is(&member.path, member.bytes) {
                at.done_bytes += m.bytes();
                emit(*at);
                missing.push(want);
                continue;
            }
            std::fs::remove_file(&member.path).map_err(disk)?;
        }
        if m.unpack_to.as_ref().is_some_and(|f| f.is_dir()) {
            at.done_bytes += m.bytes();
            emit(*at);
            missing.push(want);
            continue;
        }
        for f in &m.files {
            if f.path.is_file() {
                let Some(right) = matches(&f.path, &f.hash, pause).map_err(disk)? else {
                    return Ok(false);
                };
                if right && size_is(&f.path, f.bytes) {
                    at.done_bytes += f.bytes;
                    emit(*at);
                    continue;
                }
                std::fs::remove_file(&f.path).map_err(disk)?;
            }
            want.push(f);
        }
        missing.push(want);
    }

    let parts: u64 = missing
        .iter()
        .flatten()
        .map(|f| part_bytes(&f.path, f.bytes))
        .sum();
    let needed = need(at.total_bytes - at.done_bytes - parts, unpack_room(models));
    let room = free(dir);
    if room < needed {
        return Err(Failure {
            reason: DownloadFail::NoSpace,
            detail: format!("{needed} bytes needed, {room} free"),
        });
    }

    // One model at a time, whole: the speech models come first and work while the rest comes.
    let client = fetch::client();
    let mut speech_left = models.iter().filter(|m| m.speech).count();
    at.done_bytes += parts;
    for (m, want) in models.iter().zip(missing) {
        for f in want {
            if at.state != DownloadState::Running {
                at.state = DownloadState::Running;
                emit(*at);
            }
            let before = at.done_bytes - part_bytes(&f.path, f.bytes);
            let mut last = Instant::now();
            let all = fetch_file(&client, rules, f, pause, &mut |have| {
                // A server that starts the file over never moves the bar backwards.
                at.done_bytes = at.done_bytes.max(before + have);
                if last.elapsed() >= REPORT {
                    last = Instant::now();
                    emit(*at);
                }
            })
            .await?;
            if !all {
                return Ok(false);
            }
            at.done_bytes = at.done_bytes.max(before + f.bytes);
            emit(*at);
        }
        if (m.member.is_some() || m.unpack_to.is_some()) && !m.present() {
            if pause.load(Ordering::SeqCst) {
                return Ok(false);
            }
            at.state = DownloadState::Unpacking;
            emit(*at);
            for f in &m.files {
                if let Some(member) = &m.member {
                    if !extract(&f.path, member, pause)? {
                        return Ok(false);
                    }
                } else if let Some(folder) = &m.unpack_to {
                    unpack(&f.path, folder)?;
                }
            }
        }
        if m.speech {
            speech_left -= 1;
            if speech_left == 0 {
                at.speech_ready = true;
                emit(*at);
            }
        }
    }
    Ok(true)
}

/// Downloads what `models` lack into `dir`; returns how it ended, which it also sends to `emit`.
pub async fn run(
    models: &[Model],
    dir: &Path,
    rules: &fetch::Rules,
    pause: &AtomicBool,
    free: &dyn Fn(&Path) -> u64,
    emit: &mut dyn FnMut(ModelsDownload),
) -> ModelsDownload {
    let mut at = ModelsDownload {
        total_bytes: models.iter().map(Model::bytes).sum(),
        ..Default::default()
    };
    match download(models, dir, rules, pause, free, &mut at, emit).await {
        Ok(true) => (at.state, at.done_bytes) = (DownloadState::Done, at.total_bytes),
        Ok(false) => at.state = DownloadState::Paused,
        Err(failed) => {
            log::warn!("model download: {:?}: {}", failed.reason, failed.detail);
            (at.state, at.reason) = (DownloadState::Failed, Some(failed.reason));
        }
    }
    emit(at);
    at
}
