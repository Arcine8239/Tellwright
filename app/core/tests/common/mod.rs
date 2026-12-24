//! Helpers shared by the desktop suites (`mod common;` in each `tests/*.rs` that needs them).
//! Rule 7: they act only on the repo's testtarget and the app under test, never on another app.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Marks the portable copy in `dir` as past first run. With no settings file the app shows its
/// first-run window at launch (d212), so a suite that tests a set-up app writes one first. The
/// other settings take their defaults, start-hidden among them.
pub fn seed_past_first_run(dir: &Path) {
    let data = dir.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("settings_store.json"),
        r#"{"settings":{"onboarding_completed":true}}"#,
    )
    .unwrap();
}

/// `<target>/debug/testtarget.exe`: the first folder above the running test binary that has it.
/// The binary runs from `debug/deps`, or from `debug/build/<crate>/out` with a shared
/// `CARGO_TARGET_DIR`, so a fixed `parent().parent()` misses it.
pub fn testtarget_exe() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .map(|a| a.join("testtarget.exe"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("build testtarget first (none above {})", me.display()))
}

/// Asks Windows to bring a test window to the front. Nothing else: no key injection and no input
/// attachment, which would touch whatever app is in front (rule 7). False when Windows refuses;
/// the caller then skips its test with a message.
#[cfg(windows)]
pub fn bring_to_front(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
    // SAFETY: window calls on a handle the test owns.
    unsafe {
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
        }
        for _ in 0..10 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }
}

/// Read-only: true (with a note) if a Whisper is already running, so a test that starts the app
/// steps aside instead of touching the user's app (rule 7).
#[cfg(windows)]
pub fn another_whisper_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut found = false;
    // SAFETY: a process snapshot read and closed here.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            if name == "whisper.exe" || name == "whisper-core.exe" {
                found = true;
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    if found {
        eprintln!(
            "skipped: a Whisper is already running; this test starts the app and must not touch it"
        );
    }
    found
}

/// Names of the processes whose parent chain leads to `root` (the app under test).
#[cfg(windows)]
pub fn descendants_named(root: u32, name: &str) -> usize {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut all = Vec::new();
    // SAFETY: a process snapshot read and closed here.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            all.push((
                e.th32ProcessID,
                e.th32ParentProcessID,
                String::from_utf16_lossy(&e.szExeFile[..len]),
            ));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut tree = std::collections::BTreeSet::from([root]);
    loop {
        let before = tree.len();
        for (pid, parent, _) in &all {
            if tree.contains(parent) {
                tree.insert(*pid);
            }
        }
        if tree.len() == before {
            break;
        }
    }
    all.iter()
        .filter(|(pid, _, n)| *pid != root && tree.contains(pid) && n.eq_ignore_ascii_case(name))
        .count()
}
