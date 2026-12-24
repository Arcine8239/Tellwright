//! D1-FLOW: the dictation session controller. One hotkey path: the dictation keybind (or the tray's
//! "dictate") drives [`session::Session`] on its own thread; nothing records dictations.

#[cfg(windows)]
mod app;
#[cfg(windows)]
pub(crate) use app::after_paste_reader_built;
/// d261: the dictation core (Windows only) is not built here, so no reader either.
#[cfg(not(windows))]
pub(crate) fn after_paste_reader_built() -> bool {
    false
}
#[cfg(windows)]
pub(crate) use app::final_pass_on_reader;
pub(crate) mod keybind;
pub(crate) mod learn_queue;
pub mod live_miss;
pub mod pass;
pub mod session;
pub(crate) mod speech_choice;
pub(crate) mod store_view;

use crossbeam_channel::Sender;
use session::Input;

/// The dictation session state, managed from startup by `crate::manage_feature_state`.
#[derive(Default)]
pub struct DictationState {
    /// The overlay is in comment mode: Enter submits the comment for a rewrite.
    pub commenting: std::sync::atomic::AtomicBool,
    /// The controller's input queue, set once the controller starts.
    tx: std::sync::OnceLock<Sender<Input>>,
    /// The last dictated text, for the tray's "Copy last dictation". Memory only: nothing writes
    /// a dictation to disk.
    last: std::sync::Mutex<Option<String>>,
    /// The dictation keybind's registry, once the keybind has started (never in a test instance),
    /// so a settings change re-registers it live (`keybind::change`, t6-20).
    pub(crate) keys: std::sync::Mutex<Option<crate::input::hotkey::Hotkeys>>,
}

impl DictationState {
    /// Hands an input to the session. False before the controller has started.
    pub fn send(&self, input: Input) -> bool {
        match self.tx.get() {
            Some(tx) => tx.send(input).is_ok(),
            None => false,
        }
    }

    pub(crate) fn set_sender(&self, tx: Sender<Input>) {
        let _ = self.tx.set(tx);
    }

    /// The last dictated text, if any this run.
    pub fn last(&self) -> Option<String> {
        self.last.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub(crate) fn remember(&self, text: &str) {
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(text.to_string());
    }
}

/// Starts the dictation controller: the keybind, the tray's "dictate", the work-mode hooks that
/// load the speech model and the text model, and the session thread.
pub fn start(app: &tauri::AppHandle) {
    #[cfg(windows)]
    app::start(app);
    #[cfg(not(windows))]
    let _ = app;
}

/// The kind of the weekly rulesheet job (the `jobs` row key).
pub const RULESHEET_JOB: &str = "rulesheet";
/// How often the rulesheet job runs.
pub const RULESHEET_EVERY: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Runs a weekly session's release when dropped.
struct Release(WeeklySession);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(release) = self.0.take() {
            release();
        }
    }
}

/// What a weekly run holds while it condenses: the model `session` loaded for it, let go by the
/// run's end (the closure), or nothing to let go.
pub type WeeklySession = Option<Box<dyn FnOnce() + Send>>;

/// Registers the weekly job: for each mode, `learn::condense_week` folds the week's comments into
/// the mode's rulesheet. `session` runs once around the whole run, before the first mode (it may
/// load the model the rulesheet runs on, rule 6) and its returned closure after the last (it
/// unloads it), so one run loads the model once, not once per mode (VB M1, models-wire review). Its
/// error ("not now": a meeting or its summary needs the models) skips the run, and the scheduler
/// retries it. `condense` is called once per mode; a failing mode doesn't stop the rest, but the run
/// reports the first failure so the scheduler retries it. No modes: nothing loads.
pub fn register_weekly(
    sched: &crate::sched::Scheduler,
    modes: impl Fn() -> anyhow::Result<Vec<String>> + Send + Sync + 'static,
    session: impl Fn() -> anyhow::Result<WeeklySession> + Send + Sync + 'static,
    condense: impl Fn(&str) -> anyhow::Result<()> + Send + Sync + 'static,
) {
    sched.add(crate::sched::JobSpec {
        kind: RULESHEET_JOB.into(),
        every: RULESHEET_EVERY,
        run: Box::new(move || {
            let modes = modes()?;
            if modes.is_empty() {
                return Ok(());
            }
            // Released when the run ends, a panic included (the scheduler catches it; vc-t6-15w-L4).
            let _release = Release(session()?);
            let mut first_err = None;
            for mode in modes {
                if let Err(e) = condense(&mode) {
                    log::warn!("rulesheet for {mode}: {e:#}");
                    first_err.get_or_insert(e);
                }
            }
            first_err.map_or(Ok(()), Err)
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn send_before_start_is_refused() {
        let s = DictationState::default();
        assert!(!s.send(Input::Hotkey));
        let (tx, rx) = crossbeam_channel::unbounded();
        s.set_sender(tx);
        assert!(s.send(Input::Hotkey));
        assert_eq!(rx.try_recv().unwrap(), Input::Hotkey);
    }

    #[test]
    fn last_dictation_is_kept_in_memory() {
        let s = DictationState::default();
        assert_eq!(s.last(), None);
        s.remember("hello");
        assert_eq!(s.last().as_deref(), Some("hello"));
    }

    /// Handy's pipeline is gone (D1-FLOW): its history table may remain in old databases, but no
    /// code outside the migrations names it, so nothing writes a dictation to it; and none of
    /// Handy's shortcut bindings is registered, so its old transcription keys do nothing.
    #[test]
    fn old_pipeline_gone() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut dirs = vec![src.clone()];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(&dir).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs")
                    || path.starts_with(src.join("store").join("migrations"))
                    || path.ends_with("dictation/mod.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("transcription_history") || text.contains("HistoryManager") {
                    offenders.push(path.display().to_string());
                }
            }
        }
        assert!(offenders.is_empty(), "still writing history: {offenders:?}");
        for (id, _) in crate::settings::get_default_settings().bindings {
            assert!(!crate::shortcut::may_register(&id), "{id} would register");
        }
    }

    #[test]
    fn weekly_job_registered() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::db::Db::open(dir.path(), dir.path()).unwrap();
        // Due now, so one tick runs it.
        db.set_job(&crate::store::db::JobRow {
            kind: RULESHEET_JOB.into(),
            next_run: Some(chrono::Utc::now() - chrono::Duration::minutes(1)),
            last_run: None,
            late: false,
        })
        .unwrap();
        let sched = crate::sched::Scheduler::new(Arc::new(crate::clock::SystemClock), db);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (s, opened) = (seen.clone(), seen.clone());
        register_weekly(
            &sched,
            || Ok(vec!["email".into(), "notes".into()]),
            move || {
                opened.lock().unwrap().push("load".into());
                let closed = opened.clone();
                let release: Box<dyn FnOnce() + Send> =
                    Box::new(move || closed.lock().unwrap().push("unload".into()));
                Ok(Some(release))
            },
            move |m| {
                s.lock().unwrap().push(m.to_string());
                if m == "email" {
                    anyhow::bail!("model down")
                }
                Ok(())
            },
        );
        assert_eq!(sched.kinds(), [RULESHEET_JOB]);
        sched.tick();
        // Every mode was tried, even after one failed, inside one load of the model (VB M1).
        assert_eq!(*seen.lock().unwrap(), ["load", "email", "notes", "unload"]);
    }

    /// A due run the models can't take now (a meeting or its summary) condenses nothing and is
    /// retried; a run with no modes loads nothing.
    fn run_once(
        modes: Vec<String>,
        session: impl Fn() -> anyhow::Result<WeeklySession> + Send + Sync + 'static,
    ) -> (Vec<String>, Option<chrono::DateTime<chrono::Utc>>) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::db::Db::open(dir.path(), dir.path()).unwrap();
        db.set_job(&crate::store::db::JobRow {
            kind: RULESHEET_JOB.into(),
            next_run: Some(chrono::Utc::now() - chrono::Duration::minutes(1)),
            last_run: None,
            late: false,
        })
        .unwrap();
        let sched = crate::sched::Scheduler::new(Arc::new(crate::clock::SystemClock), db.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        register_weekly(
            &sched,
            move || Ok(modes.clone()),
            session,
            move |m| {
                s.lock().unwrap().push(m.to_string());
                Ok(())
            },
        );
        sched.tick();
        let next = db.job(RULESHEET_JOB).unwrap().and_then(|r| r.next_run);
        let seen = seen.lock().unwrap().clone();
        (seen, next)
    }

    #[test]
    fn not_now_skips_the_run_and_retries_soon() {
        let (seen, next) = run_once(vec!["email".into()], || {
            anyhow::bail!("the text models are busy")
        });
        assert!(seen.is_empty(), "nothing condensed: {seen:?}");
        let next = next.unwrap();
        assert!(
            next < chrono::Utc::now() + chrono::Duration::days(1),
            "retried soon, not next week: {next}"
        );
    }

    /// vc-t6-15w-L4: a mode whose condense panics still lets the model go.
    #[test]
    fn a_panicking_run_still_releases() {
        let released = Arc::new(Mutex::new(false));
        let r = released.clone();
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::db::Db::open(dir.path(), dir.path()).unwrap();
        db.set_job(&crate::store::db::JobRow {
            kind: RULESHEET_JOB.into(),
            next_run: Some(chrono::Utc::now() - chrono::Duration::minutes(1)),
            last_run: None,
            late: false,
        })
        .unwrap();
        let sched = crate::sched::Scheduler::new(Arc::new(crate::clock::SystemClock), db);
        register_weekly(
            &sched,
            || Ok(vec!["email".into()]),
            move || {
                let r = r.clone();
                let release: Box<dyn FnOnce() + Send> = Box::new(move || *r.lock().unwrap() = true);
                Ok(Some(release))
            },
            |_| panic!("a condense bug"),
        );
        sched.tick();
        assert!(*released.lock().unwrap(), "the model was let go");
    }

    #[test]
    fn no_modes_loads_nothing() {
        let loads = Arc::new(Mutex::new(0));
        let l = loads.clone();
        let (seen, _) = run_once(Vec::new(), move || {
            *l.lock().unwrap() += 1;
            Ok(None)
        });
        assert!(seen.is_empty());
        assert_eq!(*loads.lock().unwrap(), 0);
    }
}
