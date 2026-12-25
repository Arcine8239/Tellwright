//! The browser extension's one fixed folder, outside AppData and the install folder, so Chrome
//! keeps the extension across updates. The app copies the shipped one there.

use anyhow::{ensure, Context};
use std::path::{Path, PathBuf};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager, Runtime};

/// In the user's profile folder.
pub const FOLDER: &str = "Tellwright-meet-extension";

/// Copies every file and folder of `from` into `to`, replacing what is there under the same name.
/// Links are skipped: the shipped folder has none.
pub fn copy_to(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_to(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The fixed folder; `None` for a test or trial copy, which writes nothing outside its own.
fn fixed<R: Runtime>(app: &AppHandle<R>) -> anyhow::Result<Option<PathBuf>> {
    if crate::is_test_instance() || crate::trial::data().is_some() {
        return Ok(None);
    }
    if crate::portable::is_portable() {
        if let Some(data) = crate::portable::data_dir() {
            return Ok(Some(data.join(FOLDER)));
        }
    }
    Ok(Some(app.path().home_dir()?.join(FOLDER)))
}

/// The folder to load the extension from, with the shipped extension copied into it.
pub fn ready<R: Runtime>(app: &AppHandle<R>) -> anyhow::Result<PathBuf> {
    let shipped = app
        .path()
        .resolve("resources/meet-extension", BaseDirectory::Resource)?;
    ensure!(
        shipped.join("manifest.json").is_file(),
        "This build has no browser extension."
    );
    let Some(folder) = fixed(app)? else {
        return Ok(shipped);
    };
    copy_to(&shipped, &folder)
        .with_context(|| format!("copying the extension to {}", folder.display()))?;
    Ok(folder)
}

/// At startup: a folder made before gets this version's extension. None is made unasked.
pub fn refresh<R: Runtime>(app: &AppHandle<R>) {
    if matches!(fixed(app), Ok(Some(folder)) if folder.is_dir()) {
        if let Err(e) = ready(app) {
            log::warn!("the browser extension's folder: {e:#}");
        }
    }
}
