//! Notices: how Whisper reports a failure that happens in the background.
//! [`raise`] is the one way to do it; see "Error notices" in `AGENTS.md` for
//! how to add one.
//!
//! A dictation notice replaces the overlay, so a failure site calls [`raise`]
//! instead of hiding it. If another session owns the overlay by then, call
//! [`raise_without_overlay`].

use crate::ipc::dictation::{overlay_error, OverlayEvent};
use crate::tray;
use crate::tray_i18n::TrayStrings;
use log::warn;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLevel {
    /// Nothing came out, or Whisper can't do its job.
    Error,
    /// The user got a result, but not the one they set up.
    Warning,
    /// Nothing is wrong; the user is told what is being used. Never the tray's headline or its red
    /// state (VB PM-L1).
    Info,
}

/// Each source has one slot in the store. Only dictation notices use the
/// overlay: a file job finishes while the user is doing something else,
/// `Model` is a switch the user made in Settings or the tray, and `Speech` is
/// the speech model work mode starts (its own slot, so a transcription model's
/// notice neither hides it nor clears it, t6-vf-209). `Keybind` is the dictation keybind Windows
/// refused (t6-20): it outlives any one dictation, so it isn't the overlay's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NoticeSource {
    Dictation,
    File,
    Model,
    Speech,
    Keybind,
    /// The voice agent's keybind Windows refused (t6-31): its own slot, so it and dictation's never
    /// replace each other.
    AgentKeybind,
    /// The meeting keybind Windows refused (t7-meeting-keys): its own slot, like the agent's.
    MeetingKeybind,
    /// The flag keybind Windows refused (t7-meeting-keys): its own slot.
    FlagKeybind,
    /// The accuracy model's notice (decision 105): its own slot, so it never replaces another.
    Accuracy,
    /// A live meeting's notice (vc-hunt-H1: its mic was lost): its own slot, cleared when the
    /// meeting starts or stops.
    Meeting,
    /// d197: a write to whisper.db that finally failed (`write_failed`). Its own slot, so it
    /// never replaces a dictation's or a model's notice, and they never replace it.
    Storage,
    /// d200: a portable copy's notice about this PC's Whisper folder (`meeting::host`): its own
    /// slot.
    Portable,
    /// d202: a portable copy's notes folder that can't be written to: its own slot.
    PortableNotes,
    /// vb-hunt-d-M5: the user's clipboard wasn't put back after a paste. Its own slot: the restore
    /// can finish seconds after the dictation, when another dictation owns the overlay.
    Clipboard,
    /// The settings file was repaired at load (d205): its own slot, until the user dismisses it.
    Settings,
    /// The word list's notice (d217): its own slot.
    Words,
    /// Speech came back to this PC: its own slot, so it never replaces a repair's notice.
    SpeechPlace,
}

/// The frontend maps each code to its text in `src/lib/notices.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NoticeCode {
    TranscriptionFailed,
    PasteFailed,
    PasteBlockedElevated,
    NoMicrophone,
    MicrophoneSilent,
    MicPermissionDenied,
    RecordingFailed,
    ModelLoadFailed,
    PostProcessFailed,
    FileTranscriptionFailed,
    FilePostProcessFailed,
    /// The dictation keybind could not be registered (another app holds it); the detail names it.
    KeybindUnavailable,
    /// The agent keybind could not be registered (t6-31: another app holds it); the voice agent
    /// can't be opened by key. The detail names it.
    AgentKeybindUnavailable,
    /// The meeting keybind could not be registered (another app holds it); meeting notes can't be
    /// started or stopped by key (the app and the tray still can). The detail names it.
    MeetingKeybindUnavailable,
    /// The flag keybind could not be registered (another app holds it); a moment can't be flagged
    /// by key (the tray still can). The detail names it.
    FlagKeybindUnavailable,
    /// The microphone picked in Settings wasn't found (unplugged, or a name several devices share);
    /// dictation used the Windows default. The detail names the pick.
    MicrophoneNotFound,
    /// The accuracy model (the final pass's Parakeet) isn't installed or didn't load, so dictation
    /// uses the live words. Shown once per app run; cleared when the model loads.
    AccuracyModelMissing,
    /// d197: a change the user made wasn't saved, because its write to whisper.db finally failed
    /// (`write_failed`). The detail names each change lost, newest first, and why.
    WriteFailed,
    /// d198: a dictation ended, waited 1.5 s, and the user's words and modes still hadn't loaded
    /// from whisper.db (a cold start), so it used the default mode and none of their words.
    WordsNotLoaded,
    /// d200: a portable copy found meetings in this PC's Whisper folder, where earlier portable
    /// runs saved them; some may be an installed Whisper's. Shown once. The detail is the folder,
    /// never a meeting's title.
    PortableHostMeetings,
    /// d202 condition 4: a portable copy's notes folder (`<exe>\Data\docs`) can't be written to,
    /// so meeting notes can't be saved; nothing falls back to this PC's user folder. The detail is
    /// the folder, then why.
    PortableNotesUnwritable,
    /// vb-snapL3-L1: the store worker's loads of the words and modes keep failing (not busy).
    /// Dictation goes on with what it last read, or the defaults before any load. The detail is
    /// the load's error (no dictated word is in it).
    WordsLoadFailing,
    /// vb-hunt-d-M5: the user's clipboard couldn't be put back after a paste, or a paste that
    /// failed (another app kept it open, or Windows refused a part). The detail says why.
    ClipboardNotRestored,
    /// The settings file was damaged and repaired at load, and some settings went back to their
    /// defaults (d205). The detail names them: AppSettings field names, one per line, in field
    /// order; never a value.
    SettingsRepaired,
    /// d217/d225: once, after the update, the corrections Whisper had learned by itself to an
    /// ordinary English spelling were switched off; the Words screen turns each back on. The detail
    /// is how many: a count, never a word.
    LearnedWordsPaused,
    /// Once: speech was saved to run on a server or online, which it can't any more, so it is back
    /// on the built-in models.
    SpeechOnThisPc,
}

impl NoticeCode {
    fn level(self) -> NoticeLevel {
        match self {
            Self::TranscriptionFailed
            | Self::PasteFailed
            | Self::PasteBlockedElevated
            | Self::NoMicrophone
            | Self::MicrophoneSilent
            | Self::MicPermissionDenied
            | Self::RecordingFailed
            | Self::ModelLoadFailed
            | Self::FileTranscriptionFailed
            | Self::KeybindUnavailable
            | Self::AgentKeybindUnavailable
            | Self::MeetingKeybindUnavailable
            | Self::FlagKeybindUnavailable
            | Self::WriteFailed
            | Self::PortableNotesUnwritable
            | Self::ClipboardNotRestored => NoticeLevel::Error,
            Self::PostProcessFailed
            | Self::FilePostProcessFailed
            | Self::MicrophoneNotFound
            | Self::WordsNotLoaded
            | Self::PortableHostMeetings
            | Self::WordsLoadFailing
            | Self::SettingsRepaired
            | Self::SpeechOnThisPc => NoticeLevel::Warning,
            Self::AccuracyModelMissing | Self::LearnedWordsPaused => NoticeLevel::Info,
        }
    }

    /// The same `errors.*Title` string the frontend shows (see `build.rs`).
    // Unused since the tray redesign (English labels, docs/design/tray.md); kept for tray i18n
    // (VB L10).
    #[allow(dead_code)]
    pub fn tray_title(self, strings: &TrayStrings) -> &str {
        match self {
            Self::TranscriptionFailed => &strings.transcription_failed_title,
            Self::PasteFailed => &strings.paste_failed_title,
            Self::PasteBlockedElevated => &strings.paste_blocked_elevated_title,
            Self::NoMicrophone => &strings.no_input_device_title,
            Self::MicrophoneSilent => &strings.microphone_silent_title,
            Self::MicPermissionDenied => &strings.mic_permission_denied_title,
            Self::RecordingFailed => &strings.recording_failed_title,
            Self::ModelLoadFailed => &strings.model_load_failed_title,
            Self::PostProcessFailed => &strings.post_process_failed_title,
            Self::FileTranscriptionFailed => &strings.file_transcription_failed_title,
            Self::FilePostProcessFailed => &strings.file_post_process_failed_title,
            Self::KeybindUnavailable => &strings.keybind_unavailable_title,
            Self::AgentKeybindUnavailable => &strings.agent_keybind_unavailable_title,
            Self::MeetingKeybindUnavailable => &strings.meeting_keybind_unavailable_title,
            Self::FlagKeybindUnavailable => &strings.flag_keybind_unavailable_title,
            Self::MicrophoneNotFound => &strings.microphone_not_found_title,
            Self::AccuracyModelMissing => &strings.accuracy_model_missing_title,
            Self::WriteFailed => &strings.write_failed_title,
            Self::WordsNotLoaded => &strings.words_not_loaded_title,
            Self::PortableHostMeetings => &strings.portable_host_meetings_title,
            Self::PortableNotesUnwritable => &strings.portable_notes_unwritable_title,
            Self::WordsLoadFailing => &strings.words_load_failing_title,
            Self::ClipboardNotRestored => &strings.clipboard_not_restored_title,
            Self::SettingsRepaired => &strings.settings_repaired_title,
            Self::LearnedWordsPaused => &strings.learned_words_paused_title,
            Self::SpeechOnThisPc => &strings.speech_on_this_pc_title,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Notice {
    pub code: NoticeCode,
    pub level: NoticeLevel,
    pub source: NoticeSource,
    /// What only Rust knows, such as a model name or a raw error.
    pub detail: Option<String>,
}

impl Notice {
    pub fn new(code: NoticeCode, source: NoticeSource) -> Self {
        Self {
            code,
            level: code.level(),
            source,
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<Option<String>>) -> Self {
        self.detail = detail.into();
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct NoticesChanged {
    /// Every active notice, newest first.
    pub notices: Vec<Notice>,
    /// `None` when a notice was cleared.
    pub raised: Option<Notice>,
}

/// The active notices, newest first.
#[derive(Default)]
pub struct NoticeStore(Mutex<Vec<Notice>>);

impl NoticeStore {
    fn lock(&self) -> MutexGuard<'_, Vec<Notice>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn insert(active: &mut Vec<Notice>, notice: Notice) {
    remove(active, notice.source, None);
    active.insert(0, notice);
}

/// Removes the source's notice, if it has `code` when one is given. Returns
/// whether one was removed.
fn remove(active: &mut Vec<Notice>, source: NoticeSource, code: Option<NoticeCode>) -> bool {
    let before = active.len();
    active.retain(|notice| notice.source != source || code.is_some_and(|code| notice.code != code));
    active.len() != before
}

/// The notice the tray shows: the newest at the highest level. An `Info` notice is never the headline
/// (the tray stays quiet for it, and it never hides another notice's line).
fn headline(active: &[Notice]) -> Option<&Notice> {
    let mut shown = active.iter().filter(|n| n.level != NoticeLevel::Info);
    shown
        .clone()
        .find(|notice| notice.level == NoticeLevel::Error)
        .or(shown.next())
}

/// Sent under the store's lock, so the last event always matches the store.
fn publish(app: &AppHandle, active: &[Notice], raised: Option<Notice>) {
    let event = NoticesChanged {
        notices: active.to_vec(),
        raised,
    };
    if let Err(e) = event.emit(app) {
        warn!("Failed to emit notices-changed: {e}");
    }
}

/// Replaces the source's previous notice. A dictation notice also replaces the
/// overlay.
pub fn raise(app: &AppHandle, notice: Notice) {
    if notice.source == NoticeSource::Dictation {
        // Through the dictation session and the `overlay` event the overlay listens to
        // (t6-vf-153); it shows the card centred and lets go of Enter.
        let sent = app
            .try_state::<crate::dictation::DictationState>()
            .is_some_and(|d| {
                d.send(crate::dictation::session::Input::Notice(overlay_event(
                    &notice,
                )))
            });
        if !sent {
            warn!(
                "dictation is not running; notice {:?} goes to the tray only",
                notice.code
            );
        }
    }
    raise_without_overlay(app, notice);
}

/// The overlay's error card for a dictation notice: the overlay's own codes where one fits (so it
/// shows its problem-and-fix copy), else the notice's name and detail (generic copy).
pub(crate) fn overlay_event(notice: &Notice) -> OverlayEvent {
    let detail = notice.detail.clone().unwrap_or_default();
    let code = match notice.code {
        NoticeCode::NoMicrophone => Some("mic_missing"),
        // Its own card (d150): a muted headset sends pure zeros too, so not the permission card.
        NoticeCode::MicrophoneSilent => Some("mic_silent"),
        NoticeCode::MicPermissionDenied => Some("mic_permission"),
        NoticeCode::ModelLoadFailed => Some("model_failed"),
        _ => None,
    };
    match code {
        Some(code) => overlay_error(code, &detail),
        None if detail.is_empty() => OverlayEvent::Error {
            message: format!("{:?}", notice.code),
        },
        None => OverlayEvent::Error {
            message: format!("{:?}: {detail}", notice.code),
        },
    }
}

/// vb-snapL3-L1: the notice for the store worker's load that keeps failing, with its `cause`.
/// From dictation, so it replaces a take's cold-start notice (WordsNotLoaded) in the same spell.
pub(crate) fn words_load_failing(cause: String) -> Notice {
    Notice::new(NoticeCode::WordsLoadFailing, NoticeSource::Dictation).with_detail(cause)
}

/// [`raise`] for a failure that isn't the session on the overlay, such as a
/// late paste from an earlier one.
pub fn raise_without_overlay(app: &AppHandle, notice: Notice) {
    {
        let store = app.state::<NoticeStore>();
        let mut active = store.lock();
        insert(&mut active, notice.clone());
        publish(app, &active, Some(notice));
    }
    tray::refresh_tray_icon(app);
}

/// d200: this PC's Whisper folder holds meetings this portable copy doesn't show
/// (`meeting::host`): a warning in its own slot, in the main window's notices and the tray, whose
/// detail is the folder, then (d202) this PC's notes folder when there is one, a path per line,
/// never a meeting's title.
pub(crate) fn portable_host_meetings_notice(
    host: &std::path::Path,
    notes: Option<&std::path::Path>,
) -> Notice {
    let mut detail = host.display().to_string();
    if let Some(notes) = notes {
        detail.push('\n');
        detail.push_str(&notes.display().to_string());
    }
    Notice::new(NoticeCode::PortableHostMeetings, NoticeSource::Portable).with_detail(detail)
}

/// d202 condition 4: the portable notes folder `folder` can't be written to (`why`): an error in
/// its own slot, in the main window's notices and the tray.
pub(crate) fn portable_notes_unwritable_notice(folder: &std::path::Path, why: &str) -> Notice {
    let why = why.replace(['\r', '\n'], " ");
    Notice::new(
        NoticeCode::PortableNotesUnwritable,
        NoticeSource::PortableNotes,
    )
    .with_detail(format!("{}\n{why}", folder.display()))
}

/// d202: opens this PC's old notes folder, the one the portable notice names, in File Explorer.
/// Reads and moves nothing; an error if none was found or it is gone.
#[tauri::command]
#[specta::specta]
pub async fn open_portable_host_notes_dir(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let found = crate::meeting::host::HOST_NOTES.get();
    crate::meeting::host::open_host_notes(found.map(|p| p.as_path()), |dir| {
        app.opener()
            .open_path(dir.to_string_lossy(), None::<&str>)
            .map_err(|e| e.to_string())
    })
}

/// d197: a write to whisper.db that finally failed (every retry spent, or none possible). The
/// user is told what wasn't saved, never a silent drop: an error notice in the main window's
/// notices and the tray, never on the overlay, until the user dismisses it. `lost` names the
/// change in the user's words ("The meeting name wasn't saved"); `cause` is the error, its chain
/// included. Callable from any thread, the main one included, and with whisper.db held: it
/// waits only for the notice store's own lock, and the tray's refresh, which reads whisper.db,
/// runs on its own thread (vb-d197-M1).
pub fn write_failed(app: &AppHandle, lost: impl Into<String>, cause: impl std::fmt::Display) {
    let tray = app.clone();
    raise_write_failed(
        &app.state::<NoticeStore>(),
        lost.into(),
        format!("{cause:#}"),
        |line| log::error!("{line}"),
        |active, notice| publish(app, active, Some(notice)),
        move || tray::refresh_tray_icon(&tray),
    );
}

/// `write_failed`'s work, given the store, where its log line goes, how to publish and how to
/// refresh the tray. The log line holds the cause and a generic label, never `lost`: what wasn't
/// saved can quote the user's words ("the word W"), and no log line quotes a dictated word. The
/// notice names it, for the user.
fn raise_write_failed(
    store: &NoticeStore,
    lost: String,
    cause: String,
    log: impl FnOnce(&str),
    publish: impl FnOnce(&[Notice], Notice),
    refresh_tray: impl FnOnce() + Send + 'static,
) {
    log(&format!(
        "storage: a write failed for good, a notice is up: {cause}"
    ));
    {
        let mut active = store.lock();
        // Under the store's lock, so two failures at once both stay named.
        let shown = active.iter().find(|n| n.source == NoticeSource::Storage);
        let notice = write_failed_notice(shown, &lost, &cause);
        insert(&mut active, notice.clone());
        publish(&active, notice);
    }
    // On its own thread: the tray's refresh reads whisper.db, which the caller may hold or be
    // waiting for (vb-d197-M1).
    if let Err(e) = std::thread::Builder::new()
        .name("notice-tray-refresh".into())
        .spawn(refresh_tray)
    {
        warn!("the tray isn't refreshed for a write that failed: {e}");
    }
}

/// How many lost changes the write-failed notice names (`write_failed_notice`).
const WRITE_FAILED_NAMED: usize = 10;

/// `write_failed`'s notice, given the one its slot shows now, if any: one line per change lost,
/// newest first, so a second failure before the user dismissed the first keeps the first named.
/// The same change failing again is named once.
pub(crate) fn write_failed_notice(shown: Option<&Notice>, lost: &str, cause: &str) -> Notice {
    let line = format!("{lost}: {}", cause.replace(['\r', '\n'], " "));
    let earlier = shown
        .filter(|n| n.source == NoticeSource::Storage && n.code == NoticeCode::WriteFailed)
        .and_then(|n| n.detail.as_deref())
        .unwrap_or_default();
    let mut lines = vec![line.as_str()];
    lines.extend(earlier.lines().filter(|l| *l != line));
    lines.truncate(WRITE_FAILED_NAMED);
    Notice::new(NoticeCode::WriteFailed, NoticeSource::Storage).with_detail(lines.join("\n"))
}

/// d199: a write that failed is done after all (a meeting delete's clean-up the service tick
/// finished: the text is gone), so its line goes from the write-failed notice, and the notice goes
/// once no line is left. Callable from any thread, as `write_failed`.
pub fn write_cleared(app: &AppHandle, lost: &str) {
    let tray = app.clone();
    raise_write_cleared(
        &app.state::<NoticeStore>(),
        lost,
        |active| publish(app, active, None),
        move || tray::refresh_tray_icon(&tray),
    );
}

/// `write_cleared`'s work, given the store, how to publish and how to refresh the tray. Nothing
/// is published when no write-failed notice names `lost`.
fn raise_write_cleared(
    store: &NoticeStore,
    lost: &str,
    publish: impl FnOnce(&[Notice]),
    refresh_tray: impl FnOnce() + Send + 'static,
) {
    {
        let mut active = store.lock();
        let Some(at) = active
            .iter()
            .position(|n| n.source == NoticeSource::Storage && n.code == NoticeCode::WriteFailed)
        else {
            return;
        };
        match write_cleared_notice(&active[at], lost) {
            Some(left) if left.detail == active[at].detail => return,
            // In its place, so the notices keep their order.
            Some(left) => active[at] = left,
            None => {
                active.remove(at);
            }
        }
        publish(&active);
    }
    // On its own thread, as `write_failed`'s (vb-d197-M1).
    if let Err(e) = std::thread::Builder::new()
        .name("notice-tray-refresh".into())
        .spawn(refresh_tray)
    {
        warn!("the tray isn't refreshed for a write done after all: {e}");
    }
}

/// The write-failed notice `shown` without the line naming `lost`: `None` once no line is left.
pub(crate) fn write_cleared_notice(shown: &Notice, lost: &str) -> Option<Notice> {
    let named = format!("{lost}: ");
    let lines: Vec<&str> = shown
        .detail
        .as_deref()
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with(&named))
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(Notice {
        detail: Some(lines.join("\n")),
        ..shown.clone()
    })
}

/// vb-hunt-d-M5: the user's clipboard wasn't put back after a paste; `why` says what happened.
pub(crate) fn clipboard_not_restored_notice(why: &str) -> Notice {
    Notice::new(NoticeCode::ClipboardNotRestored, NoticeSource::Clipboard)
        .with_detail(why.to_string())
}

/// vb-hunt-d-M5: tells the user their clipboard wasn't put back after a paste, never only a log
/// line. Called from the restore's own thread, maybe seconds after the dictation: no overlay.
/// `why` names clipboard formats and Windows errors, never the user's words.
pub fn clipboard_not_restored(app: &AppHandle, why: String) {
    warn!("clipboard: not put back after a paste, a notice is up: {why}");
    raise_without_overlay(app, clipboard_not_restored_notice(&why));
}

/// Clears the source's notice, but only if it has `code` when one is given.
pub fn clear_matching(app: &AppHandle, source: NoticeSource, code: Option<NoticeCode>) {
    let cleared = {
        let store = app.state::<NoticeStore>();
        let mut active = store.lock();
        let cleared = remove(&mut active, source, code);
        if cleared {
            publish(app, &active, None);
        }
        cleared
    };
    if cleared {
        tray::refresh_tray_icon(app);
    }
}

pub fn tray_headline(app: &AppHandle) -> Option<Notice> {
    let store = app.state::<NoticeStore>();
    let active = store.lock();
    headline(&active).cloned()
}

#[tauri::command]
#[specta::specta]
pub fn get_active_notices(store: State<'_, NoticeStore>) -> Vec<Notice> {
    store.lock().clone()
}

/// The user is done with a notice. Matching the code leaves alone a newer
/// notice that replaced it after the user's view was drawn.
#[tauri::command]
#[specta::specta]
pub fn dismiss_notice(app: AppHandle, source: NoticeSource, code: NoticeCode) {
    clear_matching(&app, source, Some(code));
}

/// Hides the overlay notice; it stays active in the tray and footer.
#[tauri::command]
#[specta::specta]
pub fn dismiss_overlay_notice(app: AppHandle) {
    if let Some(d) = app.try_state::<crate::dictation::DictationState>() {
        d.send(crate::dictation::session::Input::DismissNotice);
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    /// t6-vf-153: dictation notices become the overlay's own error card, with its codes.
    #[test]
    fn dictation_notices_map_to_overlay_errors() {
        let n = |code| Notice::new(code, NoticeSource::Dictation).with_detail("x".to_string());
        assert_eq!(
            overlay_event(&n(NoticeCode::NoMicrophone)),
            overlay_error("mic_missing", "x")
        );
        assert_eq!(
            overlay_event(&n(NoticeCode::MicPermissionDenied)),
            overlay_error("mic_permission", "x")
        );
        assert_eq!(
            overlay_event(&n(NoticeCode::ModelLoadFailed)),
            overlay_error("model_failed", "x")
        );
        // d150 fix 2: a silent mic has its own card (a muted headset also sends pure zeros), not
        // "No microphone found" and not the permission card.
        assert_eq!(
            overlay_event(&n(NoticeCode::MicrophoneSilent)),
            OverlayEvent::Error {
                message: "mic_silent: x".into()
            }
        );
        assert!(crate::ipc::dictation::OVERLAY_ERROR_CODES.contains(&"mic_silent"));
        assert_eq!(
            overlay_event(&n(NoticeCode::PasteFailed)),
            OverlayEvent::Error {
                message: "PasteFailed: x".into()
            }
        );
        assert_eq!(
            overlay_event(&Notice::new(
                NoticeCode::TranscriptionFailed,
                NoticeSource::Dictation
            )),
            OverlayEvent::Error {
                message: "TranscriptionFailed".into()
            }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictation(code: NoticeCode) -> Notice {
        Notice::new(code, NoticeSource::Dictation)
    }

    fn file(code: NoticeCode) -> Notice {
        Notice::new(code, NoticeSource::File)
    }

    /// vb-snapL3-L1: the store worker's load that keeps failing has its own notice, not the cold
    /// start's WordsNotLoaded, whose words speak of a dictation that ended and of the defaults
    /// used (false with no dictation, while the load still fails, and after a good load, when the
    /// last snapshot stays). It carries the load's cause and replaces a take's cold notice.
    #[test]
    fn vb_snapl3_l1_a_load_that_keeps_failing_has_its_own_notice() {
        let n = words_load_failing("database disk image is malformed".to_string());
        assert_eq!(n.code, NoticeCode::WordsLoadFailing, "its own code");
        assert_ne!(n.code, NoticeCode::WordsNotLoaded);
        assert_eq!(n.level, NoticeLevel::Warning);
        assert_eq!(n.source, NoticeSource::Dictation);
        assert_eq!(
            n.detail.as_deref(),
            Some("database disk image is malformed"),
            "the cause is told"
        );
        let mut active = Vec::new();
        insert(&mut active, dictation(NoticeCode::WordsNotLoaded));
        insert(&mut active, n.clone());
        assert_eq!(active, vec![n], "it replaces a take's cold notice");
    }

    #[test]
    fn each_source_keeps_only_its_newest_notice_newest_first() {
        let mut active = Vec::new();
        insert(&mut active, dictation(NoticeCode::PasteFailed));
        insert(&mut active, file(NoticeCode::FileTranscriptionFailed));
        insert(&mut active, dictation(NoticeCode::PostProcessFailed));

        assert_eq!(
            active,
            vec![
                dictation(NoticeCode::PostProcessFailed),
                file(NoticeCode::FileTranscriptionFailed),
            ]
        );
    }

    /// VB t6-31-be L2: with both keys refused, dictation's and the agent's notices are both kept
    /// (separate slots), and clearing one leaves the other.
    #[test]
    fn both_keybind_notices_are_kept() {
        let dictation = Notice::new(NoticeCode::KeybindUnavailable, NoticeSource::Keybind)
            .with_detail("ctrl+alt+d is taken".to_string());
        let agent = Notice::new(
            NoticeCode::AgentKeybindUnavailable,
            NoticeSource::AgentKeybind,
        )
        .with_detail("ctrl+alt+a is taken".to_string());
        let mut active = Vec::new();
        insert(&mut active, dictation.clone());
        insert(&mut active, agent.clone());
        assert_eq!(active, vec![agent.clone(), dictation.clone()]);
        assert!(remove(
            &mut active,
            NoticeSource::Keybind,
            Some(NoticeCode::KeybindUnavailable)
        ));
        assert_eq!(active, vec![agent]);
    }

    /// t6-vf-209: the speech model's notice is its own source. A transcription model's notice
    /// (`Model`) doesn't replace it, and clearing the speech notice leaves the `Model` one.
    #[test]
    fn speech_notices_stand_apart_from_model_notices() {
        let speech = Notice::new(NoticeCode::ModelLoadFailed, NoticeSource::Speech);
        let model = Notice::new(NoticeCode::ModelLoadFailed, NoticeSource::Model);
        let mut active = Vec::new();
        insert(&mut active, speech.clone());
        insert(&mut active, model.clone());
        assert_eq!(active, vec![model.clone(), speech.clone()]);
        assert!(remove(
            &mut active,
            NoticeSource::Speech,
            Some(NoticeCode::ModelLoadFailed)
        ));
        assert_eq!(active, vec![model]);
    }

    #[test]
    fn clearing_removes_only_that_source() {
        let mut active = vec![file(NoticeCode::FileTranscriptionFailed)];

        assert!(!remove(&mut active, NoticeSource::Dictation, None));
        assert!(remove(&mut active, NoticeSource::File, None));
        assert!(active.is_empty());
    }

    #[test]
    fn dismissing_spares_a_newer_notice_from_the_same_source() {
        let mut active = vec![dictation(NoticeCode::PasteFailed)];

        let stale = Some(NoticeCode::PostProcessFailed);
        assert!(!remove(&mut active, NoticeSource::Dictation, stale));
        assert_eq!(active, vec![dictation(NoticeCode::PasteFailed)]);

        let shown = Some(NoticeCode::PasteFailed);
        assert!(remove(&mut active, NoticeSource::Dictation, shown));
        assert!(active.is_empty());
    }

    /// Decision 105 and VB PM-L1: the accuracy-model notice is a quiet info notice in its own slot (it never replaces
    /// another notice), and the user's copy says plainly what happens, without the word fallback.
    #[test]
    fn the_accuracy_model_notice_is_quiet_info_in_its_own_slot() {
        let n = Notice::new(NoticeCode::AccuracyModelMissing, NoticeSource::Accuracy);
        assert_eq!(n.level, NoticeLevel::Info, "quiet: not a red tray state");
        let mut active = Vec::new();
        insert(
            &mut active,
            Notice::new(NoticeCode::ModelLoadFailed, NoticeSource::Speech),
        );
        insert(&mut active, n.clone());
        assert_eq!(active.len(), 2, "its own slot");
        assert!(remove(
            &mut active,
            NoticeSource::Accuracy,
            Some(NoticeCode::AccuracyModelMissing)
        ));
        assert_eq!(active.len(), 1);
        let copy: serde_json::Value = serde_json::from_str(include_str!(
            "../../ui/src/i18n/locales/en/translation.json",
        ))
        .unwrap();
        let (title, text) = (
            copy["errors"]["accuracyModelMissingTitle"]
                .as_str()
                .unwrap(),
            copy["errors"]["accuracyModelMissing"].as_str().unwrap(),
        );
        assert_eq!(
            text,
            "The accuracy model couldn't be loaded, so dictation is using the live words."
        );
        for s in [title, text] {
            assert!(!s.to_lowercase().contains("fallback"), "{s}");
        }
    }

    /// An info notice (the accuracy model's) is never the tray's headline, even alone or newest: it
    /// neither turns the tray red nor hides another notice's line.
    #[test]
    fn an_info_notice_is_never_the_headline() {
        let info = Notice::new(NoticeCode::AccuracyModelMissing, NoticeSource::Accuracy);
        let warn = Notice::new(NoticeCode::MicrophoneNotFound, NoticeSource::Dictation);
        assert_eq!(
            headline(std::slice::from_ref(&info)),
            None,
            "alone: nothing shown"
        );
        let both = [info, warn.clone()];
        assert_eq!(
            headline(&both),
            Some(&warn),
            "newest info doesn't hide the warning"
        );
    }

    /// d197: a write that finally failed is an error in its own slot, naming what wasn't saved
    /// and why; the user's copy has a title for it.
    #[test]
    fn a_write_that_finally_failed_names_what_was_not_saved() {
        let n = write_failed_notice(None, "The meeting name wasn't saved", "database is locked");
        assert_eq!(n.code, NoticeCode::WriteFailed);
        assert_eq!(n.level, NoticeLevel::Error);
        assert_eq!(n.source, NoticeSource::Storage);
        assert_eq!(
            n.detail.as_deref(),
            Some("The meeting name wasn't saved: database is locked")
        );
        let mut active = vec![dictation(NoticeCode::PasteFailed)];
        insert(&mut active, n);
        assert_eq!(active.len(), 2, "its own slot: the dictation notice stays");
        let copy: serde_json::Value = serde_json::from_str(include_str!(
            "../../ui/src/i18n/locales/en/translation.json",
        ))
        .unwrap();
        assert!(copy["errors"]["writeFailedTitle"].is_string());
    }

    /// d200: the portable notice is a warning in its own slot that names the folder, and only it;
    /// the user's copy has its title and text.
    #[test]
    fn the_portable_notice_names_the_folder_only() {
        let folder = r"C:\Users\u\AppData\Local\Whisper";
        let n = portable_host_meetings_notice(std::path::Path::new(folder), None);
        assert_eq!(n.code, NoticeCode::PortableHostMeetings);
        assert_eq!(n.level, NoticeLevel::Warning);
        assert_eq!(n.source, NoticeSource::Portable);
        assert_eq!(n.detail.as_deref(), Some(folder));
        let mut active = vec![write_failed_notice(
            None,
            "The meeting name wasn't saved",
            "x",
        )];
        insert(&mut active, n);
        assert_eq!(active.len(), 2, "its own slot");
        let copy: serde_json::Value = serde_json::from_str(include_str!(
            "../../ui/src/i18n/locales/en/translation.json",
        ))
        .unwrap();
        assert!(copy["errors"]["portableHostMeetingsTitle"].is_string());
        assert!(copy["errors"]["portableHostMeetings"].is_string());
    }

    /// d202 condition 3: the notice names this PC's Whisper folder, then its notes folder when
    /// there is one: paths only, one per line, no meeting title.
    #[test]
    fn the_portable_notice_names_the_old_notes_folder_too() {
        let host = r"C:\Users\u\AppData\Local\Whisper";
        let notes = r"C:\Users\u\Whisper";
        let p = std::path::Path::new;
        let n = portable_host_meetings_notice(p(host), Some(p(notes)));
        assert_eq!(n.detail, Some(format!("{host}\n{notes}")));
        let n = portable_host_meetings_notice(p(host), None);
        assert_eq!(n.detail.as_deref(), Some(host));
    }

    /// d202 condition 4: a portable notes folder that can't be written to is a clear error in its
    /// own slot, naming the folder and why; the user's copy has its title and text.
    #[test]
    fn an_unwritable_portable_notes_folder_is_an_error_naming_it() {
        let folder = r"D:\Whisper\Data\docs";
        let why = "Access is denied. (os error 5)";
        let n = portable_notes_unwritable_notice(std::path::Path::new(folder), why);
        assert_eq!(n.code, NoticeCode::PortableNotesUnwritable);
        assert_eq!(n.level, NoticeLevel::Error);
        assert_eq!(n.source, NoticeSource::PortableNotes);
        assert_eq!(n.detail, Some(format!("{folder}\n{why}")));
        let mut active = vec![portable_host_meetings_notice(
            std::path::Path::new("C:\\x"),
            None,
        )];
        insert(&mut active, n);
        assert_eq!(active.len(), 2, "its own slot");
        let copy: serde_json::Value = serde_json::from_str(include_str!(
            "../../ui/src/i18n/locales/en/translation.json",
        ))
        .unwrap();
        assert!(copy["errors"]["portableNotesUnwritableTitle"].is_string());
        assert!(copy["errors"]["portableNotesUnwritable"].is_string());
    }

    /// vb-hunt-d-M5: a clipboard not put back after a paste is an error in its own slot, saying
    /// why; the user's copy has a title and an explanation for it.
    #[test]
    fn a_clipboard_not_put_back_after_a_paste_says_so_and_why() {
        let n = clipboard_not_restored_notice("another app kept the clipboard open");
        assert_eq!(n.code, NoticeCode::ClipboardNotRestored);
        assert_eq!(n.level, NoticeLevel::Error);
        assert_eq!(n.source, NoticeSource::Clipboard);
        assert_eq!(
            n.detail.as_deref(),
            Some("another app kept the clipboard open")
        );
        let mut active = vec![dictation(NoticeCode::PasteFailed)];
        insert(&mut active, n);
        assert_eq!(
            active.len(),
            2,
            "its own slot: the dictation's notice stays"
        );
        let copy: serde_json::Value = serde_json::from_str(include_str!(
            "../../ui/src/i18n/locales/en/translation.json",
        ))
        .unwrap();
        assert!(copy["errors"]["clipboardNotRestoredTitle"].is_string());
        // vb-d-M5-L1: the notice also follows a paste that failed, so it never says one landed.
        let text = copy["errors"]["clipboardNotRestored"].as_str().unwrap();
        assert!(!text.contains("was pasted"), "{text}");
    }

    /// d197, never a silent drop: a second failure before the user dismissed the first keeps the
    /// first one named (newest first), and the same change failing twice is named once.
    #[test]
    fn a_second_write_failure_keeps_the_first_one_named() {
        let first = write_failed_notice(None, "The meeting name wasn't saved", "disk full");
        let second = write_failed_notice(Some(&first), "Your notes weren't saved", "disk full");
        assert_eq!(
            second.detail.as_deref(),
            Some("Your notes weren't saved: disk full\nThe meeting name wasn't saved: disk full")
        );
        let again = write_failed_notice(Some(&second), "Your notes weren't saved", "disk full");
        assert_eq!(again.detail, second.detail);
        // Another source's notice in the slot's place isn't merged in.
        let other = dictation(NoticeCode::PasteFailed).with_detail("x".to_string());
        let lone = write_failed_notice(Some(&other), "Your notes weren't saved", "disk full");
        assert_eq!(
            lone.detail.as_deref(),
            Some("Your notes weren't saved: disk full")
        );
    }

    /// vb-d197-M1: the tray's refresh reads whisper.db (`compute_desired`, under the store's
    /// lock). `write_failed` must return at once even when its caller still holds that lock (a
    /// write that saw its final failure), and the tray still refreshes once the lock is free.
    #[test]
    fn a_write_failure_raised_while_the_caller_holds_the_database_returns_at_once() {
        let (db, _tmp) = crate::store::db::tests::temp_db();
        let store = std::sync::Arc::new(NoticeStore::default());
        let (done, returned) = std::sync::mpsc::channel();
        let (refreshed_tx, refreshed) = std::sync::mpsc::channel();
        let (caller_db, caller_store) = (db.clone(), store.clone());
        // Left running if it deadlocks (the RED state): the test fails on the timeout below.
        std::thread::spawn(move || {
            let held = caller_db.conn();
            let tray_db = caller_db.clone();
            raise_write_failed(
                &caller_store,
                "Your word list change wasn't saved".into(),
                "database is locked".into(),
                |_| {},
                |_, _| {},
                move || {
                    // What the tray's refresh does: read through the store's connection.
                    drop(tray_db.conn());
                    let _ = refreshed_tx.send(());
                },
            );
            let _ = done.send(());
            drop(held);
        });
        assert!(
            returned
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok(),
            "write_failed waited for the database its caller holds"
        );
        assert!(refreshed
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_ok());
        assert_eq!(store.lock()[0].code, NoticeCode::WriteFailed);
    }

    /// vb-d197-M1: from the main thread, while another thread holds whisper.db (a long write),
    /// `write_failed` returns at once and the notice is in the store; the tray catches up later.
    #[test]
    fn a_write_failure_raised_while_the_database_is_busy_returns_at_once() {
        let (db, _tmp) = crate::store::db::tests::temp_db();
        let store = NoticeStore::default();
        let (locked, wait) = std::sync::mpsc::channel();
        let holder_db = db.clone();
        let holder = std::thread::spawn(move || {
            let held = holder_db.conn();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(3));
            drop(held);
        });
        wait.recv().unwrap();
        let began = std::time::Instant::now();
        let tray_db = db.clone();
        raise_write_failed(
            &store,
            "The meeting name wasn't saved".into(),
            "database is locked".into(),
            |_| {},
            |_, _| {},
            move || drop(tray_db.conn()),
        );
        let took = began.elapsed();
        assert!(
            took < std::time::Duration::from_secs(1),
            "write_failed took {took:?}"
        );
        assert_eq!(store.lock().len(), 1);
        holder.join().unwrap();
    }

    /// The CoS (no log line quotes a dictated word): what wasn't saved can quote the user's
    /// words ("the word W"), so `write_failed`'s log line holds only the cause and a generic
    /// label, no word of `lost`. The notice still names it, for the user.
    #[test]
    fn a_write_failures_log_line_holds_no_word_of_what_was_not_saved() {
        let store = NoticeStore::default();
        let lost = "The word quillfeather wasn't saved";
        let mut logged = Vec::new();
        raise_write_failed(
            &store,
            lost.into(),
            "database is locked".into(),
            |line| logged.push(line.to_string()),
            |_, _| {},
            || {},
        );
        assert_eq!(logged.len(), 1, "{logged:?}");
        let words = |s: &str| -> Vec<String> {
            s.split(|c: char| !c.is_alphanumeric() && c != '\'')
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase)
                .collect()
        };
        let line = words(&logged[0]);
        for word in words(lost) {
            assert!(
                !line.contains(&word),
                "the log line quotes {word:?}: {}",
                logged[0]
            );
        }
        assert!(logged[0].contains("database is locked"), "{}", logged[0]);
        let shown = store.lock()[0].detail.clone().unwrap_or_default();
        assert!(
            shown.contains("quillfeather"),
            "the notice names it: {shown}"
        );
    }

    /// d199: a write done after all (a delete's clean-up the tick finished) takes its line off
    /// the notice; another change's line stays; the notice goes once no line is left; a change
    /// the notice doesn't name leaves it as it is.
    #[test]
    fn a_write_done_after_all_leaves_the_notice() {
        let cleared = "A deleted meeting's text isn't fully cleared";
        let first = write_failed_notice(None, "The meeting name wasn't saved", "disk full");
        let both = write_failed_notice(Some(&first), cleared, "busy");
        let left = write_cleared_notice(&both, cleared).expect("the other line is left");
        assert_eq!(
            left.detail.as_deref(),
            Some("The meeting name wasn't saved: disk full")
        );
        assert_eq!(left.code, NoticeCode::WriteFailed);
        let same = write_cleared_notice(&left, "Your notes weren't saved").expect("unchanged");
        assert_eq!(same.detail, left.detail);
        assert!(write_cleared_notice(&left, "The meeting name wasn't saved").is_none());
    }

    /// d199: through the store: the cleared notice is published without it, and the tray is
    /// refreshed; nothing is published when no notice names the change.
    #[test]
    fn a_cleared_write_failure_leaves_the_store() {
        let store = NoticeStore::default();
        let lost = "A deleted meeting's text isn't fully cleared";
        raise_write_failed(&store, lost.into(), "busy".into(), |_| {}, |_, _| {}, || {});
        let mut published = Vec::new();
        raise_write_cleared(
            &store,
            "Your notes weren't saved",
            |a| published.push(a.len()),
            || {},
        );
        assert!(published.is_empty(), "{published:?}");
        let (refreshed_tx, refreshed) = std::sync::mpsc::channel();
        raise_write_cleared(
            &store,
            lost,
            |a| published.push(a.len()),
            move || {
                let _ = refreshed_tx.send(());
            },
        );
        assert_eq!(published, vec![0]);
        assert!(store.lock().is_empty());
        assert!(refreshed
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_ok());
    }

    #[test]
    fn headline_prefers_an_older_error_to_a_newer_warning() {
        let mut active = Vec::new();
        assert_eq!(headline(&active), None);

        insert(&mut active, file(NoticeCode::FileTranscriptionFailed));
        insert(&mut active, dictation(NoticeCode::PostProcessFailed));
        assert_eq!(
            headline(&active),
            Some(&file(NoticeCode::FileTranscriptionFailed))
        );
    }
}
