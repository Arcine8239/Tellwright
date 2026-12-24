//! Where the downloaded models live. Rule (prod manager): `$env:WHISPER_MODELS` if set,
//! else `%USERPROFILE%\Whisper-models`; never `%LOCALAPPDATA%`, which a packaged (MSIX) process sees virtualized.

use std::path::{Path, PathBuf};

/// The models folder for this run. The profile folder comes from the Known Folder API, not
/// `%USERPROFILE%`, so an empty variable can't turn it into a relative path.
pub fn models_dir() -> PathBuf {
    models_dir_from(std::env::var("WHISPER_MODELS").ok().as_deref(), &profile())
}

/// The rule as a pure function, for tests. An empty override counts as unset.
pub fn models_dir_from(env: Option<&str>, home: &Path) -> PathBuf {
    match env {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home.join("Whisper-models"),
    }
}

/// Where fetch-models.ps1 unpacks sherpa-onnx's libraries (manifest entry `sherpa-onnx-lib-v2.0.3`).
pub const SHERPA_LIB: &str =
    "sherpa-onnx-lib-v2.0.3/sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-lib/lib";

/// Proof that sherpa-onnx's libraries were loaded by full path (beside the exe, else the models
/// folder; `sherpa_dir`). Only `load_sherpa` makes
/// one, and every sherpa-onnx user takes one, so the load can't be skipped (it must come before any
/// sherpa-onnx call, or Windows binds the older System32 onnxruntime.dll).
#[cfg(feature = "sherpa")]
#[derive(Debug, Clone, Copy)]
pub struct Sherpa {
    _private: (),
}

/// Loads sherpa-onnx's libraries by full path, from the shipped copies beside the exe when all of
/// them are there, else from the models folder (`sherpa_dir`). Call it before the first
/// sherpa-onnx call: the binary delay-loads them (build.rs), and Windows then binds to these copies,
/// never to the older onnxruntime.dll in System32. Loading twice is harmless. It fails if the process
/// already holds another onnxruntime.dll (a sherpa call made before this one, or a System32 load),
/// since sherpa-onnx would then crash on the wrong ONNX Runtime.
#[cfg(all(windows, feature = "sherpa"))]
pub fn load_sherpa(models: &Path) -> anyhow::Result<Sherpa> {
    use anyhow::Context;
    use windows::core::HSTRING;
    use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};

    let dir = sherpa_dir(models);
    let dlls = ["onnxruntime.dll", "sherpa-onnx-c-api.dll"].map(|d| dir.join(d));
    // A missing library is the clearer message, so it comes first.
    for path in &dlls {
        anyhow::ensure!(
            path.is_file(),
            "sherpa-onnx library missing: {}",
            path.display()
        );
    }
    if let Some(held) = loaded_module("onnxruntime.dll") {
        anyhow::ensure!(
            same_file(&held, &dlls[0]),
            "the wrong ONNX Runtime is already loaded ({}): call models::load_sherpa before any sherpa-onnx call",
            held.display()
        );
    }
    for path in &dlls {
        // SAFETY: a plain library load by full path; the module stays loaded for the process's life.
        unsafe {
            LoadLibraryExW(
                &HSTRING::from(path.as_path()),
                None,
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        }
        .with_context(|| format!("loading {}", path.display()))?;
    }
    Ok(Sherpa { _private: () })
}

/// The sherpa-onnx DLLs the app ships beside its exe (whisper-core's sherpa-dlls.toml pins them).
#[cfg(all(windows, feature = "sherpa"))]
const SHIPPED_DLLS: [&str; 3] = [
    "onnxruntime.dll",
    "onnxruntime_providers_shared.dll",
    "sherpa-onnx-c-api.dll",
];

/// Where sherpa-onnx's libraries load from: the copies the app ships beside its exe (whisper-core's
/// `speech` feature, planner #40) when all three are there, else the models folder's
/// (fetch-models.ps1; what tests and dev tools use). All three or none, so one process never mixes
/// the two copies (onnxruntime_providers_shared.dll is loaded by onnxruntime from its own folder).
#[cfg(all(windows, feature = "sherpa"))]
fn sherpa_dir(models: &Path) -> PathBuf {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .filter(|dir| SHIPPED_DLLS.iter().all(|d| dir.join(d).is_file()));
    beside_exe.unwrap_or_else(|| models.join(SHERPA_LIB))
}

/// The full path of a DLL this process has loaded, by its file name.
#[cfg(all(windows, feature = "sherpa"))]
pub fn loaded_module(name: &str) -> Option<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};

    // Long enough for any Windows path; a full buffer means the path was cut, so it isn't trusted.
    let mut buf = vec![0u16; 32_768];
    // SAFETY: looks up a loaded module by name and copies its path into a local buffer.
    let n = unsafe {
        let module = GetModuleHandleW(&HSTRING::from(name)).ok()?;
        GetModuleFileNameW(Some(module), &mut buf) as usize
    };
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

#[cfg(all(windows, feature = "sherpa"))]
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Off Windows the libraries are found by the normal search.
#[cfg(all(not(windows), feature = "sherpa"))]
pub fn load_sherpa(_models: &Path) -> anyhow::Result<Sherpa> {
    Ok(Sherpa { _private: () })
}

/// The user's profile folder (`FOLDERID_Profile`).
#[cfg(windows)]
fn profile() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Profile, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    // SAFETY: SHGetKnownFolderPath returns a CoTaskMemAlloc'd string, read once and freed here.
    let path = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Profile, KF_FLAG_DEFAULT, None)
            .unwrap_or_else(|e| panic!("Windows gave no profile folder (FOLDERID_Profile): {e}"));
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        text.unwrap_or_else(|e| panic!("the profile folder path is not valid UTF-16: {e}"))
    };
    PathBuf::from(path)
}

/// The home folder off Windows (the app ships for Windows only; this keeps the crate building).
#[cfg(not(windows))]
fn profile() -> PathBuf {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if home.is_absolute() => home,
        _ => panic!("HOME is unset or not absolute"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_dir_from_follows_the_rule() {
        let home = Path::new(r"C:\Users\someone");
        assert_eq!(models_dir_from(Some(r"D:\m"), home), PathBuf::from(r"D:\m"));
        assert_eq!(models_dir_from(None, home), home.join("Whisper-models"));
        assert_eq!(models_dir_from(Some(""), home), home.join("Whisper-models"));
    }

    /// The one real-environment test: with no override, the folder is absolute and outside AppData.
    #[test]
    #[serial_test::serial]
    fn models_dir_real_lookup_is_absolute() {
        let saved = std::env::var_os("WHISPER_MODELS");
        std::env::remove_var("WHISPER_MODELS");
        let dir = models_dir();
        if let Some(v) = saved {
            std::env::set_var("WHISPER_MODELS", v);
        }
        assert!(dir.is_absolute(), "{}", dir.display());
        assert!(dir.ends_with("Whisper-models"), "{}", dir.display());
        assert!(
            !dir.to_string_lossy().contains("AppData"),
            "{}",
            dir.display()
        );
    }
}

/// The model-backed suite (`--features model-tests`, run by app-check under locks/model). The
/// models folder must exist; D1-SPEECH and D1-LLM add their model tests here.
#[cfg(all(test, feature = "model-tests"))]
mod model_tests {
    #[test]
    fn models_folder_exists() {
        let dir = super::models_dir();
        assert!(dir.is_dir(), "models folder {} is missing", dir.display());
    }
}
