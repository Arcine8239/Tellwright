//! The dictation session (D1-FLOW): one state machine, fed one input at a time, acting through
//! [`Env`]. Nothing here touches Tauri or the desktop, so `tests/flow_fake.rs` drives it with fakes.
//!
//! Idle → (keybind) → [WorkPrompt if work mode is off] → Dictating → (Wake) → Context → (Enter) →
//! Dictating → (Enter) → Rewriting → Draft → (accept) → Inserting → Idle. From Draft: comment →
//! Commenting → (submit) → Rewriting. The keybind in any state cancels, inserting nothing.

use crate::input::focus::{Target, TargetKind};
use crate::input::insert::{outcome_line, Inserted, NotRead};
use crate::ipc::dictation::{
    overlay_error, InsertedVia, Missing, MissingKind, OverlayEvent, Placement, Rect,
};
use crate::workmode::WmState;
use chrono::{DateTime, Utc};
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use whisper_ai::llm::Llm;
use whisper_ai::rewrite::capture::{self, Capture, CapturedInput, CapturedPrompt};
use whisper_ai::rewrite::{self, Kind, RewriteInput, Segments, Sent};
use whisper_ai::speech::final_pass;
use whisper_ai::speech::SpeechEvent;
use whisper_ai::store::Comment;
use whisper_ai::words::diff::corrections;
use whisper_ai::words::numbers::to_digits;
use whisper_ai::words::replace::{replace, Lexicon};

/// How long the "Copied — press Ctrl+V" pill stays before the core hides it (t6-vf-91).
pub const CLIPBOARD_DWELL: Duration = Duration::from_secs(2);
/// How long the partly-typed notice stays: longer, it has more to read (Component Library's
/// minimum is 4 s; t6-vf-91).
pub const PARTLY_TYPED_DWELL: Duration = Duration::from_secs(4);
/// How long the overlay stays after inserting a draft that taught a word, so its "Learned …
/// Keep / Undo" notice can be used (t10 W5). The keybind still starts a new dictation at once.
pub const LEARNED_DWELL: Duration = Duration::from_secs(6);
/// d197: after an edited draft is pasted, how long the overlay waits for its background learns to
/// answer before it goes. The paste itself never waits for them; a learn that answers later is
/// stored with no card.
pub const LEARN_WAIT: Duration = Duration::from_secs(1);

/// What one correction taught (`Env::learn_later`): the word, and whether it is active already (a
/// second identical correction) or waits for Keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Taught {
    pub id: i64,
    pub active: bool,
}
/// After speech comes up with Enter already pressed, how long the kept audio gets to decode.
pub const SPEECH_SETTLE: Duration = Duration::from_millis(700);
/// How long Enter waits for the Final of words still unfinished (VB r2-M1). Short: it counts against
/// the Enter-to-draft target (decision 42), and the words are already in the partial.
pub const FINAL_WAIT: Duration = Duration::from_millis(400);
/// How long Enter waits for the speech thread to say that everything before it is decoded
/// (`Env::flush_speech`): the last words may not even show as a partial yet. A ceiling for a PC too
/// busy to keep up, never a delay: the answer ends the wait. Accuracy beats speed here.
pub const HEARD_WAIT: Duration = Duration::from_millis(1000);
/// d198: a take reads the user's words and mode when it ends. When the app's copy of them hasn't
/// loaded yet (a cold start), the end waits this long at most for it, then uses the defaults.
/// Accuracy beats speed here (the orchestrator's decision).
pub const STORE_WAIT: Duration = Duration::from_millis(1500);
/// How long Enter (or the plain words) may wait for the final pass's text (decisions 86 Q2, 88, 105).
/// A ceiling, never a delay: the wait ends the moment the pass's text is ready. Decision 105: the
/// whole Enter-to-text time may be 1.5 s up to 15 words and 4.0 s from 40 words, a straight line
/// between; the pass may take what is left after the light edit's own p90 at that length. Past it,
/// the live words stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// The p90 ceiling for Enter to the text in the field, at 15 words or fewer and at 40 or more.
    pub ceiling_short: Duration,
    pub ceiling_long: Duration,
    /// The light edit's measured p90 at those lengths (the rest of the Enter path).
    pub light_short: Duration,
    pub light_long: Duration,
}

/// Pass waits since the app started, and how many fell back to the live words (logged, decision 88).
static PASS_WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PASS_FALLBACKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Pass windows used since the app started, and how many kept their live words (the CoS's
/// catastrophic-drop guard; the replay reports them).
static PASS_WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PASS_WINDOWS_KEPT_LIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pass windows used since the app started, and how many of them kept their live words.
pub fn pass_window_counts() -> (u64, u64) {
    (
        PASS_WINDOWS.load(Ordering::Relaxed),
        PASS_WINDOWS_KEPT_LIVE.load(Ordering::Relaxed),
    )
}

/// Decision 105's lengths: at or under this many words the short ceiling applies...
pub const SHORT_WORDS: usize = 15;
/// ...and from this many the long one, with a straight line between.
pub const LONG_WORDS: usize = 40;

impl Budget {
    /// Decision 105: ceilings 1.5 s and 4.0 s. The light edit's p90 at 40 words and more is window A's
    /// own: 1524 ms over 120 runs of the 15 paragraphs (median 1038 ms, slowest 1960 ms), the part of
    /// Enter to the text that is not the pass wait. 0.65 s for a short line is window B's own, with
    /// the fast path off (`--force-model`): p90 612 ms over 15 runs, slowest 631 (window A's short
    /// clips all took the no-model fast path, 1 ms).
    pub const DEFAULT: Budget = Budget {
        ceiling_short: Duration::from_millis(1500),
        ceiling_long: Duration::from_millis(4000),
        light_short: Duration::from_millis(650),
        light_long: Duration::from_millis(1550),
    };

    /// A value `words` words along the straight line from `short` (at 15 words or fewer) to `long`
    /// (at 40 or more).
    fn along(words: usize, short: Duration, long: Duration) -> Duration {
        if words <= SHORT_WORDS {
            short
        } else if words >= LONG_WORDS {
            long
        } else {
            // Whole nanoseconds, so the line has no rounding: short at 15 words, long at 40.
            let (a, b) = ((LONG_WORDS - words) as u128, (words - SHORT_WORDS) as u128);
            let span = (LONG_WORDS - SHORT_WORDS) as u128;
            let nanos = (short.as_nanos() * a + long.as_nanos() * b) / span;
            Duration::from_nanos(nanos as u64)
        }
    }

    /// The ceiling on Enter to the text in the field for a dictation of `words` words.
    pub fn ceiling(&self, words: usize) -> Duration {
        Self::along(words, self.ceiling_short, self.ceiling_long)
    }

    /// How long the pass may be waited for: the ceiling for this length minus the light edit's p90
    /// at it, never negative.
    pub fn at(&self, words: usize) -> Duration {
        self.ceiling(words)
            .saturating_sub(Self::along(words, self.light_short, self.light_long))
    }
}
/// What follows the final pass's answer: the rewrite (Enter), or the plain or tidied words, which
/// wait for it within the same budget (decision 86 Q3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Rewrite,
    Plain,
    Tidy,
    /// The voice agent's take, when live words are off: its words come from the pass alone.
    Agent,
}
/// How long a take with no live words waits for its text: there is nothing to go on with, so this
/// only ends a decode that hangs. Esc or the keybind ends the wait at once.
pub const RECORDED_WAIT: Duration = Duration::from_secs(15 * 60);
/// Live words are off and there is no final pass to write the take down.
const NO_FINAL_SPEECH: &str =
    "No speech model is loaded to write down your words. Check final speech in Settings › AI models.";
/// The feature name work mode's prompt shows.
pub const FEATURE: &str = "dictation";
/// The voice agent's feature name in work mode's prompt (t6-31: "Turn on work mode to talk to the
/// agent").
pub const AGENT_FEATURE: &str = "agent";

/// The light edit's time limit. Past the ceiling for its length (`Budget`: 1.5 s for a
/// short line, 4 s for a paragraph), the words are offered while the edit goes on; at `EDIT_STOP`
/// it is stopped and they are the draft. Both are counted from when the user asked (Enter).
const EDIT_STOP: Duration = Duration::from_secs(10);
/// Enter and the button count only once the offer has been drawn this long, so one already on its
/// way can't insert words the user hasn't seen.
const OFFER_GUARD: Duration = Duration::from_millis(500);
/// A page that never says it drew the offer: it counts as drawn this long after it was sent.
const OFFER_DRAW_WAIT: Duration = Duration::from_secs(1);

/// The offered words, and the guard over what the overlay shows in their place.
struct Offer {
    text: String,
    sent: Instant,
    drawn: Option<Instant>,
}

impl Offer {
    fn counts(&self, now: Instant) -> bool {
        now >= self.drawn.unwrap_or(self.sent + OFFER_DRAW_WAIT) + OFFER_GUARD
    }
}
/// How long "Sent to agent" (or "Stopped N agent jobs") shows before the core hides the overlay.
pub const AGENT_SENT_DWELL: Duration = Duration::from_millis(1200);
/// The voice agent overlay's Stop all key (t6-31, decision 71): Esc cancels the take, so Stop all
/// is Shift+Esc, taken by the Enter hook only while the agent listens (no global key).
pub const STOP_ALL_KEY: &str = "shift+esc";
/// d192: a plain take that listened longer than this needs a second Esc to cancel; at or under it,
/// the first Esc cancels. The measure is the take's listening time (the mic starting to Enter), not
/// voiced time: one long utterance has no Final until its first pause.
pub const ESC_GUARD_TAKE: Duration = Duration::from_secs(10);
/// d192: how long "Press Esc again to cancel" waits for the second Esc.
pub const ESC_AGAIN: Duration = Duration::from_secs(3);
/// The work-mode hold a session keeps, so the idle timer never ends work mode mid-dictation.
pub const HOLD: &str = "dictation";

/// What the session reacts to. The app's controller thread feeds these from the hotkey, the Enter
/// hook, the streamer, the overlay's commands and the session's own worker threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The dictation keybind (or the tray's "dictate").
    Hotkey,
    /// The agent keybind (t6-31): opens the voice agent, or sends the take when it listens.
    AgentKey,
    /// Stop all agent jobs (t6-31): Shift+Esc while the voice agent listens, or its overlay button.
    StopAll,
    Speech(SpeechEvent),
    /// Enter, from the hook (or the overlay's keyboard when it has focus).
    Enter,
    /// Esc, sent by the hook only while the context state owns it: keep the words.
    Esc,
    /// The overlay's Accept (`accept_draft`).
    Accept,
    /// Accept after the user typed into the draft (`accept_draft_edited`, t10 W5): this text is
    /// inserted, and the words swapped in it are learned.
    AcceptEdited(String),
    /// The user started typing into the draft (`start_draft_edit`): as for a comment, the Enter
    /// hook lets go and the overlay asks for the keyboard, so Enter can't accept the unedited draft.
    StartEdit,
    /// The user stopped editing without accepting (`end_draft_edit`): focus back, hook back on.
    EndEdit,
    /// Insert the plain transcript (`accept_plain`).
    AcceptPlain,
    /// Insert the tidied transcript in place of the draft ("Use my words").
    UseMyWords,
    /// The overlay drew the offer, or the draft that replaced it.
    OfferDrawn,
    StartComment,
    SubmitComment(String),
    /// Leave comment mode, keeping the draft (Esc while commenting).
    EndComment,
    /// The overlay's Cancel or Close.
    Cancel,
    /// Retry after an error (the error card's Retry).
    Retry,
    /// The answer to "Activate work mode?" for this session.
    WorkAnswer(bool),
    /// Work mode changed state.
    WorkMode(WmState),
    /// A rewrite worker's progress. `job` ties it to the rewrite that sent it.
    Draft {
        job: u64,
        ev: DraftEv,
    },
    /// A dictation notice (`notices::raise`): shown as an error card through the `overlay` event,
    /// replacing whatever the overlay showed (t6-vf-153).
    Notice(OverlayEvent),
    /// The user closed a notice's card (`dismiss_overlay_notice`): closes it only if it is up.
    DismissNotice,
    /// d197: the background learns of the edit accepted in session `job` answered: what each
    /// correction taught (with what was heard and what was written), and whether the one-time
    /// after-paste question rides on the first notice.
    Learned {
        job: u64,
        taught: Vec<(Taught, String, String)>,
        ask: bool,
    },
    /// The mode the context names (`learn::mode_from_context`), for session `job`.
    ContextMode {
        job: u64,
        mode: Option<String>,
    },
    /// The final pass's text at Enter for session `job` (decision 78 h), window by window; None
    /// keeps the live words.
    Pass {
        job: u64,
        parts: Option<Vec<String>>,
        /// With no parts: what the user must be told (`Pass::trouble`).
        trouble: Option<String>,
    },
    /// d204: the voice agent's Stop all, for the overlay of session `job`, has ended: how many
    /// jobs and asks it stopped, or why it didn't (the user was told through `write_failed`).
    AgentStopped {
        job: u64,
        stopped: Result<u32, String>,
    },
}

/// d204: the voice agent's Stop all, made on the session's thread (making it never waits on the
/// agent) and run on the session's own worker: how many it stopped, or why it didn't.
pub type AgentStop = Box<dyn FnOnce() -> Result<u32, String> + Send>;

/// The final pass for one dictation (decision 78 h, `whisper_ai::speech::final_pass`): Parakeet
/// decodes the dictation again at every pause, and at Enter its text replaces the live words.
pub trait Pass: Send {
    /// A dictation Final closed at a pause, on the streamer's clock.
    fn on_final(&mut self, start_ms: u64, end_ms: u64);
    /// Whether windows close before Enter (long windows), so their text feeds the light edit's
    /// steps in place of the live words while the user talks (decision 86 Q1).
    fn windowed(&self) -> bool {
        false
    }
    /// The closed windows' texts decoded since the last call, in order, each once.
    fn take_closed(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// How many Finals (in order) the closed windows handed over so far cover (fix (c)).
    fn taken_until(&self) -> usize {
        0
    }
    /// For each Final the pass was given: the silence (ms) the recording held after it, for the replay's
    /// check of `Predecode::Pauses`' pause length (VB PM-L3).
    fn trailing_ms(&self) -> Vec<u64> {
        Vec::new()
    }
    /// Enter: starts decoding what the pass has not decoded yet (the last windows, with `Predecode::Pauses`
    /// or `AtEnter`), so the wait that follows is only for its answer.
    fn at_enter(&mut self) {}
    /// Per window so far, in `parts`' order: how many Finals it and the windows before it cover,
    /// so an empty window falls back to its own live words (VB FP-L1). Empty: no fallback by window.
    fn window_ends(&self) -> Vec<usize> {
        Vec::new()
    }
    /// At Enter: the pass's text window by window (in `take_closed`'s order), waiting at most
    /// `budget`; None keeps the live words.
    fn parts(&self, budget: Duration) -> Option<Vec<String>>;
    /// After `parts` gave none: why, in words for the user, when they must be told. The built-in
    /// pass behind live words answers None (the live words stand, as always); a chosen address that
    /// failed says so, and so does any pass when live words are off, unless no one spoke.
    fn trouble(&self) -> Option<String> {
        None
    }
    /// Set to true, it ends this pass's decodes and its wait (the take was cancelled).
    fn closer(&self) -> Option<Arc<AtomicBool>> {
        None
    }
    /// The take's recording, kept for Retry when live words are off.
    fn recording(&self) -> Option<Recording> {
        None
    }
}

/// A take's recording, in memory only.
pub type Recording = Arc<std::sync::Mutex<final_pass::Audio>>;

/// What a rewrite worker reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftEv {
    Chunk(String),
    /// The text to insert, or why the rewrite failed.
    Done(Result<String, String>),
}

/// The desktop, the overlay, work mode and the store, as the session sees them.
pub trait Env: Send {
    fn emit(&mut self, e: OverlayEvent);
    /// The focus target, captured when the keybind is pressed.
    fn capture(&mut self) -> Target;
    /// The overlay window's handle, when it has one (vb-dH3-M1): a capture of it is never a take's
    /// target. None (the default) redirects nothing.
    fn overlay_hwnd(&mut self) -> Option<isize> {
        None
    }
    /// Shows the overlay window for the target (D1-WINDOWS). Every `OverlayEvent::Show` is emitted
    /// after this returns, never before (t6-vf-110): the window clears its clickable rects in `show`,
    /// and the page answers a `Show` by reporting its buttons again, so a report that came first
    /// would be wiped and every button would let clicks through. `flow_fake.rs` pins the order.
    fn show(&mut self, placement: Placement, rect: Option<Rect>) -> anyhow::Result<()>;
    fn hide(&mut self);
    /// Makes the overlay able to take focus (fallbacks and typing a comment), or not.
    fn set_focusable(&mut self, on: bool);
    /// Asks for the overlay to come to the front with keyboard focus, so Enter reaches it (VB
    /// r2-H1). Only asks (SetForegroundWindow, never forced; VB r3-F1): false when Windows refused.
    fn focus_overlay(&mut self) -> bool;
    /// Gives keyboard focus back to the saved target's window (after a comment, on cancel). Only
    /// asks Windows, as `focus_overlay` does.
    fn focus_target(&mut self, t: &Target);
    /// Whether the speech model is loaded (audio before then is kept and decoded once it is).
    fn speech_ready(&mut self) -> bool;
    /// Arms the Enter hook; false when it couldn't be armed.
    fn arm_enter(&mut self) -> bool;
    /// Whether the armed hook still gets keys (Windows drops slow hooks).
    fn enter_alive(&mut self) -> bool;
    /// While on, Esc is swallowed and sent as [`Input::Esc`].
    fn set_esc(&mut self, on: bool);
    fn disarm_enter(&mut self);
    /// Said before each `listen(true)`: whether the take is the voice agent's.
    fn for_agent(&mut self, _agent: bool) {}
    /// Starts or stops feeding the mic into the streamer.
    fn listen(&mut self, on: bool) -> anyhow::Result<()>;
    /// Whether the mic sent nothing but exact digital zeros for the whole take so far, for at
    /// least `SILENT_TAKE_MIN` (d150 fix 2): a muted mic, or a privacy denial that feeds silence.
    fn mic_silent(&mut self) -> bool {
        false
    }
    fn insert(&mut self, t: &Target, text: &str) -> anyhow::Result<Inserted>;
    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()>;
    fn work(&mut self) -> WmState;
    /// Asks work mode to come on (it shows the prompt when off), naming the feature that asks
    /// (`FEATURE`, or `AGENT_FEATURE` for the voice agent).
    fn request_work(&mut self, feature: &str);
    fn hold_work(&mut self, on: bool);
    /// Whether the text model answers yet.
    fn llm_ready(&mut self) -> bool;
    /// Why the text model couldn't start, if it couldn't (it then never becomes ready).
    fn llm_failed(&mut self) -> Option<String>;
    /// Ends the speech segment under way, so its last words come through. `Some(id)`: a
    /// `SpeechEvent::Mark` with that id follows once everything heard so far is decoded, after its
    /// words. `None`: nothing will answer (no speech model).
    fn flush_speech(&mut self) -> Option<u64>;
    /// The mode for the target, from the app-to-mode table.
    fn mode_for(&mut self, t: &Target) -> String;
    fn rules(&mut self, mode: &str) -> String;
    fn comments(&mut self, mode: &str) -> Vec<Comment>;
    fn add_comment(&mut self, mode: &str, c: Comment);
    fn known_modes(&mut self) -> Vec<String>;
    /// Creates the mode if it is new.
    fn ensure_mode(&mut self, mode: &str);
    fn now(&mut self) -> Instant;
    fn now_utc(&mut self) -> DateTime<Utc>;
    /// The user's active words for the replacement layer (t10 W2), read when a dictation starts.
    fn words(&mut self) -> Lexicon;
    /// d258: whether spoken numbers are written as digits (the Settings switch "Write numbers as
    /// digits"), read when a dictation starts. A trait default of off keeps every other Env as it was;
    /// the app answers from the settings snapshot.
    fn write_numbers(&mut self) -> bool {
        false
    }
    /// Counts one use of each word the replacement layer fixed in a finished segment.
    fn words_used(&mut self, ids: &[i64]);
    /// Learns the corrections typed into an accepted draft (t10 W5) off the session thread, after
    /// the paste (d197): the database is never between Enter and the text. The answer comes back
    /// as [`Input::Learned`] for `job`.
    fn learn_later(&mut self, job: u64, fixes: Vec<(String, String)>);
    /// Sends a spoken job to the agent through its job path (t6-31). It runs now in work mode.
    fn send_agent(&mut self, text: &str) -> anyhow::Result<()>;
    /// Stop all (d204): what stops every running and queued agent job and denies what waits,
    /// returning how many. Making it must not wait on the agent: the session runs it on a worker.
    fn agent_stopper(&mut self) -> AgentStop;
    /// While on, Shift+Esc is swallowed and sent as [`Input::StopAll`] (the voice agent).
    fn set_stop(&mut self, on: bool);
    /// Starts the final pass for a dictation that is starting to listen: None while it is off (`asr.final_pass`
    /// set to "off"), not loaded yet, or speech isn't up yet.
    fn begin_pass(&mut self) -> Option<Box<dyn Pass>> {
        None
    }
    /// Whether live words come (the live_speech choice), read when a take opens. Off: the take is
    /// only recorded, and its words come from the final pass at Enter.
    fn live_words(&mut self) -> bool {
        true
    }
    /// Live words are off and the pass failed: a new pass over the same recording (Retry), with
    /// whatever final speech is chosen now. None when none is loaded.
    fn begin_pass_on(&mut self, _recording: Recording) -> Option<Box<dyn Pass>> {
        None
    }
    /// The final pass answered (None), or gave no words and the live ones stand (why, for the user).
    fn final_speech_result(&mut self, _trouble: Option<&str>) {}
    /// The ceiling on the wait for the pass's text (decisions 86 Q2 and 88): the picked rung's.
    fn pass_budget(&mut self) -> Budget {
        Budget::DEFAULT
    }
    /// Whether each draft is kept for a live miss (decision 67: the user's own Settings switch).
    fn debug_capturing(&mut self) -> bool {
        false
    }
    /// Keeps one draft's capture (the app writes it under `debug\`; its words never reach a log).
    fn debug_capture(&mut self, _c: Capture) {}
    /// d198: whether the user's words, modes and keep switch have loaded (the app's copy of them
    /// from whisper.db). A take reads them when it ends; before the first load it waits up to
    /// [`STORE_WAIT`].
    fn store_loaded(&mut self) -> bool {
        true
    }
    /// d198: a take ended, waited [`STORE_WAIT`], and they still hadn't loaded: it used the
    /// defaults. The app shows a notice and logs it (never a dictated word).
    fn store_not_loaded(&mut self) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    WorkPrompt,
    Dictating,
    Context,
    /// Waiting for the draft (or for the model to load).
    Rewriting,
    Draft,
    Commenting,
    /// An error card is up; the transcript is kept for Retry or the plain words.
    Failed,
    /// The copied (or partly typed) notice is up until its dwell ends.
    Notice,
}

#[derive(Debug, Default)]
struct Words {
    done: Vec<String>,
    partial: String,
}

impl Words {
    fn text(&self) -> String {
        let mut all: Vec<&str> = self.done.iter().map(|s| s.as_str()).collect();
        if !self.partial.trim().is_empty() {
            all.push(self.partial.as_str());
        }
        join(&all)
    }
    /// Closes the open words into a done segment (d258: with the numbers written as digits when the
    /// take asks for it; a no-op for a Final, whose text is already converted).
    fn finish(&mut self, numbers: bool) {
        if !self.partial.trim().is_empty() {
            let text = numbered(numbers, std::mem::take(&mut self.partial));
            self.done.push(text);
        }
        self.partial.clear();
    }
}

fn join(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// d258: the words with spoken numbers written as digits when the take asked for it; the text
/// byte for byte as it was when not. One place for every path (live words, windows, the final pass),
/// so the fast path, Use my words and the model all get the same text.
fn numbered(on: bool, text: String) -> String {
    if on {
        to_digits(&text)
    } else {
        text
    }
}

/// One dictation, keybind to insert.
struct Piece {
    target: Target,
    /// Elevated target or dead hook: the overlay has focus and the result goes to the clipboard.
    fallback: bool,
    mode: String,
    /// d258: spoken numbers are written as digits in this take's words (the Settings switch, read at
    /// its start; never on a voice-agent take).
    numbers: bool,
    words: Words,
    context: Words,
    /// Context the user confirmed; it applies to the whole piece.
    confirmed: Vec<String>,
    /// The streamed draft, and the final one to insert.
    shown: String,
    draft: Option<String>,
    comment: Words,
    /// What the next rewrite is (a comment rewrite carries the draft and the comment).
    kind: Kind,
    /// Waiting on `mode_from_context` before rewriting.
    mode_pending: bool,
    /// Enter came while the model was loading: rewrite once it answers.
    waiting_for_model: bool,
    /// The light edit while the user talks (Task 18b, decision 42): closed segments cleaned in the
    /// background, so Enter only waits for the last step. Light modes only.
    segments: Option<Segments>,
    /// The segment worker's finish running after Enter: cancel, plain, tidy, a failure or work
    /// mode off stops it, so the next Enter never queues behind it (VB 18b M1).
    finishing: Option<Arc<AtomicBool>>,
    /// Enter came with nothing heard while the speech model was still loading (VB r2-M3): the
    /// kept audio is decoded first, then Enter is taken again. The time is when the speech was
    /// flushed after the model came up.
    enter_pending: Option<Option<Instant>>,
    /// Enter was pressed with words still unfinished: wait this long at most for their Final
    /// (VB r2-M1), then go on with what was heard.
    final_due: Option<Instant>,
    /// The mark that says everything before Enter is decoded, when one was asked for: it ends the
    /// wait, and no Final does (another may follow it).
    enter_mark: Option<u64>,
    /// d198: the take ended before the user's words and mode loaded: it waits for them until
    /// this time at most. Set once they were read at the take's end (or the wait ran out).
    store_due: Option<Instant>,
    store_read: bool,
    /// The overlay took keyboard focus (a comment, a fallback): it goes back to the target.
    overlay_focused: bool,
    /// The overlay asked for a click (`NeedsClick`) and the Enter hook has not re-armed since: a
    /// re-arm that works takes the prompt down (`NoClickNeeded`, t6-vf-183).
    click_asked: bool,
    /// The user's words (t10 W2): every heard segment is fixed with them as it arrives, so the
    /// overlay, the segment cleanup, the fast path, the draft and the meaning check all read the
    /// same words.
    lexicon: Lexicon,
    /// The user is typing into the draft (t10 W5): the Enter hook is off until accept, cancel or
    /// `EndEdit`.
    editing: bool,
    /// A voice-agent take (t6-31): what was said goes to the agent, with no rewrite.
    agent: bool,
    /// The final pass (decision 78 h), while it covers every word heard: a wake, or words that never
    /// got their Final, give it up and the live words stand.
    pass: Option<Box<dyn Pass>>,
    /// The pass's answer is awaited, and what follows it.
    awaiting: Option<After>,
    /// The live words, Final by Final, when the pass's words replaced them (for a capture).
    heard: Option<Vec<String>>,
    /// The light edit's segment steps made the draft (for a capture).
    stepped: bool,
    /// The pass's windows close before Enter, so they feed the light edit's steps (Q1).
    windowed: bool,
    /// The closed windows' texts given to the steps so far (fixed with the user's words), one per
    /// closed window, so the parts at Enter continue where they stop.
    fed: Vec<String>,
    /// How many Finals those closed windows cover, taken at Enter (fix (c)).
    fed_until: usize,
    /// Per Final given to the pass, in order: the live word entries it added (`start..end` in
    /// `words.done`). A Final that comes out empty adds none, so live words are found by Final
    /// (VB FP-L1).
    final_live: Vec<(usize, usize)>,
    /// The pass's window ends (`Pass::window_ends`), taken at Enter with the pass.
    window_ends: Vec<usize>,
    /// Pass windows looked at, and how many kept their live words (`pick_window`).
    guard: (usize, usize),
    /// When the mic started for this take, and when Enter ended it (d192: the take's length).
    listen_from: Option<Instant>,
    listen_to: Option<Instant>,
    /// Live words come. Off: the take is only recorded (`Env::live_words`).
    live: bool,
    /// Live words are off: what follows the pass's words, and the recording kept for Retry.
    then: After,
    kept: Option<Recording>,
    /// Ends the pass being waited for (`Pass::closer`).
    closer: Option<Arc<AtomicBool>>,
    /// When the user last asked for a draft, and what follows from it (the edit's time limit).
    waiting_since: Option<Instant>,
    limit: Option<(Instant, Instant)>,
    offer: Option<Offer>,
}

impl Piece {
    /// The live words of the Finals `a..b` (given to the pass), joined; empty if none.
    fn live_of_finals(&self, done: &[String], a: usize, b: usize) -> String {
        let (Some(&(from, _)), Some(&(_, to))) = (
            self.final_live.get(a),
            b.checked_sub(1).and_then(|i| self.final_live.get(i)),
        ) else {
            return String::new();
        };
        let (from, to) = (from.min(done.len()), to.min(done.len()));
        join(
            &done[from..to.max(from)]
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>(),
        )
    }

    /// Window `k`'s words: the pass's, unless it heard far fewer than the live stream (nothing at
    /// all included), when the window keeps its own live words (VB FP-L1, the CoS's catastrophic-drop
    /// guard: `final_pass::keeps_live`). Counted per dictation and since the app started.
    fn pick_window(&mut self, pass: String, ends: &[usize], k: usize) -> String {
        let live = self.live_of_window(&self.words.done, ends, k);
        let keep = final_pass::keeps_live(
            pass.split_whitespace().count(),
            live.split_whitespace().count(),
        );
        self.guard.0 += 1;
        PASS_WINDOWS.fetch_add(1, Ordering::Relaxed);
        if keep {
            self.guard.1 += 1;
            PASS_WINDOWS_KEPT_LIVE.fetch_add(1, Ordering::Relaxed);
            live
        } else {
            pass
        }
    }

    /// Window `k`'s live words, by the pass's window ends (VB FP-L1 (2)).
    fn live_of_window(&self, done: &[String], ends: &[usize], k: usize) -> String {
        let a = k
            .checked_sub(1)
            .and_then(|i| ends.get(i))
            .copied()
            .unwrap_or(0);
        match ends.get(k) {
            Some(&b) => self.live_of_finals(done, a, b),
            None => String::new(),
        }
    }
}

/// The dictation session.
pub struct Session {
    env: Box<dyn Env>,
    llm: Arc<dyn Llm>,
    tx: Sender<Input>,
    state: State,
    piece: Option<Piece>,
    /// Bumped by every rewrite, mode lookup and cancel, so a stale worker's report is ignored.
    job: u64,
    cancel: Arc<AtomicBool>,
    hide_at: Option<Instant>,
    /// d204: the `job` whose overlay says "Stopping agent jobs…" while its Stop all runs.
    stopping: Option<u64>,
    /// d192: "Press Esc again to cancel" is up until then; a second Esc before it cancels.
    esc_until: Option<Instant>,
    /// d197: the pasted edit whose background learns the overlay waits for, by its job.
    learn_for: Option<u64>,
    /// d197: the overlay is up only for those learns (a plain paste would have hidden at once).
    learn_wait_only: bool,
    /// Worker threads that will still report to the input queue (see `reports_due`).
    reporting: Arc<AtomicUsize>,
    /// The last take's target, for a keybind pressed while Whisper's own window is in front
    /// (vb-hunt-d-H3).
    last_target: Option<Target>,
}

/// One worker thread counted in `Session::reports_due`: it stops counting when dropped, at the
/// worker's end, after its report (or when it gives up, or never started).
struct Due(Arc<AtomicUsize>);

impl Drop for Due {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Session {
    /// `tx` feeds this session's own input queue (worker threads report through it).
    pub fn new(env: Box<dyn Env>, llm: Arc<dyn Llm>, tx: Sender<Input>) -> Session {
        Session {
            env,
            llm,
            tx,
            state: State::Idle,
            piece: None,
            job: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            hide_at: None,
            stopping: None,
            esc_until: None,
            learn_for: None,
            learn_wait_only: false,
            reporting: Arc::new(AtomicUsize::new(0)),
            last_target: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// How many of this session's worker threads (the mode lookup, the final pass's wait, the
    /// rewrite, the segment finish) have not ended yet. Each sends its report before it stops
    /// counting, so at 0 every report is already on the queue: the tests wait for that instead of
    /// a quiet time a loaded machine can outlast (df-flowfake-quietgap-M1).
    pub fn reports_due(&self) -> usize {
        self.reporting.load(Ordering::SeqCst)
    }

    /// Counts a worker that will report, until the returned guard is dropped.
    fn report_due(&self) -> Due {
        self.reporting.fetch_add(1, Ordering::SeqCst);
        Due(self.reporting.clone())
    }

    /// When `poll` next has something to do (a notice's dwell ending, or d192's Esc ask).
    pub fn deadline(&self) -> Option<Instant> {
        let edit = self
            .piece
            .as_ref()
            .filter(|_| self.state == State::Rewriting)
            .and_then(|p| {
                let (offer, stop) = p.limit?;
                Some(if p.offer.is_some() { stop } else { offer })
            });
        [self.hide_at, self.esc_until, edit]
            .into_iter()
            .flatten()
            .min()
    }

    /// Time passing: ends a notice's dwell, and starts a rewrite that waited for the model.
    pub fn poll(&mut self) {
        // d192: no second Esc within ESC_AGAIN; the next Esc is a first one again.
        if self.esc_until.is_some_and(|at| self.env.now() >= at) {
            self.end_esc_ask();
        }
        if let Some(at) = self.hide_at {
            if self.env.now() >= at {
                self.hide_at = None;
                self.close();
            }
        }
        if self.state == State::Rewriting
            && self.piece.as_ref().is_some_and(|p| p.waiting_for_model)
            && self.env.llm_ready()
        {
            if let Some(p) = self.piece.as_mut() {
                p.waiting_for_model = false;
            }
            self.rewrite();
        }
        self.limit_edit();
        // The text model didn't start: say so, never "Loading" forever (VB F-M2).
        if self.state == State::Rewriting
            && self.piece.as_ref().is_some_and(|p| p.waiting_for_model)
        {
            if let Some(why) = self.env.llm_failed() {
                if let Some(p) = self.piece.as_mut() {
                    p.waiting_for_model = false;
                }
                self.fail(overlay_error(model_code(&why), &why));
            }
        }
        // Live words are off and speech came up after the take opened: its pass starts now (the
        // recording runs from the first frame, `Streamer::without_words`).
        if self.state == State::Dictating
            && self
                .piece
                .as_ref()
                .is_some_and(|p| !p.live && p.pass.is_none())
            && self.env.speech_ready()
        {
            let pass = self.env.begin_pass();
            if let Some(p) = self.piece.as_mut() {
                p.pass = pass;
            }
        }
        // The model came up while the user talks: the light edit can start now. Closed pass windows
        // decoded since the last Final go to its steps (decision 86 Q1).
        if self.state == State::Dictating {
            self.start_segments();
            self.feed_closed();
        }
        // Enter waited for a Final that didn't come in time: go on with the partial (VB r2-M1).
        if self.state == State::Dictating
            && self
                .piece
                .as_ref()
                .and_then(|p| p.final_due)
                .is_some_and(|due| self.env.now() >= due)
        {
            self.end_dictation();
        }
        // d198: the take ended before the user's words and mode loaded: go on once they have, or
        // when the wait is up (the defaults then).
        if self.state == State::Dictating
            && self
                .piece
                .as_ref()
                .and_then(|p| p.store_due)
                .is_some_and(|due| self.env.now() >= due || self.env.store_loaded())
        {
            self.end_take();
        }
        // Enter while speech was loading (VB r2-M3): once it is up, flush what was kept, give the
        // decode a moment, then take Enter again.
        if self.state == State::Dictating {
            if let Some(pending) = self.piece.as_ref().and_then(|p| p.enter_pending) {
                match pending {
                    None if self.env.speech_ready() => {
                        self.env.flush_speech();
                        let now = self.env.now();
                        if let Some(p) = self.piece.as_mut() {
                            p.enter_pending = Some(Some(now));
                        }
                    }
                    Some(at) if self.env.now() >= at + SPEECH_SETTLE => {
                        if let Some(p) = self.piece.as_mut() {
                            p.enter_pending = None;
                        }
                        self.end_dictation();
                    }
                    _ => {}
                }
            }
        }
        // Windows may drop the Enter hook (a busy CPU; Review Focus 1, VB H2): the overlay takes
        // the keys from then on, so Enter never reaches the app half-done.
        // Not while the draft is being edited (vb-hunt-d-H2): start_edit let go of the hook on
        // purpose and the overlay has the keyboard, as for a comment, so the hook is not dead.
        // Falling back here would make the edit's Enter copy to the clipboard instead of pasting,
        // and end_edit would not re-arm. end_edit re-arms (and arm() checks the hook) when the
        // edit is given up; an error card ends the edit (fail()).
        let hooked = matches!(
            self.state,
            State::Dictating | State::Context | State::Rewriting | State::Draft
        ) && self
            .piece
            .as_ref()
            .is_some_and(|p| !p.fallback && !p.editing);
        if hooked && !self.env.enter_alive() {
            log::warn!("dictation: the Enter hook stopped; the overlay takes the keys");
            self.fall_back();
        }
    }

    pub fn handle(&mut self, input: Input) {
        use State::*;
        match (self.state, input) {
            // The keybind: start, or cancel whatever is open. A notice gives way at once.
            (Idle | Notice, Input::Hotkey) => self.start(),
            (_, Input::Hotkey) | (_, Input::Cancel) => self.cancel_piece(),

            // The voice agent (t6-31): its key opens it; a second press sends the take (as Enter
            // does), or gives up the work-mode prompt. While a dictation is open it does nothing.
            (Idle | Notice, Input::AgentKey) => self.open(true),
            (Dictating, Input::AgentKey) if self.is_agent() => self.end_dictation(),
            (WorkPrompt, Input::AgentKey) if self.is_agent() => self.cancel_piece(),
            (_, Input::AgentKey) => {}
            // Esc cancels the take: nothing is sent.
            (Dictating, Input::Esc) if self.is_agent() => self.cancel_piece(),
            // d192: Esc cancels a plain take; a long one asks for a second Esc first.
            (Dictating | Rewriting | Draft, Input::Esc) => self.esc_take(),
            (Dictating | WorkPrompt | Failed, Input::StopAll) if self.is_agent() => {
                self.stop_all_agent()
            }
            // Retry after a failed send sends the same take again. With nothing heard (the mic
            // failed to start, or the take was silent) there is nothing to send: it listens again,
            // as a dictation's Retry does (vb-hunt-d-M2), instead of closing.
            (Failed, Input::Retry) if self.has_unread_recording() => self.retry_recorded(),
            (Failed, Input::Retry) if self.is_agent() => {
                if self.transcript().is_empty() {
                    self.begin();
                } else {
                    self.send_agent();
                }
            }

            (WorkPrompt, Input::WorkAnswer(yes)) => {
                if yes {
                    self.begin();
                } else {
                    self.env.hide();
                    self.reset();
                }
            }
            (WorkPrompt, Input::WorkMode(WmState::Loading | WmState::On)) => self.begin(),
            (Idle | Notice | WorkPrompt, Input::WorkMode(_)) => {}
            // Work mode turned off under an open session: nothing is inserted.
            (_, Input::WorkMode(WmState::Off)) => self.cancel_piece(),

            (Dictating, Input::Speech(ev)) => self.speech_dictating(ev),
            (Context, Input::Speech(ev)) => self.speech_context(ev),
            (Commenting, Input::Speech(ev)) => self.speech_comment(ev),

            // With the overlay focused (a fallback), its Enter comes as Accept.
            (Context, Input::Enter | Input::Accept) => self.confirm_context(),
            (Context, Input::Esc) => self.keep_context_as_words(),
            (Dictating, Input::Enter | Input::Accept) => self.end_dictation(),
            (Rewriting, Input::Enter | Input::Accept) => self.take_offer(),
            (_, Input::OfferDrawn) => {
                let now = self.env.now();
                if let Some(o) = self.piece.as_mut().and_then(|p| p.offer.as_mut()) {
                    o.drawn.get_or_insert(now);
                }
            }
            // A draft that just replaced the offer has the offer's guard.
            (Draft, Input::Enter | Input::Accept) if !self.guard_passed() => {}
            (Draft, Input::Enter | Input::Accept) => {
                let text = self.piece.as_ref().and_then(|p| p.draft.clone());
                if let Some(text) = text {
                    self.insert(&text);
                }
            }
            (Draft, Input::AcceptEdited(text)) => self.accept_edited(text),
            (Draft, Input::StartEdit) => self.start_edit(),
            (Draft, Input::EndEdit) => self.end_edit(),
            // The hook is off while commenting (VB H3): the overlay has focus, takes Enter itself
            // and sends its box (typed, or filled by CommentText) as SubmitComment.
            (Commenting, Input::SubmitComment(text)) => self.submit_comment(text),
            (Commenting, Input::EndComment | Input::Esc) => self.end_comment(),
            (Draft, Input::StartComment) => self.start_comment(),

            (Dictating | Rewriting | Draft | Commenting | Failed, Input::AcceptPlain) => {
                self.plain_words(After::Plain)
            }
            (Rewriting | Draft | Failed, Input::UseMyWords) => self.plain_words(After::Tidy),
            // Retry: a failure before Enter (the mic) starts listening again; after, rewrites again.
            // A failure let go of the hook and the hold (VB H1); Retry takes them back.
            (Failed, Input::Retry) if self.piece.is_none() => self.close(),
            (Failed, Input::Retry) => {
                if self.transcript().is_empty() {
                    self.begin();
                } else {
                    self.env.hold_work(true);
                    self.arm();
                    self.rewrite();
                }
            }

            // A notice replaces the overlay: the transcript (if any) is kept for the plain words.
            (_, Input::Notice(e)) => self.fail(e),
            (Failed, Input::DismissNotice) => self.cancel_piece(),

            (Rewriting, Input::Draft { job, ev }) if job == self.job => self.draft_event(ev),
            (
                Rewriting,
                Input::Pass {
                    job,
                    parts,
                    trouble,
                },
            ) if job == self.job => self.pass_text(parts, trouble),
            (_, Input::ContextMode { job, mode }) if job == self.job => self.context_mode(mode),
            // d204 (3): only the Stopping overlay that asked takes the result; a newer one (a
            // dictation, another agent take) never sees it.
            (Notice, Input::AgentStopped { job, stopped })
                if job == self.job && self.stopping == Some(job) =>
            {
                self.agent_stopped(stopped)
            }
            (Notice, Input::Learned { job, taught, ask }) => self.learned(job, taught, ask),
            _ => {}
        }
    }

    /// The keybind with nothing open: capture the target, then dictate (or ask for work mode).
    fn start(&mut self) {
        self.open(false);
    }

    /// Whether the open piece is a voice-agent take (t6-31).
    fn is_agent(&self) -> bool {
        self.piece.as_ref().is_some_and(|p| p.agent)
    }

    /// Opens a piece: a dictation, or (`agent`) a voice-agent take, which has no mode to look up.
    fn open(&mut self, agent: bool) {
        self.hide_at = None;
        self.cancel = Arc::new(AtomicBool::new(false));
        let mut target = self.env.capture();
        // vb-hunt-d-H3: the overlay (if Windows left it in front) is never a take's target; the app
        // the last take went to is. Only the overlay (vb-dH3-M1): Whisper's other windows (the
        // meeting notepad, the Words field, the agent input) are targets like any app's.
        if self
            .env
            .overlay_hwnd()
            .is_some_and(|h| h != 0 && h == target.hwnd)
        {
            target = self.last_target.clone().unwrap_or(target);
        }
        self.last_target = Some(target.clone());
        let mode = if agent {
            AGENT_FEATURE.to_string()
        } else {
            self.env.mode_for(&target)
        };
        let lexicon = self.env.words();
        let numbers = !agent && self.env.write_numbers();
        let live = self.env.live_words();
        self.piece = Some(Piece {
            lexicon,
            editing: false,
            waiting_since: None,
            limit: None,
            offer: None,
            agent,
            fallback: false,
            mode,
            numbers,
            words: Words::default(),
            context: Words::default(),
            confirmed: Vec::new(),
            shown: String::new(),
            draft: None,
            comment: Words::default(),
            kind: Kind::Basic,
            mode_pending: false,
            waiting_for_model: false,
            segments: None,
            finishing: None,
            enter_pending: None,
            final_due: None,
            enter_mark: None,
            store_due: None,
            store_read: false,
            overlay_focused: false,
            click_asked: false,
            pass: None,
            awaiting: None,
            heard: None,
            stepped: false,
            windowed: false,
            fed: Vec::new(),
            fed_until: 0,
            final_live: Vec::new(),
            window_ends: Vec::new(),
            guard: (0, 0),
            listen_from: None,
            listen_to: None,
            live,
            then: if agent { After::Agent } else { After::Rewrite },
            kept: None,
            closer: None,
            target,
        });
        if self.env.work() == WmState::Off {
            self.state = State::WorkPrompt;
            let _ = self.env.show(Placement::Centered, None);
            self.env
                .request_work(if agent { AGENT_FEATURE } else { FEATURE });
        } else {
            self.begin();
        }
    }

    /// Work mode is on (or loading): show the overlay over the target and listen.
    fn begin(&mut self) {
        let Some(p) = self.piece.as_ref() else {
            return self.reset();
        };
        let (placement, rect) = place(&p.target);
        let mode = p.mode.clone();
        self.env.hold_work(true);
        self.state = State::Dictating;
        if let Err(e) = self.env.show(placement, rect) {
            return self.fail_plain(format!("the overlay did not open: {e:#}"));
        }
        self.env.emit(OverlayEvent::Show { placement, rect });
        let agent = self.is_agent();
        if agent {
            // The voice agent (t6-31): its own look; the overlay names the keys it takes.
            self.env.emit(OverlayEvent::AgentStart);
        } else {
            self.env.emit(OverlayEvent::Mode { label: mode });
        }
        self.arm();
        if agent && self.piece.as_ref().is_some_and(|p| !p.fallback) {
            // Esc cancels the take; Shift+Esc stops all agent jobs.
            self.env.set_esc(true);
            self.env.set_stop(true);
        }
        // Before the mic starts, so the recording holds the first word. A voice-agent take has no
        // rewrite, so no pass, unless its words can come from nowhere else.
        if !agent || !self.has_live_words() {
            let pass = self.env.begin_pass();
            if let Some(p) = self.piece.as_mut() {
                p.windowed = pass.as_ref().is_some_and(|x| x.windowed());
                p.fed.clear();
                p.pass = pass;
            }
        }
        self.env.for_agent(agent);
        if let Err(e) = self.env.listen(true) {
            let code = mic_code(&e);
            // The overlay card is all the user sees, so the log keeps the reason (#16): the error
            // and its code only, never audio or what was said.
            log::warn!("dictation: the mic did not start ({code}): {e:#}");
            return self.fail(overlay_error(code, &format!("{e:#}")));
        }
        // d192: the take's length runs from here to Enter.
        let now = self.env.now();
        if let Some(p) = self.piece.as_mut() {
            p.listen_from = Some(now);
            p.listen_to = None;
        }
        // A take goes to the agent as said: no rewrite to warm up or run while talking.
        if !agent {
            self.prefill();
            self.start_segments();
        }
    }

    /// Arms the Enter hook for the open piece. An elevated target, or a hook that won't arm or is
    /// already dead, falls back: no hook, and the overlay takes focus so its keys drive the session.
    fn arm(&mut self) {
        let Some(elevated) = self.piece.as_ref().map(|p| p.target.elevated) else {
            return;
        };
        let armed = !elevated && self.env.arm_enter() && self.env.enter_alive();
        if armed {
            // A click asked for while the hook was off is not needed any more: Enter works again
            // (t6-vf-183: Windows refused the foreground for a comment, the comment ended anyway).
            let (was_fallback, asked) = self.piece.as_mut().map_or((false, false), |p| {
                (
                    std::mem::take(&mut p.fallback),
                    std::mem::take(&mut p.click_asked),
                )
            });
            self.env.set_focusable(false);
            // The overlay keeps its click prompt only while the hook is off (t6-vf-185).
            if was_fallback {
                self.env.emit(OverlayEvent::Fallback { on: false });
            }
            if asked {
                self.env.emit(OverlayEvent::NoClickNeeded);
            }
            // d192: while the hook is armed, Esc cancels the take (the agent's too).
            self.env.set_esc(true);
        } else {
            self.fall_back();
        }
    }

    /// No hook from here on: the overlay has focus and sends Accept (Enter) and Cancel (Esc).
    fn fall_back(&mut self) {
        if let Some(p) = self.piece.as_mut() {
            p.fallback = true;
        }
        // Told each time (t6-vf-185): a Retry that can't arm comes after the failure card's Show,
        // which resets the overlay. A hook that died is found once: `poll` skips a fallback piece.
        self.env.emit(OverlayEvent::Fallback { on: true });
        // The overlay has the keyboard from here: its own Esc calls overlay_esc, which sends
        // Input::Esc, so d192's guard holds without the hook (vb-d192-M1).
        self.end_esc_ask();
        self.env.set_esc(false);
        self.env.set_stop(false);
        self.env.disarm_enter();
        self.env.set_focusable(true);
        self.take_focus();
    }

    /// The overlay asks for the keyboard; when Windows says no, the user is asked to click it.
    fn take_focus(&mut self) {
        if let Some(p) = self.piece.as_mut() {
            p.overlay_focused = true;
        }
        if !self.env.focus_overlay() {
            if let Some(p) = self.piece.as_mut() {
                p.click_asked = true;
            }
            self.env.emit(OverlayEvent::NeedsClick);
        }
    }

    fn speech_dictating(&mut self, ev: SpeechEvent) {
        let Some(p) = self.piece.as_mut() else { return };
        match ev {
            // d272 LP-2: the preview shows numbers as digits too (display only: this text never reaches
            // the stored or pasted words, which come from the Finals). A partial that stops mid-number
            // keeps what was heard until the next token completes it (the helper's own rules).
            SpeechEvent::Partial { text } => {
                p.words.partial = numbered(p.numbers, replace(&text, &p.lexicon).text)
            }
            SpeechEvent::Final {
                text,
                start_ms,
                end_ms,
            } => {
                if let Some(pass) = p.pass.as_mut() {
                    pass.on_final(start_ms, end_ms);
                }
                let fixed = replace(&text, &p.lexicon);
                if !fixed.used.is_empty() {
                    self.env.words_used(&fixed.used);
                }
                let text = numbered(p.numbers, fixed.text);
                // A windowed pass feeds the steps its own closed windows instead (decision 86 Q1).
                if !p.windowed || p.pass.is_none() {
                    if let Some(seg) = &p.segments {
                        seg.push(&text);
                    }
                }
                let from = p.words.done.len();
                p.words.partial = text;
                p.words.finish(p.numbers);
                if p.pass.is_some() {
                    p.final_live.push((from, p.words.done.len()));
                }
                if p.final_due.is_some() && p.enter_mark.is_none() {
                    // The Final Enter was waiting for.
                    return self.end_dictation();
                }
            }
            // "Hey whisper" context is for dictation; a voice-agent take has none.
            SpeechEvent::Wake { .. } | SpeechEvent::WakeCancelled if p.agent => return,
            SpeechEvent::Wake { .. } => {
                // The wake's segment holds dictation, the phrase and the context with no Final of
                // its own for the dictation part: the pass can't cut it, so the live words stand.
                let fed = Self::drop_pass(p);
                if let Some(seg) = &p.segments {
                    if !p.words.partial.trim().is_empty() {
                        seg.push(&p.words.partial);
                    }
                }
                p.words.finish(p.numbers);
                p.context = Words::default();
                self.state = State::Context;
                // Esc keeps the words in the context state, so d192's ask ends.
                self.end_esc_ask();
                self.env.set_esc(true);
                self.env.emit(OverlayEvent::ContextStart);
                if fed {
                    self.restart_steps();
                }
                return;
            }
            // Everything said before Enter is decoded (another take's answer is not this one's).
            SpeechEvent::Mark { id } => {
                if p.final_due.is_none() || p.enter_mark != Some(id) {
                    return;
                }
                if p.words.partial.trim().is_empty() {
                    return self.end_dictation();
                }
                // Its words are all here but still open: their Final gets its usual short wait.
                p.enter_mark = None;
                p.final_due = Some(self.env.now() + FINAL_WAIT);
                return;
            }
            SpeechEvent::WakeCancelled => return,
        }
        let live = if p.agent {
            OverlayEvent::AgentText {
                text: p.words.text(),
            }
        } else {
            OverlayEvent::Live {
                done: join(&p.words.done.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
                partial: p.words.partial.clone(),
            }
        };
        self.env.emit(live);
        self.feed_closed();
    }

    /// Decision 86 Q1: a windowed pass's closed windows, as they are decoded, go to the light
    /// edit's steps (fixed with the user's words) in place of the live words for that span.
    fn feed_closed(&mut self) {
        let Some(p) = self.piece.as_mut() else { return };
        if !p.windowed {
            return;
        }
        let Some(pass) = p.pass.as_mut() else { return };
        let closed = pass.take_closed();
        let ends = if closed.is_empty() {
            Vec::new()
        } else {
            pass.window_ends()
        };
        for text in closed {
            // VB FP-L1: a window that heard far fewer words than live keeps its live words.
            let fixed = numbered(p.numbers, replace(&text, &p.lexicon).text);
            let k = p.fed.len();
            let fixed = p.pick_window(fixed, &ends, k);
            if let Some(seg) = &p.segments {
                if !fixed.trim().is_empty() {
                    seg.push(&fixed);
                }
            }
            p.fed.push(fixed);
        }
    }

    /// Gives the pass up (the live words stand). True when it had fed the steps, which then must
    /// start again on the live words (`restart_steps`).
    fn drop_pass(p: &mut Piece) -> bool {
        p.pass = None;
        let fed = p.windowed && !p.fed.is_empty();
        p.windowed = false;
        p.fed.clear();
        p.fed_until = 0;
        p.final_live.clear();
        p.window_ends.clear();
        p.guard = (0, 0);
        fed
    }

    /// The steps had the pass's words: they start again on the live words heard so far.
    fn restart_steps(&mut self) {
        self.drop_segments();
        self.start_segments();
    }

    fn speech_context(&mut self, ev: SpeechEvent) {
        let Some(p) = self.piece.as_mut() else { return };
        match ev {
            SpeechEvent::Partial { text } => p.context.partial = text,
            SpeechEvent::Final { text, .. } => {
                p.context.partial = text;
                p.context.finish(false);
            }
            // The phrase was not a wake after all: its words go back to the dictation.
            SpeechEvent::WakeCancelled => return self.keep_context_as_words(),
            // A mark only ends Enter's wait (`speech_dictating`).
            SpeechEvent::Wake { .. } | SpeechEvent::Mark { .. } => return,
        }
        let text = p.context.text();
        self.env.emit(OverlayEvent::Context { text });
    }

    fn speech_comment(&mut self, ev: SpeechEvent) {
        let Some(p) = self.piece.as_mut() else { return };
        match ev {
            SpeechEvent::Partial { text } => p.comment.partial = text,
            SpeechEvent::Final { text, .. } => {
                p.comment.partial = text;
                p.comment.finish(false);
            }
            SpeechEvent::Wake { .. } | SpeechEvent::WakeCancelled | SpeechEvent::Mark { .. } => {
                return
            }
        }
        let text = p.comment.text();
        self.env.emit(OverlayEvent::CommentText { text });
    }

    /// Enter in the context state: the context applies to the whole piece, and may name the mode.
    fn confirm_context(&mut self) {
        // d192: back in the take, Esc cancels it (unless the overlay has the keys).
        let hooked = self.hooked();
        self.env.set_esc(hooked);
        self.env.set_stop(false);
        self.state = State::Dictating;
        let Some(p) = self.piece.as_mut() else { return };
        let text = p.context.text();
        p.context = Words::default();
        if !text.is_empty() {
            p.confirmed.push(text.clone());
            p.mode_pending = true;
        }
        self.env.emit(OverlayEvent::ContextConfirmed);
        if text.is_empty() {
            return;
        }
        // The worker's prompt holds the context: start it again with it now, so an Enter before
        // the mode lookup answers still finishes with the context (VB 18b H1b).
        self.drop_segments();
        self.start_segments();
        // The mode the context names, off this thread (the model may take a while).
        self.job += 1;
        let job = self.job;
        let known = self.env.known_modes();
        let llm = self.llm.clone();
        let tx = self.tx.clone();
        let context = self.context().unwrap_or_default();
        let due = self.report_due();
        spawn("dictation-mode", move || {
            let _due = due;
            let mode = whisper_ai::learn::mode_from_context(llm.as_ref(), &context, &known)
                .map_err(|e| log::warn!("dictation: mode from context: {e:#}"))
                .ok();
            let _ = tx.send(Input::ContextMode { job, mode });
        });
    }

    fn context_mode(&mut self, mode: Option<String>) {
        let Some(p) = self.piece.as_mut() else { return };
        p.mode_pending = false;
        let changed = match mode.filter(|m| !m.trim().is_empty() && *m != p.mode) {
            Some(mode) => {
                p.mode = mode.clone();
                self.env.ensure_mode(&mode);
                self.env.emit(OverlayEvent::Mode { label: mode });
                true
            }
            None => false,
        };
        // The worker's prompt holds the mode: a new one starts it again, or drops it when the mode
        // isn't light, so a styled mode never finishes on the keybind-time worker (VB 18b H1b).
        if changed {
            self.drop_segments();
            self.start_segments();
        }
        if self.state == State::Rewriting {
            self.rewrite();
        } else {
            self.prefill();
        }
    }

    /// Esc (or a cancelled wake) in the context state: the words are dictation after all.
    fn keep_context_as_words(&mut self) {
        // d192: back in the take, Esc cancels it (unless the overlay has the keys).
        let hooked = self.hooked();
        self.env.set_esc(hooked);
        self.env.set_stop(false);
        self.state = State::Dictating;
        let Some(p) = self.piece.as_mut() else { return };
        let text = p.context.text();
        p.context = Words::default();
        if !text.is_empty() {
            if let Some(seg) = &p.segments {
                seg.push(&text);
            }
            p.words.done.push(text);
        }
        let live = OverlayEvent::Live {
            done: join(&p.words.done.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
            partial: p.words.partial.clone(),
        };
        self.env.emit(OverlayEvent::ContextCancelled);
        self.env.emit(live);
    }

    /// Enter while dictating: rewrite what was said (or say the model is loading).
    fn end_dictation(&mut self) {
        // d192: Enter ends an Esc ask, and the take's length stops here.
        self.end_esc_ask();
        let now = self.env.now();
        if let Some(p) = self.piece.as_mut().filter(|p| p.listen_to.is_none()) {
            p.listen_to = Some(now);
        }
        if !self.has_live_words() {
            return self.end_recorded();
        }
        // The segment under way ends now (VB F-M4), and the last words get a short wait, so none is
        // lost (VB r2-M1): until the speech thread has decoded what was said before Enter, or, when
        // nothing can answer that, until the Final of the words still unfinished. poll() goes on
        // when it's due.
        if self.piece.as_ref().is_some_and(|p| p.final_due.is_none()) {
            let mark = self.env.flush_speech();
            let unfinished = self
                .piece
                .as_ref()
                .is_some_and(|p| !p.words.partial.trim().is_empty());
            if unfinished || mark.is_some() {
                let wait = if mark.is_some() {
                    HEARD_WAIT
                } else {
                    FINAL_WAIT
                };
                let due = self.env.now() + wait;
                if let Some(p) = self.piece.as_mut() {
                    p.final_due = Some(due);
                    p.enter_mark = mark;
                }
                return;
            }
        }
        if let Some(p) = self.piece.as_mut() {
            p.final_due = None;
            p.enter_mark = None;
        }
        let Some(p) = self.piece.as_mut() else { return };
        if !p.words.partial.trim().is_empty() && p.pass.is_some() {
            // Words whose Final never came have no extent the pass could cut: the live words stand,
            // and steps that had the pass's words start again on them.
            if Self::drop_pass(p) {
                self.restart_steps();
            }
        }
        let Some(p) = self.piece.as_mut() else { return };
        if let Some(seg) = &p.segments {
            if !p.words.partial.trim().is_empty() {
                seg.push(&p.words.partial);
            }
        }
        p.words.finish(p.numbers);
        if p.words.text().is_empty() {
            if !self.env.speech_ready() {
                // Speech is still loading: what was said is kept and decoded first (VB r2-M3).
                if let Some(p) = self.piece.as_mut() {
                    p.enter_pending = Some(None);
                }
                self.env.emit(OverlayEvent::Loading);
                return;
            }
            // A take of nothing but exact zeros (a second or more) is a muted mic, or a privacy
            // denial that feeds silence (d150 fix 2): say so, instead of closing with nothing.
            if self.env.mic_silent() {
                return self.fail_silent();
            }
            // Nothing was said: close, inserting nothing.
            return self.cancel_piece();
        }
        self.end_take();
    }

    fn fail_silent(&mut self) {
        let card = crate::notices::overlay_event(&crate::notices::Notice::new(
            crate::notices::NoticeCode::MicrophoneSilent,
            crate::notices::NoticeSource::Dictation,
        ));
        log::warn!("dictation: the whole take was exact digital silence (mic_silent)");
        self.fail(card)
    }

    fn has_live_words(&self) -> bool {
        self.piece.as_ref().is_none_or(|p| p.live)
    }

    /// Enter on a take with no live words: the recording goes to the final pass whole.
    fn end_recorded(&mut self) {
        if !self.env.speech_ready() {
            // As VB r2-M3: what was said is kept, and Enter is taken again once speech is up.
            if let Some(p) = self.piece.as_mut() {
                p.enter_pending = Some(None);
            }
            self.env.emit(OverlayEvent::Loading);
            return;
        }
        if self.env.mic_silent() {
            return self.fail_silent();
        }
        if self.piece.as_ref().is_some_and(|p| p.pass.is_none()) {
            return self.fail_plain(NO_FINAL_SPEECH.into());
        }
        self.end_take();
    }

    /// Whether the card up is for a take whose words never came: its recording is kept.
    fn has_unread_recording(&self) -> bool {
        self.piece
            .as_ref()
            .is_some_and(|p| !p.live && p.kept.is_some() && p.words.text().is_empty())
    }

    /// Retry on a take whose words never came: the same recording again, through the final speech
    /// chosen now.
    fn retry_recorded(&mut self) {
        let Some(kept) = self.piece.as_ref().and_then(|p| p.kept.clone()) else {
            return;
        };
        let Some(pass) = self.env.begin_pass_on(kept) else {
            return self.fail_plain(NO_FINAL_SPEECH.into());
        };
        let mut then = After::Rewrite;
        if let Some(p) = self.piece.as_mut() {
            p.pass = Some(pass);
            then = p.then;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.env.hold_work(true);
        self.arm();
        self.start_pass(then);
    }

    /// The take is over and something was said: its words and mode are read now (d198), then it
    /// goes to the agent or to the rewrite.
    fn end_take(&mut self) {
        if !self.settle_store() {
            return;
        }
        let Some(p) = self.piece.as_mut() else { return };
        if p.agent && p.live {
            return self.send_agent();
        }
        let then = p.then;
        p.kind = if p.mode == "basic" {
            Kind::Basic
        } else {
            Kind::Mode
        };
        self.state = State::Rewriting;
        if self.start_pass(then) {
            return;
        }
        self.rewrite();
    }

    /// d198: the user's words and mode are read when the take ends, not when it starts. Before
    /// their first load (a cold start) this waits up to [`STORE_WAIT`] (poll() comes back here when
    /// they load or the wait is up); past that the defaults stand and the app is told. Recording
    /// never waited: the take opened with whatever was loaded then. False while it waits.
    fn settle_store(&mut self) -> bool {
        let Some(p) = self.piece.as_ref() else {
            return false;
        };
        if p.store_read {
            return true;
        }
        let due = p.store_due;
        if !self.env.store_loaded() {
            let now = self.env.now();
            match due {
                None => {
                    if let Some(p) = self.piece.as_mut() {
                        p.store_due = Some(now + STORE_WAIT);
                    }
                    self.env.emit(OverlayEvent::Loading);
                    return false;
                }
                Some(due) if now < due => return false,
                Some(_) => {
                    if let Some(p) = self.piece.as_mut() {
                        p.store_due = None;
                        p.store_read = true;
                    }
                    self.env.store_not_loaded();
                    return true;
                }
            }
        }
        if let Some(p) = self.piece.as_mut() {
            p.store_due = None;
            p.store_read = true;
        }
        self.reread_store();
        true
    }

    /// d198: the take's words and mode as they are now. What was heard is fixed again with the
    /// words read now (each new fix counted), a different mode is shown, and the light edit starts
    /// again on the new words or mode. A take that opened with them loaded finds nothing changed,
    /// unless the user changed them while talking. A mode named by spoken context ("hey whisper")
    /// stands: the user chose it, so the app's table isn't read again over it.
    fn reread_store(&mut self) {
        let Some(p) = self.piece.as_ref() else { return };
        let target = (!p.agent && p.confirmed.is_empty()).then(|| p.target.clone());
        let mode = target.map(|t| self.env.mode_for(&t));
        let lexicon = self.env.words();
        let Some(p) = self.piece.as_mut() else { return };
        let mut used = Vec::new();
        let mut changed = false;
        if p.lexicon != lexicon {
            for seg in p.words.done.iter_mut() {
                let fixed = replace(seg.as_str(), &lexicon);
                used.extend(fixed.used);
                *seg = numbered(p.numbers, fixed.text);
            }
            // The closed pass windows fed to the steps cover the same words: fixed, not counted.
            for seg in p.fed.iter_mut() {
                *seg = numbered(p.numbers, replace(seg.as_str(), &lexicon).text);
            }
            p.lexicon = lexicon;
            changed = true;
        }
        let new_mode = mode.filter(|m| *m != p.mode);
        if let Some(m) = &new_mode {
            p.mode = m.clone();
            changed = true;
        }
        if !used.is_empty() {
            self.env.words_used(&used);
        }
        if let Some(label) = new_mode {
            self.env.emit(OverlayEvent::Mode { label });
        }
        if changed {
            self.restart_steps();
        }
    }

    /// Waits for the final pass's text off this thread (decision 78 h), when a pass covers every
    /// word heard; `after` follows its answer. Cancel still works, and a late answer is stale by
    /// then (the job moved on). False when there is no pass to wait for.
    fn start_pass(&mut self, after: After) -> bool {
        let words = self.transcript().split_whitespace().count();
        let live = self.has_live_words();
        let budget = if live {
            self.env.pass_budget().at(words)
        } else {
            RECORDED_WAIT
        };
        let Some(p) = self.piece.as_mut() else {
            return false;
        };
        if p.mode_pending || !p.words.partial.trim().is_empty() {
            // A mode still being looked up, or words with no Final yet: the live words stand.
            if Self::drop_pass(p) {
                self.restart_steps();
            }
            return false;
        }
        // The windows closed since the last Final go to the steps before the wait.
        self.feed_closed();
        let Some(p) = self.piece.as_mut() else {
            return false;
        };
        let Some(mut pass) = p.pass.take() else {
            return false;
        };
        // Whatever was not decoded while the user spoke starts now.
        pass.at_enter();
        // What the fed windows cover, for a late answer to keep them (fix (c)).
        p.fed_until = pass.taken_until();
        // Each window's Finals, for an empty window to keep its live words (VB FP-L1 (2)).
        p.window_ends = pass.window_ends();
        p.awaiting = Some(after);
        p.closer = pass.closer();
        if !live {
            p.kept = pass.recording();
            // The recording is over: with no live words, nothing said from here on is used.
            let _ = self.env.listen(false);
            self.env.emit(OverlayEvent::Loading);
        }
        self.state = State::Rewriting;
        self.job += 1;
        let (job, tx) = (self.job, self.tx.clone());
        let due = self.report_due();
        spawn("dictation-final-pass", move || {
            let _due = due;
            // A ceiling: `parts` returns the moment the last window's text is ready (decision 88).
            let t = Instant::now();
            let parts = pass.parts(budget);
            let waited = t.elapsed().as_millis();
            let total = PASS_WAITS.fetch_add(1, Ordering::Relaxed) + 1;
            let fallbacks = if parts.is_none() {
                PASS_FALLBACKS.fetch_add(1, Ordering::Relaxed) + 1
            } else {
                PASS_FALLBACKS.load(Ordering::Relaxed)
            };
            // Counts and ms only, never words (decision 88).
            log::info!(
                "dictation: final pass waited {waited} ms of {} ms, {}; fallbacks {fallbacks} of {total}",
                budget.as_millis(),
                if parts.is_some() { "used" } else { "fell back" }
            );
            let trouble = match &parts {
                Some(_) => None,
                None => pass.trouble(),
            };
            // Its recording stops before the session hears back (VB L2).
            drop(pass);
            let _ = tx.send(Input::Pass {
                job,
                parts,
                trouble,
            });
        });
        true
    }

    /// The plain words (`After::Plain`) or "Use my words" (`After::Tidy`): with a pass answering,
    /// they wait for it within the same budget (decision 86 Q3), so they get its words too.
    fn plain_words(&mut self, after: After) {
        if let Some(p) = self.piece.as_mut().filter(|p| p.awaiting.is_some()) {
            p.awaiting = Some(after);
            return;
        }
        // Still dictating: the same wait, unless words are unfinished (start_pass checks).
        if self.state == State::Dictating {
            if self.has_live_words() {
                if self.start_pass(after) {
                    return;
                }
            } else {
                // The words come from the recording, as at Enter.
                if let Some(p) = self.piece.as_mut() {
                    p.then = after;
                }
                return self.end_dictation();
            }
        }
        if self.state == State::Failed && self.has_unread_recording() {
            if let Some(p) = self.piece.as_mut() {
                p.then = after;
            }
            return self.retry_recorded();
        }
        self.insert_plain(after);
    }

    fn insert_plain(&mut self, after: After) {
        let text = match after {
            After::Tidy => rewrite::tidy(&self.transcript()),
            After::Plain | After::Rewrite | After::Agent => self.transcript(),
        };
        self.stop_job();
        if text.trim().is_empty() {
            self.cancel_piece();
        } else {
            self.insert(&text);
        }
    }

    /// The final pass answered: its words (fixed with the user's words, as the live ones were)
    /// replace the live words, then what was waiting goes on: the rewrite, or the plain words.
    fn pass_text(&mut self, parts: Option<Vec<String>>, trouble: Option<String>) {
        // With no live words, a pass that heard none has nothing to hand on either.
        let parts =
            parts.filter(|ps| self.has_live_words() || ps.iter().any(|t| !t.trim().is_empty()));
        if parts.is_none() && !self.has_live_words() {
            return match trouble {
                // Nothing to fall back on: the recording is kept for Retry, and nothing else is
                // tried in its place.
                Some(why) => self.fail_plain(format!("Your words couldn't be written down: {why}")),
                // No one spoke: close, inserting nothing.
                None => self.cancel_piece(),
            };
        }
        if parts.is_some() || trouble.is_some() {
            self.env.final_speech_result(trouble.as_deref());
        }
        let mut used = Vec::new();
        let mut after = After::Rewrite;
        // Whether the steps must go: they hold words the draft won't be made of.
        let mut drop_steps = false;
        if let Some(p) = self.piece.as_mut() {
            after = p.awaiting.take().unwrap_or(After::Rewrite);
            match parts.filter(|ps| ps.iter().any(|t| !t.trim().is_empty())) {
                Some(parts) => {
                    let ends = std::mem::take(&mut p.window_ends);
                    // VB FP-L1: a window that heard far fewer words than live keeps its live words
                    // (the closed ones were fed so already).
                    let mut fixed: Vec<String> = Vec::with_capacity(parts.len());
                    for (k, t) in parts.iter().enumerate() {
                        let t = match p.fed.get(k) {
                            Some(fed) => fed.clone(),
                            None => {
                                let words = replace(t, &p.lexicon);
                                if !p.live {
                                    // With live words, their own fixes were counted.
                                    used.extend(words.used);
                                }
                                let pass = numbered(p.numbers, words.text);
                                p.pick_window(pass, &ends, k)
                            }
                        };
                        fixed.push(t);
                    }
                    log::info!(
                        "dictation: final pass windows kept live {} of {}",
                        p.guard.1,
                        p.guard.0
                    );
                    if p.windowed && p.segments.is_some() {
                        // Decision 86 Q1, long windows: the steps already have the closed windows'
                        // words; the rest (the open window) goes to them now, and they finish the
                        // draft with one last step.
                        if let Some(seg) = &p.segments {
                            for t in fixed.iter().skip(p.fed.len()) {
                                if !t.trim().is_empty() {
                                    seg.push(t);
                                }
                            }
                        }
                    } else {
                        // Whole (or no steps): they ran on the live words; one light call on the
                        // pass's words instead (decision 86 Q1).
                        drop_steps = true;
                    }
                    let text = join(&fixed.iter().map(|s| s.as_str()).collect::<Vec<_>>());
                    log::info!(
                        "dictation: the final pass's words are used ({} words; live {})",
                        text.split_whitespace().count(),
                        p.words.text().split_whitespace().count()
                    );
                    let live = std::mem::replace(
                        &mut p.words,
                        Words {
                            done: vec![text],
                            partial: String::new(),
                        },
                    );
                    p.heard = Some(live.done);
                }
                None if p.windowed && !p.fed.is_empty() => {
                    // Fix (c): the closed windows' pass words are decoded and already in the
                    // steps; only the rest falls back to the live words. The steps keep going
                    // with the live tail, instead of one whole call on the live words.
                    let live = std::mem::take(&mut p.words);
                    // The live words after the last Final the closed windows cover (VB FP-L1).
                    let from = match p.fed_until {
                        0 => 0,
                        n => p
                            .final_live
                            .get(n - 1)
                            .or(p.final_live.last())
                            .map(|&(_, end)| end)
                            .unwrap_or(0),
                    };
                    let tail: Vec<String> = live
                        .done
                        .iter()
                        .skip(from.min(live.done.len()))
                        .cloned()
                        .collect();
                    log::info!(
                        "dictation: final pass late; {} closed window(s) kept (kept live {} of {}), live words for the rest ({} Finals)",
                        p.fed.len(),
                        p.guard.1,
                        p.guard.0,
                        tail.len()
                    );
                    if let Some(seg) = &p.segments {
                        for t in tail.iter().filter(|t| !t.trim().is_empty()) {
                            seg.push(t);
                        }
                    }
                    let mut done: Vec<String> = p
                        .fed
                        .iter()
                        .filter(|t| !t.trim().is_empty())
                        .cloned()
                        .collect();
                    done.extend(tail);
                    p.words = Words {
                        done,
                        partial: String::new(),
                    };
                    p.heard = Some(live.done);
                }
                None => {
                    log::info!("dictation: no final-pass words in time; the live words stand")
                }
            }
        }
        if !used.is_empty() {
            self.env.words_used(&used);
        }
        match after {
            After::Rewrite => {}
            After::Agent => return self.send_agent(),
            After::Plain | After::Tidy => return self.insert_plain(after),
        }
        if drop_steps {
            self.drop_segments();
        }
        self.rewrite();
    }

    fn guard_passed(&mut self) -> bool {
        let now = self.env.now();
        self.piece
            .as_ref()
            .and_then(|p| p.offer.as_ref())
            .is_none_or(|o| o.counts(now))
    }

    /// Enter or the button while the edit still runs: the offered words go in, if drawn long enough.
    fn take_offer(&mut self) {
        if !self.guard_passed() {
            return;
        }
        let Some(text) = self
            .piece
            .as_ref()
            .and_then(|p| p.offer.as_ref())
            .map(|o| o.text.clone())
        else {
            return;
        };
        self.stop_job();
        self.insert(&text);
    }

    /// Sets when the edit under way is offered around and stopped. Only the light edit and a
    /// comment's redraft have the limit (not a mode's restyle, nor the voice agent).
    fn set_limit(&mut self) {
        let budget = self.env.pass_budget();
        let limited = self.light()
            || self
                .piece
                .as_ref()
                .is_some_and(|p| matches!(p.kind, Kind::Comment { .. }));
        let words = match self.piece.as_ref().map(|p| &p.kind) {
            Some(Kind::Comment { draft, .. }) => draft.split_whitespace().count(),
            _ => self.transcript().split_whitespace().count(),
        };
        let Some(p) = self.piece.as_mut() else { return };
        p.limit = p
            .waiting_since
            .filter(|_| limited && !p.agent && words > 0)
            .map(|since| (since + budget.ceiling(words), since + EDIT_STOP));
    }

    /// Time passing while the edit runs: past the first limit the words are offered, past the
    /// second the edit is stopped.
    fn limit_edit(&mut self) {
        if self.state != State::Rewriting {
            return;
        }
        let now = self.env.now();
        let Some((offer_at, stop_at)) = self.piece.as_ref().and_then(|p| p.limit) else {
            return;
        };
        if now < offer_at {
            return;
        }
        if self.piece.as_ref().is_some_and(|p| p.offer.is_none()) {
            let tidied = rewrite::tidy(&self.transcript());
            let Some(p) = self.piece.as_mut() else { return };
            let (text, redraft) = match &p.kind {
                Kind::Comment { draft, .. } => (draft.clone(), true),
                _ => (tidied, false),
            };
            if text.trim().is_empty() {
                p.limit = None;
                return;
            }
            p.offer = Some(Offer {
                text: text.clone(),
                sent: now,
                drawn: None,
            });
            log::info!("dictation: the edit is slow; its words are offered");
            self.env.emit(OverlayEvent::Offer { text, redraft });
        }
        if now >= stop_at {
            self.stop_edit();
        }
    }

    /// Gives up on the edit: the offered words are the draft, and the overlay says it wasn't
    /// tidied. Nothing is inserted until the user says so.
    fn stop_edit(&mut self) {
        let Some(text) = self
            .piece
            .as_ref()
            .and_then(|p| p.offer.as_ref())
            .map(|o| o.text.clone())
        else {
            return;
        };
        self.stop_job();
        log::warn!("dictation: the edit was stopped; its words are the draft");
        if let Some(p) = self.piece.as_mut() {
            p.waiting_for_model = false;
            p.shown = text.clone();
            p.draft = Some(text.clone());
        }
        self.state = State::Draft;
        self.end_esc_ask();
        self.env.emit(OverlayEvent::DraftReplace { text });
        self.env.emit(OverlayEvent::DraftDone {
            missing: Vec::new(),
        });
        self.env.emit(OverlayEvent::Untidied);
        self.capture_draft(serde_json::json!([]));
    }

    fn rewrite(&mut self) {
        let before = self.state;
        self.state = State::Rewriting;
        let now = self.env.now();
        let Some(p) = self.piece.as_mut() else { return };
        // When the user asked: Enter for the take's first draft, now for a redraft or a retry.
        let entered = p.listen_to.unwrap_or(now);
        match before {
            State::Rewriting => {
                p.waiting_since.get_or_insert(entered);
            }
            State::Dictating => p.waiting_since = Some(entered),
            _ => {
                p.waiting_since = Some(now);
                p.offer = None;
            }
        }
        self.set_limit();
        let Some(p) = self.piece.as_mut() else { return };
        if p.mode_pending {
            return; // `context_mode` starts it
        }
        // Set again below only when the segment steps make this draft.
        p.stepped = false;
        // The light modes (Task 18b, decision 42): a clean short dictation needs no model at all
        // (it is the tidy, even while the model loads), and otherwise the segment worker has done
        // most of the work while the user talked, so Enter waits only for the last step.
        if self.light() {
            let transcript = self.transcript();
            let mode = self
                .piece
                .as_ref()
                .map(|p| p.mode.clone())
                .unwrap_or_default();
            let rules = self.env.rules(&mode);
            // A confirmed context is for the model to apply: no fast path then (VB 18b H1a).
            let fast = match self.context() {
                Some(_) => None,
                None => rewrite::fast_path(&transcript, &rules),
            };
            if let Some(text) = fast {
                self.drop_segments();
                if let Some(p) = self.piece.as_mut() {
                    p.shown.clear();
                    p.draft = None;
                }
                return self.draft_event(DraftEv::Done(Ok(text)));
            }
            // Under the step start (decision 47) no step has run: the whole call below streams
            // into the overlay like any draft (CoS ruling on VB 18b M4), so the worker goes.
            // Not when a windowed pass fed the steps from its first window (fix (b)): they ran.
            let pass_fed = self
                .piece
                .as_ref()
                .is_some_and(|p| p.windowed && !p.fed.is_empty());
            if transcript.split_whitespace().count() < rewrite::SEGMENT_START_WORDS && !pass_fed {
                self.drop_segments();
            }
            if let Some(seg) = self.piece.as_mut().and_then(|p| p.segments.take()) {
                let stop = seg.cancel_handle();
                if let Some(p) = self.piece.as_mut() {
                    p.shown.clear();
                    p.draft = None;
                    p.finishing = Some(stop);
                    p.stepped = true;
                }
                self.job += 1;
                let (job, tx) = (self.job, self.tx.clone());
                let due = self.report_due();
                spawn("dictation-segments", move || {
                    let _due = due;
                    let r = seg.finish().map(|d| d.text).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Input::Draft {
                        job,
                        ev: DraftEv::Done(r),
                    });
                });
                return;
            }
        }
        let Some(p) = self.piece.as_mut() else { return };
        if !self.env.llm_ready() {
            if let Some(why) = self.env.llm_failed() {
                return self.fail(overlay_error(model_code(&why), &why));
            }
            p.waiting_for_model = true;
            self.env.emit(OverlayEvent::Loading);
            return;
        }
        let Some(p) = self.piece.as_mut() else { return };
        p.shown.clear();
        p.draft = None;
        let input = self.input();
        self.job += 1;
        let job = self.job;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let llm = self.llm.clone();
        let tx = self.tx.clone();
        let due = self.report_due();
        spawn("dictation-rewrite", move || {
            let _due = due;
            let chunk_tx = tx.clone();
            let mut on_chunk = |c: &str| {
                let _ = chunk_tx.send(Input::Draft {
                    job,
                    ev: DraftEv::Chunk(c.to_string()),
                });
            };
            let r = rewrite::draft(llm.as_ref(), &input, &cancel, &mut on_chunk);
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(Input::Draft {
                job,
                ev: DraftEv::Done(r.map_err(|e| format!("{e:#}"))),
            });
        });
    }

    fn draft_event(&mut self, ev: DraftEv) {
        let Some(p) = self.piece.as_mut() else { return };
        if matches!(ev, DraftEv::Done(_)) {
            // The finish is over: nothing left for stop_job to cancel (VB 18b r2 low).
            p.finishing = None;
        }
        match ev {
            DraftEv::Chunk(text) => {
                p.shown.push_str(&text);
                // Under an offer the preview stays off the card until the draft is whole.
                if p.offer.is_none() {
                    self.env.emit(OverlayEvent::DraftChunk { text });
                }
            }
            DraftEv::Done(Ok(text)) => {
                match rewrite::take_turned_down() {
                    0 => {}
                    n => log::info!(
                        "dictation: {n} light edit(s) retold the words; they stay as said"
                    ),
                }
                // What gets inserted is the finished reply; the overlay shows it if it differs.
                // Over an offer it always does, with the offer's guard anew.
                let now = self.env.now();
                if let Some(o) = p.offer.as_mut() {
                    o.sent = now;
                    o.drawn = None;
                }
                if text != p.shown || p.offer.is_some() {
                    self.env
                        .emit(OverlayEvent::DraftReplace { text: text.clone() });
                }
                let missing = rewrite::check_meaning(&p.words.text(), &text)
                    .into_iter()
                    .map(|m| Missing {
                        kind: match m.kind {
                            rewrite::MissingKind::Number => MissingKind::Number,
                            rewrite::MissingKind::Name => MissingKind::Name,
                            rewrite::MissingKind::Negation => MissingKind::Negation,
                        },
                        text: m.text,
                    })
                    .collect::<Vec<_>>();
                p.draft = Some(text);
                self.state = State::Draft;
                // d192: the draft's arrival ends an Esc ask; the next Esc is a first one.
                self.end_esc_ask();
                let checked = serde_json::to_value(&missing).unwrap_or_default();
                self.env.emit(OverlayEvent::DraftDone { missing });
                self.capture_draft(checked);
            }
            DraftEv::Done(Err(why)) => {
                log::warn!("dictation: the rewrite failed: {why}");
                // The words are already on offer: they become the draft rather than an error.
                if p.offer.is_some() {
                    return self.stop_edit();
                }
                self.fail(overlay_error("model_failed", &why));
            }
        }
    }

    /// Typing into the draft (t10 W5): the hook lets go of Enter and the overlay asks for the
    /// keyboard, as for a comment; the overlay then sends `AcceptEdited` on its own Enter.
    fn start_edit(&mut self) {
        let Some(p) = self.piece.as_mut() else { return };
        if p.editing {
            return;
        }
        p.editing = true;
        // The overlay has the keyboard, Esc included (d192).
        self.end_esc_ask();
        self.env.set_esc(false);
        self.env.disarm_enter();
        self.env.set_focusable(true);
        self.take_focus();
    }

    /// Editing given up without accepting: focus back to the app, and the hook back on.
    fn end_edit(&mut self) {
        let Some(p) = self.piece.as_mut() else { return };
        if !std::mem::take(&mut p.editing) {
            return;
        }
        if !p.fallback {
            self.give_focus_back();
            self.arm();
        }
    }

    fn start_comment(&mut self) {
        let Some(p) = self.piece.as_mut() else { return };
        // A comment rewrites the draft, so an edit under way ends here.
        p.editing = false;
        p.comment = Words::default();
        self.state = State::Commenting;
        // Focus moves into the overlay to type, so the hook lets Enter through to it (VB H3): the
        // overlay submits its box. Accept still goes to the saved target. Esc is the overlay's too
        // (it ends the comment; d192).
        self.end_esc_ask();
        self.env.set_esc(false);
        self.env.disarm_enter();
        self.env.set_focusable(true);
        self.env.emit(OverlayEvent::Commenting { on: true });
        self.take_focus();
    }

    fn end_comment(&mut self) {
        self.state = State::Draft;
        let fallback = self.piece.as_ref().is_some_and(|p| p.fallback);
        if !fallback {
            // Focus back to the app, and the hook back on for the Enter that accepts.
            self.give_focus_back();
            self.arm();
        }
        self.env.emit(OverlayEvent::Commenting { on: false });
    }

    fn submit_comment(&mut self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return self.end_comment();
        }
        let at = self.env.now_utc();
        let Some(p) = self.piece.as_mut() else { return };
        let draft = p.draft.clone().unwrap_or_default();
        let mode = p.mode.clone();
        p.kind = Kind::Comment {
            draft: draft.clone(),
            comment: text.clone(),
        };
        self.env.add_comment(
            &mode,
            Comment {
                at,
                draft,
                text: text.clone(),
            },
        );
        self.end_comment();
        self.rewrite();
    }

    /// Accept with the user's typed edit (t10 W5): the edited text goes in, and each word swapped in
    /// it is learned (`words::diff`). d197: the paste comes first and never waits for the database;
    /// the learns run in the background after it (`Env::learn_later`), and their "Learned" notices
    /// show when they answer, the overlay waiting up to `LEARN_WAIT` for them. An edit that empties
    /// the draft inserts nothing.
    fn accept_edited(&mut self, edited: String) {
        let Some(draft) = self.piece.as_ref().and_then(|p| p.draft.clone()) else {
            return;
        };
        if edited.trim().is_empty() {
            return self.cancel_piece();
        }
        let fixes = corrections(&draft, &edited);
        let learning = !fixes.is_empty();
        self.insert_with(&edited, learning);
        if learning {
            self.env.learn_later(self.job, fixes);
        }
    }

    /// d197: the background learns of a pasted edit answered. Their notices show while the overlay
    /// is still up for that edit, and it then stays `LEARNED_DWELL` for them; once it has gone, the
    /// words are stored with no card. Nothing taught ends a wait that was only for them.
    fn learned(&mut self, job: u64, taught: Vec<(Taught, String, String)>, ask: bool) {
        if self.learn_for != Some(job) {
            return;
        }
        self.learn_for = None;
        let wait_only = std::mem::take(&mut self.learn_wait_only);
        if taught.is_empty() {
            if wait_only {
                self.close();
            }
            return;
        }
        // The one-time question rides on the first notice only.
        let mut ask = ask;
        for (t, heard, text) in taught {
            self.env.emit(OverlayEvent::Learned {
                id: t.id,
                text,
                heard,
                active: t.active,
                ask_after_paste: std::mem::take(&mut ask),
            });
        }
        let until = self.env.now() + LEARNED_DWELL;
        self.hide_at = Some(self.hide_at.map_or(until, |at| at.max(until)));
    }

    /// Sends the take to the agent (t6-31): the words as said, after the user's word fixes (already
    /// applied as they arrived) and the self-correction pre-pass; no light edit. "Sent to agent"
    /// shows for `AGENT_SENT_DWELL`, then the overlay closes; the job runs in the background. An
    /// empty take sends nothing. A failed send shows the error card, whose Retry sends again.
    fn send_agent(&mut self) {
        let text = self
            .piece
            .as_ref()
            .map(|p| rewrite::self_correct(&p.words.text()))
            .unwrap_or_default();
        if text.trim().is_empty() {
            return self.cancel_piece();
        }
        self.give_focus_back();
        self.release_keys();
        let _ = self.env.listen(false);
        // d194: a take over the job limit is never sent and its words are never lost. The piece
        // stays, so fail() sends the words before the card (d-H1's Copy what was heard), and Try
        // again shows the same card with them again. Its own code: the card's copy says what to do
        // and it offers no Try again (Dict FE).
        let chars = text.trim().chars().count();
        if chars > crate::agent::host::MAX_JOB_CHARS {
            let detail = format!("{} characters; the most is 16,000", grouped(chars));
            return self.fail(overlay_error("job_too_long", &detail));
        }
        if let Err(e) = self.env.send_agent(text.trim()) {
            log::warn!("voice agent: the job wasn't sent: {e:#}");
            return self.fail(OverlayEvent::Error {
                message: format!("The agent didn't get it: {e:#}"),
            });
        }
        self.env.emit(OverlayEvent::AgentSent);
        self.end_with_notice();
    }

    /// Stop all, from the voice agent (t6-31): every running and queued agent job ends and what
    /// waits is denied; the take is cancelled too. d204: the stop runs on its own worker, so the
    /// session never waits on the agent (d197): the overlay says "Stopping agent jobs…" at once and
    /// stays until the stop ends, then says how many stopped and closes after the dwell.
    fn stop_all_agent(&mut self) {
        self.give_focus_back();
        self.stop_job();
        self.release_keys();
        let _ = self.env.listen(false);
        let stop = self.env.agent_stopper();
        // The take is given up first (VB t6-31-be M1): nothing said is ever sent as a job.
        self.end_with_notice();
        self.hide_at = None;
        let job = self.job;
        self.stopping = Some(job);
        self.env.emit(OverlayEvent::AgentStopping);
        let tx = self.tx.clone();
        spawn("agent-stop-all", move || {
            let stopped = stop();
            let _ = tx.send(Input::AgentStopped { job, stopped });
        });
    }

    /// d204: the Stop all this overlay asked for has ended. Stopped: the count, then the dwell. Not
    /// stopped: the error card (the user was also told through `write_failed`, which stays if the
    /// overlay has closed); its Retry only closes it.
    fn agent_stopped(&mut self, stopped: Result<u32, String>) {
        self.stopping = None;
        match stopped {
            Ok(stopped) => {
                self.env.emit(OverlayEvent::AgentStopped { stopped });
                self.hide_at = Some(self.env.now() + AGENT_SENT_DWELL);
            }
            Err(e) => {
                log::warn!("voice agent: stop all failed: {e}");
                self.fail(OverlayEvent::Error {
                    message: format!("The agent jobs weren't stopped: {e}"),
                });
            }
        }
    }

    /// Lets go of Enter, Esc and Shift+Esc, and of the overlay's focus.
    fn release_keys(&mut self) {
        self.env.set_esc(false);
        self.env.set_stop(false);
        self.env.disarm_enter();
        self.env.set_focusable(false);
    }

    /// The piece is over: its short notice shows for `AGENT_SENT_DWELL`, then the overlay closes.
    /// The keybind can start a new one at once.
    fn end_with_notice(&mut self) {
        self.job += 1;
        if self.piece.take().is_some() {
            self.env.hold_work(false);
        }
        self.state = State::Notice;
        self.hide_at = Some(self.env.now() + AGENT_SENT_DWELL);
    }

    fn insert(&mut self, text: &str) {
        self.insert_with(text, false);
    }

    /// Inserts `text`. With `learning` (an edit whose corrections are learned next, d197) the
    /// overlay stays up to `LEARN_WAIT` for their notices, which come after `Inserted`.
    fn insert_with(&mut self, text: &str, learning: bool) {
        let Some(p) = self.piece.as_ref() else { return };
        let target = p.target.clone();
        let fallback = p.fallback;
        self.end_esc_ask();
        self.env.set_esc(false);
        self.env.set_stop(false);
        self.env.disarm_enter();
        let _ = self.env.listen(false);
        // The overlay gives focus back first, so the paste lands in the saved target, and after a
        // fallback the user's Ctrl+V and the next keybind reach the app, not the overlay
        // (vb-hunt-d-H3: set_focusable(false) alone flips the window style, not the foreground).
        self.give_focus_back();
        self.env.set_focusable(false);
        let result = if fallback {
            // The overlay took the keys (a fallback): the text waits on the clipboard, and the log says so.
            log::info!(
                "{}",
                outcome_line(
                    Inserted::Clipboard,
                    "the overlay's fallback, no text target"
                )
            );
            self.env.to_clipboard(text).map(|_| Inserted::Clipboard)
        } else {
            self.env.insert(&target, text)
        };
        let via = match result {
            Ok(i) => i,
            // d240: nothing read the paste and it couldn't be left on the clipboard (something else
            // was copied meanwhile, which stays, or another app kept the clipboard open).
            Err(e) if e.is::<NotRead>() => {
                log::warn!("dictation: insert: {e:#}, and the text isn't on the clipboard");
                return self.fail(OverlayEvent::Error {
                    message: "Not pasted. Copy last dictation in the tray menu has your words."
                        .into(),
                });
            }
            Err(e) => {
                log::warn!("dictation: insert failed, leaving the text on the clipboard: {e:#}");
                match self.env.to_clipboard(text) {
                    Ok(()) => Inserted::Clipboard,
                    Err(e) => {
                        return self.fail(OverlayEvent::Error {
                            message: format!("The text could not be inserted or copied: {e:#}"),
                        })
                    }
                }
            }
        };
        self.env.emit(OverlayEvent::Inserted {
            via: InsertedVia::from(via),
        });
        let mut dwell = match via {
            Inserted::Clipboard => Some(CLIPBOARD_DWELL),
            Inserted::PartlyTyped => Some(PARTLY_TYPED_DWELL),
            Inserted::Pasted | Inserted::Typed => None,
        };
        self.learn_wait_only = learning && dwell.is_none();
        if learning {
            dwell = Some(dwell.map_or(LEARN_WAIT, |d| d.max(LEARN_WAIT)));
        }
        self.job += 1;
        self.learn_for = learning.then_some(self.job);
        self.piece = None;
        self.env.hold_work(false);
        match dwell {
            Some(d) => {
                self.state = State::Notice;
                self.hide_at = Some(self.env.now() + d);
            }
            None => self.close(),
        }
    }

    /// Cancel: nothing is inserted, the overlay goes.
    fn cancel_piece(&mut self) {
        self.give_focus_back();
        self.stop_job();
        self.env.set_esc(false);
        self.env.set_stop(false);
        self.env.disarm_enter();
        let _ = self.env.listen(false);
        self.env.set_focusable(false);
        if self.piece.is_some() {
            self.env.hold_work(false);
        }
        self.piece = None;
        self.close();
    }

    /// The overlay had focus: give it back to the app the user was in (VB r2-H1).
    fn give_focus_back(&mut self) {
        let target = self.piece.as_mut().filter(|p| p.overlay_focused).map(|p| {
            p.overlay_focused = false;
            p.target.clone()
        });
        if let Some(t) = target {
            self.env.set_focusable(false);
            self.env.focus_target(&t);
        }
    }

    /// Hides the overlay and goes idle.
    fn close(&mut self) {
        self.hide_at = None;
        self.env.emit(OverlayEvent::Hide);
        self.env.hide();
        self.reset();
    }

    fn reset(&mut self) {
        self.state = State::Idle;
        self.piece = None;
        // d192: no overlay, so Esc reaches other apps again (Hide ends the overlay's ask).
        self.esc_until = None;
        self.env.set_esc(false);
    }

    /// Whether the Enter hook has the keys (no fallback to the overlay's focus).
    fn hooked(&self) -> bool {
        self.piece.as_ref().is_some_and(|p| !p.fallback)
    }

    /// d192: how long the open take listened, from the mic starting to Enter (or to now while it
    /// still listens). Zero before it listened.
    fn take_len(&mut self) -> Duration {
        let now = self.env.now();
        self.piece
            .as_ref()
            .and_then(|p| {
                let from = p.listen_from?;
                Some(p.listen_to.unwrap_or(now).saturating_duration_since(from))
            })
            .unwrap_or_default()
    }

    /// d192: Esc while a plain take's overlay is up (listening, rewriting, or a draft not being
    /// edited). A take of `ESC_GUARD_TAKE` or less cancels at once; a longer one asks first
    /// (`EscPending { on: true }`) while the dictation carries on, and a second Esc within
    /// `ESC_AGAIN` cancels.
    fn esc_take(&mut self) {
        // An edit has the keyboard (the hook lets Esc go then); no piece, nothing to cancel.
        if self.piece.as_ref().map(|p| p.editing) != Some(false) {
            return;
        }
        let now = self.env.now();
        let asked = self.esc_until.is_some_and(|at| now < at);
        if asked || self.take_len() <= ESC_GUARD_TAKE {
            return self.cancel_piece();
        }
        self.esc_until = Some(now + ESC_AGAIN);
        self.env.emit(OverlayEvent::EscPending { on: true });
    }

    /// Ends d192's "Press Esc again to cancel", if it is up.
    fn end_esc_ask(&mut self) {
        if self.esc_until.take().is_some() {
            self.env.emit(OverlayEvent::EscPending { on: false });
        }
    }

    fn stop_job(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.job += 1;
        self.drop_segments();
        if let Some(p) = self.piece.as_mut() {
            // A pass answer still coming is stale now: nothing waits on it.
            p.awaiting = None;
            if let Some(closer) = p.closer.take() {
                closer.store(true, Ordering::SeqCst);
            }
        }
        if let Some(stop) = self.piece.as_mut().and_then(|p| p.finishing.take()) {
            stop.store(true, Ordering::SeqCst);
        }
    }

    /// Whether the piece gets the light edit (its mode is basic or AI prompt, and it isn't a
    /// comment rewrite).
    fn light(&self) -> bool {
        self.piece
            .as_ref()
            .is_some_and(|p| rewrite::is_light(&p.mode) && !matches!(p.kind, Kind::Comment { .. }))
    }

    /// Starts the segment worker for a light mode once the model answers, feeding it what was
    /// already said (a restart after a context or mode change keeps the words).
    fn start_segments(&mut self) {
        if self.piece.as_ref().is_some_and(|p| p.segments.is_some())
            || !self.light()
            || !self.env.llm_ready()
        {
            return;
        }
        let mut input = self.input();
        input.kind = Kind::Basic;
        // Fix (b) from the replay gate: a windowed pass's closed windows are steps from the first
        // one (no 60-word wait), so Enter waits only for the open window's step. The user's
        // paragraphs (44-60 words) never reached the step start, so Enter was one whole call.
        let pass_fed = self
            .piece
            .as_ref()
            .is_some_and(|p| p.windowed && p.pass.is_some());
        let started = if pass_fed {
            Segments::start_with(self.llm.clone(), input, 0)
        } else {
            Segments::start(self.llm.clone(), input)
        };
        match started {
            Ok(seg) => {
                if let Some(p) = self.piece.as_mut() {
                    // With a windowed pass feeding them, the steps get its closed windows so far.
                    let so_far = if p.windowed && p.pass.is_some() {
                        &p.fed
                    } else {
                        &p.words.done
                    };
                    for done in so_far.iter().filter(|t| !t.trim().is_empty()) {
                        seg.push(done);
                    }
                    p.segments = Some(seg);
                }
            }
            Err(e) => log::warn!("dictation: no segment cleanup: {e:#}"),
        }
    }

    /// Drops the segment worker; a running step is cancelled off this thread.
    fn drop_segments(&mut self) {
        if let Some(seg) = self.piece.as_mut().and_then(|p| p.segments.take()) {
            spawn("dictation-segments-cancel", move || seg.cancel());
        }
    }

    /// An error card: the overlay is shown centred first, so the error is seen even when it came
    /// before the overlay opened (t6-vf-32/29). The transcript is kept for Retry or the plain words.
    fn fail(&mut self, e: OverlayEvent) {
        // Focus back to the app first (VB r3 low): the card needs no keyboard.
        self.give_focus_back();
        self.stop_job();
        // A notice replaces a dwelling notice (VB r2 low), and a mode lookup in flight is given up:
        // its answer would be dropped, and Retry must not wait on it (VB r2-M4).
        self.hide_at = None;
        // The card ends d192's Esc ask, and lets Esc go below.
        self.end_esc_ask();
        if let Some(p) = self.piece.as_mut() {
            p.mode_pending = false;
            p.enter_pending = None;
            // An edit under way ends with the card (vb-hunt-d-H2): the hook is let go below
            // anyway, and a stale flag would keep poll() from seeing a dead hook after Retry.
            p.editing = false;
            // The recording stops and queued decodes go (VB L2); Retry rewrites the live words (the
            // steps were dropped with the job).
            Self::drop_pass(p);
        }
        // Let go of Enter, focus and work mode while the card is up (VB H1): Enter works in every
        // app again, and idle can turn work mode off. Retry takes them back.
        self.env.set_esc(false);
        self.env.set_stop(false);
        self.env.disarm_enter();
        self.env.set_focusable(false);
        if self.piece.is_some() {
            self.env.hold_work(false);
        }
        let _ = self.env.listen(false);
        let _ = self.env.show(Placement::Centered, None);
        self.env.emit(OverlayEvent::Show {
            placement: Placement::Centered,
            rect: None,
        });
        // Show starts the overlay afresh (reducer.ts drops the words), so the words heard come
        // again before the error: the card's "Copy what was heard" copies them (vb-hunt-d-H1).
        // Every failure sends them, so a Retry that fails again still offers Copy.
        let heard = self.transcript();
        if !heard.is_empty() {
            self.env.emit(OverlayEvent::Live {
                done: heard,
                partial: String::new(),
            });
        }
        self.env.emit(e);
        self.state = State::Failed;
    }

    fn fail_plain(&mut self, message: String) {
        log::warn!("dictation: {message}");
        self.fail(OverlayEvent::Error { message });
    }

    fn transcript(&self) -> String {
        self.piece
            .as_ref()
            .map(|p| p.words.text())
            .unwrap_or_default()
    }

    fn context(&self) -> Option<String> {
        let p = self.piece.as_ref()?;
        let all: Vec<&str> = p.confirmed.iter().map(|s| s.as_str()).collect();
        let text = join(&all);
        (!text.is_empty()).then_some(text)
    }

    fn input(&mut self) -> RewriteInput {
        let context = self.context();
        let (mode, kind, dictation) = match self.piece.as_ref() {
            Some(p) => (p.mode.clone(), p.kind.clone(), p.words.text()),
            None => ("basic".into(), Kind::Basic, String::new()),
        };
        RewriteInput {
            rules: self.env.rules(&mode),
            comments: self.env.comments(&mode),
            mode,
            context,
            dictation,
            kind,
        }
    }

    /// Decision 67: under `debug_mode` only, the draft's record for a live miss: the words heard,
    /// the pass's words, the prompts as sent, the sampling, the draft and its meaning check.
    fn capture_draft(&mut self, missing: serde_json::Value) {
        if !self.env.debug_capturing() {
            return;
        }
        let input = self.input();
        let (prompts, sampling) = match rewrite::as_sent(&input) {
            Sent::Fast(_) => (Vec::new(), whisper_ai::llm::Sampling::Light),
            Sent::Prompts(prompts, sampling) => (prompts, sampling),
        };
        let at = self.env.now_utc().to_rfc3339();
        let Some(p) = self.piece.as_ref() else { return };
        let c = Capture {
            version: capture::VERSION,
            at,
            build: String::new(),
            model: None,
            segments: p.heard.clone().unwrap_or_else(|| p.words.done.clone()),
            pass: p.heard.is_some().then(|| p.words.text()),
            input: CapturedInput::from(&input),
            prompts: prompts.iter().map(CapturedPrompt::from).collect(),
            sampling: capture::sampling_name(sampling).into(),
            stepped: p.stepped,
            draft: p.draft.clone().unwrap_or_default(),
            missing,
        };
        self.env.debug_capture(c);
    }

    /// Feeds the fixed prefix to the model ahead of Enter, so the draft starts sooner.
    fn prefill(&mut self) {
        if !self.env.llm_ready() {
            return;
        }
        let prefix = rewrite::build_prompt(&self.input()).prefix;
        self.llm.prefill(&prefix);
    }
}

/// Where the overlay goes for a target: over its caret or text box, centred on the desktop, or
/// with no highlight for an app that shows neither.
pub fn place(t: &Target) -> (Placement, Option<Rect>) {
    match t.kind {
        TargetKind::Desktop => (Placement::Centered, None),
        TargetKind::Unknown => (Placement::NoHighlight, None),
        TargetKind::TextBox => match t.caret.or(t.element) {
            Some(r) => (Placement::Over, Some(r)),
            None => (Placement::NoHighlight, None),
        },
    }
}

/// The overlay error code for a text model that didn't start: its file missing, or anything else.
fn model_code(why: &str) -> &'static str {
    let s = why.to_lowercase();
    if s.contains("missing") || s.contains("not found") || s.contains("cannot find") {
        "model_missing"
    } else {
        "model_failed"
    }
}

/// The overlay error code for a mic that wouldn't start.
fn mic_code(e: &anyhow::Error) -> &'static str {
    let s = format!("{e:#}").to_lowercase();
    if s.contains("denied") || s.contains("permission") || s.contains("access") {
        "mic_permission"
    } else {
        "mic_missing"
    }
}

/// A count with thousands separators, as the job limit reads (16,001).
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::error!("dictation: couldn't start {name}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// d194: the job_too_long detail reads the count as the limit does.
    #[test]
    fn counts_read_with_thousands_separators() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(16_001), "16,001");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    /// Decision 105: the pass may take the ceiling for the length (1.5 s up to 15 words, 4.0 s from
    /// 40, a straight line between) minus the light edit's p90 at that length, never less than nothing.
    #[test]
    fn the_pass_budget_is_the_ceiling_minus_the_light_edit() {
        let ms = Duration::from_millis;
        let b = Budget {
            ceiling_short: ms(1500),
            ceiling_long: ms(4000),
            light_short: ms(500),
            light_long: ms(1500),
        };
        assert_eq!(b.at(0), ms(1000), "short: 1500 - 500");
        assert_eq!(b.at(SHORT_WORDS), ms(1000));
        assert_eq!(b.at(LONG_WORDS), ms(2500), "long: 4000 - 1500");
        assert_eq!(b.at(500), ms(2500));
        // 27 words: 12 of 25 along: ceiling 1500 + 0.48 * 2500 = 2700, light 500 + 0.48 * 1000 = 980.
        assert_eq!(b.ceiling(27), ms(2700));
        assert_eq!(b.at(27), ms(1720));
        let no_room = Budget {
            light_short: ms(2000),
            ..b
        };
        assert_eq!(no_room.at(10), Duration::ZERO, "no room: no wait at all");
    }

    /// The app's budget is decision 105's: 1.5 s and 4.0 s ceilings, the light edit's measured p90s.
    #[test]
    fn the_app_waits_what_decision_105_leaves() {
        let ms = Duration::from_millis;
        assert_eq!(Budget::DEFAULT.ceiling(10), ms(1500));
        assert_eq!(Budget::DEFAULT.ceiling(60), ms(4000));
        assert_eq!(Budget::DEFAULT.at(10), ms(850));
        assert_eq!(Budget::DEFAULT.at(60), ms(2450));
    }
    fn target(kind: TargetKind) -> Target {
        Target {
            hwnd: 1,
            exe: "testtarget.exe".into(),
            title: "t".into(),
            caret: Some(Rect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            }),
            element: None,
            elevated: false,
            kind,
            pid: 1,
            thread: 1,
        }
    }

    #[test]
    fn places_by_target_kind() {
        assert_eq!(
            place(&target(TargetKind::Desktop)),
            (Placement::Centered, None)
        );
        assert_eq!(
            place(&target(TargetKind::Unknown)),
            (Placement::NoHighlight, None)
        );
        let t = target(TargetKind::TextBox);
        assert_eq!(place(&t), (Placement::Over, t.caret));
        let mut t = t;
        t.caret = None;
        assert_eq!(place(&t), (Placement::NoHighlight, None));
    }

    #[test]
    fn dwells_meet_the_minimums() {
        assert_eq!(CLIPBOARD_DWELL, Duration::from_secs(2));
        assert!(PARTLY_TYPED_DWELL >= Duration::from_secs(4));
    }

    #[test]
    fn mic_errors_map_to_codes() {
        assert_eq!(
            mic_code(&anyhow::anyhow!("Access is denied")),
            "mic_permission"
        );
        assert_eq!(mic_code(&anyhow::anyhow!("no input device")), "mic_missing");
    }

    /// d150 fix 1: the privacy pre-check's error shows the mic-permission card.
    #[test]
    fn a_privacy_block_shows_the_permission_card() {
        use crate::commands::audio::{PermissionAccess, WindowsMicrophonePermissionStatus};
        let denied = WindowsMicrophonePermissionStatus {
            supported: true,
            overall_access: PermissionAccess::Denied,
            device_access: PermissionAccess::Allowed,
            app_access: PermissionAccess::Allowed,
            desktop_app_access: PermissionAccess::Denied,
        };
        let e = crate::audio::mic::privacy_block(&denied).expect("a clear Deny blocks");
        assert_eq!(mic_code(&e), "mic_permission");
    }

    /// d272 LP-2: the live preview and Words::finish both call `numbered`, so it is idempotent (the text
    /// a preview shows is not changed again when it closes a segment), and off it is the text as it was.
    #[test]
    fn numbered_twice_is_numbered_once_and_off_is_as_heard() {
        for text in [
            "",
            "a",
            "and",
            "twenty",
            "we need twenty five boxes",
            "one hundred and",
            "about a hundred people",
            "forty two thousand dollars at five pm",
            "we need 25 boxes",
        ] {
            let once = numbered(true, text.to_string());
            assert_eq!(numbered(true, once.clone()), once, "{text:?}");
            assert_eq!(numbered(false, text.to_string()), text, "{text:?}");
        }
    }

    #[test]
    fn words_join_finals_and_partial() {
        let mut w = Words::default();
        w.done.push("hello".into());
        w.partial = " there ".into();
        assert_eq!(w.text(), "hello there");
        w.finish(false);
        assert_eq!(w.done, ["hello", " there "]);
        assert!(w.partial.is_empty());
    }
}
