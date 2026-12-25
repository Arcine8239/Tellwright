//! When each text model is loaded (t6 Task 15, planner decision 41, plan t6.md "Wave 4"): the small
//! dictation model is the only one resident in work mode; the meeting model (E4B) loads only while
//! meeting notes are made. Each event updates the state, then `settle` loads and unloads to match:
//! unloads first, so the next load has the memory.
//!
//! The rules (plan "Load and unload rules"):
//! 1. Work mode on loads the dictation model only.
//! 2. Meeting start loads the meeting model at once and unloads the dictation model, or right
//!    after the dictation session that is open closes.
//! 3. The dictation keybind during a meeting loads the dictation model, unless the memory is short
//!    (the overlay then offers the plain transcript); it unloads after 5 min with no dictation
//!    session, or when the meeting ends. The same holds after a meeting while its summary is
//!    pending (VC-M-M2, lead ruling): the keybind loads the dictation model beside it.
//! 4. When the summary finishes, fails or is discarded, the meeting model unloads; then, with work
//!    mode on, the dictation model loads again.
//! 5. After a crash, a pending summary loads the meeting model, then unloads it when done.
//! 6. A rulesheet job on the meeting model loads it only with work mode on, no meeting, no summary,
//!    and the queue idle for 60 s; it unloads after the job.
//! 7. Work mode off unloads both (an Off queues the summaries; the next On loads the meeting model
//!    for them).
//! 9. Both roles naming the same model share one server (`whisper_ai::llm::Models`).
//! 10. A meeting model that fails to load leaves the meeting recording; its summary waits.

use crate::ipc::meeting::{TextModelInfo, TextModelState};
use chrono::{DateTime, Duration, Utc};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use whisper_ai::clock::Clock;
use whisper_ai::llm::{Launcher, Models, Recorded, Role, Running};

/// How long the keybind's dictation model stays loaded in a meeting with no dictation session.
pub const KEYBIND_IDLE: Duration = Duration::minutes(5);
/// How long the queue must be idle before a rulesheet job may load the meeting model.
pub const RULESHEET_IDLE: Duration = Duration::seconds(60);

/// What loads and unloads the models: `whisper_ai::llm::Models` in the app.
pub trait Host: Send + Sync {
    fn ensure(&self, role: Role) -> anyhow::Result<()>;
    fn release(&self, role: Role);
    fn loaded(&self, role: Role) -> bool;
    /// The memory a role's model needs (`recorded.toml`'s `need_bytes`).
    fn need_bytes(&self, role: Role) -> u64;
    /// Both roles run on one server (rule 9).
    fn shared(&self) -> bool;
    /// Whether `role`'s model answers.
    fn ready(&self, role: Role) -> bool;
    /// Why `role`'s server gave up loading, if it did.
    fn failed(&self, role: Role) -> Option<String>;
    /// Gives `role` another launch setting; a server running the old one stops.
    fn set_model(&self, _role: Role, _model: &Recorded) {}
}

/// Which text features the built-in models serve (`crate::ai_config`). One the user moved to
/// another server loads nothing here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uses {
    pub writing: bool,
    pub summary: bool,
    pub rulesheet: bool,
}

impl Default for Uses {
    fn default() -> Self {
        Uses {
            writing: true,
            summary: true,
            rulesheet: true,
        }
    }
}

/// The launch settings of the built-in features: the recorded ones, or the user's own files.
#[derive(Debug, Clone, PartialEq)]
pub struct Launches {
    pub writing: Recorded,
    pub summary: Recorded,
    pub rulesheet: Recorded,
}

impl Host for Models {
    fn ensure(&self, role: Role) -> anyhow::Result<()> {
        Models::ensure(self, role).map(|_| ())
    }
    fn release(&self, role: Role) {
        Models::release(self, role)
    }
    fn loaded(&self, role: Role) -> bool {
        Models::loaded(self, role)
    }
    fn need_bytes(&self, role: Role) -> u64 {
        self.recorded(role).need_bytes
    }
    fn shared(&self) -> bool {
        Models::shared(self)
    }
    fn ready(&self, role: Role) -> bool {
        Models::ready(self, role)
    }
    fn failed(&self, role: Role) -> Option<String> {
        Models::failed(self, role)
    }
    fn set_model(&self, role: Role, model: &Recorded) {
        self.set_recorded(role, model.clone());
    }
}

/// What the keybind gets during a meeting (rule 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keybind {
    /// The dictation model is loaded (or loading): dictate as usual.
    Ready,
    /// Not enough memory for the dictation model during the meeting: offer the plain transcript.
    LowMemory,
    /// The dictation model didn't load: offer the plain transcript.
    Failed(String),
}

/// Whether a due rulesheet job may run, and where (rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rulesheet {
    /// On the dictation model, which work mode keeps loaded, or on the user's own server: nothing
    /// to load.
    OnDictation,
    /// The meeting model was loaded for it; call `rulesheet_finished` after the job.
    OnMeeting,
    /// Not now: try again later.
    NotNow,
}

#[derive(Default)]
struct State {
    work_on: bool,
    meeting_live: bool,
    /// Meetings whose summary is still to write on the meeting model (a stopped meeting's, or one a
    /// crash left), by id: a retry of the same summary isn't a second one.
    summaries: BTreeSet<i64>,
    dictation_open: bool,
    /// A meeting started while a dictation session was open: unload when it closes (rule 2).
    dictation_until_closed: bool,
    /// The keybind loaded the dictation model in the meeting; last used then (rule 3).
    keybind_at: Option<DateTime<Utc>>,
    rulesheet_running: bool,
    /// Roles whose load failed, and why; not retried until an explicit ask (no spawn loop).
    failed: HashMap<Role, String>,
    /// Roles explicitly asked for since the last settle: a server that gave up loading is
    /// launched once more for each ask, never by the events in between (vc-llm-loadexit-L1).
    retry: HashSet<Role>,
    uses: Uses,
    /// Set once the user's choices are known; until then the models keep their own settings.
    launches: Option<Launches>,
}

impl State {
    /// A meeting or its summary needs the built-in meeting model.
    fn meeting_model(&self) -> bool {
        self.uses.summary && (self.meeting_live || !self.summaries.is_empty())
    }

    /// `role`'s feature runs on another server.
    fn elsewhere(&self, role: Role) -> bool {
        match role {
            Role::Dictation => !self.uses.writing,
            Role::Meeting => !self.uses.summary,
        }
    }
}

/// An explicit ask for `role`'s model (rule 10): its failed load is forgotten, and the next settle
/// tries it once more.
fn ask(st: &mut State, role: Role) {
    st.failed.remove(&role);
    st.retry.insert(role);
}

/// A meeting started (rule 2).
fn start_meeting(st: &mut State) {
    st.meeting_live = true;
    st.keybind_at = None;
    ask(st, Role::Meeting);
    st.dictation_until_closed = st.dictation_open;
}

/// Meeting `id`'s summary needs the meeting model (rules 5, 10).
fn need_summary(st: &mut State, id: i64) {
    st.summaries.insert(id);
    ask(st, Role::Meeting);
}

/// Work mode turned on or off (rules 1 and 7).
fn apply_work(st: &mut State, on: bool) {
    st.work_on = on;
    if on {
        ask(st, Role::Dictation);
    } else {
        st.keybind_at = None;
        st.dictation_until_closed = false;
        st.rulesheet_running = false;
    }
}

/// Which roles the state wants loaded.
fn wants(st: &State) -> [(Role, bool); 2] {
    let meeting_models = st.meeting_model();
    let want_meeting = st.work_on && (meeting_models || st.rulesheet_running);
    let want_dictation = st.work_on
        && st.uses.writing
        && (!meeting_models
            || st.keybind_at.is_some()
            || (st.meeting_live && st.dictation_until_closed));
    [
        (Role::Dictation, want_dictation),
        (Role::Meeting, want_meeting),
    ]
}

/// Told each role's new state (`Lifecycle::watch`).
type Watcher = Box<dyn Fn(Role, &TextModelState) + Send + Sync>;

/// The two models' load and unload rules.
pub struct Lifecycle {
    host: Arc<dyn Host>,
    clock: Arc<dyn Clock>,
    /// Free memory for a model, in bytes; `None` when unknown (then the load is tried).
    free_bytes: Box<dyn Fn() -> Option<u64> + Send + Sync>,
    rulesheet_on: Role,
    st: Mutex<State>,
    watcher: Mutex<Option<Watcher>>,
    /// The states last told to the watcher.
    seen: Mutex<HashMap<Role, TextModelState>>,
    /// Loads the `*_soon` events started, still running.
    loads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Lifecycle {
    pub fn new(
        host: Arc<dyn Host>,
        clock: Arc<dyn Clock>,
        free_bytes: impl Fn() -> Option<u64> + Send + Sync + 'static,
        rulesheet_on: Role,
    ) -> Lifecycle {
        Lifecycle {
            host,
            clock,
            free_bytes: Box::new(free_bytes),
            rulesheet_on,
            st: Mutex::new(State::default()),
            watcher: Mutex::new(None),
            seen: Mutex::new(HashMap::new()),
            loads: Mutex::new(Vec::new()),
        }
    }

    /// `role`'s state for the UI. A failure wins (kept until the next ask, rule 10), then ready,
    /// then loading (a launch under way counts).
    pub fn state(&self, role: Role) -> TextModelState {
        {
            let st = self.lock();
            if st.elsewhere(role) {
                return match st.work_on {
                    true => TextModelState::Ready,
                    false => TextModelState::Unloaded,
                };
            }
        }
        if let Some(reason) = self.failed(role) {
            return TextModelState::Failed { reason };
        }
        if self.host.ready(role) {
            TextModelState::Ready
        } else if self.host.loaded(role) {
            TextModelState::Loading
        } else {
            TextModelState::Unloaded
        }
    }

    /// Tells `f` each role's state whenever it changes (from `poll_states`).
    pub fn watch(&self, f: impl Fn(Role, &TextModelState) + Send + Sync + 'static) {
        *self.watcher.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
    }

    /// Reads each role's state and tells the watcher the ones that changed. A server answering its
    /// health check isn't an event of its own, so the app calls this every second.
    pub fn poll_states(&self) {
        let watcher = self.watcher.lock().unwrap_or_else(|e| e.into_inner());
        let Some(f) = watcher.as_ref() else { return };
        for role in [Role::Dictation, Role::Meeting] {
            let now = self.state(role);
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if seen.get(&role) != Some(&now) {
                seen.insert(role, now.clone());
                drop(seen);
                f(role, &now);
            }
        }
    }

    /// Rules 1 and 7, waiting for the load.
    pub fn work_mode(&self, on: bool) {
        let mut st = self.lock();
        apply_work(&mut st, on);
        drop(self.settle(st));
    }

    /// Rules 1 and 7 for work mode's hooks: the state changes now, in order with the other events,
    /// and an off unloads at once. Nothing loads here: `settle_now`, on its own thread, does, so a
    /// hook never waits for a model start (D1-FLOW F-M1). An on whose `settle_now` runs after an off
    /// loads nothing (F-M3).
    pub fn set_work_mode(&self, on: bool) {
        let mut st = self.lock();
        apply_work(&mut st, on);
        self.release_unwanted(&st);
    }

    /// Loads and unloads what the state wants now. Waits for a model start: call it off the hooks'
    /// and the session's threads.
    pub fn settle_now(&self) {
        drop(self.settle(self.lock()));
    }

    /// Rule 2. `Err` (rule 10): the meeting model didn't load; the meeting records anyway and its
    /// summary waits for a retry (`summary_needed`).
    pub fn meeting_started(&self) -> Result<(), String> {
        let mut st = self.lock();
        start_meeting(&mut st);
        st = self.settle(st);
        match st.failed.contains_key(&Role::Meeting) {
            true => Err("the meeting model didn't load".into()),
            false => Ok(()),
        }
    }

    /// Model files arrived (the in-app download): with work mode on, the dictation model is asked
    /// for again. The load runs on its own thread.
    pub fn files_arrived(self: &Arc<Self>) {
        self.change_then_load(|st| {
            if st.work_on {
                ask(st, Role::Dictation);
            }
        });
    }

    /// `meeting_started` for a caller that must not wait: Meetings' start runs on the app's main
    /// thread (VC W-M1). The state changes now and the dictation model unloads; the meeting model
    /// loads on its own thread. A failure (rule 10) shows as `state(Meeting)` = `Failed`, which the
    /// meeting HUD hears as `NotesModel`.
    pub fn meeting_started_soon(self: &Arc<Self>) {
        self.change_then_load(start_meeting);
    }

    /// `summary_needed` for a caller that must not wait (a retried or resumed summary, VC W-M1).
    pub fn summary_needed_soon(self: &Arc<Self>, id: i64) {
        self.change_then_load(|st| need_summary(st, id));
    }

    /// Waits for the loads the `*_soon` events started. Tests only: the app never waits for them.
    pub fn wait_loads(&self) {
        let loads: Vec<_> = self
            .loads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for load in loads {
            let _ = load.join();
        }
    }

    fn change_then_load(self: &Arc<Self>, change: impl FnOnce(&mut State)) {
        {
            let mut st = self.lock();
            change(&mut st);
            // Two models: the unload first, so the load has the memory (shared: load first, rule 9).
            if !self.host.shared() {
                self.release_unwanted(&st);
            }
        }
        let life = self.clone();
        let spawned = std::thread::Builder::new()
            .name("text-models-load".into())
            .spawn(move || life.settle_now());
        match spawned {
            Ok(load) => {
                let mut loads = self.loads.lock().unwrap_or_else(|e| e.into_inner());
                loads.retain(|l| !l.is_finished());
                loads.push(load);
            }
            Err(e) => log::warn!("text models: the load didn't start: {e}"),
        }
    }

    /// Meeting `id` stopped: its summary runs on the meeting model, which stays loaded; the
    /// keybind's dictation model unloads (rule 3).
    pub fn meeting_stopped(&self, id: i64) {
        let mut st = self.lock();
        st.meeting_live = false;
        st.summaries.insert(id);
        st.keybind_at = None;
        drop(self.settle(st));
    }

    /// Meeting `id`'s summary needs the meeting model: one a crash left (rule 5), or a retry after
    /// a failed load (rule 10). `Err` if it didn't load.
    pub fn summary_needed(&self, id: i64) -> Result<(), String> {
        let mut st = self.lock();
        need_summary(&mut st, id);
        st = self.settle(st);
        match st.failed.contains_key(&Role::Meeting) {
            true => Err("the meeting model didn't load".into()),
            false => Ok(()),
        }
    }

    /// Meeting `id`'s summary finished, failed or was discarded (rule 4).
    pub fn summary_finished(&self, id: i64) {
        let mut st = self.lock();
        st.summaries.remove(&id);
        if st.summaries.is_empty() && !st.meeting_live {
            st.keybind_at = None;
        }
        drop(self.settle(st));
    }

    /// A dictation session opened or closed.
    pub fn dictation_session(&self, open: bool) {
        let mut st = self.lock();
        st.dictation_open = open;
        if !open {
            st.dictation_until_closed = false;
            if st.keybind_at.is_some() {
                st.keybind_at = Some(self.clock.now());
            }
        }
        drop(self.settle(st));
    }

    /// The dictation keybind during a meeting, or after one while its summary is pending (rule 3).
    /// Otherwise `Ready`: work mode keeps the dictation model loaded.
    pub fn keybind(&self) -> Keybind {
        let mut st = self.lock();
        if !st.meeting_model() || !st.uses.writing {
            return Keybind::Ready;
        }
        if !self.host.loaded(Role::Dictation) && !self.host.shared() {
            let need = self.host.need_bytes(Role::Dictation);
            if (self.free_bytes)().is_some_and(|free| free < need) {
                return Keybind::LowMemory;
            }
        }
        ask(&mut st, Role::Dictation);
        st.keybind_at = Some(self.clock.now());
        st = self.settle(st);
        if st.failed.contains_key(&Role::Dictation) {
            st.keybind_at = None;
            return Keybind::Failed("the dictation model didn't load".into());
        }
        Keybind::Ready
    }

    /// Unloads the keybind's dictation model after `KEYBIND_IDLE` with no dictation session. Call
    /// it every so often (a minute is plenty).
    pub fn tick(&self) {
        let mut st = self.lock();
        let idle = st
            .keybind_at
            .is_some_and(|at| !st.dictation_open && self.clock.now() - at >= KEYBIND_IDLE);
        if idle {
            st.keybind_at = None;
            drop(self.settle(st));
        }
    }

    /// A rulesheet job is due; the queue has been idle for `queue_idle` (rule 6).
    pub fn rulesheet_due(&self, queue_idle: Duration) -> Rulesheet {
        let mut st = self.lock();
        if !st.work_on {
            return Rulesheet::NotNow;
        }
        if self.rulesheet_on == Role::Dictation || !st.uses.rulesheet {
            return Rulesheet::OnDictation;
        }
        if st.meeting_model() || queue_idle < RULESHEET_IDLE {
            return Rulesheet::NotNow;
        }
        ask(&mut st, Role::Meeting);
        st.rulesheet_running = true;
        st = self.settle(st);
        if st.failed.contains_key(&Role::Meeting) {
            st.rulesheet_running = false;
            return Rulesheet::NotNow;
        }
        Rulesheet::OnMeeting
    }

    /// The rulesheet job on the meeting model ended.
    pub fn rulesheet_finished(&self) {
        let mut st = self.lock();
        st.rulesheet_running = false;
        drop(self.settle(st));
    }

    /// Whether `role`'s model answers (the session's `llm_ready`).
    pub fn ready(&self, role: Role) -> bool {
        let st = self.lock();
        if st.elsewhere(role) {
            return st.work_on;
        }
        drop(st);
        self.host.ready(role)
    }

    /// Why `role`'s model isn't there: its load failed (kept until the next ask), or its server
    /// gave up loading. Never left as "loading" forever (D1-FLOW F-M2).
    pub fn failed(&self, role: Role) -> Option<String> {
        let st = self.lock();
        if st.elsewhere(role) {
            return None;
        }
        let why = st.failed.get(&role).cloned();
        drop(st);
        why.or_else(|| self.host.failed(role))
    }

    /// The user's choices: which features the built-in models serve, and with what. Whatever is no
    /// longer needed unloads now; `settle_now`, on its own thread, loads the rest.
    pub fn set_choices(&self, uses: Uses, launches: Launches) {
        let mut st = self.lock();
        if st.uses == uses && st.launches.as_ref() == Some(&launches) {
            return;
        }
        st.uses = uses;
        st.launches = Some(launches);
        ask(&mut st, Role::Dictation);
        ask(&mut st, Role::Meeting);
        self.release_unwanted(&st);
    }

    /// Gives each role the launch setting its feature uses now: the meeting model's is the
    /// rulesheet's only while one runs and no meeting needs it.
    fn set_models(&self, st: &State) {
        let Some(launches) = &st.launches else { return };
        let meeting = match st.rulesheet_running && !st.meeting_model() {
            true => &launches.rulesheet,
            false => &launches.summary,
        };
        self.host.set_model(Role::Dictation, &launches.writing);
        self.host.set_model(Role::Meeting, meeting);
    }

    /// Loads and unloads to match the state. Two models: unloads first, so a load has the memory.
    /// One shared model (rule 9): loads first, so the server never stops between two roles.
    ///
    /// Loads run with the lock dropped, so an off (or a stop) never waits for a start: work mode's
    /// switching lock is never held through a model load (D1-FLOW F-M1). Afterwards, whatever is no
    /// longer wanted unloads, so a server that finished starting after an off is dropped (F-M3).
    fn settle<'a>(&'a self, mut st: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.set_models(&st);
        if !self.host.shared() {
            self.release_unwanted(&st);
        }
        // A server that gave up loading still counts as loaded: only an ask retries it, once.
        let retry = std::mem::take(&mut st.retry);
        let to_load: Vec<Role> = wants(&st)
            .into_iter()
            .filter(|(role, want)| {
                *want
                    && !st.failed.contains_key(role)
                    && (!self.host.loaded(*role)
                        || (retry.contains(role) && self.host.failed(*role).is_some()))
            })
            .map(|(role, _)| role)
            .collect();
        if !to_load.is_empty() {
            drop(st);
            let loads: Vec<(Role, anyhow::Result<()>)> = to_load
                .into_iter()
                .map(|role| (role, self.host.ensure(role)))
                .collect();
            st = self.lock();
            for (role, load) in loads {
                if let Err(e) = load {
                    log::warn!("text model: the {role:?} model didn't load: {e:#}");
                    st.failed.insert(role, format!("{e:#}"));
                }
            }
        }
        self.release_unwanted(&st);
        st
    }

    fn release_unwanted(&self, st: &State) {
        self.set_models(st);
        for (role, want) in wants(st) {
            // A server that stopped after it loaded isn't loaded, but is still there (vc-hunt-L4).
            if !want && (self.host.loaded(role) || self.host.failed(role).is_some()) {
                self.host.release(role);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The launcher when the app has no process supervisor: every load fails with the reason, so the
/// session says why instead of "loading" (D1-FLOW F-M2).
pub struct NoLauncher(pub String);

impl Launcher for NoLauncher {
    fn launch(&self, _: &Recorded) -> anyhow::Result<Box<dyn Running>> {
        anyhow::bail!("{}", self.0)
    }
}

/// The app's text models, shared by dictation and meetings (t6 Task 15): one `Models` (its servers
/// in the app's one supervisor job object), its `Lifecycle`, and the `Router` every job goes
/// through.
#[cfg(windows)]
pub struct AppText {
    pub models: Arc<Models>,
    pub life: Arc<Lifecycle>,
    pub llm: Arc<whisper_ai::llm::Router>,
    /// The recorded settings. What runs now may be the user's own choice (`apply_ai_choice`).
    pub roles: whisper_ai::llm::Roles,
    /// Where each feature's jobs went at the last `apply_ai_choice`, so a change of one leaves the
    /// others' running jobs alone.
    plans: Mutex<HashMap<crate::ai_config::AiFeature, crate::ai_config::TextPlan>>,
}

/// Puts the user's AI choices (`crate::ai_config`) in place for the next job.
#[cfg(windows)]
pub fn apply_ai_choice() {
    let text = match app_text() {
        Ok(text) => text,
        Err(e) => return log::warn!("text models: the AI choices aren't used: {e}"),
    };
    text.apply();
    let life = text.life.clone();
    let spawned = std::thread::Builder::new()
        .name("text-models-choice".into())
        .spawn(move || life.settle_now());
    if let Err(e) = spawned {
        log::warn!("text models: the chosen model didn't load: {e}");
    }
}

#[cfg(windows)]
impl AppText {
    fn apply(&self) {
        use crate::ai_config::{ai, AiFeature, TextPlan};
        use whisper_ai::llm::{Backend, Priority};
        let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        let mut built_in = [true; 3];
        let mut launch = [
            &self.roles.dictation,
            &self.roles.meeting,
            &self.roles.meeting,
        ]
        .map(Clone::clone);
        let features = [
            (AiFeature::Writing, Priority::Dictation),
            (AiFeature::MeetingSummary, Priority::Meeting),
            (AiFeature::Rulesheet, Priority::Rulesheet),
        ];
        for (i, (feature, prio)) in features.into_iter().enumerate() {
            let mut plan = ai().text_plan(feature);
            if plan == TextPlan::BuiltIn {
                match ai().launch(feature, &launch[i]) {
                    Ok(r) => launch[i] = r,
                    // Never the built-in model in place of the user's file: the jobs say why.
                    Err(why) => plan = TextPlan::Unusable(why),
                }
            }
            built_in[i] = plan == TextPlan::BuiltIn;
            if plans.get(&feature) == Some(&plan) {
                continue;
            }
            let backend = match &plan {
                TextPlan::BuiltIn => Backend::BuiltIn,
                TextPlan::Unusable(why) => Backend::Unusable(why.clone()),
                TextPlan::Remote { choice, .. } => match ai().text_queue(feature, choice) {
                    Ok(queue) => Backend::Remote(Arc::new(queue)),
                    Err(why) => Backend::Unusable(why),
                },
            };
            self.llm.set_backend(prio, backend);
            plans.insert(feature, plan);
        }
        let [mut writing, mut summary, rulesheet] = launch;
        if writing.model == summary.model {
            // One server for both: it needs the larger of the two contexts.
            let (ctx, need) = (
                writing.ctx_size.max(summary.ctx_size),
                writing.need_bytes.max(summary.need_bytes),
            );
            (writing.ctx_size, summary.ctx_size) = (ctx, ctx);
            (writing.need_bytes, summary.need_bytes) = (need, need);
        }
        // A rulesheet set to run on the dictation model needs it loaded.
        let rulesheet_there = built_in[2] && self.roles.rulesheet_on == Role::Dictation;
        let uses = Uses {
            writing: built_in[0] || rulesheet_there,
            summary: built_in[1],
            rulesheet: built_in[2],
        };
        self.life.set_choices(
            uses,
            Launches {
                writing,
                summary,
                rulesheet,
            },
        );
    }
}

/// The app's text models, built on first use; `Err` says why there are none (`recorded.toml`
/// unreadable), and every job then fails at once with it.
#[cfg(windows)]
pub fn app_text() -> Result<&'static AppText, String> {
    static TEXT: std::sync::OnceLock<Result<AppText, String>> = std::sync::OnceLock::new();
    TEXT.get_or_init(build_app_text)
        .as_ref()
        .map_err(Clone::clone)
}

/// Whether every file llama-server loads for `r` is in `models`, at the paths it loads them
/// (`ModelFiles::recorded`, d155): the model and, if the setting has one, its draft. `recorded.toml`
/// and manifest.toml name them; a file named after the manifest name isn't the model (VC, models-wire).
pub fn text_model_present(r: &whisper_ai::llm::Recorded, models: &std::path::Path) -> bool {
    whisper_ai::llm::ModelFiles::recorded(r, models)
        .is_ok_and(|f| f.model.is_file() && f.draft.as_ref().is_none_or(|d| d.is_file()))
}

/// The models page's two rows (dictation, meeting) from `recorded.toml`'s roles, the models folder
/// and each role's state; `None` when `recorded.toml` can't be read.
pub fn text_models_info(
    roles: Option<&whisper_ai::llm::Roles>,
    models_dir: &std::path::Path,
    state: impl Fn(Role) -> TextModelState,
) -> (Option<TextModelInfo>, Option<TextModelInfo>) {
    let Some(roles) = roles else {
        return (None, None);
    };
    let shared = roles.dictation.model == roles.meeting.model;
    let row = |role: Role| {
        let r = roles.get(role);
        // `recorded.toml` names the model; manifest.toml gives its file (VC W-M2).
        let file = whisper_ai::llm::Recorded::file(&r.model).ok();
        TextModelInfo {
            present: Some(text_model_present(r, models_dir)),
            model: file.unwrap_or_else(|| r.model.clone()),
            ctx_size: r.ctx_size,
            need_bytes: r.need_bytes,
            shared,
            status: state(role),
        }
    };
    (Some(row(Role::Dictation)), Some(row(Role::Meeting)))
}

/// `role`'s state in the app: `Failed` with the reason when there are no text models.
pub fn app_text_state(role: Role) -> TextModelState {
    #[cfg(windows)]
    {
        match app_text() {
            Ok(text) => text.life.state(role),
            Err(reason) => TextModelState::Failed { reason },
        }
    }
    #[cfg(not(windows))]
    {
        let _ = role;
        TextModelState::Unloaded
    }
}

/// The process ids of the app's text model servers running: the models page's writer
/// (vc-hunt-L5). Empty when there are no text models.
pub fn app_text_pids() -> Vec<u32> {
    #[cfg(windows)]
    {
        app_text().map(|t| t.models.pids()).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The memory the app's text model servers running need: the models page's budget
/// (vc-llm-budget-L1). 0 when none runs or there are no text models.
pub fn app_text_budget() -> u64 {
    #[cfg(windows)]
    {
        app_text().map(|t| t.models.budget_bytes()).unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The meeting service's handle on the load rules: the app's `Lifecycle`, if there is one.
pub fn app_lifecycle() -> Option<Arc<Lifecycle>> {
    #[cfg(windows)]
    {
        app_text().ok().map(|t| t.life.clone())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn build_app_text() -> Result<AppText, String> {
    use whisper_ai::llm::{Roles, Router, ServerLauncher};
    let roles = Roles::load().map_err(|e| format!("recorded.toml: {e:#}"))?;
    let launcher: Box<dyn Launcher> = match crate::supervisor::Supervisor::new() {
        Ok(sup) => Box::new(ServerLauncher {
            models: whisper_ai::models::models_dir(),
            spawner: Box::new(crate::supervisor_spawner::SupervisorSpawner(Arc::new(sup))),
        }),
        Err(e) => {
            log::error!("text models: no process supervisor: {e:#}");
            Box::new(NoLauncher(format!(
                "no process supervisor for llama-server: {e:#}"
            )))
        }
    };
    let models = Arc::new(Models::from_roles(&roles, launcher));
    let life = Arc::new(Lifecycle::new(
        models.clone(),
        Arc::new(crate::clock::SystemClock),
        || whisper_ai::llm::available_ram().ok(),
        roles.rulesheet_on,
    ));
    // Every second: the states the UI shows (a server turning ready is no event of its own); every
    // minute: the keybind model's idle unload (rule 3).
    let tick = life.clone();
    let spawned = std::thread::Builder::new()
        .name("text-models-tick".into())
        .spawn(move || {
            let mut seconds = 0u32;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                tick.poll_states();
                seconds = (seconds + 1) % 60;
                if seconds == 0 {
                    tick.tick();
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("text models: the keybind model's idle unload is off: {e}");
    }
    let llm = Arc::new(Router::new(models.clone(), roles.rulesheet_on));
    let text = AppText {
        models,
        life,
        llm,
        roles,
        plans: Mutex::default(),
    };
    text.apply();
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use whisper_ai::llm::{Launcher, Recorded, Running};

    /// Fake llama-servers: count starts and the ones running; never a real model (rule 7).
    #[derive(Default, Clone)]
    struct Fake {
        /// Every launch asked for, failed ones too.
        asked: Arc<Mutex<Vec<String>>>,
        started: Arc<Mutex<Vec<String>>>,
        running: Arc<AtomicUsize>,
        fails: Arc<Mutex<HashSet<String>>>,
        /// Models whose server starts, then never answers `/health`.
        unhealthy: Arc<Mutex<HashSet<String>>>,
        /// The last launched server's "it stopped after loading" switch.
        last_stop: Arc<Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>>,
    }

    impl Fake {
        /// The last launched server stops, as a llama-server crash after loading would.
        fn stop_last(&self) {
            let last = self.last_stop.lock().unwrap();
            last.as_ref()
                .expect("a server")
                .store(true, Ordering::SeqCst);
        }
    }

    struct FakeServer(
        Arc<AtomicUsize>,
        String,
        bool,
        Arc<std::sync::atomic::AtomicBool>,
    );

    impl Running for FakeServer {
        fn url(&self) -> String {
            self.1.clone()
        }
        fn ready(&self) -> bool {
            !self.2 && !self.stopped()
        }
        fn failed(&self) -> Option<String> {
            if self.stopped() {
                return Some("llama-server stopped (code 7)".into());
            }
            self.2
                .then(|| "llama-server exited while loading".to_string())
        }
        fn stopped(&self) -> bool {
            self.3.load(Ordering::SeqCst)
        }
    }

    impl Drop for FakeServer {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Launcher for Fake {
        fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
            self.asked.lock().unwrap().push(r.model.clone());
            anyhow::ensure!(
                !self.fails.lock().unwrap().contains(&r.model),
                "out of memory"
            );
            let mut started = self.started.lock().unwrap();
            started.push(r.model.clone());
            self.running.fetch_add(1, Ordering::SeqCst);
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            *self.last_stop.lock().unwrap() = Some(stop.clone());
            Ok(Box::new(FakeServer(
                self.running.clone(),
                format!("http://127.0.0.1:{}", 9000 + started.len()),
                self.unhealthy.lock().unwrap().contains(&r.model),
                stop,
            )))
        }
    }

    struct H {
        fake: Fake,
        models: Arc<Models>,
        clock: Arc<TestClock>,
        free: Arc<Mutex<Option<u64>>>,
        life: Lifecycle,
    }

    fn harness(dictation: &str, meeting: &str, rulesheet_on: Role) -> H {
        let fake = Fake::default();
        let rec = |model: &str| {
            let mut r = Recorded::load().unwrap();
            r.model = model.into();
            r.need_bytes = 2_000_000_000;
            r
        };
        let models = Arc::new(Models::new(
            rec(dictation),
            rec(meeting),
            Box::new(fake.clone()),
        ));
        let clock = Arc::new(TestClock::new(
            DateTime::parse_from_rfc3339("2026-11-30T09:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        ));
        let free = Arc::new(Mutex::new(Some(8_000_000_000u64)));
        let f = free.clone();
        let life = Lifecycle::new(
            models.clone(),
            clock.clone(),
            move || *f.lock().unwrap(),
            rulesheet_on,
        );
        H {
            fake,
            models,
            clock,
            free,
            life,
        }
    }

    impl H {
        fn loaded(&self) -> (bool, bool) {
            (
                self.models.loaded(Role::Dictation),
                self.models.loaded(Role::Meeting),
            )
        }
        fn running(&self) -> usize {
            self.fake.running.load(Ordering::SeqCst)
        }
        fn advance(&self, d: Duration) {
            self.clock.set(self.clock.now() + d);
        }
        fn asked(&self, model: &str) -> usize {
            self.fake
                .asked
                .lock()
                .unwrap()
                .iter()
                .filter(|m| *m == model)
                .count()
        }
    }

    fn two() -> H {
        harness("small", "e4b", Role::Dictation)
    }

    /// A launcher whose launch waits for the test to let it finish.
    struct SlowLauncher {
        fake: Fake,
        started: crossbeam_channel::Sender<()>,
        go: crossbeam_channel::Receiver<()>,
    }

    impl Launcher for SlowLauncher {
        fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
            let _ = self.started.send(());
            let _ = self.go.recv();
            self.fake.launch(r)
        }
    }

    /// vc-hunt-L4: a text model server that stops after it loaded shows as failed, the next ask (a
    /// dictation session) launches it again, and work mode off still unloads a stopped one.
    #[test]
    fn vc_hunt_l4_a_stopped_server_is_launched_again_at_the_next_ask() {
        let h = two();
        h.life.work_mode(true);
        // Control: work mode loaded the dictation model once, and it answers.
        assert_eq!(
            (h.asked("small"), h.life.state(Role::Dictation)),
            (1, TextModelState::Ready),
            "control: the dictation model loaded"
        );
        h.fake.stop_last();
        assert_eq!(
            h.life.state(Role::Dictation),
            TextModelState::Failed {
                reason: "llama-server stopped (code 7)".into()
            },
            "the stop shows"
        );
        h.life.dictation_session(true);
        assert_eq!(
            (h.asked("small"), h.life.state(Role::Dictation)),
            (2, TextModelState::Ready),
            "the next ask launches it again"
        );
        assert_eq!(h.running(), 1, "the stopped one is dropped");
        h.life.dictation_session(false);
        h.fake.stop_last();
        h.life.work_mode(false);
        assert_eq!(
            (h.life.state(Role::Dictation), h.running()),
            (TextModelState::Unloaded, 0),
            "work mode off unloads a stopped server too"
        );
    }

    /// D1-FLOW F-M1/F-M3 through the real `Models` and its lock (VC-M-M1): work mode off returns at
    /// once while a model is still starting, and the server that finishes starting afterwards is
    /// dropped.
    #[test]
    fn work_mode_off_never_waits_for_a_load() {
        let (started_tx, started) = crossbeam_channel::unbounded();
        let (go_tx, go) = crossbeam_channel::unbounded();
        let fake = Fake::default();
        let rec = |model: &str| {
            let mut r = Recorded::load().unwrap();
            r.model = model.into();
            r
        };
        let models = Arc::new(Models::new(
            rec("small"),
            rec("e4b"),
            Box::new(SlowLauncher {
                fake: fake.clone(),
                started: started_tx,
                go,
            }),
        ));
        let clock = Arc::new(TestClock::new(Utc::now()));
        let life = Arc::new(Lifecycle::new(
            models.clone(),
            clock,
            || None,
            Role::Dictation,
        ));
        let l = life.clone();
        let on = std::thread::spawn(move || l.work_mode(true));
        started
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the load started");
        let (done_tx, done) = crossbeam_channel::unbounded();
        let l = life.clone();
        let off = std::thread::spawn(move || {
            l.work_mode(false);
            let _ = done_tx.send(());
        });
        let waited = done
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_err();
        go_tx.send(()).unwrap();
        off.join().unwrap();
        on.join().unwrap();
        assert!(!waited, "off waited for the launch");
        assert!(!models.loaded(Role::Dictation));
        assert_eq!(
            fake.running.load(Ordering::SeqCst),
            0,
            "the late server is dropped"
        );
    }

    fn slow_models(
        fake: &Fake,
    ) -> (
        Arc<Models>,
        crossbeam_channel::Receiver<()>,
        crossbeam_channel::Sender<()>,
    ) {
        let (started_tx, started) = crossbeam_channel::unbounded();
        let (go_tx, go) = crossbeam_channel::unbounded();
        let rec = |model: &str| {
            let mut r = Recorded::load().unwrap();
            r.model = model.into();
            r
        };
        let models = Arc::new(Models::new(
            rec("small"),
            rec("e4b"),
            Box::new(SlowLauncher {
                fake: fake.clone(),
                started: started_tx,
                go,
            }),
        ));
        (models, started, go_tx)
    }

    /// The app's work-mode hook: `set_work_mode` changes the state and returns, loading nothing;
    /// `settle_now` (on its own thread in the app) loads.
    #[test]
    fn set_work_mode_never_loads_inline() {
        let fake = Fake::default();
        let (models, started, go_tx) = slow_models(&fake);
        let life = Arc::new(Lifecycle::new(
            models.clone(),
            Arc::new(TestClock::new(Utc::now())),
            || None,
            Role::Dictation,
        ));
        life.set_work_mode(true);
        assert!(started.try_recv().is_err(), "no launch from the hook");
        go_tx.send(()).unwrap();
        life.settle_now();
        assert!(models.loaded(Role::Dictation));
        assert_eq!(fake.running.load(Ordering::SeqCst), 1);
        life.set_work_mode(false);
        assert_eq!(
            fake.running.load(Ordering::SeqCst),
            0,
            "an off unloads at once"
        );
    }

    /// The in-app download (1.1): a model that wasn't there when work mode came on loads when its
    /// files arrive; with work mode off nothing loads.
    #[test]
    fn model_files_that_arrive_are_loaded_if_work_mode_wants_them() {
        let H {
            fake, models, life, ..
        } = harness("e2b", "e4b", Role::Meeting);
        let life = Arc::new(life);
        fake.fails.lock().unwrap().insert("e2b".into());
        life.work_mode(true);
        fake.fails.lock().unwrap().clear();
        life.settle_now();
        assert!(!models.loaded(Role::Dictation), "not asked again by itself");
        life.files_arrived();
        life.wait_loads();
        assert!(models.loaded(Role::Dictation));
        life.work_mode(false);
        life.files_arrived();
        life.wait_loads();
        assert!(
            !models.loaded(Role::Dictation),
            "work mode off loads nothing"
        );
    }

    /// F-M3 for the hooks: an off that lands before the on's load runs leaves nothing to load.
    #[test]
    fn an_off_before_the_load_runs_loads_nothing() {
        let fake = Fake::default();
        let (models, _started, go_tx) = slow_models(&fake);
        let life = Lifecycle::new(
            models.clone(),
            Arc::new(TestClock::new(Utc::now())),
            || None,
            Role::Dictation,
        );
        go_tx.send(()).unwrap();
        life.set_work_mode(true);
        life.set_work_mode(false);
        life.settle_now();
        assert!(!models.loaded(Role::Dictation));
        assert!(fake.asked.lock().unwrap().is_empty(), "nothing launched");
    }

    /// Task 16's states: unloaded, loading while the launch runs, ready, and a failure with its
    /// reason; the watcher hears each change once.
    #[test]
    fn states_follow_the_load_and_are_told_once() {
        let fake = Fake::default();
        let (models, started, go_tx) = slow_models(&fake);
        let life = Arc::new(Lifecycle::new(
            models.clone(),
            Arc::new(TestClock::new(Utc::now())),
            || None,
            Role::Dictation,
        ));
        let told = Arc::new(Mutex::new(Vec::new()));
        let t = told.clone();
        life.watch(move |role, state| t.lock().unwrap().push((role, state.clone())));
        life.poll_states();
        assert_eq!(life.state(Role::Meeting), TextModelState::Unloaded);
        life.set_work_mode(true);
        let l = life.clone();
        let load = std::thread::spawn(move || l.settle_now());
        started
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(life.state(Role::Dictation), TextModelState::Loading);
        life.poll_states();
        go_tx.send(()).unwrap();
        load.join().unwrap();
        life.poll_states();
        life.poll_states();
        assert_eq!(
            *told.lock().unwrap(),
            [
                (Role::Dictation, TextModelState::Unloaded),
                (Role::Meeting, TextModelState::Unloaded),
                (Role::Dictation, TextModelState::Loading),
                (Role::Dictation, TextModelState::Ready),
            ]
        );
    }

    #[test]
    fn a_failed_notes_model_shows_its_reason() {
        let h = two();
        h.fake.fails.lock().unwrap().insert("e4b".into());
        h.life.work_mode(true);
        assert!(h.life.meeting_started().is_err());
        assert!(matches!(
            h.life.state(Role::Meeting),
            TextModelState::Failed { reason } if reason.contains("out of memory")
        ));
    }

    /// The files llama-server loads for `role` in `models` (`ModelFiles::recorded`): the model
    /// and its draft, if the role has one.
    fn role_files(
        roles: &whisper_ai::llm::Roles,
        role: Role,
        models: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        let files = whisper_ai::llm::ModelFiles::recorded(roles.get(role), models).unwrap();
        std::iter::once(files.model).chain(files.draft).collect()
    }

    fn put(files: &[std::path::PathBuf]) {
        for f in files {
            std::fs::write(f, b"x").unwrap();
        }
    }

    fn row(roles: &whisper_ai::llm::Roles, role: Role, models: &std::path::Path) -> TextModelInfo {
        let (d, m) = text_models_info(Some(roles), models, |_| TextModelState::Unloaded);
        match role {
            Role::Dictation => d.unwrap(),
            Role::Meeting => m.unwrap(),
        }
    }

    /// d155: each row is found at the exact paths its engine loads, with the real recorded roles.
    #[test]
    fn text_rows_are_found_at_the_engine_paths() {
        let roles = whisper_ai::llm::Roles::load().unwrap();
        assert!(
            roles.meeting.draft.is_some(),
            "the meeting model's draft is part of the check"
        );
        for role in [Role::Dictation, Role::Meeting] {
            let dir = tempfile::TempDir::new().unwrap();
            assert!(
                row(&roles, role, dir.path()).present == Some(false),
                "{role:?}: an empty folder"
            );
            put(&role_files(&roles, role, dir.path()));
            assert_eq!(
                row(&roles, role, dir.path()).present,
                Some(true),
                "{role:?}"
            );
        }
    }

    /// d155: a row is missing without any one of its files, or with a folder in a file's place.
    #[test]
    fn text_row_without_its_files_is_missing() {
        let roles = whisper_ai::llm::Roles::load().unwrap();
        for role in [Role::Dictation, Role::Meeting] {
            for gone in 0..role_files(&roles, role, std::path::Path::new("m")).len() {
                let dir = tempfile::TempDir::new().unwrap();
                let files = role_files(&roles, role, dir.path());
                put(&files);
                std::fs::remove_file(&files[gone]).unwrap();
                let shown = files[gone].display();
                assert!(
                    row(&roles, role, dir.path()).present == Some(false),
                    "{role:?} without {shown}"
                );
                std::fs::create_dir(&files[gone]).unwrap();
                assert!(
                    row(&roles, role, dir.path()).present == Some(false),
                    "{role:?}: a folder at {shown}"
                );
            }
        }
    }

    /// VC W-M2: the rows name the model's file (from manifest.toml) and find it in the folder,
    /// with the real recorded names.
    fn choices(h: &H, uses: Uses) {
        let roles = whisper_ai::llm::Roles::load().unwrap();
        let launches = Launches {
            writing: h.models.recorded(Role::Dictation),
            summary: h.models.recorded(Role::Meeting),
            rulesheet: Recorded {
                model: "C:/m/own.gguf".into(),
                draft: None,
                ..roles.meeting
            },
        };
        h.life.set_choices(uses, launches);
        h.life.settle_now();
    }

    /// A feature moved to another server loads nothing here, and counts as ready in work mode.
    #[test]
    fn a_feature_on_another_server_loads_no_model() {
        let h = two();
        let away = Uses {
            writing: false,
            summary: false,
            rulesheet: false,
        };
        choices(&h, away);
        assert_eq!(h.life.state(Role::Meeting), TextModelState::Unloaded);
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        assert_eq!(h.life.keybind(), Keybind::Ready);
        h.life.meeting_stopped(1);
        assert_eq!(
            h.life.rulesheet_due(Duration::zero()),
            Rulesheet::OnDictation
        );
        assert!(h.fake.asked.lock().unwrap().is_empty());
        for role in [Role::Dictation, Role::Meeting] {
            assert!(h.life.ready(role) && h.life.failed(role).is_none());
            assert_eq!(h.life.state(role), TextModelState::Ready);
        }
        // Back to built in: the dictation model loads at once.
        h.life.summary_finished(1);
        choices(&h, Uses::default());
        assert!(h.models.loaded(Role::Dictation) && !h.models.loaded(Role::Meeting));
    }

    /// Only the summaries moved away: a meeting takes nothing from dictation.
    #[test]
    fn dictation_stays_loaded_in_a_meeting_whose_summary_runs_elsewhere() {
        let h = two();
        choices(
            &h,
            Uses {
                summary: false,
                ..Uses::default()
            },
        );
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        assert!(h.models.loaded(Role::Dictation) && !h.models.loaded(Role::Meeting));
    }

    /// The rulesheet's own file loads for its run only; a meeting gets the summary's model.
    #[test]
    fn the_rulesheets_own_file_loads_only_for_its_run() {
        let h = harness("small", "e4b", Role::Meeting);
        choices(&h, Uses::default());
        h.life.work_mode(true);
        let summary = h.models.recorded(Role::Meeting).model;
        let idle = Duration::minutes(5);
        assert_eq!(h.life.rulesheet_due(idle), Rulesheet::OnMeeting);
        assert_eq!(h.models.recorded(Role::Meeting).model, "C:/m/own.gguf");
        assert!(h.models.loaded(Role::Meeting));
        h.life.meeting_started().unwrap();
        assert_eq!(h.models.recorded(Role::Meeting).model, summary);
        assert!(h.models.loaded(Role::Meeting));
        assert_eq!(*h.fake.asked.lock().unwrap().last().unwrap(), summary);
    }

    #[test]
    fn text_models_info_has_two_rows() {
        let dir = tempfile::TempDir::new().unwrap();
        let roles = whisper_ai::llm::Roles::load().unwrap();
        let state = |role| match role {
            Role::Dictation => TextModelState::Ready,
            Role::Meeting => TextModelState::Unloaded,
        };
        let (d, m) = text_models_info(Some(&roles), dir.path(), state);
        let (d, m) = (d.unwrap(), m.unwrap());
        assert_eq!(
            (d.present, m.present),
            (Some(false), Some(false)),
            "an empty folder"
        );
        let file = whisper_ai::llm::Recorded::file(&roles.meeting.model).unwrap();
        assert_eq!(m.model, file);
        assert!(file.ends_with(".gguf"), "{file}");
        put(&role_files(&roles, Role::Meeting, dir.path()));
        let (d, m) = text_models_info(Some(&roles), dir.path(), state);
        let (d, m) = (d.unwrap(), m.unwrap());
        assert_eq!(m.present, Some(true));
        assert_eq!(
            (d.status, m.status),
            (TextModelState::Ready, TextModelState::Unloaded)
        );
        assert_eq!(d.shared, roles.dictation.model == roles.meeting.model);
        assert_eq!(d.present, Some(d.model == m.model));
        assert_eq!(
            text_models_info(None, dir.path(), |_| TextModelState::Unloaded),
            (None, None)
        );
    }

    /// VC W-M1: a meeting start returns while the notes model is still starting; the load runs
    /// on its own thread, and the dictation model unloads at once.
    #[test]
    fn meeting_started_soon_never_waits_for_the_load() {
        let fake = Fake::default();
        let (models, started, go_tx) = slow_models(&fake);
        let life = Arc::new(Lifecycle::new(
            models.clone(),
            Arc::new(TestClock::new(Utc::now())),
            || None,
            Role::Dictation,
        ));
        go_tx.send(()).unwrap();
        life.work_mode(true);
        started.recv().unwrap();
        let t = std::time::Instant::now();
        life.meeting_started_soon();
        let waited = t.elapsed();
        started
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the notes model is starting");
        assert!(
            waited < std::time::Duration::from_millis(500),
            "start waited {waited:?}"
        );
        assert!(
            !models.loaded(Role::Dictation),
            "the dictation model unloaded at once"
        );
        assert_eq!(life.state(Role::Meeting), TextModelState::Loading);
        go_tx.send(()).unwrap();
        life.wait_loads();
        assert_eq!(life.state(Role::Meeting), TextModelState::Ready);
    }

    /// No supervisor in the app: the load fails with the reason, never "loading" (F-M2).
    #[test]
    fn no_supervisor_is_a_reported_load_failure() {
        let rec = |model: &str| {
            let mut r = Recorded::load().unwrap();
            r.model = model.into();
            r
        };
        let models = Arc::new(Models::new(
            rec("small"),
            rec("e4b"),
            Box::new(NoLauncher("no process supervisor for llama-server".into())),
        ));
        let life = Lifecycle::new(
            models,
            Arc::new(TestClock::new(Utc::now())),
            || None,
            Role::Dictation,
        );
        life.work_mode(true);
        assert!(life
            .failed(Role::Dictation)
            .is_some_and(|why| why.contains("no process supervisor")));
        assert!(!life.ready(Role::Dictation));
    }

    /// VC-M-M2 (lead ruling): after a meeting stops, while its summary is pending, the keybind
    /// takes rule 3's path, so a dictation job can route. Two models and one shared model.
    #[test]
    fn keybind_while_summary_pending_loads_dictation_model() {
        for h in [two(), harness("e4b", "e4b", Role::Dictation)] {
            h.life.work_mode(true);
            h.life.meeting_started().unwrap();
            h.life.meeting_stopped(7);
            assert_eq!(h.loaded(), (false, true));
            assert_eq!(h.life.keybind(), Keybind::Ready);
            assert_eq!(
                h.loaded(),
                (true, true),
                "dictation routes; the summary keeps its model"
            );
            h.life.summary_finished(7);
            assert_eq!(h.loaded(), (true, false));
        }
    }

    /// VC-M-M2: the memory check applies in that window too.
    #[test]
    fn keybind_while_summary_pending_low_memory_offers_plain() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.meeting_stopped(7);
        *h.free.lock().unwrap() = Some(1_000_000_000);
        assert_eq!(h.life.keybind(), Keybind::LowMemory);
        assert_eq!(h.loaded(), (false, true));
    }

    /// The keybind's model from a summary window doesn't carry into the next meeting (rule 2).
    #[test]
    fn next_meeting_unloads_the_summary_windows_keybind_model() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.meeting_stopped(7);
        h.life.keybind();
        h.life.meeting_started().unwrap();
        assert_eq!(h.loaded(), (false, true));
    }

    /// VC-M-L3: a server that starts, then never answers, is reported as failed (F-M2), not as
    /// loading forever.
    #[test]
    fn a_server_that_never_answers_is_reported_failed() {
        let h = two();
        h.fake.unhealthy.lock().unwrap().insert("small".into());
        h.life.work_mode(true);
        assert!(!h.life.ready(Role::Dictation));
        assert_eq!(
            h.life.failed(Role::Dictation).as_deref(),
            Some("llama-server exited while loading")
        );
    }

    /// vc-llm-loadexit-L1: a meeting model whose server exits while loading is launched once more at
    /// each explicit ask (here a summary retry), and never by the events in between (no spawn loop).
    #[test]
    fn vc_llm_loadexit_l1_a_load_that_exited_is_retried_once_per_ask() {
        let h = two();
        h.fake.unhealthy.lock().unwrap().insert("e4b".into());
        h.life.work_mode(true);
        h.life.summary_needed(1).unwrap();
        // Control: the meeting model's load was tried once and exited.
        assert_eq!(
            (h.asked("e4b"), h.life.failed(Role::Meeting).as_deref()),
            (1, Some("llama-server exited while loading")),
            "control: the load exited"
        );
        let events = |h: &H| {
            h.life.dictation_session(true);
            h.life.dictation_session(false);
            h.life.tick();
            h.life.poll_states();
            h.life.settle_now();
        };
        events(&h);
        assert_eq!(h.asked("e4b"), 1, "no relaunch without an ask");
        h.life.summary_needed(1).unwrap();
        assert_eq!(h.asked("e4b"), 2, "an explicit ask launches it once more");
        events(&h);
        assert_eq!(h.asked("e4b"), 2, "still no loop");
        h.fake.unhealthy.lock().unwrap().clear();
        h.life.summary_needed(1).unwrap();
        assert_eq!(
            (h.asked("e4b"), h.life.state(Role::Meeting)),
            (3, TextModelState::Ready),
            "the next ask's load can succeed"
        );
        assert_eq!(h.running(), 1, "the failed server is dropped");
    }

    #[test]
    fn work_mode_on_loads_only_dictation_model() {
        let h = two();
        h.life.work_mode(true);
        assert_eq!(h.loaded(), (true, false));
        assert_eq!(*h.fake.started.lock().unwrap(), ["small"]);
    }

    #[test]
    fn meeting_start_loads_meeting_and_unloads_dictation() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        assert_eq!(h.loaded(), (false, true));
        assert_eq!(h.running(), 1);
    }

    #[test]
    fn meeting_start_waits_for_open_dictation() {
        let h = two();
        h.life.work_mode(true);
        h.life.dictation_session(true);
        h.life.meeting_started().unwrap();
        assert_eq!(h.loaded(), (true, true), "the open session keeps its model");
        h.life.dictation_session(false);
        assert_eq!(h.loaded(), (false, true), "unloaded right after it closes");
    }

    #[test]
    fn keybind_in_meeting_loads_dictation_model() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        assert_eq!(h.life.keybind(), Keybind::Ready);
        assert_eq!(h.loaded(), (true, true));
    }

    #[test]
    fn dictation_model_unloads_after_5_min_in_meeting() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.keybind();
        h.life.dictation_session(true);
        h.advance(Duration::minutes(10));
        h.life.tick();
        assert!(h.loaded().0, "not while a session is open");
        h.life.dictation_session(false);
        h.advance(Duration::minutes(4));
        h.life.tick();
        assert!(h.loaded().0, "4 min after the session closed");
        h.advance(Duration::minutes(1));
        h.life.tick();
        assert_eq!(h.loaded(), (false, true));
    }

    #[test]
    fn keybind_in_meeting_low_memory_offers_plain() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        *h.free.lock().unwrap() = Some(1_000_000_000);
        assert_eq!(h.life.keybind(), Keybind::LowMemory);
        assert_eq!(h.loaded(), (false, true), "nothing loaded");
    }

    #[test]
    fn meeting_model_unloads_after_final_summary() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.meeting_stopped(7);
        assert_eq!(
            h.loaded(),
            (false, true),
            "the final summary runs on the loaded model"
        );
        h.life.summary_finished(7);
        assert!(!h.loaded().1);
    }

    #[test]
    fn meeting_model_unloads_on_summary_failure_or_discard() {
        // A failed summary ends with `summary_finished` (Meetings' fail path); a discard will end
        // the same way once Meetings has one (VC-M-L2).
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.meeting_stopped(7);
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
    }

    #[test]
    fn dictation_model_reloads_after_meeting() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.keybind();
        h.life.meeting_stopped(7);
        assert_eq!(
            h.loaded(),
            (false, true),
            "the meeting's end unloads the keybind's model"
        );
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
        assert_eq!(h.running(), 1);
    }

    #[test]
    fn pending_summary_after_crash_loads_then_unloads() {
        let h = two();
        h.life.work_mode(true);
        h.life.summary_needed(7).unwrap();
        assert_eq!(h.loaded(), (false, true));
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
    }

    #[test]
    fn rulesheet_on_meeting_model_loads_when_idle_then_unloads() {
        let h = harness("small", "e4b", Role::Meeting);
        assert_eq!(
            h.life.rulesheet_due(Duration::minutes(5)),
            Rulesheet::NotNow,
            "work mode off"
        );
        h.life.work_mode(true);
        assert_eq!(
            h.life.rulesheet_due(Duration::seconds(30)),
            Rulesheet::NotNow,
            "queue busy"
        );
        h.life.meeting_started().unwrap();
        assert_eq!(
            h.life.rulesheet_due(Duration::minutes(5)),
            Rulesheet::NotNow,
            "a meeting"
        );
        h.life.meeting_stopped(7);
        h.life.summary_finished(7);
        assert_eq!(
            h.life.rulesheet_due(Duration::seconds(60)),
            Rulesheet::OnMeeting
        );
        assert_eq!(h.loaded(), (true, true));
        h.life.rulesheet_finished();
        assert_eq!(h.loaded(), (true, false));

        let on_dictation = two();
        on_dictation.life.work_mode(true);
        assert_eq!(
            on_dictation.life.rulesheet_due(Duration::zero()),
            Rulesheet::OnDictation
        );
        assert_eq!(on_dictation.loaded(), (true, false));
    }

    #[test]
    fn work_mode_off_unloads_both() {
        let h = two();
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        h.life.keybind();
        assert_eq!(h.running(), 2);
        // A manual off wins over the meeting's hold: both unload, the summary waits.
        h.life.work_mode(false);
        assert_eq!((h.loaded(), h.running()), ((false, false), 0));
        h.life.meeting_stopped(7);
        assert_eq!(
            h.running(),
            0,
            "the waiting summary loads nothing with work mode off"
        );
        h.life.work_mode(true);
        assert_eq!(
            h.loaded(),
            (false, true),
            "the next on loads the meeting model for it"
        );
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
    }

    #[test]
    fn same_model_for_both_roles_runs_one_server() {
        let h = harness("e4b", "e4b", Role::Dictation);
        h.life.work_mode(true);
        h.life.meeting_started().unwrap();
        *h.free.lock().unwrap() = Some(0);
        assert_eq!(h.life.keybind(), Keybind::Ready, "shared: no memory needed");
        h.life.meeting_stopped(7);
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
        assert_eq!(h.running(), 1);
        assert_eq!(*h.fake.started.lock().unwrap(), ["e4b"], "nothing reloaded");
    }

    #[test]
    fn meeting_model_load_failure_keeps_transcript() {
        let h = two();
        h.fake.fails.lock().unwrap().insert("e4b".into());
        h.life.work_mode(true);
        let err = h.life.meeting_started().unwrap_err();
        assert!(err.contains("meeting model didn't load"), "{err}");
        assert_eq!(
            h.life.failed(Role::Meeting).as_deref(),
            Some("out of memory")
        );
        assert_eq!(h.life.failed(Role::Dictation), None);
        assert!(!h.loaded().1);
        assert_eq!(h.asked("e4b"), 1);
        // The meeting still records and dictates; the meeting model isn't retried in a loop.
        assert_eq!(h.life.keybind(), Keybind::Ready);
        h.life.tick();
        h.life.meeting_stopped(7);
        assert_eq!(h.asked("e4b"), 1, "no retry loop");
        // The user retries the waiting summary once memory is free: one summary, not two.
        h.fake.fails.lock().unwrap().clear();
        h.life.summary_needed(7).unwrap();
        assert!(h.loaded().1);
        h.life.summary_finished(7);
        assert_eq!(h.loaded(), (true, false));
    }
}
