//! D1-FLOW against fakes: the dictation session driven with scripted speech, a fake text model and
//! a fake desktop. No window, key, mic or model is touched (rule 7); `flow_desktop.rs` has the parts
//! that need the real desktop.

use chrono::{DateTime, TimeZone, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt};
use whisper_ai::rewrite::capture::Capture;
use whisper_ai::speech::SpeechEvent;
use whisper_ai::store::Comment;
use whisper_ai::words::replace::{Entry, Lexicon};
use whisper_core::dictation::session::{
    Budget, Env, Input, Pass, Recording, Session, State, Taught, AGENT_SENT_DWELL, CLIPBOARD_DWELL,
    ESC_AGAIN, ESC_GUARD_TAKE, FINAL_WAIT, HEARD_WAIT, LEARNED_DWELL, PARTLY_TYPED_DWELL,
    SPEECH_SETTLE, STORE_WAIT,
};
use whisper_core::input::focus::{Target, TargetKind};
use whisper_core::input::insert::{Inserted, NotRead};
use whisper_core::ipc::dictation::{InsertedVia, OverlayEvent, Placement, Rect};
use whisper_core::workmode::WmState;

const CARET: Rect = Rect {
    x: 10,
    y: 20,
    width: 2,
    height: 18,
};

struct Desk {
    events: Vec<OverlayEvent>,
    inserted: Vec<(isize, String)>,
    clipboard: Vec<String>,
    /// Nothing read the paste and something else was copied meanwhile (d240).
    insert_unread: bool,
    focusable: bool,
    /// The overlay was brought forward with focus (only works while focusable).
    focused: bool,
    /// Whether Windows hands the overlay the foreground when asked.
    focus_allowed: bool,
    focus_asks: u32,
    /// Windows focus was given back to (the target's hwnd).
    restored: Vec<isize>,
    /// Windows refuses to give the foreground back to the target (vb-hunt-d-H3): the overlay keeps it.
    focus_back_refused: bool,
    /// As windows/mod.rs does: set_focusable(false) flips the window style only and leaves the
    /// foreground where it is (vb-hunt-d-H3). Off, the fake also drops the focus, as before.
    focusable_style_only: bool,
    speech_ready: bool,
    listening: bool,
    listen_error: Option<String>,
    /// The mic sent only exact zeros for the whole take, a second or more (d150 fix 2).
    mic_silent: bool,
    armed: bool,
    /// Whether the Enter hook was armed each time an Enter reached the session.
    armed_at_enter: Vec<bool>,
    alive: bool,
    esc: bool,
    /// Shift+Esc goes to Stop all (the voice agent, t6-31).
    stop: bool,
    work: WmState,
    work_requests: u32,
    /// The feature named by each work-mode request.
    work_features: Vec<String>,
    /// Jobs the voice agent sent; a send fails with `agent_error` when set.
    agent_jobs: Vec<String>,
    agent_error: Option<String>,
    /// Stop all: how often it ran, and how many it stops.
    stop_alls: u32,
    stops: u32,
    stop_fails: bool,
    /// d204: the agent's lock, as Stop all takes it (`hold_agent` holds it, as a busy whisper.db
    /// does the real one).
    stop_gate: Option<Arc<Mutex<()>>>,
    held: bool,
    llm_ready: bool,
    llm_failed: Option<String>,
    flushes: u32,
    /// The speech thread says when it has decoded everything said before Enter: the mark each flush
    /// asks for is its count. Off, nothing answers, as with no streamer.
    marks: bool,
    target: Target,
    insert_as: Inserted,
    mode_for: String,
    modes: Vec<String>,
    ensured: Vec<String>,
    rules_asked: Vec<String>,
    /// The mode's rulesheet is empty (the fast path needs no rule).
    no_rules: bool,
    comments: Vec<(String, Comment)>,
    now: Instant,
    /// The user's words (t10 W2) and the uses counted.
    lexicon: Lexicon,
    /// d258: the "Write numbers as digits" switch.
    write_numbers: bool,
    used: Vec<i64>,
    /// Corrections the session asked to learn (t10 W5), whether learning answers, and whether
    /// the after-paste question is still unasked.
    learn_calls: Vec<(String, String)>,
    learning: bool,
    unasked: bool,
    /// d197: the order of inserts and learns ("insert", "learn").
    ops: Vec<&'static str>,
    /// d197: a busy database: the background learns don't answer until `Rig::release_learns`.
    learns_held: bool,
    /// The learns handed to the background while they were held: (job, fixes).
    learns_waiting: Vec<(u64, Vec<(String, String)>)>,
    /// Where the fake's background learns report, as the app's learn worker does.
    learn_tx: Option<Sender<Input>>,
    /// The final pass (decision 78 h): None is off (the app's default); Some(answer) begins one per
    /// dictation that answers at Enter with an answer (None: late or failed).
    pass: Option<Option<String>>,
    pass_finals: Vec<(u64, u64)>,
    passes_begun: u32,
    passes_dropped: u32,
    /// How long the fake pass takes to answer, the ceiling the session gives (decision 88), and the
    /// budgets it was given.
    pass_delay: Duration,
    budget: Budget,
    pass_budgets: Vec<Duration>,
    /// When the session last asked the fake pass for its text, and when it answered.
    pass_asked: Option<Instant>,
    /// The fake pass's windows close before Enter (long windows), the closed windows' texts it
    /// hands over next, and its parts at Enter (empty: the answer as one part).
    pass_windowed: bool,
    pass_closed: Vec<String>,
    pass_parts: Vec<String>,
    /// How many Finals the handed-over closed windows cover (fix (c)).
    pass_taken_until: usize,
    /// How many times the session told the pass Enter came (`Pass::at_enter`).
    pass_at_enter: usize,
    /// Per window, the Finals it and those before it cover (VB FP-L1 (2)).
    pass_window_ends: Vec<usize>,
    pass_returned: Option<Instant>,
    /// Live words are on (the live_speech choice). Off: takes are only recorded.
    live_words: bool,
    /// Why the pass gave no words, when the user must hear it (`Pass::trouble`).
    pass_trouble: Option<String>,
    /// What the session told the app about the final pass, in order (None: it answered).
    pass_results: Vec<Option<String>>,
    /// Passes begun over a kept recording (Retry), and whether that recording was the take's own.
    passes_again: Vec<bool>,
    /// The take's recording, and what ends its pass.
    recording: Recording,
    closer: Arc<AtomicBool>,
    /// Decision 67: drafts are captured (debug_mode), and the captures kept.
    capturing: bool,
    captures: Vec<Capture>,
    /// d198: the app's copy of the user's words and modes has loaded, and how often a take
    /// used the defaults because it hadn't.
    loaded: bool,
    not_loaded: u32,
    /// t6-vf-110: how many times the overlay was shown, and for each `Show` event, how many shows
    /// had happened when it went out (the window clears its clickable rects in `show`, so the
    /// page's report after the event must come after that clear).
    shows: usize,
    shows_at_show_event: Vec<usize>,
}

#[derive(Clone)]
struct FakeEnv(Arc<Mutex<Desk>>);

impl FakeEnv {
    fn new() -> FakeEnv {
        FakeEnv(Arc::new(Mutex::new(Desk {
            events: Vec::new(),
            inserted: Vec::new(),
            clipboard: Vec::new(),
            insert_unread: false,
            focusable: false,
            focused: false,
            focus_allowed: true,
            focus_asks: 0,
            restored: Vec::new(),
            focus_back_refused: false,
            focusable_style_only: false,
            speech_ready: true,
            listening: false,
            listen_error: None,
            mic_silent: false,
            armed: false,
            armed_at_enter: Vec::new(),
            alive: true,
            esc: false,
            stop: false,
            work: WmState::On,
            work_requests: 0,
            work_features: Vec::new(),
            agent_jobs: Vec::new(),
            agent_error: None,
            stop_alls: 0,
            stops: 3,
            stop_fails: false,
            stop_gate: None,
            held: false,
            llm_ready: true,
            llm_failed: None,
            flushes: 0,
            marks: false,
            target: Target {
                hwnd: 42,
                exe: "testtarget.exe".into(),
                title: "testtarget".into(),
                caret: Some(CARET),
                element: None,
                elevated: false,
                kind: TargetKind::TextBox,
                pid: 7,
                thread: 8,
            },
            insert_as: Inserted::Pasted,
            // A styled mode by default: one model call at Enter. The light-mode tests (basic, the
            // segment cleanup and the fast path) set it themselves.
            mode_for: "email".into(),
            modes: vec!["basic".into(), "chill message".into(), "email".into()],
            ensured: Vec::new(),
            rules_asked: Vec::new(),
            no_rules: false,
            comments: Vec::new(),
            now: Instant::now(),
            lexicon: Lexicon::default(),
            write_numbers: false,
            used: Vec::new(),
            learn_calls: Vec::new(),
            learning: true,
            unasked: true,
            ops: Vec::new(),
            learns_held: false,
            learns_waiting: Vec::new(),
            learn_tx: None,
            pass: None,
            pass_finals: Vec::new(),
            passes_begun: 0,
            passes_dropped: 0,
            pass_delay: Duration::ZERO,
            budget: Budget::DEFAULT,
            pass_budgets: Vec::new(),
            pass_asked: None,
            pass_windowed: false,
            pass_closed: Vec::new(),
            pass_parts: Vec::new(),
            pass_taken_until: 0,
            pass_at_enter: 0,
            pass_window_ends: Vec::new(),
            pass_returned: None,
            live_words: true,
            pass_trouble: None,
            pass_results: Vec::new(),
            passes_again: Vec::new(),
            recording: Arc::default(),
            closer: Arc::default(),
            capturing: false,
            captures: Vec::new(),
            loaded: true,
            not_loaded: 0,
            shows: 0,
            shows_at_show_event: Vec::new(),
        })))
    }
    fn d(&self) -> std::sync::MutexGuard<'_, Desk> {
        self.0.lock().unwrap()
    }
    /// The learn worker's work for one accepted edit (d197): each correction learned in order,
    /// and the report the session gets.
    fn learn_now(&self, job: u64, fixes: Vec<(String, String)>) -> Input {
        let mut d = self.d();
        let mut taught = Vec::new();
        for (heard, text) in fixes {
            d.ops.push("learn");
            d.learn_calls.push((heard.clone(), text.clone()));
            let id = d.learn_calls.len() as i64;
            if d.learning {
                taught.push((Taught { id, active: false }, heard, text));
            }
        }
        let ask = d.unasked && !taught.is_empty();
        Input::Learned { job, taught, ask }
    }
}

/// The overlay window as `capture` sees it when it is the foreground: Whisper's own process.
const OVERLAY_HWND: isize = 99;
fn overlay_target(app: &Target) -> Target {
    Target {
        hwnd: OVERLAY_HWND,
        exe: "whisper.exe".into(),
        title: String::new(),
        caret: None,
        element: None,
        elevated: false,
        kind: TargetKind::Unknown,
        pid: std::process::id(),
        thread: app.thread + 1,
    }
}

impl Env for FakeEnv {
    fn emit(&mut self, e: OverlayEvent) {
        let mut d = self.d();
        if matches!(e, OverlayEvent::Show { .. }) {
            let shows = d.shows;
            d.shows_at_show_event.push(shows);
        }
        d.events.push(e);
    }
    fn capture(&mut self) -> Target {
        // As GetForegroundWindow does: while the overlay has the keyboard, it is the foreground
        // window, a window of Whisper's own process (vb-hunt-d-H3).
        let d = self.d();
        if d.focused {
            return overlay_target(&d.target);
        }
        d.target.clone()
    }
    fn overlay_hwnd(&mut self) -> Option<isize> {
        Some(OVERLAY_HWND)
    }
    fn show(&mut self, _p: Placement, _r: Option<Rect>) -> anyhow::Result<()> {
        self.d().shows += 1;
        Ok(())
    }
    fn hide(&mut self) {}
    fn set_focusable(&mut self, on: bool) {
        let mut d = self.d();
        d.focusable = on;
        if !on && !d.focusable_style_only {
            d.focused = false;
        }
    }
    fn focus_overlay(&mut self) -> bool {
        let mut d = self.d();
        d.focus_asks += 1;
        d.focused = d.focusable && d.focus_allowed;
        d.focused
    }
    fn speech_ready(&mut self) -> bool {
        self.d().speech_ready
    }
    fn focus_target(&mut self, t: &Target) {
        let mut d = self.d();
        if !d.focus_back_refused {
            d.focused = false;
        }
        d.restored.push(t.hwnd);
    }
    fn arm_enter(&mut self) -> bool {
        self.d().armed = true;
        true
    }
    fn enter_alive(&mut self) -> bool {
        // As the app's hook does (app.rs enter_alive: no hook is not alive): a disarmed hook
        // reports dead, so a session that reads "let go on purpose" as "died" shows here
        // (vb-hunt-d-H2).
        let d = self.d();
        d.armed && d.alive
    }
    fn set_esc(&mut self, on: bool) {
        self.d().esc = on;
    }
    fn disarm_enter(&mut self) {
        self.d().armed = false;
    }
    fn listen(&mut self, on: bool) -> anyhow::Result<()> {
        let mut d = self.d();
        if on {
            if let Some(e) = d.listen_error.clone() {
                anyhow::bail!(e);
            }
        }
        d.listening = on;
        Ok(())
    }
    fn mic_silent(&mut self) -> bool {
        self.d().mic_silent
    }
    fn insert(&mut self, t: &Target, text: &str) -> anyhow::Result<Inserted> {
        let mut d = self.d();
        // As input::insert does: the desktop and elevated apps get the clipboard.
        if t.elevated || t.kind == TargetKind::Desktop {
            d.clipboard.push(text.into());
            return Ok(Inserted::Clipboard);
        }
        if d.insert_unread {
            return Err(NotRead { left: false }.into());
        }
        if d.insert_as == Inserted::PartlyTyped {
            d.clipboard.push(text.into());
        }
        d.ops.push("insert");
        d.inserted.push((t.hwnd, text.into()));
        Ok(d.insert_as)
    }
    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
        self.d().clipboard.push(text.into());
        Ok(())
    }
    fn work(&mut self) -> WmState {
        self.d().work
    }
    fn request_work(&mut self, feature: &str) {
        let mut d = self.d();
        d.work_requests += 1;
        d.work_features.push(feature.into());
    }
    fn hold_work(&mut self, on: bool) {
        self.d().held = on;
    }
    fn llm_ready(&mut self) -> bool {
        self.d().llm_ready
    }
    fn llm_failed(&mut self) -> Option<String> {
        self.d().llm_failed.clone()
    }
    fn flush_speech(&mut self) -> Option<u64> {
        let mut d = self.d();
        d.flushes += 1;
        d.marks.then_some(u64::from(d.flushes))
    }
    fn mode_for(&mut self, _t: &Target) -> String {
        self.d().mode_for.clone()
    }
    fn rules(&mut self, mode: &str) -> String {
        let mut d = self.d();
        d.rules_asked.push(mode.into());
        if d.no_rules {
            return String::new();
        }
        format!("Rules for {mode}.")
    }
    fn comments(&mut self, mode: &str) -> Vec<Comment> {
        self.d()
            .comments
            .iter()
            .filter(|(m, _)| m == mode)
            .map(|(_, c)| c.clone())
            .collect()
    }
    fn add_comment(&mut self, mode: &str, c: Comment) {
        self.d().comments.push((mode.into(), c));
    }
    fn known_modes(&mut self) -> Vec<String> {
        self.d().modes.clone()
    }
    fn ensure_mode(&mut self, mode: &str) {
        let mut d = self.d();
        d.ensured.push(mode.into());
        if !d.modes.iter().any(|m| m == mode) {
            d.modes.push(mode.into());
        }
    }
    fn now(&mut self) -> Instant {
        self.d().now
    }
    fn now_utc(&mut self) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 30, 9, 0, 0).unwrap()
    }
    fn words(&mut self) -> Lexicon {
        self.d().lexicon.clone()
    }
    fn write_numbers(&mut self) -> bool {
        self.d().write_numbers
    }
    fn words_used(&mut self, ids: &[i64]) {
        self.d().used.extend_from_slice(ids);
    }
    fn learn_later(&mut self, job: u64, fixes: Vec<(String, String)>) {
        let tx = {
            let mut d = self.d();
            if d.learns_held {
                d.learns_waiting.push((job, fixes));
                return;
            }
            d.learn_tx.clone()
        };
        let report = self.learn_now(job, fixes);
        if let Some(tx) = tx {
            let _ = tx.send(report);
        }
    }
    fn send_agent(&mut self, text: &str) -> anyhow::Result<()> {
        let mut d = self.d();
        if let Some(e) = d.agent_error.clone() {
            anyhow::bail!(e);
        }
        d.agent_jobs.push(text.into());
        Ok(())
    }
    fn agent_stopper(&mut self) -> whisper_core::dictation::session::AgentStop {
        let desk = self.0.clone();
        Box::new(move || {
            let gate = desk.lock().unwrap().stop_gate.clone();
            let _busy = gate.as_ref().map(|g| g.lock().unwrap());
            let mut d = desk.lock().unwrap();
            d.stop_alls += 1;
            if d.stop_fails {
                return Err("Stop all isn't in this build yet".into());
            }
            Ok(d.stops)
        })
    }
    fn set_stop(&mut self, on: bool) {
        self.d().stop = on;
    }
    fn begin_pass(&mut self) -> Option<Box<dyn Pass>> {
        // One lock for all three: two `self.d()` in one statement would deadlock (std's Mutex
        // isn't reentrant).
        let (answer, delay, windowed) = {
            let d = self.d();
            (d.pass.clone()?, d.pass_delay, d.pass_windowed)
        };
        self.d().passes_begun += 1;
        Some(Box::new(FakePass {
            desk: self.clone(),
            answer,
            delay,
            windowed,
        }))
    }
    fn pass_budget(&mut self) -> Budget {
        self.d().budget
    }
    fn live_words(&mut self) -> bool {
        self.d().live_words
    }
    fn begin_pass_on(&mut self, recording: Recording) -> Option<Box<dyn Pass>> {
        {
            let mut d = self.d();
            let own = Arc::ptr_eq(&recording, &d.recording);
            d.passes_again.push(own);
        }
        self.begin_pass()
    }
    fn final_speech_result(&mut self, trouble: Option<&str>) {
        self.d().pass_results.push(trouble.map(str::to_string));
    }
    fn debug_capturing(&mut self) -> bool {
        self.d().capturing
    }
    fn debug_capture(&mut self, c: Capture) {
        self.d().captures.push(c);
    }
    fn store_loaded(&mut self) -> bool {
        self.d().loaded
    }
    fn store_not_loaded(&mut self) {
        self.d().not_loaded += 1;
    }
}

/// The final pass (decision 78 h) as the session sees it: records its Finals, its budget and its
/// drop, and answers after `delay` as the desk says, or falls back when that's past the budget.
struct FakePass {
    desk: FakeEnv,
    answer: Option<String>,
    delay: Duration,
    windowed: bool,
}

impl Pass for FakePass {
    fn on_final(&mut self, start_ms: u64, end_ms: u64) {
        self.desk.d().pass_finals.push((start_ms, end_ms));
    }
    fn windowed(&self) -> bool {
        self.windowed
    }
    fn take_closed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.desk.d().pass_closed)
    }
    fn taken_until(&self) -> usize {
        self.desk.d().pass_taken_until
    }
    fn at_enter(&mut self) {
        self.desk.d().pass_at_enter += 1;
    }
    fn window_ends(&self) -> Vec<usize> {
        self.desk.d().pass_window_ends.clone()
    }
    fn parts(&self, budget: Duration) -> Option<Vec<String>> {
        {
            let mut d = self.desk.d();
            d.pass_asked = Some(Instant::now());
            d.pass_budgets.push(budget);
        }
        let closer = self.desk.d().closer.clone();
        let until = Instant::now() + self.delay.min(budget);
        while Instant::now() < until && !closer.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1).min(until - Instant::now()));
        }
        let mut d = self.desk.d();
        d.pass_returned = Some(Instant::now());
        if self.delay > budget {
            return None;
        }
        if d.pass_parts.is_empty() {
            self.answer.clone().map(|a| vec![a])
        } else {
            Some(d.pass_parts.clone())
        }
    }
    fn trouble(&self) -> Option<String> {
        self.desk.d().pass_trouble.clone()
    }
    fn closer(&self) -> Option<Arc<AtomicBool>> {
        Some(self.desk.d().closer.clone())
    }
    fn recording(&self) -> Option<Recording> {
        Some(self.desk.d().recording.clone())
    }
}

impl Drop for FakePass {
    fn drop(&mut self) {
        self.desk.d().passes_dropped += 1;
    }
}

/// The text model: answers a mode question with `mode_answer`, anything else with `draft`.
struct FakeLlm {
    /// Delay before each segment step's reply (to hold steps in the queue).
    step_delay: Mutex<Duration>,
    /// A loaded machine (df-flowfake-quietgap-M1): every model call starts this late, on the
    /// worker thread that makes it, so that worker reports to the session this much later.
    slow: Mutex<Duration>,
    draft: Mutex<String>,
    mode_answer: Mutex<String>,
    fail: AtomicBool,
    /// The draft call sends `stall_words`, then nothing until `release` (or its cancel).
    stall: AtomicBool,
    stall_words: Mutex<String>,
    release: Arc<AtomicBool>,
    cancelled_drafts: Arc<AtomicUsize>,
    /// Segment steps fail (the server errors on them).
    fail_steps: AtomicBool,
    /// Segment steps whose job was cancelled while it ran.
    cancelled_steps: Arc<AtomicUsize>,
    /// Segment steps submitted.
    started_steps: AtomicUsize,
    prompts: Mutex<Vec<Prompt>>,
    prefills: Mutex<Vec<String>>,
}

impl FakeLlm {
    fn new(draft: &str) -> Arc<FakeLlm> {
        Arc::new(FakeLlm {
            step_delay: Mutex::new(Duration::ZERO),
            slow: Mutex::new(Duration::ZERO),
            draft: Mutex::new(draft.into()),
            mode_answer: Mutex::new("email".into()),
            fail: AtomicBool::new(false),
            stall: AtomicBool::new(false),
            stall_words: Mutex::new(String::new()),
            release: Arc::new(AtomicBool::new(false)),
            cancelled_drafts: Arc::new(AtomicUsize::new(0)),
            fail_steps: AtomicBool::new(false),
            cancelled_steps: Arc::new(AtomicUsize::new(0)),
            started_steps: AtomicUsize::new(0),
            prompts: Mutex::new(Vec::new()),
            prefills: Mutex::new(Vec::new()),
        })
    }
}

impl Llm for FakeLlm {
    fn submit(&self, prompt: Prompt, _prio: Priority) -> JobHandle {
        // The session only calls the model from its worker threads, so this delays their reports.
        let slow = *self.slow.lock().unwrap();
        if !slow.is_zero() {
            std::thread::sleep(slow);
        }
        let is_mode = prompt.prefix.starts_with("A dictation app rewrites");
        let is_step = is_segment_step(&prompt);
        let echo = prompt.suffix.clone();
        self.prompts.lock().unwrap().push(prompt);
        if is_step {
            // A segment step: copy every part back as it came (the light edit's numbered lines),
            // after `step_delay`, on its own thread like the real queue, so it can be cancelled
            // while it runs.
            self.started_steps.fetch_add(1, Ordering::SeqCst);
            let delay = *self.step_delay.lock().unwrap();
            let fail = self.fail_steps.load(Ordering::SeqCst);
            let cancel = Arc::new(AtomicBool::new(false));
            let (tx, tokens) = unbounded();
            let (otx, outcome) = crossbeam_channel::bounded(1);
            let (stop, cancelled) = (cancel.clone(), self.cancelled_steps.clone());
            std::thread::spawn(move || {
                let end = Instant::now() + delay;
                while Instant::now() < end {
                    if stop.load(Ordering::SeqCst) {
                        cancelled.fetch_add(1, Ordering::SeqCst);
                        let _ = otx.send(Outcome::Cancelled);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                if fail {
                    let _ = otx.send(Outcome::Failed("the server is down".into()));
                } else {
                    let _ = tx.send(echo);
                    let _ = otx.send(Outcome::Done);
                }
            });
            return JobHandle {
                tokens,
                cancel,
                outcome,
            };
        }
        let reply = if is_mode {
            self.mode_answer.lock().unwrap().clone()
        } else {
            self.draft.lock().unwrap().clone()
        };
        let (tx, tokens) = unbounded();
        let (otx, outcome) = crossbeam_channel::bounded(1);
        if self.stall.load(Ordering::SeqCst) && !is_mode {
            let cancel = Arc::new(AtomicBool::new(false));
            let (stop, release) = (cancel.clone(), self.release.clone());
            let (cancelled, first) = (
                self.cancelled_drafts.clone(),
                self.stall_words.lock().unwrap().clone(),
            );
            std::thread::spawn(move || {
                if !first.is_empty() {
                    let _ = tx.send(first);
                }
                loop {
                    if stop.load(Ordering::SeqCst) {
                        cancelled.fetch_add(1, Ordering::SeqCst);
                        let _ = otx.send(Outcome::Cancelled);
                        return;
                    }
                    if release.load(Ordering::SeqCst) {
                        let _ = tx.send(reply);
                        let _ = otx.send(Outcome::Done);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            return JobHandle {
                tokens,
                cancel,
                outcome,
            };
        }
        if self.fail.load(Ordering::SeqCst) && !is_mode {
            let _ = otx.send(Outcome::Failed("the server is down".into()));
        } else {
            for w in reply.split_inclusive(' ') {
                let _ = tx.send(w.to_string());
            }
            let _ = otx.send(Outcome::Done);
        }
        drop(tx);
        JobHandle {
            tokens,
            cancel: Arc::new(AtomicBool::new(false)),
            outcome,
        }
    }
    fn prefill(&self, prefix: &str) {
        self.prefills.lock().unwrap().push(prefix.into());
    }
}

/// A segment step's prompt (rewrite::Segments): its prefix carries the segment rules.
fn is_segment_step(p: &Prompt) -> bool {
    p.prefix.contains("The dictation arrives in parts")
}

/// Waits until `count` reaches `n`; false if it doesn't within 10 s (generous, for a loaded machine).
fn reaches(count: &AtomicUsize, n: usize) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while count.load(Ordering::SeqCst) < n {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// A step that only its cancel ends: a loaded machine can't let it finish first.
const ENDLESS_STEP: Duration = Duration::from_secs(60);

/// `FakeLlm::slow` for the loaded-machine tests (df-flowfake-quietgap-M1): past the rig's old
/// 400 ms quiet gap and keybind_cancel's old 1.5 s sleep, as a worker on a busy CPU was.
const LOADED: Duration = Duration::from_secs(2);

/// `Rig::settle`'s fail-safe: past it a worker that never reports fails the test.
const SETTLE_CEILING: Duration = Duration::from_secs(30);

/// Waits until only the rig and the session hold the model: the segment worker (which holds it
/// while it runs) has ended, so no step can start after this. False if not within 10 s.
fn segment_worker_ended(r: &Rig) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Arc::strong_count(&r.llm) > 2 {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

struct Rig {
    env: FakeEnv,
    llm: Arc<FakeLlm>,
    s: Session,
    rx: Receiver<Input>,
}

impl Rig {
    fn new(draft: &str) -> Rig {
        Rig::with(draft, |_| {})
    }
    fn with(draft: &str, setup: impl FnOnce(&mut Desk)) -> Rig {
        let env = FakeEnv::new();
        setup(&mut env.d());
        let llm = FakeLlm::new(draft);
        let (tx, rx) = unbounded();
        env.d().learn_tx = Some(tx.clone());
        let s = Session::new(Box::new(env.clone()), llm.clone(), tx);
        Rig { env, llm, s, rx }
    }
    /// d197: the busy database is free again: the held learns answer, as the learn worker's
    /// report reaches the session.
    fn release_learns(&mut self) {
        let waiting = {
            let mut d = self.env.d();
            d.learns_held = false;
            std::mem::take(&mut d.learns_waiting)
        };
        for (job, fixes) in waiting {
            let report = self.env.learn_now(job, fixes);
            self.send(report);
        }
    }
    /// Sends one input, then everything the session's workers report, until none is due.
    fn send(&mut self, i: Input) {
        if i == Input::Enter {
            let armed = self.env.d().armed;
            self.env.d().armed_at_enter.push(armed);
        }
        self.s.handle(i);
        self.settle();
    }
    /// Hands the session its workers' reports until no worker is left to report
    /// (`Session::reports_due`) and the queue is empty; a report that starts another worker is
    /// waited for too. A condition, not a quiet time, so a loaded machine can't end it early
    /// (df-flowfake-quietgap-M1). The ceiling only fails the test: a worker that never reports.
    fn settle(&mut self) {
        let until = Instant::now() + SETTLE_CEILING;
        loop {
            if self.s.reports_due() == 0 {
                // A worker reports before it stops counting: its report is on the queue by now.
                match self.rx.try_recv() {
                    Ok(i) => {
                        self.s.handle(i);
                        continue;
                    }
                    Err(_) => return,
                }
            }
            assert!(
                Instant::now() < until,
                "{} session worker(s) didn't report within {SETTLE_CEILING:?}; state {:?}",
                self.s.reports_due(),
                self.s.state()
            );
            if let Ok(i) = self.rx.recv_timeout(Duration::from_millis(20)) {
                self.s.handle(i);
            }
        }
    }
    /// A held Stop all was let go: the session gets its result (d204). Waits for that report
    /// itself, not for a quiet time (df-flowfake-quietgap-M1).
    fn stop_ended(&mut self) {
        loop {
            let i = self
                .rx
                .recv_timeout(SETTLE_CEILING)
                .expect("the Stop all didn't report");
            let ended = matches!(i, Input::AgentStopped { .. });
            self.s.handle(i);
            if ended {
                break;
            }
        }
        self.settle();
    }
    fn say(&mut self, text: &str) {
        self.send(Input::Speech(SpeechEvent::Partial { text: text.into() }));
        self.send(Input::Speech(SpeechEvent::Final {
            text: text.into(),
            start_ms: 0,
            end_ms: 1,
        }));
    }
    fn events(&self) -> Vec<OverlayEvent> {
        self.env.d().events.clone()
    }
    fn has(&self, e: &OverlayEvent) -> bool {
        self.events().contains(e)
    }
    fn advance(&mut self, by: Duration) {
        self.env.d().now += by;
        self.s.poll();
    }
    /// Keybind, a sentence, Enter: a draft is up.
    fn reach_draft(&mut self, words: &str) {
        self.send(Input::Hotkey);
        self.say(words);
        self.send(Input::Enter);
        assert_eq!(self.s.state(), State::Draft, "events: {:?}", self.events());
    }
    fn draft_prompts(&self) -> Vec<Prompt> {
        self.llm
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| !p.prefix.starts_with("A dictation app rewrites") && !is_segment_step(p))
            .cloned()
            .collect()
    }
}

/// d240: nothing read the paste and the dictation couldn't be left on the clipboard (the user
/// copied something meanwhile). Their copy stays, nothing says it was pasted, and the card says
/// where the words are.
#[test]
fn d240_an_unread_paste_never_overwrites_a_copy_made_meanwhile() {
    let mut r = Rig::with("Hello world.", |d| d.insert_unread = true);
    r.reach_draft("hello world");
    r.send(Input::Accept);
    assert!(
        r.env.d().clipboard.is_empty(),
        "the user's copy was overwritten"
    );
    let events = r.events();
    assert!(
        events.iter().any(|e| matches!(
            e,
            OverlayEvent::Error { message } if message.contains("Copy last dictation")
        )),
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, OverlayEvent::Inserted { .. })),
        "{events:?}"
    );
}

#[test]
fn accept_inserts() {
    let mut r = Rig::new("Hello world.");
    r.reach_draft("hello world");
    assert!(r.has(&OverlayEvent::Show {
        placement: Placement::Over,
        rect: Some(CARET)
    }));
    assert!(r.has(&OverlayEvent::DraftDone { missing: vec![] }));
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted, [(42, "Hello world.".to_string())]);
    let ev = r.events();
    let at = ev
        .iter()
        .position(|e| {
            *e == OverlayEvent::Inserted {
                via: InsertedVia::Pasted,
            }
        })
        .expect("Inserted sent");
    assert_eq!(ev[at + 1], OverlayEvent::Hide, "a paste hides at once");
    assert_eq!(r.s.state(), State::Idle);
    assert!(!r.env.d().listening && !r.env.d().held);
}

#[test]
fn cancel_inserts_nothing() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Cancel);
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
    assert_eq!(r.s.state(), State::Idle);
}

#[test]
fn keybind_cancels_from_every_state() {
    for steps in [0, 1, 2, 3] {
        let mut r = Rig::new("Hello.");
        r.send(Input::Hotkey);
        r.say("hello");
        if steps >= 1 {
            r.send(Input::Enter); // draft
        }
        if steps >= 2 {
            r.send(Input::StartComment);
        }
        if steps >= 3 {
            r.say("shorter");
        }
        r.send(Input::Hotkey);
        assert_eq!(r.s.state(), State::Idle, "after {steps} steps");
        assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
    }
}

#[test]
fn keybind_twice_fast() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().inserted.is_empty());
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

#[test]
fn comment_then_accept_goes_to_target() {
    let mut r = Rig::new("Hello there.");
    r.reach_draft("hello there");
    r.send(Input::StartComment);
    assert!(r.env.d().focusable, "focus moves into the overlay to type");
    assert!(r.has(&OverlayEvent::Commenting { on: true }));
    r.send(Input::SubmitComment("make it formal".into()));
    assert_eq!(r.s.state(), State::Draft);
    assert!(!r.env.d().focusable, "focus goes back before the paste");
    // The comment rewrite carries the previous draft and the comment.
    let last = r.draft_prompts().pop().unwrap();
    assert!(
        format!("{}{}", last.prefix, last.suffix).contains("make it formal"),
        "{last:?}"
    );
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted, [(42, "Hello there.".to_string())]);
}

#[test]
fn comment_saved_to_bank() {
    let mut r = Rig::with("Hi Sam.", |d| d.mode_for = "email".into());
    r.reach_draft("hi sam");
    r.send(Input::StartComment);
    r.send(Input::SubmitComment("sign off with Cheers".into()));
    let c = r.env.d().comments.clone();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].0, "email");
    assert_eq!(c[0].1.text, "sign off with Cheers");
    assert_eq!(c[0].1.draft, "Hi Sam.");
}

#[test]
fn spoken_comment_submits() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.say("make it shorter");
    assert!(r.has(&OverlayEvent::CommentText {
        text: "make it shorter".into()
    }));
    // The spoken words fill the overlay's box; its Enter sends the box.
    r.send(Input::SubmitComment("make it shorter".into()));
    let c = r.env.d().comments.clone();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].1.text, "make it shorter");
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn esc_while_commenting_keeps_the_draft() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.send(Input::EndComment);
    assert_eq!(r.s.state(), State::Draft);
    assert!(r.has(&OverlayEvent::Commenting { on: false }));
    r.send(Input::Enter);
    assert_eq!(r.env.d().inserted, [(42, "Hi.".to_string())]);
}

#[test]
fn keybind_during_load() {
    let mut r = Rig::with("Hello.", |d| {
        d.work = WmState::Loading;
        d.llm_ready = false;
    });
    r.send(Input::Hotkey);
    r.say("hello world");
    r.send(Input::Enter);
    assert!(r.has(&OverlayEvent::Loading));
    assert_eq!(r.s.state(), State::Rewriting);
    assert!(
        r.draft_prompts().is_empty(),
        "nothing goes to a loading model"
    );
    r.send(Input::AcceptPlain);
    assert_eq!(r.env.d().inserted, [(42, "hello world".to_string())]);
}

#[test]
fn rewrite_starts_once_the_model_is_ready() {
    let mut r = Rig::with("Hello.", |d| d.llm_ready = false);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.env.d().llm_ready = true;
    r.s.poll();
    r.settle();
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn enter_never_leaks() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    r.send(Input::StartComment);
    assert!(
        !r.env.d().armed,
        "commenting: the overlay takes Enter itself"
    );
    r.send(Input::SubmitComment(String::new())); // an empty comment: back to the draft
    r.send(Input::Enter); // accept
    let d = r.env.d();
    assert!(
        d.armed_at_enter.iter().all(|a| *a),
        "every Enter was swallowed by the hook: {:?}",
        d.armed_at_enter
    );
    assert!(!d.armed, "the hook is let go once the text is in");
    assert!(d.inserted.iter().all(|(_, t)| !t.ends_with('\n')));
}

#[test]
fn wake_context_applies_to_whole_piece() {
    let mut r = Rig::new("Hello. See you.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 5 }));
    assert!(r.has(&OverlayEvent::ContextStart));
    assert!(r.env.d().esc, "Esc is owned in the context state");
    r.say("this is for my boss");
    assert!(r.has(&OverlayEvent::Context {
        text: "this is for my boss".into()
    }));
    r.send(Input::Enter);
    assert!(r.has(&OverlayEvent::ContextConfirmed));
    assert!(r.env.d().esc, "d192: back in the take, Esc cancels it");
    r.say("see you");
    r.send(Input::Enter);
    let p = r.draft_prompts().pop().unwrap();
    let all = format!("{}{}", p.prefix, p.suffix);
    assert!(all.contains("this is for my boss"), "{all}");
    assert!(
        p.suffix.contains("hello") && p.suffix.contains("see you"),
        "{p:?}"
    );
    assert!(!p.suffix.contains("boss"), "context is not dictation");
}

#[test]
fn esc_in_context_keeps_the_words() {
    let mut r = Rig::new("Hi.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 5 }));
    r.say("no wait");
    r.send(Input::Esc);
    assert!(r.has(&OverlayEvent::ContextCancelled));
    assert_eq!(r.s.state(), State::Dictating);
    r.send(Input::Enter);
    let p = r.draft_prompts().pop().unwrap();
    assert!(p.suffix.contains("hello no wait"), "{p:?}");
}

#[test]
fn wake_cancelled_returns_words_to_dictation() {
    let mut r = Rig::new("Hi.");
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 5 }));
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "hey whistle".into(),
    }));
    r.send(Input::Speech(SpeechEvent::WakeCancelled));
    assert!(r.has(&OverlayEvent::ContextCancelled));
    assert_eq!(r.s.state(), State::Dictating);
}

#[test]
fn elevated_or_dead_hook_falls_back() {
    for (elevated, alive) in [(true, true), (false, false)] {
        let mut r = Rig::with("Hello.", |d| {
            d.target.elevated = elevated;
            d.alive = alive;
        });
        r.send(Input::Hotkey);
        assert!(r.env.d().focusable, "the overlay takes the keys");
        r.say("hello");
        r.send(Input::Accept); // the overlay's Enter
        r.send(Input::Accept);
        assert!(r.env.d().inserted.is_empty());
        assert_eq!(r.env.d().clipboard, ["Hello."]);
        assert!(r.has(&OverlayEvent::Inserted {
            via: InsertedVia::Clipboard
        }));
    }
}

#[test]
fn desktop_centres_and_copies() {
    let mut r = Rig::with("Hello.", |d| d.target.kind = TargetKind::Desktop);
    r.reach_draft("hello");
    assert!(r.has(&OverlayEvent::Show {
        placement: Placement::Centered,
        rect: None
    }));
    r.send(Input::Accept);
    assert!(r.has(&OverlayEvent::Inserted {
        via: InsertedVia::Clipboard
    }));
}

#[test]
fn unknown_target_still_inserts() {
    let mut r = Rig::with("Hello.", |d| {
        d.target.kind = TargetKind::Unknown;
        d.target.caret = None;
    });
    r.reach_draft("hello");
    assert!(r.has(&OverlayEvent::Show {
        placement: Placement::NoHighlight,
        rect: None
    }));
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted, [(42, "Hello.".to_string())]);
    assert!(r.has(&OverlayEvent::Inserted {
        via: InsertedVia::Pasted
    }));
}

#[test]
fn context_overrides_label() {
    let mut r = Rig::with("Dear Alex.", |d| d.mode_for = "chill message".into());
    *r.llm.mode_answer.lock().unwrap() = "email".into();
    r.send(Input::Hotkey);
    assert!(r.has(&OverlayEvent::Mode {
        label: "chill message".into()
    }));
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 1 }));
    r.say("this note is for my landlord");
    r.send(Input::Enter);
    r.say("can we meet");
    r.send(Input::Enter);
    assert!(r.has(&OverlayEvent::Mode {
        label: "email".into()
    }));
    assert!(r.env.d().ensured.contains(&"email".to_string()));
    assert_eq!(
        r.env.d().rules_asked.last().map(|s| s.as_str()),
        Some("email")
    );
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn work_prompt_no_cancels() {
    let mut r = Rig::with("Hello.", |d| d.work = WmState::Off);
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::WorkPrompt);
    assert_eq!(r.env.d().work_requests, 1);
    assert!(!r.env.d().listening);
    r.send(Input::WorkAnswer(false));
    assert_eq!(r.s.state(), State::Idle);
    assert!(!r.env.d().listening);
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
}

// F2: the card's "Turn on" as the core gets it on a fresh start. The answer reaches the session while
// work mode still reads Off (it turns on off-thread), and the take must start at once.
#[test]
fn work_prompt_yes_answer_starts_the_take_before_work_mode_is_on() {
    let mut r = Rig::with("Hello.", |d| d.work = WmState::Off);
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::WorkPrompt);
    // By design the key hook is off under the card: Enter there is the user's own app's.
    assert!(!r.env.d().armed);
    r.send(Input::WorkAnswer(true));
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.env.d().armed);
    assert!(r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Show { .. })));
    assert!(r.env.d().listening && r.env.d().held);
    // Work mode's own changes arrive after and leave the take alone.
    r.env.d().work = WmState::Loading;
    r.send(Input::WorkMode(WmState::Loading));
    r.env.d().work = WmState::On;
    r.send(Input::WorkMode(WmState::On));
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.env.d().listening && r.env.d().held);
}

#[test]
fn work_prompt_yes_dictates_into_the_saved_target() {
    let mut r = Rig::with("Hello.", |d| d.work = WmState::Off);
    r.send(Input::Hotkey);
    r.env.d().work = WmState::Loading;
    r.send(Input::WorkMode(WmState::Loading));
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.env.d().listening && r.env.d().held);
}

#[test]
fn work_mode_off_mid_session_inserts_nothing() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::WorkMode(WmState::Off));
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().inserted.is_empty());
}

#[test]
fn copied_pill_hides_after_dwell() {
    let mut r = Rig::with("Hello.", |d| d.target.kind = TargetKind::Desktop);
    r.reach_draft("hello");
    r.send(Input::Accept);
    assert_eq!(r.s.state(), State::Notice);
    assert_ne!(r.events().last(), Some(&OverlayEvent::Hide));
    r.advance(CLIPBOARD_DWELL - Duration::from_millis(100));
    assert_ne!(r.events().last(), Some(&OverlayEvent::Hide));
    r.advance(Duration::from_millis(100));
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
    assert_eq!(r.s.state(), State::Idle);
}

#[test]
fn partly_typed_dwell_at_least_4s() {
    let mut r = Rig::with("Hello there.", |d| d.insert_as = Inserted::PartlyTyped);
    r.reach_draft("hello there");
    r.send(Input::Accept);
    assert!(r.has(&OverlayEvent::Inserted {
        via: InsertedVia::PartlyTyped
    }));
    r.advance(Duration::from_millis(3900));
    assert_eq!(r.s.state(), State::Notice);
    r.advance(PARTLY_TYPED_DWELL - Duration::from_millis(3900));
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
    assert!(PARTLY_TYPED_DWELL >= Duration::from_secs(4));
}

#[test]
fn latest_event_wins_over_a_notice() {
    let mut r = Rig::with("Hello.", |d| d.target.kind = TargetKind::Desktop);
    r.reach_draft("hello");
    r.send(Input::Accept);
    let before = r.events().len();
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(matches!(r.events()[before], OverlayEvent::Show { .. }));
    r.advance(CLIPBOARD_DWELL * 2);
    assert_eq!(r.s.state(), State::Dictating, "the old dwell hides nothing");
    assert!(!r.events()[before..].contains(&OverlayEvent::Hide));
}

#[test]
fn draft_lists_what_it_dropped() {
    let mut r = Rig::new("Meet with Sam.");
    r.reach_draft("meet at 6 with Sam");
    let done = r
        .events()
        .into_iter()
        .rev()
        .find(|e| matches!(e, OverlayEvent::DraftDone { .. }))
        .unwrap();
    let OverlayEvent::DraftDone { missing } = done else {
        unreachable!()
    };
    assert!(missing.iter().any(|m| m.text == "6"), "{missing:?}");
}

#[test]
fn use_my_words_inserts_the_tidied_transcript() {
    let mut r = Rig::new("Something else entirely.");
    r.reach_draft("um so the plan is fine");
    r.send(Input::UseMyWords);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert_eq!(
        ins[0].1,
        whisper_ai::rewrite::tidy("um so the plan is fine")
    );
}

#[test]
fn rewrite_failure_shows_error_and_keeps_words() {
    let mut r = Rig::new("Hello.");
    r.llm.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    r.send(Input::Hotkey);
    r.say("hello world");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    let ev = r.events();
    let err = ev
        .iter()
        .position(|e| matches!(e, OverlayEvent::Error { message } if message.starts_with("model_failed: ")))
        .expect("a model_failed error");
    // The last Show before the card is the centred one (the words heard may come between them,
    // vb-hunt-d-H1).
    let show = ev[..err]
        .iter()
        .rposition(|e| matches!(e, OverlayEvent::Show { .. }))
        .expect("shown first");
    assert_eq!(
        ev[show],
        OverlayEvent::Show {
            placement: Placement::Centered,
            rect: None
        },
        "shown centred first"
    );
    r.send(Input::AcceptPlain);
    assert_eq!(r.env.d().inserted, [(42, "hello world".to_string())]);
}

/// The words heard, as sent between the error card's Show and its Error (the last of each).
fn heard_on_the_card(ev: &[OverlayEvent]) -> Vec<OverlayEvent> {
    let err = ev
        .iter()
        .rposition(|e| matches!(e, OverlayEvent::Error { .. }))
        .expect("an error card");
    let show = ev[..err]
        .iter()
        .rposition(|e| matches!(e, OverlayEvent::Show { .. }))
        .expect("shown first");
    ev[show + 1..err]
        .iter()
        .filter(|e| matches!(e, OverlayEvent::Live { .. }))
        .cloned()
        .collect()
}

/// vb-hunt-d-H1: Copy shown after a core error. The card's Show starts the overlay afresh
/// (reducer.ts: Show drops `done`), and "Copy what was heard" copies `done`, so the words heard
/// must come again after that Show; they did not, and the card offered no Copy. A Retry that
/// fails again, and a notice mid-dictation, keep offering it.
#[test]
fn copy_shown_after_a_core_error_the_card_gets_the_words_heard() {
    let words = OverlayEvent::Live {
        done: "hello world".into(),
        partial: String::new(),
    };
    let mut r = Rig::new("Hello.");
    r.llm.fail.store(true, Ordering::SeqCst);
    r.send(Input::Hotkey);
    r.say("hello world");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(heard_on_the_card(&r.events()), std::slice::from_ref(&words));
    // The error repeats: Retry fails again, and the new card still has the words.
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(heard_on_the_card(&r.events()), std::slice::from_ref(&words));

    // A notice while dictating replaces the overlay; its card has the words too.
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello world");
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    assert_eq!(heard_on_the_card(&r.events()), [words]);

    // Nothing heard, nothing to copy: the card is Show then Error, as before.
    let mut r = Rig::new("Hello.");
    r.send(Input::Notice(OverlayEvent::Error {
        message: "mic_missing: no input device".into(),
    }));
    assert!(heard_on_the_card(&r.events()).is_empty());
}

#[test]
fn retry_rewrites_again() {
    let mut r = Rig::new("Hello.");
    r.llm.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    r.llm.fail.store(false, std::sync::atomic::Ordering::SeqCst);
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn mic_failure_shows_centred_error() {
    let mut r = Rig::with("Hello.", |d| {
        d.listen_error = Some("no input device".into())
    });
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::Error {
            message: "mic_missing: no input device".into()
        })
    );
    r.send(Input::Cancel);
    assert_eq!(r.s.state(), State::Idle);
}

/// A failed mic leaves a log line in every build (#16): the overlay card is all the user sees, so
/// the log keeps the reason. The line holds the error and its code only, never what was said.
#[test]
fn mic_failure_is_logged() {
    let lines = logs::capture(|| {
        let mut r = Rig::with("Hello.", |d| {
            d.listen_error = Some("no input device".into())
        });
        r.send(Input::Hotkey);
        assert_eq!(r.s.state(), State::Failed);
    });
    assert!(
        lines.iter().any(|l| l.starts_with("WARN ")
            && l.contains("mic_missing")
            && l.contains("no input device")),
        "no WARN line with the mic error: {lines:?}"
    );
    assert!(
        lines.iter().all(|l| !l.contains("Hello")),
        "a log line holds dictated text: {lines:?}"
    );
}

/// The log lines this test thread writes, captured while `f` runs (the session runs on the test's
/// own thread, and other tests' threads are not captured).
mod logs {
    use std::cell::RefCell;

    thread_local! {
        static LINES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }

    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            let line = format!("{} {}", record.level(), record.args());
            LINES.with(|l| {
                if let Some(v) = l.borrow_mut().as_mut() {
                    v.push(line);
                }
            });
        }
        fn flush(&self) {}
    }

    static LOGGER: Capture = Capture;

    pub fn capture(f: impl FnOnce()) -> Vec<String> {
        let _ = log::set_logger(&LOGGER);
        log::set_max_level(log::LevelFilter::Trace);
        LINES.with(|l| *l.borrow_mut() = Some(Vec::new()));
        f();
        LINES.with(|l| l.borrow_mut().take().unwrap_or_default())
    }
}

/// d150 fix 1: the Windows privacy pre-check's error shows the mic-permission card (not "No
/// microphone found"), and the log keeps the code and reason only.
#[test]
fn mic_denied_by_privacy_shows_the_permission_card() {
    let lines = logs::capture(|| {
        let mut r = Rig::with("Hello.", |d| {
            d.listen_error = Some("microphone access was denied by Windows privacy settings".into())
        });
        r.send(Input::Hotkey);
        assert_eq!(r.s.state(), State::Failed);
        assert_eq!(
            r.events().last(),
            Some(&OverlayEvent::Error {
                message: "mic_permission: microphone access was denied by Windows privacy settings"
                    .into()
            })
        );
    });
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("WARN ") && l.contains("mic_permission")),
        "no WARN line with the code: {lines:?}"
    );
}

/// d150 fix 2: a take of nothing but exact zeros (a second or more) with no words shows the
/// silent-mic card on Enter, instead of closing with nothing typed and nothing said.
#[test]
fn a_silent_mic_shows_the_silent_card_on_enter() {
    let lines = logs::capture(|| {
        let mut r = Rig::with("Hello.", |d| d.mic_silent = true);
        r.send(Input::Hotkey);
        r.send(Input::Enter);
        assert_eq!(r.s.state(), State::Failed);
        assert_eq!(
            r.events().last(),
            Some(&OverlayEvent::Error {
                message: "mic_silent: ".into()
            })
        );
        assert!(r.draft_prompts().is_empty() && r.env.d().inserted.is_empty());
        assert!(
            !r.env.d().listening,
            "the mic is closed while the card is up"
        );
    });
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("WARN ") && l.contains("mic_silent")),
        "no WARN line for the silent take: {lines:?}"
    );
}

/// t6-vf-110 (D1-FLOW): the overlay window clears its clickable rects inside `show`, and the page
/// answers a `Show` event by reporting its buttons again. So the `Show` event must go out after the
/// window's `show` has returned, or the page's report lands first and the clear wipes it, leaving
/// every button click-through. Every `Show` event, for a dictation, a retry after a failure card and
/// the voice agent, goes out after its own `show`.
#[test]
fn every_show_event_goes_out_after_its_windows_show() {
    let mut r = Rig::with("unused", |d| d.mic_silent = true);
    r.send(Input::Hotkey);
    r.send(Input::Enter); // the silent card: a new Show, Centered
    r.send(Input::Retry); // listens again over the target: another
    r.send(Input::Cancel);
    r.send(Input::AgentKey);
    let d = r.env.d();
    assert!(
        d.shows_at_show_event.len() >= 3,
        "the take, the card and the agent each showed: {:?}",
        d.shows_at_show_event
    );
    for (i, at) in d.shows_at_show_event.iter().enumerate() {
        assert!(
            *at > i,
            "Show event {} went out when only {at} window shows had happened (it must follow its own)",
            i + 1
        );
    }
}

/// The agent's take too: a silent mic on Enter is the same card, and nothing is sent.
#[test]
fn a_silent_agent_take_shows_the_silent_card() {
    let mut r = Rig::with("unused", |d| d.mic_silent = true);
    r.send(Input::AgentKey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::Error {
            message: "mic_silent: ".into()
        })
    );
    assert!(r.env.d().agent_jobs.is_empty());
    // vb-hunt-d-M2: Retry on the card listens again (begin), as a dictation's does. It went to
    // the agent's resend, which found nothing to send and closed the overlay.
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Dictating);
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::AgentStart),
        "the take starts again, not Hide"
    );
    {
        let d = r.env.d();
        assert!(d.listening && d.held && d.armed, "listening again");
        assert!(d.agent_jobs.is_empty(), "nothing is sent");
    }
}

/// vc-micsilent-L1: the agent key's second press sends, as Enter does, so on a silent take it
/// shows the same card and sends nothing (it is not a cancel, as the dictation keybind's is).
#[test]
fn a_silent_agent_take_sent_with_the_agent_key_shows_the_silent_card() {
    let mut r = Rig::with("unused", |d| d.mic_silent = true);
    r.send(Input::AgentKey);
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::Failed, "the second press sends");
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::Error {
            message: "mic_silent: ".into()
        })
    );
    assert!(r.env.d().agent_jobs.is_empty(), "nothing is sent");
}

/// vb-hunt-d-M2: an agent take whose mic failed to start: Retry listens again, as for a
/// dictation, instead of closing.
#[test]
fn a_mic_failure_on_an_agent_take_retry_listens_again() {
    let mut r = Rig::with("unused", |d| {
        d.listen_error = Some("no input device".into())
    });
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::Failed);
    r.env.d().listen_error = None;
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.env.d().listening);
    r.say("book a table for two");
    r.send(Input::Enter);
    assert_eq!(
        r.env.d().agent_jobs,
        vec!["book a table for two".to_string()]
    );
}

/// Cancelling never shows the silent card: Esc in the agent's take, the overlay's cancel, or the
/// keybind pressed again.
#[test]
fn cancelling_a_silent_take_shows_no_card() {
    let no_card = |r: &Rig| {
        assert_eq!(r.s.state(), State::Idle);
        assert!(
            !r.events()
                .iter()
                .any(|e| matches!(e, OverlayEvent::Error { .. })),
            "{:?}",
            r.events()
        );
    };
    let mut r = Rig::with("unused", |d| d.mic_silent = true);
    r.send(Input::AgentKey);
    r.send(Input::Esc);
    no_card(&r);
    let mut r = Rig::with("Hello.", |d| d.mic_silent = true);
    r.send(Input::Hotkey);
    r.send(Input::Cancel);
    no_card(&r);
    let mut r = Rig::with("Hello.", |d| d.mic_silent = true);
    r.send(Input::Hotkey);
    r.send(Input::Hotkey);
    no_card(&r);
}

/// Words win: a take with words is never the silent card, whatever the zero count says; and a
/// take with no words from a mic that is not silent still closes quietly, as before.
#[test]
fn words_or_a_live_mic_mean_no_silent_card() {
    let mut r = Rig::with("Hello.", |d| d.mic_silent = true);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert!(!r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Error { .. })));
    assert_eq!(r.draft_prompts().len(), 1);
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Idle);
    assert!(!r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Error { .. })));
}

#[test]
fn nothing_said_closes_on_enter() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.draft_prompts().is_empty() && r.env.d().inserted.is_empty());
}

#[test]
fn prefix_is_prefilled_while_dictating() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    assert_eq!(r.llm.prefills.lock().unwrap().len(), 1);
}

/// VB H1: a failure lets go of Enter, focus and the work-mode hold; Retry takes them back.
#[test]
fn failure_lets_go_of_enter_and_the_hold() {
    let mut r = Rig::new("Hello.");
    r.llm.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    {
        let d = r.env.d();
        assert!(!d.armed, "Enter works in every app while the card is up");
        assert!(!d.held && !d.focusable && !d.listening);
    }
    r.llm.fail.store(false, std::sync::atomic::Ordering::SeqCst);
    r.send(Input::Retry);
    assert!(r.env.d().armed && r.env.d().held);
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn mic_failure_lets_go_of_enter_and_retry_listens_again() {
    let mut r = Rig::with("Hello.", |d| {
        d.listen_error = Some("no input device".into())
    });
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::Failed);
    assert!(!r.env.d().armed && !r.env.d().held);
    r.env.d().listen_error = None;
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.env.d().armed && r.env.d().held && r.env.d().listening);
}

/// VB H2 (Review Focus 1): a hook Windows dropped mid-session hands the keys to the overlay.
#[test]
fn dead_hook_mid_session_falls_back() {
    dead_hook_falls_back(Duration::ZERO);
}

/// df-flowfake-quietgap-M1: the same on a loaded machine (the rewrite reports 2 s late).
#[test]
fn dead_hook_mid_session_falls_back_loaded() {
    dead_hook_falls_back(LOADED);
}

fn dead_hook_falls_back(slow: Duration) {
    let mut r = Rig::new("Hello.");
    *r.llm.slow.lock().unwrap() = slow;
    r.send(Input::Hotkey);
    r.say("hello");
    assert!(r.env.d().armed && !r.env.d().focusable);
    r.env.d().alive = false;
    r.s.poll();
    assert!(
        !r.env.d().armed && r.env.d().focusable,
        "the overlay takes the keys"
    );
    r.send(Input::Accept); // the overlay's Enter
    r.send(Input::Accept);
    assert!(r.env.d().inserted.is_empty());
    assert_eq!(r.env.d().clipboard, ["Hello."]);
}

/// vb-hunt-d-H3: a fallback that left the text on the clipboard. The overlay had the keyboard; the
/// keybind pressed again during the "Copied" dwell opens the next take.
fn fallback_insert_then_keybind_in_the_dwell(r: &mut Rig) {
    r.send(Input::Hotkey);
    r.say("hello");
    r.env.d().alive = false;
    r.s.poll();
    assert!(r.env.d().focused, "the overlay took the keys");
    r.send(Input::Accept);
    r.send(Input::Accept);
    assert_eq!(r.env.d().clipboard, ["Hello."]);
    assert_eq!(r.s.state(), State::Notice, "the Copied dwell");
    // A new hook for the next take; the keybind again, inside the dwell.
    r.env.d().alive = true;
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    r.send(Input::Enter);
}

/// vb-hunt-d-H3: after a fallback insert the overlay gives the keyboard back to the app, so the
/// user's Ctrl+V and the next take both go there, never into the overlay.
#[test]
fn a_fallback_insert_gives_the_keyboard_back_to_the_app() {
    let mut r = Rig::with("Hello.", |d| d.focusable_style_only = true);
    fallback_insert_then_keybind_in_the_dwell(&mut r);
    // Checked first: the overlay gave the keyboard back (even a target re-chosen at the next
    // keybind leaves a Ctrl+V pressed during the dwell in the overlay).
    assert_eq!(
        r.env.d().restored,
        [42],
        "focus back to the app after the insert"
    );
    assert_eq!(
        r.env.d().inserted,
        [(42, "Hello.".to_string())],
        "the next take went into the app, not the overlay ({OVERLAY_HWND})"
    );
}

/// vb-hunt-d-H3: when Windows won't give the foreground back, the overlay (Whisper's own window)
/// is still never taken as the next take's target: the app the last take was for is.
#[test]
fn the_overlay_is_never_a_takes_target() {
    let mut r = Rig::with("Hello.", |d| {
        d.focusable_style_only = true;
        d.focus_back_refused = true;
    });
    fallback_insert_then_keybind_in_the_dwell(&mut r);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Hello.".to_string())],
        "the next take went into the app, not the overlay ({OVERLAY_HWND})"
    );
}

/// One of Whisper's own windows that is not the overlay (the meeting notepad, the Words field, the
/// agent input): Whisper's process, another window, with a text box.
const WHISPER_MAIN_HWND: isize = 77;
fn whisper_window(app: &Target) -> Target {
    Target {
        hwnd: WHISPER_MAIN_HWND,
        kind: TargetKind::TextBox,
        pid: std::process::id(),
        ..overlay_target(app)
    }
}

/// vb-dH3-M1: only the overlay is never a target. A take started in another Whisper window goes
/// into that window, not into the app the last take went to (an app the user may not even see).
#[test]
fn a_take_in_another_whisper_window_goes_there() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    r.send(Input::Enter);
    assert_eq!(r.env.d().inserted, [(42, "Hello.".to_string())]);
    // The user clicks into Whisper's main window and presses the keybind there.
    let main = whisper_window(&r.env.d().target);
    r.env.d().target = main;
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    r.send(Input::Enter);
    assert_eq!(
        r.env.d().inserted,
        [
            (42, "Hello.".to_string()),
            (WHISPER_MAIN_HWND, "Hello.".to_string())
        ],
        "a take in Whisper's own window goes there, not to the last take's app"
    );
}

/// VB H3: while commenting the hook is off, so the overlay's Enter submits what was typed; a
/// stray hook Enter never submits or loses it.
#[test]
fn typed_comment_is_submitted_by_the_overlay() {
    let mut r = Rig::new("Hi there.");
    r.reach_draft("hi there");
    r.send(Input::StartComment);
    assert!(!r.env.d().armed && r.env.d().focusable);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Commenting, "a stray Enter does nothing");
    r.send(Input::SubmitComment("more formal".into()));
    assert_eq!(r.env.d().comments[0].1.text, "more formal");
    assert_eq!(r.s.state(), State::Draft);
    assert!(
        r.env.d().armed && !r.env.d().focusable,
        "the hook is back for accept"
    );
}

/// VB F-M2: a text model that didn't start is an error card, never Loading forever.
#[test]
fn text_model_start_failure_shows_an_error() {
    let mut r = Rig::with("Hello.", |d| {
        d.llm_ready = false;
        d.llm_failed = Some("model file missing: gemma.gguf".into());
    });
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert!(r.events().iter().any(
        |e| matches!(e, OverlayEvent::Error { message } if message.starts_with("model_missing: "))
    ));
    r.send(Input::AcceptPlain);
    assert_eq!(r.env.d().inserted, [(42, "hello".to_string())]);
}

#[test]
fn text_model_failing_while_loading_ends_the_wait() {
    let mut r = Rig::with("Hello.", |d| d.llm_ready = false);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.env.d().llm_failed = Some("llama-server exited with code 3".into());
    r.s.poll();
    assert_eq!(r.s.state(), State::Failed);
    assert!(r.events().iter().any(
        |e| matches!(e, OverlayEvent::Error { message } if message.starts_with("model_failed: "))
    ));
}

/// VB F-M4: Enter ends the speech segment under way.
#[test]
fn enter_flushes_the_speech() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.env.d().flushes, 1);
}

#[test]
fn plain_with_nothing_said_inserts_nothing() {
    let mut r = Rig::with("Hello.", |d| d.llm_ready = false);
    r.send(Input::Hotkey);
    r.send(Input::AcceptPlain);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
}

/// t6-vf-153: a dictation notice reaches the new overlay through the `overlay` event, shown
/// centred with Enter let go, and the card's close hides it.
#[test]
fn notice_shows_through_the_overlay_event() {
    let mut r = Rig::new("Hello.");
    let card = OverlayEvent::Error {
        message: "mic_missing: no input device".into(),
    };
    r.send(Input::Notice(card.clone()));
    let ev = r.events();
    assert_eq!(
        ev[ev.len() - 2..],
        [
            OverlayEvent::Show {
                placement: Placement::Centered,
                rect: None
            },
            card
        ]
    );
    assert_eq!(r.s.state(), State::Failed);
    assert!(!r.env.d().armed);
    r.send(Input::DismissNotice);
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

/// A notice during a dictation replaces the overlay and keeps the words for the plain insert.
#[test]
fn notice_mid_dictation_keeps_the_words() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    assert_eq!(r.s.state(), State::Failed);
    assert!(!r.env.d().held && !r.env.d().armed);
    r.send(Input::AcceptPlain);
    assert_eq!(r.env.d().inserted, [(42, "hello".to_string())]);
}

impl Rig {
    fn steps(&self) -> Vec<Prompt> {
        self.llm
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| is_segment_step(p))
            .cloned()
            .collect()
    }
}

/// Ten distinct words (`w{k}x1` .. `w{k}x10`); `start_pushes()` of them reach the step start.
fn ten(k: usize) -> String {
    (1..=10)
        .map(|w| format!("w{k}x{w}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many `ten(k)` segments reach the light edit's step start (`SEGMENT_START_WORDS`).
fn start_pushes() -> usize {
    whisper_ai::rewrite::SEGMENT_START_WORDS.div_ceil(10)
}

fn final_of(text: &str) -> Input {
    Input::Speech(SpeechEvent::Final {
        text: text.into(),
        start_ms: 0,
        end_ms: 1,
    })
}

/// Task 18b with decision 47: in basic, closed segments are cleaned while the user still talks once
/// the dictation reaches the step start; the first step takes everything said so far.
#[test]
fn steps_start_at_the_step_start_in_basic() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    r.send(Input::Hotkey);
    let n0 = start_pushes();
    for k in 1..n0 {
        r.say(&ten(k));
    }
    assert!(r.steps().is_empty(), "under the start: no step yet");
    r.say(&ten(n0));
    // The step goes to the model on the segment worker's own thread, which reports nothing back
    // yet, so `settle` can't wait for it: wait for the step itself (df-flowfake-quietgap-M1).
    assert!(
        reaches(&r.llm.started_steps, 1),
        "at the start: a step starts"
    );
    let steps = r.steps();
    assert_eq!(steps.len(), 1, "at the start: the first step");
    assert!(
        steps[0].suffix.starts_with("[1] w1x1 "),
        "{}",
        steps[0].suffix
    );
    let last = format!("w{n0}x10");
    assert!(steps[0].suffix.ends_with(&last), "{}", steps[0].suffix);
}

/// Decision 47: a basic dictation under the step start (`SEGMENT_START_WORDS`) runs no steps while
/// talking; it is one whole call at Enter (when the fast path doesn't take it).
#[test]
fn short_basic_dictation_is_one_call_at_enter() {
    let mut r = Rig::with("So the plan for tomorrow is simple.", |d| {
        d.mode_for = "basic".into()
    });
    r.send(Input::Hotkey);
    r.say("um so the plan for tomorrow is simple");
    assert!(r.steps().is_empty(), "no step under the step start");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.steps().is_empty());
    assert_eq!(r.draft_prompts().len(), 1, "one whole call at Enter");
    // It streams into the overlay like any draft (CoS ruling on VB 18b M4).
    assert!(
        r.events()
            .iter()
            .any(|e| matches!(e, OverlayEvent::DraftChunk { .. })),
        "events: {:?}",
        r.events()
    );
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "So the plan for tomorrow is simple.".to_string())]
    );
}

/// At Enter the running step is awaited, then the last one runs; the draft keeps every part in
/// the order spoken.
#[test]
fn enter_waits_for_running_step_then_last() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    *r.llm.step_delay.lock().unwrap() = Duration::from_millis(150);
    r.send(Input::Hotkey);
    let n0 = start_pushes();
    for k in 1..n0 {
        r.say(&ten(k));
    }
    // The segment reaching the step start starts a step; Enter comes while it runs, with words
    // still unfinished.
    r.s.handle(final_of(&ten(n0)));
    let last = "we meet at the office at nine";
    r.s.handle(Input::Speech(SpeechEvent::Partial { text: last.into() }));
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Dictating, "waiting for the last Final");
    r.send(final_of(last));
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    r.send(Input::Accept);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    let text = &ins[0].1;
    let a = text.find("w1x1").expect("first part kept");
    let b = text.find("office at nine").expect("the part at Enter kept");
    assert!(a < b, "{text}");
    // Whole words: "w1x1" is also the start of "w1x10".
    let padded = format!(" {} ", text.trim_end_matches('.'));
    let last = format!("w{n0}x10");
    for part in ["w1x1", last.as_str(), "office at nine"] {
        let n = padded.matches(&format!(" {part} ")).count();
        assert_eq!(n, 1, "{part} once: {text}");
    }
    assert_eq!(r.steps().len(), 2, "the running step, then the last");
    assert!(r.draft_prompts().is_empty(), "no whole-draft call");
}

/// A clean short sentence in basic is the tidy: no model call at all, even while it loads.
#[test]
fn fast_path_skips_queue() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.llm_ready = false;
        d.no_rules = true;
    });
    r.send(Input::Hotkey);
    r.say("I'll be there by 6");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    assert!(
        r.llm.prompts.lock().unwrap().is_empty(),
        "nothing went to the model"
    );
    assert!(!r.has(&OverlayEvent::Loading));
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "I'll be there by 6.".to_string())]
    );
}

/// t10 W2: the user's words fix what was heard before anything else reads it. The live line, the
/// fast path's tidy and the inserted text all have the stored spelling, and each use is counted.
#[test]
fn the_word_list_fixes_what_was_heard() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.no_rules = true;
        d.lexicon.entries = vec![
            Entry {
                id: 1,
                text: "Tauri".into(),
                heard: vec!["Tori".into()],
            },
            Entry {
                id: 2,
                text: "Oriven".into(),
                heard: vec!["Orivage".into()],
            },
        ];
    });
    r.send(Input::Hotkey);
    r.say("Orivage built it in Tori");
    assert!(
        r.has(&OverlayEvent::Live {
            done: "Oriven built it in Tauri".into(),
            partial: String::new(),
        }),
        "events: {:?}",
        r.events()
    );
    r.send(Input::Enter);
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Oriven built it in Tauri.".to_string())]
    );
    assert_eq!(r.env.d().used, vec![2, 1]);
}

fn tauri_and_oriven() -> Vec<Entry> {
    vec![
        Entry {
            id: 1,
            text: "Tauri".into(),
            heard: vec!["Tori".into()],
        },
        Entry {
            id: 2,
            text: "Oriven".into(),
            heard: vec!["Orivage".into()],
        },
    ]
}

/// d198: a cold start (the user's words and modes not loaded yet) records at once. The words
/// and the mode are read when the take ends: Enter waits for the load, and the take uses the
/// loaded words, each use counted, and the loaded mode.
#[test]
fn a_cold_take_waits_at_its_end_for_the_words_and_mode() {
    let mut r = Rig::with("Hello from the email mode.", |d| {
        d.loaded = false;
        // Before the load the app has only its default mode, and no words.
        d.mode_for = "email".into();
        d.no_rules = true;
    });
    r.send(Input::Hotkey);
    assert!(r.env.d().listening, "recording starts at once");
    r.say("Orivage built it in Tori");
    r.send(Input::Enter);
    assert_ne!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.draft_prompts().is_empty() && r.env.d().inserted.is_empty());
    {
        let mut d = r.env.d();
        d.loaded = true;
        d.lexicon.entries = tauri_and_oriven();
        d.mode_for = "basic".into();
    }
    r.advance(Duration::from_millis(50));
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.has(&OverlayEvent::Mode {
        label: "basic".into()
    }));
    assert!(
        r.draft_prompts().is_empty(),
        "the loaded mode, basic: no model call"
    );
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Oriven built it in Tauri.".to_string())]
    );
    assert_eq!(r.env.d().used, vec![2, 1]);
    assert_eq!(r.env.d().not_loaded, 0);
}

/// d198: when the words and modes still haven't loaded STORE_WAIT after the take ends, the take
/// goes on with the defaults, and the app is told (its notice and log).
#[test]
fn a_cold_take_past_the_wait_uses_the_defaults() {
    let mut r = Rig::with("unused", |d| {
        d.loaded = false;
        d.mode_for = "basic".into();
        d.no_rules = true;
    });
    r.send(Input::Hotkey);
    assert!(r.env.d().listening, "recording starts at once");
    r.say("Orivage built it in Tori");
    r.send(Input::Enter);
    r.advance(STORE_WAIT - Duration::from_millis(100));
    assert_ne!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.env.d().not_loaded, 0);
    r.advance(Duration::from_millis(200));
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.env.d().not_loaded, 1, "the app is told once");
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Orivage built it in Tori.".to_string())]
    );
    assert!(r.env.d().used.is_empty());
}

/// t10 W5: a typed edit of the draft is what gets inserted, and the words swapped in it are
/// learned: one "Learned" notice each after Inserted (the one-time after-paste question on the
/// first only), with the overlay kept up for them.
#[test]
fn an_edited_draft_teaches_the_swapped_words() {
    let mut r = Rig::new("Ask Orivage to review the Tori build.");
    r.reach_draft("ask orivage to review the tori build");
    r.send(Input::AcceptEdited(
        "Ask Oriven to review the Tauri build.".into(),
    ));
    assert_eq!(
        r.env.d().inserted,
        [(42, "Ask Oriven to review the Tauri build.".to_string())]
    );
    assert_eq!(
        r.env.d().learn_calls,
        vec![
            ("Orivage".to_string(), "Oriven".to_string()),
            ("Tori".to_string(), "Tauri".to_string())
        ]
    );
    let ev = r.events();
    let at = ev
        .iter()
        .position(|e| {
            *e == OverlayEvent::Inserted {
                via: InsertedVia::Pasted,
            }
        })
        .expect("Inserted sent");
    assert_eq!(
        &ev[at + 1..],
        &[
            OverlayEvent::Learned {
                id: 1,
                text: "Oriven".into(),
                heard: "Orivage".into(),
                active: false,
                ask_after_paste: true,
            },
            OverlayEvent::Learned {
                id: 2,
                text: "Tauri".into(),
                heard: "Tori".into(),
                active: false,
                ask_after_paste: false,
            },
        ]
    );
    assert_eq!(r.s.state(), State::Notice, "kept up for the notice");
    r.advance(LEARNED_DWELL - Duration::from_millis(100));
    assert_eq!(r.s.state(), State::Notice);
    r.advance(Duration::from_millis(200));
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

/// d197: pasting never waits for the database. An accepted edit with three swapped words while the
/// database is busy (the learns don't answer): the text is inserted at once, before any learn. The
/// learns follow in the background, and their notices show when they answer, with the overlay
/// kept up for them.
#[test]
fn d197_an_edited_draft_is_pasted_before_any_word_is_learned() {
    let mut r = Rig::with("Ask Orivage to review the Tori build in Volcan.", |d| {
        d.learns_held = true
    });
    r.reach_draft("ask orivage to review the tori build in volcan");
    r.send(Input::AcceptEdited(
        "Ask Oriven to review the Tauri build in Vulkan.".into(),
    ));
    assert_eq!(
        r.env.d().inserted,
        [(
            42,
            "Ask Oriven to review the Tauri build in Vulkan.".to_string()
        )]
    );
    assert_eq!(
        r.env.d().ops,
        ["insert"],
        "the paste waited for no learn: none ran before it"
    );
    assert!(r.has(&OverlayEvent::Inserted {
        via: InsertedVia::Pasted
    }));
    r.release_learns();
    assert_eq!(r.env.d().ops, ["insert", "learn", "learn", "learn"]);
    let learned: Vec<(String, bool)> = r
        .events()
        .into_iter()
        .filter_map(|e| match e {
            OverlayEvent::Learned {
                text,
                ask_after_paste,
                ..
            } => Some((text, ask_after_paste)),
            _ => None,
        })
        .collect();
    assert_eq!(
        learned,
        [
            ("Oriven".to_string(), true),
            ("Tauri".to_string(), false),
            ("Vulkan".to_string(), false)
        ],
        "the notices, the one-time question on the first"
    );
    assert_eq!(r.s.state(), State::Notice, "kept up for the notices");
    r.advance(LEARNED_DWELL + Duration::from_millis(100));
    assert_eq!(r.s.state(), State::Idle);
}

/// d197: learns that answer only after the overlay has gone are stored with no card: nothing pops
/// up over what the person does next.
#[test]
fn d197_learns_that_answer_late_show_no_card() {
    let mut r = Rig::with("Ask Orivage to review.", |d| d.learns_held = true);
    r.reach_draft("ask orivage to review");
    r.send(Input::AcceptEdited("Ask Oriven to review.".into()));
    assert_eq!(r.env.d().ops, ["insert"]);
    r.advance(Duration::from_secs(10));
    assert_eq!(
        r.s.state(),
        State::Idle,
        "the overlay didn't wait for the database"
    );
    r.release_learns();
    assert_eq!(r.env.d().ops, ["insert", "learn"], "learned all the same");
    assert!(!r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Learned { .. })));
    assert_eq!(r.s.state(), State::Idle);
}

/// t10 W5 (Meetings FE's gap): typing into the draft lets go of the Enter hook and asks for the
/// keyboard, so Enter can't paste the unedited draft; giving up re-arms it.
#[test]
fn editing_the_draft_takes_the_keyboard() {
    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    assert!(r.env.d().armed);
    r.send(Input::StartEdit);
    assert!(!r.env.d().armed, "Enter goes to the overlay's box");
    assert!(r.env.d().focused, "the overlay asked for the keyboard");
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::EndEdit);
    assert!(r.env.d().armed, "back on for the Enter that accepts");
    assert!(r.env.d().restored.contains(&42), "focus back to the app");
    // Edit again and accept through the overlay: the edited text goes in.
    r.send(Input::StartEdit);
    r.send(Input::AcceptEdited("Ask Oriven to review.".into()));
    assert_eq!(
        r.env.d().inserted,
        [(42, "Ask Oriven to review.".to_string())]
    );
}

/// cl-read-dH2-L1: the hook dies while the draft is being edited (Windows dropped it). Giving the
/// edit up can't re-arm it, so the piece falls back as for any dead hook: the overlay takes the keys
/// and tells the user (Fallback), and its Enter copies to the clipboard instead of pasting.
#[test]
fn ending_an_edit_with_the_hook_dead_falls_back_to_the_clipboard() {
    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    r.send(Input::StartEdit);
    assert!(!r.env.d().armed);
    r.env.d().alive = false;
    r.send(Input::EndEdit);
    assert!(
        !r.env.d().armed && r.env.d().focusable,
        "the overlay took the keys: events {:?}",
        r.events()
    );
    assert_eq!(fallbacks(&r), [OverlayEvent::Fallback { on: true }]);
    assert_eq!(r.s.state(), State::Draft, "the draft is still there");
    r.send(Input::Accept); // the overlay's Enter
    r.send(Input::Accept);
    assert!(r.env.d().inserted.is_empty(), "nothing is pasted");
    assert_eq!(r.env.d().clipboard, ["Ask Orivage to review."]);
}

/// t10 W5: with learning off, or an edit of punctuation only, the edited text is just inserted.
#[test]
fn an_edit_that_teaches_nothing_is_only_inserted() {
    let mut r = Rig::with("Ask Orivage to review.", |d| d.learning = false);
    r.reach_draft("ask orivage to review");
    r.send(Input::AcceptEdited("Ask Oriven to review.".into()));
    assert_eq!(
        r.env.d().inserted,
        [(42, "Ask Oriven to review.".to_string())]
    );
    assert!(!r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Learned { .. })));
    assert_eq!(r.s.state(), State::Idle, "a paste hides at once");

    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    r.send(Input::AcceptEdited("Ask Orivage to review!".into()));
    assert!(r.env.d().learn_calls.is_empty());
    assert_eq!(r.s.state(), State::Idle);
}

/// vb-hunt-d-H2: poll() while editing. Clicking into the draft lets go of the Enter hook on
/// purpose (start_edit); poll() read that as a dead hook and fell back, so the edit's Enter
/// copied to the clipboard (over the user's) instead of pasting. A disarmed hook while editing is
/// not a dead one.
#[test]
fn poll_while_editing_never_falls_back_to_the_clipboard() {
    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    r.send(Input::StartEdit);
    assert!(!r.env.d().armed);
    let asks = r.env.d().focus_asks;
    r.s.poll();
    r.advance(Duration::from_secs(1));
    assert_eq!(r.env.d().focus_asks, asks, "poll() did not fall back");
    r.send(Input::AcceptEdited("Ask Oriven to review.".into()));
    assert_eq!(
        r.env.d().inserted,
        [(42, "Ask Oriven to review.".to_string())]
    );
    assert!(
        r.env.d().clipboard.is_empty(),
        "the user's clipboard is untouched"
    );
    assert!(r.has(&OverlayEvent::Inserted {
        via: InsertedVia::Pasted
    }));
}

/// vb-hunt-d-H2: poll() while editing, then the edit is given up: the hook comes back for the
/// Enter that accepts, and that Enter pastes.
#[test]
fn poll_while_editing_then_end_edit_puts_the_hook_back() {
    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    r.send(Input::StartEdit);
    r.s.poll();
    r.send(Input::EndEdit);
    assert!(
        r.env.d().armed && !r.env.d().focusable,
        "back on for the Enter that accepts"
    );
    r.s.poll();
    r.send(Input::Enter);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Ask Orivage to review.".to_string())]
    );
    assert!(r.env.d().clipboard.is_empty());
}

/// vb-hunt-d-H2: poll() while editing is let off only during the edit. An error card ends the
/// edit; after Retry, a hook Windows really dropped still hands the keys to the overlay.
#[test]
fn poll_while_editing_ends_with_an_error_card() {
    let mut r = Rig::new("Ask Orivage to review.");
    r.reach_draft("ask orivage to review");
    r.send(Input::StartEdit);
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    assert_eq!(r.s.state(), State::Failed);
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Draft);
    assert!(r.env.d().armed);
    r.env.d().alive = false;
    r.s.poll();
    assert!(
        !r.env.d().armed && r.env.d().focusable,
        "the overlay takes the keys"
    );
}

/// t6-31 §A: the agent key opens the voice agent. What was said goes to the agent as said (the
/// user's word fixes and the self-correction pre-pass, no light edit and no model call), "Sent to
/// agent" shows, and the overlay closes after AGENT_SENT_DWELL.
#[test]
fn the_agent_key_sends_what_was_said() {
    let mut r = Rig::with("unused", |d| {
        d.lexicon.entries = vec![Entry {
            id: 1,
            text: "Tauri".into(),
            heard: vec!["Tori".into()],
        }];
    });
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.has(&OverlayEvent::AgentStart), "events: {:?}", r.events());
    assert!(!r
        .events()
        .iter()
        .any(|e| matches!(e, OverlayEvent::Mode { .. })));
    {
        let d = r.env.d();
        assert!(d.esc && d.stop, "Esc and Shift+Esc are the agent's");
    }
    r.say("rebuild the Tori app at three pm, no wait, four pm");
    assert!(r.has(&OverlayEvent::AgentText {
        text: "rebuild the Tauri app at three pm, no wait, four pm".into()
    }));
    r.send(Input::Enter);
    assert_eq!(
        r.env.d().agent_jobs,
        vec!["rebuild the Tauri app at four pm".to_string()]
    );
    assert!(r.llm.prompts.lock().unwrap().is_empty(), "no light edit");
    assert!(r.has(&OverlayEvent::AgentSent));
    assert!(r.env.d().inserted.is_empty(), "nothing is typed");
    assert_eq!(r.s.state(), State::Notice);
    {
        let d = r.env.d();
        assert!(
            !d.armed && !d.stop && !d.held,
            "keys, Shift+Esc and the hold let go"
        );
    }
    r.advance(AGENT_SENT_DWELL - Duration::from_millis(100));
    assert_eq!(r.s.state(), State::Notice);
    r.advance(Duration::from_millis(200));
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

/// t6-31 §A: a second press of the agent key sends, as Enter does.
#[test]
fn a_second_agent_key_press_sends() {
    let mut r = Rig::new("unused");
    r.send(Input::AgentKey);
    r.say("summarise my unread club emails");
    r.send(Input::AgentKey);
    assert_eq!(
        r.env.d().agent_jobs,
        vec!["summarise my unread club emails".to_string()]
    );
    assert!(r.has(&OverlayEvent::AgentSent));
}

/// t6-31 §A: Esc cancels the take, and an empty or silent take sends nothing.
#[test]
fn esc_or_an_empty_take_sends_nothing() {
    let mut r = Rig::new("unused");
    r.send(Input::AgentKey);
    r.say("book a table");
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
    r.send(Input::AgentKey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().agent_jobs.is_empty());
    assert!(!r.has(&OverlayEvent::AgentSent));
}

/// t6-31 §A: with work mode off, the same prompt as dictation, naming the agent; the key again
/// gives it up.
#[test]
fn work_mode_off_asks_for_the_agent() {
    let mut r = Rig::with("unused", |d| d.work = WmState::Off);
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::WorkPrompt);
    assert_eq!(r.env.d().work_features, vec!["agent".to_string()]);
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().agent_jobs.is_empty());
}

/// t6-31 (decision 71): Shift+Esc (or the overlay's button) stops all agent jobs; the take is
/// cancelled and the overlay says how many stopped.
#[test]
fn stop_all_from_the_voice_agent() {
    let mut r = Rig::new("unused");
    r.send(Input::AgentKey);
    r.say("never mind");
    r.send(Input::StopAll);
    // d204: the stop runs on its own thread, so its report is waited for.
    r.stop_ended();
    assert_eq!(r.env.d().stop_alls, 1);
    assert!(r.env.d().agent_jobs.is_empty(), "the take isn't sent");
    assert!(r.has(&OverlayEvent::AgentStopped { stopped: 3 }));
    assert_eq!(r.s.state(), State::Notice);
    r.advance(AGENT_SENT_DWELL + Duration::from_millis(10));
    assert_eq!(r.s.state(), State::Idle);
    // Outside the voice agent, Shift+Esc means nothing.
    r.send(Input::StopAll);
    // A stop that did start would say Stopping at once, before its thread has run.
    let said = r.events();
    let stopping = said
        .iter()
        .filter(|e| matches!(e, OverlayEvent::AgentStopping));
    assert_eq!(stopping.count(), 1);
    assert_eq!(r.env.d().stop_alls, 1);
}

/// d204: holds the fake agent's lock, as a busy whisper.db holds the real one (d197), until
/// `let go` is sent, or for 20 s at most, so a session that waits on it fails its test instead of
/// hanging it.
fn hold_agent() -> (Arc<Mutex<()>>, std::sync::mpsc::Sender<()>) {
    let gate = Arc::new(Mutex::new(()));
    let (let_go, wait) = std::sync::mpsc::channel::<()>();
    let (ready, is_held) = std::sync::mpsc::channel();
    let held = gate.clone();
    std::thread::spawn(move || {
        let _held = held.lock().unwrap();
        let _ = ready.send(());
        let _ = wait.recv_timeout(Duration::from_secs(20));
    });
    is_held.recv().unwrap();
    (gate, let_go)
}

/// d204 (1): Shift+Esc says "Stopping…" at once while the agent is busy (its lock held, as by a
/// busy whisper.db), so the session never waits on it (d197); the count follows when the stop
/// ends, and the overlay closes after the dwell as it did.
#[test]
fn shift_esc_says_stopping_at_once_and_the_count_when_the_stop_ends() {
    let (gate, let_go) = hold_agent();
    let mut r = Rig::with("unused", |d| d.stop_gate = Some(gate));
    r.send(Input::AgentKey);
    r.say("never mind");
    let pressed = std::time::Instant::now();
    r.send(Input::StopAll);
    assert!(
        pressed.elapsed() < Duration::from_secs(2),
        "Shift+Esc waited for the agent"
    );
    assert!(
        r.has(&OverlayEvent::AgentStopping),
        "events: {:?}",
        r.events()
    );
    assert_eq!(r.s.state(), State::Notice);
    assert!(r.env.d().agent_jobs.is_empty(), "the take isn't sent");
    let _ = let_go.send(());
    r.stop_ended();
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::AgentStopped { stopped: 3 })
    );
    assert_eq!(r.env.d().stop_alls, 1);
    r.advance(AGENT_SENT_DWELL + Duration::from_millis(10));
    assert_eq!(r.s.state(), State::Idle);
}

/// d204 (2): "stopped" shows only once the stop has ended: not while the agent is still busy,
/// however long that is, and never for a stop that failed (the app tells that through
/// `write_failed`; the card says it too while the overlay is still up).
#[test]
fn stopped_shows_only_once_the_jobs_have_stopped() {
    let (gate, let_go) = hold_agent();
    let mut r = Rig::with("unused", |d| {
        d.stop_gate = Some(gate);
        d.stop_fails = true;
    });
    r.send(Input::AgentKey);
    r.say("cancel everything");
    r.send(Input::StopAll);
    r.advance(AGENT_SENT_DWELL * 3);
    assert_eq!(r.s.state(), State::Notice, "the overlay waits for the stop");
    assert!(r.has(&OverlayEvent::AgentStopping));
    assert!(!r.has(&OverlayEvent::Hide), "closed before the stop ended");
    let _ = let_go.send(());
    r.stop_ended();
    let stopped = |e: &OverlayEvent| matches!(e, OverlayEvent::AgentStopped { .. });
    assert!(
        !r.events().iter().any(stopped),
        "a failed stop said stopped"
    );
    assert!(r.events().iter().any(
        |e| matches!(e, OverlayEvent::Error { message } if message.contains("weren't stopped"))
    ));
    assert!(!r.env.d().held, "the take let go of work mode");
}

/// d204 (3): a late result never covers or closes a newer overlay. Stop all still waits on the
/// agent when the user starts a dictation; when the stop ends, nothing reaches the dictation's
/// overlay, and its dwell never closes it.
#[test]
fn a_late_stop_result_never_covers_a_newer_overlay() {
    let (gate, let_go) = hold_agent();
    let mut r = Rig::with("unused", |d| d.stop_gate = Some(gate));
    r.send(Input::AgentKey);
    r.say("never mind");
    let pressed = std::time::Instant::now();
    r.send(Input::StopAll);
    r.send(Input::Hotkey);
    assert!(
        pressed.elapsed() < Duration::from_secs(3),
        "the dictation waited for the agent"
    );
    assert_eq!(r.s.state(), State::Dictating);
    let shown = r.events().len();
    let _ = let_go.send(());
    r.stop_ended();
    assert_eq!(r.env.d().stop_alls, 1, "the stop itself still ran");
    let late = r.events()[shown..].to_vec();
    assert!(
        late.is_empty(),
        "the late result reached the overlay: {late:?}"
    );
    r.advance(AGENT_SENT_DWELL * 2);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(!r.events()[shown..].contains(&OverlayEvent::Hide));
}

/// d204 (4): the agent's lock held (a busy whisper.db) from Shift+Esc to the end: a dictation
/// starts and works, words in, draft, text inserted, while the stop still waits on the agent.
#[test]
fn a_dictation_works_while_stop_all_waits_on_the_agent() {
    let (gate, let_go) = hold_agent();
    let mut r = Rig::with("Hello world.", |d| d.stop_gate = Some(gate));
    r.send(Input::AgentKey);
    r.say("never mind");
    let pressed = std::time::Instant::now();
    r.send(Input::StopAll);
    r.reach_draft("hello world");
    r.send(Input::Accept);
    assert!(
        pressed.elapsed() < Duration::from_secs(15),
        "the dictation waited for the agent"
    );
    assert_eq!(r.env.d().inserted, [(42, "Hello world.".to_string())]);
    assert_eq!(r.env.d().stop_alls, 0, "the stop still waits on the agent");
    let _ = let_go.send(());
    r.stop_ended();
    assert_eq!(r.env.d().stop_alls, 1);
}

/// VB t6-31-be M1: when Stop all fails, the take is given up before the error card, so its Try
/// again closes the card and never sends what was said as a job.
#[test]
fn a_failed_stop_all_never_sends_the_take() {
    let mut r = Rig::with("unused", |d| d.stop_fails = true);
    r.send(Input::AgentKey);
    r.say("book a table for two");
    r.send(Input::StopAll);
    r.stop_ended();
    assert_eq!(r.s.state(), State::Failed);
    assert!(r.events().iter().any(
        |e| matches!(e, OverlayEvent::Error { message } if message.contains("weren't stopped"))
    ));
    assert!(!r.env.d().held, "the take let go of work mode");
    r.send(Input::Retry);
    assert!(r.env.d().agent_jobs.is_empty(), "no job from the take");
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

/// t6-31 §A: a failed send shows the error card; Try again sends the same take.
#[test]
fn a_failed_agent_send_can_be_retried() {
    let mut r = Rig::with("unused", |d| {
        d.agent_error = Some("the agent isn't running".into())
    });
    r.send(Input::AgentKey);
    r.say("download this week's timetable");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert!(r.events().iter().any(
        |e| matches!(e, OverlayEvent::Error { message } if message.contains("isn't running"))
    ));
    r.env.d().agent_error = None;
    r.send(Input::Retry);
    assert_eq!(
        r.env.d().agent_jobs,
        vec!["download this week's timetable".to_string()]
    );
    assert!(r.has(&OverlayEvent::AgentSent));
}

/// d194: a spoken take of `n` characters (distinct words, nothing a self-correction would touch).
fn take_of(n: usize) -> String {
    let mut s: String = (0..).map(|i| format!("w{i:05} ")).take(n / 7).collect();
    let rest = n - s.chars().count();
    if rest == 0 {
        s.pop();
        s.push('x');
    } else {
        s.push_str(&"x".repeat(rest));
    }
    assert_eq!(s.chars().count(), n);
    s
}

/// d194 (replaces VB hunt batch 5's give-up): one job limit, 16,000 characters. A take exactly at
/// it is sent.
#[test]
fn a_take_at_the_job_limit_is_sent() {
    let mut r = Rig::new("unused");
    r.send(Input::AgentKey);
    let take = take_of(16_000);
    r.say(&take);
    r.send(Input::Enter);
    assert_eq!(r.env.d().agent_jobs, vec![take]);
    assert!(r.has(&OverlayEvent::AgentSent));
}

/// d194: a take just over the limit is never sent, and its words are never lost: the error card
/// (d-H1's) gets them right before the error, so "Copy what was heard" copies them, and again after
/// every Try again. The error carries its own code, job_too_long, so the card has its own copy and
/// no Try again (Dict FE).
#[test]
fn a_take_over_the_job_limit_is_kept_to_copy_not_sent() {
    let mut r = Rig::new("unused");
    r.send(Input::AgentKey);
    let take = take_of(16_001);
    r.say(&take);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    let words_then_error = |events: &[OverlayEvent]| {
        let at = events
            .iter()
            .rposition(|e| matches!(e, OverlayEvent::Error { .. }))
            .expect("an error card");
        assert!(
            matches!(
                &events[at],
                OverlayEvent::Error { message }
                    if message == "job_too_long: 16,001 characters; the most is 16,000"
            ),
            "{:?}",
            events[at]
        );
        assert_eq!(
            events[at - 1],
            OverlayEvent::Live {
                done: take.clone(),
                partial: String::new()
            },
            "the words come right before the error, ready to copy"
        );
    };
    words_then_error(&r.events());
    assert!(r.env.d().agent_jobs.is_empty(), "the take isn't sent");
    r.send(Input::Retry);
    assert!(r.env.d().agent_jobs.is_empty(), "Try again never sends it");
    assert_eq!(
        r.s.state(),
        State::Failed,
        "the card stays, the words with it"
    );
    words_then_error(&r.events());
}

/// t6-31: the agent key does nothing while a dictation is open; the dictation goes on.
#[test]
fn the_agent_key_leaves_a_dictation_alone() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::AgentKey);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(!r.has(&OverlayEvent::AgentStart));
    assert!(r.env.d().agent_jobs.is_empty());
}

/// A rule in basic's rulesheet needs the model: the same clean sentence is not the tidy.
#[test]
fn a_rule_turns_the_fast_path_off() {
    let mut r = Rig::with("I'll be there by six.", |d| d.mode_for = "basic".into());
    r.send(Input::Hotkey);
    r.say("I'll be there by 6");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.draft_prompts().len(), 1, "the model ran");
}

/// A styled mode keeps one streamed call at Enter, with no segment steps while talking.
#[test]
fn other_modes_one_call_at_enter() {
    let mut r = Rig::new("Dear Sam, the plan is simple.");
    r.send(Input::Hotkey);
    r.say("so the plan for tomorrow is simple");
    r.say("we meet at the office at nine");
    assert!(r.steps().is_empty(), "no segment steps in email");
    r.send(Input::Enter);
    assert!(r.steps().is_empty());
    assert_eq!(r.draft_prompts().len(), 1);
    assert_eq!(r.s.state(), State::Draft);
}

/// The keybind cancels: the running step is cancelled and the queued ones never run.
#[test]
fn keybind_cancel_drops_pending_steps() {
    keybind_cancel_drops_steps(Duration::ZERO);
}

/// df-flowfake-quietgap-M1: the same on a loaded machine (the step starts 2 s late).
#[test]
fn keybind_cancel_drops_pending_steps_loaded() {
    keybind_cancel_drops_steps(LOADED);
}

fn keybind_cancel_drops_steps(slow: Duration) {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    *r.llm.slow.lock().unwrap() = slow;
    // Only its cancel ends the running step, so a loaded machine can't let it finish and start a
    // queued one before the cancel lands (as in cancel_after_enter_stops_the_finish).
    *r.llm.step_delay.lock().unwrap() = ENDLESS_STEP;
    r.send(Input::Hotkey);
    // The step start starts a step; the segments after it queue more.
    for k in 1..=8 {
        r.s.handle(final_of(&ten(k)));
    }
    // The cancel comes while that step runs, not before the worker has got to it.
    assert!(reaches(&r.llm.started_steps, 1), "a step is running");
    r.s.handle(Input::Hotkey);
    assert_eq!(r.s.state(), State::Idle);
    assert!(
        reaches(&r.llm.cancelled_steps, 1),
        "the running step is cancelled"
    );
    // Nothing more starts: the segment worker has ended, so no queued step is left to run.
    assert!(segment_worker_ended(&r), "the segment worker ended");
    assert_eq!(r.steps().len(), 1, "only the running step was sent");
    assert_eq!(
        r.llm.cancelled_steps.load(Ordering::SeqCst),
        1,
        "the running step was cancelled"
    );
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
}

/// VB r2-H1: commenting moves keyboard focus into the overlay for real, so the box gets Enter.
#[test]
fn commenting_takes_focus_for_the_box() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    assert!(!r.env.d().focused);
    r.send(Input::StartComment);
    assert!(r.env.d().focused, "the overlay took focus");
    r.send(Input::SubmitComment("shorter".into()));
    assert!(!r.env.d().focused && r.env.d().armed);
    assert_eq!(r.env.d().restored, [42], "focus went back to the target");
}

#[test]
fn cancel_while_commenting_gives_focus_back() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.send(Input::Cancel);
    assert_eq!(r.env.d().restored, [42]);
    assert!(!r.env.d().focused);
}

/// VB r2-M1: Enter with words unfinished waits briefly for their Final, so the last word lands.
#[test]
fn enter_waits_briefly_for_the_last_final() {
    let mut r = Rig::new("Hello world.");
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "hello wor".into(),
    }));
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Dictating, "waiting for the Final");
    r.send(Input::Speech(SpeechEvent::Final {
        text: "hello world".into(),
        start_ms: 0,
        end_ms: 1,
    }));
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(r.draft_prompts().pop().unwrap().suffix, "hello world");
}

/// The words of a take that ended while the speech thread still had its last seconds to decode.
fn heard(r: &mut Rig, text: &str) {
    r.send(Input::Speech(SpeechEvent::Final {
        text: text.into(),
        start_ms: 0,
        end_ms: 1,
    }));
}

fn decoded_up_to(r: &mut Rig, id: u64) {
    r.send(Input::Speech(SpeechEvent::Mark { id }));
}

/// A pause, a few last words, then Enter at once: nothing of those words shows yet, and they are
/// not lost. Enter waits for the speech thread to say it has decoded what came before.
#[test]
fn words_not_yet_shown_at_enter_are_kept() {
    let mut r = Rig::with("Draft.", |d| d.marks = true);
    r.send(Input::Hotkey);
    r.say("we should walk the long way because the path is");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Dictating, "words may still be coming");
    r.say("flooded until Monday");
    assert_eq!(r.s.state(), State::Dictating, "more may still be coming");
    decoded_up_to(&mut r, 1);
    r.settle();
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(
        r.draft_prompts().pop().unwrap().suffix,
        "we should walk the long way because the path is flooded until Monday"
    );
}

/// The Final of the words on screen at Enter is not the end when more was said after them.
#[test]
fn a_final_before_the_last_words_does_not_end_the_wait() {
    let mut r = Rig::with("Draft.", |d| d.marks = true);
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "the ferry leaves".into(),
    }));
    r.send(Input::Enter);
    heard(&mut r, "the ferry leaves");
    heard(&mut r, "at noon");
    decoded_up_to(&mut r, 1);
    r.settle();
    assert_eq!(
        r.draft_prompts().pop().unwrap().suffix,
        "the ferry leaves at noon"
    );
}

/// The answer ends the wait at once: with nothing more to decode, Enter costs no fixed delay.
#[test]
fn the_wait_ends_when_everything_said_is_decoded() {
    let mut r = Rig::with("Draft.", |d| d.marks = true);
    r.send(Input::Hotkey);
    r.say("the ferry leaves at noon");
    r.send(Input::Enter);
    decoded_up_to(&mut r, 1);
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "no time has passed");
    assert_eq!(r.env.d().flushes, 1);
}

/// A speech thread that never answers holds Enter for `HEARD_WAIT` at most.
#[test]
fn a_speech_thread_that_never_answers_does_not_hold_enter() {
    let mut r = Rig::with("Draft.", |d| d.marks = true);
    r.send(Input::Hotkey);
    r.say("the ferry leaves at noon");
    r.send(Input::Enter);
    r.advance(HEARD_WAIT - Duration::from_millis(1));
    assert_eq!(r.s.state(), State::Dictating);
    r.advance(Duration::from_millis(1));
    r.settle();
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(
        r.draft_prompts().pop().unwrap().suffix,
        "the ferry leaves at noon"
    );
}

/// Everything said is decoded but its last words are still open: their Final ends the wait, or
/// `FINAL_WAIT` does.
#[test]
fn words_still_open_when_all_is_decoded_wait_for_their_final() {
    for comes in [true, false] {
        let mut r = Rig::with("Draft.", |d| d.marks = true);
        r.send(Input::Hotkey);
        r.send(Input::Speech(SpeechEvent::Partial {
            text: "the ferry leaves at noon".into(),
        }));
        r.send(Input::Enter);
        decoded_up_to(&mut r, 1);
        assert_eq!(r.s.state(), State::Dictating);
        if comes {
            heard(&mut r, "the ferry leaves at noon");
        } else {
            r.advance(FINAL_WAIT);
        }
        r.settle();
        assert_eq!(r.s.state(), State::Draft, "the Final comes: {comes}");
        assert_eq!(
            r.draft_prompts().pop().unwrap().suffix,
            "the ferry leaves at noon"
        );
    }
}

/// A late answer to the take before never ends this take's wait.
#[test]
fn an_earlier_takes_answer_does_not_end_the_wait() {
    let mut r = Rig::with("Draft.", |d| {
        d.marks = true;
        d.flushes = 4;
    });
    r.send(Input::Hotkey);
    r.say("the ferry leaves");
    r.send(Input::Enter);
    decoded_up_to(&mut r, 4);
    assert_eq!(r.s.state(), State::Dictating);
    heard(&mut r, "at noon");
    decoded_up_to(&mut r, 5);
    r.settle();
    assert_eq!(
        r.draft_prompts().pop().unwrap().suffix,
        "the ferry leaves at noon"
    );
}

#[test]
fn final_wait_times_out_with_the_partial() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "hello".into(),
    }));
    r.send(Input::Enter);
    r.advance(FINAL_WAIT);
    r.settle();
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(r.draft_prompts().pop().unwrap().suffix, "hello");
}

/// d258: the light edit's steps (the model path while the user talks) read each closed segment with its
/// numbers written as digits when the switch is on, and as said when it is off.
#[test]
fn d258_the_steps_read_the_digits_when_on_and_the_words_when_off() {
    for (on, has, lacks) in [
        (true, "25 boxes", "twenty five"),
        (false, "twenty five boxes", "25 boxes"),
    ] {
        let mut r = Rig::with("unused", |d| {
            d.mode_for = "basic".into();
            d.write_numbers = on;
        });
        r.send(Input::Hotkey);
        let n0 = start_pushes();
        r.say(&format!("we need twenty five boxes {}", ten(1)));
        for k in 2..=n0 {
            r.say(&ten(k));
        }
        assert!(reaches(&r.llm.started_steps, 1), "a step starts");
        let steps = r.steps();
        assert!(
            steps[0].suffix.contains(has),
            "on: {on}: {}",
            steps[0].suffix
        );
        assert!(
            !steps[0].suffix.contains(lacks),
            "on: {on}: {}",
            steps[0].suffix
        );
    }
}

/// d258: Enter before the Final: the open partial is promoted to a done segment, and only then written with
/// digits (the live preview is converted separately, d272 LP-2, and never feeds this text).
#[test]
fn d258_a_partial_promoted_at_enter_gets_the_digits_when_on() {
    for (on, want) in [
        (true, "we need 25 boxes today"),
        (false, "we need twenty five boxes today"),
    ] {
        let mut r = Rig::with("Hello.", |d| d.write_numbers = on);
        r.send(Input::Hotkey);
        r.send(Input::Speech(SpeechEvent::Partial {
            text: "we need twenty five boxes today".into(),
        }));
        r.send(Input::Enter);
        r.advance(FINAL_WAIT);
        r.settle();
        assert_eq!(r.s.state(), State::Draft);
        assert_eq!(r.draft_prompts().pop().unwrap().suffix, want, "on: {on}");
    }
}

/// d272 LP-2: the partials the overlay was shown, in order: what the user watches while speaking.
fn live_partials(r: &Rig) -> Vec<String> {
    r.events()
        .into_iter()
        .filter_map(|e| match e {
            OverlayEvent::Live { partial, .. } => Some(partial),
            _ => None,
        })
        .collect()
}

/// d272 LP-2: the live preview writes a spoken number as digits while the user is still speaking, when the
/// switch is on (the same step the final text gets; this is the display only).
#[test]
fn d272_the_live_preview_writes_numbers_as_digits_when_on() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "we need twenty five boxes today".into(),
    }));
    assert_eq!(
        live_partials(&r).last().map(String::as_str),
        Some("we need 25 boxes today"),
        "events: {:?}",
        r.events()
    );
}

/// d272 LP-2: with the switch off the preview shows what was heard, as it did before.
#[test]
fn d272_the_live_preview_shows_what_was_heard_when_the_switch_is_off() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = false);
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "we need twenty five boxes today".into(),
    }));
    assert_eq!(
        live_partials(&r).last().map(String::as_str),
        Some("we need twenty five boxes today")
    );
}

/// d272 LP-2: a number that grows while it is spoken ("twenty", then "twenty five") rewrites only its
/// own span: the words before it never change and the ones after only come on.
#[test]
fn d272_a_number_that_grows_mid_phrase_rewrites_only_its_own_span() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::Hotkey);
    for text in [
        "we need twenty",
        "we need twenty five",
        "we need twenty five boxes",
        "we need twenty five boxes today",
    ] {
        r.send(Input::Speech(SpeechEvent::Partial { text: text.into() }));
    }
    assert_eq!(
        live_partials(&r),
        [
            "we need 20",
            "we need 25",
            "we need 25 boxes",
            "we need 25 boxes today"
        ]
    );
    assert!(
        live_partials(&r).iter().all(|p| p.starts_with("we need ")),
        "the words before the number are never rewritten"
    );
}

/// d272 LP-2: a partial that stops mid-number or mid-word never throws, and what is not a number is
/// shown as heard.
#[test]
fn d272_a_partial_that_stops_mid_number_or_mid_word_does_not_throw() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::Hotkey);
    let mut shown = live_partials(&r).len();
    for text in [
        "",
        "and",
        "a",
        "twen",
        "one hundred and",
        "we need twenty fi",
        "nine fif",
    ] {
        r.send(Input::Speech(SpeechEvent::Partial { text: text.into() }));
        let now = live_partials(&r);
        assert_eq!(now.len(), shown + 1, "a preview went out for {text:?}");
        shown = now.len();
        assert_eq!(r.s.state(), State::Dictating);
    }
    let all = live_partials(&r);
    assert!(all.contains(&"twen".to_string()), "{all:?}");
    assert!(all.contains(&String::new()), "{all:?}");
}

/// d272 LP-2: the helper's own policy holds in the preview too: "a hundred" with an article stays as heard.
#[test]
fn d272_a_hundred_with_an_article_stays_as_heard_in_the_preview() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "about a hundred people came".into(),
    }));
    assert_eq!(
        live_partials(&r).last().map(String::as_str),
        Some("about a hundred people came")
    );
}

/// d272 LP-2: the same partial shows the same text, and text that is already digits shows as it is.
#[test]
fn d272_the_same_partial_shows_the_same_text() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::Hotkey);
    for text in [
        "we need twenty five boxes",
        "we need twenty five boxes",
        "we need 25 boxes",
    ] {
        r.send(Input::Speech(SpeechEvent::Partial { text: text.into() }));
    }
    assert_eq!(
        live_partials(&r),
        ["we need 25 boxes", "we need 25 boxes", "we need 25 boxes"]
    );
}

/// d272 LP-2: the preview is display only. What is stored and pasted is the same with the live step as
/// without it: a take whose number grew on screen ends as a take that was heard whole.
#[test]
fn d272_the_live_step_does_not_change_what_is_stored_or_pasted() {
    for (on, want) in [
        (true, "we need 25 boxes today"),
        (false, "we need twenty five boxes today"),
    ] {
        let ended_with = |partials: &[&str]| {
            let mut r = Rig::with("Hello.", |d| d.write_numbers = on);
            r.send(Input::Hotkey);
            for text in partials {
                r.send(Input::Speech(SpeechEvent::Partial {
                    text: (*text).into(),
                }));
            }
            r.send(Input::Enter);
            r.advance(FINAL_WAIT);
            r.settle();
            assert_eq!(r.s.state(), State::Draft, "on: {on}");
            r.draft_prompts().pop().unwrap().suffix
        };
        let grown = ended_with(&[
            "we need twenty",
            "we need twenty five",
            "we need twenty five boxes",
            "we need twenty five boxes today",
        ]);
        let whole = ended_with(&["we need twenty five boxes today"]);
        assert_eq!(grown, whole, "on: {on}");
        assert_eq!(grown, want, "on: {on}");
    }
}

/// d272 LP-2: a voice-agent take is never converted, even with the switch on: its preview shows what
/// was heard.
#[test]
fn d272_an_agent_take_preview_stays_as_heard_with_the_switch_on() {
    let mut r = Rig::with("Hello.", |d| d.write_numbers = true);
    r.send(Input::AgentKey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "send twenty five boxes".into(),
    }));
    assert!(
        r.has(&OverlayEvent::AgentText {
            text: "send twenty five boxes".into()
        }),
        "events: {:?}",
        r.events()
    );
}

/// VB r2-H1: a hook that died hands focus to the overlay, not only focusability.
#[test]
fn dead_hook_moves_focus_to_the_overlay() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.env.d().alive = false;
    r.s.poll();
    assert!(r.env.d().focused);
}

/// VB r2-M4: a notice while the context's mode is being looked up doesn't leave Retry waiting on
/// an answer that will never be taken.
#[test]
fn notice_during_mode_lookup_does_not_strand_retry() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 1 }));
    r.say("this is for my boss");
    r.s.handle(Input::Enter); // context confirmed: the mode lookup starts
    r.s.handle(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.env.d().armed);
}

/// VB r2-M3: Enter with nothing heard yet while speech loads waits for the kept audio.
#[test]
fn enter_while_speech_loads_waits_for_the_words() {
    let mut r = Rig::with("Hello.", |d| d.speech_ready = false);
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Dictating, "not cancelled");
    assert!(r.has(&OverlayEvent::Loading));
    r.env.d().speech_ready = true;
    r.s.poll();
    assert_eq!(
        r.env.d().flushes,
        2,
        "the kept audio was flushed once speech came up"
    );
    r.say("hello");
    r.advance(SPEECH_SETTLE);
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
}

/// VB r2 low: Retry on a notice with no dictation open closes the card.
#[test]
fn retry_on_an_idle_notice_closes_it() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Notice(OverlayEvent::Error {
        message: "x".into(),
    }));
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Idle);
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
}

/// VB r3-F1: when Windows won't hand the overlay the keyboard, the overlay asks for a click; the
/// foreground is never forced.
#[test]
fn refused_focus_asks_for_a_click() {
    let mut r = Rig::with("Hi.", |d| d.focus_allowed = false);
    r.reach_draft("hi");
    r.send(Input::StartComment);
    assert!(r.has(&OverlayEvent::NeedsClick));
    assert!(!r.env.d().focused);
    assert_eq!(r.env.d().focus_asks, 1, "asked once, nothing more");
    // The user's click focuses it; the typed comment still submits.
    r.send(Input::SubmitComment("shorter".into()));
    assert_eq!(r.s.state(), State::Draft);
}

#[test]
fn refused_focus_after_the_hook_dies_asks_for_a_click() {
    let mut r = Rig::with("Hello.", |d| d.focus_allowed = false);
    r.send(Input::Hotkey);
    r.env.d().alive = false;
    r.s.poll();
    assert!(r.has(&OverlayEvent::NeedsClick));
    assert!(r.env.d().focusable && !r.env.d().armed);
}

/// VB r3 low: a failure while the overlay has focus gives it back to the target.
#[test]
fn failure_while_commenting_gives_focus_back() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    assert_eq!(r.env.d().restored, [42]);
    assert!(!r.env.d().focused);
}

/// Says a context in the context state and confirms it with Enter; the mode lookup's answer is
/// left on the channel (`r.rx`).
fn confirm_context_now(r: &mut Rig, context: &str) {
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 1 }));
    r.say(context);
    r.s.handle(Input::Enter);
}

/// VB 18b H1a (CoS ruling): a confirmed context in basic goes to the model, even for a clean short
/// sentence the fast path would take.
#[test]
fn basic_context_skips_the_fast_path() {
    let mut r = Rig::with("See you at six, boss.", |d| {
        d.mode_for = "basic".into();
        d.no_rules = true;
    });
    *r.llm.mode_answer.lock().unwrap() = "basic".into();
    r.send(Input::Hotkey);
    r.say("I'll be there by 6");
    confirm_context_now(&mut r, "this is for my boss");
    r.settle();
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let drafts = r.draft_prompts();
    assert_eq!(drafts.len(), 1, "the model ran");
    assert!(format!("{:?}", drafts[0]).contains("for my boss"));
}

/// VB 18b H1b: Enter before the mode lookup answers finishes, in basic, on a worker that has the
/// context (restarted at the confirm), not the keybind-time one.
#[test]
fn basic_enter_before_the_lookup_keeps_the_context() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    *r.llm.mode_answer.lock().unwrap() = "basic".into();
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.say(&ten(k));
    }
    confirm_context_now(&mut r, "this is for my boss");
    r.s.handle(Input::Enter); // before the lookup answers
    assert_eq!(r.s.state(), State::Rewriting);
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    // The first worker, cancelled at the confirm, may still hand in its step after the new one's, so
    // the finishing worker's are told by the context: they hold the dictation to its last word.
    let steps = r.steps();
    let with_context = |p: &&Prompt| format!("{p:?}").contains("for my boss");
    let last = steps.iter().rfind(with_context);
    let last = last.unwrap_or_else(|| panic!("no worker has the context: {steps:?}"));
    assert!(
        last.suffix.contains("w6x10"),
        "the finishing worker has the context: {last:?}"
    );
}

/// VB 18b H1b: a lookup that names a styled mode drops the light worker; the draft is the styled
/// mode's one call.
#[test]
fn styled_lookup_drops_the_light_worker() {
    let mut r = Rig::with("Dear boss, the plan is simple.", |d| {
        d.mode_for = "basic".into()
    });
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.say(&ten(k));
    }
    confirm_context_now(&mut r, "this is an email to my boss");
    r.s.handle(Input::Enter);
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.has(&OverlayEvent::Mode {
        label: "email".into()
    }));
    // A step of the dropped worker may still come after the styled call: the draft tells whose it is.
    assert_eq!(r.draft_prompts().len(), 1);
    r.send(Input::Accept);
    assert_eq!(
        r.env.d().inserted,
        [(42, "Dear boss, the plan is simple.".to_string())],
        "the draft is the styled call"
    );
}

/// M5: a failed call in basic shows the error card, with the words kept for Retry or plain.
#[test]
fn basic_failure_shows_the_card() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    r.llm.fail.store(true, Ordering::SeqCst);
    r.send(Input::Hotkey);
    r.say("um so the plan for tomorrow is simple");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed, "events: {:?}", r.events());
    r.send(Input::AcceptPlain);
    assert_eq!(
        r.env.d().inserted,
        [(42, "um so the plan for tomorrow is simple".to_string())]
    );
}

/// VB 18b M1: Cancel after Enter stops the segment finish on its thread (its running step is
/// cancelled), so the next Enter never queues behind it. The step is running before Enter and only
/// its cancel ends it, so a loaded machine can't race the worker (the app-check flake).
#[test]
fn cancel_after_enter_stops_the_finish() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    *r.llm.step_delay.lock().unwrap() = ENDLESS_STEP;
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.s.handle(final_of(&ten(k)));
    }
    assert!(reaches(&r.llm.started_steps, 1), "a step is running");
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.s.handle(Input::Cancel);
    assert!(
        reaches(&r.llm.cancelled_steps, 1),
        "the running step is cancelled"
    );
    assert_eq!(r.llm.cancelled_steps.load(Ordering::SeqCst), 1);
    r.settle();
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
}

/// VB 18b M1: the plain words after Enter stop the finish too, and are what's inserted. As above,
/// the step is running before Enter and only its cancel ends it (the app-check flake).
#[test]
fn plain_after_enter_stops_the_finish() {
    let mut r = Rig::with("unused", |d| d.mode_for = "basic".into());
    *r.llm.step_delay.lock().unwrap() = ENDLESS_STEP;
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.s.handle(final_of(&ten(k)));
    }
    assert!(reaches(&r.llm.started_steps, 1), "a step is running");
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.s.handle(Input::AcceptPlain);
    assert!(
        reaches(&r.llm.cancelled_steps, 1),
        "the running step is cancelled"
    );
    assert_eq!(r.llm.cancelled_steps.load(Ordering::SeqCst), 1);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert!(
        ins[0].1.starts_with("w1x1") && ins[0].1.ends_with("w6x10"),
        "{}",
        ins[0].1
    );
}

/// Decision 78 h: at Enter the final pass's words replace the live words for the rewrite.
#[test]
fn the_pass_words_replace_the_live_words() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let p = r.draft_prompts();
    assert_eq!(p.len(), 1);
    assert!(p[0].suffix.contains("the pass heard this"), "{:?}", p[0]);
    assert!(!p[0].suffix.contains("the live heard that"), "{:?}", p[0]);
    // Each dictation Final went to the pass, on the streamer's clock.
    assert_eq!(r.env.d().pass_finals, [(0, 1)]);
    assert_eq!(r.env.d().passes_dropped, 1, "done with at Enter");
}

/// A pass that isn't ready in time (or failed) leaves the live words.
#[test]
fn a_late_pass_keeps_the_live_words() {
    let mut r = Rig::with("Draft.", |d| d.pass = Some(None));
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    assert!(r.draft_prompts()[0].suffix.contains("the live heard that"));
}

/// Off by default: no pass begins, and nothing waits for one.
#[test]
fn the_pass_is_off_by_default() {
    let mut r = Rig::new("Hello world.");
    r.reach_draft("hello world");
    assert_eq!(r.env.d().passes_begun, 0);
}

/// Words whose Final never came have no extent to cut: the pass is given up, the live words stand.
#[test]
fn unfinished_words_give_the_pass_up() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Partial {
        text: "still talking".into(),
    }));
    r.send(Input::Enter);
    r.advance(FINAL_WAIT);
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let p = r.draft_prompts();
    assert!(p[0].suffix.contains("still talking"), "{:?}", p[0]);
    assert!(!p[0].suffix.contains("the pass heard this"));
    assert_eq!(r.env.d().passes_dropped, 1);
}

/// A wake gives the pass up (its segment mixes dictation and context), and so does a cancel: the
/// recording stops and queued decodes go (VB L2).
#[test]
fn a_wake_or_a_cancel_gives_the_pass_up() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 5 }));
    assert_eq!(r.env.d().passes_dropped, 1);
    r.send(Input::Cancel);
    r.send(Input::Hotkey);
    r.say("again");
    assert_eq!(r.env.d().passes_begun, 2);
    r.send(Input::Cancel);
    assert_eq!(r.env.d().passes_dropped, 2);
    assert!(r.env.d().inserted.is_empty());
}

/// Decision 86 Q3: the plain words during the pass's wait wait for it too, and get its words.
#[test]
fn plain_words_while_the_pass_answers_get_the_pass_words() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    // Enter without pumping: the pass's answer waits in the queue.
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.send(Input::AcceptPlain);
    assert_eq!(
        r.env.d().inserted,
        [(42, "the pass heard this".to_string())]
    );
    assert!(
        r.draft_prompts().is_empty(),
        "no rewrite after the plain words"
    );
}

/// Q3 before Enter: the plain words while still dictating wait for the pass the same way.
#[test]
fn plain_words_while_dictating_wait_for_the_pass() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.send(Input::AcceptPlain);
    assert_eq!(
        r.env.d().inserted,
        [(42, "the pass heard this".to_string())]
    );
    assert_eq!(r.env.d().pass_budgets.len(), 1);
}

/// "Use my words" waits for the pass too, and tidies its words.
#[test]
fn use_my_words_tidies_the_pass_words() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()))
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.s.handle(Input::Enter);
    r.send(Input::UseMyWords);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert!(
        ins[0].1.to_lowercase().contains("the pass heard this"),
        "{ins:?}"
    );
}

/// A pass slower than its budget falls back: the plain words are the live ones.
#[test]
fn plain_words_past_the_budget_are_the_live_words() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()));
        d.pass_delay = Duration::from_secs(5);
        d.budget = Budget {
            ceiling_short: Duration::from_millis(650),
            ..Budget::DEFAULT
        };
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.send(Input::AcceptPlain);
    assert_eq!(
        r.env.d().inserted,
        [(42, "the live heard that".to_string())]
    );
}

/// VB PM-L2: the guard holds on the default path too, the whole clip (one window, not windowed). A
/// pass that heard 5 of 30 live words (under 40%) gives way to the live words; one that heard 12 of
/// 30 (40%) keeps its words. This is a regression guard: the guard already covers every window.
#[test]
fn the_guard_holds_on_the_whole_clip_path() {
    for (heard, keeps_pass) in [(5, false), (12, true)] {
        let mut r = Rig::with("Draft.", |d| {
            d.mode_for = "basic".into();
            d.pass = Some(Some(String::new()));
            d.pass_parts = vec![tagged_n("q", 1, heard)];
            d.pass_window_ends = vec![3];
        });
        r.send(Input::Hotkey);
        for k in 1..=3 {
            r.say(&ten(k));
        }
        let t = Instant::now();
        r.s.handle(Input::Enter);
        while r.s.state() != State::Draft && t.elapsed() < Duration::from_secs(10) {
            if let Ok(i) = r.rx.recv_timeout(Duration::from_millis(20)) {
                r.s.handle(i);
            }
        }
        assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
        let drafts = format!("{:?}", r.draft_prompts());
        assert_eq!(
            drafts.contains("q1x1"),
            keeps_pass,
            "{heard} of 30: {drafts}"
        );
        assert_eq!(
            drafts.contains("w1x1"),
            !keeps_pass,
            "{heard} of 30: {drafts}"
        );
    }
}
/// Decision 105's CPU line: Enter tells the pass to decode what it hasn't yet, once, and before the
/// wait for its answer (so `Predecode::Pauses` and `AtEnter` have the decode on its way); while
/// the user is speaking it is not told.
#[test]
fn enter_tells_the_pass_to_decode_what_is_left() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()));
        d.pass_delay = Duration::from_millis(30);
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    assert_eq!(r.env.d().pass_at_enter, 0, "not while talking");
    let t = Instant::now();
    r.s.handle(Input::Enter);
    while r.s.state() != State::Draft && t.elapsed() < Duration::from_secs(10) {
        if let Ok(i) = r.rx.recv_timeout(Duration::from_millis(20)) {
            r.s.handle(i);
        }
    }
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.env.d().pass_at_enter, 1, "once, at Enter");
}

/// Decision 88: the budget is a ceiling, never a delay. The session asks with the ceiling minus the
/// light edit (here 800 ms: an 800 ms ceiling with no light edit), and goes on the moment
/// the pass answers (here at about +50 ms). Timed from the pass's answer, not from Enter, so load
/// can't eat the margin (VB): 500 ms of slack for the session's own hop to the draft.
#[test]
fn the_pass_wait_ends_when_its_text_is_ready() {
    let mut r = Rig::with("Draft.", |d| {
        d.pass = Some(Some("the pass heard this".into()));
        d.pass_delay = Duration::from_millis(50);
        d.budget = Budget {
            ceiling_short: Duration::from_millis(800),
            ceiling_long: Duration::from_millis(800),
            light_short: Duration::ZERO,
            light_long: Duration::ZERO,
        };
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    let t = Instant::now();
    r.s.handle(Input::Enter);
    while r.s.state() != State::Draft && t.elapsed() < Duration::from_secs(10) {
        if let Ok(i) = r.rx.recv_timeout(Duration::from_millis(20)) {
            r.s.handle(i);
        }
    }
    let drafted = Instant::now();
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(r.env.d().pass_budgets, [Duration::from_millis(800)]);
    // No wait before the pass is asked (VB): it is asked the moment Enter is taken.
    let asked = r.env.d().pass_asked.expect("the pass was asked");
    let before = asked.saturating_duration_since(t);
    assert!(
        before < Duration::from_millis(300),
        "the pass was asked {before:?} after Enter"
    );
    let answered = r.env.d().pass_returned.expect("the pass answered");
    let after = drafted.saturating_duration_since(answered);
    assert!(
        after < Duration::from_millis(500),
        "a ceiling, not a delay: the draft came {after:?} after the pass's answer"
    );
}

/// Decision 67: with debug_mode on, each draft leaves a capture holding the words heard (the live
/// Finals, not the pass's), the pass's words, the prompt as sent and the draft; off, nothing.
#[test]
fn a_draft_is_captured_only_under_debug_mode() {
    let mut r = Rig::with("Draft.", |d| {
        d.capturing = true;
        d.pass = Some(Some("the pass heard this".into()));
    });
    r.send(Input::Hotkey);
    r.say("the live heard that");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    let c = r.env.d().captures.clone();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].segments, ["the live heard that"]);
    assert_eq!(c[0].pass.as_deref(), Some("the pass heard this"));
    assert_eq!(c[0].input.dictation, "the pass heard this");
    assert_eq!(c[0].prompts.len(), 1);
    assert!(c[0].prompts[0].suffix.contains("the pass heard this"));
    assert_eq!(c[0].sampling, "styled");
    assert_eq!(c[0].draft, "Draft.");
    assert!(!c[0].stepped);

    let mut off = Rig::new("Hello world.");
    off.reach_draft("hello world");
    assert!(off.env.d().captures.is_empty());
}

/// Ten distinct words tagged `tag` (`p3x1` .. `p3x10`): the pass's words, told apart from the live
/// stream's `ten(k)` words.
fn tagged(tag: &str, k: usize) -> String {
    (1..=10)
        .map(|w| format!("{tag}{k}x{w}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn step_prompts(r: &Rig) -> Vec<Prompt> {
    r.llm
        .prompts
        .lock()
        .unwrap()
        .iter()
        .filter(|p| is_segment_step(p))
        .cloned()
        .collect()
}

/// Decision 86 Q1, long windows: the closed windows' pass text feeds the light edit's steps while
/// the user talks, in place of the live words, and at Enter the open window's text gets the last
/// step. No live word reaches a step.
#[test]
fn closed_pass_windows_feed_the_light_steps_instead_of_the_live_words() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
    });
    r.send(Input::Hotkey);
    let closed = vec![
        format!("{} {} {}", tagged("p", 1), tagged("p", 2), tagged("p", 3)),
        format!("{} {} {}", tagged("p", 4), tagged("p", 5), tagged("p", 6)),
    ];
    // Two windows closed and decoded while the user talks.
    r.env.d().pass_closed = closed.clone();
    for k in 1..=7 {
        r.s.handle(final_of(&ten(k)));
    }
    let mut parts = closed;
    parts.push(tagged("q", 7));
    r.env.d().pass_parts = parts;
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    assert!(!steps.is_empty(), "the steps ran");
    assert!(
        steps.iter().all(|p| !p.suffix.contains("w1x1")),
        "no live word reaches a step"
    );
    assert!(steps.iter().any(|p| p.suffix.contains("p1x1")));
    assert!(
        steps.last().unwrap().suffix.contains("q7x1"),
        "the open window gets the last step"
    );
    assert!(r.draft_prompts().is_empty(), "the steps made the draft");
}

/// Fix (c): a windowed pass that fed the steps, then answered late at Enter. The closed window's
/// pass words stay (decoded, already in the steps); only the Finals after it fall back to the live
/// words, which go to the steps as their last part. No whole call.
#[test]
fn a_late_pass_keeps_its_closed_windows_and_the_steps() {
    let mut r = Rig::with("Draft.", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
        d.pass_delay = Duration::from_secs(5);
        // The one closed window covers the first three Finals.
        d.pass_taken_until = 3;
    });
    r.send(Input::Hotkey);
    r.env.d().pass_closed = vec![format!(
        "{} {} {}",
        tagged("p", 1),
        tagged("p", 2),
        tagged("p", 3)
    )];
    for k in 1..=7 {
        r.s.handle(final_of(&ten(k)));
    }
    // The pass falls back only when its budget (2.5 s at this length) runs out: wait for the draft.
    r.s.handle(Input::Enter);
    let t = Instant::now();
    while r.s.state() != State::Draft && t.elapsed() < Duration::from_secs(10) {
        if let Ok(i) = r.rx.recv_timeout(Duration::from_millis(20)) {
            r.s.handle(i);
        }
    }
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.draft_prompts().is_empty(), "no whole call");
    let steps = step_prompts(&r);
    assert!(
        steps.iter().any(|p| p.suffix.contains("p1x1")),
        "the closed window kept"
    );
    assert!(
        steps
            .iter()
            .all(|p| !p.suffix.contains("w1x1") && !p.suffix.contains("w3x10")),
        "its live words never reach a step"
    );
    assert!(
        steps.iter().any(|p| p.suffix.contains("w4x1")),
        "the live tail goes to the steps"
    );
    let last = &steps.last().unwrap().suffix;
    assert!(last.contains("w7x10"), "and ends them: {last}");
}

/// VB FP-L1 (1): a Final that comes out empty adds no live words, so the live tail after the
/// closed windows is found by Final, not by counting the live words; no live Final is lost.
#[test]
fn a_late_pass_after_an_empty_final_keeps_the_whole_live_tail() {
    let mut r = Rig::with("Draft.", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
        d.pass_delay = Duration::from_secs(5);
        // The one closed window covers the first three Finals, the second of them empty.
        d.pass_taken_until = 3;
    });
    r.send(Input::Hotkey);
    r.env.d().pass_closed = vec![format!("{} {}", tagged("p", 1), tagged("p", 3))];
    for k in 1..=7 {
        let text = if k == 2 { String::new() } else { ten(k) };
        r.s.handle(final_of(&text));
    }
    r.s.handle(Input::Enter);
    let t = Instant::now();
    while r.s.state() != State::Draft && t.elapsed() < Duration::from_secs(10) {
        if let Ok(i) = r.rx.recv_timeout(Duration::from_millis(20)) {
            r.s.handle(i);
        }
    }
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    assert!(
        steps.iter().all(|p| !p.suffix.contains("w3x1")),
        "the closed window's live words never reach a step"
    );
    assert!(
        steps.iter().any(|p| p.suffix.contains("w4x1")),
        "the first live Final after the window goes to the steps"
    );
    assert!(steps.last().unwrap().suffix.contains("w7x10"));
}

/// VB FP-L1 (2): a closed window that decoded to nothing feeds its own live words to the steps,
/// instead of dropping them; the windows around it keep the pass's words.
#[test]
fn an_empty_closed_window_feeds_its_live_words() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
        d.pass_window_ends = vec![3, 6, 7];
    });
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.s.handle(final_of(&ten(k)));
    }
    // Both closed windows are decoded by Final 7; the first came out empty.
    let closed = vec![
        String::new(),
        format!("{} {} {}", tagged("p", 4), tagged("p", 5), tagged("p", 6)),
    ];
    r.env.d().pass_closed = closed.clone();
    r.s.handle(final_of(&ten(7)));
    let mut parts = closed;
    parts.push(tagged("q", 7));
    r.env.d().pass_parts = parts;
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    for live in ["w1x1", "w3x10"] {
        assert!(
            steps.iter().any(|p| p.suffix.contains(live)),
            "the empty window's live words ({live}) reach a step"
        );
    }
    assert!(
        steps.iter().all(|p| !p.suffix.contains("w4x1")),
        "the decoded window keeps the pass's words"
    );
    assert!(steps.iter().any(|p| p.suffix.contains("p4x1")));
    assert!(steps.last().unwrap().suffix.contains("q7x1"));
}

/// VB FP-L1 (2), at Enter: the open window decoded to nothing, so its Finals keep their live
/// words while the closed window keeps the pass's.
#[test]
fn an_empty_open_window_keeps_its_live_words() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
        d.pass_window_ends = vec![3, 5];
    });
    r.send(Input::Hotkey);
    for k in 1..=4 {
        r.s.handle(final_of(&ten(k)));
    }
    let closed = vec![format!(
        "{} {} {}",
        tagged("p", 1),
        tagged("p", 2),
        tagged("p", 3)
    )];
    r.env.d().pass_closed = closed.clone();
    r.s.handle(final_of(&ten(5)));
    let mut parts = closed;
    parts.push(String::new());
    r.env.d().pass_parts = parts;
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    assert!(steps.iter().all(|p| !p.suffix.contains("w1x1")));
    let last = &steps.last().unwrap().suffix;
    assert!(
        last.contains("w4x1") && last.contains("w5x10"),
        "the open window's live words get the last step: {last}"
    );
}

fn tagged_n(tag: &str, k: usize, n: usize) -> String {
    (1..=n)
        .map(|w| format!("{tag}{k}x{w}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The CoS's catastrophic-drop guard (VB FP-L1): a closed window whose pass heard under 40% of
/// its live words (5 of 30) feeds the steps its live words; the next window keeps the pass's.
#[test]
fn a_closed_window_that_heard_far_fewer_words_keeps_live() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
        d.pass_window_ends = vec![3, 6, 7];
    });
    r.send(Input::Hotkey);
    for k in 1..=6 {
        r.s.handle(final_of(&ten(k)));
    }
    let closed = vec![
        tagged_n("p", 1, 5),
        format!("{} {} {}", tagged("p", 4), tagged("p", 5), tagged("p", 6)),
    ];
    r.env.d().pass_closed = closed.clone();
    r.s.handle(final_of(&ten(7)));
    let mut parts = closed;
    parts.push(tagged("q", 7));
    r.env.d().pass_parts = parts;
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    assert!(steps.iter().any(|p| p.suffix.contains("w1x1")));
    assert!(steps.iter().any(|p| p.suffix.contains("w3x10")));
    assert!(
        steps.iter().all(|p| !p.suffix.contains("p1x1")),
        "the 5-word window gives way"
    );
    assert!(steps.iter().any(|p| p.suffix.contains("p4x1")));
    assert!(steps.iter().all(|p| !p.suffix.contains("w4x1")));
}

/// The guard at Enter, at its edge: the open window's pass with 8 of its 20 live words (40%) is
/// kept; with 7 (35%) the window keeps its live words.
#[test]
fn an_open_window_under_40_percent_keeps_live() {
    for (heard, keeps_pass) in [(8, true), (7, false)] {
        let mut r = Rig::with("unused", |d| {
            d.mode_for = "basic".into();
            d.pass = Some(Some(String::new()));
            d.pass_windowed = true;
            d.pass_window_ends = vec![3, 5];
        });
        r.send(Input::Hotkey);
        for k in 1..=4 {
            r.s.handle(final_of(&ten(k)));
        }
        let closed = vec![format!(
            "{} {} {}",
            tagged("p", 1),
            tagged("p", 2),
            tagged("p", 3)
        )];
        r.env.d().pass_closed = closed.clone();
        r.s.handle(final_of(&ten(5)));
        let mut parts = closed;
        parts.push(tagged_n("q", 4, heard));
        r.env.d().pass_parts = parts;
        r.send(Input::Enter);
        assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
        let last = step_prompts(&r).last().unwrap().suffix.clone();
        assert_eq!(last.contains("q4x1"), keeps_pass, "{heard} heard: {last}");
        assert_eq!(last.contains("w4x1"), !keeps_pass, "{heard} heard: {last}");
    }
}

/// Fix (b): with a windowed pass, the steps start at the first closed window, so a dictation whose
/// closed windows are under the light edit's step start still gets its steps while the user talks
/// and Enter waits only for the open window's step, not one whole call.
#[test]
fn a_pass_fed_dictation_under_60_words_still_gets_its_steps() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.pass = Some(Some(String::new()));
        d.pass_windowed = true;
    });
    r.send(Input::Hotkey);
    let closed = vec![format!("{} {}", tagged("p", 1), tagged("p", 2))];
    r.env.d().pass_closed = closed.clone();
    for k in 1..=4 {
        r.s.handle(final_of(&ten(k)));
    }
    let mut parts = closed;
    parts.push(format!("{} {}", tagged("q", 3), tagged("q", 4)));
    r.env.d().pass_parts = parts;
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let steps = step_prompts(&r);
    assert!(
        steps.iter().any(|p| p.suffix.contains("p1x1")),
        "the closed window's step"
    );
    assert!(
        steps.last().unwrap().suffix.contains("q3x1"),
        "the open window's step at Enter"
    );
    assert!(r.draft_prompts().is_empty(), "no whole call");
}

/// t6-vf-183: Windows refused the overlay the foreground for a comment (the click prompt went up),
/// then the comment ended and the Enter hook re-armed: the prompt comes down, since Enter works.
#[test]
fn a_re_armed_hook_takes_the_click_prompt_down() {
    let mut r = Rig::with("Hi.", |d| d.focus_allowed = false);
    r.reach_draft("hi");
    r.send(Input::StartComment);
    assert!(r.has(&OverlayEvent::NeedsClick));
    assert!(
        !r.has(&OverlayEvent::NoClickNeeded),
        "not while the hook is off"
    );
    r.send(Input::SubmitComment(String::new()));
    assert!(r.env.d().armed);
    let ev = r.events();
    let asked = ev
        .iter()
        .rposition(|e| e == &OverlayEvent::NeedsClick)
        .unwrap();
    let cleared = ev.iter().rposition(|e| e == &OverlayEvent::NoClickNeeded);
    assert!(
        cleared.is_some_and(|c| c > asked),
        "the prompt is taken down after it went up: {ev:?}"
    );
}

/// t6-vf-178 still holds: a hook that won't re-arm keeps the prompt (the overlay is the only way
/// to accept), so nothing takes it down.
#[test]
fn a_hook_that_wont_re_arm_keeps_the_click_prompt() {
    let mut r = Rig::with("Hi.", |d| d.focus_allowed = false);
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.env.d().alive = false;
    r.send(Input::SubmitComment(String::new()));
    assert!(!r.has(&OverlayEvent::NoClickNeeded));
    assert_eq!(
        r.events().last(),
        Some(&OverlayEvent::Commenting { on: false })
    );
    assert!(
        r.events()
            .iter()
            .filter(|e| **e == OverlayEvent::NeedsClick)
            .count()
            >= 2
    );
}

/// No click was asked for: arming the hook says nothing about one.
#[test]
fn arming_with_no_click_asked_sends_nothing() {
    let mut r = Rig::new("Hi.");
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.send(Input::SubmitComment(String::new()));
    assert!(r.env.d().armed);
    assert!(!r.has(&OverlayEvent::NeedsClick));
    assert!(!r.has(&OverlayEvent::NoClickNeeded));
}

/// The `Fallback` events the overlay was sent, in order (t6-vf-185).
fn fallbacks(r: &Rig) -> Vec<OverlayEvent> {
    r.events()
        .into_iter()
        .filter(|e| matches!(e, OverlayEvent::Fallback { .. }))
        .collect()
}

/// t6-vf-185: the overlay is told, once, when the Enter hook falls back for the piece (a hook that
/// died mid-session, or an elevated target), so it can keep its click prompt while the hook is off.
#[test]
fn a_fallback_tells_the_overlay_once() {
    let mut r = Rig::new("Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    assert!(fallbacks(&r).is_empty(), "the hook is on");
    r.env.d().alive = false;
    r.s.poll();
    r.s.poll();
    assert_eq!(fallbacks(&r), [OverlayEvent::Fallback { on: true }]);

    let mut elevated = Rig::with("Hello.", |d| d.target.elevated = true);
    elevated.send(Input::Hotkey);
    elevated.say("hello");
    assert_eq!(fallbacks(&elevated), [OverlayEvent::Fallback { on: true }]);
}

/// t6-vf-185: an arm that works after a fallback (Retry after a failure) tells the overlay the hook
/// is back, so a click prompt kept for the fallback can go.
#[test]
fn a_re_arm_after_a_fallback_tells_the_overlay_it_is_over() {
    let mut r = Rig::new("Hello.");
    r.reach_draft("hello");
    r.env.d().alive = false;
    r.s.poll();
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    r.env.d().alive = true;
    r.send(Input::Retry);
    assert!(r.env.d().armed, "events: {:?}", r.events());
    assert_eq!(
        fallbacks(&r),
        [
            OverlayEvent::Fallback { on: true },
            OverlayEvent::Fallback { on: false }
        ]
    );
}

/// t6-vf-185: a failure's card is a new Show, which resets the overlay; a Retry that still can't
/// arm the hook tells it again, after that Show, so the click prompt comes back.
#[test]
fn a_retry_that_still_cant_arm_tells_the_overlay_again() {
    let mut r = Rig::new("Hello.");
    r.reach_draft("hello");
    r.env.d().alive = false;
    r.s.poll();
    r.send(Input::Notice(OverlayEvent::Error {
        message: "model_failed: x".into(),
    }));
    r.send(Input::Retry);
    assert!(!r.env.d().armed);
    assert_eq!(
        fallbacks(&r),
        [
            OverlayEvent::Fallback { on: true },
            OverlayEvent::Fallback { on: true }
        ]
    );
    let ev = r.events();
    let shown = ev
        .iter()
        .rposition(|e| matches!(e, OverlayEvent::Show { .. }))
        .unwrap();
    let told = ev
        .iter()
        .rposition(|e| e == &OverlayEvent::Fallback { on: true })
        .unwrap();
    assert!(told > shown, "told after the card's Show: {ev:?}");
}

/// t6-vf-185: a piece whose hook stays on says nothing about a fallback; a comment's refused
/// foreground is `NeedsClick` alone.
#[test]
fn a_hooked_piece_sends_no_fallback() {
    let mut r = Rig::with("Hi.", |d| d.focus_allowed = false);
    r.reach_draft("hi");
    r.send(Input::StartComment);
    r.send(Input::SubmitComment(String::new()));
    assert!(r.has(&OverlayEvent::NeedsClick));
    assert!(fallbacks(&r).is_empty(), "events: {:?}", r.events());
}

// d192 (#17 group 2): Esc during a plain take. While its overlay is up (listening, rewriting, or a
// draft not being edited) the hook takes Esc. A take of ESC_GUARD_TAKE (10 s) or less cancels on the
// first Esc, inserting nothing. A longer one asks first (EscPending { on: true }, "Press Esc again
// to cancel") while the dictation carries on, and a second Esc within ESC_AGAIN (3 s) cancels;
// after that the next Esc is a first one again. The measure is the take's listening time on the
// session's clock: from the mic starting to Enter (or to now while it listens). Esc reaches other
// apps again the moment the overlay closes.

/// The EscPending events sent so far, in order.
fn esc_pending(r: &Rig) -> Vec<bool> {
    r.events()
        .iter()
        .filter_map(|e| match e {
            OverlayEvent::EscPending { on } => Some(*on),
            _ => None,
        })
        .collect()
}

/// Keybind and a sentence, then `len` of listening.
fn plain_take(r: &mut Rig, len: Duration) {
    r.send(Input::Hotkey);
    r.say("hello world");
    r.advance(len);
    assert_eq!(r.s.state(), State::Dictating);
}

fn cancelled(r: &Rig) {
    assert_eq!(r.s.state(), State::Idle, "events: {:?}", r.events());
    assert!(r.env.d().inserted.is_empty() && r.env.d().clipboard.is_empty());
    assert_eq!(r.events().last(), Some(&OverlayEvent::Hide));
    let d = r.env.d();
    assert!(
        !d.esc,
        "Esc reaches other apps again once the overlay closes"
    );
    assert!(!d.listening && !d.held && !d.armed);
}

#[test]
fn d192_the_hook_takes_esc_while_a_plain_take_is_up() {
    let mut r = Rig::new("Hello world.");
    r.send(Input::Hotkey);
    assert!(r.env.d().esc, "listening");
    r.say("hello world");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    assert!(r.env.d().esc, "a draft that is not being edited");
    r.send(Input::StartEdit);
    assert!(!r.env.d().esc, "editing: the overlay has the keyboard");
    r.send(Input::EndEdit);
    assert!(r.env.d().esc, "editing given up");
    r.send(Input::StartComment);
    assert!(!r.env.d().esc, "commenting: the overlay has the keyboard");
    r.send(Input::EndComment);
    assert!(r.env.d().esc, "back on the draft");
    r.send(Input::Accept);
    assert!(!r.env.d().esc, "inserted and closed");
    assert_eq!(r.s.state(), State::Idle);
}

#[test]
fn d192_esc_cancels_a_short_take_at_once() {
    // Exactly ESC_GUARD_TAKE is still short.
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, ESC_GUARD_TAKE);
    r.send(Input::Esc);
    cancelled(&r);
    assert!(esc_pending(&r).is_empty(), "a short take never asks");
}

#[test]
fn d192_one_esc_on_a_long_take_only_asks() {
    one_esc_on_a_long_take_only_asks(Duration::ZERO);
}

/// df-flowfake-quietgap-M1: the same on a loaded machine (the rewrite reports 2 s late).
#[test]
fn d192_one_esc_on_a_long_take_only_asks_loaded() {
    one_esc_on_a_long_take_only_asks(LOADED);
}

fn one_esc_on_a_long_take_only_asks(slow: Duration) {
    let mut r = Rig::new("Hello world.");
    *r.llm.slow.lock().unwrap() = slow;
    plain_take(&mut r, ESC_GUARD_TAKE + Duration::from_millis(1));
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Dictating, "the dictation carries on");
    assert_eq!(esc_pending(&r), [true]);
    {
        let d = r.env.d();
        assert!(d.listening && d.esc && d.armed);
    }
    let at = r.env.d().now + ESC_AGAIN;
    assert_eq!(r.s.deadline(), Some(at), "the session owns the 3 s clock");
    r.say("more words");
    r.advance(ESC_AGAIN);
    assert_eq!(esc_pending(&r), [true, false], "the ask ends after 3 s");
    assert_eq!(r.s.deadline(), None);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted, [(42, "Hello world.".to_string())]);
}

#[test]
fn d192_two_escs_within_3s_cancel_a_long_take() {
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, ESC_GUARD_TAKE + Duration::from_secs(5));
    r.send(Input::Esc);
    r.advance(ESC_AGAIN - Duration::from_millis(1));
    assert_eq!(esc_pending(&r), [true]);
    r.send(Input::Esc);
    cancelled(&r);
}

#[test]
fn d192_a_second_esc_after_3s_asks_again() {
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, ESC_GUARD_TAKE + Duration::from_secs(1));
    r.send(Input::Esc);
    r.advance(ESC_AGAIN);
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Dictating, "a first press again");
    assert_eq!(esc_pending(&r), [true, false, true]);
    r.send(Input::Esc);
    cancelled(&r);
}

#[test]
fn d192_the_take_length_stops_at_enter() {
    // A short take stays short while its draft is up, however long the draft waits.
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, Duration::from_secs(2));
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    r.advance(Duration::from_secs(60));
    r.send(Input::Esc);
    cancelled(&r);
    // A long take asks in its draft too, and a second Esc cancels it.
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, ESC_GUARD_TAKE + Duration::from_secs(1));
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(esc_pending(&r), [true]);
    r.send(Input::Esc);
    cancelled(&r);
}

#[test]
fn d192_the_ask_ends_with_enter_or_a_failure() {
    let mut r = Rig::new("Hello world.");
    plain_take(&mut r, ESC_GUARD_TAKE + Duration::from_secs(1));
    r.send(Input::Esc);
    r.send(Input::Enter);
    assert_eq!(esc_pending(&r), [true, false], "Enter ends the ask");
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(r.s.deadline(), None);
    // One Esc in the draft is a first press again.
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(esc_pending(&r), [true, false, true]);
    r.send(Input::Notice(OverlayEvent::Error {
        message: "boom".into(),
    }));
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(
        esc_pending(&r),
        [true, false, true, false],
        "a failure ends it"
    );
    assert!(!r.env.d().esc, "an error card lets Esc go");
}

#[test]
fn d192_esc_is_let_go_in_a_fallback() {
    let mut r = Rig::with("Hello.", |d| d.target.elevated = true);
    r.send(Input::Hotkey);
    assert!(!r.env.d().esc, "no hook: the overlay has the keyboard");
}

/// d192 with Dict FE: in a fallback the overlay's own Esc calls `overlay_esc`, which sends
/// Input::Esc down the hook's path, so a long take is guarded the same with or without the hook.
fn fallback_take(r: &mut Rig, len: Duration) {
    r.send(Input::Hotkey);
    r.say("hello world");
    r.advance(len);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(!r.env.d().esc, "a fallback: no hook");
}

#[test]
fn d192_the_overlay_esc_cancels_a_short_fallback_take_at_once() {
    let mut r = Rig::with("Hello world.", |d| d.target.elevated = true);
    fallback_take(&mut r, ESC_GUARD_TAKE);
    r.send(Input::Esc);
    assert_eq!(esc_pending(&r), Vec::<bool>::new());
    cancelled(&r);
}

#[test]
fn d192_the_overlay_esc_guards_a_long_fallback_take() {
    let mut r = Rig::with("Hello world.", |d| d.target.elevated = true);
    fallback_take(&mut r, ESC_GUARD_TAKE + Duration::from_secs(1));
    r.send(Input::Esc);
    assert_eq!(r.s.state(), State::Dictating, "one Esc only asks");
    assert_eq!(esc_pending(&r), [true]);
    r.advance(ESC_AGAIN);
    assert_eq!(esc_pending(&r), [true, false], "the ask ends at 3 s");
    r.send(Input::Esc);
    r.advance(ESC_AGAIN - Duration::from_millis(1));
    r.send(Input::Esc);
    assert_eq!(esc_pending(&r), [true, false, true]);
    cancelled(&r);
}

/// FB1: in a fallback the overlay has the keys, and its Enter (accept_draft: Input::Accept) does what
/// the hook's Enter does in every listening pill: it confirms a spoken context and sends an agent take.
#[test]
fn the_overlay_enter_confirms_a_context_and_sends_an_agent_take_in_a_fallback() {
    let mut r = Rig::with("Hello.", |d| d.alive = false);
    r.send(Input::Hotkey);
    r.send(Input::Speech(SpeechEvent::Wake { at_ms: 1 }));
    r.say("an email to my manager");
    assert_eq!(r.s.state(), State::Context);
    assert!(!r.env.d().armed && r.env.d().focusable, "a fallback");
    r.send(Input::Accept);
    assert_eq!(r.s.state(), State::Dictating, "events: {:?}", r.events());

    let mut agent = Rig::with("unused", |d| d.alive = false);
    agent.send(Input::AgentKey);
    agent.say("open the build log");
    assert!(!agent.env.d().armed, "a fallback");
    agent.send(Input::Accept);
    let jobs = agent.env.d().agent_jobs.len();
    assert_eq!(jobs, 1, "events: {:?}", agent.events());
    assert!(agent.has(&OverlayEvent::AgentSent));
}

/// FB2: in a fallback, giving up an edit or ending a comment leaves the keys with the overlay: the
/// hook stays off.
#[test]
fn ending_an_edit_or_a_comment_in_a_fallback_leaves_the_hook_off() {
    let mut r = Rig::with("Hello.", |d| d.target.elevated = true);
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Accept);
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::StartEdit);
    r.send(Input::EndEdit);
    assert!(!r.env.d().armed && r.env.d().focusable && !r.env.d().esc);
    r.send(Input::StartComment);
    r.send(Input::EndComment);
    assert_eq!(r.s.state(), State::Draft);
    assert!(!r.env.d().armed && r.env.d().focusable && !r.env.d().esc);
    r.send(Input::Accept);
    assert_eq!(r.env.d().clipboard, ["Hello."]);
}

/// d263: the aside pass runs only when the light edit holds an aside cue (a word of asides.rs's closed
/// lists at the start of a clause). No cue: ONE model call, as before the pass.
#[test]
fn a_light_dictation_with_no_aside_cue_makes_one_model_call() {
    let mut r = Rig::with("So the plan for tomorrow is simple.", |d| {
        d.mode_for = "basic".into()
    });
    r.send(Input::Hotkey);
    r.say("um so the plan for tomorrow is simple");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.llm.prompts.lock().unwrap().len(), 1, "one model call");
}

/// d263: with a cue the aside request follows the light edit, before the draft is up.
#[test]
fn a_light_dictation_with_an_aside_cue_makes_the_edit_and_the_aside_request() {
    let mut r = Rig::with("Anyway, the plan for tomorrow is simple.", |d| {
        d.mode_for = "basic".into()
    });
    r.send(Input::Hotkey);
    r.say("um anyway the plan for tomorrow is simple");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let all = r.llm.prompts.lock().unwrap().clone();
    if !whisper_ai::rewrite::ASIDE_PASS {
        assert_eq!(all.len(), 1, "the pass is switched off (d283): {all:?}");
        return;
    }
    assert_eq!(
        all.len(),
        2,
        "the light edit, then the aside request: {all:?}"
    );
    assert!(
        all[1]
            .prefix
            .starts_with("Find the side remarks in this dictated text"),
        "{:?}",
        all[1]
    );
}

// d258: spoken numbers become digits on both paths when the switch is on, and nothing changes when it
// is off. The words are joined first, so the same text reaches Use my words, the fast path and the model.
const SAID_NUMBERS: &str = "we need twenty five boxes at five dollars each";
const SAID_NUMBERS_DIGITS: &str = "we need 25 boxes at 5 dollars each";

#[test]
fn d258_use_my_words_writes_numbers_as_digits_when_on() {
    let mut r = Rig::with("Something else entirely.", |d| d.write_numbers = true);
    r.reach_draft(SAID_NUMBERS);
    r.send(Input::UseMyWords);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert_eq!(ins[0].1, whisper_ai::rewrite::tidy(SAID_NUMBERS_DIGITS));
}

#[test]
fn d258_use_my_words_is_byte_for_byte_the_old_text_when_off() {
    let mut r = Rig::new("Something else entirely.");
    r.reach_draft(SAID_NUMBERS);
    r.send(Input::UseMyWords);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert_eq!(ins[0].1, whisper_ai::rewrite::tidy(SAID_NUMBERS));
}

#[test]
fn d258_the_model_is_given_the_digits_when_on_and_the_words_when_off() {
    let said = "um so we need twenty five boxes and the quote was forty two thousand dollars, \
                I think the team should review it before the end of the week and then send it on to finance";
    let mut on = Rig::with("Done.", |d| d.write_numbers = true);
    on.reach_draft(said);
    let suffix = on
        .draft_prompts()
        .iter()
        .map(|p| p.suffix.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        suffix.contains("25 boxes") && suffix.contains("42,000"),
        "{suffix}"
    );
    assert!(!suffix.contains("twenty five"), "{suffix}");
    let mut off = Rig::new("Done.");
    off.reach_draft(said);
    let suffix = off
        .draft_prompts()
        .iter()
        .map(|p| p.suffix.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        suffix.contains("twenty five boxes") && suffix.contains("forty two thousand"),
        "{suffix}"
    );
}

// d257 trap cases that need the pipeline (the pure function's file skips them): o1-o4 and y11 switch off
// on the Use my words path, y10 switch off and p1/p2 switch on on the model path.
#[test]
fn d258_switch_off_leaves_every_trap_input_byte_for_byte() {
    for said in [
        "I counted twenty five boxes and paid forty two thousand dollars.",
        "Open page six at nine fifteen.",
        "We shipped 12,300 units in 2026 and it cost $5.50.",
        "We have 3 boxes and twenty five crates at nine fifteen on June 3rd.",
        "I have 3 apples and two pears and twelve plums.",
    ] {
        let mut r = Rig::new("Something else entirely.");
        r.reach_draft(said);
        r.send(Input::UseMyWords);
        let ins = r.env.d().inserted.clone();
        assert_eq!(ins.len(), 1, "{said}");
        assert_eq!(ins[0].1, whisper_ai::rewrite::tidy(said), "{said}");
    }
}

#[test]
fn d258_the_light_edit_is_given_digits_for_the_big_number_and_words_for_the_small_one() {
    let prompt_for = |said: &str, on: bool| {
        let mut r = Rig::with("Done.", |d| d.write_numbers = on);
        r.reach_draft(said);
        r.draft_prompts()
            .iter()
            .map(|p| p.suffix.clone())
            .collect::<Vec<_>>()
            .join("\n")
    };
    // p1: on, a quantity of twenty five becomes 25 before the model reads it.
    let p1 = prompt_for("um we need uh twenty five boxes by june third", true);
    assert!(p1.contains("we need uh 25 boxes by june"), "{p1}");
    assert!(!p1.contains("twenty five"), "{p1}");
    // p2: on, a lone small number with no cue stays a word.
    let p2 = prompt_for("so uh two heads are better than one right", true);
    assert!(p2.contains("two heads are better than one"), "{p2}");
    assert!(!p2.contains("2 heads") && !p2.contains("than 1"), "{p2}");
    // y10: off, the model reads the dictation as it was said, digits and words alike.
    let y10 = prompt_for("um we need uh twenty five boxes and 3 crates", false);
    assert!(y10.contains("twenty five boxes and 3 crates"), "{y10}");
    assert!(!y10.contains("25"), "{y10}");
}

/// d258: a voice-agent take gets what was said as said, whatever the switch says: the number step is
/// for dictation text, and the agent reads the words.
#[test]
fn d258_an_agent_take_never_gets_the_digits() {
    let mut r = Rig::with("unused", |d| d.write_numbers = true);
    r.send(Input::AgentKey);
    r.say("send twenty five boxes to the dock");
    r.send(Input::Enter);
    assert_eq!(
        r.env.d().agent_jobs,
        vec!["send twenty five boxes to the dock".to_string()]
    );
}

/// d258: the final pass's words (what replaces the live words at Enter) get the same step.
#[test]
fn d258_the_pass_words_get_the_digits_when_on() {
    for (on, has, lacks) in [
        (true, "25 boxes", "twenty five"),
        (false, "twenty five boxes", "25 boxes"),
    ] {
        let mut r = Rig::with("Draft.", |d| {
            d.pass = Some(Some("we need twenty five boxes today".into()));
            d.write_numbers = on;
        });
        r.send(Input::Hotkey);
        r.say("the live heard that");
        r.send(Input::Enter);
        let p = r.draft_prompts();
        assert!(p[0].suffix.contains(has), "on: {on}: {:?}", p[0]);
        assert!(!p[0].suffix.contains(lacks), "on: {on}: {:?}", p[0]);
    }
}

/// d258: the closed pass windows that feed the light steps get the step too.
#[test]
fn d258_closed_pass_windows_feed_the_steps_with_digits_when_on() {
    for (on, has, lacks) in [
        (true, "25 boxes", "twenty five"),
        (false, "twenty five boxes", "25 boxes"),
    ] {
        let mut r = Rig::with("unused", |d| {
            d.mode_for = "basic".into();
            d.pass = Some(Some(String::new()));
            d.pass_windowed = true;
            d.write_numbers = on;
        });
        r.send(Input::Hotkey);
        let closed = vec![
            format!(
                "we need twenty five boxes {} {}",
                tagged("p", 2),
                tagged("p", 3)
            ),
            format!("{} {} {}", tagged("p", 4), tagged("p", 5), tagged("p", 6)),
        ];
        r.env.d().pass_closed = closed.clone();
        for k in 1..=7 {
            r.s.handle(final_of(&ten(k)));
        }
        let mut parts = closed;
        parts.push(tagged("q", 7));
        r.env.d().pass_parts = parts;
        r.send(Input::Enter);
        let steps = step_prompts(&r);
        assert!(
            steps.iter().any(|p| p.suffix.contains(has)),
            "on: {on}: {:?}",
            steps.iter().map(|p| p.suffix.clone()).collect::<Vec<_>>()
        );
        assert!(steps.iter().all(|p| !p.suffix.contains(lacks)), "on: {on}");
    }
}

/// d258: words that load after a cold take began are fixed again over what was heard (d198), and the
/// number step runs over the result: a stored word whose text is a spoken number is written as digits.
#[test]
fn d258_words_read_again_after_a_cold_start_get_the_digits_when_on() {
    for (on, want) in [(true, "Send 25 boxes."), (false, "Send twenty five boxes.")] {
        let mut r = Rig::with("unused", |d| {
            d.loaded = false;
            d.mode_for = "basic".into();
            d.no_rules = true;
            d.write_numbers = on;
        });
        r.send(Input::Hotkey);
        r.say("send Tori boxes");
        r.send(Input::Enter);
        {
            let mut d = r.env.d();
            d.loaded = true;
            d.lexicon.entries = vec![Entry {
                id: 1,
                text: "twenty five".into(),
                heard: vec!["Tori".into()],
            }];
        }
        r.advance(Duration::from_millis(50));
        assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
        r.send(Input::Accept);
        assert_eq!(r.env.d().inserted, [(42, want.to_string())], "on: {on}");
    }
}

/// d262 (option A): a number split across two Finals ("twenty" ends one, "five" starts the next)
/// converts per Final, so it reads "20 five". KNOWN GAP, pinned here so a later join (backlog NS1)
/// is a deliberate change of this test and not a surprise.
#[test]
fn d258_known_gap_a_number_split_across_two_finals_reads_20_five() {
    let mut r = Rig::with("unused", |d| {
        d.mode_for = "basic".into();
        d.no_rules = true;
        d.write_numbers = true;
    });
    r.send(Input::Hotkey);
    r.say("we need twenty");
    r.say("five boxes today");
    r.send(Input::Enter);
    r.send(Input::Accept);
    let ins = r.env.d().inserted.clone();
    assert_eq!(ins.len(), 1);
    assert!(
        ins[0].1.contains("20 five boxes"),
        "known gap: {}",
        ins[0].1
    );
    assert!(!ins[0].1.contains("25"), "no join yet: {}", ins[0].1);
}

/// Final speech at a chosen address failed: the live words stand and the user is told why. The
/// built-in pass that is only late or off says nothing, as before.
#[test]
fn a_failed_final_pass_keeps_the_live_words_and_says_so_when_it_must() {
    for trouble in [None, Some("Groq refused the key")] {
        let mut r = Rig::with("Draft.", |d| {
            d.pass = Some(None);
            d.pass_trouble = trouble.map(str::to_string);
        });
        r.reach_draft("the live words");
        let prompts = r.draft_prompts();
        assert!(prompts[0].suffix.contains("the live words"));
        let told: Vec<_> = trouble.iter().map(|t| Some(t.to_string())).collect();
        assert_eq!(r.env.d().pass_results, told);
        // The next one answers: the notice can go.
        r.send(Input::Accept);
        r.advance(CLIPBOARD_DWELL + LEARNED_DWELL);
        {
            let mut d = r.env.d();
            d.pass = Some(Some("the pass heard this".into()));
            d.pass_trouble = None;
        }
        r.reach_draft("the live words");
        assert_eq!(r.env.d().pass_results.last(), Some(&None));
    }
}

/// The final pass and nothing else: live words are off.
fn no_live(d: &mut Desk) {
    d.live_words = false;
    d.pass = Some(Some("send it to Tori on Friday".into()));
}

/// Live words off: Enter hands the recording to the pass, however long it takes; its words get the
/// user's word fixes (counted once) and the rewrite, and the mic is off while it is written down.
#[test]
fn without_live_words_the_take_comes_from_the_final_pass() {
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.pass_delay = Duration::from_millis(50);
        d.budget.ceiling_short = Duration::from_millis(1);
        d.budget.ceiling_long = Duration::from_millis(1);
        d.lexicon.entries = vec![Entry {
            id: 7,
            text: "Tauri".into(),
            heard: vec!["Tori".into()],
        }];
    });
    r.send(Input::Hotkey);
    assert!(r.env.d().listening);
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    assert!(!r.env.d().listening, "the recording is over");
    assert!(r.has(&OverlayEvent::Loading));
    r.settle();
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let prompts = r.draft_prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].suffix.contains("send it to Tauri on Friday"));
    assert_eq!(r.env.d().used, [7]);
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted, [(42, "Draft.".to_string())]);
}

/// Live words off and the pass fails: a card says why, nothing is inserted, and Retry writes the
/// same recording down again.
#[test]
fn without_live_words_a_failed_pass_keeps_the_recording_for_retry() {
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.pass = Some(None);
        d.pass_trouble = Some("Groq can't be reached".into());
    });
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    let said = |r: &Rig| {
        r.events().iter().any(
            |e| matches!(e, OverlayEvent::Error { message } if message.contains("Groq can't be reached")),
        )
    };
    assert!(said(&r), "events: {:?}", r.events());
    assert!(
        !r.env.d().armed && !r.env.d().held,
        "the card holds nothing"
    );
    assert!(r.env.d().inserted.is_empty() && r.draft_prompts().is_empty());
    // It fails again, then it works.
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Failed);
    r.env.d().pass = Some(Some("written down at last".into()));
    r.send(Input::Retry);
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert_eq!(r.env.d().passes_again, [true, true]);
    assert!(r.env.d().held && r.env.d().armed);
    assert!(r.draft_prompts()[0].suffix.contains("written down at last"));
    // A rewrite that fails from here is retried on the words, as ever.
    r.send(Input::Accept);
    assert_eq!(r.env.d().inserted.len(), 1);
}

/// Live words off: silence, or noise the pass finds no words in, closes the take and inserts
/// nothing; a dead mic gets its card.
#[test]
fn without_live_words_nothing_said_inserts_nothing() {
    for answer in [None, Some(String::new())] {
        let mut r = Rig::with("Draft.", |d| {
            no_live(d);
            d.pass = Some(answer.clone());
        });
        r.send(Input::Hotkey);
        r.send(Input::Enter);
        assert_eq!(r.s.state(), State::Idle, "{answer:?}: {:?}", r.events());
        assert!(r.env.d().inserted.is_empty() && r.draft_prompts().is_empty());
        assert!(!r.env.d().held);
    }
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.mic_silent = true;
    });
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert_eq!(r.env.d().pass_at_enter, 0, "silence isn't sent");
}

/// Live words off: no final speech to write the take down is an error, never an empty insert.
#[test]
fn without_live_words_and_without_a_pass_the_user_is_told() {
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.pass = None;
    });
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Failed);
    assert!(r.env.d().inserted.is_empty() && r.draft_prompts().is_empty());
}

/// Live words off: the keybind while the pass works cancels the take at once and ends the decode.
#[test]
fn without_live_words_a_cancel_ends_the_decode() {
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.pass_delay = Duration::from_secs(60);
    });
    r.send(Input::Hotkey);
    r.s.handle(Input::Enter);
    assert_eq!(r.s.state(), State::Rewriting);
    r.s.handle(Input::Hotkey);
    assert_eq!(r.s.state(), State::Idle);
    assert!(r.env.d().closer.load(Ordering::SeqCst));
    let started = Instant::now();
    r.settle();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(r.env.d().inserted.is_empty() && r.draft_prompts().is_empty());
}

/// Live words off: "use my words" and the voice agent take the pass's words too.
#[test]
fn without_live_words_plain_words_and_the_agent_wait_for_the_pass() {
    let mut r = Rig::with("Draft.", no_live);
    r.send(Input::Hotkey);
    r.send(Input::AcceptPlain);
    assert_eq!(
        r.env.d().inserted,
        [(42, "send it to Tori on Friday".to_string())]
    );
    assert!(r.draft_prompts().is_empty());

    let mut r = Rig::with("Draft.", no_live);
    r.send(Input::AgentKey);
    r.send(Input::AgentKey);
    assert_eq!(r.env.d().agent_jobs, ["send it to Tori on Friday"]);
    assert!(r.env.d().inserted.is_empty());
}

/// Live words off, and work mode still loading when the take opened: the pass starts once it is
/// up, and an Enter pressed before that is taken again.
#[test]
fn without_live_words_an_early_enter_waits_for_work_mode() {
    let mut r = Rig::with("Draft.", |d| {
        no_live(d);
        d.speech_ready = false;
        d.pass = None;
    });
    r.send(Input::Hotkey);
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Dictating);
    assert!(r.has(&OverlayEvent::Loading));
    {
        let mut d = r.env.d();
        d.speech_ready = true;
        d.pass = Some(Some("said while it loaded".into()));
    }
    for _ in 0..4 {
        r.advance(SPEECH_SETTLE);
        r.settle();
    }
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    assert!(r.draft_prompts()[0].suffix.contains("said while it loaded"));
}

// The light edit's time limit: with a model that never answers, stops halfway or
// answers late, the words are still offered, and Enter only takes what has been drawn.

/// A line the light edit can't take without a model.
const HUNG: &str = "um send the the report to Sam um tomorrow please";

fn hung_rig() -> Rig {
    let r = Rig::with("Send the report to Sam tomorrow, please.", |d| {
        d.mode_for = "basic".into()
    });
    r.llm.stall.store(true, Ordering::SeqCst);
    r
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

impl Rig {
    /// One input while a model call hangs: what has already been reported, not what hasn't.
    fn push(&mut self, i: Input) {
        self.s.handle(i);
        let quiet = Instant::now() + ms(100);
        while Instant::now() < quiet {
            if let Ok(i) = self.rx.recv_timeout(ms(10)) {
                self.s.handle(i);
            }
        }
    }
    fn hung_take(&mut self, words: &str) {
        self.send(Input::Hotkey);
        self.say(words);
        self.push(Input::Enter);
        assert_eq!(
            self.s.state(),
            State::Rewriting,
            "events: {:?}",
            self.events()
        );
    }
    /// The hung call answers now.
    fn answer(&mut self) {
        self.llm.release.store(true, Ordering::SeqCst);
        self.settle();
    }
    fn offer(&self) -> Option<(String, bool)> {
        self.events().iter().rev().find_map(|e| match e {
            OverlayEvent::Offer { text, redraft } => Some((text.clone(), *redraft)),
            _ => None,
        })
    }
    fn inserted(&self) -> Vec<String> {
        self.env
            .d()
            .inserted
            .iter()
            .map(|(_, t)| t.clone())
            .collect()
    }
}

#[test]
fn editlimit_never_answers_the_words_are_offered_at_1500_ms_and_enter_takes_them() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.advance(ms(1400));
    assert_eq!(r.offer(), None);
    r.advance(ms(200));
    let (text, redraft) = r.offer().expect("no offer at the limit");
    assert_eq!(text, whisper_ai::rewrite::tidy(HUNG));
    assert!(!redraft && r.inserted().is_empty());
    r.push(Input::OfferDrawn);
    r.advance(ms(100));
    r.push(Input::Enter);
    assert!(r.inserted().is_empty(), "an Enter already on its way");
    r.advance(ms(500));
    r.push(Input::Enter);
    assert_eq!(r.inserted(), vec![text]);
    assert!(reaches(&r.llm.cancelled_drafts, 1), "the edit goes on");
}

#[test]
fn editlimit_the_button_before_the_offer_is_drawn_counts_for_nothing() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.push(Input::Accept);
    r.advance(ms(1600));
    r.push(Input::Accept);
    assert!(r.inserted().is_empty());
    assert_eq!(r.s.state(), State::Rewriting);
    // A page that never says it drew it: the offer counts 1.5 s after it was sent.
    r.advance(ms(1400));
    r.push(Input::Accept);
    assert!(r.inserted().is_empty());
    r.advance(ms(200));
    r.push(Input::Accept);
    assert_eq!(r.inserted().len(), 1);
}

#[test]
fn editlimit_a_paragraph_gets_4_s() {
    let words = "um so the the thing is ".repeat(8);
    let mut r = hung_rig();
    r.hung_take(&words);
    r.advance(ms(3900));
    assert_eq!(r.offer(), None);
    r.advance(ms(200));
    assert!(r.offer().is_some());
    r.push(Input::Esc);
    assert_eq!(r.s.state(), State::Idle);
}

#[test]
fn editlimit_at_10_s_the_edit_stops_and_the_words_are_the_draft() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.advance(ms(1600));
    r.push(Input::OfferDrawn);
    r.advance(ms(8300));
    assert_eq!(r.s.state(), State::Rewriting);
    r.advance(ms(200));
    assert_eq!(r.s.state(), State::Draft, "events: {:?}", r.events());
    let text = whisper_ai::rewrite::tidy(HUNG);
    let tail = r.events();
    assert_eq!(
        tail[tail.len() - 3..],
        [
            OverlayEvent::DraftReplace { text: text.clone() },
            OverlayEvent::DraftDone { missing: vec![] },
            OverlayEvent::Untidied,
        ]
    );
    assert!(reaches(&r.llm.cancelled_drafts, 1));
    assert!(r.inserted().is_empty(), "nothing is inserted by itself");
    r.answer();
    r.push(Input::Enter);
    assert_eq!(r.inserted(), vec![text]);
}

#[test]
fn editlimit_an_answer_just_before_the_limit_shows_no_offer() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.advance(ms(1400));
    r.answer();
    r.advance(ms(200));
    assert_eq!(r.s.state(), State::Draft);
    assert_eq!(r.offer(), None);
    r.push(Input::Enter);
    assert_eq!(
        r.inserted(),
        vec!["Send the report to Sam tomorrow, please."]
    );
}

#[test]
fn editlimit_an_answer_after_the_offer_replaces_it_with_the_same_guard() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.advance(ms(1600));
    r.push(Input::OfferDrawn);
    r.advance(ms(5000));
    r.answer();
    assert_eq!(r.s.state(), State::Draft);
    let draft = "Send the report to Sam tomorrow, please.";
    assert!(r.has(&OverlayEvent::DraftReplace { text: draft.into() }));
    assert!(!r.has(&OverlayEvent::Untidied));
    assert!(r.inserted().is_empty(), "nothing swaps in by itself");
    r.push(Input::OfferDrawn);
    r.advance(ms(100));
    r.push(Input::Enter);
    assert!(r.inserted().is_empty());
    r.advance(ms(500));
    r.push(Input::Enter);
    assert_eq!(r.inserted(), vec![draft]);
}

#[test]
fn editlimit_an_answer_just_before_10_s_is_the_draft() {
    let mut r = hung_rig();
    r.hung_take(HUNG);
    r.advance(ms(1600));
    r.advance(ms(8300));
    r.answer();
    r.advance(ms(200));
    assert_eq!(r.s.state(), State::Draft);
    assert!(!r.has(&OverlayEvent::Untidied));
}

#[test]
fn editlimit_an_edit_that_stops_halfway_shows_no_more_of_itself() {
    let mut r = hung_rig();
    *r.llm.stall_words.lock().unwrap() = "Send the".into();
    r.hung_take(HUNG);
    r.advance(ms(1600));
    let events = r.events();
    let at = events
        .iter()
        .position(|e| matches!(e, OverlayEvent::Offer { .. }))
        .expect("no offer");
    r.advance(ms(8600));
    assert_eq!(r.s.state(), State::Draft);
    assert!(!r.events()[at..]
        .iter()
        .any(|e| matches!(e, OverlayEvent::DraftChunk { .. })));
    assert!(r.has(&OverlayEvent::DraftReplace {
        text: whisper_ai::rewrite::tidy(HUNG)
    }));
}

#[test]
fn editlimit_a_comment_redraft_that_stalls_offers_the_draft_it_had() {
    let mut r = hung_rig();
    r.llm.stall.store(false, Ordering::SeqCst);
    r.reach_draft(HUNG);
    let draft = "Send the report to Sam tomorrow, please.";
    r.llm.stall.store(true, Ordering::SeqCst);
    r.send(Input::StartComment);
    r.push(Input::SubmitComment("shorter".into()));
    r.advance(ms(1600));
    assert_eq!(r.offer(), Some((draft.to_string(), true)));
    r.advance(ms(8600));
    assert_eq!(r.s.state(), State::Draft);
    assert!(r.has(&OverlayEvent::Untidied));
    r.advance(ms(600));
    r.push(Input::Enter);
    assert_eq!(r.inserted(), vec![draft]);
}
