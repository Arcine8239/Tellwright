//! Desktop suite for D1-RUNTIME: the real mic, real child processes and the real app's writes.
//! Run with `--features desktop-tests` (scripts/app-check.ps1 does, under locks/desktop).
#![cfg(all(windows, feature = "desktop-tests"))]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use whisper_core::audio::mic::{Mic, SAMPLE_RATE};
use whisper_core::clock::SystemClock;
use whisper_core::supervisor::{self, Supervisor};
use whisper_core::workmode::WorkMode;

/// Opens the real default microphone for half a second, so it never runs unattended (d154): the G4
/// session runs it with `-Include`, and F2 step 1 (the user dictating through the real mic into
/// testtarget) proves the same capture path on the installed build.
#[test]
#[ignore = "user-present: opens the real room microphone"]
fn mic_stream_is_16k_mono() {
    let mic = Mic::start(None).expect("no microphone to test with");
    assert_eq!(mic.format(), (SAMPLE_RATE, 1));
    let rx = mic.frames();
    let mut samples = 0;
    let mut last_t = None;
    while samples < SAMPLE_RATE as usize / 2 {
        let f = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("the mic delivered no audio");
        assert!(last_t.is_none_or(|t| f.t_ms > t), "frame times go forward");
        last_t = Some(f.t_ms);
        samples += f.pcm.len();
    }
    // Half a second of audio is stamped about 500 ms in.
    assert!((400..=600).contains(&last_t.unwrap()), "{last_t:?}");
}

/// Every process whose parent chain leads to us.
fn descendants() -> Vec<(u32, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut all = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            all.push((e.th32ProcessID, e.th32ParentProcessID, name));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut tree = BTreeSet::from([std::process::id()]);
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
    all.into_iter()
        .filter(|(pid, _, _)| *pid != std::process::id() && tree.contains(pid))
        .map(|(pid, _, name)| (pid, name))
        .collect()
}

/// Work mode's activate hook starts a child through the supervisor (as the text model will); its
/// deactivate hook drops the supervisor. Afterwards nothing of ours is left running.
/// shortcut: the webview half (no `msedgewebview2.exe` left) needs D1-WINDOWS's `show`; it is
/// covered there and in D1-FLOW, not here.
#[test]
fn nothing_left_after_off() {
    let wm = WorkMode::new(Arc::new(SystemClock), |_| {});
    let sup: Arc<Mutex<Option<Supervisor>>> = Arc::new(Mutex::new(None));
    let started = Arc::new(Mutex::new(None));
    let (s, st) = (sup.clone(), started.clone());
    wm.on_activate(move || {
        let sv = Supervisor::new().unwrap();
        let mut cmd = Command::new("ping");
        cmd.args(["-t", "127.0.0.1"]).stdout(Stdio::null());
        *st.lock().unwrap() = Some(sv.spawn(cmd).unwrap().id());
        *s.lock().unwrap() = Some(sv);
    });
    let s = sup.clone();
    wm.on_deactivate(move || drop(s.lock().unwrap().take()));

    wm.activate();
    let pid = started.lock().unwrap().unwrap();
    assert!(supervisor::is_running(pid));
    wm.deactivate();

    let t = std::time::Instant::now();
    while supervisor::is_running(pid) && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left: Vec<_> = descendants()
        .into_iter()
        .filter(|(_, name)| {
            let n = name.to_ascii_lowercase();
            n == "ping.exe" || n == "msedgewebview2.exe" || n == "llama-server.exe"
        })
        .collect();
    assert!(left.is_empty(), "still running after off: {left:?}");
}

fn files_under(dir: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files_under(&p));
            } else {
                out.insert(p);
            }
        }
    }
    out
}

/// Handy's default folders, and their MSIX-virtualized copies under any package.
fn legacy_default_dirs() -> Vec<PathBuf> {
    let roaming = PathBuf::from(std::env::var_os("APPDATA").unwrap());
    // The real local AppData: cargo runs under a redirected LOCALAPPDATA in Claude sessions.
    let local = PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
        .join("AppData")
        .join("Local");
    let mut dirs = vec![
        roaming.join("local.whisper.app"),
        local.join("local.whisper.app"),
    ];
    if let Ok(pkgs) = std::fs::read_dir(local.join("Packages")) {
        for p in pkgs.flatten() {
            for kind in ["Local", "Roaming"] {
                dirs.push(
                    p.path()
                        .join("LocalCache")
                        .join(kind)
                        .join("local.whisper.app"),
                );
            }
        }
    }
    dirs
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

/// The built app with its DLLs and resources in `dir` (as tests/startup.rs, but with no portable
/// marker, so the data-folder rule is the one under test).
fn app_copy(dir: &Path) -> PathBuf {
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"),
        &dir.join("resources"),
    );
    let exe = Path::new(env!("CARGO_BIN_EXE_whisper-core"));
    for entry in std::fs::read_dir(exe.parent().unwrap()).unwrap().flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
            std::fs::copy(&p, dir.join(p.file_name().unwrap())).unwrap();
        }
    }
    let copy = dir.join(exe.file_name().unwrap());
    std::fs::copy(exe, &copy).unwrap();
    copy
}

/// Read-only guard: true (and a note) if a Whisper is already running, so a desktop test that
/// starts the real app can step aside instead of touching the user's app (rule 7).
fn another_whisper_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut found = false;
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

/// The real app, started (not portable) with its data and docs folders overridden, writes nothing
/// to Handy's default AppData folders. shortcut: covers startup and idle; a full
/// activate/show/deactivate cycle needs D1-FLOW's keybind path and is re-checked there.
#[test]
fn no_appdata_writes() {
    if another_whisper_running() {
        return;
    }
    let before: BTreeSet<PathBuf> = legacy_default_dirs()
        .iter()
        .flat_map(|d| files_under(d))
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let (data, docs) = (tmp.path().join("data"), tmp.path().join("docs"));
    let mut app = Command::new(app_copy(&tmp.path().join("app")))
        .env("WHISPER_TEST_INSTANCE", "1")
        .env("WHISPER_DATA_DIR", &data)
        .env("WHISPER_DOCS_DIR", &docs)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(8));
    let alive = app.try_wait().unwrap().is_none();
    let _ = app.kill();
    let _ = app.wait();
    assert!(alive, "the app exited during startup");

    let after: BTreeSet<PathBuf> = legacy_default_dirs()
        .iter()
        .flat_map(|d| files_under(d))
        .collect();
    let new: Vec<_> = after.difference(&before).collect();
    assert!(new.is_empty(), "the app wrote to AppData: {new:?}");
    assert!(
        data.join("whisper.db").exists(),
        "the database is not in WHISPER_DATA_DIR"
    );
}
