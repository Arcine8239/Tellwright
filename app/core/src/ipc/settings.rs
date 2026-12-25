//! IPC for the dictation settings tab: modes, comment banks, rulesheets, the app-to-mode table and
//! keybinds. Registered once in `ipc/mod.rs`. Each command is a thin wrapper over a function that
//! takes the database, so the logic is tested without a running app.

use super::offmain;
use super::write_lost::lost;
use crate::audio::mic::MicTest;
use crate::input::hotkey::HotkeyId;
use crate::legacy_data::{OldHistoryPlaces, OldHistoryPlacesDeleted};
use crate::store::db::Db;
use crate::store::StoreState;
use crate::workmode::{ModelsStatus, WmState, WorkMode};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use whisper_ai::store::Store;

/// One saved comment in a mode's bank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CommentRow {
    pub id: i64,
    pub at: String,
    pub draft: String,
    pub text: String,
}

/// One row of the app-to-mode table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModeRow {
    pub exe: String,
    pub title_contains: String,
    pub mode: String,
    pub priority: i32,
}

/// One keybind: the action and its key combination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Keybind {
    pub action: String,
    pub binding: String,
}

/// Which layers a word feeds (t10, decision 56): the recognizer's hotwords, the replacement layer, or
/// both. New words feed both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WordKind {
    Hotword,
    Replacement,
    Both,
}

/// Where a word came from: typed on the Words screen, learned from a draft edit or an edit after
/// pasting, or imported from the old custom-words setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WordSource {
    Manual,
    Draft,
    AfterPaste,
    Import,
}

/// A suggested word waits for Keep (or a second identical correction); an active one is used; a
/// removed one (Undo) is never learned again on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WordState {
    Suggested,
    Active,
    Removed,
}

/// One entry of the user's word list ("Words", t10 W1): the spelling as the user writes it and the
/// heard forms the recognizer produced for it. `hits` counts the times it was used, `last_used` is
/// when (RFC 3339, or none yet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WordRow {
    pub id: i64,
    pub text: String,
    pub heard: Vec<String>,
    /// The heard forms of `heard` learned once and waiting for Keep (or a second identical
    /// correction); they don't replace yet.
    pub pending: Vec<String>,
    /// The heard forms of `heard` switched off by decision 168: learned before the rule, from one
    /// real word to another. They don't replace until the user turns one back on
    /// (`words_switch_on`).
    pub off: Vec<String>,
    pub kind: WordKind,
    pub source: WordSource,
    pub state: WordState,
    pub pinned: bool,
    pub hits: i64,
    pub created: String,
    pub last_used: Option<String>,
}

/// The keybind actions and their defaults (t6 "Rules every plan shares", the hotkey registry), in the
/// settings screen's format: lowercase, modifiers first, joined by `+`. The one place the core keeps
/// them (`HotkeyId::default_combo` reads them; t6-20): a new default is a one-line change here.
/// Only an action with no stored row takes its default, so a changed default never replaces a key
/// already saved (decision 55): saving any keybind stores every action's binding, the old defaults
/// included, and those stay.
pub const DEFAULT_KEYBINDS: [(&str, &str); 4] = [
    ("dictation", "ctrl+alt+d"),
    ("agent", "ctrl+alt+a"),
    // Decision 78(e): Ctrl+Alt+M is taken on the user's machine; the Operator's probe found
    // Ctrl+Alt+Shift+M free.
    ("meeting", "ctrl+alt+shift+m"),
    ("flag", "ctrl+alt+f"),
];

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn db<'a>(state: &'a State<'_, StoreState>) -> Result<&'a Db, String> {
    state
        .0
        .get()
        .ok_or_else(|| "the database is not open".to_string())
}

/// Every action with its binding: the stored one, else the default. Always in `DEFAULT_KEYBINDS` order.
pub(crate) fn keybinds_of(db: &Db) -> anyhow::Result<Vec<Keybind>> {
    Ok(with_default_keybinds(db.keybinds()?))
}

/// Every action's binding: the stored one, else its default.
fn with_default_keybinds(stored: Vec<Keybind>) -> Vec<Keybind> {
    DEFAULT_KEYBINDS
        .iter()
        .map(|(action, default)| Keybind {
            action: action.to_string(),
            binding: stored
                .iter()
                .find(|k| k.action == *action)
                .map_or_else(|| default.to_string(), |k| k.binding.clone()),
        })
        .collect()
}

/// Stores keybinds for known actions (`merged_keybinds_of` checks them). The command registers
/// before it stores (`set_keybinds`); tests store directly.
#[cfg(test)]
pub(crate) fn set_keybinds_of(db: &Db, binds: &[Keybind]) -> anyhow::Result<()> {
    db.set_keybinds(&merged_keybinds_of(db, binds)?)
}

/// Every action's binding once `binds` is applied over the stored ones, not yet stored. Refuses
/// unknown actions, empty bindings, and two actions on one combination (compared case- and
/// space-insensitively), counting the bindings not being changed.
pub(crate) fn merged_keybinds_of(db: &Db, binds: &[Keybind]) -> anyhow::Result<Vec<Keybind>> {
    let norm = |b: &str| {
        b.split_whitespace()
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let mut all = keybinds_of(db)?;
    for b in binds {
        anyhow::ensure!(
            DEFAULT_KEYBINDS.iter().any(|(a, _)| *a == b.action),
            "unknown keybind action {:?}",
            b.action
        );
        anyhow::ensure!(
            !b.binding.trim().is_empty(),
            "the {} keybind is empty",
            b.action
        );
        let slot = all
            .iter_mut()
            .find(|k| k.action == b.action)
            .expect("known action");
        slot.binding = b.binding.trim().to_string();
    }
    for (i, a) in all.iter().enumerate() {
        if let Some(b) = all[i + 1..]
            .iter()
            .find(|b| norm(&b.binding) == norm(&a.binding))
        {
            anyhow::bail!("{} and {} would share {}", a.action, b.action, a.binding);
        }
    }
    Ok(all)
}

pub(crate) fn set_mode_table_of(db: &Db, rows: &[ModeRow]) -> anyhow::Result<()> {
    db.set_mode_table(rows)
}

#[tauri::command]
#[specta::specta]
pub fn list_modes(state: State<'_, StoreState>) -> Result<Vec<String>, String> {
    db(&state)?.list_modes().map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn get_comments(state: State<'_, StoreState>, mode: String) -> Result<Vec<CommentRow>, String> {
    db(&state)?.comment_rows(&mode).map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn delete_comment(state: State<'_, StoreState>, mode: String, id: i64) -> Result<(), String> {
    db(&state)?.delete_comment(&mode, id).map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn get_rulesheet(state: State<'_, StoreState>, mode: String) -> Result<String, String> {
    db(&state)?.rulesheet(&mode).map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn set_rulesheet(
    state: State<'_, StoreState>,
    mode: String,
    text: String,
) -> Result<(), String> {
    db(&state)?.set_rulesheet(&mode, &text).map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn get_mode_table(state: State<'_, StoreState>) -> Result<Vec<ModeRow>, String> {
    db(&state)?.mode_table().map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn set_mode_table(state: State<'_, StoreState>, rows: Vec<ModeRow>) -> Result<(), String> {
    set_mode_table_of(db(&state)?, &rows).map_err(err)
}

#[tauri::command]
#[specta::specta]
pub fn get_keybinds(state: State<'_, StoreState>) -> Result<Vec<Keybind>, String> {
    keybinds_of(db(&state)?).map_err(err)
}

/// Stores the keybinds and applies the global ones live (dictation's, t6-20; the voice agent's,
/// t6-31): each new combo is registered before anything is stored. One Windows refuses is an error
/// here (the screen says why) and nothing is stored; both keep their old combos. The other actions'
/// keybinds are their features' own.
#[tauri::command]
#[specta::specta]
pub fn set_keybinds(
    app: tauri::AppHandle,
    state: State<'_, StoreState>,
    binds: Vec<Keybind>,
) -> Result<(), String> {
    let db = db(&state)?;
    let all = merged_keybinds_of(db, &binds).map_err(err)?;
    let before = keybinds_of(db).map_err(err)?;
    let pairs: Vec<(HotkeyId, String, String)> = crate::dictation::keybind::LIVE
        .iter()
        .map(|&id| {
            let old = crate::dictation::keybind::binding_of(&before, id);
            (id, old, crate::dictation::keybind::binding_of(&all, id))
        })
        .collect();
    let changes: Vec<(HotkeyId, &str, &str)> = pairs
        .iter()
        .map(|(id, old, new)| (*id, old.as_str(), new.as_str()))
        .collect();
    crate::dictation::keybind::change(&app, &changes, || db.set_keybinds(&all).map_err(err))
}

/// The idle time-out choices the settings screen offers, as stored.
const IDLE_CHOICES: [&str; 4] = ["15", "30", "60", "never"];
const IDLE_KEY: &str = "work_mode_idle";

/// The time-out for a stored choice: minutes, or `None` for never.
pub(crate) fn idle_from(choice: &str) -> anyhow::Result<Option<chrono::Duration>> {
    match choice {
        "never" => Ok(None),
        "15" | "30" | "60" => Ok(Some(chrono::Duration::minutes(choice.parse()?))),
        other => anyhow::bail!("{other:?} is not an idle time-out (15, 30, 60 or never)"),
    }
}

/// The stored idle choice, `"30"` when never set (the plan's default).
pub(crate) fn idle_choice(db: &Db) -> anyhow::Result<String> {
    Ok(db
        .setting(IDLE_KEY)?
        .filter(|v| IDLE_CHOICES.contains(&v.as_str()))
        .unwrap_or_else(|| "30".to_string()))
}

/// Stores the choice and applies it to work mode at once.
pub(crate) fn set_idle_choice(db: &Db, wm: &WorkMode, choice: &str) -> anyhow::Result<()> {
    let after = idle_from(choice)?;
    db.set_setting(IDLE_KEY, choice)?;
    wm.set_idle(after);
    Ok(())
}

/// Whether work mode is on (loading counts as on: it is on its way).
#[tauri::command]
#[specta::specta]
pub fn work_mode_get(wm: State<'_, WorkMode>) -> Result<bool, String> {
    Ok(wm.state() != WmState::Off)
}

/// Which of the three work mode is in: "Off", "Loading" or "On", as the `work-mode` event says it.
/// For a page that must not call it on while the models still load (vc-hunt-L7).
#[tauri::command]
#[specta::specta]
pub fn work_mode_state(wm: State<'_, WorkMode>) -> Result<String, String> {
    Ok(format!("{:?}", wm.state()))
}

/// Turns work mode on or off by the user's hand; this overrides meeting holds.
/// Returns at once; the switch runs on its own thread (VB M1).
#[tauri::command]
#[specta::specta]
pub async fn work_mode_set(wm: State<'_, WorkMode>, on: bool) -> Result<(), String> {
    crate::workmode::off_thread(
        &wm,
        move |wm| {
            if on {
                wm.activate()
            } else {
                wm.deactivate()
            }
        },
    );
    Ok(())
}

/// The idle time-out: `"15"`, `"30"`, `"60"` (minutes) or `"never"`.
#[tauri::command]
#[specta::specta]
pub fn work_mode_idle_get(state: State<'_, StoreState>) -> Result<String, String> {
    idle_choice(db(&state)?).map_err(err)
}

/// Runs blocking work (files, devices, the database) off the main thread: Tauri runs sync commands
/// on it, which would freeze the UI and tray meanwhile (VC R2-M3).
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("background task failed: {e}"))?
}

#[tauri::command]
#[specta::specta]
pub async fn work_mode_idle_set(app: tauri::AppHandle, v: String) -> Result<(), String> {
    blocking(move || {
        use tauri::Manager;
        let db = app
            .state::<StoreState>()
            .0
            .get()
            .cloned()
            .ok_or("the database is not open")?;
        set_idle_choice(&db, &app.state::<WorkMode>(), &v).map_err(err)?;
        // The tray's "turns off at" line follows the new time-out (VC L-l).
        crate::tray::update_tray_menu(&app);
        Ok(())
    })
    .await
}

/// The models' measured state, for the read-only models page. Fields the app hasn't measured
/// (no recorded launch setting yet, no writer running) are `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ModelsInfo {
    /// The models folder as resolved (`WHISPER_MODELS`, else `%USERPROFILE%\\Whisper-models`).
    pub models_dir: String,
    /// The model files are on disk (else settings shows "Not downloaded" and the fix).
    pub speech_present: bool,
    /// `None` when Writing runs elsewhere, so no writing model is needed here.
    pub writer_present: Option<bool>,
    pub speech_loaded: bool,
    pub writer_loaded: bool,
    pub ctx_size: Option<u32>,
    pub need_bytes: Option<u64>,
    /// Live memory of the writer (`llama-server`) plus Whisper's own process (speech runs in it).
    pub used_bytes: Option<u64>,
    /// The memory budget the writer started with, as it reported it.
    pub budget_bytes: Option<u64>,
    /// The two text models' rows (t6 Task 15/16): the dictation model, loaded in work mode, and the
    /// meeting notes model, loaded only while meeting notes are made. `None` when `recorded.toml`
    /// can't be read.
    pub dictation_model: Option<crate::ipc::meeting::TextModelInfo>,
    pub meeting_model: Option<crate::ipc::meeting::TextModelInfo>,
    /// The final pass's Parakeet (the accuracy model) is on disk, the one its settings load
    /// (d165). `None` when the settings turn the pass off, so it needs no model.
    pub final_pass_present: Option<bool>,
    /// vc-fr-d165-L1: why the final pass's settings couldn't be read, so the page says it couldn't
    /// check (then `final_pass_present` is `None` too); never shown as the pass being off.
    pub final_pass_error: Option<String>,
    /// Meeting transcription's Parakeet and Silero are on disk (d165).
    pub meeting_speech_present: bool,
}

/// Which models are on disk in `models`, each checked at the exact paths its engine loads (d155):
/// the speech model (every file `whisper_ai::speech::model_files` names) and the writer named by
/// the recorded launch setting (its model and draft files, and llama-server where
/// `whisper_ai::llm::server_exe` says the engine runs it, vc-hunt-L11).
pub(crate) fn models_present(
    models: &std::path::Path,
    recorded: Option<&whisper_ai::llm::Recorded>,
) -> (bool, bool) {
    let speech = whisper_ai::speech::model_files(models)
        .iter()
        .all(|f| f.is_file());
    let writer = recorded.is_some_and(|r| crate::meeting::models::text_model_present(r, models))
        && whisper_ai::llm::server_exe(models).is_file();
    (speech, writer)
}

/// Whether the final pass's Parakeet `model` (as its settings pick it, `final_pass_setting`) is on
/// disk at the exact paths `Parakeet::load` opens (`whisper_ai::speech::final_pass::model_files`,
/// d165). `None` for no model: the settings turn the pass off, so nothing is missing.
pub(crate) fn final_pass_present(models: &std::path::Path, model: Option<&str>) -> Option<bool> {
    model.map(|m| {
        whisper_ai::speech::final_pass::model_files(models, m)
            .iter()
            .all(|f| f.is_file())
    })
}

/// Whether every file meeting transcription loads is on disk at the exact path it opens it
/// (`whisper_ai::meeting::asr::model_paths`: Parakeet and Silero, d165).
pub(crate) fn meeting_speech_present(models: &std::path::Path) -> bool {
    whisper_ai::meeting::asr::model_paths(models)
        .iter()
        .all(|f| f.is_file())
}

/// Whether the dictation model and the meeting notes model are needed on this PC.
pub(crate) fn roles_needed(
    rulesheet_on: whisper_ai::llm::Role,
    built_in: impl Fn(crate::ai_config::AiFeature) -> bool,
) -> (bool, bool) {
    use crate::ai_config::AiFeature;
    use whisper_ai::llm::Role;
    let rulesheet = built_in(AiFeature::Rulesheet);
    (
        built_in(AiFeature::Writing) || (rulesheet && rulesheet_on == Role::Dictation),
        built_in(AiFeature::MeetingSummary) || (rulesheet && rulesheet_on == Role::Meeting),
    )
}

/// Null for the text models nothing here needs: their work runs elsewhere.
pub(crate) fn mark_not_needed(info: &mut ModelsInfo, (dictation, meeting): (bool, bool)) {
    if !dictation {
        info.writer_present = None;
        if let Some(row) = &mut info.dictation_model {
            row.present = None;
        }
    }
    if let (false, Some(row)) = (meeting, &mut info.meeting_model) {
        row.present = None;
    }
}

/// `writers`: the process ids of the text model servers running (vc-hunt-L5), the writer.
/// `budget`: the memory those servers need (vc-llm-budget-L1); 0 with none running.
pub(crate) fn models_info_of(
    status: &ModelsStatus,
    writers: &[u32],
    budget: u64,
    recorded: Option<&whisper_ai::llm::Recorded>,
    (speech_present, writer_present): (bool, bool),
) -> ModelsInfo {
    ModelsInfo {
        models_dir: whisper_ai::models::models_dir()
            .to_string_lossy()
            .into_owned(),
        speech_present,
        writer_present: Some(writer_present),
        speech_loaded: status.speech_loaded(),
        writer_loaded: !writers.is_empty(),
        ctx_size: recorded.map(|r| r.ctx_size),
        need_bytes: recorded.map(|r| r.need_bytes),
        used_bytes: status.used_bytes(writers),
        budget_bytes: (budget > 0).then_some(budget),
        dictation_model: None,
        meeting_model: None,
        final_pass_present: None,
        final_pass_error: None,
        meeting_speech_present: false,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn models_info(app: tauri::AppHandle) -> Result<ModelsInfo, String> {
    blocking(move || {
        use tauri::Manager;
        let recorded = whisper_ai::llm::Recorded::load().ok();
        let dir = whisper_ai::models::models_dir();
        let present = models_present(&dir, recorded.as_ref());
        let roles = whisper_ai::llm::Roles::load()
            .ok()
            .map(crate::ai_config::with_files);
        let rulesheet_on = roles
            .as_ref()
            .map_or(whisper_ai::llm::Role::Meeting, |r| r.rulesheet_on);
        let needed = roles_needed(rulesheet_on, |f| !crate::ai_config::choice(f).is_remote());
        let (dictation_model, meeting_model) = crate::meeting::models::text_models_info(
            roles.as_ref(),
            &dir,
            crate::meeting::models::app_text_state,
        );
        // The Parakeet the final pass loads with the user's settings; none without the store (or
        // off Windows, where dictation doesn't run), as the pass doesn't load then either.
        // vc-fr-d165-L1: read on the store's read connection (never behind a held store, d197); a
        // read that fails is told as such, never as the pass being off.
        #[cfg(not(windows))]
        let final_model: Result<Option<String>, String> = Ok(None);
        #[cfg(windows)]
        let final_model = match app.state::<StoreState>().0.get() {
            None => Ok(None),
            Some(db) => match crate::dictation::final_pass_on_reader(db) {
                Ok(choice) => Ok(choice.map(|(_, model)| model)),
                Err(e) => {
                    log::warn!("models: the final pass settings couldn't be read: {e:#}");
                    Err(format!("{e:#}"))
                }
            },
        };
        let (final_pass_present, final_pass_error) = match final_model {
            Ok(model) => (final_pass_present(&dir, model.as_deref()), None),
            Err(e) => (None, Some(e)),
        };
        let mut info = ModelsInfo {
            dictation_model,
            meeting_model,
            final_pass_present,
            final_pass_error,
            meeting_speech_present: meeting_speech_present(&dir),
            ..models_info_of(
                &app.state::<ModelsStatus>(),
                &crate::meeting::models::app_text_pids(),
                crate::meeting::models::app_text_budget(),
                recorded.as_ref(),
                present,
            )
        };
        mark_not_needed(&mut info, needed);
        Ok(info)
    })
    .await
}

/// Where the mic test's `mic-meter` readings go: the calling window only, never a broadcast (the
/// overlay's `mic-level` carries a different payload, VA's round).
pub(crate) fn meter_target(calling_window: &str) -> tauri::EventTarget {
    tauri::EventTarget::webview_window(calling_window)
}

/// Opens the mic (`device`: an input device id, or a device name from an older UI; `None`, "" or
/// "default" the default; `audio::mic::meter_device`) and sends its level as the raw
/// `mic-meter` event (one f32 RMS 0..1, about 20 Hz) to the calling window only, until
/// `mic_level_stop` or that window closes. No model and no work mode are involved (first-run mic
/// test). Starting again restarts it.
#[tauri::command]
#[specta::specta]
pub async fn mic_level_start(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    device: Option<String>,
) -> Result<(), String> {
    use tauri::{Emitter, Manager};
    let label = window.label().to_string();
    // One close handler per window, however often it starts the test; closing a window stops
    // only a test that window started (VC L-j).
    static WATCHED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let first = {
        let mut w = WATCHED.lock().unwrap_or_else(|p| p.into_inner());
        let first = !w.contains(&label);
        if first {
            w.push(label.clone());
        }
        first
    };
    if first {
        let (app, label) = (app.clone(), label.clone());
        window.on_window_event(move |e| {
            if matches!(
                e,
                tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
            ) {
                app.state::<MicTest>().stop_if_owner(&label);
            }
            // A window made again with the same label needs its own handler (VC R3-L2).
            if matches!(e, tauri::WindowEvent::Destroyed) {
                WATCHED
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .retain(|l| l != &label);
            }
        });
    }
    blocking(move || {
        let handle = app.clone();
        let target = meter_target(&label);
        // An id, or a name from an older UI (t6-23); listing devices can stall, so it's here.
        let picked = device
            .as_deref()
            .is_some_and(|d| !crate::audio::mic::means_default(d));
        let device = if !picked {
            None
        } else {
            match crate::audio::mic::mic_inputs() {
                Ok(inputs) => crate::audio::mic::meter_device(device, &inputs),
                // Can't check: open it as given, and the recorder says what's wrong.
                Err(_) => device,
            }
        };
        app.state::<MicTest>()
            .start(device, label, move |level: f32| {
                let _ = handle.emit_to(target.clone(), crate::audio::mic::MIC_METER_EVENT, level);
            })
            .map_err(err)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn mic_level_stop(app: tauri::AppHandle) -> Result<(), String> {
    blocking(move || {
        use tauri::Manager;
        app.state::<MicTest>().stop();
        Ok(())
    })
    .await
}

pub(crate) const DOCS_KEY: &str = "docs_dir";

/// The Markdown folder and whether it is inside a cloud-synced folder (settings warns then).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DocsDir {
    pub path: String,
    pub synced: bool,
    /// App-owned files copied into the new folder by the last change (relative paths); empty
    /// otherwise. Notes are never moved.
    pub copied: Vec<String>,
    /// App-owned files the new folder already had, left untouched.
    pub kept: Vec<String>,
}

/// The app-owned folders under the Markdown folder: they follow a folder change (t6-vf-47).
const APP_OWNED: [&str; 1] = ["rulesheet"];

/// What a folder change did with the app-owned files, as paths relative to the new folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Carried {
    pub copied: Vec<String>,
    /// Already in the new folder, so left as they were (never overwritten).
    pub kept: Vec<String>,
}

/// Copies every app-owned file from `from` to `to` that `to` lacks, file by file, so a half-filled
/// or stale folder is completed, never overwritten (t6-vf-47b). Then checks that every rules file
/// with content in `from` exists with content in `to`; a missing or empty one is an error, since
/// that mode would silently lose its rules.
pub(crate) fn copy_app_owned(
    from: &std::path::Path,
    to: &std::path::Path,
) -> anyhow::Result<Carried> {
    fn walk(
        src: &std::path::Path,
        dst: &std::path::Path,
        root: &std::path::Path,
        out: &mut Carried,
    ) -> anyhow::Result<()> {
        // List the source before creating anything in the destination.
        let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(src)?.collect::<Result<_, _>>()?;
        std::fs::create_dir_all(dst)?;
        for e in entries {
            let (s, d) = (e.path(), dst.join(e.file_name()));
            if e.file_type()?.is_dir() {
                walk(&s, &d, root, out)?;
                continue;
            }
            let rel = d
                .strip_prefix(root)
                .unwrap_or(&d)
                .to_string_lossy()
                .replace('\\', "/");
            // create_new: never overwrite, even a file that appears meanwhile (VC L-h).
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&d)
            {
                Ok(mut f) => {
                    let copied =
                        std::fs::File::open(&s).and_then(|mut src| std::io::copy(&mut src, &mut f));
                    if let Err(err) = copied {
                        drop(f);
                        // A half-written copy would later be "kept" as if it were whole (VC R3-L1).
                        let _ = std::fs::remove_file(&d);
                        anyhow::bail!("copying {rel} into the new folder: {err}");
                    }
                    out.copied.push(rel);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => out.kept.push(rel),
                Err(e) => anyhow::bail!("copying {rel} into the new folder: {e}"),
            }
        }
        Ok(())
    }
    let mut out = Carried::default();
    if from == to {
        return Ok(out);
    }
    refuse_inside_app_owned(from, to)?;
    // Check before copying anything (t6-vf-59): a rules file the new folder already has but empty
    // (or not a file) would hide that mode's rules, so nothing is copied at all.
    let rules_ok =
        |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0);
    if let Ok(rd) = std::fs::read_dir(from.join("rulesheet")) {
        for e in rd.flatten() {
            let there = to.join("rulesheet").join(e.file_name());
            if rules_ok(&e.path()) && there.exists() && !rules_ok(&there) {
                anyhow::bail!(
                    "the new folder's {} is empty or not a file, so that mode would lose its rules; fix or remove it and try again",
                    there.display()
                );
            }
        }
    }
    for dir in APP_OWNED {
        let src = from.join(dir);
        if src.is_dir() {
            walk(&src, &to.join(dir), to, &mut out)?;
        }
    }
    // Every mode's rules must arrive with content.
    let rules = from.join("rulesheet");
    if let Ok(rd) = std::fs::read_dir(&rules) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "md") || !p.is_file() {
                continue;
            }
            let has = |q: &std::path::Path| {
                std::fs::metadata(q).is_ok_and(|m| m.is_file() && m.len() > 0)
            };
            let there = to.join("rulesheet").join(e.file_name());
            if has(&p) && !has(&there) {
                anyhow::bail!(
                    "the new folder's {} is missing or empty, so that mode would lose its rules; \
                     fix or remove it and try again",
                    there.display()
                );
            }
        }
    }
    out.copied.sort();
    out.kept.sort();
    Ok(out)
}

/// Refuses a new folder inside one of the old folder's app-owned folders: copying `rulesheet\`
/// into `rulesheet\x\rulesheet\` would recurse forever (VC R2-M2).
pub(crate) fn refuse_inside_app_owned(
    from: &std::path::Path,
    to: &std::path::Path,
) -> anyhow::Result<()> {
    let norm = |p: &std::path::Path| {
        std::path::absolute(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
            .replace('/', "\\")
    };
    let to_n = norm(to);
    for dir in APP_OWNED {
        let owned = norm(&from.join(dir));
        if to_n == owned || to_n.starts_with(&format!("{owned}\\")) {
            anyhow::bail!(
                "choose a folder outside {}: it holds Tellwright's own files",
                from.join(dir).display()
            );
        }
    }
    Ok(())
}

pub(crate) fn docs_dir_of(db: &Db) -> DocsDir {
    let path = db.docs();
    DocsDir {
        synced: crate::store::is_synced(&path),
        path: path.to_string_lossy().into_owned(),
        copied: Vec::new(),
        kept: Vec::new(),
    }
}

/// Moves new notes to `path` (an absolute folder, created if missing). Files already written stay
/// where they are.
pub(crate) fn set_docs_dir(db: &Db, path: &str) -> anyhow::Result<DocsDir> {
    let dir = std::path::Path::new(path.trim());
    anyhow::ensure!(dir.is_absolute(), "choose a full folder path, not {path:?}");
    refuse_inside_app_owned(&db.docs(), dir)?;
    std::fs::create_dir_all(dir)?;
    // A failed or incomplete copy leaves the folder unchanged (the next try completes it).
    let carried = copy_app_owned(&db.docs(), dir)?;
    db.set_setting(DOCS_KEY, &dir.to_string_lossy())?;
    db.set_docs(dir);
    Ok(DocsDir {
        copied: carried.copied,
        kept: carried.kept,
        ..docs_dir_of(db)
    })
}

#[tauri::command]
#[specta::specta]
pub fn docs_dir_get(state: State<'_, StoreState>) -> Result<DocsDir, String> {
    Ok(docs_dir_of(db(&state)?))
}

#[tauri::command]
#[specta::specta]
pub async fn docs_dir_set(state: State<'_, StoreState>, path: String) -> Result<DocsDir, String> {
    let db = db(&state)?.clone();
    blocking(move || {
        let done = set_docs_dir(&db, &path).map_err(err)?;
        // The new notes folder, for the uninstaller's page (nsis/hooks.nsh).
        let data = crate::store::user_data_dir();
        crate::store::record_notes_folder(&data, &db.docs());
        Ok(done)
    })
    .await
}

/// Opens the Markdown folder in File Explorer.
#[tauri::command]
#[specta::specta]
pub async fn docs_dir_open(
    app: tauri::AppHandle,
    state: State<'_, StoreState>,
) -> Result<(), String> {
    let db = db(&state)?.clone();
    blocking(move || {
        use tauri_plugin_opener::OpenerExt;
        let dir = db.docs();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        app.opener()
            .open_path(dir.to_string_lossy(), None::<&str>)
            .map_err(|e| e.to_string())
    })
    .await
}

/// Learning switches (t10 W5, W6): from typed edits of the draft (on unless turned off), and from
/// fixes after pasting (opt-in, asked once: `None` until the user answers; decision 56 addendum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WordsLearning {
    pub from_drafts: bool,
    pub after_paste: Option<bool>,
}

const LEARN_DRAFTS_KEY: &str = "words.learn_from_drafts";
const LEARN_AFTER_PASTE_KEY: &str = "words.learn_after_paste";

pub(crate) fn words_learning_of(db: &Db) -> anyhow::Result<WordsLearning> {
    learning_from(|key| db.setting(key))
}

/// The switches from their stored values, as `get` reads them.
fn learning_from(
    get: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<WordsLearning> {
    Ok(WordsLearning {
        from_drafts: get(LEARN_DRAFTS_KEY)?.as_deref() != Some("off"),
        after_paste: get(LEARN_AFTER_PASTE_KEY)?.map(|v| v == "on"),
    })
}

/// d197 (VB): `words_learning_of` on the store's read connection, for Settings' read. A change to
/// the switches reads them back on the writer (`set_words_learning_of`).
pub(crate) fn words_learning_on_reader(db: &Db) -> anyhow::Result<WordsLearning> {
    learning_from(|key| db.read_setting(key))
}

/// d197: the database, for a words command's work off the main thread.
fn store(app: &tauri::AppHandle) -> anyhow::Result<Db> {
    use tauri::Manager;
    let db = app.state::<StoreState>().0.get().cloned();
    db.ok_or_else(|| anyhow::anyhow!("the database is not open"))
}

/// Sets both switches. `after_paste: None` leaves the after-paste answer as it is (once asked, it
/// stays a plain on/off switch).
pub(crate) fn set_words_learning_of(
    db: &Db,
    from_drafts: bool,
    after_paste: Option<bool>,
) -> anyhow::Result<WordsLearning> {
    let on_off = |on: bool| if on { "on" } else { "off" };
    db.set_setting(LEARN_DRAFTS_KEY, on_off(from_drafts))?;
    if !from_drafts {
        // Words waiting for a busy database from before are dropped (vc-t17-learn-L1).
        crate::dictation::learn_queue::note_learning_off();
    }
    if let Some(on) = after_paste {
        db.set_setting(LEARN_AFTER_PASTE_KEY, on_off(on))?;
    }
    words_learning_of(db)
}

/// The learning switches for Settings and the one-time after-paste question.
#[tauri::command]
#[specta::specta]
pub async fn words_learning_get(app: tauri::AppHandle) -> Result<WordsLearning, String> {
    offmain::blocking(&app, |app| words_learning_on_reader(&store(&app)?)).await
}

/// Sets the learning switches (the one-time question's Yes or Not now sets `after_paste`).
#[tauri::command]
#[specta::specta]
pub async fn words_learning_set(
    app: tauri::AppHandle,
    from_drafts: bool,
    after_paste: Option<bool>,
) -> Result<WordsLearning, String> {
    offmain::saving(&app, lost("words_learning_set"), move |app| {
        set_words_learning_of(&store(&app)?, from_drafts, after_paste)
    })
    .await
}

/// The user's own switch for decision 67's capture, as the chief of staff ruled it (VB LM-M1/M2):
/// "Keep my last dictations for 7 days to help fix mistakes". Off unless the user turned it on in
/// Settings; nothing else sets it (debug_mode and Ctrl+Shift+D never do).
pub(crate) const KEEP_DICTATIONS_KEY: &str = "dictation.keep_7_days";
/// The app event the indicator follows: the switch's new value.
pub const KEEP_DICTATIONS_EVENT: &str = "keep-dictations";

pub(crate) fn keep_dictations_of(db: &Db) -> anyhow::Result<bool> {
    Ok(crate::dictation::live_miss::capturing(
        db.setting(KEEP_DICTATIONS_KEY)?.as_deref(),
    ))
}

/// Sets the switch. Off deletes every capture in `captures` at once: no dictation stays on disk
/// once the user stops keeping them. Returns the switch and how many captures went.
pub(crate) fn set_keep_dictations_of(
    db: &Db,
    on: bool,
    captures: &std::path::Path,
) -> anyhow::Result<(bool, usize)> {
    db.set_setting(KEEP_DICTATIONS_KEY, if on { "on" } else { "off" })?;
    let gone = if on {
        0
    } else {
        crate::dictation::live_miss::clear(captures)
    };
    Ok((keep_dictations_of(db)?, gone))
}

/// Whether the last dictations are kept (Settings' switch, and the indicator while it's on).
#[tauri::command]
#[specta::specta]
pub fn keep_dictations_get(state: State<'_, StoreState>) -> Result<bool, String> {
    keep_dictations_of(db(&state)?).map_err(err)
}

/// The user's click on the switch. Off deletes every kept dictation at once.
#[tauri::command]
#[specta::specta]
pub fn keep_dictations_set(
    app: tauri::AppHandle,
    state: State<'_, StoreState>,
    on: bool,
) -> Result<bool, String> {
    apply_keep_dictations(&app, db(&state)?, on).map_err(err)
}

/// KD-L1: the tray's "Keeping dictations for 7 days · Turn off". Only ever off.
pub(crate) fn keep_dictations_turn_off(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(db) = app.state::<StoreState>().0.get().cloned() else {
        return log::warn!("dictation: kept dictations not turned off: no store yet");
    };
    match keep_dictations_turn_off_of(&db, &crate::dictation::live_miss::folder()) {
        Ok(gone) => tell_keep_dictations(app, false, gone),
        Err(e) => log::warn!("dictation: kept dictations not turned off: {e:#}"),
    }
}

/// The tray line's click on the store: the switch off, and every kept dictation deleted. Returns
/// how many went.
pub(crate) fn keep_dictations_turn_off_of(
    db: &Db,
    captures: &std::path::Path,
) -> anyhow::Result<usize> {
    Ok(set_keep_dictations_of(db, false, captures)?.1)
}

/// Sets the switch from the user's click in Settings, deleting every capture when off.
fn apply_keep_dictations(app: &tauri::AppHandle, db: &Db, on: bool) -> anyhow::Result<bool> {
    let (on, gone) = set_keep_dictations_of(db, on, &crate::dictation::live_miss::folder())?;
    tell_keep_dictations(app, on, gone);
    Ok(on)
}

/// Tells the footer, Settings and the tray the switch's new value (counts only in the log).
fn tell_keep_dictations(app: &tauri::AppHandle, on: bool, gone: usize) {
    if gone > 0 {
        log::info!("dictation: {gone} kept dictation(s) deleted");
    }
    use tauri::Emitter;
    let _ = app.emit(KEEP_DICTATIONS_EVENT, on);
    crate::tray::refresh_tray_icon(app);
}

/// A word as the Words screen shows it, after a change.
fn word_row_of(db: &Db, id: i64) -> anyhow::Result<WordRow> {
    db.word(id)?
        .ok_or_else(|| anyhow::anyhow!("that word is no longer in your list"))
}

/// The user's word list (t10 W1): every word, removed ones too, by spelling, with its heard forms.
#[tauri::command]
#[specta::specta]
pub async fn words_list(app: tauri::AppHandle) -> Result<Vec<WordRow>, String> {
    offmain::blocking(&app, |app| store(&app)?.words_read()).await
}

/// Adds a typed word, active at once. A removed word with that spelling comes back.
#[tauri::command]
#[specta::specta]
pub async fn words_add(
    app: tauri::AppHandle,
    text: String,
    heard: Vec<String>,
) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_add"), move |app| {
        let db = store(&app)?;
        let id = db.word_add(&text, &heard, chrono::Utc::now())?;
        word_row_of(&db, id)
    })
    .await
}

/// Changes a word's spelling, its heard forms (the whole list) and its pin. `read` is the heard
/// list the page last read (the row's `heard`): only forms in it can be taken out, so one learned
/// since the page loaded stays (vc-hunt-M18). `null` takes out every form not in `heard`.
#[tauri::command]
#[specta::specta]
pub async fn words_update(
    app: tauri::AppHandle,
    id: i64,
    text: String,
    heard: Vec<String>,
    pinned: bool,
    read: Option<Vec<String>>,
) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_update"), move |app| {
        let db = store(&app)?;
        let now = chrono::Utc::now();
        db.word_edit(id, &text, &heard, read.as_deref(), pinned, now)?;
        word_row_of(&db, id)
    })
    .await
}

/// Keep (active), back to suggested, or Undo (removed: never learned again on its own).
#[tauri::command]
#[specta::specta]
pub async fn words_set_state(
    app: tauri::AppHandle,
    id: i64,
    to: WordState,
) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_set_state"), move |app| {
        let db = store(&app)?;
        db.word_set_state(id, to, chrono::Utc::now())?;
        word_row_of(&db, id)
    })
    .await
}

/// Keep, on a "Learned" notice: that heard form starts replacing, and its word is active.
#[tauri::command]
#[specta::specta]
pub async fn words_keep(app: tauri::AppHandle, id: i64, heard: String) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_keep"), move |app| {
        let db = store(&app)?;
        db.word_keep(id, &heard, chrono::Utc::now())?;
        word_row_of(&db, id)
    })
    .await
}

/// Keep all, on the Words screen: the word is active and every pending heard form of it is live,
/// in one go. A removed word is refused.
#[tauri::command]
#[specta::specta]
pub async fn words_keep_all(app: tauri::AppHandle, id: i64) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_keep_all"), move |app| {
        let db = store(&app)?;
        db.word_keep_all(id, chrono::Utc::now())?;
        word_row_of(&db, id)
    })
    .await
}

/// Drops one pending heard form (the "×" on a pending chip): the word and its live forms stay.
/// A live form is refused.
#[tauri::command]
#[specta::specta]
pub async fn words_drop_pending(
    app: tauri::AppHandle,
    id: i64,
    heard: String,
) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_drop_pending"), move |app| {
        let db = store(&app)?;
        db.word_drop_pending(id, &heard)?;
        word_row_of(&db, id)
    })
    .await
}

/// Undo, on a "Learned" notice: only that heard form goes; a word that was only suggested is
/// removed (never learned again on its own).
#[tauri::command]
#[specta::specta]
pub async fn words_undo(app: tauri::AppHandle, id: i64, heard: String) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_undo"), move |app| {
        let db = store(&app)?;
        db.word_undo(id, &heard)?;
        word_row_of(&db, id)
    })
    .await
}

/// Turns a switched-off heard form back on (decision 168: a correction learned before the rule,
/// from one real word to another): it replaces again and the word is active. A removed word, or a
/// form that isn't switched off, is refused.
#[tauri::command]
#[specta::specta]
pub async fn words_switch_on(
    app: tauri::AppHandle,
    id: i64,
    heard: String,
) -> Result<WordRow, String> {
    offmain::saving(&app, lost("words_switch_on"), move |app| {
        let db = store(&app)?;
        db.word_switch_on(id, &heard, chrono::Utc::now())?;
        word_row_of(&db, id)
    })
    .await
}

/// Deletes a word and its heard forms for good.
#[tauri::command]
#[specta::specta]
pub async fn words_delete(app: tauri::AppHandle, id: i64) -> Result<(), String> {
    offmain::saving(&app, lost("words_delete"), move |app| {
        store(&app)?.word_delete(id)
    })
    .await
}

/// What's left of the old dictation history, in both places (d173, d191).
#[tauri::command]
#[specta::specta]
pub async fn old_history_get(app: tauri::AppHandle) -> Result<OldHistoryPlaces, String> {
    let dir = crate::portable::app_data_dir(&app).map_err(|e| e.to_string())?;
    let earlier = crate::legacy_data::earlier_dir();
    blocking(move || Ok(crate::legacy_data::survey_places(&dir, earlier.as_deref()))).await
}

/// Settings' Delete, after its confirm (d173): deletes the old dictation history for good.
#[tauri::command]
#[specta::specta]
pub async fn old_history_delete(app: tauri::AppHandle) -> Result<OldHistoryPlacesDeleted, String> {
    let dir = crate::portable::app_data_dir(&app).map_err(|e| e.to_string())?;
    let earlier = crate::legacy_data::earlier_dir();
    blocking(move || delete_old_dictations(&dir, earlier.as_deref())).await
}

/// The old-dictation delete in `dir` and in the earlier builds' folder. The user is deleting, so
/// the copy of whisper.db made before an update goes first (d279); if it can't, nothing is deleted.
fn delete_old_dictations(
    dir: &std::path::Path,
    earlier: Option<&std::path::Path>,
) -> Result<OldHistoryPlacesDeleted, String> {
    crate::store::migrations::drop_backup(&dir.join("whisper.db")).map_err(|e| e.to_string())?;
    Ok(crate::legacy_data::delete_places(dir, earlier))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::tests::temp_db;

    /// d279: deleting the old dictations takes the copy made before an update with it; one that
    /// can't be removed stops the delete.
    #[test]
    fn deleting_old_dictations_removes_the_database_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let history = tmp.path().join("history.db");
        std::fs::write(&history, "old dictations").unwrap();
        let copy = crate::store::migrations::backup_of(&tmp.path().join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        delete_old_dictations(tmp.path(), None).unwrap();
        assert!(!copy.exists(), "the copy went");
        assert!(!history.exists(), "and the old history");

        // A directory where the copy would be cannot be removed as a file.
        std::fs::write(&history, "old dictations").unwrap();
        std::fs::create_dir_all(copy.join("x")).unwrap();
        let err = delete_old_dictations(tmp.path(), None).unwrap_err();
        assert!(err.contains("nothing was deleted"), "{err}");
        assert!(history.exists(), "nothing was deleted");
    }

    /// t10 W5: learning from drafts is on until turned off; the after-paste answer is unasked
    /// (`None`) until set, and a later `None` leaves it.
    #[test]
    fn learning_switches_roundtrip() {
        let (db, _tmp) = temp_db();
        let start = WordsLearning {
            from_drafts: true,
            after_paste: None,
        };
        assert_eq!(words_learning_of(&db).unwrap(), start);
        let set = set_words_learning_of(&db, false, Some(true)).unwrap();
        assert_eq!(
            set,
            WordsLearning {
                from_drafts: false,
                after_paste: Some(true),
            }
        );
        assert_eq!(
            set_words_learning_of(&db, true, None).unwrap(),
            WordsLearning {
                from_drafts: true,
                after_paste: Some(true),
            }
        );
        assert_eq!(
            set_words_learning_of(&db, true, Some(false))
                .unwrap()
                .after_paste,
            Some(false)
        );
    }

    /// The Words screen's add and update hand back the row as stored (t10 W1).
    #[test]
    fn word_commands_return_the_stored_row() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Tauri", &["Torai".to_string()], chrono::Utc::now())
            .unwrap();
        let row = word_row_of(&db, id).unwrap();
        assert_eq!(
            (row.text.as_str(), row.heard.clone(), row.state),
            ("Tauri", vec!["Torai".to_string()], WordState::Active)
        );
        db.word_delete(id).unwrap();
        assert!(word_row_of(&db, id).is_err());
    }

    #[test]
    fn idle_choice_roundtrip() {
        let (db, _tmp) = temp_db();
        let wm = WorkMode::new(std::sync::Arc::new(crate::clock::SystemClock), |_| {});
        assert_eq!(idle_choice(&db).unwrap(), "30");
        set_idle_choice(&db, &wm, "never").unwrap();
        assert_eq!(idle_choice(&db).unwrap(), "never");
        assert_eq!(wm.idle(), None);
        set_idle_choice(&db, &wm, "15").unwrap();
        assert_eq!(wm.idle(), Some(chrono::Duration::minutes(15)));
        assert!(set_idle_choice(&db, &wm, "5").is_err());
        assert_eq!(
            idle_choice(&db).unwrap(),
            "15",
            "a refused choice changes nothing"
        );
    }

    fn two_folders() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(a.join("rulesheet")).unwrap();
        std::fs::create_dir_all(b.join("rulesheet")).unwrap();
        (tmp, a, b)
    }

    /// A half-filled new folder is completed file by file; what it has is kept.
    #[test]
    fn half_filled_folder_is_completed() {
        let (_tmp, a, b) = two_folders();
        std::fs::write(a.join("rulesheet").join("email.md"), "short").unwrap();
        std::fs::write(a.join("rulesheet").join("notes.md"), "bullets").unwrap();
        std::fs::write(b.join("rulesheet").join("email.md"), "mine").unwrap();
        let got = copy_app_owned(&a, &b).unwrap();
        assert_eq!(got.copied, ["rulesheet/notes.md"]);
        assert_eq!(got.kept, ["rulesheet/email.md"]);
        assert_eq!(
            std::fs::read_to_string(b.join("rulesheet").join("notes.md")).unwrap(),
            "bullets"
        );
    }

    /// A stale empty rules file in the new folder would hide the mode's rules: refused.
    #[test]
    fn stale_empty_rules_are_refused() {
        let (_tmp, a, b) = two_folders();
        std::fs::write(a.join("rulesheet").join("email.md"), "short").unwrap();
        std::fs::write(b.join("rulesheet").join("email.md"), "").unwrap();
        std::fs::write(a.join("rulesheet").join("notes.md"), "bullets").unwrap();
        let err = copy_app_owned(&a, &b).unwrap_err().to_string();
        assert!(err.contains("empty"), "{err}");
        assert!(
            !b.join("rulesheet").join("notes.md").exists(),
            "checked before copying: nothing was copied"
        );
    }

    /// A copy that fails part-way is an error, and the folder setting doesn't change.
    #[test]
    fn copy_failing_midway_keeps_the_old_folder() {
        let (db, tmp) = temp_db();
        db.set_rulesheet("email", "short").unwrap();
        db.set_rulesheet("notes", "bullets").unwrap();
        let new = tmp.path().join("new");
        // A folder where a rules file must go makes that copy fail.
        std::fs::create_dir_all(new.join("rulesheet").join("notes.md")).unwrap();
        let old = db.docs();
        assert!(set_docs_dir(&db, &new.to_string_lossy()).is_err());
        assert_eq!(db.docs(), old, "still the old folder");
        assert_eq!(db.setting(DOCS_KEY).unwrap(), None);
        assert_eq!(db.rulesheet("notes").unwrap(), "bullets");
    }

    /// An existing rulesheet file in the new place is never overwritten.
    /// VC R2-M2: a new folder inside the old rulesheet folder is refused before anything is
    /// created (it would copy into itself forever).
    #[test]
    fn folder_inside_rulesheet_is_refused() {
        let (db, _tmp) = temp_db();
        db.set_rulesheet("email", "short").unwrap();
        let inside = db.docs().join("rulesheet").join("x");
        let err = set_docs_dir(&db, &inside.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("outside"), "{err}");
        assert!(!inside.exists(), "nothing created inside the rules folder");
        let same = db.docs().join("RuleSheet");
        assert!(
            set_docs_dir(&db, &same.to_string_lossy()).is_err(),
            "any case"
        );
    }

    #[test]
    fn copy_app_owned_never_overwrites() {
        let (_tmp, a, b) = two_folders();
        std::fs::write(a.join("rulesheet").join("email.md"), "old").unwrap();
        std::fs::write(b.join("rulesheet").join("email.md"), "mine").unwrap();
        let got = copy_app_owned(&a, &b).unwrap();
        assert!(got.copied.is_empty());
        assert_eq!(got.kept, ["rulesheet/email.md"]);
        assert_eq!(
            std::fs::read_to_string(b.join("rulesheet").join("email.md")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn a_model_whose_work_runs_elsewhere_is_not_reported_missing() {
        use crate::ai_config::AiFeature as F;
        use whisper_ai::llm::Role;
        let needed = |on, away: &[F]| roles_needed(on, |f| !away.contains(&f));
        let text = [F::Writing, F::Rulesheet, F::MeetingSummary];
        assert_eq!(needed(Role::Meeting, &[]), (true, true));
        assert_eq!(needed(Role::Meeting, &[F::Writing]), (false, true));
        let two = [F::Writing, F::MeetingSummary];
        assert_eq!(needed(Role::Meeting, &two), (false, true), "the rulesheet");
        assert_eq!(
            needed(Role::Dictation, &two),
            (true, false),
            "the rulesheet"
        );
        assert_eq!(needed(Role::Meeting, &text), (false, false));

        let roles = whisper_ai::llm::Roles::load().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let shown = |needed| {
            let mut info = models_info_of(&ModelsStatus::default(), &[], 0, None, (false, false));
            (info.dictation_model, info.meeting_model) =
                crate::meeting::models::text_models_info(Some(&roles), empty.path(), |_| {
                    crate::ipc::meeting::TextModelState::Unloaded
                });
            mark_not_needed(&mut info, needed);
            let row = |r: Option<crate::ipc::meeting::TextModelInfo>| r.unwrap().present;
            (
                info.writer_present,
                row(info.dictation_model),
                row(info.meeting_model),
            )
        };
        let missing = Some(false);
        assert_eq!(shown((true, true)), (missing, missing, missing));
        assert_eq!(shown((false, true)), (None, None, missing));
        assert_eq!(shown((false, false)), (None, None, None));
    }

    #[test]
    fn models_info_reports_only_what_was_measured() {
        let status = ModelsStatus::default();
        let none = models_info_of(&status, &[], 0, None, (false, false));
        assert!(!none.speech_loaded && !none.writer_loaded);
        assert_eq!(
            (none.ctx_size, none.need_bytes, none.budget_bytes),
            (None, None, None)
        );

        status.set_speech_loaded(true);
        let r = whisper_ai::llm::Recorded {
            model: "m.gguf".into(),
            draft: None,
            swa_full: false,
            prefix_reuse: false,
            ctx_size: 8192,
            need_bytes: 9_000_000_000,
            kv_type: "q8_0".into(),
            n_gpu_layers: 99,
            flash_attn: true,
            fit: false,
            parallel: 1,
            spec_type: None,
            spec_draft_n_max: None,
            spec_ngram_size_n: None,
            spec_ngram_size_m: None,
            light_temperature: None,
            styled_temperature: None,
        };
        let info = models_info_of(&status, &[], 14_653 << 20, Some(&r), (true, false));
        assert!(info.speech_present && info.writer_present == Some(false));
        assert_eq!(
            info.models_dir,
            whisper_ai::models::models_dir().to_string_lossy()
        );
        assert!(info.speech_loaded);
        assert_eq!(info.ctx_size, Some(8192));
        assert_eq!(info.need_bytes, Some(9_000_000_000));
        assert_eq!(info.budget_bytes, Some(14_653 << 20));
    }

    // vc-hunt-L5: the text model servers running are the writer. The page shows it loaded, and
    // its memory counts in the bar.
    #[test]
    fn vc_hunt_l5_the_running_text_servers_count_as_the_writer() {
        let status = ModelsStatus::default();
        let none = models_info_of(&status, &[], 0, None, (false, false));
        let ours = none.used_bytes.expect("our own working set");
        // Control: no text server, no writer.
        assert!(!none.writer_loaded, "control: no text server, no writer");
        // Our own process stands in for a server: its working set counts a second time.
        let one = models_info_of(&status, &[std::process::id()], 0, None, (false, false));
        assert!(one.writer_loaded, "a running text server is the writer");
        assert!(
            one.used_bytes.is_some_and(|b| b >= ours + ours / 2),
            "the server's memory counts: {:?} against our own {ours}",
            one.used_bytes
        );
    }

    // vc-llm-budget-L1: the bar's budget is what the text model servers running need, as the
    // models say when the page asks; none running, no budget (no bar with work mode off).
    #[test]
    fn vc_llm_budget_l1_the_budget_is_what_the_running_servers_need() {
        let status = ModelsStatus::default();
        // Control: nothing running, no budget.
        let none = models_info_of(&status, &[], 0, None, (false, false));
        assert_eq!(none.budget_bytes, None, "control: no server, no budget");
        let both = models_info_of(&status, &[], 12_000_000_000, None, (false, false));
        assert_eq!(
            both.budget_bytes,
            Some(12_000_000_000),
            "the running servers' needs are the budget"
        );
    }

    /// A launch setting for `model` and `draft` (manifest names, as recorded.toml has them).
    fn recorded(model: &str, draft: Option<&str>) -> whisper_ai::llm::Recorded {
        whisper_ai::llm::Recorded {
            model: model.into(),
            draft: draft.map(Into::into),
            swa_full: false,
            prefix_reuse: false,
            ctx_size: 8192,
            need_bytes: 1,
            kv_type: "q8_0".into(),
            n_gpu_layers: 99,
            flash_attn: true,
            fit: false,
            parallel: 1,
            spec_type: None,
            spec_draft_n_max: None,
            spec_ngram_size_n: None,
            spec_ngram_size_m: None,
            light_temperature: None,
            styled_temperature: None,
        }
    }

    /// Every file live speech loads, built from the engine's own constants (`speech::stream`'s
    /// `Engine::load`): Nemotron's files in `NEMOTRON_DIR`, and Silero in the models folder.
    fn speech_files(models: &std::path::Path) -> Vec<std::path::PathBuf> {
        use whisper_ai::speech::{NEMOTRON_DIR, NEMOTRON_FILES, SILERO};
        let mut files: Vec<_> = NEMOTRON_FILES
            .iter()
            .map(|f| models.join(NEMOTRON_DIR).join(f))
            .collect();
        files.push(models.join(SILERO));
        files
    }

    /// The text model files llama-server loads for `r` in `models`: the model and its draft.
    fn text_files(
        r: &whisper_ai::llm::Recorded,
        models: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        let files = whisper_ai::llm::ModelFiles::recorded(r, models).unwrap();
        std::iter::once(files.model).chain(files.draft).collect()
    }

    /// Every file the writer needs in `models`: its text model files and llama-server itself, at
    /// the path `Server::start_files` runs it (`LLAMA_DIR`, `LLAMA_SERVER`; vc-hunt-L11).
    fn writer_files(
        r: &whisper_ai::llm::Recorded,
        models: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        use whisper_ai::llm::{LLAMA_DIR, LLAMA_SERVER};
        let mut files = text_files(r, models);
        files.push(models.join(LLAMA_DIR).join(LLAMA_SERVER));
        files
    }

    fn put(files: &[std::path::PathBuf]) {
        for f in files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"x").unwrap();
        }
    }

    /// d155: the speech model is found at the exact paths the engine loads.
    #[test]
    fn speech_is_found_at_the_engine_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(!models_present(tmp.path(), None).0, "an empty folder");
        put(&speech_files(tmp.path()));
        assert!(models_present(tmp.path(), None).0);
    }

    /// d155: a folder that exists but lacks the model's files is missing, and so is the model
    /// without any one file, with a folder in a file's place, or under another folder name.
    #[test]
    fn speech_without_its_files_is_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(whisper_ai::speech::NEMOTRON_DIR)).unwrap();
        assert!(!models_present(tmp.path(), None).0, "the folder alone");
        for gone in 0..speech_files(tmp.path()).len() {
            let tmp = tempfile::TempDir::new().unwrap();
            let files = speech_files(tmp.path());
            put(&files);
            std::fs::remove_file(&files[gone]).unwrap();
            let shown = files[gone].display();
            assert!(!models_present(tmp.path(), None).0, "without {shown}");
            std::fs::create_dir(&files[gone]).unwrap();
            assert!(!models_present(tmp.path(), None).0, "a folder at {shown}");
        }
        // The old check's layout: the package folder at the top level, every file in it.
        let tmp = tempfile::TempDir::new().unwrap();
        let top = tmp
            .path()
            .join("sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25");
        let mut old: Vec<_> = whisper_ai::speech::NEMOTRON_FILES
            .iter()
            .map(|f| top.join(f))
            .collect();
        old.push(tmp.path().join(whisper_ai::speech::SILERO));
        put(&old);
        assert!(
            !models_present(tmp.path(), None).0,
            "not where the engine loads"
        );
    }

    /// d155: the writer is found at the exact paths llama-server loads (`ModelFiles::recorded`):
    /// the model and, when the setting has one, its draft; and llama-server (vc-hunt-L11).
    #[test]
    fn writer_is_found_at_the_engine_paths() {
        for r in [
            recorded("gemma-4-e4b-q4", Some("gemma-4-e4b-mtp-draft")),
            recorded("gemma-4-e4b-q4", None),
        ] {
            let tmp = tempfile::TempDir::new().unwrap();
            assert!(!models_present(tmp.path(), Some(&r)).1, "an empty folder");
            put(&writer_files(&r, tmp.path()));
            assert!(
                models_present(tmp.path(), Some(&r)).1,
                "draft {:?}",
                r.draft
            );
        }
    }

    /// d155: the writer is missing without any one of its files, with a folder in a file's place,
    /// with files named after the manifest names (VC, models-wire), or with no launch setting.
    #[test]
    fn writer_without_its_files_is_missing() {
        let r = recorded("gemma-4-e4b-q4", Some("gemma-4-e4b-mtp-draft"));
        for gone in 0..writer_files(&r, std::path::Path::new("m")).len() {
            let tmp = tempfile::TempDir::new().unwrap();
            let files = writer_files(&r, tmp.path());
            put(&files);
            std::fs::remove_file(&files[gone]).unwrap();
            let shown = files[gone].display();
            assert!(!models_present(tmp.path(), Some(&r)).1, "without {shown}");
            std::fs::create_dir(&files[gone]).unwrap();
            assert!(
                !models_present(tmp.path(), Some(&r)).1,
                "a folder at {shown}"
            );
        }
        let tmp = tempfile::TempDir::new().unwrap();
        put(&[
            tmp.path().join("gemma-4-e4b-q4"),
            tmp.path().join("gemma-4-e4b-mtp-draft"),
        ]);
        assert!(!models_present(tmp.path(), Some(&r)).1, "manifest names");
        put(&writer_files(&r, tmp.path()));
        assert!(models_present(tmp.path(), Some(&r)).1);
        assert!(!models_present(tmp.path(), None).1, "writer unknown");
    }

    /// vc-hunt-L11: the writer needs llama-server where `Server::start_files` runs it
    /// (`LLAMA_DIR`, `LLAMA_SERVER`). Its model files alone, an empty `LLAMA_DIR` folder or a
    /// folder in the program's place are missing.
    #[test]
    fn writer_without_llama_server_is_missing() {
        use whisper_ai::llm::{LLAMA_DIR, LLAMA_SERVER};
        let r = recorded("gemma-4-e4b-q4", Some("gemma-4-e4b-mtp-draft"));
        let tmp = tempfile::TempDir::new().unwrap();
        put(&text_files(&r, tmp.path()));
        assert!(
            !models_present(tmp.path(), Some(&r)).1,
            "the model files alone"
        );
        let dir = tmp.path().join(LLAMA_DIR);
        std::fs::create_dir(&dir).unwrap();
        assert!(
            !models_present(tmp.path(), Some(&r)).1,
            "an empty {LLAMA_DIR}"
        );
        std::fs::create_dir(dir.join(LLAMA_SERVER)).unwrap();
        assert!(
            !models_present(tmp.path(), Some(&r)).1,
            "a folder at {LLAMA_SERVER}"
        );
        std::fs::remove_dir(dir.join(LLAMA_SERVER)).unwrap();
        put(&[dir.join(LLAMA_SERVER)]);
        assert!(models_present(tmp.path(), Some(&r)).1);
    }

    /// Every file the final pass's Parakeet `model` loads, built from the engine's own constants
    /// (`final_pass::parakeet::Parakeet::load`): `PARAKEET_FILES` in `parakeet_dir(model)`.
    fn final_pass_files(models: &std::path::Path, model: &str) -> Vec<std::path::PathBuf> {
        use whisper_ai::speech::final_pass::{parakeet_dir, PARAKEET_FILES};
        let dir = models.join(parakeet_dir(model));
        PARAKEET_FILES.iter().map(|f| dir.join(f)).collect()
    }

    /// Every file meeting transcription loads, built from the engine's own constants
    /// (`meeting::asr::Transcriber::start`): `PARAKEET_FILES` in `PARAKEET_DIR`, and Silero in the
    /// models folder (the same file live speech loads).
    fn meeting_speech_files(models: &std::path::Path) -> Vec<std::path::PathBuf> {
        use whisper_ai::meeting::asr::{PARAKEET_DIR, PARAKEET_FILES};
        let dir = models.join(PARAKEET_DIR);
        let mut files: Vec<_> = PARAKEET_FILES.iter().map(|f| dir.join(f)).collect();
        files.push(models.join(whisper_ai::speech::SILERO));
        files
    }

    /// d165, d155's standard: with `files_in` the model's files in a models folder, `present` says
    /// missing for an empty folder, for the model's own folder without its files, without any one
    /// file and with a folder in a file's place, and present with every file in place.
    fn check_at_the_engine_paths(
        what: &str,
        files_in: impl Fn(&std::path::Path) -> Vec<std::path::PathBuf>,
        present: impl Fn(&std::path::Path) -> bool,
    ) {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(!present(tmp.path()), "{what}: an empty folder");
        std::fs::create_dir_all(files_in(tmp.path())[0].parent().unwrap()).unwrap();
        assert!(!present(tmp.path()), "{what}: its folder alone");
        put(&files_in(tmp.path()));
        assert!(present(tmp.path()), "{what}: every file in place");
        for gone in 0..files_in(tmp.path()).len() {
            let tmp = tempfile::TempDir::new().unwrap();
            let files = files_in(tmp.path());
            put(&files);
            std::fs::remove_file(&files[gone]).unwrap();
            let shown = files[gone].display();
            assert!(!present(tmp.path()), "{what}: without {shown}");
            std::fs::create_dir(&files[gone]).unwrap();
            assert!(!present(tmp.path()), "{what}: a folder at {shown}");
        }
    }

    /// d165: the final pass's Parakeet is checked at the exact paths `Parakeet::load` opens, for
    /// the model its settings name; the other Parakeet's files don't count for it.
    #[test]
    fn final_pass_is_found_at_the_engine_paths() {
        for model in ["v2", "v3"] {
            check_at_the_engine_paths(
                model,
                |m| final_pass_files(m, model),
                |m| final_pass_present(m, Some(model)) == Some(true),
            );
        }
        let tmp = tempfile::TempDir::new().unwrap();
        put(&final_pass_files(tmp.path(), "v3"));
        assert_eq!(
            final_pass_present(tmp.path(), Some("v2")),
            Some(false),
            "v3 on disk, the pass loads v2"
        );
    }

    /// d165: a final pass its settings turn off loads no model, so none is missing.
    #[test]
    fn an_off_final_pass_needs_no_model() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(final_pass_present(tmp.path(), None), None);
    }

    /// d165: meeting transcription's Parakeet and Silero are checked at the exact paths
    /// `meeting::asr` loads them.
    #[test]
    fn meeting_speech_is_found_at_the_engine_paths() {
        check_at_the_engine_paths("meeting speech", meeting_speech_files, |m| {
            meeting_speech_present(m)
        });
    }

    #[test]
    fn docs_dir_can_be_changed() {
        let (db, tmp) = temp_db();
        let new = tmp.path().join("notes elsewhere");
        let got = set_docs_dir(&db, &new.to_string_lossy()).unwrap();
        assert_eq!(got.path, new.to_string_lossy());
        assert!(new.is_dir());
        assert_eq!(
            db.setting(DOCS_KEY).unwrap().as_deref(),
            Some(&*new.to_string_lossy())
        );
        db.set_rulesheet("email", "x").unwrap();
        assert!(
            new.join("rulesheet").join("email.md").is_file(),
            "new notes go to the new folder"
        );

        // Moving on carries the rulesheets along, leaves the old copy and the notes alone.
        std::fs::write(new.join("a note.md"), "note").unwrap();
        let third = tmp.path().join("third");
        let got = set_docs_dir(&db, &third.to_string_lossy()).unwrap();
        assert_eq!(got.copied, ["rulesheet/email.md"]);
        assert_eq!(
            db.rulesheet("email").unwrap(),
            "x",
            "the rules survived the change"
        );
        assert!(
            new.join("rulesheet").join("email.md").is_file(),
            "old copy kept"
        );
        assert!(!third.join("a note.md").exists(), "notes are not moved");
        assert!(set_docs_dir(&db, "relative\\path").is_err());
    }

    /// The mic test's meter goes to its own window, never to every window (so never the overlay).
    #[test]
    fn mic_meter_goes_only_to_the_calling_window() {
        let t = meter_target("main");
        assert_eq!(t, tauri::EventTarget::webview_window("main"));
        assert_ne!(t, tauri::EventTarget::Any);
        assert_ne!(t, tauri::EventTarget::webview_window("overlay"));
        assert_ne!(
            crate::audio::mic::MIC_METER_EVENT,
            crate::audio::mic::MIC_LEVEL_EVENT
        );
    }

    /// VB LM-M1/M2 as ruled: the switch is off until the user turns it on, and turning it off
    /// deletes every kept dictation at once (and only those).
    #[test]
    fn keeping_dictations_is_off_until_chosen_and_off_deletes_them_all() {
        let (db, tmp) = temp_db();
        assert!(!keep_dictations_of(&db).unwrap(), "off by default");
        let dir = tmp.path().join("debug");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["dictation-1.json", "dictation-2.json"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "not a capture").unwrap();
        assert_eq!(set_keep_dictations_of(&db, true, &dir).unwrap(), (true, 0));
        assert!(dir.join("dictation-1.json").exists(), "on keeps them");
        assert_eq!(
            set_keep_dictations_of(&db, false, &dir).unwrap(),
            (false, 2)
        );
        assert!(!dir.join("dictation-1.json").exists());
        assert!(!dir.join("dictation-2.json").exists());
        assert!(dir.join("notes.txt").exists(), "nothing else is touched");
        assert!(!keep_dictations_of(&db).unwrap());
    }

    /// KD-L1: the tray line's click turns keeping off and deletes the kept dictations.
    #[test]
    fn the_tray_turn_off_sets_it_off_and_deletes_them() {
        let (db, tmp) = temp_db();
        let dir = tmp.path().join("debug");
        std::fs::create_dir_all(&dir).unwrap();
        set_keep_dictations_of(&db, true, &dir).unwrap();
        std::fs::write(dir.join("dictation-1.json"), "{}").unwrap();
        assert_eq!(keep_dictations_turn_off_of(&db, &dir).unwrap(), 1);
        assert!(!keep_dictations_of(&db).unwrap(), "off");
        assert!(!dir.join("dictation-1.json").exists(), "deleted");
    }

    /// d197 (VB's condition 1): the tray's reads (the keybinds and the keep switch, which the
    /// snapshot's tray cache loads through `Db::reading()` in `tray::read_store_lines`) are on the
    /// read connection, so a write holding the store doesn't hold up the tray.
    #[test]
    fn the_trays_reads_do_not_wait_for_a_write_holding_the_store() {
        let (db, _tmp) = temp_db();
        let held = db.conn();
        let reader = db.clone();
        let (sent, got) = std::sync::mpsc::channel();
        // Left running if it waits (the RED state): the test fails on the timeout below.
        std::thread::spawn(move || {
            let reader = reader.reading();
            let binds = keybinds_of(&reader)
                .map(|k| k.len())
                .map_err(|e| e.to_string());
            let keep = keep_dictations_of(&reader).map_err(|e| e.to_string());
            let _ = sent.send((binds, keep));
        });
        let read = got.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        let (binds, keep) = read.expect("the tray's reads waited for the held store");
        assert_eq!(binds, Ok(DEFAULT_KEYBINDS.len()));
        assert_eq!(keep, Ok(false));
    }

    /// d197 (VB's condition 1): the Words screen's reads (`words_list`, `words_learning_get`) are
    /// on the read connection, so a write holding the store doesn't hold them up.
    #[test]
    fn the_words_reads_do_not_wait_for_a_write_holding_the_store() {
        let (db, _tmp) = temp_db();
        db.word_add("Kubernetes", &[], chrono::Utc::now()).unwrap();
        let held = db.conn();
        let reader = db.clone();
        let (sent, got) = std::sync::mpsc::channel();
        // Left running if it waits: the test fails on the timeout below.
        std::thread::spawn(move || {
            let words = reader
                .words_read()
                .map(|w| w.len())
                .map_err(|e| e.to_string());
            let learning = words_learning_on_reader(&reader).map_err(|e| e.to_string());
            let _ = sent.send((words, learning));
        });
        let read = got.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        let (words, learning) = read.expect("the words reads waited for the held store");
        assert_eq!(words, Ok(1));
        assert_eq!(learning, Ok(words_learning_of(&db).unwrap()));
    }

    #[test]
    fn settings_commands_roundtrip() {
        let (db, _tmp) = temp_db();

        // Keybinds: the defaults, then an override read back in the same order.
        let defaults = keybinds_of(&db).unwrap();
        assert_eq!(
            defaults
                .iter()
                .map(|k| (k.action.as_str(), k.binding.as_str()))
                .collect::<Vec<_>>(),
            DEFAULT_KEYBINDS
        );
        let mut binds = defaults.clone();
        binds[0].binding = "ctrl+shift+d".into();
        set_keybinds_of(&db, &binds).unwrap();
        assert_eq!(keybinds_of(&db).unwrap(), binds);

        // The mode table, and a new mode named in it appears in the mode list.
        let rows = vec![ModeRow {
            exe: "slack.exe".into(),
            title_contains: "".into(),
            mode: "work chat".into(),
            priority: 5,
        }];
        set_mode_table_of(&db, &rows).unwrap();
        assert_eq!(db.mode_table().unwrap(), rows);
        assert!(db.list_modes().unwrap().contains(&"work chat".to_string()));

        db.set_rulesheet("email", "- short\n").unwrap();
        assert_eq!(db.rulesheet("email").unwrap(), "- short\n");
    }

    /// Decision 78(e): the meeting key's default is Ctrl+Alt+Shift+M, for an install with no meeting
    /// row; a stored one (chosen, or saved as the old default Ctrl+Alt+M) is kept (decision 55).
    #[test]
    fn the_meeting_default_never_replaces_a_stored_key() {
        let meeting = |db: &Db| {
            keybinds_of(db)
                .unwrap()
                .into_iter()
                .find(|k| k.action == "meeting")
                .unwrap()
                .binding
        };
        let (fresh, _a) = temp_db();
        assert_eq!(meeting(&fresh), "ctrl+alt+shift+m");

        let (saved, _b) = temp_db();
        saved
            .set_keybinds(&[Keybind {
                action: "meeting".into(),
                binding: "ctrl+alt+m".into(),
            }])
            .unwrap();
        assert_eq!(meeting(&saved), "ctrl+alt+m", "the old default, as saved");

        // Saving another key keeps the stored meeting key too.
        set_keybinds_of(
            &saved,
            &[Keybind {
                action: "dictation".into(),
                binding: "alt+w".into(),
            }],
        )
        .unwrap();
        assert_eq!(meeting(&saved), "ctrl+alt+m");
        assert!(crate::input::hotkey::Combo::parse("ctrl+alt+shift+m").is_ok());
    }

    #[test]
    fn bad_keybinds_are_refused() {
        let (db, _tmp) = temp_db();
        let bad = |action: &str, binding: &str| {
            set_keybinds_of(
                &db,
                &[Keybind {
                    action: action.into(),
                    binding: binding.into(),
                }],
            )
        };
        assert!(bad("launch_rockets", "Ctrl+Alt+R").is_err());
        assert!(bad("dictation", "  ").is_err());
        let dup = [
            Keybind {
                action: "dictation".into(),
                binding: "Ctrl+Alt+X".into(),
            },
            Keybind {
                action: "agent".into(),
                binding: "ctrl+alt+x".into(),
            },
        ];
        assert!(
            set_keybinds_of(&db, &dup).is_err(),
            "two actions on one combo"
        );
    }

    #[test]
    fn bad_mode_rows_are_refused() {
        let (db, _tmp) = temp_db();
        let row = |mode: &str| ModeRow {
            exe: "".into(),
            title_contains: "x".into(),
            mode: mode.into(),
            priority: 1,
        };
        assert!(set_mode_table_of(&db, &[row("../evil")]).is_err());
        assert!(set_mode_table_of(&db, &[row("")]).is_err());
        // A refused table leaves the old one in place.
        assert_eq!(db.mode_table().unwrap().len(), 4);
    }
}
