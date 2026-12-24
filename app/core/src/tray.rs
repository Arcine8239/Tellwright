//! System tray icon and menu.
//!
//! The tray is driven by a single *desired state* snapshot ([`TrayDesired`])
//! that callers update through [`set_tray_state`], [`refresh_tray_icon`] and
//! [`update_tray_menu`]. Every such call just records intent and schedules a
//! single applier on the main thread, which diffs the desired snapshot against
//! what is currently displayed and touches the native tray only for the parts
//! that actually changed. Requests that arrive while an apply is pending are
//! coalesced into it, so bursts of state changes never queue up native work.
//!
//! Why: native tray updates are the lever we control for the macOS tray
//! disappearance bug (tauri-apps/tauri#12060, Handy #1948). Before this, every
//! recording cycle rebuilt the full menu 3-6 times from several threads, and
//! concurrent rebuilds could interleave and leave a stale menu behind.
//!
//! Exception: [`set_tray_visibility`] and [`recreate_tray_icon`] call the tray
//! directly. Visibility is a separate attribute that never participates in the
//! icon/menu diff, both are rare and user-initiated, and Tauri marshals them
//! onto the main thread so they serialize with the applier anyway. Re-showing
//! a hidden tray relies on tray-icon recreating it from the last applied
//! icon/menu/tooltip, so those must only ever be set through the applier.

use crate::notices;
use crate::settings;
use crate::workmode::{WmState, WorkMode};
use log::{debug, error, info, trace, warn};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIcon;
use tauri::{AppHandle, Manager, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconState {
    Idle,
    Recording,
    Transcribing,
}

/// Everything the tray's menu and tooltip depend on (docs/design/tray.md); built by
/// `compute_desired`, turned into native items by `build_menu`.
type MenuInputs = crate::tray_menu::TrayView;

/// Complete description of what the tray should look like.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayDesired {
    icon_path: &'static str,
    menu: MenuInputs,
}

struct TrayInner {
    /// Intent set by [`set_tray_state`].
    icon_state: TrayIconState,
    /// When meeting notes started, while they run ([`set_meeting`]).
    meeting_started: Option<Instant>,
    /// The start the running meeting-clock ticker follows: one ticker per meeting, however often
    /// [`set_meeting`] says so.
    meeting_clock: Option<Instant>,
    /// Agent requests waiting for the user, and whether the agent is working ([`set_agent`]).
    agent_waiting: u32,
    agent_busy: bool,
    /// t6-30: the agent's line while a scheduled job runs with work mode off ([`set_agent_note`]).
    agent_note: Option<String>,
    /// t6-31-be §C: the agent's badge, the UI's count ([`set_agent_attention`]).
    agent_attention: u32,
    /// vc-hunt-M3: a meeting error the user hasn't seen ([`set_meeting_error`]): `Some(Some(id))`
    /// for meeting `id`'s failed summary, `Some(None)` for one with no meeting to open (a start or
    /// stop that failed).
    meeting_error: Option<Option<i64>>,
    /// vc-t17-snap-M1: the lines the tray shows from whisper.db ([StoreCache]).
    store: StoreCache,
    /// Latest computed snapshot, waiting to be (or just) applied.
    desired: Option<TrayDesired>,
    /// Icon the native tray currently shows. Only updated when `set_icon`
    /// succeeds, so a failed update is retried on the next sync.
    applied_icon: Option<&'static str>,
    /// Inputs the native menu was last successfully built from. The tooltip
    /// is derived from the same inputs and set best-effort alongside the menu;
    /// it is not tracked separately.
    applied_menu: Option<MenuInputs>,
    /// An apply is scheduled on the main thread.
    pending: bool,
    /// Decoded icons by resource path so the main thread never touches disk.
    icons: HashMap<&'static str, Image<'static>>,
    /// Handed out to each sync request in trigger order, so a slow request
    /// can't overwrite the snapshot of one that was triggered after it.
    next_seq: u64,
    /// Sequence number of the request that produced `desired`.
    desired_seq: u64,
}

/// Tauri managed state owning the tray's desired/applied snapshots.
pub struct TrayState(Mutex<TrayInner>);

impl TrayState {
    pub fn new() -> Self {
        Self(Mutex::new(TrayInner {
            icon_state: TrayIconState::Idle,
            meeting_started: None,
            meeting_clock: None,
            agent_waiting: 0,
            agent_busy: false,
            agent_note: None,
            agent_attention: 0,
            meeting_error: None,
            store: StoreCache::default(),
            desired: None,
            applied_icon: None,
            applied_menu: None,
            pending: false,
            icons: HashMap::new(),
            next_seq: 0,
            desired_seq: 0,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, TrayInner> {
        self.0.lock().unwrap_or_else(|poisoned| {
            warn!("Tray state mutex was poisoned, recovering");
            poisoned.into_inner()
        })
    }
}

impl TrayInner {
    /// Records meeting notes started (`Some`) or stopped (`None`). True when `started` needs a
    /// clock ticker: none follows it yet.
    fn set_meeting(&mut self, started: Option<Instant>) -> bool {
        self.meeting_started = started;
        // vc-hunt-M3: the next meeting started, so an older meeting error is past.
        if started.is_some() {
            self.meeting_error = None;
        }
        // A stop leaves `meeting_clock`: its ticker is asleep and ends itself when it wakes, so
        // the same notes told again within that minute keep that one ticker.
        match started {
            Some(t) if self.meeting_clock != Some(t) => {
                self.meeting_clock = Some(t);
                true
            }
            _ => false,
        }
    }

    /// vc-hunt-M3: a meeting error; `about` is the meeting whose summary failed, if any. It
    /// replaces an older one.
    fn meeting_failed(&mut self, about: Option<i64>) {
        self.meeting_error = Some(about);
    }

    /// vc-hunt-M3: the user opened meeting `id` (`None`: the tray's line, which opens the Meetings
    /// tab). That clears the error if it is about that meeting, or about none. True if it did.
    fn meeting_error_seen(&mut self, id: Option<i64>) -> bool {
        let seen = match (self.meeting_error, id) {
            (None, _) => false,
            (Some(about), Some(id)) => about.is_none_or(|m| m == id),
            (Some(_), None) => true,
        };
        if seen {
            self.meeting_error = None;
        }
        seen
    }

    /// The clock ticker for the meeting started at `t` woke: true while that meeting runs. False
    /// ends the ticker, and frees its place if it still holds it.
    fn meeting_clock_ticks(&mut self, t: Instant) -> bool {
        if self.meeting_started == Some(t) {
            return true;
        }
        if self.meeting_clock == Some(t) {
            self.meeting_clock = None;
        }
        false
    }
}

/// How far past each minute flip the meeting ticker wakes, so it reads the new minute.
const TICK_MARGIN: Duration = Duration::from_millis(50);

/// How long the meeting ticker sleeps at `now`: to just past the next minute flip of the clock that
/// started at `t` (t6-vf-211), so the shown minute moves when it turns, however late a tick woke.
fn to_next_minute(t: Instant, now: Instant) -> Duration {
    let into = now.saturating_duration_since(t).as_millis() % 60_000;
    Duration::from_millis(60_000 - into as u64) + TICK_MARGIN
}

/// The meeting clock's minutes at `now`: counted from the meeting's start, never from the ticks
/// (vf-211), so a late or missed tick never makes it drift.
fn meeting_mins(started: Option<Instant>, now: Instant) -> Option<u64> {
    started.map(|t| now.saturating_duration_since(t).as_secs() / 60)
}

impl Default for TrayState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppTheme {
    Dark,
    Light,
    Colored, // Pink/colored theme for Linux
}

/// Gets the current app theme, with Linux defaulting to Colored theme
pub fn get_current_theme(app: &AppHandle) -> AppTheme {
    if cfg!(target_os = "linux") {
        // On Linux, always use the colored theme
        AppTheme::Colored
    } else {
        // On Windows the tray icon sits on the taskbar, which follows the
        // *system* theme (SystemUsesLightTheme), not the app theme. With the
        // "Custom" personalization mode the two can differ (e.g. dark taskbar
        // + light apps), and the window theme would pick an icon that is
        // invisible against the taskbar.
        #[cfg(target_os = "windows")]
        if let Some(theme) = windows_taskbar_theme() {
            return theme;
        }

        // On other platforms, map system theme to our app theme
        if let Some(main_window) = app.get_webview_window("main") {
            match main_window.theme().unwrap_or(Theme::Dark) {
                Theme::Light => AppTheme::Light,
                Theme::Dark => AppTheme::Dark,
                _ => AppTheme::Dark, // Default fallback
            }
        } else {
            AppTheme::Dark
        }
    }
}

/// Reads the Windows taskbar theme from the registry.
///
/// Returns None if the value is missing (older Windows 10 builds default to a
/// dark taskbar there, but falling back to the window theme is safer than
/// guessing).
#[cfg(target_os = "windows")]
fn windows_taskbar_theme() -> Option<AppTheme> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let personalize = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .ok()?;
    let system_uses_light: u32 = personalize.get_value("SystemUsesLightTheme").ok()?;
    Some(if system_uses_light == 1 {
        AppTheme::Light
    } else {
        AppTheme::Dark
    })
}

/// The pebble icon for a state (`resources/tray/<theme>/<stem>.png`, docs/design/tray.md). The
/// `dark` set (light ink) is for dark taskbars, `light` for light ones.
pub fn get_icon_path(theme: AppTheme, stem: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static PATHS: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let folder = match theme {
        AppTheme::Light => "light",
        AppTheme::Dark | AppTheme::Colored => "dark",
    };
    let path = format!("resources/tray/{folder}/{stem}.png");
    // At most 36 distinct paths (2 themes x 3 fills x 6 marks), each leaked once.
    let mut paths = PATHS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(p) = paths.get(&path) {
        return p;
    }
    let leaked: &'static str = Box::leak(path.clone().into_boxed_str());
    paths.insert(path, leaked);
    leaked
}

/// Meeting notes started (`Some`) or stopped (`None`): the tray's status line, mark and Stop item.
/// The meeting service's start and stop call it (frozen contract for the Meetings room, t7).
pub fn set_meeting(app: &AppHandle, started: Option<Instant>) {
    let mut start_clock = false;
    sync_tray_with(app, |inner| start_clock = inner.set_meeting(started));
    // The meeting clock in the status line and tooltip moves each minute while notes run (audit
    // gap 5): one ticker per meeting, ending once these notes stop (or others start).
    let Some(t) = started.filter(|_| start_clock) else {
        return;
    };
    let ticker = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-meeting-clock".into())
        .spawn(move || loop {
            std::thread::sleep(to_next_minute(t, Instant::now()));
            let running = ticker
                .try_state::<TrayState>()
                .is_some_and(|s| s.lock().meeting_clock_ticks(t));
            if !running {
                return;
            }
            sync_tray(&ticker);
        });
    if let Err(e) = spawned {
        warn!("tray: the meeting clock won't move: {e}");
        if let Some(s) = app.try_state::<TrayState>() {
            // No ticker holds the place: the next call may start one.
            let mut inner = s.lock();
            if inner.meeting_clock == Some(t) {
                inner.meeting_clock = None;
            }
        }
    }
}

/// vc-hunt-M3: a meeting error (`about` is the meeting whose summary failed; `None` for a start or
/// stop that failed): the tray shows it as it shows a dictation notice, with the error mark and a
/// line that opens the Meetings tab, whichever tab is open, or none. It clears when the user opens
/// that meeting (any meeting, for an error with none), clicks the line, or starts the next meeting.
pub fn set_meeting_error(app: &AppHandle, about: Option<i64>) {
    sync_tray_with(app, |inner| inner.meeting_failed(about));
}

/// vc-hunt-M3: the user opened meeting `id` (`None`: the tray's meeting error line, which opens the
/// Meetings tab); a meeting error that is about it, or about none, is cleared.
pub fn meeting_error_seen(app: &AppHandle, id: Option<i64>) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let seen = state.lock().meeting_error_seen(id);
    if seen {
        sync_tray(app);
    }
}

/// A tray item opened the main window on a page (audit gaps 2 and 3): "dashboard", "general",
/// "dictation/models" (a section, or a section and its sub-page). The UI switches to it; it is also kept until the UI takes it with
/// `take_main_section`, so a window that is still starting doesn't miss it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct MainSection {
    pub section: String,
}

/// The page the last tray item asked for, until the UI takes it.
#[derive(Default)]
pub struct MainSectionState(Mutex<Option<String>>);

/// Shows the main window on `section`.
pub fn open_main_section(app: &AppHandle, section: &str) {
    // Kept only for a window about to be built (its UI takes it when it mounts); a window that is
    // already up hears the event, and a kept page would make a later mount jump there (VB tray L2).
    let building = app.get_webview_window("main").is_none();
    if let Some(state) = app.try_state::<MainSectionState>() {
        *state.0.lock().unwrap_or_else(|e| e.into_inner()) = building.then(|| section.to_string());
    }
    crate::show_main_window(app);
    use tauri_specta::Event;
    if let Err(e) = (MainSection {
        section: section.to_string(),
    })
    .emit(app)
    {
        warn!("tray: telling the main window to open {section}: {e}");
    }
}

/// The page a tray item asked the main window for, once (the UI calls it when it starts).
#[tauri::command]
#[specta::specta]
pub fn take_main_section(app: AppHandle) -> Result<Option<String>, String> {
    Ok(app
        .try_state::<MainSectionState>()
        .and_then(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).take()))
}

/// The user's Windows short-time pattern (`HKCU\Control Panel\International\sShortTime`, such as
/// "h:mm tt" or "HH:mm"); "h:mm tt" when it can't be read.
fn short_time_pattern() -> String {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        if let Ok(p) = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Control Panel\\International")
            .and_then(|k| k.get_value::<String, _>("sShortTime"))
        {
            return p;
        }
    }
    "h:mm tt".into()
}

// Frozen contract for the Agent room (t8); unused in this crate until it lands.
#[allow(dead_code)]
/// The agent's requests waiting for the user, and whether it is working.
pub fn set_agent(app: &AppHandle, waiting: u32, busy: bool) {
    sync_tray_with(app, |inner| {
        inner.agent_waiting = waiting;
        inner.agent_busy = busy;
    });
}

/// t6-30: the agent's line with work mode off (only the line). The waiting count has one writer, [`set_agent_attention`] (VB t6-31-be: the wake hook's 0 when
/// a woken run ends would otherwise hide asks still open until the next agent event).
pub fn set_agent_note(app: &AppHandle, note: Option<String>) {
    sync_tray_with(app, |inner| inner.agent_note = note);
}

/// t6-31-be §C: the agent's badge (`AgentState::badge`, the same count the UI shows) and the
/// requests it includes.
pub fn set_agent_attention(app: &AppHandle, attention: u32, waiting: u32) {
    sync_tray_with(app, |inner| {
        inner.agent_attention = attention;
        inner.agent_waiting = waiting;
    });
}

/// Sets the recording state shown by the tray (icon + Cancel/model menu).
pub fn set_tray_state(app: &AppHandle, state: TrayIconState) {
    sync_tray_with(app, |inner| inner.icon_state = state);
}

/// Re-syncs the tray after something other than the recording state changed
/// (theme, Secure Input warning, notices). The recording state itself is
/// preserved.
pub fn refresh_tray_icon(app: &AppHandle) {
    sync_tray(app);
}

/// Re-syncs the tray after something the menu depends on changed (model
/// list/selection/loaded state, language, settings).
pub fn update_tray_menu(app: &AppHandle) {
    sync_tray(app);
}

/// Rebuild the menu even if nothing it shows changed: clicking a check item
/// toggles it natively, so re-picking the active one would leave it unchecked.
pub fn rebuild_tray_menu(app: &AppHandle) {
    sync_tray_with(app, |inner| inner.applied_menu = None);
}

/// Records the current desired tray state and schedules one apply on the main
/// thread (or lets an already-pending apply pick it up). Never blocks on the
/// main thread.
///
/// The snapshot (settings, model list, loaded state) is computed on the
/// *calling* thread on purpose: the main-thread applier must not take manager
/// locks that a worker may hold across slow work (see #1716).
pub fn sync_tray(app: &AppHandle) {
    sync_tray_with(app, |_| {});
}

fn sync_tray_with(app: &AppHandle, update: impl FnOnce(&mut TrayInner)) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };

    // Record intent and claim a sequence number in one critical section, so
    // sequence order == the order in which state changes were requested.
    let (seq, icon_state) = {
        let mut inner = state.lock();
        update(&mut inner);
        inner.next_seq += 1;
        (inner.next_seq, inner.icon_state)
    };

    // Tray not built yet (early secure-input monitor callbacks). The intent
    // is kept and picked up by the first sync after the tray exists.
    if app.try_state::<TrayIcon>().is_none() {
        return;
    }

    let desired = compute_desired(app, icon_state);

    // Decode the icon off the main thread, once per path, outside the lock.
    let needs_icon = !state.lock().icons.contains_key(desired.icon_path);
    let loaded_icon = if needs_icon {
        match load_tray_icon(
            app.path()
                .resolve(desired.icon_path, tauri::path::BaseDirectory::Resource),
        ) {
            Ok(image) => Some(image),
            Err(err) => {
                error!("Failed to load tray icon '{}': {err}", desired.icon_path);
                None
            }
        }
    } else {
        None
    };

    let schedule = {
        let mut inner = state.lock();
        if let Some(image) = loaded_icon {
            inner.icons.insert(desired.icon_path, image);
        }
        if seq < inner.desired_seq {
            // A request triggered after this one already stored its snapshot
            // (and scheduled an apply). Ours is stale; drop it.
            trace!(
                "tray sync: request {seq} superseded by {}",
                inner.desired_seq
            );
            return;
        }
        inner.desired = Some(desired);
        inner.desired_seq = seq;
        // If an apply is already pending it will read the snapshot we just
        // stored; otherwise schedule one.
        !std::mem::replace(&mut inner.pending, true)
    };

    if schedule {
        post_apply(app);
    } else {
        trace!("tray sync: apply already pending");
    }
}

type MicList = (Vec<(String, String)>, Option<String>);

/// How long the tray trusts its microphone list: device scans can be slow or block on a busy
/// audio driver, and the tray syncs on every dictation start and stop (VC R2-M5).
const MIC_LIST_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// The tray's microphones `(id, name)` and the default's name. A "mic:" item stores the id, which
/// is what the recorder opens (t6-23: it stored the name, and that mic was never found).
fn mic_list(inputs: &[crate::audio::mic::MicInput]) -> MicList {
    (
        inputs
            .iter()
            .map(|d| (d.id.clone(), d.name.clone()))
            .collect(),
        inputs.iter().find(|d| d.is_default).map(|d| d.name.clone()),
    )
}

/// The input devices `(id, name)` and the default's name, scanned at most once a minute.
fn cached_mics() -> MicList {
    static CACHE: Mutex<Option<(Instant, MicList)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, list)) = cache.as_ref() {
        if at.elapsed() < MIC_LIST_TTL {
            return list.clone();
        }
    }
    let list = match crate::audio::mic::mic_inputs() {
        Ok(inputs) => mic_list(&inputs),
        Err(e) => {
            warn!("tray: listing microphones failed: {e}");
            (Vec::new(), None)
        }
    };
    *cache = Some((Instant::now(), list.clone()));
    list
}

/// d197 (vc-t17-snap-M1): what the tray shows from whisper.db: the keybinds and the
/// keep-dictations switch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StoreLines {
    keys: crate::tray_menu::Keys,
    keep_dictations: bool,
}

/// d197 (vc-t17-snap-M1): the tray's [`StoreLines`], kept here so a tray sync never reads
/// whisper.db on its caller's thread (the dictation session's, at each take's start, draft chunk
/// and end, and a mic change). They load on their own thread after each write the database
/// counts ([`crate::store::db::Db::changes`]); until then the tray shows the last ones.
#[derive(Default)]
struct StoreCache {
    lines: StoreLines,
    /// The database's write count the lines were read at; `None` before the first load.
    changes: Option<u64>,
    /// A load runs.
    loading: bool,
}

impl StoreCache {
    /// The lines to show now, and whether to start a load: the database (`changes`, `None`
    /// while it isn't open) wrote since the last one, and none runs.
    fn take(&mut self, changes: Option<u64>) -> (StoreLines, bool) {
        let start = changes.is_some() && changes != self.changes && !self.loading;
        if start {
            self.loading = true;
        }
        (self.lines.clone(), start)
    }

    /// A load read `lines` at write count `changes`.
    fn loaded(&mut self, changes: u64, lines: StoreLines) {
        self.lines = lines;
        self.changes = Some(changes);
        self.loading = false;
    }

    /// A load failed: the next sync tries again.
    fn failed(&mut self) {
        self.loading = false;
    }
}

/// The database's write count, then the tray's lines read at it (`load_store_lines`).
fn read_store_lines_counted(db: &crate::store::db::Db) -> anyhow::Result<(u64, StoreLines)> {
    // op-snap-M2: SQLite counts a write in its commit hook, before the commit lands, so the count
    // is read under the writer's guard (on the tray-store-lines thread, never the tray's).
    let changes = db.changes_landed();
    Ok((changes, read_store_lines(db)?))
}

/// Reads the tray's lines from whisper.db, on its read connection (never behind a write).
fn read_store_lines(db: &crate::store::db::Db) -> anyhow::Result<StoreLines> {
    let db = &db.reading();
    let binds = crate::ipc::settings::keybinds_of(db)?;
    let get = |a: &str| {
        binds
            .iter()
            .find(|k| k.action == a)
            .map(|k| k.binding.clone())
            .unwrap_or_default()
    };
    Ok(StoreLines {
        keys: crate::tray_menu::Keys {
            dictation: get("dictation"),
            meeting: get("meeting"),
            agent: get("agent"),
            flag: get("flag"),
        },
        keep_dictations: crate::ipc::settings::keep_dictations_of(db)?,
    })
}

/// Loads the tray's [`StoreLines`] on their own thread, then syncs the tray to show them. The
/// write count is taken first: a write during the read leaves the lines behind it, so the next
/// sync loads again.
fn load_store_lines(app: &AppHandle, db: crate::store::db::Db) {
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("tray-store-lines".into())
        .spawn(move || {
            let app = handle;
            let read = read_store_lines_counted(&db);
            {
                let state = app.state::<TrayState>();
                let mut inner = state.lock();
                match read {
                    Ok((changes, lines)) => inner.store.loaded(changes, lines),
                    Err(e) => {
                        warn!("tray: the keybinds and keep-dictations didn't load: {e:#}");
                        inner.store.failed();
                        return;
                    }
                }
            }
            sync_tray(&app);
        });
    if let Err(e) = spawned {
        warn!("tray: the keybinds and keep-dictations can't load: {e}");
        if let Some(state) = app.try_state::<TrayState>() {
            state.lock().store.failed();
        }
    }
}

fn compute_desired(app: &AppHandle, icon_state: TrayIconState) -> TrayDesired {
    use crate::tray_menu::icon_stem;
    let settings = settings::get_settings(app);
    let theme = get_current_theme(app);
    let wm = app.state::<WorkMode>();
    let (meeting_started, agent_waiting, agent_busy, agent_note, agent_attention) = {
        let state = app.state::<TrayState>();
        let inner = state.lock();
        (
            inner.meeting_started,
            inner.agent_waiting,
            inner.agent_busy,
            inner.agent_note.clone(),
            inner.agent_attention,
        )
    };
    let meeting_error = app.state::<TrayState>().lock().meeting_error.is_some();

    // vc-t17-snap-M1: the keybinds and keep-dictations come from the tray's own copy; this
    // thread (often the dictation session's) never reads whisper.db. The write count is
    // lock-free.
    let db = app
        .try_state::<crate::store::StoreState>()
        .and_then(|s| s.0.get().cloned());
    let (lines, load) = app
        .state::<TrayState>()
        .lock()
        .store
        .take(db.as_ref().map(|db| db.changes()));
    if load {
        if let Some(db) = db {
            load_store_lines(app, db);
        }
    }
    let StoreLines {
        keys,
        keep_dictations,
    } = lines;

    // The microphone submenu only shows while work mode is on; skip the device scan otherwise.
    // The microphone submenu only shows while work mode is on; the list is cached (VC R2-M5).
    let (mics, default_mic) = if wm.state() == WmState::On {
        cached_mics()
    } else {
        (Vec::new(), None)
    };

    let view = MenuInputs {
        work: wm.state(),
        listening: icon_state == TrayIconState::Recording,
        drafting: icon_state == TrayIconState::Transcribing,
        meeting_mins: meeting_mins(meeting_started, Instant::now()),
        agent_waiting,
        agent_busy,
        agent_note,
        agent_attention,
        notice: notices::tray_headline(app).map(|n| n.code),
        meeting_error,
        off_at: wm.off_at().map(|t| {
            crate::tray_menu::clock(
                t.with_timezone(&chrono::Local).time(),
                &short_time_pattern(),
            )
        }),
        can_copy_last: app
            .try_state::<crate::dictation::DictationState>()
            .is_some_and(|d| d.last().is_some()),
        keys,
        mics,
        mic: settings.selected_microphone.clone(),
        default_mic,
        // KD-L1: the same switch Settings and the footer show.
        keep_dictations,
    };
    TrayDesired {
        icon_path: get_icon_path(theme, &icon_stem(&view)),
        menu: view,
    }
}

fn post_apply(app: &AppHandle) {
    let handle = app.clone();
    if let Err(err) = app.run_on_main_thread(move || apply_on_main(&handle)) {
        // Event loop is gone (shutdown). Clear `pending` so a later call, if
        // any, doesn't wait forever for an apply that will never run.
        error!("Failed to dispatch tray update to the main thread: {err}");
        if let Some(state) = app.try_state::<TrayState>() {
            state.lock().pending = false;
        }
    }
}

/// The single writer to the native tray. Runs on the main thread.
fn apply_on_main(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let Some(tray) = app.try_state::<TrayIcon>() else {
        return;
    };

    let started = Instant::now();
    let (desired, icon, icon_changed, menu_changed) = {
        let mut inner = state.lock();
        inner.pending = false;
        let Some(desired) = inner.desired.clone() else {
            return;
        };
        let icon_changed = inner.applied_icon != Some(desired.icon_path);
        let menu_changed = inner.applied_menu.as_ref() != Some(&desired.menu);
        if !icon_changed && !menu_changed {
            trace!("tray apply: nothing changed");
            return;
        }
        let icon = inner.icons.get(desired.icon_path).cloned();
        (desired, icon, icon_changed, menu_changed)
    };

    // Each part is recorded as applied only if its native call succeeded, so a
    // transient failure is retried on the next sync instead of being
    // remembered as displayed.
    let mut icon_ok = false;
    if icon_changed {
        match icon {
            Some(image) => match tray.set_icon_with_as_template(Some(image), true) {
                Ok(()) => icon_ok = true,
                Err(err) => error!("Failed to update tray icon '{}': {err}", desired.icon_path),
            },
            None => error!("Tray icon '{}' is not loaded", desired.icon_path),
        }
    }

    let mut menu_ok = false;
    if menu_changed {
        match build_menu(app, &desired.menu) {
            Ok((menu, tooltip)) => match tray.set_menu(Some(menu)) {
                Ok(()) => {
                    menu_ok = true;
                    // Best-effort: logged, not retried. The tooltip is cosmetic
                    // and can only fail on Windows, where a failing
                    // Shell_NotifyIcon call means the icon is failing too.
                    // Gating `menu_ok` on it would re-run the full menu
                    // rebuild on every sync for the cheapest mutation.
                    if let Err(err) = tray.set_tooltip(Some(tooltip)) {
                        error!("Failed to set tray tooltip: {err}");
                    }
                }
                Err(err) => error!("Failed to set tray menu: {err}"),
            },
            Err(err) => error!("Failed to build tray menu: {err}"),
        }
    }

    {
        let mut inner = state.lock();
        if icon_ok {
            inner.applied_icon = Some(desired.icon_path);
        }
        if menu_ok {
            inner.applied_menu = Some(desired.menu.clone());
        }
    }

    debug!(
        "tray apply: icon={} menu={} busy={} took={:?}",
        if icon_changed {
            desired.icon_path
        } else {
            "unchanged"
        },
        if menu_changed { "rebuilt" } else { "unchanged" },
        desired.menu.listening || desired.menu.drafting,
        started.elapsed()
    );
}

fn load_tray_icon(resolved_icon_path: tauri::Result<PathBuf>) -> tauri::Result<Image<'static>> {
    let resolved_icon_path = resolved_icon_path?;
    Image::from_path(&resolved_icon_path).map(Image::to_owned)
}

pub fn tray_tooltip() -> String {
    crate::trial::label(crate::tray_menu::tooltip(&MenuInputs::default()))
}

/// Builds the native tray menu and tooltip from the view (docs/design/tray.md).
fn build_menu(app: &AppHandle, inputs: &MenuInputs) -> tauri::Result<(Menu<tauri::Wry>, String)> {
    use crate::tray_menu::{items, tooltip, Item};
    let menu = Menu::new(app)?;
    for item in items(inputs) {
        match item {
            Item::Entry {
                id,
                label,
                enabled,
                accel,
            } => menu.append(&MenuItem::with_id(
                app,
                id,
                &label,
                enabled,
                accel.as_deref(),
            )?)?,
            Item::Separator => menu.append(&PredefinedMenuItem::separator(app)?)?,
            Item::Microphones(mics) => {
                let sub = Submenu::with_id(app, "microphone", "Microphone", true)?;
                for (id, label, checked) in mics {
                    sub.append(&CheckMenuItem::with_id(
                        app,
                        &id,
                        &label,
                        true,
                        checked,
                        None::<&str>,
                    )?)?;
                }
                menu.append(&sub)?;
            }
        }
    }
    Ok((menu, crate::trial::label(tooltip(inputs))))
}

pub fn set_tray_visibility(app: &AppHandle, visible: bool) {
    let tray = app.state::<TrayIcon>();
    if let Err(e) = tray.set_visible(visible) {
        error!("Failed to set tray visibility: {}", e);
    } else {
        info!("Tray visibility set to: {}", visible);
    }
}

/// Recovery for the macOS tray-disappearance bug (#1948, tauri-apps/tauri#12060):
/// the `NSStatusItem` can silently vanish with no error surfaced to the app.
/// Hiding and re-showing the tray recreates it with its current icon, menu and
/// tooltip. Called when the user "relaunches" Whisper while it is already running
/// (`RunEvent::Reopen` for Spotlight/Finder/Dock, the single-instance callback
/// for a second process) — the natural "where did my icon go?" moment — so a
/// relaunch brings the icon back without a full quit.
#[cfg(target_os = "macos")]
pub fn recreate_tray_icon(app: &AppHandle) {
    let no_tray = app
        .try_state::<crate::cli::CliArgs>()
        .map(|args| args.no_tray)
        .unwrap_or(false);
    if no_tray || !settings::get_settings(app).show_tray_icon {
        return;
    }
    let Some(tray) = app.try_state::<TrayIcon>() else {
        return;
    };
    info!("Recreating tray icon on relaunch");
    if let Err(e) = tray.set_visible(false).and_then(|_| tray.set_visible(true)) {
        error!("Failed to recreate tray icon: {}", e);
    }
}

/// "Copy last dictation": the last dictated text, held in memory only (nothing records dictations),
/// put on the clipboard with the exclusions (no clipboard history, cloud or monitors).
pub fn copy_last_dictation(app: &AppHandle) {
    let Some(text) = app.state::<crate::dictation::DictationState>().last() else {
        return warn!("no dictation yet to copy");
    };
    #[cfg(windows)]
    if let Err(err) = crate::input::insert::to_clipboard(&text) {
        return error!("copying the last dictation: {err:#}");
    }
    #[cfg(not(windows))]
    let _ = text;
    info!("copied the last dictation from the tray");
}

#[cfg(test)]
mod tests {
    use super::{
        get_icon_path, load_tray_icon, meeting_mins, read_store_lines, read_store_lines_counted,
        to_next_minute, AppTheme, StoreCache, StoreLines, TrayState, TICK_MARGIN,
    };
    use std::time::{Duration, Instant};

    /// op-snap-M2 (with op-snap-M1): SQLite runs the commit hook, which counts the write, before
    /// the commit is written. A tray load that runs in that moment must still read the write it
    /// counts: lines kept with the new count and the old values stay until the next write.
    #[test]
    fn op_snap_m2_the_tray_lines_read_at_a_count_hold_that_write() {
        let (db, _tmp) = crate::store::db::tests::temp_db();
        let stall = db.on_change_full();
        let before = db.changes();
        let writer = db.clone();
        let write = std::thread::spawn(move || {
            writer
                .set_setting(crate::ipc::settings::KEEP_DICTATIONS_KEY, "on")
                .unwrap()
        });
        // The hook has counted the write and waits on the full listener, inside the commit.
        let end = Instant::now() + Duration::from_secs(5);
        while db.changes() == before && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(db.changes() > before, "the write was counted");
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = db.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_store_lines_counted(&reader).map_err(|e| format!("{e:#}")));
        });
        // Time for a load that doesn't wait for the commit to finish while it waits.
        let early = rx.recv_timeout(Duration::from_millis(500)).ok();
        let read_early = early.is_some();
        stall.recv().unwrap();
        write.join().unwrap();
        let (changes, lines) = early
            .unwrap_or_else(|| {
                rx.recv_timeout(Duration::from_secs(5))
                    .expect("the load ended")
            })
            .unwrap();
        assert!(changes > before, "read at the write's count");
        assert!(
            lines.keep_dictations,
            "the tray took the write's count with the lines from before it (it read early: \
             {read_early})"
        );
    }

    /// vc-t17-snap-M1: a tray sync reads nothing from whisper.db while its lines are current: one
    /// load per write the database counts, never two at once, and a failed one is tried again.
    #[test]
    fn d197_the_tray_loads_its_store_lines_once_per_write() {
        let mut c = StoreCache::default();
        let (lines, load) = c.take(None);
        assert!(!load, "no store open: nothing to load");
        assert_eq!(lines, StoreLines::default());
        let (_, load) = c.take(Some(5));
        assert!(load, "the first sync with the store open starts a load");
        let (_, load) = c.take(Some(5));
        assert!(!load, "one load at a time");
        let kept = StoreLines {
            keep_dictations: true,
            ..StoreLines::default()
        };
        c.loaded(5, kept.clone());
        let (lines, load) = c.take(Some(5));
        assert_eq!(lines, kept);
        assert!(!load, "current: the sync reads nothing");
        let (lines, load) = c.take(Some(6));
        assert!(load, "a write since: one load");
        assert_eq!(lines, kept, "the last lines show until it's in");
        c.failed();
        let (_, load) = c.take(Some(6));
        assert!(load, "a failed load is tried again");
    }

    /// vc-t17-snap-M1 with VB's note: the tray's lines load on the read connection, never behind
    /// the writer.
    #[test]
    fn d197_the_tray_store_lines_load_while_the_writer_is_held() {
        let (db, _tmp) = crate::store::db::tests::temp_db();
        crate::ipc::settings::set_keep_dictations_of(&db, true, &db.docs().join("debug")).unwrap();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let holder = db.clone();
        let hold = std::thread::spawn(move || {
            let _conn = holder.conn();
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });
        held_rx.recv().unwrap();
        let started = Instant::now();
        let lines = read_store_lines(&db).unwrap();
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(500),
            "the tray's read waited {took:?} for the writer"
        );
        assert!(lines.keep_dictations);
        assert!(!lines.keys.dictation.is_empty(), "{lines:?}");
        hold.join().unwrap();
    }

    /// t6-vf-211: the ticker sleeps to just past the clock's next minute flip, counted from the
    /// meeting's start, not a flat 60 s from whenever it woke.
    #[test]
    fn the_meeting_ticker_sleeps_to_the_next_minute_flip() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        assert_eq!(
            to_next_minute(t, at(0)),
            Duration::from_secs(60) + TICK_MARGIN
        );
        assert_eq!(
            to_next_minute(t, at(59_500)),
            Duration::from_millis(500) + TICK_MARGIN
        );
        assert_eq!(
            to_next_minute(t, at(61_000)),
            Duration::from_secs(59) + TICK_MARGIN
        );
        assert_eq!(
            to_next_minute(t, at(120_000)),
            Duration::from_secs(60) + TICK_MARGIN
        );
        // A tick that wakes just after a flip, past its margin, still sleeps to the following one.
        assert_eq!(
            to_next_minute(t, at(180_200)),
            Duration::from_millis(59_800) + TICK_MARGIN
        );
        // Each wake lands on a flip: the minutes it reads move by one each time.
        let mut now = at(7_000);
        let mut mins = Vec::new();
        for _ in 0..3 {
            now += to_next_minute(t, now);
            mins.push(meeting_mins(Some(t), now).unwrap());
        }
        assert_eq!(mins, [1, 2, 3]);
    }

    /// t6-23: a tray "mic:" item carries the device id (what the recorder opens), showing its name.
    #[test]
    fn tray_mics_carry_their_id() {
        use crate::audio::mic::MicInput;
        let inputs = [
            MicInput {
                id: "wasapi:{a}".into(),
                name: "Yeti".into(),
                is_default: false,
            },
            MicInput {
                id: "wasapi:{b}".into(),
                name: "Laptop mic".into(),
                is_default: true,
            },
        ];
        let (mics, default) = super::mic_list(&inputs);
        assert_eq!(
            mics,
            [
                ("wasapi:{a}".to_string(), "Yeti".to_string()),
                ("wasapi:{b}".to_string(), "Laptop mic".to_string())
            ]
        );
        assert_eq!(default.as_deref(), Some("Laptop mic"));
    }

    /// vf-211: the clock reads the time since the meeting started, however many ticks ran.
    #[test]
    fn the_meeting_clock_counts_from_the_start() {
        let t = Instant::now();
        assert_eq!(meeting_mins(None, t), None);
        assert_eq!(meeting_mins(Some(t), t), Some(0));
        assert_eq!(meeting_mins(Some(t), t + Duration::from_secs(59)), Some(0));
        assert_eq!(meeting_mins(Some(t), t + Duration::from_secs(125)), Some(2));
        assert_eq!(
            meeting_mins(Some(t), t + Duration::from_secs(3840)),
            Some(64)
        );
    }

    /// VB on tray-followups: `set_meeting` twice for the same notes starts one clock, not two.
    #[test]
    fn the_same_meeting_twice_starts_one_clock() {
        let state = TrayState::new();
        let mut inner = state.lock();
        let t = Instant::now();
        assert!(
            inner.set_meeting(Some(t)),
            "the first call starts the clock"
        );
        assert!(!inner.set_meeting(Some(t)), "the second starts no other");
        assert!(inner.meeting_clock_ticks(t));
    }

    /// The clock stops with its meeting; the next meeting gets its own.
    #[test]
    fn the_clock_ends_with_its_meeting() {
        let state = TrayState::new();
        let mut inner = state.lock();
        let t = Instant::now();
        assert!(inner.set_meeting(Some(t)));
        inner.set_meeting(None);
        assert!(!inner.meeting_clock_ticks(t), "stopped: the ticker ends");
        let next = t + Duration::from_secs(1);
        assert!(
            inner.set_meeting(Some(next)),
            "the next meeting starts its clock"
        );
        assert!(inner.meeting_clock_ticks(next));
    }

    /// Stopped and told again before the ticker woke: the sleeping ticker carries on, no second.
    #[test]
    fn told_again_before_the_ticker_wakes_starts_no_second() {
        let state = TrayState::new();
        let mut inner = state.lock();
        let t = Instant::now();
        assert!(inner.set_meeting(Some(t)));
        inner.set_meeting(None);
        assert!(!inner.set_meeting(Some(t)));
        assert!(
            inner.meeting_clock_ticks(t),
            "the first ticker still runs it"
        );
    }

    /// New notes while the old ticker sleeps: the old one ends without taking the new one's place.
    #[test]
    fn an_old_ticker_ends_without_freeing_the_new_ones_place() {
        let state = TrayState::new();
        let mut inner = state.lock();
        let old = Instant::now();
        let new = old + Duration::from_secs(1);
        assert!(inner.set_meeting(Some(old)));
        assert!(
            inner.set_meeting(Some(new)),
            "new notes start their own clock"
        );
        assert!(!inner.meeting_clock_ticks(old));
        assert!(!inner.set_meeting(Some(new)), "the new clock still runs");
        assert!(inner.meeting_clock_ticks(new));
    }

    /// vc-hunt-M3: a meeting error stays in the tray until the user opens that meeting (any
    /// meeting, for an error with none), clicks its line, or starts the next meeting.
    #[test]
    fn ux_a_meeting_error_shows_until_seen_or_the_next_meeting() {
        let state = TrayState::new();
        let mut inner = state.lock();
        inner.meeting_failed(Some(5));
        assert_eq!(inner.meeting_error, Some(Some(5)));
        assert!(
            !inner.meeting_error_seen(Some(6)),
            "another meeting: still shown"
        );
        assert!(inner.meeting_error_seen(Some(5)));
        assert_eq!(inner.meeting_error, None);
        assert!(!inner.meeting_error_seen(None), "nothing left to clear");

        inner.meeting_failed(None);
        assert!(
            inner.meeting_error_seen(Some(6)),
            "no meeting to open: any one"
        );
        inner.meeting_failed(Some(5));
        assert!(inner.meeting_error_seen(None), "the tray's line, clicked");

        inner.meeting_failed(Some(5));
        inner.set_meeting(None);
        assert_eq!(inner.meeting_error, Some(Some(5)), "a stop leaves it");
        inner.set_meeting(Some(Instant::now()));
        assert_eq!(inner.meeting_error, None, "the next meeting started");
    }

    #[test]
    fn tray_icon_resolution_failure_is_returned_instead_of_panicking() {
        let result = load_tray_icon(Err(tauri::Error::UnknownPath));
        assert!(result.is_err());
    }

    /// Every state's pebble exists for both taskbar themes, and the path is stable per stem.
    #[test]
    fn every_tray_icon_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for theme in [AppTheme::Dark, AppTheme::Light] {
            for fill in ["off", "loading", "on"] {
                for mark in ["none", "listening", "drafting", "meeting", "agent", "error"] {
                    let p = get_icon_path(theme.clone(), &format!("{fill}-{mark}"));
                    assert!(root.join(p).is_file(), "{p} is missing");
                }
            }
        }
        assert!(std::ptr::eq(
            get_icon_path(AppTheme::Dark, "on-none"),
            get_icon_path(AppTheme::Dark, "on-none")
        ));
        assert_eq!(
            get_icon_path(AppTheme::Light, "off-none"),
            "resources/tray/light/off-none.png"
        );
    }
}
