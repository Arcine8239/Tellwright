//! The work-mode state machine (off, loading, on) and the 30-minute idle timer.

use crate::ipc::dictation::OverlayEvent;
use chrono::{DateTime, Utc};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use whisper_ai::clock::Clock;

/// Work mode's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WmState {
    #[default]
    Off,
    Loading,
    On,
}

/// How long work mode stays on with no activity.
pub const IDLE: chrono::Duration = chrono::Duration::minutes(30);

type Hook = Arc<dyn Fn() + Send + Sync>;
/// An activate step that can fail (loading a model).
type Step = Arc<dyn Fn() -> anyhow::Result<()> + Send + Sync>;
type Listener = Arc<dyn Fn(WmState, Cause) + Send + Sync>;

/// Why work mode changed state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Cause {
    /// The user (prompt, tray, settings). A manual off wins over holds.
    Manual,
    /// The idle timer.
    Idle,
    /// Not a change: the state as it is when a listener registers, so it starts in step.
    Startup,
}

struct Inner {
    clock: Arc<dyn Clock>,
    emit: Box<dyn Fn(OverlayEvent) + Send + Sync>,
    state: Mutex<WmState>,
    last_touch: Mutex<DateTime<Utc>>,
    on_activate: Mutex<Vec<Step>>,
    /// Why the last activate failed; cleared by the next one that succeeds.
    last_error: Mutex<Option<String>>,
    on_deactivate: Mutex<Vec<Hook>>,
    on_change: Mutex<Vec<Listener>>,
    /// Serialises activate and deactivate, so hooks never interleave.
    switching: Mutex<()>,
    /// The user asked to stop the load under way ("Stop loading"). Set and decided on only under
    /// `state`'s lock, so a stop either lands while Loading and is seen, or finds work mode On.
    stop_loading: std::sync::atomic::AtomicBool,
    /// Reasons holding work mode on (`hold`), each with how many holds it has.
    holds: Mutex<std::collections::HashMap<&'static str, usize>>,
    /// How long work mode stays on with no activity; `None` is never (the user's setting).
    idle: Mutex<Option<chrono::Duration>>,
}

/// Work mode. Cheap to clone; every clone shares one state.
#[derive(Clone)]
pub struct WorkMode(Arc<Inner>);

impl WorkMode {
    pub fn new(clock: Arc<dyn Clock>, emit: impl Fn(OverlayEvent) + Send + Sync + 'static) -> Self {
        let now = clock.now();
        WorkMode(Arc::new(Inner {
            clock,
            emit: Box::new(emit),
            state: Mutex::new(WmState::Off),
            last_touch: Mutex::new(now),
            on_activate: Mutex::new(Vec::new()),
            last_error: Mutex::new(None),
            on_deactivate: Mutex::new(Vec::new()),
            on_change: Mutex::new(Vec::new()),
            switching: Mutex::new(()),
            stop_loading: std::sync::atomic::AtomicBool::new(false),
            holds: Mutex::new(std::collections::HashMap::new()),
            idle: Mutex::new(Some(IDLE)),
        }))
    }

    pub fn state(&self) -> WmState {
        *lock(&self.0.state)
    }

    /// Sets the state and tells every change listener (holds or not).
    fn set(&self, s: WmState, cause: Cause) {
        *lock(&self.0.state) = s;
        self.tell(s, cause);
    }

    /// Tells every change listener that the state is now `s`.
    fn tell(&self, s: WmState, cause: Cause) {
        let listeners = lock(&self.0.on_change).clone();
        for l in listeners {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l(s, cause))).is_err() {
                log::error!("work mode: a change listener panicked; carrying on");
            }
        }
    }

    /// Calls `f(state, cause)` on every change: Loading and On when work mode turns on, Off when
    /// it turns off (a manual off too, even while held). It is called once at once with the
    /// current state and `Cause::Startup`. Runs on the switching thread: keep it quick.
    ///
    /// Listeners and hooks run while a switch holds the switching lock: they must not call
    /// `activate`, `deactivate` or `check_idle` (that would deadlock). `hold` and `release` are
    /// fine: an On resumes a meeting's queued summary, which holds work mode (t7-3-vb-xbranch).
    pub fn on_change(&self, f: impl Fn(WmState, Cause) + Send + Sync + 'static) {
        let f: Listener = Arc::new(f);
        // Under the switching lock, so no transition falls between the first call and the
        // registration (VC L-a).
        let _switching = lock(&self.0.switching);
        f(self.state(), Cause::Startup);
        lock(&self.0.on_change).push(f);
    }

    pub fn request(&self, feature: &str) {
        match self.state() {
            WmState::Off => (self.0.emit)(OverlayEvent::WorkPrompt {
                feature: feature.to_string(),
            }),
            WmState::Loading | WmState::On => self.touch(),
        }
    }

    pub fn answer_work_prompt(&self, yes: bool) {
        if yes {
            self.activate();
        } else {
            (self.0.emit)(OverlayEvent::Hide);
        }
    }

    pub fn activate(&self) {
        let _switching = lock(&self.0.switching);
        if self.state() != WmState::Off {
            return;
        }
        // A stop is for one load only (it is asked only while Loading, never Off).
        self.0.stop_loading.store(false, Ordering::Release);
        self.set(WmState::Loading, Cause::Manual);
        self.touch();
        // Hooks are cloned out so a hook may call back into work mode (read state, touch).
        let steps = lock(&self.0.on_activate).clone();
        let mut failed = None;
        for step in &steps {
            // "Stop loading": the step that was running has returned; no later step starts.
            if self.0.stop_loading.load(Ordering::Acquire) {
                break;
            }
            let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| step())) {
                Ok(r) => r,
                Err(_) => Err(anyhow::anyhow!("a start-up step crashed")),
            };
            if let Err(e) = r {
                log::error!("work mode: couldn't turn on: {e:#}");
                failed = Some(format!("{e:#}"));
                break;
            }
        }
        // Whether a stop came, and the On if none did, are decided under the state lock: a stop
        // lands either before this (and is seen here) or after it (finds On and waits as before).
        let stopped = {
            let mut state = lock(&self.0.state);
            let stopped = self.0.stop_loading.swap(false, Ordering::AcqRel);
            if failed.is_none() && !stopped {
                *state = WmState::On;
            }
            stopped
        };
        match failed {
            None if !stopped => {
                *lock(&self.0.last_error) = None;
                self.tell(WmState::On, Cause::Manual);
            }
            // The user's "Stop loading" ends at Off the same way, and is not a failure.
            None => {
                *lock(&self.0.last_error) = None;
                self.deactivate_locked(Cause::Manual);
            }
            // A failed load ends at Off, not On (t9-vf-82): what did start is stopped again, and
            // the reason is kept for the UI ("Couldn't turn on work mode").
            Some(e) => {
                *lock(&self.0.last_error) = Some(e);
                self.deactivate_locked(Cause::Manual);
            }
        }
    }

    /// Why the last attempt to turn work mode on failed, if it did.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.0.last_error).clone()
    }

    /// Turns work mode off. A user's own off (tray, settings) overrides holds (lead's ruling).
    ///
    /// While Loading ("Stop loading") it returns at once, never waiting for the load (VB batch 5,
    /// group 3 Low): the step that is running finishes, no later step starts, and the load ends
    /// at Off as a failed one does, what had started stopped again by the deactivate hooks.
    pub fn deactivate(&self) {
        {
            let state = lock(&self.0.state);
            if *state == WmState::Loading {
                self.0.stop_loading.store(true, Ordering::Release);
                return;
            }
        }
        let _switching = lock(&self.0.switching);
        self.deactivate_locked(Cause::Manual);
    }

    /// The deactivate steps; the caller holds `switching`.
    fn deactivate_locked(&self, cause: Cause) {
        if self.state() == WmState::Off {
            return;
        }
        self.set(WmState::Off, cause);
        let hooks = lock(&self.0.on_deactivate).clone();
        run_hooks("deactivate", &hooks);
    }

    pub fn touch(&self) {
        *lock(&self.0.last_touch) = self.0.clock.now();
    }

    /// Keeps work mode from turning off when idle (a running meeting). Holds are counted per
    /// reason: each needs its own `release` (t7-3-vb-xbranch: a meeting's recording and its
    /// summary overlap).
    pub fn hold(&self, reason: &'static str) {
        // Never waits for a switch (t7-3-vb-xbranch): a meeting starts on the main thread, which a
        // switch may wait for. One landing while idle turns work mode off ends off, and holds it on
        // once it is back on, as one taken just after would.
        *lock(&self.0.holds).entry(reason).or_insert(0) += 1;
    }

    /// Releases one hold. The idle time starts again from now (VB M4: a long meeting ending must
    /// not turn work mode off at the next tick). Releasing more than was held is harmless.
    pub fn release(&self, reason: &'static str) {
        let released = {
            let mut holds = lock(&self.0.holds);
            match holds.get(reason).map(|n| n - 1) {
                None => false,
                Some(0) => holds.remove(reason).is_some(),
                Some(left) => holds.insert(reason, left).is_some(),
            }
        };
        if released {
            self.touch();
        }
    }

    /// The idle time-out: `None` keeps work mode on until the user turns it off.
    pub fn set_idle(&self, after: Option<chrono::Duration>) {
        *lock(&self.0.idle) = after;
    }

    pub fn idle(&self) -> Option<chrono::Duration> {
        *lock(&self.0.idle)
    }

    /// When the idle timer will turn work mode off, if it is on, unheld and has a time-out.
    pub fn off_at(&self) -> Option<DateTime<Utc>> {
        if self.state() != WmState::On || !lock(&self.0.holds).is_empty() {
            return None;
        }
        Some(*lock(&self.0.last_touch) + self.idle()?)
    }

    /// Turns work mode off if it has been idle past the time-out. The holds and the idle time are
    /// read under the switching lock (VB M5); a hold that lands after that read ends off, and keeps
    /// work mode on once it is back on (t7-3-vb-xbranch: `hold` never waits).
    pub fn check_idle(&self) {
        let _switching = lock(&self.0.switching);
        if !lock(&self.0.holds).is_empty() {
            return;
        }
        let Some(limit) = self.idle() else { return };
        let idle = self.0.clock.now() - *lock(&self.0.last_touch);
        if self.state() == WmState::On && idle >= limit {
            self.deactivate_locked(Cause::Idle);
        }
    }

    pub fn on_activate(&self, f: impl Fn() + Send + Sync + 'static) {
        lock(&self.0.on_activate).push(Arc::new(move || {
            f();
            Ok(())
        }));
    }

    /// An activate step that can fail, such as loading a model. If any step fails (or panics),
    /// the steps after it don't run, the deactivate hooks clean up, work mode ends at Off, and
    /// `last_error` says why.
    pub fn on_activate_fallible(&self, f: impl Fn() -> anyhow::Result<()> + Send + Sync + 'static) {
        lock(&self.0.on_activate).push(Arc::new(f));
    }

    pub fn on_deactivate(&self, f: impl Fn() + Send + Sync + 'static) {
        lock(&self.0.on_deactivate).push(Arc::new(f));
    }
}

/// Runs a work-mode switch on its own thread and returns at once: activate hooks load models, so
/// a command or menu handler must never wait on them (VB M1).
pub fn off_thread(
    wm: &WorkMode,
    f: impl FnOnce(&WorkMode) + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let wm = wm.clone();
    match std::thread::Builder::new()
        .name("work-mode-switch".into())
        .spawn(move || f(&wm))
    {
        Ok(h) => Some(h),
        Err(e) => {
            // Logged, not a panic: callers include the tray's menu handler (VC L-e).
            log::error!("work mode: couldn't start the switch thread: {e}");
            None
        }
    }
}

/// One minute's tick while work mode is on: the idle check, then the scheduler only if work mode is
/// still on after it (VB M2: no job runs once idle has turned work mode off).
pub fn ticker_step(wm: &WorkMode, tick: impl FnOnce()) {
    if wm.state() != WmState::On {
        return;
    }
    wm.check_idle();
    if wm.state() == WmState::On {
        tick();
    }
}

/// Locks a mutex, recovering it if a panic poisoned it: work mode's state stays usable (VB M3).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| {
        log::warn!("work mode: recovering a lock poisoned by a panic");
        p.into_inner()
    })
}

/// Runs each hook; one that panics is logged and the rest still run (VB M3).
fn run_hooks(which: &str, hooks: &[Hook]) {
    for h in hooks {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h())).is_err() {
            log::error!("work mode: an {which} hook panicked; carrying on");
        }
    }
}

/// What the models page reads (`models_info`): whether the speech model is loaded. D1-FLOW sets it
/// as it starts and stops the models. The writer's processes (vc-hunt-L5) and the memory they
/// need (vc-llm-budget-L1) are read from the text model servers running when asked.
#[derive(Default)]
pub struct ModelsStatus {
    speech: std::sync::atomic::AtomicBool,
}

impl ModelsStatus {
    pub fn speech_loaded(&self) -> bool {
        self.speech.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn set_speech_loaded(&self, on: bool) {
        self.speech.store(on, std::sync::atomic::Ordering::Release);
    }

    /// Working-set memory of Whisper's own process (speech runs in it) plus the writers' (each text
    /// model server running, by process id).
    pub fn used_bytes(&self, writers: &[u32]) -> Option<u64> {
        let ours = working_set(std::process::id())?;
        let writers: u64 = writers
            .iter()
            .map(|&pid| working_set(pid).unwrap_or(0))
            .sum();
        Some(ours + writers)
    }
}

/// A process's working set in bytes.
#[cfg(windows)]
fn working_set(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is closed before returning; the counters struct is sized for the call.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut c = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(h, &mut c, c.cb).is_ok();
        let _ = CloseHandle(h);
        ok.then_some(c.WorkingSetSize as u64)
    }
}

#[cfg(not(windows))]
fn working_set(_pid: u32) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use chrono::{DateTime, Duration, Utc};
    use std::sync::Mutex;

    fn setup() -> (WorkMode, Arc<TestClock>, Arc<Mutex<Vec<OverlayEvent>>>) {
        let clock = Arc::new(TestClock::new(DateTime::<Utc>::UNIX_EPOCH));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let s = sent.clone();
        let wm = WorkMode::new(clock.clone(), move |e| s.lock().unwrap().push(e));
        (wm, clock, sent)
    }

    #[test]
    fn workmode_transitions() {
        let (wm, _clock, sent) = setup();
        assert_eq!(wm.state(), WmState::Off);

        wm.request("dictation");
        assert_eq!(
            sent.lock().unwrap().as_slice(),
            [OverlayEvent::WorkPrompt {
                feature: "dictation".into()
            }]
        );
        assert_eq!(wm.state(), WmState::Off);

        let seen = Arc::new(Mutex::new(None));
        let (w, s) = (wm.clone(), seen.clone());
        wm.on_activate(move || *s.lock().unwrap() = Some(w.state()));
        let stopped = Arc::new(Mutex::new(false));
        let st = stopped.clone();
        wm.on_deactivate(move || *st.lock().unwrap() = true);

        wm.activate();
        assert_eq!(*seen.lock().unwrap(), Some(WmState::Loading));
        assert_eq!(wm.state(), WmState::On);

        wm.deactivate();
        assert_eq!(wm.state(), WmState::Off);
        assert!(*stopped.lock().unwrap());
    }

    #[test]
    fn idle_turns_off_after_30_min() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        wm.activate();

        clock.set(t0 + Duration::minutes(29));
        wm.touch();
        clock.set(t0 + Duration::minutes(58));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "a touch at 29 min keeps it on");

        clock.set(t0 + Duration::minutes(59));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::Off);
    }

    #[test]
    fn work_prompt_yes_and_no() {
        let (wm, _clock, sent) = setup();
        wm.request("dictation");
        wm.answer_work_prompt(false);
        assert_eq!(wm.state(), WmState::Off);
        assert_eq!(sent.lock().unwrap().last(), Some(&OverlayEvent::Hide));

        wm.request("dictation");
        wm.answer_work_prompt(true);
        assert_eq!(wm.state(), WmState::On);
    }

    #[test]
    fn request_while_on_counts_as_activity() {
        let (wm, clock, sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        wm.activate();
        clock.set(t0 + Duration::minutes(20));
        wm.request("dictation");
        clock.set(t0 + Duration::minutes(45));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On);
        assert!(sent.lock().unwrap().is_empty(), "no prompt while on");
    }

    /// A meeting holds work mode on: idle never turns it off while any hold is held. Holds are
    /// per reason, and each hold needs its own release (t7-3-vb-xbranch); releasing more than was
    /// held is harmless.
    #[test]
    fn hold_keeps_work_mode_on() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        wm.activate();
        wm.hold("meeting");
        wm.hold("meeting");
        wm.hold("agent");
        clock.set(t0 + Duration::hours(3));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "held");

        wm.release("meeting");
        wm.release("meeting");
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "still held by agent");

        wm.release("agent");
        wm.release("agent");
        wm.check_idle();
        assert_eq!(
            wm.state(),
            WmState::On,
            "the last release restarts the idle clock"
        );
        clock.set(t0 + Duration::hours(3) + IDLE);
        wm.check_idle();
        assert_eq!(
            wm.state(),
            WmState::Off,
            "idle for the full time-out after release"
        );
    }

    #[test]
    fn models_status_counts_every_writer() {
        let s = ModelsStatus::default();
        let ours = s.used_bytes(&[]).expect("our own working set");
        // Our own process stands in for two text model servers: counted three times in all.
        let pid = std::process::id();
        assert!(
            s.used_bytes(&[pid, pid])
                .is_some_and(|b| b >= ours * 2 + ours / 2),
            "both servers count"
        );
    }

    #[test]
    fn off_at_follows_activity_and_settings() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        assert_eq!(wm.off_at(), None, "off");
        wm.activate();
        assert_eq!(wm.off_at(), Some(t0 + IDLE));
        clock.set(t0 + Duration::minutes(10));
        wm.touch();
        assert_eq!(wm.off_at(), Some(t0 + Duration::minutes(10) + IDLE));
        wm.hold("meeting");
        assert_eq!(wm.off_at(), None, "held");
        wm.release("meeting");
        wm.set_idle(None);
        assert_eq!(wm.off_at(), None, "never");
    }

    #[test]
    fn idle_setting_is_honoured() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        wm.set_idle(Some(Duration::minutes(15)));
        wm.activate();
        clock.set(t0 + Duration::minutes(15));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::Off, "15 min setting");

        wm.set_idle(None);
        wm.activate();
        clock.set(t0 + Duration::days(2));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "never");
    }

    #[test]
    fn release_restarts_the_idle_clock() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        wm.activate();
        wm.hold("meeting");
        clock.set(t0 + Duration::hours(3));
        wm.release("meeting");
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "a meeting just ended: not idle");
        clock.set(t0 + Duration::hours(3) + IDLE);
        wm.check_idle();
        assert_eq!(wm.state(), WmState::Off);
    }

    #[test]
    fn a_panicking_hook_leaves_work_mode_usable() {
        let (wm, _clock, _sent) = setup();
        let crash = Arc::new(Mutex::new(true));
        let c = crash.clone();
        wm.on_activate(move || {
            if *c.lock().unwrap() {
                panic!("model failed to start")
            }
        });
        wm.activate();
        assert_eq!(
            wm.state(),
            WmState::Off,
            "a crash ends at Off, not stuck in Loading"
        );
        assert!(wm.last_error().is_some());
        *crash.lock().unwrap() = false;
        wm.activate();
        assert_eq!(
            wm.state(),
            WmState::On,
            "switching still works after the panic"
        );
        assert_eq!(wm.last_error(), None);
    }

    /// t9-vf-82: a model that fails to load ends work mode at Off, with the reason, and what had
    /// started is cleaned up.
    #[test]
    fn a_failed_load_ends_at_off_with_the_reason() {
        let (wm, _clock, _sent) = setup();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        wm.on_change(move |s, c| h.lock().unwrap().push((s, c)));
        let cleaned = Arc::new(Mutex::new(false));
        let cl = cleaned.clone();
        wm.on_deactivate(move || *cl.lock().unwrap() = true);
        let later = Arc::new(Mutex::new(false));
        wm.on_activate_fallible(|| anyhow::bail!("the writer model is missing"));
        let l = later.clone();
        wm.on_activate(move || *l.lock().unwrap() = true);

        wm.activate();
        assert_eq!(wm.state(), WmState::Off);
        assert_eq!(
            wm.last_error().as_deref(),
            Some("the writer model is missing")
        );
        assert!(*cleaned.lock().unwrap(), "the deactivate hooks cleaned up");
        assert!(
            !*later.lock().unwrap(),
            "steps after the failure didn't run"
        );
        assert_eq!(
            *heard.lock().unwrap(),
            [
                (WmState::Off, Cause::Startup),
                (WmState::Loading, Cause::Manual),
                (WmState::Off, Cause::Manual),
            ],
            "never On"
        );
    }

    /// VB batch 5, group 3 Low: the tray's "Stop loading" never waits for the load. The stop
    /// returns at once; the step that is running can't be cut short, but once it returns no later
    /// step starts, what did start is stopped again (the deactivate hooks, as a failed load), and
    /// work mode ends at Off, never On. A stop is not a failed load (no `last_error`), and it is
    /// for that load only: the next turn-on loads as usual.
    #[test]
    fn stop_loading_returns_at_once_and_ends_at_off() {
        let (wm, _clock, _sent) = setup();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        wm.on_change(move |s, c| h.lock().unwrap().push((s, c)));
        let cleaned = Arc::new(Mutex::new(0));
        let cl = cleaned.clone();
        wm.on_deactivate(move || *cl.lock().unwrap() += 1);
        // The first step (a model load) says it is running, then waits to be let go: by the test,
        // or at once when the test ends and drops the sender.
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let (entered_tx, release_rx) = (Mutex::new(entered_tx), Mutex::new(release_rx));
        wm.on_activate(move || {
            let _ = entered_tx.lock().unwrap().send(());
            let _ = release_rx.lock().unwrap().recv();
        });
        let later = Arc::new(Mutex::new(0));
        let l = later.clone();
        wm.on_activate(move || *l.lock().unwrap() += 1);

        let w = wm.clone();
        let loading = std::thread::spawn(move || w.activate());
        entered
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the load started");
        assert_eq!(wm.state(), WmState::Loading);

        let (stopped_tx, stopped) = std::sync::mpsc::channel();
        let w = wm.clone();
        std::thread::spawn(move || {
            w.deactivate();
            let _ = stopped_tx.send(());
        });
        assert!(
            stopped
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok(),
            "Stop loading waited for the load"
        );
        assert_eq!(
            wm.state(),
            WmState::Loading,
            "the running step can't be cut short"
        );

        release.send(()).unwrap();
        loading.join().unwrap();
        assert_eq!(wm.state(), WmState::Off);
        assert_eq!(*later.lock().unwrap(), 0, "no later step started");
        assert_eq!(
            *cleaned.lock().unwrap(),
            1,
            "what started was stopped again"
        );
        assert_eq!(wm.last_error(), None, "a stop is not a failed load");
        assert_eq!(
            *heard.lock().unwrap(),
            [
                (WmState::Off, Cause::Startup),
                (WmState::Loading, Cause::Manual),
                (WmState::Off, Cause::Manual),
            ],
            "never On"
        );

        // The stop was for that load only.
        drop(release);
        wm.activate();
        assert_eq!(wm.state(), WmState::On);
        assert_eq!(*later.lock().unwrap(), 1);
    }

    #[test]
    fn no_job_runs_after_idle_turns_work_mode_off() {
        let (wm, clock, _sent) = setup();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        let ticks = std::cell::Cell::new(0);
        ticker_step(&wm, || ticks.set(ticks.get() + 1));
        assert_eq!(ticks.get(), 0, "off: nothing runs");
        wm.activate();
        ticker_step(&wm, || ticks.set(ticks.get() + 1));
        assert_eq!(ticks.get(), 1);
        clock.set(t0 + IDLE);
        ticker_step(&wm, || ticks.set(ticks.get() + 1));
        assert_eq!(wm.state(), WmState::Off);
        assert_eq!(
            ticks.get(),
            1,
            "idle turned it off: the scheduler didn't tick"
        );
    }

    #[test]
    fn switching_off_thread_returns_at_once() {
        let (wm, _clock, _sent) = setup();
        wm.on_activate(|| std::thread::sleep(std::time::Duration::from_millis(400)));
        let t = std::time::Instant::now();
        let done = off_thread(&wm, |wm| wm.answer_work_prompt(true)).unwrap();
        assert!(
            t.elapsed() < std::time::Duration::from_millis(100),
            "the caller waited"
        );
        done.join().unwrap();
        assert_eq!(wm.state(), WmState::On);
    }

    #[test]
    fn change_listeners_hear_every_transition_and_its_cause() {
        let (wm, clock, _sent) = setup();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        wm.on_change(move |s, c| h.lock().unwrap().push((s, c)));
        wm.activate();
        wm.hold("meeting");
        wm.deactivate(); // the user's off, while a meeting holds it
        wm.release("meeting");
        wm.activate();
        clock.set(DateTime::<Utc>::UNIX_EPOCH + Duration::days(1));
        wm.check_idle();
        assert_eq!(
            *heard.lock().unwrap(),
            [
                (WmState::Off, Cause::Startup),
                (WmState::Loading, Cause::Manual),
                (WmState::On, Cause::Manual),
                (WmState::Off, Cause::Manual),
                (WmState::Loading, Cause::Manual),
                (WmState::On, Cause::Manual),
                (WmState::Off, Cause::Idle),
            ]
        );
    }

    /// VC R2-H1: the last change a listener hears after a successful turn-on is On, so the tray
    /// (synced from on_change) never stays on "Loading models…".
    #[test]
    fn listeners_end_on_on_after_activate() {
        let (wm, _clock, _sent) = setup();
        let last = Arc::new(Mutex::new(None));
        let l = last.clone();
        wm.on_change(move |s, _| *l.lock().unwrap() = Some(s));
        wm.on_activate(|| std::thread::sleep(std::time::Duration::from_millis(20)));
        wm.activate();
        assert_eq!(*last.lock().unwrap(), Some(WmState::On));
    }

    /// t7-3-vb-xbranch (replaces VC R2-M1's wait): a meeting starts on the app's main thread, and
    /// a switch in progress may wait for that thread (the tray menu), so `hold` never waits for a
    /// switch. A hold that lands while idle is turning work mode off ends the same as one taken
    /// just after: off now, and it keeps work mode on once it is back on.
    #[test]
    fn hold_never_waits_for_a_switch_in_progress() {
        let (wm, clock, _sent) = setup();
        wm.activate();
        // The hook says when the idle switch is under way, rather than a guessed sleep (VB L2).
        let (entered, in_switch) = std::sync::mpsc::channel();
        let entered = Mutex::new(entered);
        wm.on_deactivate(move || {
            let _ = entered.lock().unwrap().send(());
            std::thread::sleep(std::time::Duration::from_millis(300));
        });
        clock.set(DateTime::<Utc>::UNIX_EPOCH + IDLE);
        let w = wm.clone();
        let idle = std::thread::spawn(move || w.check_idle());
        in_switch
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the idle switch started");
        let t = std::time::Instant::now();
        wm.hold("meeting");
        assert!(
            t.elapsed() < std::time::Duration::from_millis(150),
            "hold waited for the idle switch"
        );
        idle.join().unwrap();
        assert_eq!(
            wm.state(),
            WmState::Off,
            "the idle check had already decided"
        );
        wm.activate();
        clock.set(DateTime::<Utc>::UNIX_EPOCH + IDLE * 3);
        wm.check_idle();
        assert_eq!(
            wm.state(),
            WmState::On,
            "the hold taken after it now keeps work mode on"
        );
    }

    #[test]
    fn manual_off_overrides_holds() {
        let (wm, _clock, _sent) = setup();
        wm.activate();
        wm.hold("meeting");
        wm.deactivate();
        assert_eq!(wm.state(), WmState::Off);
    }

    /// t7-3-vb-xbranch: a meeting holds once while it records and once per running summary, and
    /// those overlap (a summary still running when the next meeting starts): each hold needs its
    /// own release, or the first release lets idle end the other mid-call.
    #[test]
    fn holds_of_one_reason_are_counted() {
        let (wm, clock, _sent) = setup();
        wm.activate();
        wm.hold("meeting");
        wm.hold("meeting");
        wm.release("meeting");
        clock.set(DateTime::<Utc>::UNIX_EPOCH + IDLE * 3);
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "one hold is still held");

        wm.release("meeting");
        wm.release("meeting"); // one more than was held: harmless
        clock.set(DateTime::<Utc>::UNIX_EPOCH + IDLE * 6 + Duration::seconds(1));
        wm.check_idle();
        assert_eq!(wm.state(), WmState::Off, "every hold released");
    }

    /// t7-3-vb-xbranch: an On resumes a meeting's queued summary from a change listener, and the
    /// summary holds work mode. That hold runs inside the switch, so it must not wait for it.
    #[test]
    fn a_change_listener_can_hold_work_mode() {
        let (wm, clock, _sent) = setup();
        let w = wm.clone();
        wm.on_change(move |state, _| {
            if state == WmState::On {
                w.hold("meeting");
            }
        });
        let (done, finished) = std::sync::mpsc::channel();
        let w = wm.clone();
        std::thread::spawn(move || {
            w.activate();
            let _ = done.send(());
        });
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok(),
            "activate waited for the hold its own listener took"
        );
        clock.set(DateTime::<Utc>::UNIX_EPOCH + IDLE * 3);
        wm.check_idle();
        assert_eq!(wm.state(), WmState::On, "the listener's hold keeps it on");
    }

    #[test]
    fn activate_and_deactivate_are_idempotent() {
        let (wm, _clock, _sent) = setup();
        let runs = Arc::new(Mutex::new((0, 0)));
        let (a, d) = (runs.clone(), runs.clone());
        wm.on_activate(move || a.lock().unwrap().0 += 1);
        wm.on_deactivate(move || d.lock().unwrap().1 += 1);
        wm.deactivate();
        wm.activate();
        wm.activate();
        wm.deactivate();
        wm.deactivate();
        assert_eq!(*runs.lock().unwrap(), (1, 1));
    }
}
