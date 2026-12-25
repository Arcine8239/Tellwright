//! IPC for meetings: the commands the Meetings screen and notepad send, the `meeting` event, and the
//! reader events the browser extension posts to the listener. The work is in `crate::meeting`.
//! Registered once in `ipc/mod.rs`.

use super::offmain;
use crate::meeting::service;
use serde::{Deserialize, Serialize};
use specta::Type;

/// What became of a deleted meeting's notes when they didn't go to the Recycle Bin (vc-hunt-H5,
/// d183, d189).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum NotesLeft {
    /// Kept where they are: their drive has no Recycle Bin (d183).
    NoBin { path: String },
    /// Kept where they are: the Recycle Bin is off for their drive, and the user said No when
    /// Windows asked to delete them for good (d189).
    BinOff { path: String },
    /// Deleted for good: the Recycle Bin is off for their drive, and the user said Yes (d189).
    DeletedForGood,
}

/// What the core tells the UI about a meeting, sent as the `meeting` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum MeetingEvent {
    Started {
        id: i64,
    },
    /// The call app the detector sees a call in changed (a call began or ended): the Meetings page
    /// and the tray refresh their Start target. `None` = no call is detected (zoom-3).
    CallDetectionChanged {
        app: Option<CallAppInfo>,
    },
    Flagged {
        at_ms: u64,
    },
    Stopped {
        id: i64,
    },
    SummaryReady {
        id: i64,
    },
    SummaryFailed {
        id: i64,
        message: String,
    },
    /// Work mode is off: the summary waits until it is next on (recording is unaffected).
    SummaryWaiting {
        id: i64,
    },
    /// Work mode is back on: a waiting summary is being written.
    SummaryResumed {
        id: i64,
    },
    /// The call's audio has been silent for a while although the mic hears speech: the wrong (or a
    /// closed) browser may be being recorded.
    CallSilent {
        id: i64,
    },
    Error {
        message: String,
    },
    /// The meeting notes model's state changed (t6 Task 15): the meeting HUD shows "Preparing the
    /// notes model…" while it is `Loading`, and the rule-10 message with Retry when it `Failed`.
    NotesModel {
        status: TextModelState,
    },
    /// The user's mic stopped mid-meeting (unplugged, or a headset dropped) at `at_ms` on the
    /// meeting clock: their voice isn't recorded from there, while the call still is.
    MicLost {
        id: i64,
        at_ms: u64,
    },
    /// A mic is recording again (Whisper reopened the Windows default by itself) from `at_ms`.
    /// vc-mrec-M2: `mic_name` is that mic as Windows names it, and `echo_cancelled` whether it has
    /// echo cancellation; the meeting's capture says the same from here.
    MicBack {
        id: i64,
        at_ms: u64,
        mic_name: Option<String>,
        echo_cancelled: bool,
    },
    /// The mic has sent only exact zeros for a while: Windows or the driver is feeding silence, so
    /// the user's voice isn't being recorded. Told once; the meeting keeps recording.
    MicSilent {
        id: i64,
    },
    /// The mic sends sound again after a `MicSilent`.
    MicHeard {
        id: i64,
    },
    /// Meeting `id`'s audio couldn't be written (a full disk, a drive that went away), so it was
    /// stopped at once; what was recorded until then is kept. `reason` is the error's kind only
    /// ("no storage space"), never a path or the audio.
    RecordingFailed {
        id: i64,
        reason: String,
    },
}

/// A text model's state (t6 Task 15): the models page's two rows and the meeting HUD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state")]
pub enum TextModelState {
    /// Not loaded: the dictation model outside work mode, the notes model outside meetings.
    Unloaded,
    /// Starting: llama-server is up and loading the model, or about to be.
    Loading,
    Ready,
    /// It didn't load, or its server gave up; the reason is for the user.
    Failed {
        reason: String,
    },
}

/// One text model for the models page (Settings, Models): its file, whether it is on disk, its
/// recorded size, and its state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TextModelInfo {
    /// The model file `recorded.toml` names for this role.
    pub model: String,
    /// The file is in the models folder; `None` when its work runs elsewhere, so none is needed.
    pub present: Option<bool>,
    pub ctx_size: u32,
    pub need_bytes: u64,
    /// Both roles name the same model, so one server serves both (rule 9).
    pub shared: bool,
    pub status: TextModelState,
}

// The event's name is fixed by the contract (docs/room/plans/t7.md), not derived from the type name.
impl tauri_specta::Event for MeetingEvent {
    const NAME: &'static str = "meeting";
}

/// Where a meeting's call audio comes from. `AllButWhisper` (no call browser found, or it couldn't be
/// captured) records every app's sound except Whisper's, so the meeting says so (Verification B H1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    Browser,
    AllButWhisper,
    /// A call app's whole process tree (Zoom): `capture_app` names it. Written to the database only
    /// once migration meeting #10 widens the column's CHECK (d264, zoom-4).
    App,
    /// Nothing recorded (no capture), or a meeting from before this was kept.
    None,
}

/// A call app the card and the settings name (d264): its stable id ("zoom") and the FIXED display
/// name from the core's table, never a window title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CallAppInfo {
    pub id: String,
    pub display: String,
}

/// What Whisper does when it detects a call in a call app (d264, d268): ask with the card (the
/// default), start at once with a notice and a 10 s Undo, or never offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum CallAppMode {
    Ask,
    Always,
    Never,
}

/// The meeting page a reader event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Meet,
    Zoom,
}

/// Whether the extension can still read the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Readers {
    Ok,
    Lost,
}

/// What the browser extension saw on the page. The wire format's source of truth is
/// `app/ui/ext-meet/README.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ReaderKind {
    Participants {
        names: Vec<String>,
    },
    Speaking {
        name: String,
    },
    Caption {
        name: String,
        text: String,
    },
    /// Heartbeat (every 15 s) and change signal. `Lost` means names come from voices.
    Status {
        readers: Readers,
        reason: String,
    },
    /// A kind a newer extension sends that this core doesn't know: accepted and ignored.
    #[serde(other)]
    Unknown,
}

/// One event the extension posts to `listener::Listener`. `t_ms` is Unix milliseconds; `tab` is the
/// browser tab it came from (one tab is one call), absent for the pairing test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderEvent {
    pub t_ms: u64,
    pub platform: Platform,
    pub kind: ReaderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<i64>,
}

/// Where a meeting is: live, being written up, waiting for work mode to write it up, done, summary
/// failed, or cut off by Whisper closing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum MeetingStatus {
    Recording,
    Processing,
    Waiting,
    Ready,
    Failed,
    Unfinished,
}

/// One row of the `meetings` table, for the Meetings list. Times are RFC 3339 text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MeetingRow {
    pub id: i64,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub platform: Option<Platform>,
    pub title: String,
    pub status: MeetingStatus,
    /// Why its summary failed or it was cut off, as stored (vc-hunt-L1); `None` for any other
    /// meeting.
    pub failure: Option<String>,
    /// The others in it, by name, for the list; filled by the list alone. A voice without a name
    /// ("Speaker 1") and the user are left out.
    #[serde(default)]
    pub people: Vec<String>,
}

// Where `text_search` found what was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum TextField {
    Title,
    Summary,
    Notes,
    Transcript,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TextHit {
    pub meeting_id: i64,
    pub title: String,
    pub started_at: String,
    pub field: TextField,
    pub snippet: String,
}

/// One speaker in a meeting (the `speakers` table, without the embedding).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpeakerRow {
    pub label: String,
    pub name: String,
    /// `page`, `voice`, `rename`, `user` or `unknown`.
    pub source: String,
}

/// One line of the named transcript, on the meeting clock, by speaker label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Segment {
    pub label: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One meeting in full: its row, speakers, flags (meeting ms), the named segments and the three
/// Markdown files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MeetingDetail {
    pub meeting: MeetingRow,
    pub speakers: Vec<SpeakerRow>,
    pub flags: Vec<u64>,
    pub segments: Vec<Segment>,
    pub notes: String,
    pub transcript: String,
    pub summary: String,
    /// 20 ms audio frames the transcriber dropped while it was behind. Each shifts the later audio
    /// about 20 ms earlier, so above 0 the meeting says its timings may drift.
    pub dropped_frames: u64,
    /// Where the call audio came from; anything but `Browser` is shown as a warning.
    pub capture: CaptureSource,
    /// The recorded browser's name ("Chrome") when `capture` is `Browser`: every tab in it is
    /// recorded, so the meeting says which browser.
    pub capture_app: Option<String>,
    /// Whether the mic had echo cancellation; without it the call may be heard twice.
    pub echo_cancelled: bool,
    /// Whether the user's mic was recorded. Without one, only the call is (M3).
    pub mic_recorded: bool,
    /// The mic recorded, when Windows named it (decision 78 (d)).
    pub mic_name: Option<String>,
    /// The mic picked in Settings wasn't connected, so `mic_name` (the Windows default) stood in.
    pub mic_fallback: bool,
    /// The call's audio went silent while the mic heard speech (`MeetingEvent::CallSilent`), kept so
    /// a view opened later still says so (Verification B M-2).
    pub call_silent: bool,
    /// When the user's mic wasn't recorded (`MeetingEvent::MicLost`), oldest first.
    pub mic_gaps: Vec<MicGap>,
    /// Windows' privacy switches blocked the mic at the start, so only the call was recorded.
    pub mic_blocked: bool,
    /// The mic sent only exact zeros (`MeetingEvent::MicSilent`), kept for a view opened later.
    pub mic_silent: bool,
    /// Until when a failed or interrupted meeting's audio is kept for a retry (d170), RFC 3339 UTC:
    /// 30 days from its end. `None` once it is gone, for any other meeting, and with "keep audio"
    /// on (then it is kept for good).
    pub audio_kept_until: Option<String>,
    /// The provider that made the transcript; `None`: this PC.
    #[serde(default)]
    pub transcript_ran_on: Option<String>,
    /// The provider that wrote the summary; `None`: this PC.
    #[serde(default)]
    pub summary_ran_on: Option<String>,
}

/// A stretch of a meeting with no mic recorded, in meeting ms: from when the mic was lost until
/// it came back (`None`: it never did before the meeting ended, or hasn't yet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MicGap {
    pub lost_ms: u64,
    pub back_ms: Option<u64>,
}

/// The listener's port and token, for pasting into the extension.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Pairing {
    pub port: u16,
    pub token: String,
}

// Not derived: the token is the listener's only secret, and a derived Debug would print it into any
// `{:?}` (a log line, a failed assert, a panic message) (vc-q2-pairing-debug-L1).
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing")
            .field("port", &self.port)
            .field("token", &format_args!("<redacted>"))
            .finish()
    }
}

/// The browser extension as meeting settings show it. `NotListening`: paired, but the port couldn't
/// be opened (another program has it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ExtensionState {
    Off,
    Listening,
    NotListening,
}

// d197: what the user is told wasn't saved when a change's write finally fails (`offmain::saving`).
pub(crate) const FLAG_LOST: &str = "The flag wasn't saved";
pub(crate) const RENAME_LOST: &str = "The meeting name wasn't saved";
pub(crate) const SPEAKER_LOST: &str = "The speaker's name wasn't saved";
pub(crate) const NOTES_LOST: &str = "Your meeting notes weren't saved";
pub(crate) const USER_NAME_LOST: &str = "Your name for meetings wasn't saved";
pub(crate) const KEEP_AUDIO_LOST: &str = "The keep-audio setting wasn't saved";
pub(crate) const EXTENSION_LOST: &str = "The browser extension setting wasn't saved";

/// Starts meeting notes; returns the new meeting's id.
#[tauri::command]
#[specta::specta]
pub async fn meeting_start(app: tauri::AppHandle) -> Result<i64, String> {
    offmain::blocking(&app, |app| service(&app)?.start(None)).await
}

/// Stops the live meeting; returns its id.
#[tauri::command]
#[specta::specta]
pub async fn meeting_stop(app: tauri::AppHandle) -> Result<i64, String> {
    // The stop joins the recorder: off the async runtime's threads.
    offmain::blocking(&app, |app| service(&app)?.stop()).await
}

/// One call app the Meetings settings can set (a browser has no card): its id, its fixed name and mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CallAppRow {
    pub id: String,
    pub display: String,
    pub mode: CallAppMode,
}

/// What the user is told when a call setting isn't saved.
const CALL_LOST: &str = "The call setting wasn't saved";

/// The call app the detector sees a call in right now, if any (the Start target in Meetings and the
/// tray item). No pid or window place is sent: the core holds them.
#[tauri::command]
#[specta::specta]
pub async fn call_detected_get(app: tauri::AppHandle) -> Result<Option<CallAppInfo>, String> {
    offmain::blocking(&app, |_| Ok(crate::meeting::callwatch::detected())).await
}

/// The card's "Record": starts a meeting recording the call app `id`, after re-resolving it by pid
/// AND exe name (a click can come 20 s after the detection). Returns the new meeting's id.
#[tauri::command]
#[specta::specta]
pub async fn call_record(app: tauri::AppHandle, id: String) -> Result<i64, String> {
    offmain::blocking(&app, move |app| {
        crate::meeting::callwatch::record(&app, &id, false)
    })
    .await
}

/// The card's "Not now": no card again for this call; the next call asks again.
#[tauri::command]
#[specta::specta]
pub async fn call_not_now(app: tauri::AppHandle, id: String) -> Result<(), String> {
    offmain::blocking(&app, move |_| crate::meeting::callwatch::not_now(&id)).await
}

/// The card's "Always for <app>": sets the app's mode to Always and starts the recording. Returns the
/// new meeting's id.
#[tauri::command]
#[specta::specta]
pub async fn call_always(app: tauri::AppHandle, id: String) -> Result<i64, String> {
    offmain::blocking(&app, move |app| {
        crate::meeting::callwatch::always(&app, &id)
    })
    .await
}

/// The start notice's Undo, ONE call: stops the recording that just started by itself, deletes it,
/// and puts the app back to Ask. Refused after 10 s.
#[tauri::command]
#[specta::specta]
pub async fn call_undo(app: tauri::AppHandle) -> Result<(), String> {
    offmain::blocking(&app, |app| crate::meeting::callwatch::undo(&app)).await
}

/// The page's call view ended (the card answered or timed out, the start notice or the failure
/// line): the core hides the overlay, but only while it still shows a call view, so a dictation that
/// started meanwhile is never hidden. A page that never calls this is covered by a 30 s core backstop.
#[tauri::command]
#[specta::specta]
pub async fn call_card_closed(app: tauri::AppHandle) -> Result<(), String> {
    offmain::blocking(&app, |app| {
        crate::meeting::callwatch::card_closed(&app);
        Ok(())
    })
    .await
}

/// Whether the detector runs at all (Meetings settings; on by default, the card is the consent).
#[tauri::command]
#[specta::specta]
pub async fn call_detect_get(app: tauri::AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |app| service(&app)?.call_detect()).await
}

/// Turns detection on or off; returns what is now set.
#[tauri::command]
#[specta::specta]
pub async fn call_detect_set(app: tauri::AppHandle, on: bool) -> Result<bool, String> {
    offmain::saving(&app, CALL_LOST, move |app| {
        service(&app)?.set_call_detect(on)?;
        Ok(on)
    })
    .await
}

/// Every call app the settings list, with its mode (the rows: Zoom today, more by one table entry).
#[tauri::command]
#[specta::specta]
pub async fn call_apps_list(app: tauri::AppHandle) -> Result<Vec<CallAppRow>, String> {
    offmain::blocking(&app, |app| {
        let svc = service(&app)?;
        crate::meeting::calls::CALL_APPS
            .iter()
            .filter(|a| a.kind == crate::meeting::calls::CallKind::App)
            .map(|a| {
                Ok(CallAppRow {
                    id: a.id.into(),
                    display: a.display.into(),
                    mode: svc.call_mode(a.id)?,
                })
            })
            .collect()
    })
    .await
}

/// The mode of the call app `id` (Ask until set).
#[tauri::command]
#[specta::specta]
pub async fn call_app_mode_get(app: tauri::AppHandle, id: String) -> Result<CallAppMode, String> {
    offmain::blocking(&app, move |app| service(&app)?.call_mode(&id)).await
}

/// Sets the mode of the call app `id`; returns what is now set.
#[tauri::command]
#[specta::specta]
pub async fn call_app_mode_set(
    app: tauri::AppHandle,
    id: String,
    mode: CallAppMode,
) -> Result<CallAppMode, String> {
    offmain::saving(&app, CALL_LOST, move |app| {
        service(&app)?.set_call_mode(&id, mode)?;
        Ok(mode)
    })
    .await
}

/// Flags the last 60 s of the live meeting (30 s important, 30 s context).
#[tauri::command]
#[specta::specta]
pub async fn meeting_flag(app: tauri::AppHandle) -> Result<(), String> {
    offmain::saving(&app, FLAG_LOST, |app| service(&app)?.flag().map(|_| ())).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_list(app: tauri::AppHandle) -> Result<Vec<MeetingRow>, String> {
    offmain::blocking(&app, |app| service(&app)?.list()).await
}

// Meetings holding `query` in their title, summary, notes or transcript, newest first, at most
// `limit` (8 at most) per field. The query and what it finds are never logged.
#[tauri::command]
#[specta::specta]
pub async fn text_search(
    app: tauri::AppHandle,
    query: String,
    limit: u32,
) -> Result<Vec<TextHit>, String> {
    offmain::blocking(&app, move |app| service(&app)?.text_search(&query, limit)).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_get(app: tauri::AppHandle, id: i64) -> Result<MeetingDetail, String> {
    offmain::blocking(&app, move |app| {
        let detail = service(&app)?.get(id)?;
        // vc-hunt-M3: the user opened this meeting, so a tray error about it, or about none, is
        // seen. Not by the notepad's reads of the live meeting.
        if detail.meeting.status != MeetingStatus::Recording {
            crate::tray::meeting_error_seen(&app, Some(id));
        }
        Ok(detail)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_rename(app: tauri::AppHandle, id: i64, title: String) -> Result<(), String> {
    offmain::saving(&app, RENAME_LOST, move |app| {
        service(&app)?.rename(id, &title)
    })
    .await
}

/// Renames a speaker; the name is remembered for their voice next time.
#[tauri::command]
#[specta::specta]
pub async fn meeting_speaker_rename(
    app: tauri::AppHandle,
    meeting: i64,
    label: String,
    name: String,
) -> Result<(), String> {
    offmain::saving(&app, SPEAKER_LOST, move |app| {
        service(&app)?.rename_speaker(meeting, &label, &name)
    })
    .await
}

/// Saves the notepad's notes for meeting `id`: the live meeting, or one that has just stopped.
#[tauri::command]
#[specta::specta]
pub async fn meeting_notes_save(
    app: tauri::AppHandle,
    id: i64,
    text: String,
) -> Result<(), String> {
    offmain::saving(&app, NOTES_LOST, move |app| {
        service(&app)?.save_notes(id, &text)
    })
    .await
}

/// Saves a past meeting's notes (edited in the Meetings tab after the call).
#[tauri::command]
#[specta::specta]
pub async fn meeting_notes_set(app: tauri::AppHandle, id: i64, text: String) -> Result<(), String> {
    offmain::saving(&app, NOTES_LOST, move |app| {
        service(&app)?.set_notes(id, &text)
    })
    .await
}

/// Ticks or unticks one task in the meeting's summary file.
#[tauri::command]
#[specta::specta]
pub async fn meeting_task_mark(
    app: tauri::AppHandle,
    id: i64,
    task: String,
    done: bool,
) -> Result<(), String> {
    offmain::blocking(&app, move |app| service(&app)?.mark_task(id, &task, done)).await
}

/// Writes the summary again for a meeting whose summary failed.
#[tauri::command]
#[specta::specta]
pub async fn meeting_summary_retry(app: tauri::AppHandle, id: i64) -> Result<(), String> {
    offmain::blocking(&app, move |app| service(&app)?.retry_summary(id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_user_name_get(app: tauri::AppHandle) -> Result<String, String> {
    offmain::blocking(&app, |app| service(&app)?.user_name()).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_user_name_set(app: tauri::AppHandle, name: String) -> Result<(), String> {
    offmain::saving(&app, USER_NAME_LOST, move |app| {
        service(&app)?.set_user_name(&name)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_keep_audio_get(app: tauri::AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |app| service(&app)?.keep_audio()).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_keep_audio_set(app: tauri::AppHandle, on: bool) -> Result<(), String> {
    offmain::saving(&app, KEEP_AUDIO_LOST, move |app| {
        service(&app)?.set_keep_audio(on)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_pairing_get(app: tauri::AppHandle) -> Result<Pairing, String> {
    offmain::blocking(&app, |app| service(&app)?.pairing()).await
}

/// Whether the browser extension is paired and its port is open; until the user pairs it, none is
/// (d237). A paired port that isn't open is tried again first.
#[tauri::command]
#[specta::specta]
pub async fn meeting_extension_get(app: tauri::AppHandle) -> Result<ExtensionState, String> {
    offmain::blocking(&app, |app| crate::listener::sync(&app)).await
}

/// Pairs or unpairs the browser extension: opens the local port, or closes it.
#[tauri::command]
#[specta::specta]
pub async fn meeting_extension_set(app: tauri::AppHandle, on: bool) -> Result<(), String> {
    offmain::saving(&app, EXTENSION_LOST, move |app| {
        crate::listener::pair(&app, on)
    })
    .await
}

/// Deletes a meeting: its audio, transcript, summary and the voice data only it taught, for good;
/// its notes go to the Recycle Bin. When they don't, what became of them is returned so the user
/// can be told: on a drive with no Recycle Bin they stay where they are; with the Recycle Bin off,
/// Windows asks, and they stay or are deleted for good as the user says (d183, d189). Refused while
/// it records or its summary runs or waits; a file that can't be deleted is named and the meeting
/// is kept (vc-hunt-H5). The user's own command: the agent has no tool for it.
#[tauri::command]
#[specta::specta]
pub async fn meeting_delete(app: tauri::AppHandle, id: i64) -> Result<Option<NotesLeft>, String> {
    // Files and the Recycle Bin: off the async runtime's threads.
    offmain::blocking(&app, move |app| service(&app)?.delete_meeting(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> ReaderEvent {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn reads_the_extensions_wire_format() {
        let e = parse(
            r#"{"t_ms":5,"platform":"meet","tab":812,"kind":{"type":"Speaking","name":"Ada"}}"#,
        );
        assert_eq!(
            e,
            ReaderEvent {
                t_ms: 5,
                platform: Platform::Meet,
                kind: ReaderKind::Speaking { name: "Ada".into() },
                tab: Some(812)
            }
        );
    }

    #[test]
    fn reads_the_status_heartbeat() {
        let e = parse(
            r#"{"t_ms":5,"platform":"zoom","kind":{"type":"Status","readers":"lost","reason":"not-in-call"}}"#,
        );
        assert_eq!(
            e.kind,
            ReaderKind::Status {
                readers: Readers::Lost,
                reason: "not-in-call".into()
            }
        );
        assert_eq!(e.tab, None);
    }

    #[test]
    fn an_unknown_kind_or_field_is_accepted_and_ignored() {
        let e = parse(
            r#"{"t_ms":5,"platform":"meet","extra":1,"kind":{"type":"Reaction","emoji":"x"}}"#,
        );
        assert_eq!(e.kind, ReaderKind::Unknown);
    }

    #[test]
    fn a_bad_platform_is_rejected() {
        assert!(serde_json::from_str::<ReaderEvent>(
            r#"{"t_ms":5,"platform":"teams","kind":{"type":"Unknown"}}"#
        )
        .is_err());
    }

    /// The extension's README is the wire format's source of truth: every JSON example in it must
    /// parse as the core's `ReaderEvent`, and none may fall through to `Unknown`.
    #[test]
    fn every_readme_example_parses() {
        const README: &str = include_str!("../../../ui/ext-meet/README.md");
        let blocks: Vec<&str> = README
            .split("```json")
            .skip(1)
            .map(|rest| rest.split("```").next().unwrap_or(""))
            .collect();
        assert!(!blocks.is_empty(), "the README has no JSON examples");
        for block in blocks {
            let e: ReaderEvent =
                serde_json::from_str(block.trim()).unwrap_or_else(|err| panic!("{err}: {block}"));
            assert_ne!(e.kind, ReaderKind::Unknown, "{block}");
        }
    }

    /// vc-q2-pairing-debug-L1: the token is the listener's only secret, so no `{:?}` or `{:#?}` of a
    /// `Pairing` (a log line, a failed assert, a panic message) may print it.
    #[test]
    fn debug_never_prints_the_pairing_token() {
        const TOKEN: &str = "s3cr3t-pairing-token-0123456789abcdef";
        let pairing = Pairing {
            port: 47831,
            token: TOKEN.into(),
        };
        for text in [format!("{pairing:?}"), format!("{pairing:#?}")] {
            assert!(!text.contains(TOKEN), "Debug printed the token: {text}");
            assert!(
                text.contains("<redacted>"),
                "Debug says the token is hidden: {text}"
            );
            assert!(text.contains("47831"), "the port still shows: {text}");
        }
        // Equality and cloning still use the token.
        assert_eq!(pairing, pairing.clone());
        assert_ne!(
            pairing,
            Pairing {
                port: 47831,
                token: "another".into(),
            }
        );
    }

    #[test]
    fn a_tab_id_beyond_u32_still_parses() {
        let e = parse(
            r#"{"t_ms":5,"platform":"meet","tab":5000000000,"kind":{"type":"Speaking","name":"A"}}"#,
        );
        assert_eq!(e.tab, Some(5_000_000_000));
    }

    /// d264, zoom-0: the wire forms the UI and the database use for a call app.
    #[test]
    fn the_call_app_types_have_the_wire_forms_the_ui_reads() {
        assert_eq!(
            serde_json::to_string(&CaptureSource::App).unwrap(),
            "\"app\""
        );
        for (mode, text) in [
            (CallAppMode::Ask, "\"ask\""),
            (CallAppMode::Always, "\"always\""),
            (CallAppMode::Never, "\"never\""),
        ] {
            assert_eq!(serde_json::to_string(&mode).unwrap(), text);
            assert_eq!(serde_json::from_str::<CallAppMode>(text).unwrap(), mode);
        }
        let prompt = crate::ipc::dictation::OverlayEvent::CallPrompt {
            app: CallAppInfo {
                id: "zoom".into(),
                display: "Zoom".into(),
            },
            always_held: true,
        };
        assert_eq!(
            serde_json::to_value(&prompt).unwrap(),
            serde_json::json!({"type": "CallPrompt", "app": {"id": "zoom", "display": "Zoom"}, "always_held": true})
        );
        let app = || CallAppInfo {
            id: "zoom".into(),
            display: "Zoom".into(),
        };
        let started = crate::ipc::dictation::OverlayEvent::CallStarted {
            app: app(),
            auto: true,
        };
        assert_eq!(
            serde_json::to_value(&started).unwrap(),
            serde_json::json!({"type": "CallStarted", "app": {"id": "zoom", "display": "Zoom"}, "auto": true})
        );
        let failed = crate::ipc::dictation::OverlayEvent::CallFailed {
            app: app(),
            reason: "Zoom changed".into(),
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            serde_json::json!({"type": "CallFailed", "app": {"id": "zoom", "display": "Zoom"}, "reason": "Zoom changed"})
        );
        let changed = MeetingEvent::CallDetectionChanged { app: Some(app()) };
        assert_eq!(
            serde_json::to_value(&changed).unwrap(),
            serde_json::json!({"type": "CallDetectionChanged", "app": {"id": "zoom", "display": "Zoom"}})
        );
        assert_eq!(
            serde_json::to_value(MeetingEvent::CallDetectionChanged { app: None }).unwrap(),
            serde_json::json!({"type": "CallDetectionChanged", "app": null})
        );
        let gone = crate::ipc::dictation::OverlayEvent::CallGone { app: app() };
        assert_eq!(
            serde_json::to_value(&gone).unwrap(),
            serde_json::json!({"type": "CallGone", "app": {"id": "zoom", "display": "Zoom"}})
        );
    }
}
