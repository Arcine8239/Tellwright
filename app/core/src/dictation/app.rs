//! The dictation session wired to the app: the keybind, the Enter hook, the mic into the streamer,
//! the text model, the store and the overlay window. Windows only.

use super::session::{Budget, Env, Input, Pass, Recording, Session, HOLD};
use super::speech_choice;
use super::store_view::{Job as StoreJob, StoreView};
use super::DictationState;
use crate::dictation::session::Taught;
use crate::input::enter_hook::EnterHook;
use crate::input::focus::Target;
use crate::input::hotkey::HotkeyId;
use crate::input::insert::Inserted;
use crate::ipc::dictation::{OverlayEvent, Placement, Rect};
use crate::meeting::models::{app_text, Keybind, Rulesheet};
use crate::store::db::Db;
use crate::store::words::Learned;
use crate::store::StoreState;
use crate::workmode::{ModelsStatus, WmState, WorkMode};
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Listener, Manager};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt, Role, Sampling};
use whisper_ai::speech::final_pass::{Decode, FinalPass, InPieces, Window};
use whisper_ai::speech::{hotwords, Decoding, SpeechEvent, Streamer};
use whisper_ai::store::{Comment, Store};
use whisper_ai::words::replace::Lexicon;

/// How many recent mic levels the overlay's waveform gets per `mic-level` event.
const WAVE_BUCKETS: usize = 16;
/// The overlay window's label (D1-WINDOWS).
const OVERLAY_LABEL: &str = "overlay";
/// Used when `recorded.toml` can't be read: the minimum passing context size.
const FALLBACK_CTX: usize = 4096;

/// What work mode loads for dictation, shared by the hooks and the session. The text models are the
/// app's, shared with meetings (`meeting::models::app_text`, t6 Task 15).
#[derive(Default)]
struct Models {
    /// Shared with each dictation's final pass, which records it (`dictation::pass`).
    streamer: super::pass::SharedStreamer,
    /// Why the keybind in a meeting got no dictation model (rule 3: short memory, or its load
    /// failed): the session offers the plain words. Cleared when the dictation closes.
    keybind_note: Mutex<Option<String>>,
    /// Which speech events reach the session: none while no take listens, and none decoded from
    /// audio before the last cancelled take's cut (vb-hunt-d-M4).
    speech: SpeechGate,
    /// The final pass (decision 78 h), when `FINAL_PASS_KEY` names a window and Parakeet loaded.
    final_pass: Mutex<Option<FinalPass>>,
    /// Counts speech loads: a load that finishes after a newer one began is dropped.
    generation: AtomicU64,
    /// The speech choice that is loaded (`speech_choice::dictation_choice`).
    loaded_for: Mutex<(bool, bool)>,
    /// Counts changes of the speech choices, and lets one reload run at a time.
    reload: AtomicU64,
    reloading: Mutex<()>,
    /// A take is open, from its first frame until its overlay is done with.
    take_open: AtomicBool,
}

/// vb-hunt-d-M4: the gate speech events pass on their way to the session. A take that ends closes
/// it and takes a cut, whose mark goes to the decoder after the take's audio and its flush. Until
/// the decoder answers that mark, everything it reports was heard before the cut, so it is
/// dropped, even once the next take has opened.
#[derive(Default)]
struct SpeechGate {
    listening: AtomicBool,
    /// The newest cut taken; marks count up from 1.
    cut: AtomicU64,
    /// How many times Enter asked for what was said before it to be decoded.
    asked: AtomicU64,
}

impl SpeechGate {
    fn open(&self) {
        self.listening.store(true, Ordering::Release);
    }

    fn close(&self) {
        self.listening.store(false, Ordering::Release);
    }

    /// A new cut: its mark, for `Streamer::mark`.
    fn cut(&self) -> u64 {
        self.cut.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Whether an event passes, the decoder having answered mark `answered` last.
    fn passes(&self, answered: u64) -> bool {
        self.listening.load(Ordering::Acquire) && answered == self.cut.load(Ordering::Acquire)
    }
}

/// Sends the streamer's events on to the session while `gate` lets them through, until either
/// side closes. A cut's mark answered is noted, never sent on; an Enter's (`DECODED`) goes on like
/// the words before it. It starts as if every cut taken so far
/// was answered: a new streamer holds no audio from before it.
fn forward_speech(events: &Receiver<SpeechEvent>, gate: &SpeechGate, to_session: &Sender<Input>) {
    let mut answered = gate.cut.load(Ordering::Acquire);
    for ev in events.iter() {
        if let SpeechEvent::Mark { id } = ev {
            if id & DECODED == 0 {
                answered = id;
                continue;
            }
        }
        if !gate.passes(answered) {
            continue;
        }
        if to_session.send(Input::Speech(ev)).is_err() {
            return;
        }
    }
}

/// Set in the marks Enter asks for (`flush_speech`), so they are never taken for a cut's.
const DECODED: u64 = 1 << 63;

/// What a dictation feeds speech to: the streamer, or a test's fake (vc-hunt-M4-L1).
trait SpeechFeed {
    fn push(&mut self, pcm: &[f32]);
    fn mark(&mut self, id: u64);
}

impl SpeechFeed for Streamer {
    fn push(&mut self, pcm: &[f32]) {
        Streamer::push(self, pcm);
    }
    fn mark(&mut self, id: u64) {
        Streamer::mark(self, id);
    }
}

/// A take's end: closes the gate, ends the open segment while its words are dropped (VB r2-M2),
/// then cuts: until the decoder answers the cut's mark, what it reports was heard before, and the
/// next take never gets it, however soon it opens (vb-hunt-d-M4). With no streamer there is no
/// cut: nothing would answer its mark.
fn end_take<F: SpeechFeed>(streamer: &Mutex<Option<F>>, gate: &SpeechGate) {
    gate.close();
    if let Some(st) = lock(streamer).as_mut() {
        st.push(&vec![0.0; FLUSH_SILENCE]);
        st.mark(gate.cut());
    }
}

/// One mic frame of a take: fed to the streamer (after any start kept while it loaded), or kept
/// while it loads, up to [`EARLY_AUDIO_MAX`]. False once the take has stopped: checked under the
/// streamer's lock, so no frame of the take lands after its cut's mark (vb-hunt-d-M4).
fn feed_frame<F: SpeechFeed>(
    streamer: &Mutex<Option<F>>,
    stop: &AtomicBool,
    early: &mut Vec<f32>,
    pcm: &[f32],
) -> bool {
    match lock(streamer).as_mut() {
        Some(_) if stop.load(Ordering::Acquire) => false,
        Some(st) => {
            if !early.is_empty() {
                st.push(&std::mem::take(early));
            }
            st.push(pcm);
            true
        }
        None => {
            if early.len() + pcm.len() <= EARLY_AUDIO_MAX {
                early.extend_from_slice(pcm);
            }
            true
        }
    }
}

/// The text model as the session sees it: the app's router (each job on its role's model, a
/// dictation job making a meeting job yield), or a job that fails at once with the reason (so the
/// caller offers the plain words).
struct AppLlm;

impl AppLlm {
    fn route(&self, send: impl FnOnce(&dyn Llm) -> JobHandle) -> JobHandle {
        match app_text() {
            Ok(text) => send(text.llm.as_ref()),
            Err(why) => failed(format!("the text model is not running: {why}")),
        }
    }
}

impl Llm for AppLlm {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        self.route(|llm| llm.submit(prompt, prio))
    }
    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        self.route(|llm| llm.submit_keyed(prompt, prio, merge_key))
    }
    /// Forwarded with its sampling (decision 43); the trait's default would drop it.
    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        self.route(|llm| llm.submit_sampled(prompt, prio, sampling))
    }
    fn prefill(&self, prefix: &str) {
        if let Ok(text) = app_text() {
            text.llm.prefill(prefix);
        }
    }
}

/// A job that has already failed.
fn failed(why: String) -> JobHandle {
    let (_tx, tokens) = unbounded::<String>();
    let (otx, outcome) = crossbeam_channel::bounded(1);
    let _ = otx.send(Outcome::Failed(why));
    JobHandle {
        tokens,
        cancel: Arc::new(AtomicBool::new(false)),
        outcome,
    }
}

pub(super) fn start(app: &AppHandle) {
    // VB LM-M1: at every start, kept dictations go: all of them unless the user's switch is on, else
    // the ones past 7 days. With the store not up yet, only those past 7 days (it may be on; the
    // next draft clears the rest if it isn't). Counts only in the log.
    let keep = app
        .state::<StoreState>()
        .0
        .get()
        .map(crate::ipc::settings::keep_dictations_of);
    let gone = super::live_miss::on_start(
        &super::live_miss::folder(),
        super::live_miss::keep_at_start(keep),
        std::time::SystemTime::now(),
    );
    if gone > 0 {
        log::info!("dictation: {gone} kept dictation(s) deleted");
    }
    let (tx, rx) = unbounded::<Input>();
    app.state::<DictationState>().set_sender(tx.clone());
    let models = Arc::new(Models::default());
    let llm: Arc<dyn Llm> = Arc::new(AppLlm);

    work_mode_hooks(app, &models, &tx);
    weekly_job(app, llm.clone());
    hotkey(app, tx.clone());

    // The agent icon's Talk is the agent key; its page sends this only on the user's click.
    let talk_tx = tx.clone();
    app.listen("agent-talk", move |_| {
        let _ = talk_tx.send(Input::AgentKey);
    });

    // The tray's "dictate" is the keybind.
    let tray_tx = tx.clone();
    app.listen("tray-action", move |e| {
        if e.payload().trim_matches('"') == "dictate" {
            let _ = tray_tx.send(Input::Hotkey);
        }
    });

    let env = AppEnv::new(app.clone(), models, tx.clone());
    let mut session = Session::new(Box::new(env), llm, tx);
    let _ = std::thread::Builder::new()
        .name("dictation".into())
        .spawn(move || run(&mut session, &rx));
}

/// The session loop: one input at a time; time passing (a notice's dwell, a model that finishes
/// loading) is polled at least every 100 ms.
fn run(session: &mut Session, rx: &Receiver<Input>) {
    loop {
        let wait = session
            .deadline()
            .map(|d| d.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(100))
            .min(Duration::from_millis(100));
        match rx.recv_timeout(wait) {
            Ok(input) => {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session.handle(input)
                }));
                if r.is_err() {
                    log::error!("dictation: the session panicked; cancelling");
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        session.handle(Input::Cancel)
                    }));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.poll()));
    }
}

/// Whether the after-paste reader (t10 W6) is built. Until it is, the one-time "also learn after
/// pasting?" question isn't asked (VB t10-3 L11).
const AFTER_PASTE_READER: bool = false;

/// d261 (vc-d254-M1): whether the after-paste reader is built, for the Words page. It shows its
/// "learn from fixes after typing" switch only when this is true, as the overlay asks its question only
/// then.
pub(crate) fn after_paste_reader_built() -> bool {
    AFTER_PASTE_READER
}

/// The `settings` key that turns on the replacement layer's sound path ("on"); off otherwise, until
/// a large English word list guards it (CoS ruling on VB t10-3 M1).
pub const BY_SOUND_KEY: &str = "words.by_sound";

/// The `settings` key that turns the user's words on as hotwords ("on"); off otherwise (no key
/// means off) until T1–T5 are scored on a recording of real speech: decision 57's gate stands
/// (CoS ruling on VB t10-3 W3-M1), so an install with imported custom words never switches to
/// beam search on its own.
pub const HOTWORDS_KEY: &str = "asr.hotwords";

/// The `settings` key for the final pass (decision 78 h): the window it decodes, as the eval names
/// it ("whole", "long:8", "segment"). Unset (the default): "whole", Parakeet v2 (decision 105: more
/// accuracy is worth the wait, within 1.5 s to 4.0 s by length; decision 107: "allow memory", the
/// pass costs 0.7 to 1.2 GB and the dictation state measured 5.85 to 6.11 GB against Gate 6's 6.5 GB).
/// "off", or anything that isn't a window: no pass, so the live words stand.
pub const FINAL_PASS_KEY: &str = "asr.final_pass";
/// The final pass's Parakeet, "v3" or "v2". Unset: the window's own (decision 94: whole is v2,
/// windows are v3).
pub const FINAL_MODEL_KEY: &str = "asr.final_model";
/// When the final pass decodes: only at `enter` (the default and the fallback for a value that isn't one,
/// decision 105's CPU line), after a `pause` of 700 ms or more, or at `every` Final (decision 78 h's).
/// Window A measures them.
pub const FINAL_PREDECODE_KEY: &str = "asr.final_predecode";
/// The final pass's CPU threads, 1–8 (default 4: t10 step 1's ladder found 4 free).
pub const FINAL_THREADS_KEY: &str = "asr.final_threads";

/// The final pass at the address the user chose: nothing is loaded, and it is there at once.
/// Nothing is sent before Enter.
fn final_pass_at_an_address(live: bool) -> anyhow::Result<FinalPass> {
    let pass =
        FinalPass::start(Box::new(speech_choice::ChosenAddress), Window::Whole)?.at_an_address();
    Ok(if live { pass } else { pass.without_finals() })
}

/// The window and model with live words off: as the settings say, but never none, because the pass
/// is then the only text a take gets.
fn recorded_pass_choice(set: Option<(Window, String)>) -> (Window, String) {
    set.unwrap_or_else(|| (Window::Whole, Window::Whole.default_model().into()))
}

/// Loads the final pass on its own thread when `FINAL_PASS_KEY` names a window. Dictation runs
/// without it until it is up, and for good if it fails to load: never over the pass. With live words
/// off it is there at once and a take waits for its load; a failed load is then the take's error.
fn load_final_pass(app: &AppHandle, models: &Arc<Models>, dir: &std::path::Path, live: bool) {
    if speech_choice::final_speech_at_an_address() {
        match final_pass_at_an_address(live) {
            Ok(pass) => {
                *lock(&models.final_pass) = Some(pass);
                log::info!("dictation: final speech runs at the chosen address");
                update_accuracy_notice(app, true);
            }
            Err(e) => log::error!("dictation: the final pass didn't start: {e:#}"),
        }
        return;
    }
    let Some(db) = app.state::<StoreState>().0.get().cloned() else {
        return;
    };
    let setting = |key: &str| db.setting(key).ok().flatten();
    let chosen = final_pass_setting(&db);
    let (window, model) = if live {
        match chosen {
            Some(c) => c,
            None => return,
        }
    } else {
        recorded_pass_choice(chosen)
    };
    let threads = setting(FINAL_THREADS_KEY)
        .and_then(|t| t.trim().parse::<i32>().ok())
        .filter(|t| (1..=8).contains(t))
        .unwrap_or(4);
    let predecode = setting(FINAL_PREDECODE_KEY)
        .and_then(|p| whisper_ai::speech::final_pass::Predecode::parse(&p).ok())
        .unwrap_or_default();
    // The rung as measured (RT-L8-pre): the user's words boosted in the pass, unless the user turned
    // word boosting off (PP-L1). A list changed later takes effect at the next load, as for the
    // stream.
    let words = if pass_hotwords_on(setting(HOTWORDS_KEY).as_deref()) {
        db.hotwords(hotwords::TOP).unwrap_or_default()
    } else {
        Vec::new()
    };
    let data = crate::store::user_data_dir();
    let (m, dir) = (models.clone(), dir.to_path_buf());
    let app = app.clone();
    // The words' encoding and the model, on whichever thread loads it.
    let load = move || -> anyhow::Result<(Box<dyn Decode>, String)> {
        let (hotwords, vocab) = if words.is_empty() {
            (Vec::new(), None)
        } else {
            match hotwords::ensure_bpe_vocab_of(
                &dir.join(whisper_ai::speech::final_pass::parakeet_dir(&model)),
                &data.join(whisper_ai::speech::final_pass::parakeet_vocab_file(&model)),
            ) {
                Ok(v) => (hotwords::phrases(&words, &v.chars), Some(v.path)),
                Err(e) => {
                    log::warn!("dictation: no hotwords in the final pass: {e:#}");
                    (Vec::new(), None)
                }
            }
        };
        let mut config =
            whisper_ai::speech::final_pass::ParakeetConfig::measured(&model, hotwords, vocab);
        config.threads = threads;
        // Counts only, never the words.
        let what = format!(
            "Parakeet {model}, beam {}, {} hotwords, {threads} threads",
            config.beam,
            config.hotwords.len()
        );
        #[cfg(feature = "speech")]
        {
            let p = whisper_ai::speech::final_pass::parakeet::Parakeet::load(&dir, &config)?;
            Ok((Box::new(p) as Box<dyn Decode>, what))
        }
        #[cfg(not(feature = "speech"))]
        {
            let _ = what;
            Err(anyhow::anyhow!("this build has no speech engine"))
        }
    };
    if !live {
        let started = FinalPass::start_loading(
            move || match load() {
                Ok((decoder, what)) => {
                    log::info!("dictation: the final pass is on (live words off, {what})");
                    update_accuracy_notice(&app, true);
                    Ok(Box::new(InPieces(decoder)) as Box<dyn Decode>)
                }
                Err(e) => {
                    log::error!(
                        "dictation: the final pass didn't load, and live words are off: {e:#}"
                    );
                    Err(e)
                }
            },
            window,
        );
        match started {
            Ok(pass) => *lock(&m.final_pass) = Some(pass.without_finals()),
            Err(e) => log::error!("dictation: the final pass didn't start: {e:#}"),
        }
        return;
    }
    let of = m.generation.load(Ordering::SeqCst);
    let _ = std::thread::Builder::new()
        .name("dictation-final-pass-load".into())
        .spawn(move || {
            let loaded = load().and_then(|(decoder, what)| {
                Ok((FinalPass::start(decoder, window)?.with_predecode(predecode), what))
            });
            match loaded {
                Ok((pass, what)) => {
                    let mut slot = lock(&m.final_pass);
                    // Work mode went off, or another choice was made, while it loaded: drop it
                    // rather than keep the model.
                    if lock(&m.streamer).is_some() && m.generation.load(Ordering::SeqCst) == of {
                        log::info!(
                            "dictation: the final pass is on ({window:?}, decodes {predecode:?}, {what})"
                        );
                        *slot = Some(pass);
                        drop(slot);
                        update_accuracy_notice(&app, true);
                    }
                }
                Err(e) => {
                    log::warn!(
                        "dictation: the final pass didn't load, so dictation runs without it: {e:#}"
                    );
                    // Once per app run, in plain words: the live words are what the user gets.
                    update_accuracy_notice(&app, false);
                }
            }
        });
}

/// Whether the accuracy-model notice is up (once per app run: after it was shown, a model that still
/// won't load adds none; one that loads takes it down).
static ACCURACY_NOTICE_SHOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// What to do with the accuracy-model notice (decision 105) once the final pass tried to load: the notice
/// is raised once if the model isn't there or won't load, and cleared when it loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccuracyNotice {
    Raise,
    Clear,
    Nothing,
}

fn accuracy_notice(loaded: bool, shown: bool) -> AccuracyNotice {
    match (loaded, shown) {
        (false, false) => AccuracyNotice::Raise,
        (true, true) => AccuracyNotice::Clear,
        _ => AccuracyNotice::Nothing,
    }
}

/// Raises or clears the notice after the final pass tried to load (`loaded`).
fn update_accuracy_notice(app: &AppHandle, loaded: bool) {
    use std::sync::atomic::Ordering;
    let shown = ACCURACY_NOTICE_SHOWN.load(Ordering::SeqCst);
    match accuracy_notice(loaded, shown) {
        AccuracyNotice::Raise => {
            ACCURACY_NOTICE_SHOWN.store(true, Ordering::SeqCst);
            crate::notices::raise_without_overlay(
                app,
                crate::notices::Notice::new(
                    crate::notices::NoticeCode::AccuracyModelMissing,
                    crate::notices::NoticeSource::Accuracy,
                ),
            );
        }
        AccuracyNotice::Clear => {
            ACCURACY_NOTICE_SHOWN.store(false, Ordering::SeqCst);
            crate::notices::clear_matching(
                app,
                crate::notices::NoticeSource::Accuracy,
                Some(crate::notices::NoticeCode::AccuracyModelMissing),
            );
        }
        AccuracyNotice::Nothing => {}
    }
}

/// The final pass's window and the Parakeet it loads, from the store's settings
/// (`final_pass_choice`). `load_final_pass` loads this model and the models page checks it (d165).
pub(crate) fn final_pass_setting(db: &Db) -> Option<(Window, String)> {
    final_pass_choice(
        db.setting(FINAL_PASS_KEY),
        db.setting(FINAL_MODEL_KEY).ok().flatten(),
    )
}

/// vc-fr-d165-L1: `final_pass_setting` for the models page. It reads on the store's read connection, so it
/// never waits behind a held store (d197), and a read that fails is the error, never "off".
pub(crate) fn final_pass_on_reader(db: &Db) -> anyhow::Result<Option<(Window, String)>> {
    let db = db.reading();
    let pass = db.setting(FINAL_PASS_KEY)?;
    let model = db.setting(FINAL_MODEL_KEY)?;
    Ok(final_pass_choice(
        Ok::<_, std::convert::Infallible>(pass),
        model,
    ))
}

/// The final pass's window (`pass_window_read` of `FINAL_PASS_KEY`) and its Parakeet: the
/// `FINAL_MODEL_KEY` setting's, else the window's own (decision 94: the model follows the rung).
/// None when the pass is off.
fn final_pass_choice<E: std::fmt::Display>(
    pass: Result<Option<String>, E>,
    model: Option<String>,
) -> Option<(Window, String)> {
    let window = pass_window_read(pass)?;
    let model = model.unwrap_or_else(|| window.default_model().into());
    Some((window, model))
}

/// `pass_window` for a setting read from the store: a read that failed means the pass is off (the live
/// words, fail-safe), never the default-on one.
fn pass_window_read<E: std::fmt::Display>(read: Result<Option<String>, E>) -> Option<Window> {
    match read {
        Ok(v) => pass_window(v.as_deref()),
        Err(e) => {
            log::warn!("dictation: the final pass setting couldn't be read, so no final pass: {e}");
            None
        }
    }
}

/// The window the final pass decodes: `whole` when `FINAL_PASS_KEY` is unset (decisions 105 and 107),
/// the one named otherwise; none for "off" or a value that isn't a window.
fn pass_window(setting: Option<&str>) -> Option<Window> {
    match setting {
        None => Some(Window::Whole),
        Some(w) => Window::parse(w).ok(),
    }
}

/// d258: whether a take writes spoken numbers as digits: the user's setting (unset is on).
fn write_numbers_of(s: &crate::settings::AppSettings) -> bool {
    s.write_numbers_as_digits
}

/// Whether the final pass boosts the user's words (the CoS's ruling on VB PP-L1: the user's choice
/// wins). An explicit "off" for word boosting turns it off in the pass as in the stream; unset keeps
/// the picked rung as measured (RT-L8-pre boosted the words in the pass, with the stream greedy).
fn pass_hotwords_on(setting: Option<&str>) -> bool {
    setting != Some("off")
}

/// Whether the user's words go to the stream as hotwords (`HOTWORDS_KEY` is "on").
fn hotwords_on(setting: Option<&str>) -> bool {
    setting == Some("on")
}

/// How the live stream decodes (t10 W3): beam search with the user's top words as hotwords, or
/// greedy when there are none, the setting is off, or the vocabulary can't be written. A list
/// changed later takes effect the next time the speech model loads. Logs only counts.
fn hotword_decoding(app: &AppHandle, models: &std::path::Path) -> Decoding {
    let Some(db) = app.state::<StoreState>().0.get().cloned() else {
        return Decoding::default();
    };
    if !hotwords_on(db.setting(HOTWORDS_KEY).ok().flatten().as_deref()) {
        return Decoding::default();
    }
    let words = match db.hotwords(hotwords::TOP) {
        Ok(words) if !words.is_empty() => words,
        Ok(_) => return Decoding::default(),
        Err(e) => {
            log::warn!("dictation: the hotwords didn't load: {e:#}");
            return Decoding::default();
        }
    };
    let data = crate::store::user_data_dir();
    match hotwords::ensure_bpe_vocab(models, &data) {
        Ok(vocab) => {
            let decoding = hotwords::decoding(&words, Some(vocab));
            log::info!("dictation: {} words as hotwords", decoding.hotwords.len());
            decoding
        }
        Err(e) => {
            log::warn!("dictation: no hotwords, the vocabulary wasn't written: {e:#}");
            Decoding::default()
        }
    }
}

/// Loads what dictation's speech features run on this PC: the live stream when live words are on,
/// and the final pass when it is built in. What runs elsewhere, or is off, loads nothing.
fn load_speech(h: &AppHandle, m: &Arc<Models>, speech_tx: &Sender<Input>) -> anyhow::Result<()> {
    m.generation.fetch_add(1, Ordering::SeqCst);
    let choice = speech_choice::dictation_choice();
    let live = choice.0;
    *lock(&m.loaded_for) = choice;
    let dir = whisper_ai::models::models_dir();
    // The streamer loads onnxruntime and sherpa-onnx from the models folder first. A failure
    // turns work mode back off and leaves the tray's "A model didn't load. Fix…" line, which
    // opens Dictation › Models and work mode; a start clears it (CoS ruling: the notice API's raiser).
    let started = if live {
        start_streamer(h, &dir)
    } else {
        // No speech model: a take is only recorded for the final pass.
        Streamer::without_words()
    };
    let streamer = match started {
        Ok(s) => s,
        Err(e) => {
            crate::notices::raise(
                h,
                crate::notices::Notice::new(
                    crate::notices::NoticeCode::ModelLoadFailed,
                    crate::notices::NoticeSource::Speech,
                )
                .with_detail(format!("the speech model: {e:#}")),
            );
            return Err(e);
        }
    };
    let events = streamer.events();
    let speech_tx = speech_tx.clone();
    std::thread::Builder::new()
        .name("dictation-speech".into())
        .spawn({
            let m = m.clone();
            move || forward_speech(&events, &m.speech, &speech_tx)
        })?;
    // Cleared only once speech is really up: the thread runs (t6-vf-210).
    crate::notices::clear_matching(
        h,
        crate::notices::NoticeSource::Speech,
        Some(crate::notices::NoticeCode::ModelLoadFailed),
    );
    *lock(&m.streamer) = Some(streamer);
    h.state::<ModelsStatus>().set_speech_loaded(live);
    load_final_pass(h, m, &dir, live);
    Ok(())
}

/// The live stream, with the user's words as hotwords (t10 W3). If it won't load with them, it
/// loads without them: dictation never fails over a word list.
fn start_streamer(h: &AppHandle, dir: &std::path::Path) -> anyhow::Result<Streamer> {
    let decoding = hotword_decoding(h, dir);
    Streamer::start_with(dir, &decoding).or_else(|e| {
        if decoding == Decoding::default() {
            return Err(e);
        }
        log::warn!(
            "dictation: the speech model didn't load with hotwords, so it runs without: {e:#}"
        );
        Streamer::start(dir)
    })
}

/// A new choice for live words or final speech takes effect while work mode is on: speech loads
/// again, once no take is open (a take ends on what it began with).
fn speech_choice_changes(app: &AppHandle, models: &Arc<Models>, tx: &Sender<Input>) {
    let (h, m, tx) = (app.clone(), models.clone(), tx.clone());
    app.listen(speech_choice::CHANGED, move |_| {
        if lock(&m.streamer).is_none() || *lock(&m.loaded_for) == speech_choice::dictation_choice()
        {
            return;
        }
        let (h, m, tx) = (h.clone(), m.clone(), tx.clone());
        let mine = m.reload.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = std::thread::Builder::new()
            .name("dictation-speech-reload".into())
            .spawn(move || {
                while m.take_open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                let _one = lock(&m.reloading);
                // A newer change does it, or work mode is off and the next On reads the choice.
                if m.reload.load(Ordering::SeqCst) != mine || lock(&m.streamer).is_none() {
                    return;
                }
                let choice = speech_choice::dictation_choice();
                if std::mem::replace(&mut *lock(&m.loaded_for), choice) == choice {
                    return;
                }
                *lock(&m.final_pass) = None;
                let live = choice.0;
                let had = lock(&m.streamer).as_ref().map(Streamer::has_words);
                if had == Some(live) {
                    m.generation.fetch_add(1, Ordering::SeqCst);
                    load_final_pass(&h, &m, &whisper_ai::models::models_dir(), live);
                } else {
                    // Before the new one loads, so only one is in memory.
                    *lock(&m.streamer) = None;
                    if let Err(e) = load_speech(&h, &m, &tx) {
                        // As when work mode turns on: a take could never be written down.
                        log::error!("dictation: speech didn't load for the new choice: {e:#}");
                        h.state::<WorkMode>().deactivate();
                        return;
                    }
                }
                // Work mode went off while it loaded.
                if h.state::<WorkMode>().state() == WmState::Off {
                    *lock(&m.streamer) = None;
                    *lock(&m.final_pass) = None;
                }
            });
    });
}

/// Work mode's hooks: the speech model loads first (a failure turns work mode back off with the
/// reason), then the dictation text model starts on its own thread, not waited on. Work mode loads
/// only the dictation model; the meeting model loads for meetings (t6 Task 15, decision 41).
fn work_mode_hooks(app: &AppHandle, models: &Arc<Models>, tx: &Sender<Input>) {
    let wm = app.state::<WorkMode>().inner().clone();

    let (m, h, speech_tx) = (models.clone(), app.clone(), tx.clone());
    wm.on_activate_fallible(move || load_speech(&h, &m, &speech_tx));
    speech_choice_changes(app, models, tx);

    wm.on_activate(move || {
        let text = match app_text() {
            Ok(text) => text,
            Err(why) => return log::error!("dictation: the text model did not start: {why}"),
        };
        // The state changes here, in order with an off; the load runs on its own thread, never
        // under work mode's switching lock (VB F-M1). An off before it runs makes it load nothing,
        // and a server that finishes starting after an off is dropped (VB F-M3).
        text.life.set_work_mode(true);
        // The models page reads its memory budget from the servers running (vc-llm-budget-L1), so
        // none shows with work mode off (Dict Backend L1).
        let _ = std::thread::Builder::new()
            .name("dictation-llm".into())
            .spawn(move || {
                text.life.settle_now();
                if let Some(why) = text.life.failed(Role::Dictation) {
                    log::error!("dictation: the text model did not start: {why}");
                }
            });
    });

    let (m, h, off_tx) = (models.clone(), app.clone(), tx.clone());
    wm.on_deactivate(move || {
        // Both text models unload now; an off never waits for a start (VB F-M1/F-M3).
        if let Ok(text) = app_text() {
            text.life.set_work_mode(false);
        }
        *lock(&m.keybind_note) = None;
        *lock(&m.streamer) = None;
        *lock(&m.final_pass) = None;
        let status = h.state::<ModelsStatus>();
        status.set_speech_loaded(false);
        let _ = off_tx.send(Input::WorkMode(WmState::Off));
    });

    let change_tx = tx.clone();
    wm.on_change(move |state, _cause| {
        if state != WmState::Off {
            let _ = change_tx.send(Input::WorkMode(state));
        }
    });
}

/// The weekly rulesheet job, once the scheduler and the store are up.
fn weekly_job(app: &AppHandle, llm: Arc<dyn Llm>) {
    let sched_state = app.state::<crate::sched::SchedulerState>();
    let (Some(sched), Some(db)) = (
        sched_state.0.get(),
        app.state::<StoreState>().0.get().cloned(),
    ) else {
        return log::warn!("dictation: no scheduler or store; the weekly rulesheet job is off");
    };
    // The rulesheet runs on the model `recorded.toml`'s `rulesheet_on` names, sized to it.
    let text = app_text().ok();
    // Asked at each run: the user may have chosen another model since.
    let ctx = move || -> anyhow::Result<usize> {
        let Some(t) = text else {
            return Ok(FALLBACK_CTX);
        };
        let recorded = t.roles.get(t.roles.rulesheet_on);
        let ai = crate::ai_config::ai();
        Ok(ai.text_context(crate::ai_config::AiFeature::Rulesheet, recorded)? as usize)
    };
    let modes_db = db.clone();
    super::register_weekly(
        sched,
        move || modes_db.list_modes(),
        // Rule 6, once around the whole run (VB M1): on the meeting model the run loads it only
        // with nothing else needing the models, and unloads it after the last mode. The queue
        // itself starts a rulesheet job only after it has been idle for `RULESHEET_IDLE`.
        move || match text {
            // Rule 6: the queues' real quiet time, so E4B never loads while the user
            // dictates (vc-t6-15w-L1); `rulesheet_due` wants `RULESHEET_IDLE` of it.
            // (std to chrono; with no server the idle time is unbounded, so it saturates.)
            Some(t) => match t.life.rulesheet_due(
                chrono::Duration::from_std(t.models.queue_idle()).unwrap_or(chrono::Duration::MAX),
            ) {
                Rulesheet::NotNow => {
                    anyhow::bail!("the text models are busy or off; this rulesheet waits")
                }
                Rulesheet::OnMeeting => {
                    let release: Box<dyn FnOnce() + Send> =
                        Box::new(move || t.life.rulesheet_finished());
                    Ok(Some(release))
                }
                Rulesheet::OnDictation => Ok(None),
            },
            None => Ok(None),
        },
        move |mode| {
            let log_dir = db.docs().join("rulesheet").join(".log");
            whisper_ai::learn::condense_week(
                &db,
                &crate::clock::SystemClock,
                llm.as_ref(),
                mode,
                ctx()?,
                &log_dir,
            )
            .map(|_| ())
        },
    );
}

/// Whether this process registers the global dictation keybind: never in a desktop-suite test
/// instance (rule 7). A free key held by a test copy would start a real dictation there (the mic,
/// a paste into the user's focused app) on a press; the suite drives the session with
/// `Input::Hotkey` instead. Release builds always register (`test_instance` is false there).
fn registers_keybind(test_instance: bool) -> bool {
    !test_instance
}

/// The dictation keybind on its own thread (the registry's presses arrive on a channel). A combo
/// Windows refuses raises the `Keybind` notice; a settings change re-registers it live, which also
/// covers a start that got none (`super::keybind`, t6-20).
fn hotkey(app: &AppHandle, tx: Sender<Input>) {
    if !registers_keybind(crate::is_test_instance()) {
        return log::info!("test instance: global keybind not registered");
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("dictation-hotkey".into())
        .spawn(move || {
            // Dictation's key, the voice agent's (t6-31) and the meeting and flag keys
            // (t7-meeting-keys) share one registry; the meetings take their own presses.
            for id in super::keybind::start(&app).iter() {
                let input = match id {
                    HotkeyId::Dictation => Input::Hotkey,
                    HotkeyId::Agent => Input::AgentKey,
                    HotkeyId::Meeting | HotkeyId::Flag => {
                        crate::meeting::keys::on_key(&app, id);
                        continue;
                    }
                };
                if tx.send(input).is_err() {
                    return;
                }
            }
        });
}

/// d197 (vc-t17-paste-M1): the learn worker. Each accepted edit's corrections are learned here,
/// after the paste. What a busy database keeps waiting is retried on the worker's own timer (2 s,
/// doubling to a minute) with no new edit needed, and is kept in a file across a quit, so the
/// next start learns it. Words that finally fail are reported to the person after each step.
fn learn_worker(app: &AppHandle, rx: &Receiver<(u64, Vec<(String, String)>)>, fwd: &Sender<Input>) {
    use super::learn_queue::{next_retry, LearnQueue};
    let file = learn_waiting_file();
    // Turning learning off forgets this file at once (`note_learning_off`).
    let _ = super::learn_queue::WAITING_PATH.set(file.clone());
    let mut queue = LearnQueue::default();
    match queue.restore(&file) {
        Ok(0) => {}
        Ok(n) => log::info!("dictation: {n} correction(s) left waiting by the last run wait again"),
        Err(e) => {
            log::warn!(
                "dictation: the corrections left waiting by the last run couldn't be read: {e:#}"
            );
            not_saved(
                app,
                "The words waiting to be learned from the last session weren't saved to your word list"
                    .into(),
                format!("{e:#}"),
            );
        }
    }
    let mut wait: Option<Duration> = None;
    let mut save_failed = false;
    loop {
        wait = (queue.waiting() > 0).then(|| next_retry(wait));
        let next = match wait {
            Some(d) => rx.recv_timeout(d),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let report = match next {
            Ok((job, fixes)) => Some(learn_in_background(app, &mut queue, job, fixes)),
            Err(RecvTimeoutError::Timeout) => {
                retry_in_background(app, &mut queue);
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        report_lost_words(app, queue.take_lost());
        keep_waiting(app, &mut queue, &file, &mut save_failed);
        if let Some(report) = report {
            if fwd.send(report).is_err() {
                return;
            }
        }
    }
}

/// Where the learn worker keeps what waits across a quit: the app's data folder.
fn learn_waiting_file() -> std::path::PathBuf {
    crate::store::user_data_dir().join(super::learn_queue::WAITING_FILE)
}

/// d198: tells the person a take ended before their words and modes loaded, so it used the
/// default mode and none of their words. A load that keeps failing has its own notice
/// (vb-snapL3-L1, `notices::words_load_failing`).
fn words_not_loaded(app: &AppHandle) {
    crate::notices::raise_without_overlay(
        app,
        crate::notices::Notice::new(
            crate::notices::NoticeCode::WordsNotLoaded,
            crate::notices::NoticeSource::Dictation,
        ),
    );
}

/// d197 (vc-t17-snap-M2): where the store worker keeps its writes still waiting for a busy database
/// across a quit: the app's data folder, beside the learns' file.
fn store_waiting_file() -> std::path::PathBuf {
    crate::store::user_data_dir().join(super::store_view::WAITING_FILE)
}

/// The timer's retry of what waits: the switches are read again, and a failed read leaves it
/// waiting for the next retry.
fn retry_in_background(app: &AppHandle, queue: &mut super::learn_queue::LearnQueue) {
    let Some(db) = app.state::<StoreState>().0.get().cloned() else {
        return;
    };
    match crate::ipc::settings::words_learning_of(&db) {
        Ok(switches) => {
            let learning = super::learn_queue::Learning::now(switches.from_drafts);
            queue.retry_waiting(&db, learning);
        }
        Err(e) => log::warn!(
            "dictation: the learning switches didn't load; the waiting corrections wait: {e:#}"
        ),
    }
}

/// Keeps what waits in its file. A failed write is told once (until a write works again): the
/// words would be lost if Whisper closed now.
fn keep_waiting(
    app: &AppHandle,
    queue: &mut super::learn_queue::LearnQueue,
    file: &std::path::Path,
    save_failed: &mut bool,
) {
    match queue.save(file, super::learn_queue::learning_offs) {
        Ok(()) => *save_failed = false,
        Err(e) => {
            log::warn!(
                "dictation: the waiting corrections couldn't be kept for the next start: {e:#}"
            );
            if !std::mem::replace(save_failed, true) {
                let cause = format!(
                    "they wait for a busy database, and couldn't be kept in case Tellwright closes: {e:#}"
                );
                let lost: Vec<super::learn_queue::Lost> = queue
                    .waiting_words()
                    .into_iter()
                    .map(|word| super::learn_queue::Lost {
                        word,
                        cause: cause.clone(),
                    })
                    .collect();
                if let Some((what, cause)) = super::learn_queue::lost_notice(&lost) {
                    not_saved(app, what, cause);
                }
            }
        }
    }
}

/// d197: one accepted edit's learns, on the learn worker: each correction through the learn-busy
/// queue (a busy database keeps it waiting for the retry), and the session gets what was taught
/// for its notices. With no store yet, or switches that can't be read, the corrections wait,
/// untried, for the retry (vc-t17-paste-M1): never dropped with only a log line.
fn learn_in_background(
    app: &AppHandle,
    queue: &mut super::learn_queue::LearnQueue,
    job: u64,
    fixes: Vec<(String, String)>,
) -> Input {
    let mut taught = Vec::new();
    let mut ask = false;
    let source = crate::ipc::settings::WordSource::Draft;
    let Some(db) = app.state::<StoreState>().0.get().cloned() else {
        log::info!("dictation: the store isn't open yet; an edit's corrections wait");
        queue.wait_all(fixes, source, chrono::Utc::now());
        return Input::Learned { job, taught, ask };
    };
    match crate::ipc::settings::words_learning_of(&db) {
        Ok(switches) => {
            // The switch first, then the off count (vc-t17-learn-L1).
            let learning = super::learn_queue::Learning::now(switches.from_drafts);
            for (heard, text) in fixes {
                let now = chrono::Utc::now();
                let t = match queue.learn(&db, learning, &heard, &text, source, now) {
                    Some(Learned::Suggested(id)) => Taught { id, active: false },
                    Some(Learned::Activated(id)) => Taught { id, active: true },
                    Some(Learned::Known(_) | Learned::Refused) | None => continue,
                };
                taught.push((t, heard, text));
            }
            // Held until the after-paste reader (W6) exists: never ask for what can't run
            // (VB t10-3 L11).
            ask = AFTER_PASTE_READER && !taught.is_empty() && switches.after_paste.is_none();
        }
        Err(e) => {
            log::warn!(
                "dictation: the learning switches didn't load; an edit's corrections wait: {e:#}"
            );
            queue.wait_all(fixes, source, chrono::Utc::now());
        }
    }
    Input::Learned { job, taught, ask }
}

/// d197: words whose learn finally failed (dropped at the queue's cap, or another error) are never
/// lost in silence: one notice per report, in fe1's words (`learn_queue::lost_notice`).
fn report_lost_words(app: &AppHandle, lost: Vec<super::learn_queue::Lost>) {
    if let Some((what, cause)) = super::learn_queue::lost_notice(&lost) {
        not_saved(app, what, cause);
    }
}

/// d197: tells the person what wasn't saved, and why: fe1's `notices::write_failed`, one call per
/// report (`what` is the user's sentence, "The word W wasn't saved to your word list").
fn not_saved(app: &AppHandle, what: String, cause: String) {
    crate::notices::write_failed(app, what, cause);
}

/// vc-hunt-L15: the picked mic that isn't there, as already told: the notice comes once while it
/// stays missing, not on every dictation.
#[derive(Default)]
struct MissingMic(Option<String>);

impl MissingMic {
    /// The notice for a take that didn't find `stored`, unless it was already told. Its detail
    /// names the mic only when a name is stored: a device id means nothing to a person.
    fn tell(&mut self, stored: &str) -> Option<crate::notices::Notice> {
        use crate::notices::{Notice, NoticeCode, NoticeSource};
        if self.0.as_deref() == Some(stored) {
            return None;
        }
        self.0 = Some(stored.to_string());
        let notice = Notice::new(NoticeCode::MicrophoneNotFound, NoticeSource::Dictation);
        Some(if stored.starts_with("wasapi:") {
            notice
        } else {
            notice.with_detail(format!("{stored} was not found"))
        })
    }

    /// The picked mic opened, or none is picked: the next loss is told again.
    fn found(&mut self) {
        self.0 = None;
    }
}

/// What the session needs from the running app.
struct AppEnv {
    app: AppHandle,
    models: Arc<Models>,
    tx: Sender<Input>,
    hook: Option<EnterHook>,
    esc_tx: Sender<()>,
    /// Shift+Esc while the voice agent listens (t6-31): Stop all.
    stop_tx: Sender<()>,
    listening: Option<Listening>,
    /// The take under way is the voice agent's: the agent icon hears its level too.
    agent_take: bool,
    /// Work-mode holds go through one worker in order: `WorkMode::hold` waits on the switching
    /// lock, held for the whole model load, and the session thread must never wait on it (VB F-M1).
    holds: Sender<bool>,
    /// The text models' side of a dictation opening and closing (the keybind's rule 3, the open
    /// session) on a worker of its own: it can start a model, and a hold or release never queues
    /// behind that (Dict Backend L2).
    text_sessions: Sender<bool>,
    /// d197: accepted edits' corrections go to the learn worker, after the paste.
    learns: Sender<(u64, Vec<(String, String)>)>,
    /// d197 (vb-pf-M1): what the session reads from the store, in memory (`store_view`).
    view: StoreView,
    /// d197: the session's other writes (use counts, comments, modes, kept dictations), run by
    /// the store worker after the paste.
    writes: Sender<StoreJob>,
    /// vc-hunt-L15.
    missing_mic: std::sync::Mutex<MissingMic>,
}

/// Audio kept while the streamer is still loading (work mode just turned on), so the first words
/// aren't lost (VB F-M1): up to this many 16 kHz samples (30 s).
const EARLY_AUDIO_MAX: usize = 30 * 16_000;
/// The silence pushed at Enter so the streamer ends the segment under way (VB F-M4).
const FLUSH_SILENCE: usize = 16_000 * 8 / 10;

struct Listening {
    stop: Arc<AtomicBool>,
    mic: crate::audio::mic::Mic,
}

impl AppEnv {
    fn new(app: AppHandle, models: Arc<Models>, tx: Sender<Input>) -> AppEnv {
        let (esc_tx, esc_rx) = unbounded::<()>();
        let esc_fwd = tx.clone();
        let _ = std::thread::Builder::new()
            .name("dictation-esc".into())
            .spawn(move || {
                for () in esc_rx.iter() {
                    if esc_fwd.send(Input::Esc).is_err() {
                        return;
                    }
                }
            });
        let (stop_tx, stop_rx) = unbounded::<()>();
        let stop_fwd = tx.clone();
        let _ = std::thread::Builder::new()
            .name("dictation-stop-all".into())
            .spawn(move || {
                for () in stop_rx.iter() {
                    if stop_fwd.send(Input::StopAll).is_err() {
                        return;
                    }
                }
            });
        let (holds, hold_rx) = unbounded::<bool>();
        let wm = app.state::<WorkMode>().inner().clone();
        let _ = std::thread::Builder::new()
            .name("dictation-hold".into())
            .spawn(move || {
                for on in hold_rx.iter() {
                    if on {
                        wm.hold(HOLD);
                        wm.touch();
                    } else {
                        wm.release(HOLD);
                    }
                }
            });
        let (text_sessions, text_rx) = unbounded::<bool>();
        let m = models.clone();
        let _ = std::thread::Builder::new()
            .name("dictation-text".into())
            .spawn(move || {
                for on in text_rx.iter() {
                    let Ok(text) = app_text() else { continue };
                    // Rule 3: in a meeting (or while its summary is pending) the keybind loads the
                    // dictation model, or says why not, and the session offers the plain words.
                    // Here, off the session thread: the load can take a moment.
                    *lock(&m.keybind_note) = match on.then(|| text.life.keybind()) {
                        Some(Keybind::LowMemory) => Some(
                            "not enough memory for the dictation model during the meeting".into(),
                        ),
                        Some(Keybind::Failed(why)) => Some(why),
                        Some(Keybind::Ready) | None => None,
                    };
                    text.life.dictation_session(on);
                }
            });
        // d197: the learns run here, never between Enter and the paste. The worker owns the
        // learn-busy queue: a busy database keeps a correction waiting for a retry.
        let (learns, learn_rx) = unbounded::<(u64, Vec<(String, String)>)>();
        let learn_app = app.clone();
        let learn_fwd = tx.clone();
        let _ = std::thread::Builder::new()
            .name("dictation-learn".into())
            .spawn(move || learn_worker(&learn_app, &learn_rx, &learn_fwd));
        // d197 (vb-pf-M1): the store worker keeps the session's snapshot and runs its writes.
        let view = StoreView::default();
        let (writes, write_rx) = unbounded::<StoreJob>();
        let store_app = app.clone();
        let store_view = view.clone();
        let _ = std::thread::Builder::new()
            .name("dictation-store".into())
            .spawn(move || {
                let told = store_app.clone();
                let cold_app = store_app.clone();
                let loaded_app = store_app.clone();
                super::store_view::run_worker(
                    move || store_app.state::<StoreState>().0.get().cloned(),
                    store_view,
                    write_rx,
                    Some(store_waiting_file()),
                    move |what, cause| not_saved(&told, what, cause),
                    // vc-t17-snap-L3: a load that keeps failing (not busy) is told once, in its
                    // own words (vb-snapL3-L1), never the cold start's.
                    move |cause| {
                        crate::notices::raise_without_overlay(
                            &cold_app,
                            crate::notices::words_load_failing(cause),
                        )
                    },
                    // vb-snapL3-L2: once a load works, that notice is no longer true.
                    move || {
                        crate::notices::clear_matching(
                            &loaded_app,
                            crate::notices::NoticeSource::Dictation,
                            Some(crate::notices::NoticeCode::WordsLoadFailing),
                        )
                    },
                )
            });
        AppEnv {
            app,
            models,
            tx,
            hook: None,
            esc_tx,
            stop_tx,
            listening: None,
            agent_take: false,
            holds,
            text_sessions,
            learns,
            view,
            writes,
            missing_mic: Default::default(),
        }
    }

    /// The snapshot for the session's reads. Never waits on the database; says in the log when it
    /// is a cold start (no custom words, the default mode) or behind a write still loading.
    fn snap(&self) -> Arc<super::store_view::Snap> {
        let snap = self.view.current();
        if !snap.loaded {
            log::info!(
                "dictation: the store isn't loaded yet; the take reads its words and mode again when it ends (d198)"
            );
        } else if self.db().is_some_and(|db| db.changes() != snap.changes) {
            log::info!(
                "dictation: the store changed and is reloading; this take uses what was read last"
            );
        }
        snap
    }

    /// Hands a write to the store worker.
    fn write_later(&self, job: StoreJob) {
        if self.writes.send(job).is_err() {
            log::warn!("dictation: the store worker has stopped; a write wasn't made");
        }
    }

    fn db(&self) -> Option<Db> {
        self.app.state::<StoreState>().0.get().cloned()
    }

    fn wm(&self) -> WorkMode {
        self.app.state::<WorkMode>().inner().clone()
    }

    /// Opens the picked mic (t6-23, `audio::mic::open_picked`): what's stored first, so an id opens
    /// with no device scan. Settings used to save the mic's name: a name only one device has is
    /// opened by its id, which is then stored; a mic that isn't found (unplugged, or a name several
    /// devices share) gives the Windows default and a notice, never a silent "No microphone".
    fn open_mic(&self) -> anyhow::Result<crate::audio::mic::Mic> {
        use crate::audio::mic::{mic_inputs, open_picked, Mic, Picked};
        use crate::notices::{NoticeCode, NoticeSource};
        // Windows' privacy switches first (d150 fix 1): a clear Deny shows the permission card,
        // whatever WASAPI would do (refuse the stream, or feed silence). A desktop-tests test
        // instance never opens a real device (`Mic::start` plays a file), so it reads no switch.
        #[cfg(target_os = "windows")]
        {
            #[cfg(feature = "desktop-tests")]
            let replays_a_file = crate::is_test_instance();
            #[cfg(not(feature = "desktop-tests"))]
            let replays_a_file = false;
            if !replays_a_file {
                let status = crate::commands::audio::get_windows_microphone_permission_status();
                if let Some(e) = crate::audio::mic::privacy_block(&status) {
                    return Err(e);
                }
            }
        }
        let mut settings = crate::settings::get_settings(&self.app);
        let stored = settings.selected_microphone.clone();
        let (mic, picked) = open_picked(stored.as_deref(), Mic::start, mic_inputs);
        match &picked {
            Picked::Migrated(id) => {
                log::info!(
                    "dictation: the microphone setting {stored:?} is now stored by its device id"
                );
                settings.selected_microphone = Some(id.clone());
                crate::settings::write_settings(&self.app, settings);
                crate::tray::rebuild_tray_menu(&self.app);
                crate::commands::audio::tell_mic_changed(&self.app);
            }
            Picked::Missing => {
                log::warn!("dictation: the microphone {stored:?} was not found; using the default");
                // Not the overlay's: the dictation goes on, on the default mic.
                let told = self
                    .missing_mic
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .tell(stored.as_deref().unwrap_or_default());
                if let Some(notice) = told {
                    crate::notices::raise_without_overlay(&self.app, notice);
                }
            }
            Picked::Default | Picked::AsStored => {}
        }
        if mic.is_ok() && picked != Picked::Missing {
            self.missing_mic
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .found();
            crate::notices::clear_matching(
                &self.app,
                NoticeSource::Dictation,
                Some(NoticeCode::MicrophoneNotFound),
            );
        }
        mic
    }
}
impl Env for AppEnv {
    fn emit(&mut self, e: OverlayEvent) {
        if let OverlayEvent::Commenting { on } = e {
            self.app
                .state::<DictationState>()
                .commenting
                .store(on, Ordering::Release);
        }
        // The tray follows the session: listening, drafting, or idle.
        use crate::tray::{set_tray_state, TrayIconState};
        match &e {
            OverlayEvent::Show { .. } => set_tray_state(&self.app, TrayIconState::Recording),
            OverlayEvent::Loading | OverlayEvent::DraftChunk { .. } => {
                set_tray_state(&self.app, TrayIconState::Transcribing)
            }
            OverlayEvent::Hide | OverlayEvent::Error { .. } | OverlayEvent::Inserted { .. } => {
                set_tray_state(&self.app, TrayIconState::Idle)
            }
            _ => {}
        }
        // Held while a new overlay page loads (t6-21).
        crate::windows::overlay_gate::emit(&self.app, e);
    }

    fn capture(&mut self) -> Target {
        crate::input::focus::capture()
    }

    fn overlay_hwnd(&mut self) -> Option<isize> {
        self.app
            .get_webview_window("overlay")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as isize)
    }

    fn show(&mut self, placement: Placement, rect: Option<Rect>) -> anyhow::Result<()> {
        use crate::windows::{show, Placement as At, Win};
        let at = match (placement, rect) {
            (Placement::Over, Some(r)) => At::Over(r),
            _ => At::Centered,
        };
        let app = self.app.clone();
        guarded(move || show(&app, Win::Overlay, at))
    }

    fn hide(&mut self) {
        let app = self.app.clone();
        let _ = guarded(move || {
            crate::windows::hide(&app, crate::windows::Win::Overlay);
            Ok(())
        });
    }

    fn set_focusable(&mut self, on: bool) {
        let app = self.app.clone();
        let _ = guarded(move || {
            crate::windows::set_focusable(&app, crate::windows::Win::Overlay, on);
            Ok(())
        });
    }

    fn focus_overlay(&mut self) -> bool {
        let hwnd = self
            .app
            .get_webview_window("overlay")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as isize)
            .unwrap_or(0);
        // Only asks Windows: no F24, input attachment or shell switch, which are for the saved
        // target at the user's keybind (chief of staff's ruling on VB r3-F1).
        let ok = crate::input::focus::set_foreground_only(hwnd);
        if !ok {
            log::info!("dictation: Windows kept the foreground; the overlay asks for a click");
        }
        ok
    }

    fn speech_ready(&mut self) -> bool {
        lock(&self.models.streamer).is_some()
    }

    fn focus_target(&mut self, t: &Target) {
        // Only the window captured at the keybind, and only if it is still that window.
        if crate::input::focus::same_window(t) && !crate::input::focus::set_foreground_only(t.hwnd)
        {
            log::warn!("dictation: focus could not go back to {}", t.exe);
        }
    }

    fn arm_enter(&mut self) -> bool {
        self.hook = None;
        let (enter_tx, enter_rx) = unbounded::<()>();
        match EnterHook::arm(enter_tx) {
            Ok(hook) => {
                let fwd = self.tx.clone();
                let _ = std::thread::Builder::new()
                    .name("dictation-enter".into())
                    .spawn(move || {
                        for () in enter_rx.iter() {
                            if fwd.send(Input::Enter).is_err() {
                                return;
                            }
                        }
                    });
                self.hook = Some(hook);
                true
            }
            Err(e) => {
                log::warn!("dictation: the Enter hook did not arm: {e:#}");
                false
            }
        }
    }

    fn enter_alive(&mut self) -> bool {
        self.hook.as_ref().is_some_and(|h| h.alive())
    }

    fn set_esc(&mut self, on: bool) {
        if let Some(h) = &self.hook {
            h.set_esc(on.then(|| self.esc_tx.clone()));
        }
    }

    fn set_stop(&mut self, on: bool) {
        if let Some(h) = &self.hook {
            h.set_stop(on.then(|| self.stop_tx.clone()));
        }
    }

    fn disarm_enter(&mut self) {
        self.hook = None;
    }

    fn for_agent(&mut self, agent: bool) {
        self.agent_take = agent;
    }

    fn listen(&mut self, on: bool) -> anyhow::Result<()> {
        if let Some(l) = self.listening.take() {
            l.stop.store(true, Ordering::Release);
        }
        if !on {
            end_take(&self.models.streamer, &self.models.speech);
            return Ok(());
        }
        self.models.speech.open();
        let mic = self.open_mic()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (frames, levels) = (mic.frames(), mic.levels());
        let (m, s) = (self.models.clone(), stop.clone());
        std::thread::Builder::new()
            .name("dictation-mic".into())
            .spawn(move || {
                let mut early: Vec<f32> = Vec::new();
                while !s.load(Ordering::Acquire) {
                    match frames.recv_timeout(Duration::from_millis(100)) {
                        Ok(f) => {
                            if !feed_frame(&m.streamer, &s, &mut early, &f.pcm) {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })?;
        let (app, s) = (self.app.clone(), stop.clone());
        let agent = self.agent_take;
        std::thread::Builder::new()
            .name("dictation-levels".into())
            .spawn(move || {
                let mut wave = std::collections::VecDeque::with_capacity(WAVE_BUCKETS);
                while !s.load(Ordering::Acquire) {
                    match levels.recv_timeout(Duration::from_millis(100)) {
                        Ok(l) => {
                            if wave.len() == WAVE_BUCKETS {
                                wave.pop_front();
                            }
                            wave.push_back(l);
                            if agent {
                                crate::windows::icon_mic(&app, Some(l));
                            }
                            let buckets: Vec<f32> = wave.iter().copied().collect();
                            let _ = app.emit_to(
                                OVERLAY_LABEL,
                                crate::audio::mic::MIC_LEVEL_EVENT,
                                buckets,
                            );
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                if agent {
                    crate::windows::icon_mic(&app, None);
                }
            })?;
        self.listening = Some(Listening { stop, mic });
        Ok(())
    }

    fn mic_silent(&mut self) -> bool {
        self.listening
            .as_ref()
            .is_some_and(|l| l.mic.whole_take_silent())
    }

    fn insert(&mut self, t: &Target, text: &str) -> anyhow::Result<Inserted> {
        self.app.state::<DictationState>().remember(text);
        // vb-hunt-d-M5: a clipboard not put back after the paste is told to the user.
        let app = self.app.clone();
        crate::input::insert::insert_reporting(
            t,
            text,
            std::sync::Arc::new(move |why| crate::notices::clipboard_not_restored(&app, why)),
        )
    }

    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
        self.app.state::<DictationState>().remember(text);
        crate::input::insert::to_clipboard(text)
    }

    fn work(&mut self) -> WmState {
        self.wm().state()
    }

    fn request_work(&mut self, feature: &str) {
        self.wm().request(feature);
    }

    fn hold_work(&mut self, on: bool) {
        self.models.take_open.store(on, Ordering::SeqCst);
        let _ = self.holds.send(on);
        let _ = self.text_sessions.send(on);
        // While a dictation is open no meeting or rulesheet job starts, on either model (the queue
        // rules across both servers).
        if let Ok(text) = app_text() {
            text.models.set_dictation_open(on);
        }
    }

    fn llm_ready(&mut self) -> bool {
        app_text().is_ok_and(|text| text.life.ready(Role::Dictation))
    }

    fn llm_failed(&mut self) -> Option<String> {
        let text = match app_text() {
            Ok(text) => text,
            Err(why) => return Some(why),
        };
        if let Some(why) = lock(&self.models.keybind_note).clone() {
            return Some(why);
        }
        // Its load failed, or it started, then died or never answered its health check (VB F-M2).
        text.life.failed(Role::Dictation)
    }

    fn flush_speech(&mut self) -> Option<u64> {
        let mut st = lock(&self.models.streamer);
        let st = st.as_mut()?;
        st.push(&vec![0.0; FLUSH_SILENCE]);
        let id = DECODED | self.models.speech.asked.fetch_add(1, Ordering::AcqRel);
        st.ask_decoded(id);
        Some(id)
    }

    fn begin_pass(&mut self) -> Option<Box<dyn Pass>> {
        super::pass::begin(&self.models.final_pass, &self.models.streamer)
    }

    fn begin_pass_on(&mut self, recording: Recording) -> Option<Box<dyn Pass>> {
        super::pass::again(&self.models.final_pass, &self.models.streamer, recording)
    }

    /// What is loaded says it; before that, the choice.
    fn live_words(&mut self) -> bool {
        match lock(&self.models.streamer).as_ref() {
            Some(st) => st.has_words(),
            None => speech_choice::live_words(),
        }
    }

    fn pass_budget(&mut self) -> Budget {
        if lock(&self.models.final_pass)
            .as_ref()
            .is_some_and(|p| p.tells())
        {
            speech_choice::ADDRESS_BUDGET
        } else {
            Budget::DEFAULT
        }
    }

    fn final_speech_result(&mut self, trouble: Option<&str>) {
        speech_choice::tell(&self.app, trouble);
    }

    /// Decision 67 as ruled (VB LM-M2): only the user's own Settings switch. Off, any captures left
    /// are deleted now (VB LM-M1).
    /// d197: from the snapshot. Off, the store worker deletes any captures left; on, the worker
    /// writes the capture only if the switch is still on then (Planner 1b).
    fn debug_capturing(&mut self) -> bool {
        let snap = self.snap();
        let on = snap.keep;
        if snap.clears_captures() {
            self.write_later(StoreJob::ClearCaptures {
                dir: super::live_miss::folder(),
            });
        }
        on
    }

    fn debug_capture(&mut self, mut c: whisper_ai::rewrite::capture::Capture) {
        c.build = format!(
            "{} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("WHISPER_BUILD_ID").unwrap_or("dev")
        );
        c.model = app_text()
            .ok()
            .map(|text| crate::ai_config::writing_model(&text.roles.dictation));
        // Written by the store worker, which logs only that it was (never its words).
        self.write_later(StoreJob::Capture {
            c: Box::new(c),
            dir: super::live_miss::folder(),
        });
    }

    fn store_loaded(&mut self) -> bool {
        self.view.current().loaded
    }

    fn store_not_loaded(&mut self) {
        // Never a dictated word: only that the defaults were used, and how long the take waited.
        log::warn!(
            "dictation: the words and modes weren't loaded {} ms after the take ended; it used the default mode and no custom words (d198)",
            super::session::STORE_WAIT.as_millis()
        );
        // vc-t17-snap-L3: told once per spell without a load, never once per take.
        if !self.view.cold_notice() {
            return;
        }
        // Off this thread: raising refreshes the tray (vb-d197-M1).
        let app = self.app.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("dictation-words-not-loaded".into())
            .spawn(move || words_not_loaded(&app))
        {
            log::warn!("dictation: the words-not-loaded notice wasn't raised: {e}");
        }
    }

    fn mode_for(&mut self, t: &Target) -> String {
        let snap = self.snap();
        crate::input::foreground::guess_mode(&snap.table, &t.exe, &t.title)
    }

    fn rules(&mut self, mode: &str) -> String {
        self.db()
            .and_then(|db| db.rulesheet(mode).ok())
            .unwrap_or_default()
    }

    fn comments(&mut self, mode: &str) -> Vec<Comment> {
        self.view.current().comments(mode)
    }

    /// d197: seen at once by this session's reads, written by the store worker (a final failure
    /// is told, never only logged).
    fn add_comment(&mut self, mode: &str, c: Comment) {
        self.view.note_comment(mode, c.clone());
        self.write_later(StoreJob::AddComment {
            mode: mode.to_string(),
            c,
        });
    }

    fn known_modes(&mut self) -> Vec<String> {
        self.view.current().modes.clone()
    }

    /// From the snapshot (`mode_for`, just before it at a take's start, logged a cold start).
    fn words(&mut self) -> Lexicon {
        self.view.current().lexicon.clone()
    }

    /// d258: the user's "Write numbers as digits" setting (unset is on), read from the cached settings
    /// when a take starts; never whisper.db.
    fn write_numbers(&mut self) -> bool {
        write_numbers_of(&crate::settings::get_settings(&self.app))
    }

    fn learn_later(&mut self, job: u64, fixes: Vec<(String, String)>) {
        if self.learns.send((job, fixes)).is_err() {
            log::warn!(
                "dictation: the learn worker has stopped; an edit's corrections weren't learned"
            );
        }
    }

    /// d197 (vb-d197a-M1): handed to the agent's own thread; this session never waits for the
    /// agent's lock. A send that finally fails is told with its words (`agent::send_voice_job`).
    fn send_agent(&mut self, text: &str) -> anyhow::Result<()> {
        crate::agent::send_voice_job(&self.app, text);
        Ok(())
    }

    /// t6-32's Stop all (decision 71): every job stopped and every ask denied; the count is both.
    /// d204: made here without touching the agent, run on the session's worker; a failure is told
    /// through `write_failed` (`agent::voice_stopper`).
    fn agent_stopper(&mut self) -> super::session::AgentStop {
        crate::agent::voice_stopper(&self.app)
    }

    /// d197 (vb-pf-M1): counted by the store worker, after the paste.
    fn words_used(&mut self, ids: &[i64]) {
        if ids.is_empty() {
            return;
        }
        self.write_later(StoreJob::WordsUsed {
            ids: ids.to_vec(),
            at: chrono::Utc::now(),
        });
    }

    /// d197: seen at once by this session's reads, created by the store worker.
    fn ensure_mode(&mut self, mode: &str) {
        self.view.note_mode(mode);
        self.write_later(StoreJob::EnsureMode {
            mode: mode.to_string(),
        });
    }

    fn now(&mut self) -> Instant {
        Instant::now()
    }

    fn now_utc(&mut self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
}

/// Runs a window call, turning a panic (a stub, a closed window) into an error.
fn guarded(f: impl FnOnce() -> anyhow::Result<()>) -> anyhow::Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the overlay window call panicked")))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    /// vc-hunt-L15: told once while it stays missing; again after it was back, or for another mic.
    /// With live words off the pass is the only text a take gets, so a pass turned off in the
    /// settings still loads; a chosen window and model stay as they are.
    #[test]
    fn with_live_words_off_there_is_always_a_final_pass() {
        let (window, model) = super::recorded_pass_choice(None);
        assert_eq!(window, super::Window::Whole);
        assert_eq!(model, super::Window::Whole.default_model());
        let set = (super::Window::Whole, "v3".to_string());
        assert_eq!(super::recorded_pass_choice(Some(set.clone())), set);
    }

    /// A pass at an address loads no model, and its failures reach the user, live words or not.
    #[test]
    fn a_final_pass_at_an_address_is_there_at_once_and_tells() {
        for live in [true, false] {
            assert!(super::final_pass_at_an_address(live).unwrap().tells());
        }
    }

    #[test]
    fn a_missing_mic_is_told_once_while_it_stays_missing() {
        let mut told = super::MissingMic::default();
        assert!(told.tell("Yeti").is_some(), "the first take says so");
        assert!(told.tell("Yeti").is_none(), "the next take doesn't");
        assert!(
            told.tell("Headset").is_some(),
            "another mic is its own news"
        );
        told.found();
        assert!(
            told.tell("Headset").is_some(),
            "lost again after it was back"
        );
    }

    /// vc-hunt-L15: a device id means nothing to a person, so only a name is shown.
    #[test]
    fn a_missing_mic_notice_never_shows_a_device_id() {
        let id = "wasapi:{0.0.1.00000000}.{5f1a}";
        let notice = super::MissingMic::default().tell(id).unwrap();
        assert_eq!(notice.detail, None, "no raw id");
        let named = super::MissingMic::default().tell("Yeti").unwrap();
        assert_eq!(named.detail.as_deref(), Some("Yeti was not found"));
    }

    /// vc-hunt-M4-L1: what a test feeds speech to, in place of the streamer: what it got, in order.
    #[derive(Default)]
    struct Fed(Vec<String>);

    impl super::SpeechFeed for Fed {
        fn push(&mut self, pcm: &[f32]) {
            self.0.push(format!("audio {}", pcm.len()));
        }
        fn mark(&mut self, id: u64) {
            self.0.push(format!("mark {id}"));
        }
    }

    /// vc-hunt-M4-L1: a take's end closes the gate, flushes the open segment, then queues the
    /// cut's mark, in that order; with no streamer it takes no cut, so the gate never waits for
    /// a mark nothing will answer.
    #[test]
    fn vc_hunt_m4_l1_a_take_s_end_flushes_then_queues_the_cut() {
        use super::*;
        let gate = SpeechGate::default();
        gate.open();
        let streamer = Mutex::new(Some(Fed::default()));
        end_take(&streamer, &gate);
        let fed = streamer.lock().unwrap().take().unwrap().0;
        assert_eq!(
            fed,
            [format!("audio {FLUSH_SILENCE}"), "mark 1".to_string()],
            "the flush goes before the cut's mark"
        );
        assert!(!gate.passes(1), "the take's end closes the gate");
        gate.open();
        assert!(!gate.passes(0), "nothing passes until the mark is answered");
        assert!(gate.passes(1));

        let none = Mutex::new(None::<Fed>);
        let quiet = SpeechGate::default();
        end_take(&none, &quiet);
        quiet.open();
        assert!(quiet.passes(0), "no streamer: no cut to wait for");
    }

    /// vc-hunt-M4-L1: a mic frame that reaches the streamer after its take stopped is never fed
    /// (it would land after the cut's mark), and the mic thread ends; while the streamer loads,
    /// frames are kept for it.
    #[test]
    fn vc_hunt_m4_l1_a_frame_after_the_take_stopped_is_never_fed() {
        use super::*;
        let streamer = Mutex::new(Some(Fed::default()));
        let stop = AtomicBool::new(false);
        let mut early = Vec::new();
        assert!(feed_frame(&streamer, &stop, &mut early, &[0.1; 160]));
        stop.store(true, Ordering::Release);
        assert!(
            !feed_frame(&streamer, &stop, &mut early, &[0.1; 320]),
            "a stopped take ends its mic thread"
        );
        let fed = streamer.lock().unwrap().take().unwrap().0;
        assert_eq!(fed, ["audio 160"], "nothing of a stopped take is fed");

        let loading = Mutex::new(None::<Fed>);
        let go = AtomicBool::new(false);
        let mut early = Vec::new();
        assert!(feed_frame(&loading, &go, &mut early, &[0.1; 160]));
        assert_eq!(early.len(), 160, "kept while the streamer loads");
        *loading.lock().unwrap() = Some(Fed::default());
        assert!(feed_frame(&loading, &go, &mut early, &[0.1; 320]));
        let fed = loading.lock().unwrap().take().unwrap().0;
        assert_eq!(fed, ["audio 160", "audio 320"], "the kept start first");
    }

    /// vb-hunt-d-M4: Esc cancels a take while the decoder is behind (it still holds that take's
    /// audio), and the next take opens before the decoder reaches the cut. The cancelled take's
    /// Final, decoded late, never reaches the next take: speech passes only once the decoder has
    /// answered the cut's mark, so everything decoded from before the cut is dropped.
    #[test]
    fn vb_hunt_d_m4_a_cancelled_take_s_words_never_reach_the_next_take() {
        use super::*;
        use whisper_ai::speech::SpeechEvent;
        let gate = Arc::new(SpeechGate::default());
        let (events, heard) = unbounded::<SpeechEvent>();
        let (to_session, session) = unbounded::<Input>();
        let forward = {
            let gate = gate.clone();
            std::thread::spawn(move || forward_speech(&heard, &gate, &to_session))
        };
        let wait = Duration::from_secs(10);

        gate.open();
        let first = SpeechEvent::Partial {
            text: "the first take".into(),
        };
        events.send(first.clone()).unwrap();
        assert_eq!(session.recv_timeout(wait), Ok(Input::Speech(first)));

        // Esc: the take is cancelled, and the cut's mark goes to the decoder after its flush.
        gate.close();
        let mark = gate.cut();
        // A quick press opens the next take before the decoder gets there.
        gate.open();
        events
            .send(SpeechEvent::Final {
                text: "the first take".into(),
                start_ms: 0,
                end_ms: 900,
            })
            .unwrap();
        events.send(SpeechEvent::Mark { id: mark }).unwrap();
        let next = SpeechEvent::Final {
            text: "the next take".into(),
            start_ms: 1_700,
            end_ms: 2_600,
        };
        events.send(next.clone()).unwrap();
        drop(events);
        forward.join().unwrap();

        let reached: Vec<Input> = session.try_iter().collect();
        assert_eq!(
            reached,
            vec![Input::Speech(next)],
            "the cancelled take's words reached the next take"
        );
    }

    /// Enter's mark reaches the session after the words before it, and is no cut: the take's words go
    /// on coming. Once the take is cut, a mark it asked for is dropped with its words.
    #[test]
    fn enters_mark_follows_its_words_and_is_no_cut() {
        use super::*;
        use whisper_ai::speech::SpeechEvent;
        let gate = SpeechGate::default();
        gate.open();
        let (events, heard) = unbounded::<SpeechEvent>();
        let (to_session, session) = unbounded::<Input>();
        let said = |text: &str| SpeechEvent::Final {
            text: text.into(),
            start_ms: 0,
            end_ms: 900,
        };
        let mark = SpeechEvent::Mark { id: DECODED };
        for ev in [said("flooded until Monday"), mark.clone(), said("and more")] {
            events.send(ev).unwrap();
        }
        drop(events);
        forward_speech(&heard, &gate, &to_session);
        let reached: Vec<Input> = session.try_iter().collect();
        assert_eq!(
            reached,
            [said("flooded until Monday"), mark.clone(), said("and more")]
                .map(Input::Speech)
                .to_vec()
        );

        let (events, heard) = unbounded::<SpeechEvent>();
        gate.close();
        events.send(mark).unwrap();
        drop(events);
        forward_speech(&heard, &gate, &to_session);
        assert!(session.try_recv().is_err(), "a cut take's mark is dropped");
    }

    /// Rule 7 (VB carry): a desktop-suite test instance never takes the global dictation keybind
    /// nor installs the legacy shortcut module's keyboard hook, even with a binding to register;
    /// the app the user runs registers its keybind (the hook: `whisper_keys` tests).
    #[test]
    fn a_test_instance_registers_no_keybind() {
        use crate::shortcut::whisper_keys::no_keyboard_hook;
        let binding = crate::settings::ShortcutBinding {
            id: "transcribe".into(),
            name: String::new(),
            description: String::new(),
            default_binding: "ctrl+space".into(),
            current_binding: "ctrl+space".into(),
        };
        assert_eq!(
            no_keyboard_hook(true, &[binding]),
            Some("test instance: keyboard hook not installed")
        );
        assert!(
            !super::registers_keybind(true),
            "a test instance holds no global key"
        );
        assert!(
            super::registers_keybind(false),
            "the user's app registers its keybind"
        );
    }

    /// d197 (1b) with the words page: a take's words, the by-sound switch and the hotword-only words
    /// come from the session's snapshot; the take never opens whisper.db for them.
    #[test]
    fn a_takes_words_come_from_the_snapshot_never_whisper_db() {
        let src = include_str!("app.rs").replace("\r\n", "\n");
        let start = src
            .find("    fn words(&mut self) -> Lexicon {")
            .expect("words()");
        let end = start + src[start..].find("\n    }\n").expect("its end");
        let body = &src[start..end];
        assert!(!body.contains("db"), "words() reads whisper.db:\n{body}");
        assert!(body.contains("self.view"), "{body}");
    }

    /// d258: a take's answer to "write numbers as digits" is the user's setting (absent = on), read when
    /// the take starts, never from whisper.db.
    #[test]
    fn d258_a_take_writes_numbers_as_the_setting_says_and_on_when_unset() {
        let mut s = crate::settings::get_default_settings();
        assert!(super::write_numbers_of(&s), "unset or default is on");
        s.write_numbers_as_digits = false;
        assert!(!super::write_numbers_of(&s), "the user turned it off");
        s.write_numbers_as_digits = true;
        assert!(super::write_numbers_of(&s));
    }

    /// d258: the Env answer comes from the settings (cached, no database), never whisper.db.
    #[test]
    fn d258_the_envs_numbers_answer_comes_from_the_settings_never_whisper_db() {
        let src = include_str!("app.rs").replace("\r\n", "\n");
        let start = src
            .find("    fn write_numbers(&mut self) -> bool {")
            .expect("write_numbers()");
        let end = start + src[start..].find("\n    }\n").expect("its end");
        let body = &src[start..end];
        assert!(
            !body.contains("db"),
            "write_numbers() reads whisper.db:\n{body}"
        );
        assert!(body.contains("get_settings"), "{body}");
        assert!(body.contains("write_numbers_of"), "{body}");
    }

    /// CoS ruling on VB PP-L1: word boosting turned off means the final pass boosts nothing either
    /// (no hotwords, so no vocabulary file); unset keeps the rung as measured.
    #[test]
    fn word_boosting_off_means_no_hotwords_in_the_pass() {
        assert!(!super::pass_hotwords_on(Some("off")));
        assert!(super::pass_hotwords_on(None), "the measured default");
        assert!(super::pass_hotwords_on(Some("on")));
    }

    /// Decision 105: when the setting turns the pass on, "whole" is the whole clip (Parakeet v2, decision
    /// 94); "off" or a value that isn't a window turns it off, and a named window is kept. (Unset is
    /// off in installer #14's build: `the_final_pass_is_off_unless_the_setting_names_a_window`.)
    #[test]
    fn a_named_window_turns_the_pass_on_as_the_whole_clip() {
        use whisper_ai::speech::final_pass::Window;
        assert_eq!(super::pass_window(Some("whole")), Some(Window::Whole));
        assert_eq!(
            super::pass_window(Some("long:8")),
            Some(Window::Long(8_000))
        );
        assert_eq!(super::pass_window(Some("off")), None);
        assert_eq!(super::pass_window(Some("nonsense")), None);
    }

    /// d165: the pass's settings pick the Parakeet it loads, which is the one the models page
    /// checks: the model setting's, else the window's own (decision 94); none when the pass is
    /// off or its setting can't be read.
    #[test]
    fn the_pass_settings_pick_the_parakeet_it_loads() {
        use whisper_ai::speech::final_pass::Window;
        let read = |v: Option<&str>| Ok::<_, String>(v.map(String::from));
        assert_eq!(
            super::final_pass_choice(read(None), None),
            Some((Window::Whole, "v2".to_string()))
        );
        assert_eq!(
            super::final_pass_choice(read(Some("long:8")), None),
            Some((Window::Long(8_000), "v3".to_string()))
        );
        assert_eq!(
            super::final_pass_choice(read(None), Some("v3".into())),
            Some((Window::Whole, "v3".to_string()))
        );
        assert_eq!(
            super::final_pass_choice(read(Some("off")), Some("v3".into())),
            None
        );
        assert_eq!(
            super::final_pass_choice(Err::<Option<String>, _>("locked"), None),
            None
        );
    }

    /// vc-fr-d165-L1: the models page reads the pass's settings while a write holds the store
    /// (d197), and gets what was committed.
    #[test]
    fn d165_the_models_page_reads_the_pass_settings_while_the_writer_is_held() {
        use whisper_ai::speech::final_pass::Window;
        let (db, _tmp) = crate::store::db::tests::temp_db();
        db.set_setting(super::FINAL_PASS_KEY, "long:8").unwrap();
        let held = db.conn();
        let reader = db.clone();
        let (sent, got) = std::sync::mpsc::channel();
        // Left running if it waits: the test fails on the timeout below.
        std::thread::spawn(move || {
            let read = super::final_pass_on_reader(&reader).map_err(|e| format!("{e:#}"));
            let _ = sent.send(read);
        });
        let read = got.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        assert_eq!(
            read.expect("the models page waited for the held store"),
            Ok(Some((Window::Long(8_000), "v3".to_string())))
        );
    }

    /// vc-fr-d165-L1: a pass setting that can't be read is an error for the models page, never
    /// "the pass is off" (which would hide a missing model).
    #[test]
    fn d165_a_pass_setting_that_cant_be_read_is_an_error_not_off() {
        let (db, _tmp) = crate::store::db::tests::temp_db();
        db.conn()
            .execute_batch("ALTER TABLE settings RENAME TO settings_gone")
            .unwrap();
        let read = super::final_pass_on_reader(&db);
        assert!(read.is_err(), "{read:?}");
    }

    /// Decision 105: one short notice when the accuracy model isn't there or won't load, once per app run,
    /// and cleared when it loads.
    #[test]
    fn the_accuracy_model_notice_is_raised_once_and_cleared_on_load() {
        use super::AccuracyNotice::{Clear, Nothing, Raise};
        assert_eq!(
            super::accuracy_notice(false, false),
            Raise,
            "missing: say so"
        );
        assert_eq!(super::accuracy_notice(false, true), Nothing, "not again");
        assert_eq!(
            super::accuracy_notice(true, true),
            Clear,
            "loaded: take it down"
        );
        assert_eq!(
            super::accuracy_notice(true, false),
            Nothing,
            "loaded, nothing shown"
        );
    }

    /// A setting that can't be read is not "unset": the pass stays off (the live words stand); unset
    /// is the default-on whole-clip pass.
    #[test]
    fn an_unreadable_setting_means_no_pass() {
        use whisper_ai::speech::final_pass::Window;
        assert_eq!(super::pass_window_read::<String>(Err("db".into())), None);
        assert_eq!(
            super::pass_window_read::<String>(Ok(None)),
            Some(Window::Whole)
        );
        assert_eq!(
            super::pass_window_read::<String>(Ok(Some("whole".into()))),
            Some(Window::Whole)
        );
        assert_eq!(
            super::pass_window_read::<String>(Ok(Some("off".into()))),
            None
        );
    }

    /// Decision 107 ("allow memory"): the final pass is ON by default, as the whole clip (Parakeet v2);
    /// "off" or a value that isn't a window turns it off, and a named window is kept.
    #[test]
    fn the_final_pass_is_on_by_default_as_the_whole_clip() {
        use whisper_ai::speech::final_pass::Window;
        assert_eq!(super::pass_window(None), Some(Window::Whole), "unset: on");
        assert_eq!(super::pass_window(Some("")), None);
        assert_eq!(super::pass_window(Some("off")), None);
        assert_eq!(super::pass_window(Some("on")), None, "not a window");
        assert_eq!(super::pass_window(Some("whole")), Some(Window::Whole));
        assert_eq!(
            super::pass_window(Some("long:8")),
            Some(Window::Long(8_000))
        );
        assert_eq!(super::pass_window(Some("segment")), Some(Window::Segment));
    }

    /// CoS ruling on VB t10-3 W3-M1: hotwords are off unless the setting says "on" (no key means
    /// off), until T1–T5 are scored.
    #[test]
    fn hotwords_are_off_by_default() {
        assert!(!super::hotwords_on(None));
        assert!(!super::hotwords_on(Some("off")));
        assert!(!super::hotwords_on(Some("")));
        assert!(super::hotwords_on(Some("on")));
    }

    /// d261: the question the Words page asks ("is the after-paste reader built?") is the same flag
    /// that holds the overlay's one-time question, not a second copy of it.
    #[test]
    fn d261_after_paste_reader_built_is_the_flag_that_holds_the_overlay_question() {
        assert_eq!(super::after_paste_reader_built(), super::AFTER_PASTE_READER);
    }
}
