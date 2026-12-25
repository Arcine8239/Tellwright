//! The in-app model download (1.1) and the browser extension's folder. A download starts only from
//! `models_download_start`, the user's click; its progress is the `models-download` event.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Runtime, State};
use tauri_specta::Event;

use crate::models_download::fetch::Rules;
use crate::models_download::manifest;
use crate::models_download::{
    self as engine, extension, DownloadFail, DownloadState, ModelSet, ModelsDownload, ModelsPlan,
};
use crate::notices::{NoticeCode, NoticeSource};

impl tauri_specta::Event for ModelsDownload {
    const NAME: &'static str = "models-download";
}

/// At most one download runs; this is what it and the commands share.
#[derive(Default)]
pub struct Downloads(Mutex<Current>);

#[derive(Default)]
struct Current {
    running: bool,
    /// The sets asked for and not finished, in the order asked.
    wanted: Vec<ModelSet>,
    /// What `file` holds: asked for, neither done nor paused, and not failed for good.
    keep: Vec<ModelSet>,
    /// Where that is remembered across restarts.
    file: Option<PathBuf>,
    /// Counts the clicks, so a wait for another try can end early.
    clicks: u64,
    /// The pause flag of the run in hand; each run gets its own.
    pause: Arc<AtomicBool>,
    last: ModelsDownload,
}

impl Downloads {
    fn current(&self) -> MutexGuard<'_, Current> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on what is asked for is remembered in `file`; returns what was left there.
    fn remember_in(&self, file: PathBuf) -> Vec<ModelSet> {
        let left: Vec<ModelSet> = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut c = self.current();
        for set in &left {
            if !c.keep.contains(set) {
                c.keep.push(*set);
            }
        }
        c.file = Some(file);
        left
    }

    /// Notes that `set` is wanted; `true` when a worker has to be started.
    fn begin(&self, set: ModelSet) -> bool {
        let mut c = self.current();
        c.clicks += 1;
        if !c.wanted.contains(&set) {
            c.wanted.push(set);
        }
        if !c.keep.contains(&set) {
            c.keep.push(set);
        }
        c.save();
        !std::mem::replace(&mut c.running, true)
    }

    /// The flag for a run over `set` that begins now; `None` when it was paused before it could.
    /// A click leaves an earlier run's flag alone, so what was paused stops.
    fn run_flag(&self, set: ModelSet) -> Option<Arc<AtomicBool>> {
        let mut c = self.current();
        if !c.wanted.contains(&set) {
            return None;
        }
        c.pause = Arc::default();
        Some(c.pause.clone())
    }

    /// After a run over `ran` ended: the set to run next, or `None` and the worker stops. All
    /// failures but a wrong file are remembered for the next start: a wrong one would be fetched
    /// whole again at every start.
    fn after(
        &self,
        ran: ModelSet,
        ended: DownloadState,
        reason: Option<DownloadFail>,
    ) -> Option<ModelSet> {
        let mut c = self.current();
        if ended == DownloadState::Done || reason == Some(DownloadFail::BadFile) {
            c.keep.retain(|set| *set != ran);
            c.save();
        }
        if ended != DownloadState::Paused {
            c.wanted.retain(|set| *set != ran);
        }
        let next = c.wanted.first().copied();
        c.running = next.is_some();
        next
    }

    /// Stops what runs and drops what waits for it: nothing downloads after a pause unasked.
    fn pause(&self) {
        let mut c = self.current();
        c.keep.clear();
        c.save();
        if c.running {
            c.wanted.clear();
            c.pause.store(true, Ordering::SeqCst);
        }
    }

    /// Waits `wait` before another try at `set`, or until the next click; `false` when `set` was
    /// paused meanwhile.
    fn wait_before_retry(&self, set: ModelSet, wait: Duration) -> bool {
        let clicks = self.current().clicks;
        let until = Instant::now() + wait;
        loop {
            {
                let c = self.current();
                if !c.wanted.contains(&set) {
                    return false;
                }
                if c.clicks != clicks || Instant::now() >= until {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn report(&self, at: ModelsDownload) {
        self.current().last = at;
    }

    fn last(&self) -> ModelsDownload {
        self.current().last
    }
}

impl Current {
    fn save(&self) {
        let Some(file) = &self.file else { return };
        let written = serde_json::to_vec(&self.keep)
            .map_err(std::io::Error::from)
            .and_then(|bytes| {
                // The first start of all can be before anything else made the data folder.
                if let Some(folder) = file.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(file, bytes)
            });
        if let Err(e) = written {
            log::warn!("the download won't be remembered after a restart: {e}");
        }
    }
}

/// How long to wait before trying again after the connection failed; a PC that has just started
/// has often no network yet.
fn retry_in(tried: usize) -> Option<Duration> {
    [5, 15, 60, 300].get(tried).map(|s| Duration::from_secs(*s))
}

/// The writing models just arrived: what work mode wants of them loads now.
fn writing_arrived() {
    #[cfg(windows)]
    if let Ok(text) = crate::meeting::models::app_text() {
        text.life.files_arrived();
    }
}

/// What starts by itself once `set` has all arrived: an agent waiting for its program; work
/// mode's writing models, when they were not all there before.
fn arrived<R: Runtime>(app: &AppHandle<R>, set: ModelSet, had_writing: bool) {
    match set {
        ModelSet::Agent => app.state::<crate::agent::AgentState>().choice_changed(app),
        ModelSet::Full if !had_writing => writing_arrived(),
        _ => {}
    }
}

fn work(app: AppHandle, mut set: ModelSet) {
    let downloads = app.state::<Downloads>();
    let (mut tried, mut got) = (0, 0);
    loop {
        let Some(pause) = downloads.run_flag(set) else {
            match downloads.after(set, DownloadState::Paused, None) {
                Some(next) => {
                    set = next;
                    continue;
                }
                None => return,
            }
        };
        let dir = whisper_ai::models::models_dir();
        let mut heard = false;
        let mut tell = |mut at: ModelsDownload| {
            at.set = Some(set);
            downloads.report(at);
            if let Err(e) = at.emit(&app) {
                log::warn!("models-download event: {e}");
            }
            if at.speech_ready && !std::mem::replace(&mut heard, true) {
                // The "didn't load" line from before the files were there.
                crate::notices::clear_matching(
                    &app,
                    NoticeSource::Speech,
                    Some(NoticeCode::ModelLoadFailed),
                );
            }
        };
        let mut had_writing = true;
        let end = match manifest::of(set, &dir) {
            Ok(models) => {
                had_writing = models.iter().filter(|m| !m.speech).all(|m| m.present());
                tauri::async_runtime::block_on(engine::run(
                    &models,
                    &dir,
                    &Rules::for_set(set),
                    &pause,
                    &|at| engine::free_bytes(at).unwrap_or(u64::MAX),
                    &mut tell,
                ))
            }
            Err(e) => {
                log::error!("the built-in {set:?} list: {e:#}");
                let failed = ModelsDownload {
                    state: DownloadState::Failed,
                    reason: Some(DownloadFail::Disk),
                    ..Default::default()
                };
                tell(failed);
                failed
            }
        };
        let mut ended = end.state;
        if end.reason == Some(DownloadFail::Offline) {
            // A connection that got further starts the waits over.
            if end.done_bytes > got {
                (tried, got) = (0, end.done_bytes);
            }
            if let Some(wait) = retry_in(tried) {
                tried += 1;
                if downloads.wait_before_retry(set, wait) {
                    continue;
                }
                ended = DownloadState::Paused;
                tell(ModelsDownload {
                    state: ended,
                    reason: None,
                    ..end
                });
            }
        }
        if ended == DownloadState::Done {
            arrived(&app, set, had_writing);
        }
        match downloads.after(set, ended, end.reason) {
            Some(next) => {
                if next != set {
                    (tried, got) = (0, 0);
                }
                set = next;
            }
            None => return,
        }
    }
}

/// Starts the worker for `set`, or queues it behind the one running.
fn start(app: &AppHandle, set: ModelSet) -> Result<(), String> {
    if !app.state::<Downloads>().begin(set) {
        return Ok(());
    }
    let worker = app.clone();
    std::thread::Builder::new()
        .name("models-download".into())
        .spawn(move || work(worker, set))
        .map(|_| ())
        .map_err(|e| {
            app.state::<Downloads>()
                .after(set, DownloadState::Failed, None);
            e.to_string()
        })
}

/// Whether `dir` is `folder` or inside it, as Windows reads names: by the text, and by where both
/// lead when both are there (`..`, a junction, a short name).
#[cfg(any(test, feature = "desktop-tests"))]
fn within(dir: &std::path::Path, folder: &std::path::Path) -> bool {
    let read = |p: &std::path::Path| {
        std::path::PathBuf::from(p.to_string_lossy().to_lowercase().replace('/', "\\"))
    };
    let led = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    read(dir).starts_with(read(folder))
        || matches!((led(dir), led(folder)), (Some(d), Some(f)) if d.starts_with(&f))
}

/// Whether a test run asks its copy to carry a download on (`WHISPER_TEST_RESUME=1`, for the
/// close-and-reopen step of a screen run). Only with data and models folders of its own, outside
/// this PC's usual two, so those are neither read nor filled.
#[cfg(any(test, feature = "desktop-tests"))]
fn test_resume(
    asked: Option<&str>,
    data: Option<&str>,
    models: Option<&str>,
    this_pcs: [&std::path::Path; 2],
) -> bool {
    let its_own = |dir: Option<&str>| {
        dir.map(std::path::Path::new)
            .is_some_and(|dir| dir.is_absolute() && !this_pcs.iter().any(|real| within(dir, real)))
    };
    asked == Some("1") && its_own(data) && its_own(models)
}

#[cfg(any(test, feature = "desktop-tests"))]
fn test_resume_asked(app: &AppHandle) -> bool {
    let var = |name: &str| std::env::var(name).ok();
    // Where Whisper keeps its data and models on this PC when nothing says otherwise.
    let (Ok(local), Ok(home)) = (app.path().local_data_dir(), app.path().home_dir()) else {
        return false;
    };
    test_resume(
        var("WHISPER_TEST_RESUME").as_deref(),
        var("WHISPER_DATA_DIR").as_deref(),
        var("WHISPER_MODELS").as_deref(),
        [&local.join("Whisper"), &home.join("Whisper-models")],
    )
}

/// No other build has the switch.
#[cfg(not(any(test, feature = "desktop-tests")))]
fn test_resume_asked(_app: &AppHandle) -> bool {
    false
}

/// At startup: a download the user started and neither finished nor paused carries on. Not in a
/// test copy, which downloads nothing by itself unless its run asks. Not `pub`: the bindings test
/// reads every `pub fn` here as a command.
pub(crate) fn resume(app: &AppHandle) {
    if crate::is_test_instance() && !test_resume_asked(app) {
        return;
    }
    // d200's one resolver: a portable copy's own folder, else `WHISPER_DATA_DIR`, else Whisper's.
    let file = crate::store::user_data_dir().join("models-download.json");
    for set in app.state::<Downloads>().remember_in(file) {
        if let Err(e) = start(app, set) {
            log::warn!("models download didn't resume: {e}");
        }
    }
}

/// Sizes, free space, licences and where a download stands. Reads names and sizes only.
#[tauri::command]
#[specta::specta]
pub async fn models_plan(
    downloads: State<'_, Downloads>,
    set: ModelSet,
) -> Result<ModelsPlan, String> {
    let dir = whisper_ai::models::models_dir();
    let models = manifest::of(set, &dir).map_err(|e| format!("{e:#}"))?;
    let mut plan = engine::plan(set, &models, &dir, engine::free_bytes(&dir));
    plan.download = downloads.last();
    let writing =
        whisper_ai::llm::Roles::load().map(|r| r.dictation.need_bytes.max(r.meeting.need_bytes));
    plan.memory_enough = writing.is_ok_and(|need| engine::memory_enough(engine::total_ram(), need));
    Ok(plan)
}

/// Starts or resumes the download of `set`.
#[tauri::command]
#[specta::specta]
pub async fn models_download_start(app: AppHandle, set: ModelSet) -> Result<(), String> {
    start(&app, set)
}

/// Stops after the piece in hand; what came stays for `models_download_start`.
#[tauri::command]
#[specta::specta]
pub async fn models_download_pause(downloads: State<'_, Downloads>) -> Result<(), String> {
    downloads.pause();
    Ok(())
}

/// The folder to load the browser extension from, brought up to date first.
#[tauri::command]
#[specta::specta]
pub async fn meet_extension_dir(app: AppHandle) -> Result<String, String> {
    let folder = extension::ready(&app).map_err(|e| format!("{e:#}"))?;
    // Chrome's folder dialog doesn't take Windows' verbatim prefix.
    let folder = folder.display().to_string();
    Ok(folder
        .strip_prefix(r"\\?\")
        .map_or(folder.clone(), str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn one_download_runs_and_a_later_click_is_not_lost() {
        use DownloadState::{Done, Failed, Paused};
        use ModelSet::{Agent, Full, Speech};
        let d = Downloads::default();
        assert!(d.begin(Speech), "the first starts a worker");
        let pause = d.run_flag(Speech).expect("wanted");
        assert!(!d.begin(Speech), "one at a time");
        d.pause();
        assert!(pause.load(Ordering::SeqCst));
        assert_eq!(d.after(Speech, Paused, None), None);

        assert!(d.begin(Speech), "it had stopped");
        let pause = d.run_flag(Speech).expect("wanted");
        assert!(!pause.load(Ordering::SeqCst), "a new run is not paused");
        d.pause();
        assert!(!d.begin(Speech));
        let next = d.after(Speech, Paused, None);
        assert_eq!(next, Some(Speech), "resumed while it was pausing");
        assert_eq!(d.after(Speech, Done, None), None);

        assert!(d.begin(Full), "finished");
        for set in [Agent, Full, Speech] {
            assert!(!d.begin(set));
        }
        assert_eq!(
            d.after(Full, Done, None),
            Some(Agent),
            "each in the order asked"
        );
        assert_eq!(d.after(Agent, Failed, None), Some(Speech));
        assert_eq!(d.after(Speech, Done, None), None);

        assert!(d.begin(Full), "finished");
        let full = d.run_flag(Full).expect("wanted");
        d.begin(Speech);
        d.pause();
        assert!(!d.begin(Agent));
        // While it unpacks the run looks at no flag; the click must not take the pause back.
        assert!(full.load(Ordering::SeqCst), "the paused run still stops");
        let next = d.after(Full, Paused, None);
        assert_eq!(next, Some(Agent), "a pause drops what was waiting");
        assert!(!d.run_flag(Agent).expect("wanted").load(Ordering::SeqCst));
        d.pause();
        assert!(d.run_flag(Agent).is_none(), "paused before its run began");
        assert_eq!(d.after(Agent, Paused, None), None);

        assert!(d.begin(Full), "finished");
        assert_eq!(d.after(Full, Failed, None), None);
        assert!(d.begin(Full), "a failure can be retried");
    }

    #[test]
    fn what_was_asked_for_is_remembered_until_it_is_done_or_paused() {
        use DownloadFail::{BadFile, Offline, Refused};
        use DownloadState::{Done, Failed};
        use ModelSet::{Agent, Full, Speech};
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("models-download.json");
        let saved =
            || -> Vec<ModelSet> { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
        let d = Downloads::default();
        assert!(d.remember_in(file.clone()).is_empty());
        d.begin(Speech);
        d.begin(Agent);
        assert_eq!(saved(), [Speech, Agent]);
        d.after(Speech, Done, None);
        assert_eq!(saved(), [Agent]);
        d.after(Agent, Failed, Some(Offline));
        assert_eq!(saved(), [Agent], "for the next start");

        let later = Downloads::default();
        assert_eq!(later.remember_in(file.clone()), [Agent]);
        assert!(later.begin(Agent));
        later.begin(Full);
        assert_eq!(later.after(Agent, Failed, Some(BadFile)), Some(Full));
        assert_eq!(saved(), [Full], "a wrong file is not fetched again unasked");
        later.after(Full, Failed, Some(Refused));
        assert_eq!(saved(), [Full], "a busy server costs a question next start");
        assert!(later.begin(Full));
        later.pause();
        assert!(saved().is_empty(), "a paused download stays paused");
    }

    #[test]
    fn a_lost_connection_is_tried_again_and_a_pause_ends_the_waiting() {
        assert_eq!(retry_in(0), Some(Duration::from_secs(5)));
        assert_eq!(retry_in(3), Some(Duration::from_secs(300)));
        assert_eq!(retry_in(4), None);
        let d = Downloads::default();
        d.begin(ModelSet::Speech);
        assert!(d.wait_before_retry(ModelSet::Speech, Duration::ZERO));
        d.pause();
        assert!(!d.wait_before_retry(ModelSet::Speech, Duration::from_secs(60)));
    }

    /// The agent's program has all arrived: the agent is told to look at its choice again, so
    /// one that was waiting for the program starts. No other set tells it.
    #[test]
    fn a_finished_agent_download_tells_the_waiting_agent() {
        let dir = tempfile::tempdir().unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let app = tauri::test::mock_app();
        app.manage(
            crate::agent::AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_keys(Arc::new(crate::agent::key::tests::FakeKeys::default()))
                .with_choice(Arc::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    Err("off")
                })),
        );
        arrived(app.handle(), ModelSet::Speech, true);
        arrived(app.handle(), ModelSet::Full, true);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "not the agent's files");
        arrived(app.handle(), ModelSet::Agent, true);
        assert_eq!(asked.load(Ordering::SeqCst), 1, "the agent was not told");
    }

    #[test]
    fn a_test_copy_resumes_only_when_asked_and_on_its_own_folders() {
        use std::path::Path;
        // A real folder, so a path that only reads differently can be told apart.
        let pc = tempfile::tempdir().unwrap();
        let (data, models) = (pc.path().join("Whisper"), pc.path().join("Whisper-models"));
        for folder in [&data, &models, &pc.path().join("elsewhere")] {
            std::fs::create_dir(folder).unwrap();
        }
        let ask = |asked: Option<&str>, data_: Option<&str>, models_: Option<&str>| {
            test_resume(asked, data_, models_, [&data, &models])
        };
        let (d, m) = (Some(r"C:\t\data"), Some(r"C:\t\models"));
        assert!(ask(Some("1"), d, m), "asked");
        let beside = pc.path().join("Whisper-models-run").display().to_string();
        assert!(ask(Some("1"), d, Some(&beside)), "a folder beside it");

        let real = |p: &Path| p.display().to_string();
        let (real_data, real_models) = (real(&data), real(&models));
        let shouted = real_models.to_uppercase().replace('\\', "/") + "/";
        let inside = real(&models.join("run"));
        let round_about = real(
            &pc.path()
                .join("elsewhere")
                .join("..")
                .join("Whisper-models"),
        );
        for (asked, data, models) in [
            (None, d, m),
            (Some("0"), d, m),
            (Some("1"), None, m),
            (Some("1"), d, None),
            (Some("1"), Some(""), m),
            (Some("1"), d, Some("")),
            (Some("1"), d, Some("models")),
            (Some("1"), d, Some(real_models.as_str())),
            (Some("1"), d, Some(shouted.as_str())),
            (Some("1"), d, Some(inside.as_str())),
            (Some("1"), d, Some(round_about.as_str())),
            (Some("1"), Some(real_data.as_str()), m),
        ] {
            assert!(!ask(asked, data, models), "{asked:?} {data:?} {models:?}");
        }
    }
}
