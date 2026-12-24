//! `dictation-replay`: replays recordings through the dictation session's own Enter path and times
//! Gate S (decision 86 Q5, #67.3). The gate for the final pass to ship on by default: the wired app
//! must pass Gate S on the same recordings the Operator's harness timed.
//!
//! Each recording plays into the real streamer on a 20 ms clock, as the mic would deliver it, while
//! the real `Session` runs: the keybind, the pass (`dictation::pass`, the app's own), the light edit,
//! Enter `--enter-delay-ms` after the last Final (300 by default; the gate reads +0), the final-pass wait, the fast path
//! or the rewrite on the given llama-server. Timed from Enter to the overlay's `DraftDone`.
//!
//! No window, key, mic or real insert: the session's desktop is a headless `Env` that records what it
//! would do. Nothing the user said is printed or written: the report has counts and ms only.
//!
//! ```text
//! dictation-replay (--server <url> | --start-server) [--mode basic] [--runs 3]
//!   [--final-pass whole|long:S|segment] [--predecode every|pause|enter] [--final-model v2|v3] [--final-threads 4]
//!   [--ceiling-short-ms N] [--ceiling-long-ms N] [--light-short-ms N] [--light-long-ms N] [--hotwords-file words.txt] [--force-model] [--clean-refs-dir DIR] [--dump-texts file.json] [--enter-delay-ms 300] [--refs-dir DIR] [--accuracy-budget]
//!   [--report file.json] (--short a.wav ...) (--paragraph b.wav ...)
//! ```
//! Run it in a quiet window with the user's Whisper closed (it loads the speech models itself), with
//! `--server` naming a llama-server already running for the dictation model, or `--start-server`
//! to start one with the recorded dictation setting (recorded.toml), stopped when the run ends.

use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use whisper_ai::llm::{ChildHandle, Llm, ModelFiles, Queue, Recorded, Server, Spawner};
use whisper_ai::speech::final_pass::{self, FinalPass, Window};
use whisper_ai::speech::Streamer;
use whisper_ai::store::Comment;
use whisper_ai::words::replace::Lexicon;
use whisper_core::dictation::pass::{self, SharedStreamer};
use whisper_core::dictation::session::{self, Budget, Env, Input, Pass, Session, State};
use whisper_core::input::focus::{Target, TargetKind};
use whisper_core::input::insert::Inserted;
use whisper_core::ipc::dictation::{OverlayEvent, Placement, Rect};
use whisper_core::workmode::WmState;

/// 20 ms of 16 kHz audio, as the mic delivers it.
const CHUNK: usize = 320;
/// The silence the app pushes at Enter (FLUSH_SILENCE in dictation/app.rs).
const FLUSH: usize = 16_000 * 8 / 10;
/// Enter comes this long after the last Final by default (`--enter-delay-ms`; the Operator's step 2
/// read +0, the strict reading, and +300).
const ENTER_DELAY: Duration = Duration::from_millis(300);
/// Words still unfinished this long after the clip: Enter anyway (the session waits for their Final).
const FINAL_GRACE: Duration = Duration::from_secs(3);
/// No draft this long after Enter: the run failed.
const DRAFT_TIMEOUT: Duration = Duration::from_secs(30);

const USAGE: &str = "usage: dictation-replay (--server <url> | --start-server) [--mode basic] [--runs 3] \
[--final-pass whole|long:S|segment] [--predecode every|pause|enter] [--final-model v2|v3] [--final-threads 4] \
[--ceiling-short-ms N] [--ceiling-long-ms N] [--light-short-ms N] [--light-long-ms N] [--hotwords-file words.txt] [--enter-delay-ms 300] [--refs-dir DIR] [--accuracy-budget] [--report file.json] \
(--short a.wav ...) (--paragraph b.wav ...)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bucket {
    Short,
    Paragraph,
}

impl Bucket {
    fn name(self) -> &'static str {
        match self {
            Bucket::Short => "short",
            Bucket::Paragraph => "paragraph",
        }
    }
    /// Gate S's targets in ms (median, p90; decision 42), the old gate: `--accuracy-budget` replaces
    /// it with decision 105's gate by length.
    fn targets(self) -> (f64, f64) {
        match self {
            Bucket::Short => (500.0, 800.0),
            Bucket::Paragraph => (1000.0, 1500.0),
        }
    }
}

struct Opts {
    server: String,
    mode: String,
    runs: usize,
    window: Option<Window>,
    /// When the pass decodes (`every` Final by default, after a `pause`, or only at `enter`).
    predecode: final_pass::Predecode,
    model: Option<String>,
    threads: i32,
    budget: Budget,
    /// The words the pass boosts (one per line), as the Operator's runs gave them.
    hotwords_file: Option<PathBuf>,
    /// A rulesheet line that turns the no-model fast path off, so a short line also takes the model
    /// call (the light edit's time for a short line; window A's short clips all took the fast path).
    force_model: bool,
    /// Start llama-server with the recorded dictation setting for this run (instead of `--server`).
    start_server: bool,
    /// Enter this long after the last Final (never before the clip has played).
    enter_delay: Duration,
    /// Reference transcripts: clip `a.wav` is scored against `DIR/a.txt`. Only the WER is reported,
    /// never a word.
    refs_dir: Option<PathBuf>,
    /// Cleaned references (fillers, false starts and self-corrections removed): clip `a.wav` is also
    /// scored against `DIR/a.txt` when it exists. Only the WER is reported.
    clean_refs_dir: Option<PathBuf>,
    /// Write the reference, pass text and inserted text of every run to this local file, for the
    /// word-level diffs of the clips with the biggest differences. Never put into the report. Only
    /// for the reading script's clips (no dictation of the user's).
    dump_texts: Option<PathBuf>,
    /// Score against decision 105's gate by length (p90 ceiling 1.5 s at 15 words or fewer, 4.0 s at
    /// 40 or more, a straight line between; median at most 2/3 of it), not the old Gate S buckets.
    accuracy: bool,
    report: Option<PathBuf>,
    clips: Vec<(Bucket, PathBuf)>,
}

fn parse(args: Vec<String>) -> Result<Opts, String> {
    let mut o = Opts {
        server: String::new(),
        mode: "basic".into(),
        runs: 3,
        window: None,
        predecode: final_pass::Predecode::default(),
        model: None,
        threads: 4,
        budget: Budget::DEFAULT,
        hotwords_file: None,
        force_model: false,
        start_server: false,
        enter_delay: ENTER_DELAY,
        refs_dir: None,
        clean_refs_dir: None,
        dump_texts: None,
        accuracy: false,
        report: None,
        clips: Vec::new(),
    };
    let mut it = args.into_iter();
    let ms = |v: String, name: &str| -> Result<Duration, String> {
        v.parse()
            .map(Duration::from_millis)
            .map_err(|_| format!("{name} takes milliseconds"))
    };
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--server" => o.server = value()?,
            "--start-server" => o.start_server = true,
            "--force-model" => o.force_model = true,
            "--enter-delay-ms" => o.enter_delay = ms(value()?, &a)?,
            "--refs-dir" => o.refs_dir = Some(PathBuf::from(value()?)),
            "--clean-refs-dir" => o.clean_refs_dir = Some(PathBuf::from(value()?)),
            "--dump-texts" => o.dump_texts = Some(PathBuf::from(value()?)),
            "--accuracy-budget" => o.accuracy = true,
            "--mode" => o.mode = value()?,
            "--runs" => {
                o.runs = value()?
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("--runs takes a positive number")?
            }
            "--predecode" => {
                o.predecode =
                    final_pass::Predecode::parse(&value()?).map_err(|e| format!("{e:#}"))?
            }
            "--final-pass" => {
                o.window = Some(Window::parse(&value()?).map_err(|e| format!("{e:#}"))?)
            }
            "--final-model" => o.model = Some(value()?),
            "--final-threads" => {
                o.threads = value()?
                    .parse()
                    .ok()
                    .filter(|t| (1..=8).contains(t))
                    .ok_or("--final-threads takes 1-8")?
            }
            "--ceiling-short-ms" => o.budget.ceiling_short = ms(value()?, &a)?,
            "--ceiling-long-ms" => o.budget.ceiling_long = ms(value()?, &a)?,
            "--hotwords-file" => o.hotwords_file = Some(PathBuf::from(value()?)),
            "--light-short-ms" => o.budget.light_short = ms(value()?, &a)?,
            "--light-long-ms" => o.budget.light_long = ms(value()?, &a)?,
            "--report" => o.report = Some(PathBuf::from(value()?)),
            "--short" => o.clips.push((Bucket::Short, PathBuf::from(value()?))),
            "--paragraph" => o.clips.push((Bucket::Paragraph, PathBuf::from(value()?))),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    match (o.server.is_empty(), o.start_server) {
        (true, false) => {
            return Err("give --server (a llama-server already running) or --start-server".into())
        }
        (false, true) => return Err("give --server or --start-server, not both".into()),
        _ => {}
    }
    // The recordings' words go to the server: this machine only (VB, #67.3). A started one is.
    if !o.start_server && !whisper_ai::llm::is_loopback_url(&o.server) {
        return Err(
            "--server must be this machine (127.0.0.1, localhost or [::1]): the words go there"
                .into(),
        );
    }
    if o.clips.is_empty() {
        return Err("no recordings: give --short and/or --paragraph WAV files".into());
    }
    Ok(o)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the headless desktop saw during one run.
#[derive(Default)]
struct Seen {
    /// Overlay events with when they were emitted.
    events: Vec<(Instant, OverlayEvent)>,
    /// What would have been inserted (kept for its word count only).
    inserted: Vec<String>,
    /// The final pass's waits at Enter: ms and whether its text was used.
    waits: Vec<(f64, bool)>,
    /// The text the final pass gave at Enter (kept in memory for the WER only, never printed).
    pass_texts: Vec<String>,
    /// The silence the recording held after each Final when it arrived (ms): the endpoint rule's own,
    /// which `PAUSE_MS` is checked against (VB PM-L3).
    trailing: Vec<u64>,
    /// When the latest Final reached the overlay (a `Live` with nothing partial), and whether words
    /// are still unfinished (the latest `Live` had a partial).
    last_final: Option<Instant>,
    partial_open: bool,
}

/// The session's desktop with nothing real behind it but the streamer and the final pass.
struct ReplayEnv {
    seen: Arc<Mutex<Seen>>,
    streamer: SharedStreamer,
    final_pass: Arc<Mutex<Option<FinalPass>>>,
    /// Speech events reach the session only while it listens (as the app's `listening`).
    listening: Arc<AtomicBool>,
    /// The marks asked for at Enter so far, as the app counts them.
    asked: u64,
    /// The recording the "mic" plays, and when it finished playing.
    clip: Arc<Mutex<Vec<f32>>>,
    played: Arc<Mutex<Option<Instant>>>,
    mode: String,
    budget: Budget,
    force_model: bool,
}

impl Env for ReplayEnv {
    fn emit(&mut self, e: OverlayEvent) {
        let now = Instant::now();
        let mut s = lock(&self.seen);
        if let OverlayEvent::Live { partial, .. } = &e {
            s.partial_open = !partial.trim().is_empty();
            if !s.partial_open {
                s.last_final = Some(now);
            }
        }
        s.events.push((now, e));
    }
    fn capture(&mut self) -> Target {
        Target {
            hwnd: 1,
            exe: "dictation-replay.exe".into(),
            title: "dictation-replay".into(),
            caret: Some(Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 18,
            }),
            element: None,
            elevated: false,
            kind: TargetKind::TextBox,
            pid: std::process::id(),
            thread: 0,
        }
    }
    fn show(&mut self, _p: Placement, _r: Option<Rect>) -> anyhow::Result<()> {
        Ok(())
    }
    fn hide(&mut self) {}
    fn set_focusable(&mut self, _on: bool) {}
    fn focus_overlay(&mut self) -> bool {
        true
    }
    fn focus_target(&mut self, _t: &Target) {}
    fn speech_ready(&mut self) -> bool {
        lock(&self.streamer).is_some()
    }
    fn arm_enter(&mut self) -> bool {
        true
    }
    fn enter_alive(&mut self) -> bool {
        true
    }
    fn set_esc(&mut self, _on: bool) {}
    fn disarm_enter(&mut self) {}
    /// The "mic": plays the clip into the streamer on a 20 ms clock, then silence while it still
    /// listens, as a real mic keeps sending after the user stops talking (the last segment closes
    /// on its own pause, as live).
    fn listen(&mut self, on: bool) -> anyhow::Result<()> {
        self.listening.store(on, Ordering::SeqCst);
        if !on {
            return Ok(());
        }
        let (streamer, clip, played, listening) = (
            self.streamer.clone(),
            self.clip.clone(),
            self.played.clone(),
            self.listening.clone(),
        );
        *lock(&played) = None;
        std::thread::Builder::new()
            .name("replay-mic".into())
            .spawn(move || {
                let samples = lock(&clip).clone();
                let start = Instant::now();
                let mut i = 0u64;
                for chunk in samples.chunks(CHUNK) {
                    let due = start + Duration::from_millis(20 * i);
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    if let Some(st) = lock(&streamer).as_mut() {
                        st.push(chunk);
                    }
                    i += 1;
                }
                *lock(&played) = Some(Instant::now());
                let silence = vec![0.0; CHUNK];
                while listening.load(Ordering::SeqCst) {
                    let due = start + Duration::from_millis(20 * i);
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    if let Some(st) = lock(&streamer).as_mut() {
                        st.push(&silence);
                    }
                    i += 1;
                }
            })?;
        Ok(())
    }
    fn insert(&mut self, _t: &Target, text: &str) -> anyhow::Result<Inserted> {
        lock(&self.seen).inserted.push(text.to_string());
        Ok(Inserted::Pasted)
    }
    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
        lock(&self.seen).inserted.push(text.to_string());
        Ok(())
    }
    fn work(&mut self) -> WmState {
        WmState::On
    }
    fn request_work(&mut self, _feature: &str) {}
    fn hold_work(&mut self, _on: bool) {}
    fn llm_ready(&mut self) -> bool {
        true
    }
    fn llm_failed(&mut self) -> Option<String> {
        None
    }
    fn flush_speech(&mut self) -> Option<u64> {
        let mut st = lock(&self.streamer);
        let st = st.as_mut()?;
        self.asked += 1;
        st.push(&vec![0.0; FLUSH]);
        st.ask_decoded(self.asked);
        Some(self.asked)
    }
    fn mode_for(&mut self, _t: &Target) -> String {
        self.mode.clone()
    }
    /// No rulesheet, as `whisper-eval --speed` times it (`--force-model`: one neutral line, which
    /// takes the no-model fast path out).
    fn rules(&mut self, _mode: &str) -> String {
        if self.force_model {
            "Keep my wording.".to_string()
        } else {
            String::new()
        }
    }
    fn comments(&mut self, _mode: &str) -> Vec<Comment> {
        Vec::new()
    }
    fn add_comment(&mut self, _mode: &str, _c: Comment) {}
    fn known_modes(&mut self) -> Vec<String> {
        vec![self.mode.clone()]
    }
    fn ensure_mode(&mut self, _mode: &str) {}
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn now_utc(&mut self) -> DateTime<Utc> {
        Utc::now()
    }
    fn words(&mut self) -> Lexicon {
        Lexicon::default()
    }
    fn words_used(&mut self, _ids: &[i64]) {}
    fn learn_later(&mut self, _job: u64, _fixes: Vec<(String, String)>) {}
    /// No voice agent here: the replay is dictation's Enter path only.
    fn send_agent(&mut self, _text: &str) -> anyhow::Result<()> {
        anyhow::bail!("the replay has no agent")
    }
    fn agent_stopper(&mut self) -> session::AgentStop {
        Box::new(|| Ok(0))
    }
    fn set_stop(&mut self, _on: bool) {}
    fn begin_pass(&mut self) -> Option<Box<dyn Pass>> {
        let inner = pass::begin(&self.final_pass, &self.streamer)?;
        Some(Box::new(TimedPass {
            inner,
            seen: self.seen.clone(),
        }))
    }
    fn pass_budget(&mut self) -> Budget {
        self.budget
    }
}

/// The app's pass, with its wait at Enter timed for the report (decision 88: the time actually
/// spent waiting, and the fallbacks).
struct TimedPass {
    inner: Box<dyn Pass>,
    seen: Arc<Mutex<Seen>>,
}

impl Pass for TimedPass {
    fn on_final(&mut self, start_ms: u64, end_ms: u64) {
        self.inner.on_final(start_ms, end_ms);
    }
    fn windowed(&self) -> bool {
        self.inner.windowed()
    }
    fn take_closed(&mut self) -> Vec<String> {
        self.inner.take_closed()
    }
    fn taken_until(&self) -> usize {
        self.inner.taken_until()
    }
    fn at_enter(&mut self) {
        self.inner.at_enter();
    }
    fn trailing_ms(&self) -> Vec<u64> {
        self.inner.trailing_ms()
    }
    fn window_ends(&self) -> Vec<usize> {
        self.inner.window_ends()
    }
    fn parts(&self, budget: Duration) -> Option<Vec<String>> {
        let t = Instant::now();
        lock(&self.seen).trailing = self.inner.trailing_ms();
        let parts = self.inner.parts(budget);
        {
            let mut seen = lock(&self.seen);
            seen.waits
                .push((t.elapsed().as_secs_f64() * 1000.0, parts.is_some()));
            if let Some(p) = &parts {
                seen.pass_texts.push(p.join(" "));
            }
        }
        parts
    }
}

/// Starts llama-server as a plain child (`--start-server`), as whisper-eval's `--model` does.
struct Plain;

struct PlainChild(std::process::Child);

impl ChildHandle for PlainChild {
    fn pid(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) -> anyhow::Result<()> {
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
    fn exited(&mut self) -> Option<i32> {
        self.0
            .try_wait()
            .ok()
            .flatten()
            .map(|s| s.code().unwrap_or(-1))
    }
}

impl Spawner for Plain {
    fn spawn(&self, mut cmd: std::process::Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        Ok(Box::new(PlainChild(cmd.spawn()?)))
    }
}

/// One run's numbers.
struct Run {
    enter_to_draft_ms: f64,
    /// How long after the last Final Enter came (the clip's own trailing silence can make it more
    /// than `--enter-delay-ms`).
    enter_after_final_ms: Option<f64>,
    pass_wait_ms: Option<f64>,
    pass_used: Option<bool>,
    words: usize,
    /// What was inserted, kept in memory for the WER only (never printed or written).
    text: String,
    /// What the final pass gave at Enter, when it answered in time (the WER diagnostic).
    pass_text: Option<String>,
    /// The silence after each Final when it arrived (ms), as the pass saw it (VB PM-L3).
    trailing: Vec<u64>,
    /// Cores this process kept busy while the clip played, and from Enter to the draft (the
    /// streamer, the pass and the session; the llama-server is another process).
    cpu_speech_cores: f64,
    cpu_enter_cores: f64,
    /// Pass windows used, and how many kept their live words (the CoS's catastrophic-drop guard).
    pass_windows: (u64, u64),
}

/// This process's CPU time so far (user + kernel), in seconds: what the streamer, the final pass and the
/// session have spent. The llama-server is another process and isn't in it.
#[cfg(windows)]
fn process_cpu_secs() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the pseudo handle needs no closing; the four times are valid for the call.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
        .is_ok()
    };
    let secs = |f: FILETIME| {
        ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 1e7
    };
    if ok {
        secs(kernel) + secs(user)
    } else {
        0.0
    }
}

#[cfg(not(windows))]
fn process_cpu_secs() -> f64 {
    0.0
}

/// Gate 6: the dictation state (this process plus the llama-server, summed) stays under 6.5 GB (decision
/// 107, "allow memory", with the pass on; it was 5 GB). Measured 5.85 to 6.11 GB with the pass loaded.
const GATE_6_MB: f64 = 6.5 * 1024.0;

/// A process's peak working set so far, in MiB, by pid: the llama-server's, which Gate 6's 6.5 GB for the
/// dictation state counts with the replay's own (VB: report the sum). None if it can't be opened.
#[cfg(windows)]
fn peak_working_set_mb_of(pid: u32) -> Option<f64> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the handle is closed before returning; the counters struct is sized for the call.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = GetProcessMemoryInfo(h, &mut c, c.cb).is_ok();
        let _ = CloseHandle(h);
        ok.then_some(c.PeakWorkingSetSize as f64 / 1_048_576.0)
    }
}

#[cfg(not(windows))]
fn peak_working_set_mb_of(_pid: u32) -> Option<f64> {
    None
}

/// This process's peak working set so far, in MiB (decision 105's memory gate, Gate 6).
#[cfg(windows)]
fn peak_working_set_mb() -> f64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the pseudo handle needs no closing; the counters struct is sized for the call.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb).is_ok() };
    if ok {
        c.PeakWorkingSetSize as f64 / 1_048_576.0
    } else {
        0.0
    }
}

#[cfg(not(windows))]
fn peak_working_set_mb() -> f64 {
    0.0
}

/// Decision 105's p90 ceiling in ms for a dictation of `words` words, Enter to the text in the field,
/// light edit included: 1.5 s at 15 words or fewer, 4.0 s at 40 or more, a straight line between.
fn ceiling_ms(words: usize) -> f64 {
    let w = words as f64;
    if w <= 15.0 {
        1500.0
    } else if w >= 40.0 {
        4000.0
    } else {
        1500.0 + (w - 15.0) / 25.0 * 2500.0
    }
}

/// Decision 105's gate over runs given as (Enter to text in ms, words): per length band the p90 of the
/// time over its ceiling must be at most 1 and the median at most 2/3; the slowest run is reported (it
/// fails the gate only if a run over its ceiling repeats). Returns each band's JSON and whether all pass.
fn length_gate(runs: &[(f64, usize)]) -> (Vec<serde_json::Value>, bool) {
    let bands: [(&str, usize, usize); 3] = [
        ("15 words or fewer", 0, 15),
        ("16 to 39 words", 16, 39),
        ("40 words or more", 40, usize::MAX),
    ];
    let (mut out, mut all_pass) = (Vec::new(), true);
    for (name, lo, hi) in bands {
        let band: Vec<&(f64, usize)> = runs.iter().filter(|r| (lo..=hi).contains(&r.1)).collect();
        if band.is_empty() {
            // No run in a band: the gate has no data there, which is a fail, never a pass.
            println!("length {name:<17} no data  MISS");
            out.push(json!({"band": name, "runs": 0, "no_data": true, "pass": false}));
            all_pass = false;
            continue;
        }
        let ratios: Vec<f64> = band.iter().map(|r| r.0 / ceiling_ms(r.1)).collect();
        let times: Vec<f64> = band.iter().map(|r| r.0).collect();
        let over = band.iter().filter(|r| r.0 > ceiling_ms(r.1)).count();
        let (ratio_median, ratio_p90) = (percentile(&ratios, 0.5), percentile(&ratios, 0.9));
        let slowest = times.iter().cloned().fold(0.0, f64::max);
        // One run over its ceiling is reported; it fails only when it repeats.
        let pass = ratio_p90 <= 1.0 && ratio_median <= 2.0 / 3.0 && over < 2;
        all_pass &= pass;
        println!(
            "length {:<17} runs {:>3}  median {:>6.0} ms  p90 {:>6.0} ms  slowest {:>6.0} ms  over ceiling {}  p90/ceiling {:.2}  median/ceiling {:.2} (<= 0.67)  {}",
            name,
            band.len(),
            percentile(&times, 0.5),
            percentile(&times, 0.9),
            slowest,
            over,
            ratio_p90,
            ratio_median,
            if pass { "ok" } else { "MISS" }
        );
        out.push(json!({
            "band": name, "runs": band.len(), "median_ms": percentile(&times, 0.5),
            "p90_ms": percentile(&times, 0.9), "slowest_ms": slowest, "over_ceiling": over,
            "p90_over_ceiling": ratio_p90, "median_over_ceiling": ratio_median, "pass": pass,
        }));
    }
    (out, all_pass)
}

/// Word error counts, as the Operator's ASR eval scores them: both sides lower-cased with their
/// punctuation dropped (an apostrophe is dropped inside the word), then the word-level edit distance
/// (substitutions + deletions + insertions). Returns (errors, reference words).
fn wer_counts(reference: &str, hypothesis: &str) -> (usize, usize) {
    fn words(s: &str) -> Vec<String> {
        s.split_whitespace()
            .map(|w| {
                w.chars()
                    .filter(|c| c.is_alphanumeric())
                    .flat_map(char::to_lowercase)
                    .collect::<String>()
            })
            .filter(|w| !w.is_empty())
            .collect()
    }
    let (r, h) = (words(reference), words(hypothesis));
    let mut row: Vec<usize> = (0..=h.len()).collect();
    for (i, rw) in r.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, hw) in h.iter().enumerate() {
            let cost = usize::from(rw != hw);
            let next = (prev + cost).min(row[j] + 1).min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    (row[h.len()], r.len())
}

/// How a text differs from another, by word counts only (never a word): the words kept as they were,
/// kept but cased or punctuated differently, replaced, dropped and added. Words are compared as the
/// WER does (lower-cased, punctuation dropped), then the raw tokens say whether a kept word changed
/// its form.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Changes {
    same: usize,
    format_only: usize,
    sub: usize,
    del: usize,
    ins: usize,
}

impl Changes {
    fn add(self, o: Changes) -> Changes {
        Changes {
            same: self.same + o.same,
            format_only: self.format_only + o.format_only,
            sub: self.sub + o.sub,
            del: self.del + o.del,
            ins: self.ins + o.ins,
        }
    }
}

/// The words of a text as (compared form, raw token), the tokens that are only punctuation dropped.
fn compared_words(s: &str) -> Vec<(String, &str)> {
    s.split_whitespace()
        .map(|raw| {
            let w: String = raw
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            (w, raw)
        })
        .filter(|(w, _)| !w.is_empty())
        .collect()
}

/// The word-level edit from `from` to `to` (a shortest one), as counts.
fn changes(from: &str, to: &str) -> Changes {
    let (a, b) = (compared_words(from), compared_words(to));
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1].0 != b[j - 1].0);
            d[i][j] = (d[i - 1][j - 1] + cost)
                .min(d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1);
        }
    }
    let (mut i, mut j) = (n, m);
    let mut out = Changes::default();
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let cost = usize::from(a[i - 1].0 != b[j - 1].0);
            if d[i][j] == d[i - 1][j - 1] + cost {
                if cost == 1 {
                    out.sub += 1;
                } else if a[i - 1].1 == b[j - 1].1 {
                    out.same += 1;
                } else {
                    out.format_only += 1;
                }
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && d[i][j] == d[i - 1][j] + 1 {
            out.del += 1;
            i -= 1;
        } else {
            out.ins += 1;
            j -= 1;
        }
    }
    out
}

/// One clip's texts for the `--dump-texts` file: only a clip with a reference (a reading-script clip
/// has a script; a free dictation has none, and its words are never written out; VB TC-M1).
fn dump_entry(
    clip: &str,
    reference: Option<&str>,
    clean: Option<&str>,
    runs: &[(Option<&str>, &str)],
) -> Option<serde_json::Value> {
    let reference = reference?;
    Some(json!({
        "clip": clip, "reference": reference, "clean_reference": clean,
        "runs": runs.iter().map(|(p, t)| json!({"pass_text": p, "inserted": t})).collect::<Vec<_>>(),
    }))
}

/// How many words of a text have a digit in them (a number written as digits).
fn digit_words(s: &str) -> usize {
    s.split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
        .count()
}

fn main() {
    let o = match parse(std::env::args().skip(1).collect()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("dictation-replay: {e}\n{USAGE}");
            exit(2);
        }
    };
    match run(&o) {
        Ok(code) => exit(code),
        Err(e) => {
            eprintln!("dictation-replay: {e:#}");
            exit(1);
        }
    }
}

fn run(o: &Opts) -> anyhow::Result<i32> {
    let models = whisper_ai::models::models_dir();
    let streamer: SharedStreamer = Arc::new(Mutex::new(Some(Streamer::start(&models)?)));
    let final_pass = Arc::new(Mutex::new(None));
    let mut about_pass = json!(null);
    if let Some(window) = o.window {
        let model = o
            .model
            .clone()
            .unwrap_or_else(|| window.default_model().to_string());
        // The rung as measured (beam 4, length reward 0.5), with the given words as hotwords; the
        // vocabulary is written to the temp folder, never the models folder.
        let (hotwords, vocab) = match &o.hotwords_file {
            Some(path) => {
                let words: Vec<String> = std::fs::read_to_string(path)?
                    .lines()
                    .map(str::trim)
                    // Comment lines start with '#', as asr-decode reads the same file.
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(String::from)
                    .collect();
                let vocab = whisper_ai::speech::hotwords::ensure_bpe_vocab_of(
                    &models.join(final_pass::parakeet_dir(&model)),
                    &std::env::temp_dir()
                        .join("dictation-replay")
                        .join(final_pass::parakeet_vocab_file(&model)),
                )?;
                (
                    whisper_ai::speech::hotwords::phrases(&words, &vocab.chars),
                    Some(vocab.path),
                )
            }
            None => (Vec::new(), None),
        };
        let mut config = final_pass::ParakeetConfig::measured(&model, hotwords, vocab);
        config.threads = o.threads;
        let t = Instant::now();
        let before_load_mb = peak_working_set_mb();
        let decoder = final_pass::parakeet::Parakeet::load(&models, &config)?;
        let after_load_mb = peak_working_set_mb();
        *lock(&final_pass) =
            Some(FinalPass::start(Box::new(decoder), window)?.with_predecode(o.predecode));
        about_pass = json!({
            "window": format!("{window:?}"), "predecode": format!("{:?}", o.predecode), "model": model, "threads": config.threads,
            "beam": config.beam, "hotwords": config.hotwords.len(),
            "load_ms": t.elapsed().as_millis(),
            // This process's peak working set before the model loads and right after: what loading
            // costs, apart from what decoding adds (the decode peak is `peak_working_set_mb`).
            "peak_mb_before_load": before_load_mb, "peak_mb_after_load": after_load_mb,
            "budget": {
                "ceiling_short_ms": o.budget.ceiling_short.as_millis(),
                "ceiling_long_ms": o.budget.ceiling_long.as_millis(),
                "light_short_ms": o.budget.light_short.as_millis(),
                "light_long_ms": o.budget.light_long.as_millis(),
            },
        });
    }
    // The text model: a running server, or one started here with the recorded dictation setting
    // (kept until the run ends; dropping it stops it).
    let recorded = Recorded::load()?;
    let mut _started = None;
    let url = if o.start_server {
        let files = ModelFiles::recorded(&recorded, &models)?;
        let t = Instant::now();
        let server = Server::start_files(&recorded, &files, &models, &Plain)?;
        while !server.ready() {
            if let Some(why) = server.failed() {
                anyhow::bail!("{why} (log: {})", files.log_path().display());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!(
            "dictation-replay: {} loaded in {:.1} s",
            recorded.model,
            t.elapsed().as_secs_f32()
        );
        let url = server.url();
        _started = Some(server);
        url
    } else {
        o.server.clone()
    };
    let llm: Arc<dyn Llm> = Arc::new(Queue::from_recorded(url.clone(), &recorded));

    let (tx, rx) = unbounded::<Input>();
    let listening = Arc::new(AtomicBool::new(false));
    // The speech thread's events reach the session only while it listens (as in the app).
    let events = lock(&streamer)
        .as_ref()
        .map(|s| s.events())
        .expect("started");
    {
        let (tx, listening) = (tx.clone(), listening.clone());
        std::thread::Builder::new()
            .name("replay-speech".into())
            .spawn(move || {
                for ev in events.iter() {
                    if listening.load(Ordering::SeqCst) && tx.send(Input::Speech(ev)).is_err() {
                        return;
                    }
                }
            })?;
    }
    let seen = Arc::new(Mutex::new(Seen::default()));
    let clip = Arc::new(Mutex::new(Vec::new()));
    let played = Arc::new(Mutex::new(None));
    let env = ReplayEnv {
        seen: seen.clone(),
        streamer: streamer.clone(),
        final_pass: final_pass.clone(),
        listening,
        asked: 0,
        clip: clip.clone(),
        played: played.clone(),
        mode: o.mode.clone(),
        budget: o.budget,
        force_model: o.force_model,
    };
    let mut session = Session::new(Box::new(env), llm, tx);

    let mut cases = Vec::new();
    let mut dumped = Vec::new();
    let mut failed = false;
    for (bucket, path) in &o.clips {
        *lock(&clip) = read_wav(path)?;
        let mut runs = Vec::new();
        for _ in 0..o.runs {
            runs.push(once(
                &mut session,
                &rx,
                &streamer,
                &seen,
                &played,
                o.enter_delay,
            )?);
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("clip");
        let times: Vec<f64> = runs.iter().map(|r| r.enter_to_draft_ms).collect();
        let waits: Vec<f64> = runs.iter().filter_map(|r| r.pass_wait_ms).collect();
        let fallbacks = runs.iter().filter(|r| r.pass_used == Some(false)).count();
        // The WER of every run's inserted text against the clip's reference (a number only).
        let reference = o.refs_dir.as_ref().and_then(|d| {
            std::fs::read_to_string(d.join(Path::new(name).with_extension("txt"))).ok()
        });
        let (wer_errors, wer_words) = reference.as_deref().map_or((0, 0), |r| {
            runs.iter()
                .map(|x| wer_counts(r, &x.text))
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        });
        // Against the cleaned reference, where the clip has one (numbers only).
        let clean = o.clean_refs_dir.as_ref().and_then(|d| {
            std::fs::read_to_string(d.join(Path::new(name).with_extension("txt"))).ok()
        });
        let (clean_errors, clean_words) = clean.as_deref().map_or((0, 0), |r| {
            runs.iter()
                .map(|x| wer_counts(r, &x.text))
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        });
        let (clean_pass_errors, clean_pass_words) = clean.as_deref().map_or((0, 0), |r| {
            runs.iter()
                .filter_map(|x| x.pass_text.as_deref())
                .map(|p| wer_counts(r, p))
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        });
        if o.dump_texts.is_some() {
            let texts: Vec<(Option<&str>, &str)> = runs
                .iter()
                .map(|r| (r.pass_text.as_deref(), r.text.as_str()))
                .collect();
            dumped.extend(dump_entry(
                name,
                reference.as_deref(),
                clean.as_deref(),
                &texts,
            ));
        }
        // The pass text alone, over the runs it answered in time: the diagnostic (a number only).
        let (pass_errors, pass_words) = reference.as_deref().map_or((0, 0), |r| {
            runs.iter()
                .filter_map(|x| x.pass_text.as_deref())
                .map(|p| wer_counts(r, p))
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
        });
        // Where the light edit loses (or keeps) the pass's gain, by counts only: the pass text to the
        // inserted text, and each against the reference, over the runs the pass answered in time.
        let mut light = Changes::default();
        let (mut vs_ref_pass, mut vs_ref_inserted) = (Changes::default(), Changes::default());
        let (mut digits_pass, mut digits_inserted) = (0, 0);
        for r in &runs {
            if let Some(p) = r.pass_text.as_deref() {
                light = light.add(changes(p, &r.text));
                digits_pass += digit_words(p);
                digits_inserted += digit_words(&r.text);
                if let Some(refr) = reference.as_deref() {
                    vs_ref_pass = vs_ref_pass.add(changes(refr, p));
                    vs_ref_inserted = vs_ref_inserted.add(changes(refr, &r.text));
                }
            }
        }
        // Words out per word in (what the light edit was given: the pass text, else the reference's
        // words): the lowest over the runs. Under 0.5 is a collapse.
        let ratios: Vec<f64> = runs
            .iter()
            .filter_map(|r| {
                let given = r.pass_text.as_deref().map_or_else(
                    || reference.as_deref().map_or(0, |t| compared_words(t).len()),
                    |p| p.split_whitespace().count(),
                );
                (given > 0).then(|| r.words as f64 / given as f64)
            })
            .collect();
        let ratio_min = ratios.iter().cloned().fold(f64::INFINITY, f64::min);
        let silence: Vec<f64> = runs
            .iter()
            .flat_map(|r| r.trailing.iter().map(|&t| t as f64))
            .collect();
        let silence_note = if silence.is_empty() {
            String::new()
        } else {
            format!(
                " | silence after a Final min {:.0} median {:.0} ms ({} of {} reach {} ms)",
                silence.iter().cloned().fold(f64::INFINITY, f64::min),
                percentile(&silence, 0.5),
                silence
                    .iter()
                    .filter(|&&t| t >= final_pass::PAUSE_MS as f64)
                    .count(),
                silence.len(),
                final_pass::PAUSE_MS
            )
        };
        let windows: u64 = runs.iter().map(|r| r.pass_windows.0).sum();
        let kept: u64 = runs.iter().map(|r| r.pass_windows.1).sum();
        let cpu: Vec<(f64, f64)> = runs
            .iter()
            .map(|r| (r.cpu_speech_cores, r.cpu_enter_cores))
            .collect();
        let cpu_note = format!(
            " | cores busy speaking {:.1}, at Enter {:.1}",
            percentile(&cpu.iter().map(|c| c.0).collect::<Vec<_>>(), 0.5),
            percentile(&cpu.iter().map(|c| c.1).collect::<Vec<_>>(), 0.5)
        );
        let wer_note = if wer_words > 0 {
            let pass = if pass_words > 0 {
                format!(
                    " (pass text alone {:.1}%)",
                    100.0 * pass_errors as f64 / pass_words as f64
                )
            } else {
                String::new()
            };
            format!(
                " | WER {:.1}% ({wer_errors} of {wer_words}){pass}",
                100.0 * wer_errors as f64 / wer_words as f64
            )
        } else {
            String::new()
        };
        println!(
            "{:<10} {:<28} enter->draft median {:>6.0} p90 {:>6.0} ms | pass wait median {:>5.0} p90 {:>5.0} ms, fallbacks {} of {}{cpu_note} | windows kept live {kept} of {windows}{silence_note}{wer_note}",
            bucket.name(),
            name,
            percentile(&times, 0.5),
            percentile(&times, 0.9),
            percentile(&waits, 0.5),
            percentile(&waits, 0.9),
            fallbacks,
            waits.len()
        );
        cases.push(json!({
            "bucket": bucket.name(), "clip": name,
            "pass_windows": windows, "pass_windows_kept_live": kept,
            "silence_after_final_ms": silence,
            "cpu_speech_cores_median": percentile(&cpu.iter().map(|c| c.0).collect::<Vec<_>>(), 0.5),
            "cpu_enter_cores_median": percentile(&cpu.iter().map(|c| c.1).collect::<Vec<_>>(), 0.5),
            "wer_errors": wer_errors, "ref_words": wer_words,
            "pass_wer_errors": pass_errors, "pass_ref_words": pass_words,
            "clean_wer_errors": clean_errors, "clean_ref_words": clean_words,
            "clean_pass_wer_errors": clean_pass_errors, "clean_pass_ref_words": clean_pass_words,
            "light_edit_vs_pass": {
                "same": light.same, "format_only": light.format_only, "substituted": light.sub,
                "dropped": light.del, "added": light.ins,
                "digit_words_pass": digits_pass, "digit_words_inserted": digits_inserted,
            },
            "pass_vs_ref": {"substituted": vs_ref_pass.sub, "dropped": vs_ref_pass.del, "added": vs_ref_pass.ins},
            "inserted_vs_ref": {"substituted": vs_ref_inserted.sub, "dropped": vs_ref_inserted.del, "added": vs_ref_inserted.ins},
            "min_out_in_ratio": ratio_min.is_finite().then_some(ratio_min),
            "runs": runs.iter().map(|r| json!({
                "enter_to_draft_ms": r.enter_to_draft_ms,
                "enter_after_final_ms": r.enter_after_final_ms,
                "pass_wait_ms": r.pass_wait_ms,
                "pass_used": r.pass_used,
                "words": r.words,
            })).collect::<Vec<_>>(),
        }));
    }

    // Gate S per bucket, over every run of every clip in it.
    let mut buckets = Vec::new();
    for bucket in [Bucket::Short, Bucket::Paragraph] {
        if o.accuracy {
            break; // decision 105's gate by length replaces Gate S's two buckets
        }
        let times: Vec<f64> = cases
            .iter()
            .filter(|c| c["bucket"] == bucket.name())
            .flat_map(|c| c["runs"].as_array().cloned().unwrap_or_default())
            .filter_map(|r| r["enter_to_draft_ms"].as_f64())
            .collect();
        if times.is_empty() {
            continue;
        }
        let (median, p90) = (percentile(&times, 0.5), percentile(&times, 0.9));
        let (tm, tp) = bucket.targets();
        let pass = median <= tm && p90 <= tp;
        failed |= !pass;
        // The bucket's WER over every run of every clip in it, when references were given.
        let (errors, ref_words) = cases
            .iter()
            .filter(|c| c["bucket"] == bucket.name())
            .map(|c| {
                (
                    c["wer_errors"].as_u64().unwrap_or(0),
                    c["ref_words"].as_u64().unwrap_or(0),
                )
            })
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let wer = (ref_words > 0).then(|| 100.0 * errors as f64 / ref_words as f64);
        println!(
            "Gate S {:<10} median {:>6.0} ms (target {tm:.0})  p90 {:>6.0} ms (target {tp:.0})  {}{}",
            bucket.name(),
            median,
            p90,
            if pass { "ok" } else { "MISS" },
            wer.map_or(String::new(), |w| format!("  WER {w:.1}% ({errors} of {ref_words})"))
        );
        buckets.push(json!({
            "bucket": bucket.name(), "runs": times.len(), "median_ms": median, "p90_ms": p90,
            "target_median_ms": tm, "target_p90_ms": tp, "pass": pass,
            "wer_percent": wer, "wer_errors": errors, "ref_words": ref_words,
        }));
    }
    let peak_mb = peak_working_set_mb();
    // Gate 6's 6.5 GB is the dictation state: this process plus the llama-server, summed (VB).
    let server_mb = _started
        .as_ref()
        .and_then(|s| s.pid())
        .and_then(peak_working_set_mb_of);
    println!(
        "peak working set {peak_mb:.0} MiB (this process: streamer, pass, session); llama-server {}; dictation state {}",
        server_mb.map_or("not measured".to_string(), |m| format!("{m:.0} MiB")),
        server_mb.map_or("not summed (no server of ours)".to_string(), |m| format!("{:.0} MiB", peak_mb + m)),
    );
    if let Some(m) = server_mb {
        let ok = peak_mb + m <= GATE_6_MB;
        failed |= !ok;
        println!(
            "Gate 6 (dictation state at most {:.0} MiB): {}",
            GATE_6_MB,
            if ok { "ok" } else { "MISS" }
        );
    }
    let sum_of = |outer: &str, key: &str| -> u64 {
        cases.iter().filter_map(|c| c[outer][key].as_u64()).sum()
    };
    let min_ratio = cases
        .iter()
        .filter_map(|c| c["min_out_in_ratio"].as_f64())
        .fold(f64::INFINITY, f64::min);
    if min_ratio.is_finite() {
        println!(
            "light edit vs pass text, words: kept {} (form changed {}), replaced {}, dropped {}, added {}; digit words {} -> {}; lowest words out per word in {:.2} (under 0.50 is a collapse)",
            sum_of("light_edit_vs_pass", "same"),
            sum_of("light_edit_vs_pass", "format_only"),
            sum_of("light_edit_vs_pass", "substituted"),
            sum_of("light_edit_vs_pass", "dropped"),
            sum_of("light_edit_vs_pass", "added"),
            sum_of("light_edit_vs_pass", "digit_words_pass"),
            sum_of("light_edit_vs_pass", "digit_words_inserted"),
            min_ratio
        );
        println!(
            "against the reference, pass text: replaced {} dropped {} added {}; inserted text: replaced {} dropped {} added {}",
            sum_of("pass_vs_ref", "substituted"),
            sum_of("pass_vs_ref", "dropped"),
            sum_of("pass_vs_ref", "added"),
            sum_of("inserted_vs_ref", "substituted"),
            sum_of("inserted_vs_ref", "dropped"),
            sum_of("inserted_vs_ref", "added"),
        );
    }
    let mut bands = Vec::new();
    if o.accuracy {
        let all: Vec<(f64, usize)> = cases
            .iter()
            .flat_map(|c| c["runs"].as_array().cloned().unwrap_or_default())
            .filter_map(|r| {
                Some((
                    r["enter_to_draft_ms"].as_f64()?,
                    r["words"].as_u64()? as usize,
                ))
            })
            .collect();
        let (out, pass) = length_gate(&all);
        failed |= !pass;
        bands = out;
        // The WER over everything, inserted text and pass text alone: numbers only.
        let sum = |key: &str| -> u64 { cases.iter().filter_map(|c| c[key].as_u64()).sum() };
        let (e, w, pe, pw) = (
            sum("wer_errors"),
            sum("ref_words"),
            sum("pass_wer_errors"),
            sum("pass_ref_words"),
        );
        if w > 0 {
            println!(
                "WER, inserted text {:.1}% ({e} of {w} words){}",
                100.0 * e as f64 / w as f64,
                if pw > 0 {
                    format!(
                        ", pass text alone {:.1}% ({pe} of {pw})",
                        100.0 * pe as f64 / pw as f64
                    )
                } else {
                    String::new()
                }
            );
        }
    }
    if let Some(path) = &o.dump_texts {
        std::fs::write(path, serde_json::to_string_pretty(&dumped)?)?;
        eprintln!(
            "dictation-replay: the texts of {} clips with a reference are in {} (a local file, not in the report; delete it after reading it); clips without a reference are never dumped",
            dumped.len(),
            path.display()
        );
    }
    if let Some(path) = &o.report {
        let report = json!({
            "gate": "S", "path": "the app's session (dictation-replay)", "server": url, "started_server": o.start_server,
            "enter_delay_ms": o.enter_delay.as_millis(),
            "mode": o.mode, "runs": o.runs, "final_pass": about_pass,
            "buckets": buckets, "length_bands": bands, "peak_working_set_mb": peak_mb, "llama_server_peak_working_set_mb": server_mb,
            "dictation_state_peak_mb": server_mb.map(|m| peak_mb + m),
            "min_out_in_ratio": min_ratio.is_finite().then_some(min_ratio), "cases": cases,
        });
        std::fs::write(path, serde_json::to_string_pretty(&report)?)?;
    }
    Ok(i32::from(failed))
}

/// One dictation: the keybind, the clip in real time, Enter `enter_delay` after the last Final (not
/// before the clip has played), the draft.
fn once(
    session: &mut Session,
    rx: &Receiver<Input>,
    streamer: &SharedStreamer,
    seen: &Arc<Mutex<Seen>>,
    played: &Arc<Mutex<Option<Instant>>>,
    enter_delay: Duration,
) -> anyhow::Result<Run> {
    // A clean slate: a second of silence closes anything left from the last run.
    if let Some(st) = lock(streamer).as_mut() {
        st.push(&vec![0.0; 16_000]);
    }
    std::thread::sleep(Duration::from_millis(1200));
    while rx.try_recv().is_ok() {}
    *lock(seen) = Seen::default();
    let guard_before = session::pass_window_counts();

    session.handle(Input::Hotkey);
    anyhow::ensure!(
        session.state() == State::Dictating,
        "the session didn't start dictating ({:?})",
        session.state()
    );
    let mut enter: Option<Instant> = None;
    let mut after_final: Option<f64> = None;
    let started = Instant::now();
    let cpu_start = process_cpu_secs();
    let (mut cpu_at_enter, mut cpu_speech_cores) = (0.0, 0.0);
    loop {
        if enter.is_none() && started.elapsed() > Duration::from_secs(600) {
            session.handle(Input::Cancel);
            anyhow::bail!("the clip never finished playing");
        }
        if let Ok(i) = rx.recv_timeout(Duration::from_millis(5)) {
            session.handle(i);
        }
        session.poll();
        if enter.is_none() {
            let played_at = *lock(played);
            if let Some(played_at) = played_at {
                let s = lock(seen);
                // The last Final is in once nothing is partial; words still unfinished after the
                // grace get Enter anyway (the session then waits for their Final, as live).
                let due = if s.partial_open {
                    (played_at.elapsed() > FINAL_GRACE).then(Instant::now)
                } else {
                    Some(
                        s.last_final
                            .map_or(played_at, |f| (f + enter_delay).max(played_at)),
                    )
                };
                let last_final = s.last_final;
                drop(s);
                if due.is_some_and(|d| Instant::now() >= d) {
                    let t0 = Instant::now();
                    enter = Some(t0);
                    after_final = last_final.map(|f| (t0 - f).as_secs_f64() * 1000.0);
                    cpu_at_enter = process_cpu_secs();
                    cpu_speech_cores =
                        (cpu_at_enter - cpu_start) / started.elapsed().as_secs_f64().max(1e-3);
                    session.handle(Input::Enter);
                }
            }
        }
        if let Some(t0) = enter {
            let done = lock(seen).events.iter().find_map(|(at, e)| match e {
                OverlayEvent::DraftDone { .. } if *at >= t0 => Some(Ok(*at - t0)),
                OverlayEvent::Error { .. } if *at >= t0 => Some(Err(())),
                _ => None,
            });
            match done {
                Some(Ok(took)) => {
                    let cpu_enter_cores =
                        (process_cpu_secs() - cpu_at_enter) / took.as_secs_f64().max(1e-3);
                    session.handle(Input::Accept);
                    while let Ok(i) = rx.recv_timeout(Duration::from_millis(50)) {
                        session.handle(i);
                    }
                    let guard = session::pass_window_counts();
                    let s = lock(seen);
                    let wait = s.waits.first().copied();
                    return Ok(Run {
                        enter_to_draft_ms: took.as_secs_f64() * 1000.0,
                        enter_after_final_ms: after_final,
                        pass_wait_ms: wait.map(|w| w.0),
                        pass_used: wait.map(|w| w.1),
                        words: s
                            .inserted
                            .last()
                            .map(|t| t.split_whitespace().count())
                            .unwrap_or(0),
                        text: s.inserted.last().cloned().unwrap_or_default(),
                        pass_text: s.pass_texts.first().cloned(),
                        trailing: s.trailing.clone(),
                        cpu_speech_cores,
                        cpu_enter_cores,
                        pass_windows: (guard.0 - guard_before.0, guard.1 - guard_before.1),
                    });
                }
                Some(Err(())) => {
                    session.handle(Input::Cancel);
                    anyhow::bail!("the session showed an error after Enter");
                }
                None if t0.elapsed() > DRAFT_TIMEOUT => {
                    session.handle(Input::Cancel);
                    anyhow::bail!("no draft {} s after Enter", DRAFT_TIMEOUT.as_secs());
                }
                None => {}
            }
        }
    }
}

/// A 16-bit PCM mono 16 kHz WAV's samples.
fn read_wav(path: &Path) -> anyhow::Result<Vec<f32>> {
    let bytes =
        std::fs::read(path).map_err(|e| anyhow::anyhow!("can't read {}: {e}", path.display()))?;
    anyhow::ensure!(
        bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
        "{} is not a WAV file",
        path.display()
    );
    let mut at = 12;
    let (mut format_ok, mut data) = (false, None);
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into()?) as usize;
        let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
        if id == b"fmt " && body.len() >= 16 {
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes(body[4..8].try_into()?);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            format_ok = channels == 1 && rate == 16_000 && bits == 16;
        } else if id == b"data" {
            data = Some(body);
        }
        at += 8 + len + (len & 1);
    }
    anyhow::ensure!(format_ok, "{}: want 16 kHz mono 16-bit PCM", path.display());
    let data = data.ok_or_else(|| anyhow::anyhow!("{}: no data chunk", path.display()))?;
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect())
}

fn percentile(values: &[f64], q: f64) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        return 0.0;
    }
    v[((v.len() - 1) as f64 * q).round() as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_parse_into_buckets_and_a_budget() {
        let o = parse(
            "--server http://127.0.0.1:8080 --final-pass whole --ceiling-short-ms 3500 --short a.wav --paragraph b.wav --short c.wav"
                .split(' ')
                .map(String::from)
                .collect(),
        )
        .unwrap();
        assert_eq!(o.window, Some(Window::Whole));
        assert_eq!(o.budget.ceiling_short, Duration::from_millis(3500));
        assert_eq!(
            o.clips.iter().map(|c| c.0).collect::<Vec<_>>(),
            [Bucket::Short, Bucket::Paragraph, Bucket::Short]
        );
        assert!(
            parse(vec!["--short".into(), "a.wav".into()]).is_err(),
            "needs --server"
        );
        let remote = "--server http://192.168.1.5:8080 --short a.wav"
            .split(' ')
            .map(String::from)
            .collect();
        assert!(parse(remote).is_err(), "this machine only");
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(
            parse(args("--start-server --short a.wav"))
                .unwrap()
                .start_server
        );
        assert_eq!(
            parse(args("--start-server --enter-delay-ms 0 --short a.wav"))
                .unwrap()
                .enter_delay,
            Duration::ZERO
        );
        assert!(
            parse(args(
                "--start-server --server http://127.0.0.1:8080 --short a.wav"
            ))
            .is_err(),
            "one or the other"
        );
    }

    /// WER as the Operator's ASR eval scores it: case and punctuation ignored, then the word-level
    /// edit distance over the reference's words.
    #[test]
    fn wer_counts_substitutions_deletions_and_insertions() {
        assert_eq!(wer_counts("the cat sat", "the cat sat"), (0, 3));
        assert_eq!(
            wer_counts("the cat sat", "the dog sat"),
            (1, 3),
            "a substitution"
        );
        assert_eq!(wer_counts("the cat sat", "the sat"), (1, 3), "a deletion");
        assert_eq!(
            wer_counts("the cat sat", "the big cat sat"),
            (1, 3),
            "an insertion"
        );
        assert_eq!(
            wer_counts("Don't stop, now.", "dont STOP now"),
            (0, 3),
            "case and punctuation"
        );
        assert_eq!(wer_counts("", "a b"), (2, 0), "no reference words");
        assert_eq!(wer_counts("a b", ""), (2, 2), "nothing heard");
    }

    /// Decision 105: the p90 ceiling is 1.5 s at 15 words or fewer, 4.0 s at 40 or more, a straight line
    /// between.
    #[test]
    fn the_ceiling_is_a_straight_line_from_1_5_to_4_seconds() {
        assert_eq!(ceiling_ms(0), 1500.0);
        assert_eq!(ceiling_ms(15), 1500.0);
        assert_eq!(ceiling_ms(40), 4000.0);
        assert_eq!(ceiling_ms(100), 4000.0);
        assert_eq!(
            ceiling_ms(27),
            1500.0 + 12.0 / 25.0 * 2500.0,
            "a line between"
        );
        assert!((ceiling_ms(28) - 2800.0).abs() < 1e-9);
    }

    /// Decision 105's gate: per length band the p90 of the time over its ceiling at most 1, the
    /// median at most 2/3; one run over its ceiling is reported, and fails only if it repeats.
    #[test]
    fn the_length_gate_judges_p90_median_and_repeated_overruns() {
        // Ten short lines at 0.9 s (ceiling 1.5 s): median 0.6 of it, p90 0.6.
        // Every band has data: 10 short lines at 0.9 s, 10 of 25 words at 1.2 s (ceiling 2.5 s), 10 of 55 at 2.0 s.
        let mut fine: Vec<(f64, usize)> = (0..10).map(|_| (900.0, 10)).collect();
        fine.extend((0..10).map(|_| (1200.0, 25)));
        fine.extend((0..10).map(|_| (2000.0, 55)));
        assert!(length_gate(&fine).1);
        // Median over 2/3 of the ceiling (1.2 s of 1.5 s) fails though p90 is inside it.
        let mut slow_median = fine.clone();
        slow_median.iter_mut().take(10).for_each(|r| r.0 = 1200.0);
        assert!(!length_gate(&slow_median).1);
        // Nine at 0.9 s and one at 1.6 s: one run over its ceiling is reported, p90 still inside it.
        let mut one = fine.clone();
        one[0].0 = 1600.0;
        let (bands, pass) = length_gate(&one);
        assert!(pass, "{bands:?}");
        assert_eq!(bands[0]["over_ceiling"], 1);
        assert_eq!(bands[0]["slowest_ms"], 1600.0);
        // Two over their ceilings is a repeat.
        let mut two = one.clone();
        two[1].0 = 1700.0;
        assert!(!length_gate(&two).1);
        // A 55-word paragraph at 2.6 s against 4.0 s, and a 5-word line at 0.4 s: both inside.
        let all_bands = |long: f64| [(400.0, 5), (1200.0, 25), (long, 55)];
        assert!(length_gate(&all_bands(2600.0)).1);
        // The same paragraph at 4.5 s fails.
        assert!(!length_gate(&all_bands(4500.0)).1);
        // A band with no run is no data, and fails: a gate run with only short clips never passes.
        let (bands, pass) = length_gate(&[(400.0, 5)]);
        assert!(!pass, "{bands:?}");
        assert_eq!(bands.len(), 3);
        assert_eq!(bands[1]["no_data"], true);
    }

    #[test]
    fn the_references_and_the_length_gate_parse() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let o = parse(args(
            "--start-server --refs-dir refs --accuracy-budget --short a.wav",
        ))
        .unwrap();
        assert!(o.accuracy);
        assert_eq!(o.refs_dir.as_deref(), Some(Path::new("refs")));
        let o = parse(args("--start-server --short a.wav")).unwrap();
        assert!(!o.accuracy && o.refs_dir.is_none());
    }
    /// Window A's CPU and memory numbers: the process's own CPU time rises with work, and the peak
    /// working set is a real size.
    #[cfg(windows)]
    #[test]
    fn the_process_cpu_and_peak_memory_are_measured() {
        let before = process_cpu_secs();
        let until = Instant::now() + Duration::from_millis(80);
        let mut x = 0u64;
        while Instant::now() < until {
            x = x.wrapping_add(1);
            std::hint::black_box(x);
        }
        let spent = process_cpu_secs() - before;
        assert!(
            spent > 0.02 && spent < 5.0,
            "{spent} s of CPU for an 80 ms spin"
        );
        let mb = peak_working_set_mb();
        assert!(mb > 1.0 && mb < 100_000.0, "{mb} MiB");
    }

    /// VB: Gate 6's 6.5 GB counts the llama-server with this process, so a process's peak working set is
    /// read by pid (here our own, which must match; a pid that doesn't exist reads as nothing).
    #[cfg(windows)]
    #[test]
    fn another_processs_peak_working_set_is_read_by_pid() {
        let (mine, by_pid) = (
            peak_working_set_mb(),
            peak_working_set_mb_of(std::process::id()).unwrap(),
        );
        assert!(
            by_pid > 1.0 && (by_pid - mine).abs() < mine * 0.5 + 50.0,
            "{by_pid} vs {mine}"
        );
        assert_eq!(peak_working_set_mb_of(u32::MAX), None);
    }

    #[test]
    fn the_predecode_flag_parses() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let one = |s: &str| parse(args(s)).unwrap().predecode;
        assert_eq!(
            one("--start-server --short a.wav"),
            final_pass::Predecode::AtEnter
        );
        assert_eq!(
            one("--start-server --predecode every --short a.wav"),
            final_pass::Predecode::EveryFinal
        );
        assert_eq!(
            one("--start-server --predecode enter --short a.wav"),
            final_pass::Predecode::AtEnter
        );
        assert_eq!(
            one("--start-server --predecode pause --short a.wav"),
            final_pass::Predecode::Pauses
        );
        assert!(parse(args("--start-server --predecode never --short a.wav")).is_err());
    }

    #[test]
    fn the_percentile_is_the_nearest_rank() {
        let v = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&v, 0.5), 3.0);
        assert_eq!(percentile(&v, 0.9), 5.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
    }

    #[test]
    fn changes_counts_what_the_light_edit_did() {
        let c = changes(
            "so we met on june 4 um at nine",
            "So we met on June 4 at nine.",
        );
        assert_eq!(
            c,
            Changes {
                same: 5,
                format_only: 3,
                sub: 0,
                del: 1,
                ins: 0
            }
        );
        let c = changes("one two three", "one 2 three four");
        assert_eq!((c.same, c.sub, c.del, c.ins), (2, 1, 0, 1));
        assert_eq!(changes("", "").same, 0);
        assert_eq!(changes("a b", "").del, 2);
        assert_eq!(digit_words("it was 4 or 5.5 maybe"), 2);
    }

    #[test]
    fn force_model_parses() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(
            !parse(args("--start-server --short a.wav"))
                .unwrap()
                .force_model
        );
        assert!(
            parse(args("--start-server --force-model --short a.wav"))
                .unwrap()
                .force_model
        );
    }

    #[test]
    fn the_clean_references_and_the_dump_parse() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let o = parse(args(
            "--start-server --clean-refs-dir clean --dump-texts t.json --short a.wav",
        ))
        .unwrap();
        assert_eq!(o.clean_refs_dir, Some(PathBuf::from("clean")));
        assert_eq!(o.dump_texts, Some(PathBuf::from("t.json")));
        let o = parse(args("--start-server --short a.wav")).unwrap();
        assert!(o.clean_refs_dir.is_none() && o.dump_texts.is_none());
    }

    #[test]
    fn only_a_clip_with_a_reference_is_dumped() {
        let runs = [(Some("pass words"), "inserted words")];
        assert!(dump_entry("free.wav", None, None, &runs).is_none());
        let e = dump_entry("p01.wav", Some("the script"), None, &runs).unwrap();
        assert_eq!(e["clip"], "p01.wav");
        assert_eq!(e["runs"][0]["inserted"], "inserted words");
    }

    #[test]
    fn gate_6_is_6_5_gb() {
        assert_eq!(GATE_6_MB, 6656.0);
        // The measured spread with the pass loaded (5.85 to 6.11 GB) is inside it.
        let top = std::hint::black_box(6.11);
        assert!(top * 1024.0 < GATE_6_MB);
    }
}
