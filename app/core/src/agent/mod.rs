//! The agent host (phase 3, G3-CORE): the Node sidecar's life (work mode only), the approvals that
//! feed the icon's badge, the dashboard store, scheduled jobs and shortcuts.

pub mod approvals;
pub mod blocks;
pub mod browser_app;
pub mod dashboard;
pub mod history;
pub mod host;
pub mod icon;
pub mod jobs;
pub mod key;
pub mod lessons;
pub mod protocol;
pub mod quick;
pub mod repeat;
pub mod save;
pub mod session_files;
pub mod sidecar;
pub mod steps;
pub mod table;
mod target;
pub mod threads;
pub mod tools;

use crate::ai_config::AiFeature;
use anyhow::{anyhow, bail, Context as _};
use browser_app::BrowserApp;
use chrono::Utc;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Listener as _, Manager, Runtime};
use tauri_specta::Event as _;

use crate::ipc::agent::{
    AgentEvent, AgentJobs, AgentStateBadge, ChatSent, Dashboard, DashboardOp, JobRow, LogRow,
    QuickRead, RequestRow, SaveKind, Shortcut, ThreadRow, ThreadView,
};
use crate::workmode::WorkMode;
use host::Host;
use sidecar::Sidecar;

/// The environment variable that holds the user's Anthropic key (t8 global constraints).
pub use key::KEY_VAR;

/// The agent sidecar and approvals state, managed from startup by `crate::manage_feature_state`.
/// The database opens on first use (`user_data_dir()/whisper.db`, shared with D1-RUNTIME's `Db`).
/// vb-b4-L1 (a): told what wasn't saved, in the user's words, and its cause.
type LostSink = Box<dyn Fn(String, String) + Send + Sync>;

pub struct AgentState {
    inner: Mutex<Option<Inner>>,
    /// Bumped at every work-mode change, so threads of an earlier run stop.
    run: AtomicU64,
    /// Tests only: the sidecar's folder, instead of `sidecar::agent_dir`'s rule.
    agent_dir: Option<PathBuf>,
    /// Tests only: where the fetched program is.
    #[cfg(test)]
    program: Option<PathBuf>,
    /// Tests only: what the fetched files must hash to.
    #[cfg(test)]
    pins: Option<sidecar::Pins>,
    /// vb-b4-L1 (a): where what the agent couldn't save is told (`report_lost_to`: the app's
    /// write-failed notice).
    lost_sink: std::sync::OnceLock<LostSink>,
    /// Where the key is read at each start (the registry and the process env; a fake in tests).
    keys: Arc<dyn key::KeySource>,
    /// The variable the key is read from: `KEY_VAR`, or a test-only name (VB's L3 test).
    key_var: String,
    /// What `ai_config::agent_start` answers, asked at each start (today's agent in tests).
    choice: ChoiceSource,
    /// Work mode is on, so a start that was refused is tried again when the choice changes.
    wanted: AtomicBool,
    /// Daylight: what the `agent-quick` event last carried.
    quick_sent: Mutex<Option<QuickRead>>,
    /// BrowserOS on this PC. One, so work mode's start and a job's never both start it.
    browser: Arc<BrowserApp>,
}

type ChoiceSource = Arc<dyn Fn() -> target::Running + Send + Sync>;

/// The choice in Settings, AI models.
fn saved_choice() -> ChoiceSource {
    Arc::new(|| target::running(crate::ai_config::agent_start()))
}

/// Before the user chooses anything.
fn todays_choice() -> ChoiceSource {
    Arc::new(|| Ok((AiFeature::Agent.default_choice(), None)))
}

/// Setup, before `wire`: a changed choice takes effect at once.
pub fn follow_ai_choice(app: &AppHandle) {
    let h = app.clone();
    app.listen_any(crate::ai_config::CHANGED, move |_| {
        // Off the emitting thread: stopping and starting take the agent's lock.
        let h = h.clone();
        std::thread::spawn(move || h.state::<AgentState>().choice_changed(&h));
    });
}

impl Default for AgentState {
    fn default() -> Self {
        AgentState {
            inner: Mutex::new(None),
            run: AtomicU64::new(0),
            agent_dir: None,
            #[cfg(test)]
            program: None,
            #[cfg(test)]
            pins: None,
            lost_sink: std::sync::OnceLock::new(),
            keys: key::system(),
            key_var: KEY_VAR.into(),
            choice: saved_choice(),
            wanted: AtomicBool::new(false),
            quick_sent: Mutex::new(None),
            browser: Arc::new(BrowserApp::system()),
        }
    }
}

/// A5: "Open BrowserOS with work mode" (default on).
pub const BROWSER_SETTING: &str = "open_browser_with_work_mode";

/// The main window's page for the agent (the tray's items and the keybind open it).
pub const PAGE: &str = "agent";

/// The main-window page a tray item opens, for the agent's two items (t6-24: they reached nothing).
pub fn tray_page(id: &str) -> Option<&'static str> {
    matches!(id, "agent" | "agent_requests").then_some(PAGE)
}

/// Turns the agent on and off with work mode (t6-24: nothing called `set_work_mode`, so the agent
/// never started). The agent's step never stops work mode turning on: a panic in it is caught and
/// logged here (work mode's own catch would end the switch at Off), and a failed start shows only on
/// the agent's icon and page.
pub fn follow_work_mode(wm: &WorkMode, switch: impl Fn(bool) + Send + Sync + 'static) {
    let switch = Arc::new(switch);
    let on = switch.clone();
    wm.on_activate(move || guarded(|| on(true)));
    wm.on_deactivate(move || guarded(|| switch(false)));
}

fn guarded(f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        log::error!("agent: switching with work mode panicked; work mode carries on without it");
    }
}

/// Connects the app's agent to its work mode (called once from setup, after the work-mode state is
/// managed): work mode on starts the sidecar, off stops it.
pub fn wire<R: Runtime>(app: &AppHandle<R>) {
    let h = app.clone();
    follow_work_mode(&app.state::<WorkMode>(), move |on| {
        h.state::<AgentState>().set_work_mode(&h, on)
    });
}

/// vb-b4-L1 (a): what the agent couldn't save or delete is told as the app's write-failed notice
/// (d197), not only logged. Called once from setup, next to `wire`.
pub fn report_lost_to(app: &AppHandle) {
    let notices = app.clone();
    app.state::<AgentState>()
        .set_lost_sink(move |lost, cause| crate::notices::write_failed(&notices, lost, cause));
}

struct Inner {
    host: Host,
    data: PathBuf,
    process: Option<Sidecar>,
    /// What `process` was started with, so a changed choice is seen.
    launched: Option<target::Start>,
    /// t6-30: when the running sidecar was woken for a scheduled job with work mode off.
    wake: Option<chrono::DateTime<Utc>>,
    /// P0 item 6: when this Whisper started, so a missed run says whether Whisper was closed.
    started: chrono::DateTime<Utc>,
    /// vb-hunt-a-M7: the jobs opened in the app this run, newest last (at most `OPENED_KEPT`): the
    /// Jobs list keeps them past its newest 100, so an open detail doesn't shut once it is seen.
    opened: Vec<String>,
    /// vc-hunt-L23: the last sidecar stopped, while it may still be up (saving, for up to
    /// STOP_GRACE). A new one doesn't start until it has gone, so no job runs in two at once.
    stopping: Option<Arc<AtomicBool>>,
}

impl Inner {
    /// The agent's state on `data` (its database, shared with the app's `Db`, the sidecar's
    /// `--data` and working folder, and its jobs' files) and `docs` (the notes folder). `at` and
    /// the first use (`with_any`, on `store::user_data_dir()`) both open here.
    fn open(data: &Path, docs: &Path, browser: Arc<BrowserApp>) -> anyhow::Result<Inner> {
        std::fs::create_dir_all(data).context("data folder")?;
        let conn = open_db(&data.join("whisper.db")).context("database")?;
        // The key is read at each start (`start_key`), not here.
        let mut host = Host::new(conn, docs.join("notes"), None).with_data(data);
        host.set_browser(browser);
        // d305: before anything reads the chats; the wake loop opens this as Whisper starts.
        if let Err(e) = host.threads_purge_at_start(Utc::now()) {
            log::warn!("agent: removing deleted chats at start failed: {e}");
        }
        Ok(Inner {
            host,
            data: data.to_path_buf(),
            process: None,
            launched: None,
            wake: None,
            started: Utc::now(),
            opened: Vec::new(),
            stopping: None,
        })
    }

    /// vc-hunt-L23: whether the last stopped sidecar may still be up.
    fn old_sidecar_up(&self) -> bool {
        self.stopping
            .as_ref()
            .is_some_and(|gone| !gone.load(Ordering::SeqCst))
    }
}

/// vb-hunt-a-M7: how many opened jobs the Jobs list keeps past its newest 100.
const OPENED_KEPT: usize = 20;

/// d195: the status a running job shows in the Jobs list while the sidecar has said nothing about it
/// for `host::SILENT_AFTER`. Shown only: the stored status stays "running".
pub const NOT_RESPONDING: &str = "not_responding";

/// t6-30 (decision 66): the setting "Run scheduled jobs when work mode is off", default on.
pub const WAKE_SETTING: &str = "run_scheduled_when_off";
/// t6-30: a woken run stops when its job ends, or after this long.
pub const WAKE_CAP_MINUTES: i64 = 10;
/// t6-31-be §C: the Windows notices already shown (`agent_notify::Shown::to_store`), as JSON.
pub const NOTICES_SETTING: &str = "notices_shown";

type TrayHook = Box<dyn Fn(Option<String>, u32) + Send + Sync>;
static TRAY_HOOK: std::sync::OnceLock<TrayHook> = std::sync::OnceLock::new();

/// t6-30: how the agent's line reaches the tray (set once at setup; tests have none).
pub fn set_tray_hook(f: TrayHook) {
    let _ = TRAY_HOOK.set(f);
}

fn tray_note(note: Option<String>, waiting: u32) {
    if let Some(f) = TRAY_HOOK.get() {
        f(note, waiting);
    }
}

/// What the minute's wake check decided.
enum WakeStep {
    Nothing,
    Start,
    Stop,
    Note(String, u32),
    Missed,
}

fn open_db(path: &Path) -> anyhow::Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(crate::store::migrations::BUSY_TIMEOUT)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    crate::store::migrations::apply_all(&mut conn)?;
    Ok(conn)
}

/// Whether the key is set (first-run onboarding), where the next start reads it (`key::read`: the
/// user-level env, then the process's). Only a yes or no ever leaves: never the key or any part of it.
pub fn key_present() -> bool {
    present(key::read(key::system().as_ref(), KEY_VAR).as_deref())
}

fn present(value: Option<&str>) -> bool {
    value.is_some_and(|k| !k.trim().is_empty())
}

impl AgentState {
    /// An agent state on explicit folders (tests, and D1-RUNTIME if it wants to own the paths).
    pub fn at(data: &Path, docs: &Path) -> anyhow::Result<AgentState> {
        let browser = Arc::new(BrowserApp::system());
        Ok(AgentState {
            inner: Mutex::new(Some(Inner::open(data, docs, browser.clone())?)),
            run: AtomicU64::new(0),
            agent_dir: None,
            #[cfg(test)]
            program: None,
            #[cfg(test)]
            pins: None,
            lost_sink: std::sync::OnceLock::new(),
            keys: key::system(),
            key_var: KEY_VAR.into(),
            choice: todays_choice(),
            wanted: AtomicBool::new(false),
            quick_sent: Mutex::new(None),
            browser,
        })
    }

    /// Tests only: this browser instead of the PC's.
    #[cfg(test)]
    pub(crate) fn with_browser(mut self, browser: Arc<BrowserApp>) -> Self {
        if let Ok(Some(inner)) = self.inner.get_mut() {
            inner.host.set_browser(browser.clone());
        }
        self.browser = browser;
        self
    }

    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> Result<T, String> {
        self.with_any(|i| Ok(f(i))).map_err(|e| format!("{e:#}"))
    }

    /// d197: `with` for the user's changes, keeping the error's type, so `offmain::saving` can tell
    /// the database or the disk failing (the change wasn't saved: the user is told) from a refusal.
    fn with_any<T>(&self, f: impl FnOnce(&mut Inner) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow!("the agent state is poisoned"))?;
        if guard.is_none() {
            // d200: the one resolver, so a portable copy's agent stays in its portable folder.
            let data = crate::store::user_data_dir();
            let docs = crate::store::user_docs_dir();
            *guard = Some(Inner::open(&data, &docs, self.browser.clone())?);
        }
        let inner = guard.as_mut().expect("opened above");
        let out = f(inner);
        // vb-b4-L1 (a): told after the agent's lock is let go.
        let lost = inner.host.take_lost();
        drop(guard);
        if let Some(sink) = self.lost_sink.get() {
            for (what, cause) in lost {
                sink(what, cause);
            }
        }
        out
    }

    /// vb-b4-L1 (a): where what the agent couldn't save is told (the app's write-failed notice;
    /// `report_lost_to`).
    pub fn set_lost_sink(&self, sink: impl Fn(String, String) + Send + Sync + 'static) {
        if self.lost_sink.set(Box::new(sink)).is_err() {
            log::warn!("agent: the lost-write sink is set already");
        }
    }

    pub fn state(&self) -> Result<AgentStateBadge, String> {
        self.with(|i| i.host.state())
    }

    pub fn requests(&self) -> Result<Vec<RequestRow>, String> {
        self.with(|i| approvals::pending(i.host.conn(), Utc::now()).map_err(|e| e.to_string()))?
    }

    pub fn decide(&self, id: &str, allow: bool) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| i.host.decide(id, allow, Utc::now()))
    }

    pub fn log(&self, limit: u32) -> Result<Vec<LogRow>, String> {
        self.with(|i| {
            let mut stmt = i
                .host
                .conn()
                .prepare("SELECT id, job, at, text FROM agent_log ORDER BY id DESC LIMIT ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([limit.min(1000)], |r| {
                    Ok(LogRow {
                        id: r.get(0)?,
                        job: r.get(1)?,
                        at: approvals::rfc3339(r.get(2)?),
                        text: r.get(3)?,
                    })
                })
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(|e| e.to_string())?;
            Ok(rows)
        })?
    }

    pub fn jobs(&self) -> Result<AgentJobs, String> {
        self.with(|i| {
            // vb-hunt-a-M7: past the newest 100, what the badge, notices and user open.
            let mut listed =
                jobs::listed(i.host.conn(), 100, &i.opened).map_err(|e| e.to_string())?;
            // d195: a running job silent for 3 minutes shows as Not responding (still running).
            let silent = i.host.not_responding(Utc::now());
            for j in listed.iter_mut().filter(|j| silent.contains(&j.id)) {
                j.status = NOT_RESPONDING.to_string();
            }
            Ok(AgentJobs {
                schedules: jobs::schedules(i.host.conn()).map_err(|e| e.to_string())?,
                jobs: listed,
                spent_usd: jobs::spent(i.host.conn()).map_err(|e| e.to_string())?,
                missed: jobs::missed(i.host.conn(), i.started).map_err(|e| e.to_string())?,
                spent_today_usd: jobs::spent_today(i.host.conn(), Utc::now())
                    .map_err(|e| e.to_string())?,
                spend_cap_usd: jobs::spend_cap(i.host.conn()),
            })
        })?
    }

    pub fn shortcuts(&self) -> Result<Vec<Shortcut>, String> {
        self.with(|i| {
            let mut stmt = i
                .host
                .conn()
                .prepare("SELECT name, steps FROM shortcuts ORDER BY name")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(Shortcut {
                        name: r.get(0)?,
                        steps: r.get(1)?,
                    })
                })
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(|e| e.to_string())?;
            Ok(rows)
        })?
    }

    /// The user saves a shortcut in the editor (their own change, so no approval).
    pub fn save_shortcut(&self, name: &str, steps: &str) -> anyhow::Result<()> {
        let (name, steps) = (name.trim(), steps.trim());
        if name.is_empty() || name.chars().count() > 60 {
            bail!("A shortcut name is 1 to 60 characters.");
        }
        if steps.is_empty() || steps.len() > 4000 {
            bail!("A shortcut's steps are 1 to 4000 characters.");
        }
        self.with_any(|i| tools::save_shortcut(i.host.conn(), name, steps))
    }

    /// t6-27 G13: the user cancels a repeating job from the Scheduled tab (their own click: no
    /// approval). It is kept as history; its queued runs are cancelled.
    pub fn cancel_schedule(&self, id: i64) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            let (done, events) = i.host.cancel_schedule(id, Utc::now())?;
            if !done {
                bail!("No repeating job {id}.");
            }
            Ok(events)
        })
    }

    pub fn delete_shortcut(&self, name: &str) -> anyhow::Result<()> {
        self.with_any(|i| {
            crate::store::migrations::drop_backup_of(i.host.conn())?;
            i.host
                .conn()
                .execute("DELETE FROM shortcuts WHERE name = ?1", [name.trim()])?;
            Ok(())
        })
    }

    pub fn dashboard(&self, tab: Option<i64>) -> Result<Dashboard, String> {
        self.with(|i| dashboard::get(i.host.conn(), tab).map_err(|e| e.to_string()))?
    }

    /// The user's dashboard change. Errors are the op codes; d197: the database failing is kept as
    /// a storage error, so the command tells the user the change wasn't saved.
    pub fn apply(&self, op: &DashboardOp) -> anyhow::Result<(Option<i64>, Vec<AgentEvent>)> {
        self.with_any(|i| {
            i.host.ui_op_typed(op, Utc::now()).map_err(|e| match e {
                blocks::OpError::Storage(_) => anyhow::Error::new(std::io::Error::other(e.code())),
                e => anyhow!(e.code()),
            })
        })
    }

    /// Runs a failed job's own text again (decision 19: Retry carries no job text).
    pub fn retry_job(&self, block_id: i64, job_id: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            let (_, events) = i.host.retry_job(block_id, job_id, Utc::now())?;
            Ok(events)
        })
    }

    pub fn send_job(&self, text: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            let (_, events) = i.host.send_job(text, Utc::now())?;
            Ok(events)
        })
    }

    /// d264 chat: a message in a chat (`None` starts one).
    pub fn chat_send(
        &self,
        thread: Option<&str>,
        text: &str,
    ) -> anyhow::Result<(ChatSent, Vec<AgentEvent>)> {
        self.with_any(|i| {
            let (thread, job, events) = i.host.chat_send(thread, text, Utc::now())?;
            Ok((ChatSent { thread, job }, events))
        })
    }

    /// CL-3: a reply to an ended job (`Host::job_reply`).
    pub fn job_reply(&self, job: &str, text: &str) -> anyhow::Result<(ChatSent, Vec<AgentEvent>)> {
        self.with_any(|i| {
            let (thread, job, events) = i.host.job_reply(job, text, Utc::now())?;
            Ok((ChatSent { thread, job }, events))
        })
    }

    /// d264 chat: the file name to offer in the Save dialog; errs when the job has no such table.
    pub fn save_prepare(
        &self,
        job: &str,
        table: usize,
        order: Option<&[u32]>,
    ) -> anyhow::Result<String> {
        self.with_any(|i| i.host.save_prepare(job, table, order))
    }

    /// d264 chat: opens the Save card (see `Host::save_open`).
    pub fn save_open(
        &self,
        job: &str,
        table: usize,
        kind: SaveKind,
        target: Option<&Path>,
        order: Option<&[u32]>,
    ) -> anyhow::Result<(String, Vec<AgentEvent>)> {
        self.with_any(|i| {
            i.host
                .save_open(job, table, kind, target, order, Utc::now())
        })
    }

    /// Daylight: the quick select's one read.
    pub fn quick(&self) -> Result<QuickRead, String> {
        self.with(|i| quick::read(i.host.conn()).map_err(|e| e.to_string()))?
    }

    /// Sends `agent-quick` when what it carries has changed. Never call it with the agent's lock
    /// held. `quick_sent` is held until the event is out, so a later change can't be overtaken.
    pub fn tell_quick<R: Runtime>(&self, app: &AppHandle<R>) {
        let Ok(mut sent) = self.quick_sent.lock() else {
            return;
        };
        let now = match self.quick() {
            Ok(now) => now,
            Err(e) => return log::warn!("agent: the quick select couldn't be read: {e}"),
        };
        if sent.as_ref() == Some(&now) {
            return;
        }
        if let Err(e) = now.emit(app) {
            return log::warn!("agent: emitting an event failed: {e}");
        }
        *sent = Some(now);
    }

    /// d264 chat: the chats, the one used last first.
    pub fn threads(&self) -> Result<Vec<ThreadRow>, String> {
        self.with(|i| threads::list(i.host.conn()).map_err(|e| e.to_string()))?
    }

    /// d264 chat: one chat and its messages.
    pub fn thread(&self, thread: &str) -> Result<ThreadView, String> {
        self.with(|i| match threads::get(i.host.conn(), thread) {
            Ok(Some(view)) => Ok(view),
            Ok(None) => Err("That chat isn't there any more.".to_string()),
            Err(e) => Err(e.to_string()),
        })?
    }

    pub fn thread_rename(&self, thread: &str, title: &str) -> anyhow::Result<()> {
        self.with_any(|i| {
            anyhow::ensure!(
                threads::rename(i.host.conn(), thread, title, Utc::now())?,
                "That chat isn't there any more."
            );
            Ok(())
        })
    }

    pub fn thread_delete(&self, thread: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| i.host.thread_delete(thread, Utc::now()))
    }

    pub fn thread_undelete(&self, thread: &str) -> anyhow::Result<()> {
        self.with_any(|i| i.host.thread_undelete(thread, Utc::now()))
    }

    /// Where the app's download puts the agent's program.
    fn fetched_program(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(p) = &self.program {
            return p.clone();
        }
        sidecar::program_path(&whisper_ai::models::models_dir())
    }

    /// What the fetched files must hash to.
    fn pins(&self) -> sidecar::Pins {
        #[cfg(test)]
        if let Some(p) = &self.pins {
            return p.clone();
        }
        sidecar::Pins::built_in()
    }

    /// Tests only: look for the fetched program at `path`, never in the real models folder.
    #[cfg(test)]
    pub(crate) fn with_program(mut self, path: &Path, pins: sidecar::Pins) -> Self {
        self.program = Some(path.to_path_buf());
        self.pins = Some(pins);
        self
    }

    /// Tests only: run the sidecar from `dir`.
    #[cfg(test)]
    pub(crate) fn with_agent_dir(mut self, dir: &Path) -> Self {
        self.agent_dir = Some(dir.to_path_buf());
        self
    }

    /// Tests only: read the key from `keys`, never the real registry.
    #[cfg(test)]
    pub(crate) fn with_keys(mut self, keys: Arc<dyn key::KeySource>) -> Self {
        self.keys = keys;
        self
    }

    /// Tests only: read the key from a test-only variable (VB's L3 test), never the real key's.
    #[cfg(test)]
    pub(crate) fn with_key_var(mut self, name: &str) -> Self {
        assert!(
            name.starts_with(key::TEST_PREFIX),
            "a test reads only a test-only name"
        );
        self.key_var = name.into();
        self
    }

    /// Tests only: the choice `source` gives.
    #[cfg(test)]
    pub(crate) fn with_choice(mut self, source: ChoiceSource) -> Self {
        self.choice = source;
        self
    }

    /// What a sidecar started now would get, or why none may start.
    fn plan(&self, env_key: Option<String>) -> Result<target::Start, &'static str> {
        target::plan(&(self.choice)(), env_key)
    }

    /// The choice changed. A sidecar started on another one stops at once (Off sends nothing, and a
    /// server the user left gets nothing more); with work mode on, one starts on the new choice.
    pub fn choice_changed<R: Runtime>(&self, app: &AppHandle<R>) {
        let now = self.plan(key::read(self.keys.as_ref(), &self.key_var)).ok();
        let Ok((running, same)) = self.with(|i| {
            let running = i.process.is_some();
            (running, running && i.launched == now)
        }) else {
            return;
        };
        if same {
            return;
        }
        if running {
            self.switch(app, false);
        }
        if self.wanted.load(Ordering::SeqCst) {
            self.switch(app, true);
        }
    }

    /// The key for this start, read now (the CoS's ruling with vc-t6-24-L1): a key changed with
    /// `setx` is used without restarting Whisper. The host scrubs this one from what the sidecar
    /// says; the log says only whether a key is present.
    fn start_key(&self) -> Option<String> {
        let key = key::read(self.keys.as_ref(), &self.key_var);
        log::info!("{}", key::presence_line(key.as_deref()));
        if let Err(e) = self.with(|i| i.host.set_secret(key.clone())) {
            log::error!("agent: {e}");
        }
        key
    }

    /// Work mode on or off: `follow_work_mode` calls this from work mode's activate and deactivate
    /// hooks (registered by `wire` at setup).
    pub fn set_work_mode<R: Runtime>(&self, app: &AppHandle<R>, on: bool) {
        self.wanted.store(on, Ordering::SeqCst);
        self.switch(app, on);
        if on {
            self.start_browser();
        }
    }

    /// Starts or stops the sidecar.
    fn switch<R: Runtime>(&self, app: &AppHandle<R>, on: bool) {
        let run = self.run.fetch_add(1, Ordering::SeqCst) + 1;
        let events = if on {
            self.start(app, run)
        } else {
            self.stop()
        };
        emit(app, events);
        let shown = if on { icon::show(app) } else { icon::hide(app) };
        if let Err(e) = shown {
            log::warn!("agent: the icon window failed: {e}");
        }
    }

    fn start<R: Runtime>(&self, app: &AppHandle<R>, run: u64) -> Vec<AgentEvent> {
        // t6-30: work mode on during a woken run takes that sidecar over: no second one.
        let taken = self
            .with(|i| {
                i.process.is_some().then(|| {
                    i.wake = None;
                    i.host.set_one_at_a_time(false)
                })
            })
            .ok()
            .flatten();
        if let Some(events) = taken {
            tray_note(None, 0);
            spawn_ticker(app, run);
            return events;
        }
        // vc-hunt-L23: the sidecar just stopped may still be up, saving; the jobs it ran would resume
        // in the new one while it still runs them. Start once it has gone (unless the run changed).
        if self.with(|i| i.old_sidecar_up()).unwrap_or(false) {
            let app = app.clone();
            std::thread::spawn(move || {
                let state = app.state::<AgentState>();
                loop {
                    if state.run.load(Ordering::SeqCst) != run {
                        return;
                    }
                    if !state.with(|i| i.old_sidecar_up()).unwrap_or(false) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                emit(&app, state.start(&app, run));
            });
            // vb-b4-L2 (b): meanwhile the agent reads as ready, not Off.
            return self
                .with(|i| {
                    i.host.set_starting(true);
                    vec![AgentEvent::State(i.host.state())]
                })
                .unwrap_or_default();
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let dir = self.agent_dir.clone().unwrap_or_else(|| {
            sidecar::agent_dir(std::env::var_os("WHISPER_AGENT_DIR").as_deref(), &exe_dir)
        });
        let Some(node) = sidecar::find_node(&dir, &path) else {
            return self
                .with(|i| i.host.failed(sidecar::NODE_MISSING))
                .unwrap_or_default();
        };
        let Some(script) = sidecar::agent_entry(&dir) else {
            return self
                .with(|i| i.host.failed(sidecar::AGENT_MISSING))
                .unwrap_or_default();
        };
        let key = self.start_key();
        let check = || sidecar::program_for(&dir, &self.fetched_program(), &self.pins());
        // Read and hashed before the lock: the program is large, and nothing else should wait.
        let checked = self.plan(key.clone()).is_ok().then(check);
        let result = self.with(|i| {
            // vb-b4-L2 (a): checked under the lock that sets `process`. Work mode off after this
            // waits for the lock, then finds the process to stop; off before it means no start.
            if self.run.load(Ordering::SeqCst) != run {
                return Ok((Vec::new(), None));
            }
            // Read under the same lock as `process`, so `choice_changed` sees what was launched.
            let start = match self.plan(key.clone()) {
                Ok(start) => start,
                Err(why) => return Err(i.host.failed(why)),
            };
            let program = match checked.unwrap_or_else(check) {
                Ok(program) => program,
                Err(why) => return Err(i.host.failed(why)),
            };
            // The host scrubs the key the sidecar is given, and no other was given.
            i.host.set_secret(start.key.clone());
            let mut launch = sidecar::Launch {
                node,
                script,
                data: i.data.clone(),
                env: sidecar::env_for(
                    &path,
                    &std::env::var_os("SYSTEMROOT").unwrap_or_default(),
                    std::env::temp_dir().as_os_str(),
                    start.key.as_deref(),
                    &sidecar::new_token(),
                    std::env::var("BROWSEROS_MCP_URL").ok().as_deref(),
                ),
            };
            launch.env.extend(start.vars.clone());
            if let Some(p) = &program {
                let p = p.path.to_string_lossy().into_owned();
                launch.env.push(("WHISPER_AGENT_PROGRAM".into(), p));
            }
            match Sidecar::start(&launch, start.key.clone()) {
                Ok((mut process, link, rx)) => {
                    if let Some(program) = program {
                        process.hold(program);
                    }
                    i.process = Some(process);
                    i.launched = Some(start);
                    Ok((i.host.started(Box::new(link), Utc::now()), Some(rx)))
                }
                Err(e) => {
                    log::error!("agent: {e}");
                    Err(i.host.failed("The agent couldn't start"))
                }
            }
        });
        let (events, rx) = match result {
            Ok(Ok((events, Some(rx)))) => (events, rx),
            Ok(Ok((events, None))) => return events,
            Ok(Err(failed)) => return failed,
            Err(e) => {
                log::error!("agent: {e}");
                return Vec::new();
            }
        };
        let reader = app.clone();
        std::thread::spawn(move || {
            for msg in rx.iter() {
                let state = reader.state::<AgentState>();
                // The sidecar found a stranger beside the program: stop it, and let the next start
                // check the folder, set it aside and offer the download again.
                let stranger = matches!(&msg, protocol::FromSidecar::Error { message, .. }
                    if message == sidecar::PROGRAM_CHANGED);
                emit(
                    &reader,
                    state
                        .with(|i| i.host.handle(msg, Utc::now()))
                        .unwrap_or_default(),
                );
                if stranger && state.run.load(Ordering::SeqCst) == run {
                    state.switch(&reader, false);
                    if state.wanted.load(Ordering::SeqCst) {
                        state.switch(&reader, true);
                    }
                }
            }
            // The process ended. If work mode is still on in this run, it died on its own.
            let state = reader.state::<AgentState>();
            // t6-30 vc-t6-30-M1: a woken run whose sidecar died ends now, its jobs parked.
            if state.run.load(Ordering::SeqCst) == run
                && state.with(|i| i.wake.is_some()).unwrap_or(false)
            {
                state.end_woken(&reader);
            } else if state.run.load(Ordering::SeqCst) == run {
                emit(
                    &reader,
                    state
                        .with(|i| i.host.failed("The agent stopped unexpectedly"))
                        .unwrap_or_default(),
                );
            }
        });
        spawn_ticker(app, run);
        events
    }

    fn stop(&self) -> Vec<AgentEvent> {
        let (events, process) = self
            .with(|i| {
                i.wake = None;
                // The link goes first: back to work mode's pace with it still open would resume the
                // jobs a woken run just parked (vc-t6-30-M1).
                let events = i.host.stopped();
                // With the link gone nothing starts, and `stopped` already told the State.
                let _ = i.host.set_one_at_a_time(false);
                (events, i.process.take())
            })
            .unwrap_or_default();
        if let Some(p) = process {
            // The host dropped the link, so stdin is closed; give the sidecar time to save.
            // vc-hunt-L23: marked gone once it has exited, so a start waits for that.
            let gone = Arc::new(AtomicBool::new(false));
            let marked = gone.clone();
            std::thread::spawn(move || {
                p.stop(sidecar::STOP_GRACE);
                marked.store(true, Ordering::SeqCst);
            });
            let _ = self.with(|i| i.stopping = Some(gone));
        }
        events
    }
}

/// The minute tick while a sidecar runs: due schedules start. Ends when the run changes.
fn spawn_ticker<R: Runtime>(app: &AppHandle<R>, run: u64) {
    let ticker = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
        let state = ticker.state::<AgentState>();
        if state.run.load(Ordering::SeqCst) != run {
            break;
        }
        emit(
            &ticker,
            state.with(|i| i.host.tick(Utc::now())).unwrap_or_default(),
        );
    });
}

impl AgentState {
    /// t6-30 (decision 66): the minute's check with work mode off. A due job (or a queued one) wakes
    /// only the agent sidecar, one job at a time; the run stops when its job ends or after
    /// WAKE_CAP_MINUTES. A job whose yes came in while no run was up waits for work mode
    /// (vb-hunt-a-M5). With the setting off, due jobs become missed notices instead.
    /// Nothing here with work mode on: its own ticker runs jobs.
    pub fn wake_tick<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        now: chrono::DateTime<Utc>,
        work_on: bool,
    ) {
        self.prune_history(now);
        // d305: deleted chats whose Undo is over go with work mode off too (with it on the
        // sidecar's tick does it as well). It starts nothing, and this runs off the UI thread.
        let _ = self.with(|i| {
            if let Err(e) = i.host.threads_purge(now) {
                log::warn!("agent: removing deleted chats failed: {e}");
            }
        });
        if work_on {
            return;
        }
        let step = self
            .with(|i| {
                let conn = i.host.conn();
                if i.process.is_some() {
                    let Some(started) = i.wake else {
                        return WakeStep::Nothing;
                    };
                    let active = jobs::active_job(conn).ok().flatten();
                    let capped = now - started >= chrono::Duration::minutes(WAKE_CAP_MINUTES);
                    return match active {
                        Some((text, status)) if !capped => {
                            let waiting = approvals::badge(conn).unwrap_or(0);
                            let note = if status == jobs::status::WAITING {
                                format!("Your scheduled job needs your OK: {text}")
                            } else {
                                format!("Running your scheduled job: {text}")
                            };
                            WakeStep::Note(note, waiting)
                        }
                        _ => WakeStep::Stop,
                    };
                }
                // vc-hunt-L23: no woken run while the last sidecar may still be up; next minute.
                if i.old_sidecar_up() {
                    return WakeStep::Nothing;
                }
                if !jobs::setting(conn, WAKE_SETTING, true) {
                    return match jobs::miss_due(conn, now, 0, &chrono::Local) {
                        Ok(n) if n > 0 => WakeStep::Missed,
                        _ => WakeStep::Nothing,
                    };
                }
                if jobs::has_wake_work(conn, now).unwrap_or(false) {
                    WakeStep::Start
                } else {
                    WakeStep::Nothing
                }
            })
            .unwrap_or(WakeStep::Nothing);
        match step {
            WakeStep::Nothing => {}
            WakeStep::Note(note, waiting) => tray_note(Some(note), waiting),
            WakeStep::Missed => emit(
                app,
                self.with(|i| vec![AgentEvent::State(i.host.state())])
                    .unwrap_or_default(),
            ),
            WakeStep::Stop => self.end_woken(app),
            WakeStep::Start => {
                let run = self.run.fetch_add(1, Ordering::SeqCst) + 1;
                let mut events = self
                    .with(|i| {
                        i.wake = Some(now);
                        i.host.set_one_at_a_time(true)
                    })
                    .unwrap_or_default();
                events.extend(self.start(app, run));
                let (running, note) = self
                    .with(|i| {
                        let running = i.process.is_some();
                        if !running {
                            i.wake = None;
                            events.extend(i.host.set_one_at_a_time(false));
                        }
                        let note = jobs::active_job(i.host.conn())
                            .ok()
                            .flatten()
                            .map(|(text, _)| format!("Running your scheduled job: {text}"));
                        (running, note)
                    })
                    .unwrap_or((false, None));
                if running {
                    tray_note(note, 0);
                }
                emit(app, events);
            }
        }
    }

    /// t6-30: a woken run ends (its job done, the cap, or its sidecar gone). Jobs it was running are
    /// parked (vc-t6-30-M1), so a job that never got going doesn't wake the agent every 11 minutes.
    /// vb-b4-H1: one left mid-action asks first (`Host::park_woken`), never parked past its ask.
    fn end_woken<R: Runtime>(&self, app: &AppHandle<R>) {
        let mut events = self
            .with(|i| i.host.park_woken(Utc::now()))
            .unwrap_or_default();
        self.run.fetch_add(1, Ordering::SeqCst);
        events.extend(self.stop());
        tray_note(None, 0);
        emit(app, events);
    }

    /// t6-30: at start (Whisper wasn't running), a run missed by an hour or less stays due and runs
    /// once; a longer miss becomes one notice per job.
    /// vb-t6-31-M2: history past the user's setting goes at startup and once a day (the wake loop's
    /// minute check calls this whatever work mode is doing).
    pub fn prune_history(&self, now: chrono::DateTime<Utc>) {
        let _ = self.with(|i| i.host.prune_due(now));
    }

    pub fn startup_misses(&self, now: chrono::DateTime<Utc>) -> Result<usize, String> {
        self.with(|i| {
            jobs::miss_due(i.host.conn(), now, jobs::CATCH_UP_MS, &chrono::Local)
                .map_err(|e| e.to_string())
        })?
    }

    /// t6-31 (decision 70): a job's timeline.
    pub fn steps(&self, job: &str) -> Result<Vec<crate::ipc::agent::JobStep>, String> {
        self.with(|i| steps::list(i.host.conn(), job).map_err(|e| e.to_string()))?
    }

    /// t6-31: the user opened a finished job.
    pub fn seen(&self, job: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            if !jobs::set_seen(i.host.conn(), job, Utc::now())? {
                bail!("No agent job {job}.");
            }
            // vb-hunt-a-M7: an opened job stays in the Jobs list this run.
            i.opened.retain(|j| j != job);
            i.opened.push(job.to_string());
            if i.opened.len() > OPENED_KEPT {
                i.opened.remove(0);
            }
            Ok(vec![AgentEvent::State(i.host.state())])
        })
    }

    /// vc-t6-31fe-L6: the one agent badge (Dict Backend's tray reads this; the State event carries it).
    pub fn badge(&self) -> Result<u32, String> {
        self.with(|i| jobs::badge(i.host.conn()))
    }

    /// t6-31: the answer to "This job has used $2. Continue?".
    pub fn continue_job(&self, job: &str, go: bool) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| i.host.continue_job(job, go, Utc::now()))
    }

    /// d195: the user's Stop for one job, enforced in the core whether or not the sidecar answers.
    pub fn stop_job(&self, job: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| i.host.stop_job(job, Utc::now()))
    }

    /// t6-31: deletes an ended job and its steps.
    pub fn delete_job(&self, job: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            if !i.host.delete_job(job)? {
                bail!("Only a job that has ended can be deleted.");
            }
            Ok(vec![AgentEvent::State(i.host.state())])
        })
    }

    /// agent-12 CL-6: the lessons, the one used last first.
    pub fn lessons(&self) -> Result<Vec<crate::ipc::agent::Lesson>, String> {
        self.with(|i| lessons::list(i.host.conn()).map_err(|e| e.to_string()))?
    }

    pub fn edit_lesson(&self, id: i64, text: crate::ipc::agent::LessonText) -> anyhow::Result<()> {
        self.with_any(|i| lessons::edit(i.host.conn(), id, text, Utc::now()))
    }

    pub fn delete_lesson(&self, id: i64) -> anyhow::Result<()> {
        self.with_any(|i| {
            if !lessons::delete(i.host.conn(), id)? {
                bail!("No such lesson.");
            }
            Ok(())
        })
    }

    /// t6-31: how long agent history is kept (None: always).
    pub fn history_days(&self) -> Result<Option<u32>, String> {
        self.with(|i| steps::history_days(i.host.conn()))
    }

    pub fn set_history_days(&self, days: Option<u32>) -> anyhow::Result<()> {
        self.with_any(|i| {
            steps::set_history_days(i.host.conn(), days)?;
            i.host.prune(Utc::now())?;
            Ok(())
        })
    }

    /// t6-31 (decision 70): a job spoken with the agent key (source "voice"), for the voice path.
    /// d197: its error keeps its type, so a storage failure is told as one.
    pub fn send_job_from(&self, text: &str, source: &str) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| Ok(i.host.send_job_from(text, source, Utc::now())?.1))
    }

    /// t6-31-be §C: the jobs the notices and the badge need (`jobs::attention`), with no cap.
    pub fn attention_jobs(&self, ids: &[String]) -> Result<Vec<JobRow>, String> {
        self.with(|i| jobs::attention(i.host.conn(), ids).map_err(|e| e.to_string()))?
    }

    /// t6-31-be §C: the notices already shown, kept across restarts (none when unreadable).
    pub fn notices_kept(&self) -> Result<Vec<String>, String> {
        self.with(|i| {
            jobs::text_setting(i.host.conn(), NOTICES_SETTING)
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default()
        })
    }

    pub fn keep_notices(&self, keys: &[String]) -> Result<(), String> {
        let value = serde_json::to_string(keys).map_err(|e| e.to_string())?;
        self.with(|i| {
            jobs::set_text_setting(i.host.conn(), NOTICES_SETTING, &value)
                .map_err(|e| e.to_string())
        })?
    }

    /// t6-32 (decision 71): Stop all; the count is jobs stopped plus requests denied. d204: the
    /// events of what it ended come back even when it fails part-way, for the caller to emit.
    pub fn stop_all(&self) -> (Vec<AgentEvent>, anyhow::Result<u32>) {
        match self.with_any(|i| Ok(i.host.stop_all(Utc::now()))) {
            Ok(done) => done,
            Err(e) => (Vec::new(), Err(e)),
        }
    }

    /// t6-32: the daily spend cap (US dollars).
    pub fn spend_cap(&self) -> Result<f64, String> {
        self.with(|i| jobs::spend_cap(i.host.conn()))
    }

    pub fn set_spend_cap(&self, usd: f64) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            jobs::set_spend_cap(i.host.conn(), usd)?;
            Ok(vec![AgentEvent::State(i.host.state())])
        })
    }

    /// t6-30: "Run scheduled jobs when work mode is off" (default on).
    pub fn wake_enabled(&self) -> Result<bool, String> {
        self.with(|i| jobs::setting(i.host.conn(), WAKE_SETTING, true))
    }

    pub fn set_wake_enabled(&self, on: bool) -> anyhow::Result<()> {
        self.with_any(|i| jobs::set_setting(i.host.conn(), WAKE_SETTING, on))
    }

    /// A5: whether work mode starts BrowserOS (default on).
    pub fn browser_with_work_mode(&self) -> Result<bool, String> {
        self.with(|i| jobs::setting(i.host.conn(), BROWSER_SETTING, true))
    }

    pub fn set_browser_with_work_mode(&self, on: bool) -> anyhow::Result<()> {
        self.with_any(|i| jobs::set_setting(i.host.conn(), BROWSER_SETTING, on))
    }

    pub fn browser_installed(&self) -> bool {
        self.browser.installed()
    }

    /// A1: starts BrowserOS beside work mode, on its own thread, so a slow or failed start never
    /// holds up or stops work mode. None when the setting is off (or can't be read).
    fn start_browser(&self) -> Option<std::thread::JoinHandle<()>> {
        if !self.browser_with_work_mode().unwrap_or(false) {
            return None;
        }
        let browser = self.browser.clone();
        Some(std::thread::spawn(move || {
            if let Err(why) = browser.open() {
                log::info!("BrowserOS with work mode: {}", why.code());
            }
        }))
    }

    /// t6-30: a missed notice's Run now: one run queued now (a woken run picks it up with work mode
    /// off). Its Skip clears it.
    pub fn missed_run(&self, schedule_id: i64) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(
            |i| match jobs::run_missed(i.host.conn(), schedule_id, Utc::now())? {
                Some(_) => Ok(i.host.set_one_at_a_time(i.wake.is_some())),
                None => bail!("No missed run of repeating job {schedule_id}."),
            },
        )
    }

    pub fn missed_skip(&self, schedule_id: i64) -> anyhow::Result<Vec<AgentEvent>> {
        self.with_any(|i| {
            if !jobs::skip_missed(i.host.conn(), schedule_id)? {
                bail!("No missed run of repeating job {schedule_id}.");
            }
            Ok(vec![AgentEvent::State(i.host.state())])
        })
    }
}

/// t6-30: the wake loop, from setup: misses at start, then the minute's check with work mode off.
/// Never wakes the PC: it runs only while Whisper does.
pub fn wake_loop(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("agent-wake".into())
        .spawn(move || {
            let state = app.state::<AgentState>();
            match state.startup_misses(Utc::now()) {
                Ok(n) if n > 0 => {
                    log::info!("agent: {n} repeating job(s) missed while Whisper was off")
                }
                Ok(_) => {}
                Err(e) => log::warn!("agent: checking missed jobs failed: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(15));
            loop {
                let on = app.state::<WorkMode>().state() == crate::workmode::WmState::On;
                state.wake_tick(&app, Utc::now(), on);
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        });
}

/// t6-32 (decision 71): the tray's Stop all. d197 (vb-d197a-M1): the menu's click runs on the main
/// thread, so the stop waits for the agent's lock on its own thread and the click returns at once.
/// A final storage failure is told (`notices::write_failed`), as for the command.
pub fn stop_all_from(app: &AppHandle) {
    let tell = app.clone();
    stop_all_off_main(app, move |lost, e| {
        crate::notices::write_failed(&tell, lost, e)
    });
}

/// `stop_all_from`'s work; `tell` gets a final storage failure.
fn stop_all_off_main<R: Runtime>(
    app: &AppHandle<R>,
    tell: impl FnOnce(&str, &anyhow::Error) + Send + 'static,
) {
    let app = app.clone();
    std::thread::spawn(move || {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (events, stopped) = app.state::<AgentState>().stop_all();
            emit(&app, events);
            stopped.map(|_| ())
        }))
        .map_err(|_| String::from("it stopped unexpectedly"));
        let lost = crate::ipc::write_lost::lost("agent_stop_all");
        // The command's rule: a storage failure or a panic is told; a refusal is only logged.
        if let Err(crate::ipc::offmain::Failed::Refused(e)) =
            crate::ipc::offmain::settle(Some(lost), done, tell)
        {
            log::warn!("agent: Stop all failed: {e:#}");
        }
    });
}

/// t6-31: a voice take's job (the agent key), from the dictation session. d197 (vb-d197a-M1): it
/// waits for the agent's lock on its own thread, so the session takes the next Enter, Esc or take
/// at once. The take was checked before (not empty, not over the limit), so nobody waits for the
/// answer: a send that finally fails is told with its words (`notices::write_failed`), so none is
/// lost.
pub fn send_voice_job(app: &AppHandle, text: &str) {
    let tell = app.clone();
    send_voice_off_main(app, text.to_string(), move |lost, e| {
        crate::notices::write_failed(&tell, lost, e)
    });
}

/// `send_voice_job`'s work; `tell` gets a final failure, with what wasn't sent.
fn send_voice_off_main<R: Runtime>(
    app: &AppHandle<R>,
    text: String,
    tell: impl FnOnce(&str, &anyhow::Error) + Send + 'static,
) {
    let app = app.clone();
    std::thread::spawn(move || {
        let sent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let events = app.state::<AgentState>().send_job_from(&text, "voice")?;
            emit(&app, events);
            Ok::<(), anyhow::Error>(())
        }))
        .unwrap_or_else(|_| Err(anyhow!("it stopped unexpectedly")));
        if let Err(e) = sent {
            tell(&voice_lost(&text), &e);
        }
    });
}

/// What the notice says when a voice job finally wasn't sent: the words themselves, so the user
/// still has them. Only the notice shows it; `write_failed` never logs it.
fn voice_lost(text: &str) -> String {
    format!("Your spoken agent job wasn't sent: \"{text}\"")
}

/// d204: the voice agent's Stop all, made on the dictation session's thread and run on the
/// session's own worker: how many jobs and asks it stopped, or why it didn't.
pub type VoiceStop = Box<dyn FnOnce() -> Result<u32, String> + Send>;

/// d204: the voice agent's Stop all (Shift+Esc). Making it touches nothing, so the dictation
/// session never waits on the agent's lock (d197); the session runs it on its own worker. Any
/// failure, a panic included, is told (`notices::write_failed`), whether or not the overlay is
/// still up, and comes back as its text, never a count.
pub fn voice_stopper(app: &AppHandle) -> VoiceStop {
    let tell = app.clone();
    voice_stopper_with(app, move |lost, e| {
        crate::notices::write_failed(&tell, lost, e)
    })
}

/// `voice_stopper`'s work; `tell` gets a failure.
fn voice_stopper_with<R: Runtime>(
    app: &AppHandle<R>,
    tell: impl FnOnce(&str, &anyhow::Error) + Send + 'static,
) -> VoiceStop {
    let app = app.clone();
    Box::new(move || {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (events, stopped) = app.state::<AgentState>().stop_all();
            emit(&app, events);
            stopped
        }))
        .unwrap_or_else(|_| Err(anyhow!("it stopped unexpectedly")));
        done.map_err(|e| {
            tell(crate::ipc::write_lost::lost("agent_stop_all"), &e);
            format!("{e:#}")
        })
    })
}

/// Sends events to the UI, then `agent-quick` if what it shows has changed. Deleting an idle chat
/// raises no event, so an empty list looks too.
pub fn emit<R: Runtime>(app: &AppHandle<R>, events: Vec<AgentEvent>) {
    for e in events {
        if let Err(err) = e.emit(app) {
            log::warn!("agent: emitting an event failed: {err}");
        }
    }
    if let Some(state) = app.try_state::<AgentState>() {
        state.tell_quick(app);
    }
}

#[cfg(test)]
mod tests {

    /// agent_key_present answers only true or false: no key text in it, set or not.
    #[test]
    fn key_present_is_only_a_bool() {
        assert!(present(Some("sk-test-123")));
        assert!(!present(Some("")));
        assert!(!present(Some("   ")));
        assert!(!present(None));
        let answer = serde_json::to_string(&present(Some("sk-test-123"))).unwrap();
        assert_eq!(answer, "true");
        assert!(!answer.contains("sk-"));
    }

    use super::*;
    use crate::agent::browser_app::fake;
    use crate::ai_config::AiChoice;
    use crate::ipc::agent::AgentStatus;
    use serde_json::json;

    /// The CoS's ruling with vc-t6-24-L1: each start reads the key again (a fake registry here), so a
    /// key changed with `setx` is used at the next start without restarting Whisper, and it is the
    /// one scrubbed from what the sidecar says.
    #[test]
    fn a_changed_key_is_read_at_the_next_start() {
        let keys = Arc::new(key::tests::FakeKeys {
            user: Mutex::new(Some("sk-ant-test-old".into())),
            process: Some("sk-ant-test-process".into()),
        });
        let (s, _d) = state();
        let s = s.with_keys(keys.clone());
        assert_eq!(s.start_key().as_deref(), Some("sk-ant-test-old"));
        *keys.user.lock().unwrap() = Some("sk-ant-test-new".into());
        assert_eq!(s.start_key().as_deref(), Some("sk-ant-test-new"));
        let said = s
            .with(|i| i.host.unkeyed("saw sk-ant-test-new and sk-ant-test-old"))
            .unwrap();
        assert_eq!(said, "saw [key] and sk-ant-test-old");
        // Unset at the user level: the process's own value.
        *keys.user.lock().unwrap() = None;
        assert_eq!(s.start_key().as_deref(), Some("sk-ant-test-process"));
    }

    /// VB's L3 (the orchestrator's decision, in place of installed-build check K2): the real
    /// HKCU\Environment read, as `setx` leaves it, under a random test-only name with dummy values.
    /// The real key's name is never read or written, and no value is printed, even on failure.
    /// Debug builds only; the random name means no other test can race it.
    #[cfg(all(windows, debug_assertions))]
    #[test]
    fn a_start_reads_the_user_level_registry_and_a_changed_value_next_time() {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        use winreg::RegKey;
        let env = || {
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Environment", KEY_SET_VALUE)
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("{}{}_{nanos}", key::TEST_PREFIX, std::process::id());
        assert_ne!(name, KEY_VAR);
        /// Deletes the test value however the test ends (a `finally`).
        struct Remove<'a>(&'a str);
        impl Drop for Remove<'_> {
            fn drop(&mut self) {
                if let Ok(env) = RegKey::predef(HKEY_CURRENT_USER)
                    .open_subkey_with_flags("Environment", KEY_SET_VALUE)
                {
                    let _ = env.delete_value(self.0);
                }
            }
        }
        let removed = Remove(&name);
        env()
            .unwrap()
            .set_value(&name, &"whisper-test-dummy-1")
            .unwrap();
        let (s, _d) = state();
        let s = s.with_key_var(&name);
        assert!(
            s.start_key().as_deref() == Some("whisper-test-dummy-1"),
            "a start didn't read the user-level value"
        );
        env()
            .unwrap()
            .set_value(&name, &"whisper-test-dummy-2")
            .unwrap();
        assert!(
            s.start_key().as_deref() == Some("whisper-test-dummy-2"),
            "the next start didn't read the changed value"
        );
        drop(removed);
        assert!(s.start_key().is_none(), "the value outlived the test");
    }

    fn state() -> (AgentState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let s = AgentState::at(&dir.path().join("data"), &dir.path().join("docs")).unwrap();
        (s, dir)
    }

    fn work_mode() -> WorkMode {
        WorkMode::new(
            Arc::new(crate::clock::TestClock::new(
                chrono::DateTime::<Utc>::UNIX_EPOCH,
            )),
            |_| {},
        )
    }

    /// A mock app with the agent's typed event mounted, as setup mounts it (an unmounted
    /// tauri-specta event panics where it is emitted).
    fn mock_app() -> tauri::App<tauri::test::MockRuntime> {
        let app = tauri::test::mock_app();
        tauri_specta::Builder::<tauri::test::MockRuntime>::new()
            .events(tauri_specta::collect_events![
                crate::ipc::agent::AgentEvent,
                crate::ipc::agent::QuickRead
            ])
            .mount_events(&app);
        app
    }

    /// Daylight: the agent's events carry `agent-quick` with them, only when what it shows changed.
    #[test]
    fn the_quick_select_is_told_only_when_it_changes() {
        use std::sync::atomic::AtomicU32;
        let app = mock_app();
        let (s, _d) = state();
        app.manage(s);
        let told = Arc::new(AtomicU32::new(0));
        let count = told.clone();
        app.listen_any(<QuickRead as tauri_specta::Event>::NAME, move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        });
        let any = || vec![AgentEvent::TabChanged { id: 1 }];
        emit(app.handle(), any());
        emit(app.handle(), any());
        assert_eq!(told.load(Ordering::SeqCst), 1);

        let s = app.state::<AgentState>();
        s.with(|i| {
            i.host.conn().execute(
                "INSERT INTO agent_threads (id, title, created_at, updated_at)
                 VALUES ('a', 'Chat', 1, 1)",
                [],
            )
        })
        .unwrap()
        .unwrap();
        emit(app.handle(), any());
        assert_eq!(told.load(Ordering::SeqCst), 2);
        assert_eq!(s.quick().unwrap().recent[0].title, "Chat");
    }

    /// d200 (the agent's P1): a portable copy's agent resolves to its portable folder: its
    /// database (the app's whisper.db), the sidecar's `--data` and working folder, and the job it
    /// was sent. This PC's Whisper folder gets nothing.
    #[test]
    fn a_portable_copys_agent_resolves_to_its_portable_folder() {
        let root = tempfile::tempdir().unwrap();
        let portable = root.path().join("Data");
        let installed = root.path().join("installed");
        let data = crate::store::user_data_dir_from(Some(portable.as_path()), || installed.clone());
        let state = AgentState::at(&data, &root.path().join("docs")).unwrap();
        state.send_job("tidy my notes folder").unwrap();
        assert!(portable.join("whisper.db").is_file());
        let launch = state.with_any(|i| Ok(i.data.clone())).unwrap();
        assert_eq!(launch, portable, "the sidecar's --data and working folder");
        let file = state
            .with_any(|i| Ok(i.host.conn().path().map(PathBuf::from)))
            .unwrap();
        let file = file.and_then(|f| f.canonicalize().ok()).unwrap();
        assert!(
            file.starts_with(portable.canonicalize().unwrap()),
            "{}",
            file.display()
        );
        assert_eq!(
            state.jobs().unwrap().jobs.len(),
            1,
            "the job is in the portable database"
        );
        assert!(!installed.exists());
    }

    /// An agent with its own data folder, in a mock app.
    fn agent_app(dir: &Path) -> tauri::App<tauri::test::MockRuntime> {
        let app = mock_app();
        app.manage(AgentState::at(&dir.join("data"), &dir.join("docs")).unwrap());
        app
    }

    /// Runs `f` on its own thread; whether it returned within 2 s.
    fn returns_soon(f: impl FnOnce() + Send + 'static) -> bool {
        let (sent, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            f();
            let _ = sent.send(());
        });
        got.recv_timeout(std::time::Duration::from_secs(2)).is_ok()
    }

    /// d197 (vb-d197a-M1): the tray's Stop all runs on the main thread, so it returns at once
    /// while the agent's lock is held (a long write), never waiting for it.
    #[test]
    fn the_trays_stop_all_returns_while_the_agent_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let app = agent_app(dir.path());
        let handle = app.handle().clone();
        let state = app.state::<AgentState>();
        let held = state.inner.lock().unwrap();
        let soon = returns_soon(move || stop_all_off_main(&handle, |_, _| {}));
        drop(held);
        assert!(soon, "the tray's Stop all waited for the agent's lock");
    }

    /// d197 (vb-d197a-M1): a voice take's send returns at once while the agent's lock is held, so
    /// the dictation session takes the next Enter, Esc or take.
    #[test]
    fn a_voice_send_returns_while_the_agent_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let app = agent_app(dir.path());
        let handle = app.handle().clone();
        let state = app.state::<AgentState>();
        let held = state.inner.lock().unwrap();
        let soon = returns_soon(move || {
            send_voice_off_main(&handle, "check the weather".into(), |_, _| {})
        });
        drop(held);
        assert!(soon, "the voice send waited for the agent's lock");
    }

    /// d197 (vb-d197a-M1): a voice job whose send finally fails is told, with its words, never
    /// dropped (nobody waits for its answer).
    #[test]
    fn a_voice_job_that_wasnt_sent_is_told_with_its_words() {
        let dir = tempfile::tempdir().unwrap();
        let app = agent_app(dir.path());
        {
            let state = app.state::<AgentState>();
            let guard = state.inner.lock().unwrap();
            let conn = guard.as_ref().unwrap().host.conn();
            conn.pragma_update(None, "query_only", true).unwrap();
        }
        let (sent, got) = std::sync::mpsc::channel();
        send_voice_off_main(
            app.handle(),
            "check the weather".into(),
            move |lost, cause| {
                let _ = sent.send((lost.to_string(), format!("{cause:#}")));
            },
        );
        let (lost, cause) = got
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the failed send was told");
        assert!(lost.contains("wasn't sent"), "{lost}");
        assert!(lost.contains("check the weather"), "{lost}");
        assert!(!cause.is_empty());
    }

    /// d204 (4): making the voice Stop all never waits for the agent's lock (a busy whisper.db):
    /// the dictation session makes it on its own thread and runs it on a worker.
    #[test]
    fn making_the_voice_stopper_never_waits_for_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let app = agent_app(dir.path());
        let handle = app.handle().clone();
        let state = app.state::<AgentState>();
        let held = state.inner.lock().unwrap();
        let soon = returns_soon(move || drop(voice_stopper_with(&handle, |_, _| {})));
        drop(held);
        assert!(soon, "making Stop all waited for the agent's lock");
    }

    /// d204 (2): a voice Stop all whose writes fail says so through `write_failed` (here `tell`),
    /// whether or not the overlay is still up, and comes back as a failure, never a count: the
    /// overlay says stopped only once the jobs really have.
    #[test]
    fn a_voice_stop_all_that_fails_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let app = agent_app(dir.path());
        {
            let state = app.state::<AgentState>();
            state.send_job("check the forecast").unwrap();
            let guard = state.inner.lock().unwrap();
            let conn = guard.as_ref().unwrap().host.conn();
            conn.pragma_update(None, "query_only", true).unwrap();
        }
        let (sent, got) = std::sync::mpsc::channel();
        let stop = voice_stopper_with(app.handle(), move |lost, cause| {
            let _ = sent.send((lost.to_string(), format!("{cause:#}")));
        });
        let stopped = stop();
        assert!(
            stopped.is_err(),
            "a stop that wasn't saved gave a count: {stopped:?}"
        );
        let (lost, cause) = got
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the failed stop was told");
        assert_eq!(lost, crate::ipc::write_lost::lost("agent_stop_all"));
        assert!(!cause.is_empty());
    }

    const ENV_KEY: &str = "sk-ant-test-env";

    fn own_server() -> AiChoice {
        AiChoice {
            source: crate::ai_config::AiSource::LocalServer,
            provider: "custom".into(),
            api: crate::ai_config::AiApi::Openai,
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen3:8b".into(),
            ..AiFeature::Agent.default_choice()
        }
    }

    /// The installer leaves the agent's program out: until the app has fetched it, an installed
    /// agent says so and starts nothing; after, the sidecar is told where it is.
    #[test]
    fn an_installed_agent_runs_the_fetched_program_or_says_it_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agent");
        std::fs::create_dir_all(agent.join("prompts")).unwrap();
        // A stand-in that writes down the program it was given, in its data folder.
        std::fs::write(
            agent.join(sidecar::BUNDLED_ENTRY),
            "import { writeFileSync } from 'node:fs';\n\
             import { createInterface } from 'node:readline';\n\
             writeFileSync('program.txt', process.env.WHISPER_AGENT_PROGRAM ?? '');\n\
             const message = \"The agent's program didn't pass its check. Download it again\";\n\
             createInterface({ input: process.stdin }).on('line', (line) => {\n\
             const m = JSON.parse(line);\n\
             if (m.type === 'job') console.log(JSON.stringify({ type: 'error', job: m.id, message }));\n\
             }).on('close', () => process.exit(0));\n",
        )
        .unwrap();
        let program = dir.path().join("fetched").join("claude.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        let data = dir.path().join("data");
        let app = mock_app();
        app.manage(work_mode());
        app.manage(
            AgentState::at(&data, &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&agent)
                .with_program(&program, sidecar::pins_of(b"program", b"sdk"))
                .with_keys(Arc::new(key::tests::FakeKeys {
                    user: Mutex::new(Some(ENV_KEY.into())),
                    process: None,
                }))
                .with_choice(todays_choice()),
        );
        wire(app.handle());
        let s = app.state::<AgentState>();
        app.state::<WorkMode>().activate();
        let on = s.state().unwrap();
        assert_eq!(on.state, AgentStatus::Error, "{on:?}");
        assert_eq!(on.detail.as_deref(), Some(sidecar::PROGRAM_MISSING));
        assert!(!data.join("program.txt").exists(), "nothing started");
        app.state::<WorkMode>().deactivate();

        std::fs::write(&program, "program").unwrap();
        std::fs::write(program.with_file_name("sdk.mjs"), "sdk").unwrap();
        app.state::<WorkMode>().activate();
        let said = data.join("program.txt");
        let want = program.canonicalize().unwrap();
        let told = || {
            let path = std::fs::read_to_string(&said).ok()?;
            Path::new(&path).canonicalize().ok()
        };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while told() != Some(want.clone()) {
            assert!(std::time::Instant::now() < until, "the sidecar wasn't told");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // What was checked stays as it is for as long as the sidecar lives.
        #[cfg(windows)]
        assert!(
            std::fs::write(&program, "progran").is_err(),
            "the running agent's program could be written"
        );
        app.state::<WorkMode>().deactivate();
        // And is let go once it has gone. Then a swapped file of the same size starts nothing.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::fs::write(&program, "progran").is_err() {
            assert!(
                std::time::Instant::now() < until,
                "the program was never let go"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::fs::remove_file(&said).unwrap();
        app.state::<WorkMode>().activate();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut on = s.state().unwrap();
        while on.state != AgentStatus::Error && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
            on = s.state().unwrap();
        }
        assert_eq!(on.state, AgentStatus::Error, "{on:?}");
        assert_eq!(on.detail.as_deref(), Some(sidecar::PROGRAM_CHANGED));
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!said.exists(), "it started on a swapped program");
        app.state::<WorkMode>().deactivate();

        // A file dropped in while the agent runs: the sidecar finds it before the next job, and the
        // app stops the agent, sets the folder aside and offers the download again.
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "program").unwrap();
        std::fs::write(program.with_file_name("sdk.mjs"), "sdk").unwrap();
        app.state::<WorkMode>().activate();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !said.exists() {
            assert!(std::time::Instant::now() < until, "it didn't start again");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::fs::write(program.with_file_name("version.dll"), "planted").unwrap();
        s.send_job("tidy my notes folder").unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while program.exists()
            || s.state().unwrap().detail.as_deref() != Some(sidecar::PROGRAM_CHANGED)
        {
            assert!(
                std::time::Instant::now() < until,
                "the agent carried on: {:?}",
                s.state().unwrap()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        app.state::<WorkMode>().deactivate();
    }

    /// The fake sidecar, a made-up env key, and a choice the test can change.
    fn chosen_app() -> (
        tauri::App<tauri::test::MockRuntime>,
        Arc<Mutex<target::Running>>,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_sidecar.mjs"),
            agent.join(sidecar::BUNDLED_ENTRY),
        )
        .unwrap();
        let chosen = Arc::new(Mutex::new((todays_choice())()));
        let source = chosen.clone();
        let app = mock_app();
        app.manage(
            AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&agent)
                .with_keys(Arc::new(key::tests::FakeKeys {
                    user: Mutex::new(Some(ENV_KEY.into())),
                    process: None,
                }))
                .with_choice(Arc::new(move || source.lock().unwrap().clone())),
        );
        (app, chosen, dir)
    }

    fn choose(chosen: &Mutex<target::Running>, running: target::Running) {
        *chosen.lock().unwrap() = running;
    }

    type Launched = Option<(Option<String>, Vec<(String, String)>)>;

    /// The key and variables of the sidecar now running, if one is.
    fn launched(s: &AgentState) -> Launched {
        s.with(|i| {
            i.process.as_ref()?;
            i.launched
                .as_ref()
                .map(|start| (start.key.clone(), start.vars.clone()))
        })
        .unwrap()
    }

    /// A trial build: the sidecar, which is what calls the API, never gets a key held on this PC.
    #[cfg(feature = "trial")]
    #[test]
    fn a_trial_builds_sidecar_never_gets_this_pcs_key() {
        let (app, _chosen, _d) = chosen_app();
        let s = app.state::<AgentState>();
        s.set_work_mode(app.handle(), true);
        assert!(
            launched(&s).is_none_or(|(key, _)| key.is_none()),
            "the PC's key reached the sidecar's start"
        );
    }

    /// No sidecar, so nothing is sent anywhere: an Off or refused choice never becomes Anthropic
    /// with the env key.
    #[test]
    fn an_off_or_refused_choice_starts_no_sidecar() {
        for why in [target::OFF, target::UNCONFIRMED] {
            let (app, chosen, _d) = chosen_app();
            let s = app.state::<AgentState>();
            choose(&chosen, Err(why));
            s.set_work_mode(app.handle(), true);
            assert!(launched(&s).is_none());
            let state = s.state().unwrap();
            assert_eq!(state.state, AgentStatus::Error);
            assert_eq!(state.detail.as_deref(), Some(why));
        }
    }

    /// A change takes effect at once: the sidecar on Anthropic stops, the next has the user's
    /// server and no key, and Off leaves none.
    #[test]
    fn a_changed_choice_replaces_or_stops_the_running_sidecar() {
        let (app, chosen, _d) = chosen_app();
        let s = app.state::<AgentState>();
        s.set_work_mode(app.handle(), true);
        let (key, vars) = launched(&s).expect("today's agent starts");
        assert_eq!(key.as_deref(), Some(ENV_KEY));
        assert!(vars.is_empty());

        choose(&chosen, Ok((own_server(), None)));
        s.choice_changed(app.handle());
        let (key, vars) = wait_for("a sidecar on the user's server", || {
            launched(&s).filter(|(_, vars)| !vars.is_empty())
        });
        assert_eq!(key, None, "never the env key");
        assert!(vars.contains(&(
            "WHISPER_AGENT_BASE_URL".into(),
            "http://127.0.0.1:11434/v1".into()
        )));

        choose(&chosen, Err(target::OFF));
        s.choice_changed(app.handle());
        assert!(
            launched(&s).is_none(),
            "the sidecar on the server has stopped"
        );
        // The next start waits for that one to have gone, and then refuses.
        wait_for("the agent to say it is off", || {
            (s.state().unwrap().detail.as_deref() == Some(target::OFF)).then_some(())
        });
        assert!(launched(&s).is_none());
        s.set_work_mode(app.handle(), false);
    }

    fn wait_for<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(
                std::time::Instant::now() < until,
                "timed out waiting for {what}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// t6-24: work mode's hooks switch the agent: on with it, off with it.
    #[test]
    fn the_agent_follows_work_mode() {
        let wm = work_mode();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        follow_work_mode(&wm, move |on| s.lock().unwrap().push(on));
        wm.activate();
        wm.deactivate();
        assert_eq!(*seen.lock().unwrap(), vec![true, false]);
    }

    /// t6-24: an agent that panics as it starts never blocks work mode: it still turns on, with no
    /// error, and off again.
    #[test]
    fn a_failing_agent_never_blocks_work_mode() {
        let wm = work_mode();
        follow_work_mode(&wm, |on| {
            if on {
                panic!("the agent blew up");
            }
        });
        wm.activate();
        assert_eq!(wm.state(), crate::workmode::WmState::On);
        assert_eq!(wm.last_error(), None);
        wm.deactivate();
        assert_eq!(wm.state(), crate::workmode::WmState::Off);
    }

    /// t6-24: the tray's two agent items open the Agent page (their raw event had no listener).
    #[test]
    fn the_tray_items_open_the_agent_page() {
        assert_eq!(tray_page("agent"), Some(PAGE));
        assert_eq!(tray_page("agent_requests"), Some(PAGE));
        assert_eq!(tray_page("dictate"), None);
    }

    /// t6-24, the live finding: wired as setup wires it, turning work mode on reaches the agent. With
    /// no sidecar files it says why instead of staying "off"; work mode off is Off again.
    #[test]
    fn wired_work_mode_reaches_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("no-agent");
        std::fs::create_dir_all(&empty).unwrap();
        let app = mock_app();
        app.manage(work_mode());
        app.manage(
            AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&empty),
        );
        wire(app.handle());
        let s = app.state::<AgentState>();
        assert_eq!(s.state().unwrap().state, AgentStatus::Off);
        app.state::<WorkMode>().activate();
        assert_eq!(
            app.state::<WorkMode>().state(),
            crate::workmode::WmState::On
        );
        let on = s.state().unwrap();
        assert_eq!(on.state, AgentStatus::Error, "{on:?}");
        let detail = on.detail.unwrap_or_default();
        assert!(
            detail == sidecar::AGENT_MISSING || detail == sidecar::NODE_MISSING,
            "{detail}"
        );
        app.state::<WorkMode>().deactivate();
        assert_eq!(s.state().unwrap().state, AgentStatus::Off);
    }

    /// A1, A5: work mode on starts BrowserOS; the setting turns that off.
    #[test]
    fn work_mode_on_starts_the_browser_unless_the_setting_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("no-agent");
        std::fs::create_dir_all(&empty).unwrap();
        let pc = fake::pc(&[("BrowserOS", "BrowserOS", r"C:\Apps\BrowserOS\Application")]);
        let browser = Arc::new(BrowserApp::new(Box::new(pc.clone()), None));
        let app = mock_app();
        app.manage(work_mode());
        app.manage(
            AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&empty)
                .with_browser(browser),
        );
        wire(app.handle());
        let s = app.state::<AgentState>();
        assert!(s.browser_installed());
        assert!(s.browser_with_work_mode().unwrap(), "on by default");

        s.set_browser_with_work_mode(false).unwrap();
        assert!(s.start_browser().is_none());
        s.set_browser_with_work_mode(true).unwrap();
        assert!(fake::started(&pc).is_empty());

        app.state::<WorkMode>().activate();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while fake::started(&pc).is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(fake::started(&pc).len(), 1);
        app.state::<WorkMode>().deactivate();
    }

    /// A mock app wired as setup wires it, with the fake sidecar (no key, no network, no BrowserOS)
    /// and work mode off.
    fn woken_app() -> (tauri::App<tauri::test::MockRuntime>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_sidecar.mjs"),
            agent.join(sidecar::BUNDLED_ENTRY),
        )
        .unwrap();
        let app = mock_app();
        app.manage(work_mode());
        app.manage(
            AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&agent),
        );
        wire(app.handle());
        (app, dir)
    }

    fn due_schedule(s: &AgentState, now: chrono::DateTime<Utc>) {
        s.with(|i| {
            jobs::add_schedule(
                i.host.conn(),
                "stretch",
                "30m",
                now - chrono::Duration::minutes(1),
            )
            .unwrap()
        })
        .unwrap();
    }

    /// t6-30 (decision 66): with work mode off, a due job wakes only the agent sidecar (work mode
    /// stays off), runs through the same gate (the fake asks; a yes finishes it), and the sidecar
    /// stops when the job has ended.
    #[test]
    fn a_due_job_wakes_only_the_agent_with_work_mode_off() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let now = Utc::now();
        due_schedule(&s, now);
        s.wake_tick(app.handle(), now, false);
        assert_eq!(
            app.state::<WorkMode>().state(),
            crate::workmode::WmState::Off,
            "work mode stays off"
        );
        assert!(s.with(|i| i.wake.is_some() && i.process.is_some()).unwrap());
        let req = wait_for("the job's approval request", || {
            s.requests().unwrap().into_iter().next()
        });
        s.decide(&req.id, true).unwrap();
        wait_for("the job to finish", || {
            s.jobs()
                .unwrap()
                .jobs
                .into_iter()
                .find(|j| j.status == jobs::status::DONE)
        });
        s.wake_tick(app.handle(), now + chrono::Duration::minutes(1), false);
        assert!(s.with(|i| i.process.is_none() && i.wake.is_none()).unwrap());
        assert_eq!(s.state().unwrap().state, AgentStatus::Off);
    }

    /// t6-30: a woken run waiting for a yes stops at the 10-minute cap; the request stays open.
    #[test]
    fn a_woken_run_stops_after_ten_minutes() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let now = Utc::now();
        due_schedule(&s, now);
        s.wake_tick(app.handle(), now, false);
        wait_for("the job's approval request", || {
            s.requests().unwrap().into_iter().next()
        });
        s.wake_tick(app.handle(), now + chrono::Duration::minutes(5), false);
        assert!(
            s.with(|i| i.process.is_some()).unwrap(),
            "still waiting, under the cap"
        );
        s.wake_tick(
            app.handle(),
            now + chrono::Duration::minutes(WAKE_CAP_MINUTES + 1),
            false,
        );
        assert!(
            s.with(|i| i.process.is_none()).unwrap(),
            "stopped at the cap"
        );
        assert_eq!(
            s.requests().unwrap().len(),
            1,
            "the request waits for the user"
        );
    }

    fn due_job(s: &AgentState, text: &str, now: chrono::DateTime<Utc>) {
        s.with(|i| {
            jobs::add_schedule(
                i.host.conn(),
                text,
                "30m",
                now - chrono::Duration::minutes(1),
            )
            .unwrap()
        })
        .unwrap();
    }

    fn job_status(s: &AgentState) -> String {
        s.jobs().unwrap().jobs[0].status.clone()
    }

    /// t6-30 vc-t6-30-M1: a woken run whose job never got going (here the fake never answers: no
    /// session) stops at the cap and doesn't wake again every 11 minutes: the job is parked until its
    /// schedule's next time or work mode.
    #[test]
    fn a_capped_run_doesnt_wake_again() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let now = Utc::now();
        due_job(&s, "stall", now);
        s.wake_tick(app.handle(), now, false);
        wait_for("the job to start", || {
            (job_status(&s) == jobs::status::RUNNING).then_some(())
        });
        s.wake_tick(
            app.handle(),
            now + chrono::Duration::minutes(WAKE_CAP_MINUTES + 1),
            false,
        );
        assert!(
            s.with(|i| i.process.is_none()).unwrap(),
            "stopped at the cap"
        );
        assert_eq!(job_status(&s), jobs::status::PAUSED);
        for later in [WAKE_CAP_MINUTES + 2, 20, 25] {
            s.wake_tick(app.handle(), now + chrono::Duration::minutes(later), false);
            assert!(
                s.with(|i| i.process.is_none()).unwrap(),
                "+{later} min: no re-wake"
            );
        }
    }

    /// t6-30 vc-t6-30-M1: a woken run ends when its sidecar exits (here it dies on the job); the job
    /// is parked, and nothing wakes again a minute later.
    #[test]
    fn a_woken_run_ends_when_its_sidecar_exits() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let now = Utc::now();
        due_job(&s, "crash", now);
        s.wake_tick(app.handle(), now, false);
        wait_for("the woken run to end", || {
            s.with(|i| i.process.is_none() && i.wake.is_none())
                .unwrap()
                .then_some(())
        });
        assert_eq!(job_status(&s), jobs::status::PAUSED);
        s.wake_tick(app.handle(), now + chrono::Duration::minutes(1), false);
        assert!(s.with(|i| i.process.is_none()).unwrap(), "no re-wake");
    }

    /// vb-b4-H1 (d186 item 1): a woken run that ends (its cap, or its sidecar gone: both go through
    /// `end_woken`) with a job left mid-action (its last call has no result) leaves that job asking
    /// before it goes on, as work mode off does: never parked to resume later without a yes.
    #[test]
    fn a_woken_run_ended_mid_action_leaves_the_job_asking() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let app = mock_app();
        app.manage(AgentState::at(&data, &dir.path().join("docs")).unwrap());
        let s = app.state::<AgentState>();
        s.with(|i| {
            let c = i.host.conn();
            jobs::create(c, "a", "email Ms Lee", Utc::now()).unwrap();
            jobs::set_status(c, "a", jobs::status::RUNNING).unwrap();
            jobs::set_session(c, "a", "s-a").unwrap();
            i.wake = Some(Utc::now());
        })
        .unwrap();
        host::tests::transcript(&data, "s-a", false);
        s.end_woken(app.handle());
        assert_eq!(
            job_status(&s),
            jobs::status::WAITING,
            "parked without the ask"
        );
        let asks = s.requests().unwrap();
        assert_eq!(asks.len(), 1, "one ask before it goes on");
        assert_eq!(asks[0].job, "a");
    }

    /// t6-30: with "Run scheduled jobs when work mode is off" off, a due job doesn't run: it
    /// becomes a missed notice.
    #[test]
    fn with_the_setting_off_a_due_job_is_missed_not_run() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        assert!(s.wake_enabled().unwrap(), "on by default");
        s.set_wake_enabled(false).unwrap();
        let now = Utc::now();
        due_schedule(&s, now);
        s.wake_tick(app.handle(), now, false);
        assert!(s.with(|i| i.process.is_none()).unwrap());
        let missed = s.jobs().unwrap().missed;
        assert_eq!(missed.len(), 1);
        assert_eq!(missed[0].text, "stretch");
        s.missed_skip(missed[0].schedule_id).unwrap();
        assert!(s.jobs().unwrap().missed.is_empty());
    }

    /// A chat of one finished turn: a step, a cost, the kept-session mark and a transcript.
    fn a_finished_chat(s: &AgentState, data: &Path, session: &str) -> (String, String) {
        let (thread, job) = s
            .with(|i| {
                let now = Utc::now();
                let (thread, job, _) = i.host.chat_send(None, "first", now).unwrap();
                let step = steps::StepIn {
                    kind: "answer".into(),
                    title: "ok".into(),
                    result_full: Some("ok".into()),
                    status: Some("ok".into()),
                    ..Default::default()
                };
                steps::add(i.host.conn(), &job, &step, now).unwrap();
                i.host.handle(
                    protocol::FromSidecar::Session {
                        job: job.clone(),
                        session_id: session.into(),
                    },
                    now,
                );
                i.host.handle(
                    protocol::FromSidecar::Cost {
                        job: job.clone(),
                        cost_usd: 0.25,
                        input_tokens: 10,
                        output_tokens: 5,
                    },
                    now,
                );
                i.host.handle(
                    protocol::FromSidecar::Done {
                        job: job.clone(),
                        result: "ok".into(),
                    },
                    now,
                );
                (thread, job)
            })
            .unwrap();
        for file in chat_files(data, &job, session) {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
        }
        (thread, job)
    }

    fn chat_files(data: &Path, job: &str, session: &str) -> [PathBuf; 2] {
        let agent = data.join("agent");
        [
            agent.join("kept").join(format!("{job}.json")),
            agent
                .join("config")
                .join("projects")
                .join("p")
                .join(format!("{session}.jsonl")),
        ]
    }

    /// The chat's row, its jobs, their steps and their files: all gone.
    fn assert_chat_gone(s: &AgentState, data: &Path, chat: &(String, String), session: &str) {
        let (thread, job) = chat;
        let left: Vec<i64> = s
            .with(|i| {
                [
                    ("SELECT count(*) FROM agent_threads WHERE id = ?1", thread),
                    ("SELECT count(*) FROM agent_jobs WHERE id = ?1", job),
                    ("SELECT count(*) FROM agent_steps WHERE job = ?1", job),
                ]
                .map(|(sql, id)| i.host.conn().query_row(sql, [id], |r| r.get(0)).unwrap())
                .to_vec()
            })
            .unwrap();
        assert_eq!(left, [0, 0, 0], "chat, job and step rows left");
        for file in chat_files(data, job, session) {
            assert!(!file.exists(), "left on disk: {}", file.display());
        }
    }

    /// d305: a deleted chat goes for good with work mode off as with it on: at the next start after
    /// a close or a crash, and in the same run once its 30 seconds of Undo are over. The purge starts
    /// no sidecar and turns nothing on, and what the chat cost stays counted.
    #[test]
    fn a_deleted_chat_is_purged_with_work_mode_off_or_on() {
        for work_on in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (data, docs) = (dir.path().join("data"), dir.path().join("docs"));
            let app = mock_app();
            app.manage(work_mode());
            let spent = |s: &AgentState| s.with(|i| jobs::spent(i.host.conn()).unwrap()).unwrap();
            let idle =
                |s: &AgentState| s.with(|i| i.process.is_none() && i.wake.is_none()).unwrap();

            // Deleted, then the process dies before any tick or stop.
            let first = AgentState::at(&data, &docs).unwrap();
            let chat = a_finished_chat(&first, &data, "s-one");
            let cost = spent(&first);
            assert!(cost >= 0.25);
            first
                .with(|i| {
                    threads::mark_deleted(i.host.conn(), &chat.0, Utc::now()).unwrap();
                })
                .unwrap();
            drop(first);
            let state = AgentState::at(&data, &docs).unwrap();
            state.wake_tick(app.handle(), Utc::now(), work_on);
            assert_chat_gone(&state, &data, &chat, "s-one");
            assert_eq!(spent(&state), cost);

            // Deleted in a running Whisper.
            let chat = a_finished_chat(&state, &data, "s-two");
            let cost = spent(&state);
            state.thread_delete(&chat.0).unwrap();
            state.wake_tick(
                app.handle(),
                Utc::now() + chrono::Duration::seconds(29),
                work_on,
            );
            state.thread_undelete(&chat.0).expect("undo within 30 s");
            assert!(state
                .with(|i| jobs::exists(i.host.conn(), &chat.1).unwrap())
                .unwrap());
            state.thread_delete(&chat.0).unwrap();
            state.wake_tick(
                app.handle(),
                Utc::now() + chrono::Duration::seconds(31),
                work_on,
            );
            assert_chat_gone(&state, &data, &chat, "s-two");
            assert_eq!(spent(&state), cost);
            assert!(idle(&state), "the purge started the sidecar");
            assert_ne!(
                app.state::<WorkMode>().state(),
                crate::workmode::WmState::On
            );
        }
    }

    /// t6-30: work mode turned on during a woken run takes that sidecar over (no second one), and
    /// nothing wakes while work mode is on.
    #[test]
    fn work_mode_on_takes_over_a_woken_run() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let now = Utc::now();
        due_schedule(&s, now);
        s.wake_tick(app.handle(), now, false);
        assert!(s.with(|i| i.wake.is_some()).unwrap());
        app.state::<WorkMode>().activate();
        assert!(s.with(|i| i.wake.is_none() && i.process.is_some()).unwrap());
        s.wake_tick(
            app.handle(),
            now + chrono::Duration::minutes(WAKE_CAP_MINUTES + 1),
            true,
        );
        assert!(
            s.with(|i| i.process.is_some()).unwrap(),
            "work mode's run isn't capped"
        );
        app.state::<WorkMode>().deactivate();
        assert!(s.with(|i| i.process.is_none()).unwrap());
    }

    /// t6-24 (was `agent_keybind_voice`, ignored until t6 Task 3 merged): a job end to end through
    /// work mode, against the fake sidecar (tests/fixtures/fake_sidecar.mjs: no key, no network, no
    /// BrowserOS). Work mode on starts it; the job asks, the yes runs it, it's done; off stops it.
    /// The voice path (keybind, overlay `AgentStart`, speech, Enter) is t6-31's, tested in
    /// flow_fake against the dictation session.
    #[test]
    fn work_mode_runs_a_job_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_sidecar.mjs"),
            agent.join(sidecar::BUNDLED_ENTRY),
        )
        .unwrap();
        let app = mock_app();
        app.manage(work_mode());
        app.manage(
            AgentState::at(&dir.path().join("data"), &dir.path().join("docs"))
                .unwrap()
                .with_agent_dir(&agent),
        );
        wire(app.handle());
        let s = app.state::<AgentState>();
        app.state::<WorkMode>().activate();
        let on = s.state().unwrap();
        assert_eq!(on.state, AgentStatus::Idle, "{on:?}");

        s.send_job("press send").unwrap();
        let req = wait_for("the approval request", || {
            s.requests().unwrap().into_iter().next()
        });
        assert_eq!(req.summary, "click Send");
        s.decide(&req.id, true).unwrap();
        let done = wait_for("the job to finish", || {
            s.jobs()
                .unwrap()
                .jobs
                .into_iter()
                .find(|j| j.status == jobs::status::DONE)
        });
        assert_eq!(done.text, "press send");

        app.state::<WorkMode>().deactivate();
        assert_eq!(s.state().unwrap().state, AgentStatus::Off);
    }

    #[test]
    fn shortcuts_editor_saves_and_deletes() {
        let (s, _d) = state();
        s.save_shortcut(" orchard ", "open https://orchard.example")
            .unwrap();
        s.save_shortcut("orchard", "open https://orchard.example/login")
            .unwrap();
        let all = s.shortcuts().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].steps, "open https://orchard.example/login");
        assert!(s.save_shortcut("", "x").is_err());
        assert!(s.save_shortcut("x", " ").is_err());
        s.delete_shortcut("orchard").unwrap();
        assert_eq!(s.shortcuts().unwrap().len(), 0);
    }

    #[test]
    fn ui_ops_and_jobs_queue_while_off() {
        let (s, _d) = state();
        let (tab, ev) = s
            .apply(&DashboardOp::AddTab {
                name: "Home".into(),
            })
            .unwrap();
        assert_eq!(ev, vec![AgentEvent::TabChanged { id: tab.unwrap() }]);
        let (b, _) = s
            .apply(&DashboardOp::AddBlock {
                tab: tab.unwrap(),
                block_type: "list".into(),
                fields: json!({"items": ["a"]}),
            })
            .unwrap();
        assert!(b.is_some());
        assert_eq!(s.dashboard(tab).unwrap().blocks.len(), 1);
        assert_eq!(
            s.apply(&DashboardOp::AddBlock {
                tab: tab.unwrap(),
                block_type: "iframe".into(),
                fields: json!({})
            })
            .unwrap_err()
            .to_string(),
            "unknown block_type"
        );
        s.send_job("check the weather").unwrap();
        assert_eq!(s.jobs().unwrap().jobs[0].status, "queued");
        assert!(s.send_job("").is_err());
    }

    /// vc-hunt-H6: what the sidecar keeps of a job on disk, as main.ts lays it out under
    /// `<data>/agent`: the transcript (screenshots inline), the session's folder of image files, the
    /// session's cost total, the block versions its agent read (vb-b4-M4) and a saved request that
    /// names the job.
    fn job_files(data: &Path, job: &str, session: &str) -> Vec<PathBuf> {
        let agent = data.join("agent");
        let project = agent.join("config").join("projects").join("C--work");
        let images = project.join(session).join("tool-results");
        let cost = agent.join("cost");
        let pending = agent.join("pending");
        let versions = agent.join("versions");
        for d in [&images, &cost, &pending, &versions] {
            std::fs::create_dir_all(d).unwrap();
        }
        let transcript = project.join(format!("{session}.jsonl"));
        std::fs::write(
            &transcript,
            "{\"type\":\"user\",\"image\":\"iVBORw0KGgo\"}\n",
        )
        .unwrap();
        std::fs::write(images.join("shot-1.png"), [0x89, b'P', b'N', b'G']).unwrap();
        let total = cost.join(format!("{session}.json"));
        std::fs::write(&total, "{\"total\":0.25}").unwrap();
        let read = versions.join(format!("{session}.json"));
        std::fs::write(&read, "[[9,4]]").unwrap();
        let saved = pending.join(format!("req-{job}.json"));
        std::fs::write(
            &saved,
            json!({"created": 1, "snapshot": "[1] button \"Send\"", "job": job}).to_string(),
        )
        .unwrap();
        vec![transcript, project.join(session), total, read, saved]
    }

    fn left(files: &[PathBuf]) -> Vec<&PathBuf> {
        files.iter().filter(|p| p.exists()).collect()
    }

    /// A job as the panel would find it: its status and saved session.
    fn job_at(s: &AgentState, id: &str, status: &str, session: &str, at: chrono::DateTime<Utc>) {
        s.with(|i| {
            jobs::create(i.host.conn(), id, "read my mail", at).unwrap();
            jobs::set_status(i.host.conn(), id, status).unwrap();
            jobs::set_session(i.host.conn(), id, session).unwrap();
        })
        .unwrap();
    }

    /// vc-hunt-H6: a job Stop all ends while no sidecar runs it (work mode off, or a sidecar started
    /// after it paused) leaves nothing on disk; another job's files stay.
    #[test]
    fn a_job_stopped_while_not_running_leaves_no_files() {
        let (s, d) = state();
        let data = d.path().join("data");
        job_at(&s, "j-paused", jobs::status::PAUSED, "s-paused", Utc::now());
        job_at(
            &s,
            "j-waiting",
            jobs::status::WAITING,
            "s-waiting",
            Utc::now(),
        );
        let mut files = job_files(&data, "j-paused", "s-paused");
        files.extend(job_files(&data, "j-waiting", "s-waiting"));
        let other = job_files(&data, "j-other", "s-other");
        s.stop_all().1.unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
        assert_eq!(left(&other).len(), other.len(), "another job's files stay");
    }

    /// vc-hunt-H6: a job stopped at its limit that the user won't continue leaves nothing on disk.
    #[test]
    fn a_job_that_wont_continue_leaves_no_files() {
        let (s, d) = state();
        let data = d.path().join("data");
        job_at(&s, "j-limit", jobs::status::CEILING, "s-limit", Utc::now());
        let files = job_files(&data, "j-limit", "s-limit");
        s.continue_job("j-limit", false).unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
    }

    /// vc-hunt-H6 with vb-hunt-a-H1: a job left running when Whisper closed is saved to resume (its
    /// files kept for that); stopped before it runs again, it leaves nothing on disk.
    #[test]
    fn a_job_left_running_then_stopped_leaves_no_files() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let docs = d.path().join("docs");
        let s = AgentState::at(&data, &docs).unwrap();
        job_at(&s, "j-left", jobs::status::RUNNING, "s-left", Utc::now());
        let files = job_files(&data, "j-left", "s-left");
        drop(s);
        // Whisper opens again: the job runs nowhere.
        let s = AgentState::at(&data, &docs).unwrap();
        assert_eq!(job_status(&s), jobs::status::PAUSED);
        assert_eq!(left(&files).len(), files.len(), "kept to resume");
        s.stop_all().1.unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
    }

    /// vc-hunt-H6: deleting an ended job deletes what it left on disk, so nothing is left with no
    /// row to find it by.
    #[test]
    fn deleting_a_job_deletes_its_files() {
        let (s, d) = state();
        let data = d.path().join("data");
        job_at(&s, "j-done", jobs::status::DONE, "s-done", Utc::now());
        let files = job_files(&data, "j-done", "s-done");
        s.delete_job("j-done").unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
    }

    /// vb-hunt-a-M1: the sidecar keeps a job's session (and marks it in `agent/kept`) when a spending
    /// limit stops it. At its own $2 the core keeps it for "Continue?" until the user says no; at
    /// another limit (today's cap, the $50) it won't continue, so nothing of it stays on disk.
    #[test]
    fn a_job_stopped_at_a_limit_keeps_its_files_only_for_continue() {
        let (s, d) = state();
        let data = d.path().join("data");
        let kept = |job: &str| {
            let dir = data.join("agent").join("kept");
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join(format!("{job}.json"));
            std::fs::write(&p, json!({ "session": format!("s-{job}") }).to_string()).unwrap();
            p
        };
        let stop = |job: &str| {
            s.with(|i| {
                i.host.handle(
                    protocol::FromSidecar::Error {
                        job: job.into(),
                        message: "This job stopped at a spending limit".into(),
                    },
                    Utc::now(),
                )
            })
            .unwrap();
        };
        // Today's cap stopped it: it won't continue.
        job_at(&s, "j-cap", jobs::status::RUNNING, "s-j-cap", Utc::now());
        let mut files = job_files(&data, "j-cap", "s-j-cap");
        files.push(kept("j-cap"));
        stop("j-cap");
        assert_eq!(job_status_of(&s, "j-cap"), jobs::status::ERROR);
        assert!(left(&files).is_empty(), "{:?}", left(&files));
        // Its own $2: kept for "Continue?", then gone once the user says no.
        job_at(&s, "j-own", jobs::status::RUNNING, "s-j-own", Utc::now());
        s.with(|i| jobs::add_cost(i.host.conn(), "j-own", 2.0, 1, 1).unwrap())
            .unwrap();
        let mut files = job_files(&data, "j-own", "s-j-own");
        files.push(kept("j-own"));
        stop("j-own");
        assert_eq!(job_status_of(&s, "j-own"), jobs::status::CEILING);
        assert_eq!(left(&files).len(), files.len(), "kept for Continue?");
        s.continue_job("j-own", false).unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
    }

    fn job_status_of(s: &AgentState, id: &str) -> String {
        s.with(|i| jobs::state(i.host.conn(), id).unwrap().unwrap().0)
            .unwrap()
    }

    /// vb-hunt-a-H2: stopping a repeating job stops its runs that wait (paused, waiting for a yes or
    /// at their limit) and denies their asks, as Stop all does, leaving none of their files; a run
    /// still running finishes (G13), and other jobs are untouched.
    #[test]
    fn stopping_a_schedule_stops_its_waiting_runs() {
        use jobs::status::{CANCELLED, CEILING, PAUSED, RUNNING, WAITING};
        let (s, d) = state();
        let data = d.path().join("data");
        let now = Utc::now();
        let sid = s
            .with(|i| jobs::add_schedule(i.host.conn(), "stretch", "30m", now).unwrap())
            .unwrap();
        let run = |n: &str| format!("s{sid}-{n}");
        job_at(&s, &run("1"), PAUSED, "s-paused", now);
        job_at(&s, &run("2"), WAITING, "s-waiting", now);
        job_at(&s, &run("3"), CEILING, "s-limit", now);
        job_at(&s, &run("4"), RUNNING, "s-running", now);
        job_at(&s, "j-other", WAITING, "s-other", now);
        let files = job_files(&data, &run("1"), "s-paused");
        s.with(|i| {
            for (rid, job) in [("r-run", run("2")), ("r-other", "j-other".to_string())] {
                let r = approvals::tests::req(rid, &job, "mcp__whisper__write_note", json!({}));
                approvals::open(i.host.conn(), &r, now).unwrap();
            }
        })
        .unwrap();
        s.cancel_schedule(sid).unwrap();
        let status = |id: &str| s.with(|i| jobs::state(i.host.conn(), id).unwrap().unwrap().0);
        for (id, want) in [
            (run("1"), CANCELLED),
            (run("2"), CANCELLED),
            (run("3"), CANCELLED),
            (run("4"), RUNNING),
            ("j-other".to_string(), WAITING),
        ] {
            assert_eq!(status(&id).unwrap(), want, "{id}");
        }
        let open: Vec<String> = s.requests().unwrap().into_iter().map(|r| r.id).collect();
        assert_eq!(open, vec!["r-other".to_string()]);
        assert!(left(&files).is_empty(), "{:?}", left(&files));
    }

    /// vc-hunt-H6: history pruned past the user's setting takes its jobs' files with it.
    #[test]
    fn pruned_history_takes_its_files() {
        let (s, d) = state();
        let data = d.path().join("data");
        let old = Utc::now() - chrono::Duration::days(40);
        job_at(&s, "j-old", jobs::status::DONE, "s-old", old);
        job_at(&s, "j-new", jobs::status::DONE, "s-new", Utc::now());
        let files = job_files(&data, "j-old", "s-old");
        let kept = job_files(&data, "j-new", "s-new");
        s.set_history_days(Some(30)).unwrap();
        assert!(left(&files).is_empty(), "{:?}", left(&files));
        assert_eq!(left(&kept).len(), kept.len(), "a newer job's files stay");
    }

    /// vb-hunt-a-M7: the Jobs list holds the newest 100 jobs and, older than those, every job the
    /// badge or a notice points at (ended unopened, at its "Continue?", waiting for a yes, not
    /// ended) and a job the user opened, so its detail stays open once it is seen.
    #[test]
    fn the_jobs_list_keeps_what_the_badge_and_notices_open() {
        use jobs::status::{CEILING, DONE, WAITING};
        let (s, _d) = state();
        let now = Utc::now();
        let at = |m: i64| now - chrono::Duration::minutes(m);
        job_at(&s, "old-unseen", DONE, "s-1", at(300));
        s.with(|i| jobs::end(i.host.conn(), "old-unseen", "Done.", at(299)).unwrap())
            .unwrap();
        job_at(&s, "old-limit", CEILING, "s-2", at(298));
        job_at(&s, "old-asking", WAITING, "s-3", at(297));
        job_at(&s, "old-seen", DONE, "s-4", at(296));
        s.with(|i| {
            jobs::end(i.host.conn(), "old-seen", "Done.", at(295)).unwrap();
            jobs::set_seen(i.host.conn(), "old-seen", at(294)).unwrap();
        })
        .unwrap();
        for n in 0..100 {
            job_at(
                &s,
                &format!("new-{n}"),
                DONE,
                &format!("n-{n}"),
                at(200 - n),
            );
            s.with(|i| jobs::set_seen(i.host.conn(), &format!("new-{n}"), now).unwrap())
                .unwrap();
        }
        let listed = |s: &AgentState| -> Vec<String> {
            s.jobs().unwrap().jobs.into_iter().map(|j| j.id).collect()
        };
        let ids = listed(&s);
        assert_eq!(ids.len(), 103, "{ids:?}");
        assert_eq!(ids[0], "new-99", "newest first");
        for id in ["old-unseen", "old-limit", "old-asking"] {
            assert!(ids.contains(&id.to_string()), "{id}");
        }
        assert!(
            !ids.contains(&"old-seen".to_string()),
            "an old opened job isn't listed"
        );
        assert_eq!(
            &ids[100..],
            &["old-asking", "old-limit", "old-unseen"],
            "older ones after, newest first"
        );
        s.seen("old-unseen").unwrap();
        assert!(
            listed(&s).contains(&"old-unseen".to_string()),
            "opened, it stays listed"
        );
    }

    /// vb-b4-L1 (a): what the host couldn't save reaches the user through the sink (the app's
    /// write-failed notice), once.
    #[test]
    fn what_the_agent_couldnt_save_reaches_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let s = AgentState::at(&dir.path().join("data"), &dir.path().join("docs")).unwrap();
        let told = Arc::new(Mutex::new(Vec::new()));
        let t = told.clone();
        s.set_lost_sink(move |lost, cause| t.lock().unwrap().push((lost, cause)));
        s.with(|i| {
            let c = i.host.conn();
            jobs::create(c, "a", "research", Utc::now()).unwrap();
            jobs::set_status(c, "a", jobs::status::RUNNING).unwrap();
            // Any save of the running job fails (it has no session, so pause_all makes it queued).
            c.execute_batch(&format!(
                "CREATE TEMP TRIGGER no_pause BEFORE UPDATE OF status ON agent_jobs
                 WHEN OLD.status = '{}' BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
                jobs::status::RUNNING
            ))
            .unwrap();
        })
        .unwrap();
        drop(s.stop());
        let told = told.lock().unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
    }

    /// vb-b4-L2 (a): the waiter for an old sidecar checks the run, then starts; work mode can go off
    /// between the two, and its stop then finds nothing to stop. A start for a run that has changed
    /// starts no sidecar, so none runs with work mode off.
    #[test]
    fn a_start_for_a_stale_run_starts_no_sidecar() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let stale = s.run.load(Ordering::SeqCst);
        // Work mode went off after the waiter's check (its stop found no process).
        s.run.fetch_add(1, Ordering::SeqCst);
        drop(s.start(app.handle(), stale));
        let started = s.with(|i| i.process.is_some()).unwrap();
        if started {
            drop(s.stop());
        }
        assert!(!started, "a sidecar runs with work mode off");
        assert_eq!(s.state().unwrap().state, AgentStatus::Off);
    }

    /// vc-hunt-L23: work mode off then on at once never runs one job in two sidecars. The old one
    /// may still be up (saving, for up to STOP_GRACE; the fake stays 3 s), so the job resumes only in
    /// the new one, once the old one has gone.
    #[test]
    fn off_then_on_runs_a_job_in_one_sidecar_at_a_time() {
        let (app, _d) = woken_app();
        let s = app.state::<AgentState>();
        let got = |s: &AgentState| {
            s.log(200)
                .unwrap()
                .iter()
                .filter(|l| l.text.contains("got linger"))
                .count()
        };
        app.state::<WorkMode>().activate();
        s.send_job("linger").unwrap();
        wait_for("the job to reach the sidecar", || {
            (got(&s) == 1).then_some(())
        });
        app.state::<WorkMode>().deactivate();
        app.state::<WorkMode>().activate();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(got(&s), 1, "not resumed while the old sidecar is still up");
        wait_for("the job to resume in the new sidecar", || {
            (got(&s) == 2).then_some(())
        });
        app.state::<WorkMode>().deactivate();
    }
}
