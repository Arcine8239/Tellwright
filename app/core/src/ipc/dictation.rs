//! IPC for dictation: the `overlay` event the core emits and the commands the overlay sends.
//! The commands hand their input to the dictation session (D1-FLOW). Registered once in
//! `ipc/mod.rs`.

use crate::dictation::session::Input;
use crate::dictation::DictationState;
use serde::{Deserialize, Serialize};
use specta::Type;

/// A screen rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where the overlay highlights: over the target, centred, or no highlight (`Unknown` targets).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Over,
    Centered,
    #[serde(rename = "none")]
    NoHighlight,
}

/// How inserted text reached the user (mirrors `input::insert::Inserted`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum InsertedVia {
    Pasted,
    Typed,
    Clipboard,
    /// A terminal lost the front part way through typing: the start was typed, and the full draft
    /// is on the clipboard (the overlay says so).
    #[serde(rename = "partly_typed")]
    PartlyTyped,
}

impl From<crate::input::insert::Inserted> for InsertedVia {
    fn from(i: crate::input::insert::Inserted) -> Self {
        use crate::input::insert::Inserted;
        match i {
            Inserted::Pasted => InsertedVia::Pasted,
            Inserted::Typed => InsertedVia::Typed,
            Inserted::Clipboard => InsertedVia::Clipboard,
            Inserted::PartlyTyped => InsertedVia::PartlyTyped,
        }
    }
}

/// What kind of thing a draft lost from the dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum MissingKind {
    Number,
    Name,
    Negation,
}

/// One thing the dictation said that the draft dropped (from `rewrite::check_meaning`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Missing {
    pub kind: MissingKind,
    pub text: String,
}

/// Everything the overlay shows, sent as the `overlay` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum OverlayEvent {
    Show {
        placement: Placement,
        #[serde(skip_serializing_if = "Option::is_none")]
        rect: Option<Rect>,
    },
    Hide,
    Mode {
        label: String,
    },
    Live {
        done: String,
        partial: String,
    },
    ContextStart,
    Context {
        text: String,
    },
    ContextConfirmed,
    ContextCancelled,
    Loading,
    DraftChunk {
        text: String,
    },
    /// The finished, cleaned reply when it differs from the streamed chunks (R-M6): the overlay
    /// replaces what it showed with `text`, which is what gets inserted. Sent before DraftDone.
    DraftReplace {
        text: String,
    },
    /// How the accepted text reached the user. `Clipboard` means it couldn't be typed into the
    /// app (an elevated app, the desktop, or focus moved to another app): the overlay says
    /// "Copied — press Ctrl+V to paste". `PartlyTyped`: a terminal lost the front part way; the
    /// start was typed and the full draft is on the clipboard.
    Inserted {
        via: InsertedVia,
    },
    /// After `Inserted`, for each word the user's typed edit of the draft taught (t10 W5): the
    /// overlay shows "Learned '<text>'". `active: false` (a first fix) offers Keep / Undo
    /// (`words_keep` / `words_undo` with this `id` and `heard`); `active: true` (a second identical
    /// fix, already live) offers Undo. `ask_after_paste` (the first notice only, while unasked) adds
    /// the one-time "also learn from fixes after Whisper types?" question.
    Learned {
        id: i64,
        text: String,
        heard: String,
        active: bool,
        ask_after_paste: bool,
    },
    /// The draft is complete. `missing` lists what the draft lost from the dictation (numbers,
    /// names, negations; planner #29/#30): non-empty shows the chip, whose "Use my words" calls
    /// `use_my_words`. Enter still accepts the draft.
    DraftDone {
        #[serde(default)]
        missing: Vec<Missing>,
    },
    /// The light edit (or a comment redraft) is slow: the pass's words, tidied without a model (a
    /// redraft: the draft it was rewriting), to insert while the edit goes on. The page answers
    /// `overlay_offer_drawn` once it is drawn; Enter and the button count 500 ms after that.
    Offer {
        text: String,
        redraft: bool,
    },
    /// The edit was stopped: the draft just sent is the offered text, not the model's.
    Untidied,
    Commenting {
        on: bool,
    },
    /// d192: a plain take that listened over 10 s asks before Esc cancels it. On: the overlay says
    /// "Press Esc again to cancel" while the dictation carries on, and a second Esc within 3 s
    /// cancels. Off: the ask ended (3 s passed, Enter, the draft, a failure, an edit or a comment).
    /// The session keeps the clock; Hide ends it too.
    EscPending {
        on: bool,
    },
    CommentText {
        text: String,
    },
    WorkPrompt {
        feature: String,
    },
    /// d264: a call app's call was detected (two polls in a row): the card "Record this <app>
    /// meeting?" with Record, Not now and Always for <app>. Raised once per call through the overlay
    /// gate, apart from the dictation state machine; it never starts anything by itself. `app` carries
    /// the FIXED display name from the core's table, never a window title.
    CallPrompt {
        app: super::meeting::CallAppInfo,
        /// The app is set to Always, but the d271 guard (locked, or no input for 5 minutes) refused
        /// the automatic start, so this is the ordinary card: it says why it asks.
        always_held: bool,
    },
    /// d264: the call app's recording started, shown as the start notice. `auto: false` after the
    /// card's Record ("Recording, stop in the tray", Stop); `auto: true` after "Always" ("Recording
    /// this <app> meeting", Undo for 10 s). The page times the notice out and then calls
    /// `call_card_closed`.
    CallStarted {
        app: super::meeting::CallAppInfo,
        auto: bool,
    },
    /// d264: Record found the call app's pid or exe changed, or the start failed: one line, nothing
    /// is recording. `reason` is a sentence for the user, never a window title.
    CallFailed {
        app: super::meeting::CallAppInfo,
        reason: String,
    },
    /// d264: the call ended while its card was up: the card goes without the user's answer.
    CallGone {
        app: super::meeting::CallAppInfo,
    },
    /// The overlay needs the keyboard (a comment, or Enter after the hook stopped) and Windows
    /// wouldn't hand it over without the user: the overlay says "Click here to continue", and the
    /// user's click gives it focus. Whisper never forces the foreground here (chief of staff's
    /// ruling on VB r3-F1).
    NeedsClick,
    /// The Enter hook is back on after a `NeedsClick` (t6-vf-183): Windows refused the overlay the
    /// foreground earlier, but the keys reach Whisper again (a comment or an edit ended and the hook
    /// re-armed), so "Click here to continue" can go. Sent only after a `NeedsClick` in the same
    /// piece; a hook that won't re-arm sends `NeedsClick` again instead.
    NoClickNeeded,
    /// Whether the Enter hook is off for this piece (t6-vf-185): `on: true` each time it falls back
    /// (an elevated target, or a hook that won't arm or died; again when Retry can't arm it after a
    /// failure's card), so the overlay's own keys drive the session; `on: false` when a later arm
    /// works. A new piece starts with the hook on. The overlay keeps asking for a click while it
    /// is on, and a one-off refused foreground with a live hook is `NeedsClick` alone.
    Fallback {
        on: bool,
    },
    /// The voice agent (t6-31 §A): the overlay opens in agent mode, listening. Its hint names the
    /// agent keybind as the user set it (`get_keybinds`, action "agent") and the Stop all key,
    /// always Shift+Esc: "Enter or <key> to send · Esc to cancel · Shift+Esc stops all agent jobs".
    AgentStart,
    /// The take so far: the finished words and the partial, after the user's word fixes.
    AgentText {
        text: String,
    },
    /// "Sent to agent": the core hides the overlay about 1.2 s later.
    AgentSent,
    /// d204: Stop all from the voice agent has started: "Stopping agent jobs…". The session never
    /// waits for it (d197): `AgentStopped` follows once the jobs have stopped, or the error card if
    /// the stop failed, and neither ever covers a newer overlay (a dictation started meanwhile).
    AgentStopping,
    /// After Stop all from the voice agent: "Stopped N agent jobs"; the core hides it as for
    /// `AgentSent`.
    AgentStopped {
        stopped: u32,
    },
    Error {
        message: String,
    },
}

// The event's name is fixed by the contract (docs/room/plans/t6.md), not derived from the type name.
impl tauri_specta::Event for OverlayEvent {
    const NAME: &'static str = "overlay";
}

/// Hands `input` to the session; an error before the dictation controller has started.
fn send(state: &DictationState, input: Input) -> Result<(), String> {
    if state.send(input) {
        Ok(())
    } else {
        Err("dictation is not running".into())
    }
}

/// Accept: inserts the draft into the saved target (or, while dictating with the overlay focused,
/// ends the dictation as Enter does).
#[tauri::command]
#[specta::specta]
pub fn accept_draft(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::Accept)
}

/// Accept after the user typed into the draft (t10 W5): `text` is inserted instead of the draft,
/// and the words swapped in it are learned (`OverlayEvent::Learned` follows `Inserted`).
#[tauri::command]
#[specta::specta]
pub fn accept_draft_edited(
    state: tauri::State<'_, DictationState>,
    text: String,
) -> Result<(), String> {
    send(&state, Input::AcceptEdited(text))
}

/// The user started typing into the draft (t10 W5): the Enter hook lets go and the overlay asks
/// for the keyboard (`NeedsClick` if Windows refuses), so Enter can't accept the unedited draft.
/// The overlay's own Enter then calls `accept_draft_edited`.
#[tauri::command]
#[specta::specta]
pub fn start_draft_edit(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::StartEdit)
}

/// The user left the draft unedited after all: focus back to the app, and the Enter hook back on.
/// Accept and cancel end an edit on their own.
#[tauri::command]
#[specta::specta]
pub fn end_draft_edit(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::EndEdit)
}

/// The voice agent overlay's Stop all button (t6-31, decision 71): the same as Shift+Esc. Every
/// running and queued agent job ends, what waits is denied, and the take is cancelled.
#[tauri::command]
#[specta::specta]
pub fn agent_overlay_stop_all(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::StopAll)
}

/// Inserts the plain transcript, with no rewrite (also while the model loads).
#[tauri::command]
#[specta::specta]
pub fn accept_plain(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::AcceptPlain)
}

/// The overlay's `Error` messages read `"<code>: <detail>"`, with the code one of these, so the
/// overlay can show its problem-and-fix copy (t6-vf-20b). Any other message gets generic copy.
/// `job_too_long` (d194): a spoken agent job over the limit; its card has no Try again.
pub const OVERLAY_ERROR_CODES: [&str; 6] = [
    "mic_permission",
    "mic_missing",
    "mic_silent",
    "model_missing",
    "model_failed",
    "job_too_long",
];

/// The overlay `Error` event for a known code. Unknown codes are a bug: they'd get generic copy.
pub(crate) fn overlay_error(code: &str, detail: &str) -> OverlayEvent {
    debug_assert!(
        OVERLAY_ERROR_CODES.contains(&code),
        "unknown overlay error code {code}"
    );
    OverlayEvent::Error {
        message: format!("{code}: {detail}"),
    }
}

/// Ends comment mode in the core, not only in the overlay (t6-vf-28: Esc while commenting): the
/// overlay leaves comment mode and the next Enter pastes the normal result, not a rewrite.
pub(crate) fn end_comment_of(
    state: &crate::dictation::DictationState,
    emit: impl Fn(OverlayEvent),
) {
    state
        .commenting
        .store(false, std::sync::atomic::Ordering::Release);
    emit(OverlayEvent::Commenting { on: false });
}

#[tauri::command]
#[specta::specta]
pub fn end_comment(
    app: tauri::AppHandle,
    state: tauri::State<'_, DictationState>,
) -> Result<(), String> {
    end_comment_of(&state, |e| crate::windows::overlay_gate::emit(&app, e));
    // The session goes back to the draft too, so the next Enter accepts it.
    let _ = state.send(Input::EndComment);
    Ok(())
}

/// The overlay drew the offer (or the draft that replaced it): its 500 ms guard starts.
#[tauri::command]
#[specta::specta]
pub fn overlay_offer_drawn(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::OfferDrawn)
}

/// Pastes the tidied transcript (`rewrite::tidy`, no model) in place of the draft: the "Use my
/// words" chip (planner #29/#30). No retry, no swap.
#[tauri::command]
#[specta::specta]
pub fn use_my_words(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::UseMyWords)
}

/// Comment on the draft: the overlay takes focus for typing (or speaking) the comment.
#[tauri::command]
#[specta::specta]
pub fn start_comment(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::StartComment)
}

/// The comment: saved to the mode's bank, then the draft is rewritten with it.
#[tauri::command]
#[specta::specta]
pub fn submit_comment(state: tauri::State<'_, DictationState>, text: String) -> Result<(), String> {
    send(&state, Input::SubmitComment(text))
}

/// Cancel or Close: nothing is inserted and the overlay goes.
#[tauri::command]
#[specta::specta]
pub fn cancel(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::Cancel)
}

/// The error card's Retry: listens again (a mic failure) or rewrites again (a model failure).
#[tauri::command]
#[specta::specta]
pub fn overlay_retry(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    send(&state, Input::Retry)
}

/// The overlay's own Esc on a plain take (a fallback, where no hook takes Esc): the same as the
/// hook's Esc, so a take of 10 s or less cancels and a longer one asks for a second Esc (d192).
#[tauri::command]
#[specta::specta]
pub fn overlay_esc(state: tauri::State<'_, DictationState>) -> Result<(), String> {
    overlay_esc_of(&state)
}

fn overlay_esc_of(state: &DictationState) -> Result<(), String> {
    send(state, Input::Esc)
}

/// The error card's "Open settings": closes the card and opens the app window.
#[tauri::command]
#[specta::specta]
pub fn overlay_open_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, DictationState>,
) -> Result<(), String> {
    let _ = state.send(Input::Cancel);
    crate::show_main_window(&app);
    Ok(())
}

/// The user's answer to "Activate work mode?" (D1-RUNTIME): yes turns work mode on, no hides the
/// prompt. Returns at once; the switch (which loads the models) runs on its own thread (VB M1).
#[tauri::command]
#[specta::specta]
pub async fn answer_work_prompt(
    wm: tauri::State<'_, crate::workmode::WorkMode>,
    state: tauri::State<'_, DictationState>,
    yes: bool,
) -> Result<(), String> {
    // A "no" changes no work-mode state, so the session hears the answer itself.
    let _ = state.send(Input::WorkAnswer(yes));
    crate::workmode::off_thread(&wm, move |wm| wm.answer_work_prompt(yes));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_errors_carry_a_known_code() {
        let e = overlay_error("mic_missing", "no input device");
        assert_eq!(
            e,
            OverlayEvent::Error {
                message: "mic_missing: no input device".into()
            }
        );
        assert_eq!(
            OVERLAY_ERROR_CODES.as_slice(),
            [
                "mic_permission",
                "mic_missing",
                "mic_silent",
                "model_missing",
                "model_failed",
                "job_too_long"
            ]
            .as_slice()
        );
    }

    #[test]
    fn draft_done_carries_what_was_missed() {
        let e = OverlayEvent::DraftDone {
            missing: vec![Missing {
                kind: MissingKind::Number,
                text: "42".into(),
            }],
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"DraftDone","missing":[{"kind":"Number","text":"42"}]}"#
        );
    }

    /// Always sent, but a DraftDone without `missing` still parses (as none missing).
    #[test]
    fn inserted_serialises() {
        let e = OverlayEvent::Inserted {
            via: InsertedVia::Clipboard,
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"Inserted","via":"clipboard"}"#
        );
        let e = OverlayEvent::Inserted {
            via: crate::input::insert::Inserted::PartlyTyped.into(),
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"Inserted","via":"partly_typed"}"#
        );
    }

    #[test]
    fn draft_replace_serialises() {
        let e = OverlayEvent::DraftReplace { text: "Hi.".into() };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"DraftReplace","text":"Hi."}"#
        );
    }

    #[test]
    fn draft_done_without_missing_parses() {
        let e: OverlayEvent = serde_json::from_str(r#"{"type":"DraftDone"}"#).unwrap();
        assert_eq!(e, OverlayEvent::DraftDone { missing: vec![] });
    }

    #[test]
    fn end_comment_leaves_comment_mode() {
        let state = DictationState::default();
        state
            .commenting
            .store(true, std::sync::atomic::Ordering::Release);
        let sent = std::cell::RefCell::new(Vec::new());
        end_comment_of(&state, |e| sent.borrow_mut().push(e));
        assert!(!state.commenting.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(*sent.borrow(), [OverlayEvent::Commenting { on: false }]);
    }

    /// d192 with Dict FE: the overlay's own Esc (a fallback take, no hook) reaches the session as
    /// Input::Esc, the hook's path, so the session alone picks cancel or EscPending.
    #[test]
    fn overlay_esc_sends_the_hooks_esc() {
        let state = DictationState::default();
        assert!(
            overlay_esc_of(&state).is_err(),
            "before the controller starts"
        );
        let (tx, rx) = crossbeam_channel::unbounded();
        state.set_sender(tx);
        overlay_esc_of(&state).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Input::Esc)));
        assert!(rx.try_recv().is_err(), "one input");
    }
}
