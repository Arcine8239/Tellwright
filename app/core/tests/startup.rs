//! Desktop suite: launches the real app. `tauri::test`'s mock runtime reports every window as
//! visible, so visibility can only be checked on a real process.
//! Run with `--features desktop-tests` (scripts/app-check.ps1 does, under locks/desktop).
#![cfg(all(windows, feature = "desktop-tests"))]

mod common;

use std::path::Path;
use std::process::{Child, Command};
use std::time::Duration;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Search {
    pid: u32,
    /// Class and title of each top-level window the app owns that a user could see.
    visible: Vec<String>,
    /// Invisible message-only helpers that report WS_VISIBLE, listed for the record.
    helpers: Vec<String>,
    /// Titles of every top-level window the app owns, shown or hidden.
    titles: Vec<String>,
}

unsafe extern "system" fn count_visible(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = &mut *(lparam.0 as *mut Search);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == search.pid {
        let mut title = [0u16; 128];
        let t = GetWindowTextW(hwnd, &mut title) as usize;
        search.titles.push(String::from_utf16_lossy(&title[..t]));
    }
    if pid == search.pid && IsWindowVisible(hwnd).as_bool() {
        let (mut class, mut title) = ([0u16; 128], [0u16; 128]);
        let c = GetClassNameW(hwnd, &mut class) as usize;
        let t = GetWindowTextW(hwnd, &mut title) as usize;
        let class = String::from_utf16_lossy(&class[..c]);
        let name = format!("{class} {:?}", String::from_utf16_lossy(&title[..t]));
        // Layered, transparent 16x16 windows that only receive messages: the single-instance
        // plugin's ("<identifier>-sic") and tao's event loop target. Nothing a user can see.
        if class.ends_with("-sic") || class == "Tao Thread Event Target" {
            search.helpers.push(name);
        } else {
            search.visible.push(name);
        }
    }
    true.into()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Rule 7 (VB carry): a test instance never registers the global dictation keybind. Its log (the
/// portable copy's `Data/logs/whisper.log`) says it skipped it, and never that the keybind "is not
/// available", the line a registration attempt leaves when the user's own Whisper holds the key.
/// Nor does it install the shortcut module's keyboard hook: "whisper-keys shortcuts initialized"
/// never appears. (That module starts only when the UI asks, and no window is built at startup, so
/// its own skip line isn't required here.)
fn assert_no_global_keybind(dir: &Path) {
    let path = dir.join("Data").join("logs").join("whisper.log");
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        log.contains("test instance: global keybind not registered"),
        "no keybind skip line in {}",
        path.display()
    );
    let tried: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("keybind") && l.contains("not available"))
        .collect();
    assert!(
        tried.is_empty(),
        "a test instance tried the keybind: {tried:?}"
    );
    assert!(
        !log.contains("whisper-keys shortcuts initialized"),
        "a test instance installed the shortcut module's keyboard hook"
    );
}

/// Copies the built app, its DLLs and its resources into a temp folder in portable mode, so the
/// run keeps its settings there and never touches the user's own app data.
fn portable_copy(dir: &Path) -> std::path::PathBuf {
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"),
        &dir.join("resources"),
    );
    let exe = Path::new(env!("CARGO_BIN_EXE_whisper-core"));
    for entry in std::fs::read_dir(exe.parent().unwrap()).unwrap().flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        {
            std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
        }
    }
    let copy = dir.join(exe.file_name().unwrap());
    std::fs::copy(exe, &copy).unwrap();
    std::fs::write(dir.join("portable"), "Whisper Portable Mode").unwrap();
    common::seed_past_first_run(dir);
    copy
}

#[test]
fn starts_with_no_visible_window() {
    let dir = tempfile::tempdir().unwrap();
    let exe = portable_copy(dir.path());
    if common::another_whisper_running() {
        return;
    }
    // A test instance never joins (and raises) the user's running Whisper (rule 7).
    let mut app = App(Command::new(exe)
        .env("WHISPER_TEST_INSTANCE", "1")
        .spawn()
        .unwrap());
    std::thread::sleep(Duration::from_secs(8));

    assert!(
        app.0.try_wait().unwrap().is_none(),
        "the app exited during startup"
    );
    let mut search = Search {
        pid: app.0.id(),
        visible: Vec::new(),
        helpers: Vec::new(),
        titles: Vec::new(),
    };
    unsafe {
        EnumWindows(
            Some(count_visible),
            LPARAM(&mut search as *mut Search as isize),
        )
    }
    .unwrap();
    assert!(
        search.visible.is_empty(),
        "the app showed windows at startup: {:?} (helpers ignored: {:?})",
        search.visible,
        search.helpers
    );

    // No window is built at startup, not even hidden (D1-WINDOWS): no webview runs until one is shown.
    // Every window of tauri.conf.json by its title, and the old "Recording" overlay (t6-vf-149).
    for title in [
        "Tellwright",
        "Recording",
        "Tellwright overlay",
        "Tellwright notepad",
        "Tellwright HUD",
        "Tellwright agent",
    ] {
        assert!(
            !search.titles.iter().any(|t| t == title),
            "a {title:?} window was built at startup; the app's windows: {:?}",
            search.titles
        );
    }
    assert_no_global_keybind(dir.path());
}

/// Planner #40: the app starts with an empty models folder (nothing fetched yet), both as shipped
/// (the sherpa-onnx DLLs beside the exe) and without them (sherpa-onnx-c-api.dll is delay-loaded,
/// so a missing copy only fails speech, never the start). Launched as a portable test instance and
/// stopped by its own PID (`App`'s drop); work mode stays off, so no mic is opened (rule 7).
#[test]
fn app_starts_without_models() {
    if common::another_whisper_running() {
        return;
    }
    for with_dlls in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let exe = portable_copy(dir.path());
        for dll in [
            "onnxruntime.dll",
            "onnxruntime_providers_shared.dll",
            "sherpa-onnx-c-api.dll",
        ] {
            let path = dir.path().join(dll);
            if with_dlls {
                assert!(path.is_file(), "{dll} is not beside the built exe");
            } else {
                std::fs::remove_file(&path).unwrap();
            }
        }
        let models = tempfile::tempdir().unwrap();
        let mut app = App(Command::new(exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            .env("WHISPER_MODELS", models.path())
            .spawn()
            .unwrap());
        std::thread::sleep(Duration::from_secs(8));
        assert!(
            app.0.try_wait().unwrap().is_none(),
            "the app exited at startup with an empty models folder (sherpa DLLs present: {with_dlls})"
        );
        assert_no_global_keybind(dir.path());
    }
}
