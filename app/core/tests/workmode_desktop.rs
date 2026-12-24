//! Desktop suite: the test-only work-mode switch (`WHISPER_TEST_WORK_MODE=on`, SM-VERIFY's
//! whole-app memory check). The real app runs as a portable test instance in a temp folder,
//! started and stopped by its own PID (`App`'s drop); it never joins the user's Whisper (rule 7).
//! Work mode loads models but never opens the mic: only a dictation does.
//! Run with `--features desktop-tests` (scripts/app-check.ps1 does, under locks/desktop).
#![cfg(all(windows, feature = "desktop-tests"))]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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

/// The built app, its DLLs and resources in `dir`, in portable mode (as tests/startup.rs): its
/// settings, database and log stay in `dir\Data`.
fn portable_copy(dir: &Path) -> PathBuf {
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

/// Starts the copy as a test instance with its own models and docs folders.
fn start(dir: &Path, models: &Path, work_mode: Option<&str>) -> App {
    let exe = portable_copy(dir);
    let docs = dir.join("docs");
    let mut cmd = Command::new(exe);
    cmd.env("WHISPER_TEST_INSTANCE", "1")
        .env("WHISPER_MODELS", models)
        .env("WHISPER_DOCS_DIR", &docs)
        .env_remove("WHISPER_TEST_WORK_MODE");
    if let Some(v) = work_mode {
        cmd.env("WHISPER_TEST_WORK_MODE", v);
    }
    App(cmd.spawn().unwrap())
}

fn log_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("Data").join("logs").join("whisper.log")).unwrap_or_default()
}

/// Waits up to `limit` for every one of `lines` to be in the app's log; returns the log.
fn wait_for_log(app: &mut App, dir: &Path, lines: &[&str], limit: Duration) -> String {
    let until = Instant::now() + limit;
    loop {
        let log = log_text(dir);
        if lines.iter().all(|l| log.contains(l)) || Instant::now() >= until {
            return log;
        }
        assert!(
            app.0.try_wait().unwrap().is_none(),
            "the app exited; its log:\n{log}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Without the switch nothing turns work mode on; with it, startup goes through work mode's own
/// activate. With an empty models folder the speech model can't load, so it ends at Off with the
/// reason: the path is exercised without loading a model (no locks/model needed).
#[test]
fn work_mode_switch_runs_activate_only_when_set() {
    if common::another_whisper_running() {
        return;
    }
    let models = tempfile::tempdir().unwrap();

    let off = tempfile::tempdir().unwrap();
    let mut app = start(off.path(), models.path(), None);
    std::thread::sleep(Duration::from_secs(8));
    assert!(
        app.0.try_wait().unwrap().is_none(),
        "the app exited during startup"
    );
    let log = log_text(off.path());
    assert!(
        !log.contains("desktop test: work mode"),
        "work mode was switched without WHISPER_TEST_WORK_MODE; the log:\n{log}"
    );
    drop(app);

    let on = tempfile::tempdir().unwrap();
    let mut app = start(on.path(), models.path(), Some("on"));
    // Loading, then the failure's reason (the work-mode state ends at Off).
    let want = [
        "desktop test: work mode Loading",
        "desktop test: work mode did not turn on",
    ];
    let log = wait_for_log(&mut app, on.path(), &want, Duration::from_secs(30));
    for line in want {
        assert!(log.contains(line), "no {line:?} in the log:\n{log}");
    }
    assert!(
        app.0.try_wait().unwrap().is_none(),
        "the app exited after a failed work-mode start"
    );
}

/// With the real models, the switch turns work mode on and the dictation text model's
/// llama-server runs under the app. Loads E2B: run it only under locks/model, with
/// `--ignored` (SM-VERIFY). `WHISPER_MODELS` is taken from the environment, else the default
/// `%USERPROFILE%\Whisper-models`.
#[test]
#[ignore = "loads the speech and dictation models: run under locks/model"]
fn work_mode_switch_turns_work_mode_on_with_models() {
    if common::another_whisper_running() {
        return;
    }
    let models = std::env::var_os("WHISPER_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap()).join("Whisper-models")
        });
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path(), &models, Some("on"));
    let log = wait_for_log(
        &mut app,
        dir.path(),
        &["desktop test: work mode On"],
        Duration::from_secs(180),
    );
    assert!(
        log.contains("desktop test: work mode On"),
        "work mode did not reach On; the log:\n{log}"
    );
    // The dictation model starts on its own thread after On; give it its load time.
    let until = Instant::now() + Duration::from_secs(120);
    while common::descendants_named(app.0.id(), "llama-server.exe") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_secs(1));
    }
    assert_eq!(
        common::descendants_named(app.0.id(), "llama-server.exe"),
        1,
        "no dictation llama-server under the app; the log:\n{}",
        log_text(dir.path())
    );
}
