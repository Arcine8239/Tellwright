//! The final pass (decision 78 h): Parakeet decodes the dictation's own audio again, in windows cut
//! at the VAD's pauses, and each window is decoded in the background at the pause that closes or
//! extends it. At Enter usually nothing is left to decode, and the dictation's text is Parakeet's
//! rather than the live stream's.
//!
//! Which windows (each segment, the whole dictation, or long windows of at least S seconds) and
//! which Parakeet (v3, shared with meetings, or v2) are the planner's pick after t10 step 2, so both
//! are settings here. The windowing is the Operator's `asr-decode` harness's (t10 §7b), kept
//! identical so the eval measures what the app runs.
//!
//! - [`FinalPass`]: one worker thread holding the model, loaded with work mode and shared by every
//!   dictation. Queued decodes run oldest first; an older extent of a window is dropped when a newer
//!   one waits behind it, and a closed dictation's decodes are dropped unrun.
//! - [`PreDecoder`]: one dictation. Each Final queues the windows it closes or extends; at Enter,
//!   [`PreDecoder::text`] waits (up to a budget) for the newest extent of every window.
//! - [`Audio`]: the dictation's audio as the streamer was fed it, on the streamer's sample clock, so
//!   a Final's `start_ms`/`end_ms` cut it exactly (see `Streamer::record`).

use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// 16 kHz mono, as the streamer takes it.
pub const RATE: u64 = 16_000;
/// Audio kept around a segment window (the VAD's edges are approximate).
const PAD_BEFORE_MS: u64 = 300;
const PAD_AFTER_MS: u64 = 300;
/// A long or whole window starts at most this long before its first segment (decision 58 addendum:
/// contiguous cut, 2 s lookback cap), so short openers the VAD missed are kept.
const LOOKBACK_MS: u64 = 2_000;
/// The most audio one dictation records (5 minutes, about 19 MB). Past it the pass gives up for that
/// dictation and the live text stands.
pub const MAX_AUDIO_MS: u64 = 5 * 60 * 1000;
/// The most one dictation records when live words are off (20 minutes, about 77 MB): there is no
/// live text to stand in for the pass, so a long dictation is transcribed whatever its length.
pub const LONG_AUDIO_MS: u64 = 20 * 60 * 1000;
/// The longest recording the whole-clip pass decodes (window A, CoS ruling 3, VB TC-L4): v2 decodes
/// 0.047 to 0.060 s per second of audio on 4 threads and slower the longer the clip (22.6 s took
/// 1.05 s, 28.8 s 1.54 s, 79.2 s 4.78 s), and the time left for it at Enter is the 4.0 s ceiling
/// less the light edit's 1.55 s, 2.45 s. 40 s would take 2.1 to 2.4 s of that, with no margin; 32 s
/// takes about 1.7 s. Past this the pass is never started, so Enter doesn't wait for a decode that
/// cannot finish, and the live words stand (the long windows are the way for a dictation this long).
pub const WHOLE_MAX_MS: u64 = 32_000;

/// What the final pass decodes at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// Each VAD segment, with 300 ms pads.
    Segment,
    /// The whole dictation, decoded again at every pause.
    Whole,
    /// Segments gathered until the window spans at least this many ms, closed at the end of that
    /// segment (the next pause); the open tail is decoded again at every pause.
    Long(u64),
}

impl Window {
    /// The Parakeet this window decodes with unless a setting says otherwise (decision 94: the model
    /// follows the rung). The whole dictation is v2's (3.5 points better on whole clips); windows
    /// stay on v3, shared with Meetings (v2 is level or worse there).
    pub fn default_model(self) -> &'static str {
        match self {
            Window::Whole => "v2",
            Window::Segment | Window::Long(_) => "v3",
        }
    }

    /// `segment`, `whole` or `long:<seconds>`, as the eval's `--final-window` takes it.
    pub fn parse(s: &str) -> anyhow::Result<Window> {
        Ok(match s.trim() {
            "segment" => Window::Segment,
            "whole" => Window::Whole,
            other => {
                let secs: u64 = other
                    .strip_prefix("long:")
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| {
                        anyhow::anyhow!("a final-pass window is segment, whole or long:<seconds>")
                    })?;
                Window::Long(secs * 1000)
            }
        })
    }
}

/// A pass window with fewer words than this share of its live words keeps the live words (CoS
/// ruling on VB FP-L1): a catastrophic drop is a glitch, not filler or repeat removal.
pub const PASS_MIN_PERCENT: usize = 40;

/// Whether a window's live words stand instead of the pass's: the pass heard far fewer words than
/// the live stream (`PASS_MIN_PERCENT`), nothing at all included. Counts only, in whole numbers so
/// the edge is exact (8 of 20 is 40%: the pass's words stand).
pub fn keeps_live(pass_words: usize, live_words: usize) -> bool {
    pass_words * 100 < live_words * PASS_MIN_PERCENT
}

/// One Final's extent, in ms on the streamer's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// The windows over the spans, as index ranges `(first, end)`.
pub fn windows(spans: &[Span], w: Window) -> Vec<(usize, usize)> {
    match w {
        Window::Segment => (0..spans.len()).map(|i| (i, i + 1)).collect(),
        Window::Whole if spans.is_empty() => Vec::new(),
        Window::Whole => vec![(0, spans.len())],
        Window::Long(min_ms) => {
            let (mut out, mut start) = (Vec::new(), 0);
            for (i, s) in spans.iter().enumerate() {
                if s.end_ms.saturating_sub(spans[start].start_ms) >= min_ms {
                    out.push((start, i + 1));
                    start = i + 1;
                }
            }
            if start < spans.len() {
                out.push((start, spans.len()));
            }
            out
        }
    }
}

/// Window `k`'s audio, in ms. A segment window keeps the 300 ms pads. A whole or long window is cut
/// contiguously: from the previous window's end (at most `LOOKBACK_MS` before its first segment) to
/// its last segment's end plus the pad, never into the next window's first segment.
pub fn cut(spans: &[Span], wins: &[(usize, usize)], k: usize, w: Window) -> (u64, u64) {
    let (first, end) = wins[k];
    let (start_ms, end_ms) = (spans[first].start_ms, spans[end - 1].end_ms);
    if w == Window::Segment {
        return (
            start_ms.saturating_sub(PAD_BEFORE_MS),
            end_ms + PAD_AFTER_MS,
        );
    }
    let prev_end = if k == 0 {
        0
    } else {
        cut(spans, wins, k - 1, w).1
    };
    let a = prev_end.max(start_ms.saturating_sub(LOOKBACK_MS));
    let next = wins.get(k + 1).map(|&(n, _)| spans[n].start_ms);
    let b = (end_ms + PAD_AFTER_MS).min(next.unwrap_or(u64::MAX));
    (a, b)
}

/// The dictation's audio, from the streamer's sample `from` on.
#[derive(Debug)]
pub struct Audio {
    from: u64,
    samples: Vec<f32>,
    /// More than `max_ms` was fed: the rest wasn't kept.
    full: bool,
    max_ms: u64,
}

impl Default for Audio {
    fn default() -> Audio {
        Audio::starting_at(0)
    }
}

impl Audio {
    /// An empty recording starting at the streamer's sample `from`.
    pub fn starting_at(from: u64) -> Audio {
        Audio {
            from,
            samples: Vec::new(),
            full: false,
            max_ms: MAX_AUDIO_MS,
        }
    }

    /// A recording for a dictation with no live words, from the streamer's start: it keeps
    /// `LONG_AUDIO_MS`.
    pub fn long() -> Audio {
        Audio::long_from(0)
    }

    /// As `long`, from the streamer's sample `from`.
    pub fn long_from(from: u64) -> Audio {
        Audio {
            max_ms: LONG_AUDIO_MS,
            ..Audio::starting_at(from)
        }
    }

    /// Everything recorded.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Appends what the streamer was just fed.
    pub fn extend(&mut self, pcm: &[f32]) {
        let cap = (self.max_ms * RATE / 1000) as usize;
        let room = cap.saturating_sub(self.samples.len());
        if pcm.len() > room {
            self.full = true;
        }
        self.samples.extend_from_slice(&pcm[..pcm.len().min(room)]);
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    /// How much audio was recorded, in ms.
    pub fn len_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / RATE
    }

    /// The end of what was recorded, in ms on the streamer's clock.
    pub fn end_ms(&self) -> u64 {
        (self.from + self.samples.len() as u64) * 1000 / RATE
    }

    /// The samples between two times on the streamer's clock, clamped to what was recorded.
    pub fn slice(&self, a_ms: u64, b_ms: u64) -> Vec<f32> {
        let index = |ms: u64| {
            ((ms * RATE / 1000).saturating_sub(self.from) as usize).min(self.samples.len())
        };
        let (a, b) = (index(a_ms), index(b_ms));
        self.samples[a..b.max(a)].to_vec()
    }
}

/// Decodes one window's audio to text: Parakeet in the app, a fake in the tests.
pub trait Decode: Send {
    fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String>;

    /// As `decode`, giving up soon after `closed` turns true (the dictation ended without waiting
    /// for it). A decoder on this PC just finishes.
    fn decode_until(&mut self, pcm: &[f32], closed: &AtomicBool) -> anyhow::Result<String> {
        let _ = closed;
        self.decode(pcm)
    }
}

/// Decodes a long recording a breath at a time (at most `PIECE_MS`), for a model that takes only
/// short clips: how the built-in Parakeet runs when live words are off and any length must work.
pub struct InPieces(pub Box<dyn Decode>);

/// The longest clip Parakeet was measured on.
const PIECE_MS: u64 = WHOLE_MAX_MS;

impl Decode for InPieces {
    fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
        self.decode_until(pcm, &AtomicBool::new(false))
    }

    fn decode_until(&mut self, pcm: &[f32], closed: &AtomicBool) -> anyhow::Result<String> {
        use super::pieces::{chunks, samples, speech, Range};
        let max = samples(PIECE_MS);
        let cuts = if pcm.len() <= max {
            vec![Range {
                start: 0,
                end: pcm.len(),
            }]
        } else {
            chunks(pcm, &speech(pcm, PAUSE_MS), max, samples(LOOKBACK_MS))
        };
        let mut out = Vec::new();
        for c in cuts {
            anyhow::ensure!(!closed.load(Ordering::SeqCst), "the dictation closed");
            let text = self.0.decode_until(&pcm[c.start..c.end], closed)?;
            if !text.trim().is_empty() {
                out.push(text.trim().to_string());
            }
        }
        Ok(out.join(" "))
    }
}

/// When the pass decodes (decision 105's CPU line, measured in window A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Predecode {
    /// At every Final, as decision 78 h built it: a window is ready when Enter comes, at the cost of
    /// decoding the growing clip again and again while the user speaks.
    EveryFinal,
    /// Only after a Final the user paused for at least `PAUSE_MS` after (the recording already holds that
    /// much silence after it), and at Enter.
    Pauses,
    /// Only at Enter: nothing decodes while the user speaks (decision 105's CPU line, and the default
    /// until window A measures the others; an unreadable setting falls to it too).
    #[default]
    AtEnter,
}

/// A pause this long (ms) after a Final counts for `Predecode::Pauses`.
pub const PAUSE_MS: u64 = 700;

impl Predecode {
    /// `every`, `pause` or `enter`, as the setting and the replay's flag name them.
    pub fn parse(s: &str) -> anyhow::Result<Predecode> {
        Ok(match s.trim() {
            "every" => Predecode::EveryFinal,
            "pause" => Predecode::Pauses,
            "enter" => Predecode::AtEnter,
            _ => anyhow::bail!("the pass decodes every, pause or enter"),
        })
    }
}

/// A window of one dictation: its group (windows never span a barrier) and Final index range.
type Key = (usize, usize, usize);

/// What one dictation's decodes produced.
#[derive(Default)]
struct Results {
    state: Mutex<Done>,
    ready: Condvar,
}

#[derive(Default)]
struct Done {
    text: HashMap<Key, String>,
    failed: Option<String>,
}

struct Job {
    key: Key,
    pcm: Vec<f32>,
    results: Arc<Results>,
    /// Set when the dictation closes: its queued decodes are dropped.
    closed: Arc<AtomicBool>,
}

/// The final-pass worker: one model on one thread, shared by every dictation.
pub struct FinalPass {
    jobs: Sender<Job>,
    window: Window,
    predecode: Predecode,
    /// The longest recording a whole-clip pass starts on.
    whole_max_ms: u64,
    /// No Finals come (live words are off): the whole recording is one window at Enter.
    no_finals: bool,
    /// See `tells`.
    tells: bool,
}

impl FinalPass {
    /// Starts the worker with a loaded decoder (`Parakeet::load` in the app). Dropping the
    /// `FinalPass` and every `PreDecoder` stops it.
    pub fn start(decoder: Box<dyn Decode>, window: Window) -> anyhow::Result<FinalPass> {
        FinalPass::start_loading(move || Ok(decoder), window)
    }

    /// As `start`, with a decoder that loads on the worker: a dictation can begin before it is up,
    /// and its decode waits for the load. If the load fails, every decode fails with its reason.
    pub fn start_loading(
        load: impl FnOnce() -> anyhow::Result<Box<dyn Decode>> + Send + 'static,
        window: Window,
    ) -> anyhow::Result<FinalPass> {
        let (jobs, queue) = crossbeam_channel::unbounded::<Job>();
        std::thread::Builder::new()
            .name("whisper-final-pass".into())
            .spawn(move || {
                let decoder = load().unwrap_or_else(|e| Box::new(NotLoaded(format!("{e:#}"))));
                run(decoder, queue)
            })?;
        Ok(FinalPass {
            jobs,
            window,
            predecode: Predecode::default(),
            whole_max_ms: WHOLE_MAX_MS,
            no_finals: false,
            tells: false,
        })
    }

    /// The decoder is a transcription address the user chose. Its time doesn't grow with the
    /// recording as this PC's Parakeet's does, so a whole-clip pass takes any length, and nothing
    /// is sent before Enter (each request costs). Its failures are told.
    pub fn at_an_address(mut self) -> FinalPass {
        self.whole_max_ms = u64::MAX;
        self.predecode = Predecode::AtEnter;
        self.tells = true;
        self
    }

    /// Whether a failed pass is told to the user rather than only logged: it runs where the user
    /// chose, or nothing else can give the words.
    pub fn tells(&self) -> bool {
        self.tells
    }

    /// Live words are off: no Final ever comes, so at Enter the whole recording is the one window,
    /// of any length, and nothing decodes before it.
    pub fn without_finals(mut self) -> FinalPass {
        self.no_finals = true;
        self.window = Window::Whole;
        self.predecode = Predecode::AtEnter;
        self.whole_max_ms = u64::MAX;
        self.tells = true;
        self
    }

    /// A new dictation over a recording already made (`without_finals`' way, whatever this pass
    /// does for live takes).
    pub fn begin_recorded(&self) -> PreDecoder {
        let mut take = self.begin();
        take.window = Window::Whole;
        take.no_finals = true;
        take
    }

    /// When this pass's dictations decode (`Predecode`).
    pub fn with_predecode(mut self, predecode: Predecode) -> FinalPass {
        self.predecode = predecode;
        self
    }

    pub fn window(&self) -> Window {
        self.window
    }

    /// A new dictation.
    pub fn begin(&self) -> PreDecoder {
        PreDecoder {
            window: self.window,
            jobs: self.jobs.clone(),
            groups: vec![Group::default()],
            sent: Vec::new(),
            results: Arc::new(Results::default()),
            closed: Arc::new(AtomicBool::new(false)),
            taken: 0,
            predecode: self.predecode,
            trailing: Vec::new(),
            whole_max_ms: self.whole_max_ms,
            no_finals: self.no_finals,
        }
    }
}

/// Stands in for a decoder that didn't load.
struct NotLoaded(String);

impl Decode for NotLoaded {
    fn decode(&mut self, _: &[f32]) -> anyhow::Result<String> {
        anyhow::bail!("{}", self.0)
    }
}

/// The worker: takes what is queued, keeps the newest extent of each window, decodes oldest first.
fn run(mut decoder: Box<dyn Decode>, queue: Receiver<Job>) {
    while let Ok(job) = queue.recv() {
        let mut batch = vec![job];
        batch.extend(queue.try_iter());
        for job in latest(batch) {
            if job.closed.load(Ordering::SeqCst) {
                continue;
            }
            let r = decoder.decode_until(&job.pcm, &job.closed);
            let mut done = job.results.state.lock().unwrap_or_else(|p| p.into_inner());
            match r {
                Ok(text) => {
                    done.text.insert(job.key, text);
                }
                Err(e) => done.failed = Some(format!("{e:#}")),
            }
            job.results.ready.notify_all();
        }
    }
}

/// The jobs worth running: an older extent is dropped when a newer one of the same window (same
/// dictation, group and first Final) waits behind it.
fn latest(batch: Vec<Job>) -> Vec<Job> {
    let newer = |i: usize, j: &Job| {
        batch[i + 1..].iter().any(|n| {
            Arc::ptr_eq(&n.results, &j.results) && (n.key.0, n.key.1) == (j.key.0, j.key.1)
        })
    };
    let keep: Vec<bool> = batch
        .iter()
        .enumerate()
        .map(|(i, j)| !newer(i, j))
        .collect();
    batch
        .into_iter()
        .zip(keep)
        .filter_map(|(j, k)| k.then_some(j))
        .collect()
}

/// Finals between two barriers: windows are cut within a group, never across.
#[derive(Default)]
struct Group {
    /// No window of this group reaches back before this (ms on the streamer's clock).
    from_ms: u64,
    spans: Vec<Span>,
}

/// One dictation's final pass.
pub struct PreDecoder {
    window: Window,
    jobs: Sender<Job>,
    groups: Vec<Group>,
    sent: Vec<Key>,
    results: Arc<Results>,
    closed: Arc<AtomicBool>,
    /// How many closed windows `take_closed` has handed over.
    taken: usize,
    predecode: Predecode,
    /// For each Final: how much silence the recording already held after it when it arrived (ms),
    /// what `Predecode::Pauses`' `PAUSE_MS` is checked against (VB PM-L3).
    trailing: Vec<u64>,
    whole_max_ms: u64,
    no_finals: bool,
}

impl PreDecoder {
    /// A dictation Final closed at a pause: queues the windows it closes or extends, cut from
    /// `audio` (which must already hold the Final's audio and its pad, as it does when the Final
    /// arrives: the VAD has seen the pause after it).
    pub fn on_final(&mut self, span: Span, audio: &Audio) {
        if audio.is_full() {
            return self.give_up("the dictation is longer than the final pass keeps");
        }
        if self.too_long_for_whole(audio) {
            return self.give_up("the dictation is longer than the whole-clip pass can finish");
        }
        let g = self.groups.len() - 1;
        self.groups[g].spans.push(span);
        let silence = audio.end_ms().saturating_sub(span.end_ms);
        self.trailing.push(silence);
        let decode_now = match self.predecode {
            Predecode::EveryFinal => true,
            Predecode::Pauses => silence >= PAUSE_MS,
            Predecode::AtEnter => false,
        };
        if decode_now {
            self.queue_group(g, audio);
        }
    }

    /// For each Final given so far: the silence (ms) the recording held after it when it arrived. It
    /// is the endpoint rule's own trailing silence, which `PAUSE_MS` is checked against.
    pub fn trailing_at_finals(&self) -> &[u64] {
        &self.trailing
    }

    /// Enter: every window not queued yet is queued now (with ``EveryFinal`` there is none), so the
    /// answer is on its way before the wait starts. ``audio`` is the dictation's recording.
    pub fn at_enter(&mut self, audio: &Audio) {
        if self.no_finals {
            return self.whole_recording(audio);
        }
        if audio.is_full() {
            return self.give_up("the dictation is longer than the final pass keeps");
        }
        if self.too_long_for_whole(audio) {
            return self.give_up("the dictation is longer than the whole-clip pass can finish");
        }
        for g in 0..self.groups.len() {
            self.queue_group(g, audio);
        }
    }

    /// Live words are off: the whole recording is the one window. A recording with no sound in it is
    /// never decoded (a model makes words up for silence): it answers with no words.
    fn whole_recording(&mut self, audio: &Audio) {
        // Kept from before (a second Enter): already on its way.
        if !self.sent.is_empty() {
            return;
        }
        let key = (0, 0, 1);
        self.groups = vec![Group {
            from_ms: 0,
            spans: vec![Span {
                start_ms: audio.end_ms().saturating_sub(audio.len_ms()),
                end_ms: audio.end_ms(),
            }],
        }];
        self.sent.push(key);
        if super::pieces::speech(audio.samples(), PAUSE_MS).is_empty() {
            let mut done = self.results.state.lock().unwrap_or_else(|p| p.into_inner());
            done.text.insert(key, String::new());
            self.results.ready.notify_all();
            return;
        }
        let job = Job {
            key,
            pcm: audio.samples().to_vec(),
            results: self.results.clone(),
            closed: self.closed.clone(),
        };
        if self.jobs.send(job).is_err() {
            self.give_up("the final pass has stopped");
        }
    }

    /// Whether everything decoded to nothing: no one spoke, which is not a failure.
    pub fn heard_nothing(&self) -> bool {
        let done = self.results.state.lock().unwrap_or_else(|p| p.into_inner());
        let keys = self.keys();
        done.failed.is_none()
            && !keys.is_empty()
            && keys
                .iter()
                .all(|k| done.text.get(k).is_some_and(|t| t.trim().is_empty()))
    }

    /// Set to true, it ends this dictation's decodes and any wait for them.
    pub fn closer(&self) -> Arc<AtomicBool> {
        self.closed.clone()
    }

    /// Whether this is a whole-clip pass and the recording is past `WHOLE_MAX_MS`: its decode could
    /// not finish in the time Enter has, so it is never started.
    fn too_long_for_whole(&self, audio: &Audio) -> bool {
        self.window == Window::Whole && audio.len_ms() > self.whole_max_ms
    }

    /// Queues the group's windows that were not queued yet, cut from ``audio``.
    fn queue_group(&mut self, g: usize, audio: &Audio) {
        let wins = windows(&self.groups[g].spans, self.window);
        for (k, &(first, end)) in wins.iter().enumerate() {
            let key = (g, first, end);
            if self.sent.contains(&key) {
                continue;
            }
            self.sent.push(key);
            let group = &self.groups[g];
            let (a, b) = cut(&group.spans, &wins, k, self.window);
            let job = Job {
                key,
                pcm: audio.slice(a.max(group.from_ms), b),
                results: self.results.clone(),
                closed: self.closed.clone(),
            };
            if self.jobs.send(job).is_err() {
                return self.give_up("the final pass has stopped");
            }
        }
    }

    /// Audio before `at_ms` (a "hey whisper" context, say) never goes into a later window, and no
    /// window spans it.
    pub fn barrier(&mut self, at_ms: u64) {
        self.groups.push(Group {
            from_ms: at_ms,
            spans: Vec::new(),
        });
    }

    /// Every window so far, in order (across groups).
    fn keys(&self) -> Vec<Key> {
        self.groups
            .iter()
            .enumerate()
            .flat_map(|(g, group)| {
                windows(&group.spans, self.window)
                    .into_iter()
                    .map(move |(first, end)| (g, first, end))
            })
            .collect()
    }

    /// Whether windows close before Enter (long or segment windows), so their text can feed the
    /// light edit's steps while the user talks (decision 86 Q1). The whole dictation never closes.
    pub fn windowed(&self) -> bool {
        self.window != Window::Whole
    }

    /// The closed windows' texts decoded since the last call, in order, each once (decision 86 Q1:
    /// they feed the light edit's steps). A window is closed once a later one exists, so its extent
    /// never changes; this stops at the first closed window not decoded yet, keeping the order.
    pub fn take_closed(&mut self) -> Vec<String> {
        if !self.windowed() {
            return Vec::new();
        }
        let keys = self.keys();
        let closed = keys.len().saturating_sub(1);
        let done = self.results.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        while self.taken < closed {
            match done.text.get(&keys[self.taken]) {
                Some(t) => {
                    out.push(t.trim().to_string());
                    self.taken += 1;
                }
                None => break,
            }
        }
        out
    }

    /// How many Finals (from the first, in order) the closed windows handed over so far cover: the
    /// live words from there on are what a late pass leaves to the live text (fix (c)).
    pub fn taken_until(&self) -> usize {
        let keys = self.keys();
        let Some(&(g, _, end)) = self.taken.checked_sub(1).and_then(|i| keys.get(i)) else {
            return 0;
        };
        let before: usize = self.groups[..g].iter().map(|grp| grp.spans.len()).sum();
        before + end
    }

    /// Per window so far, in order (as `parts` and `take_closed` give them): how many Finals, from
    /// the first, it and the windows before it cover. Window `k` covers the Finals from
    /// `ends[k - 1]` (0 for the first) to `ends[k]`, so an empty window can fall back to its own
    /// live words (VB FP-L1).
    pub fn window_ends(&self) -> Vec<usize> {
        let mut before = vec![0; self.groups.len()];
        for g in 1..self.groups.len() {
            before[g] = before[g - 1] + self.groups[g - 1].spans.len();
        }
        self.keys()
            .into_iter()
            .map(|(g, _, end)| before[g] + end)
            .collect()
    }

    /// At Enter: the dictation's text from the newest extent of every window, waiting at most
    /// `budget` for decodes still running. None when it isn't ready in time, a decode failed, or no
    /// Final was passed: the caller keeps the live text.
    pub fn text(&self, budget: Duration) -> Option<String> {
        let parts = self.parts(budget)?;
        let parts: Vec<&str> = parts
            .iter()
            .map(|p| p.as_str())
            .filter(|p| !p.is_empty())
            .collect();
        Some(parts.join(" "))
    }

    /// As `text`, window by window in order (empty windows included, so the indices match
    /// `take_closed`'s). None, as for `text`, also when every window decoded to nothing (VB M1).
    pub fn parts(&self, budget: Duration) -> Option<Vec<String>> {
        let needed = self.keys();
        if needed.is_empty() {
            return None;
        }
        let until = Instant::now() + budget;
        let mut done = self.results.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if done.failed.is_some() {
                return None;
            }
            if needed.iter().all(|k| done.text.contains_key(k)) {
                let parts: Vec<String> = needed
                    .iter()
                    .map(|k| done.text[k].trim().to_string())
                    .collect();
                // Nothing decoded (noise, a model glitch): the live words stand, never an empty text
                // (VB M1).
                return parts.iter().any(|p| !p.is_empty()).then_some(parts);
            }
            if self.closed.load(Ordering::SeqCst) {
                return None;
            }
            // In slices, so a wait that was closed meanwhile (`closer`) ends soon.
            let left = until
                .checked_duration_since(Instant::now())?
                .min(Duration::from_millis(100));
            done = self
                .results
                .ready
                .wait_timeout(done, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Why the pass gave up on this dictation, if it did (logged by the caller; never the words).
    pub fn failed(&self) -> Option<String> {
        self.results
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .failed
            .clone()
    }

    fn give_up(&mut self, why: &str) {
        self.closed.store(true, Ordering::SeqCst);
        let mut done = self.results.state.lock().unwrap_or_else(|p| p.into_inner());
        done.failed.get_or_insert_with(|| why.to_string());
        self.results.ready.notify_all();
    }
}

impl Drop for PreDecoder {
    /// The dictation closed: its queued decodes are dropped unrun.
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// The final pass's Parakeet folder under the models folder: `v3` (on disk since t7, shared with
/// Meetings) or `v2` (English only).
pub fn parakeet_dir(model: &str) -> String {
    format!("parakeet-tdt-0.6b-{model}-int8/sherpa-onnx-nemo-parakeet-tdt-0.6b-{model}-int8")
}

/// The final pass Parakeet's files in `parakeet_dir(model)`: encoder, decoder, joiner, tokens.
pub const PARAKEET_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];

/// Every file the final pass's Parakeet `model` loads from `models`, at the path
/// `parakeet::Parakeet::load` opens it. The models page checks these, so the check and the engine
/// can't drift apart (d165).
pub fn model_files(models: &std::path::Path, model: &str) -> Vec<std::path::PathBuf> {
    let dir = models.join(parakeet_dir(model));
    PARAKEET_FILES.iter().map(|f| dir.join(f)).collect()
}

/// Where the Parakeet's generated BPE vocabulary goes, under the data folder (its package ships
/// none; `hotwords::ensure_bpe_vocab_of` writes it from tokens.txt, as for Nemotron).
pub fn parakeet_vocab_file(model: &str) -> String {
    format!("asr/parakeet-{model}-bpe.vocab")
}

/// How the pass's Parakeet decodes.
#[derive(Debug, Clone, PartialEq)]
pub struct ParakeetConfig {
    /// `v3` or `v2`.
    pub model: String,
    pub threads: i32,
    /// 0: greedy. n > 0: modified beam search with n active paths.
    pub beam: i32,
    /// Beam search on TDT drops speech without it (sherpa-onnx PR #4084).
    pub length_reward: f32,
    /// The user's words, boosted per stream (beam search only), with the vocabulary to encode them.
    pub hotwords: Vec<String>,
    pub hotwords_score: f32,
    pub bpe_vocab: Option<std::path::PathBuf>,
}

impl ParakeetConfig {
    /// The rung the planner picked from t10 step 2 (RT-L8-pre: 17.4% WER, T1 -30%, Gate S passed):
    /// beam 4 with the user's words as hotwords at 2.0, length reward 0.5, 4 threads. Without
    /// hotwords (no words, or no vocabulary) it still decodes with beam 4, as measured otherwise.
    pub fn measured(
        model: &str,
        hotwords: Vec<String>,
        bpe_vocab: Option<std::path::PathBuf>,
    ) -> ParakeetConfig {
        let hotwords = if bpe_vocab.is_some() {
            hotwords
        } else {
            Vec::new()
        };
        ParakeetConfig {
            model: model.to_string(),
            threads: 4,
            beam: 4,
            length_reward: 0.5,
            hotwords,
            hotwords_score: crate::speech::hotwords::SCORE,
            bpe_vocab,
        }
    }
}

/// Parakeet TDT 0.6B int8 as the final pass's decoder.
#[cfg(feature = "sherpa")]
pub mod parakeet {
    use super::{parakeet_dir, Decode, ParakeetConfig, PARAKEET_FILES, RATE};
    use crate::models::{load_sherpa, Sherpa};
    use anyhow::{anyhow, ensure};
    use sherpa_onnx::{
        OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
        OfflineTransducerModelConfig,
    };
    use std::path::Path;

    pub struct Parakeet {
        /// The libraries were loaded by full path before any sherpa-onnx call.
        _libs: Sherpa,
        recognizer: OfflineRecognizer,
        /// The hotwords as sherpa-onnx takes them ("/"-separated), empty for none.
        hotwords: String,
        beam: bool,
        length_reward: f32,
    }

    impl Parakeet {
        /// Loads the configured model and decoding.
        pub fn load(models: &Path, c: &ParakeetConfig) -> anyhow::Result<Parakeet> {
            ensure!(
                matches!(c.model.as_str(), "v3" | "v2"),
                "the final pass's Parakeet is v3 or v2, not {:?}",
                c.model
            );
            let libs = load_sherpa(models)?;
            let dir = models.join(parakeet_dir(&c.model));
            let file = |name: &str| -> anyhow::Result<Option<String>> {
                let p = dir.join(name);
                ensure!(p.is_file(), "Parakeet file missing: {}", p.display());
                Ok(Some(p.to_string_lossy().into_owned()))
            };
            let [encoder, decoder, joiner, tokens] = PARAKEET_FILES;
            let mut config = OfflineRecognizerConfig {
                model_config: OfflineModelConfig {
                    transducer: OfflineTransducerModelConfig {
                        encoder: file(encoder)?,
                        decoder: file(decoder)?,
                        joiner: file(joiner)?,
                    },
                    tokens: file(tokens)?,
                    model_type: Some("nemo_transducer".into()),
                    num_threads: c.threads,
                    provider: Some("cpu".into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            let beam = c.beam > 0;
            if beam {
                config.decoding_method = Some("modified_beam_search".into());
                config.max_active_paths = c.beam;
            }
            let hotwords = if beam {
                c.hotwords.join("/")
            } else {
                String::new()
            };
            if !hotwords.is_empty() {
                let vocab = c
                    .bpe_vocab
                    .as_ref()
                    .ok_or_else(|| anyhow!("hotwords need a BPE vocabulary"))?;
                ensure!(
                    vocab.is_file(),
                    "BPE vocabulary missing: {}",
                    vocab.display()
                );
                config.model_config.modeling_unit = Some("bpe".into());
                config.model_config.bpe_vocab = Some(vocab.to_string_lossy().into_owned());
                config.hotwords_score = c.hotwords_score;
            }
            let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
                anyhow!("sherpa-onnx could not load Parakeet from {}", dir.display())
            })?;
            Ok(Parakeet {
                _libs: libs,
                recognizer,
                hotwords,
                beam,
                length_reward: c.length_reward,
            })
        }
    }

    impl Decode for Parakeet {
        fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
            let stream = if self.hotwords.is_empty() {
                self.recognizer.create_stream()
            } else {
                self.recognizer.create_stream_with_hotwords(&self.hotwords)
            };
            if self.beam {
                stream.set_option("length_reward", &self.length_reward.to_string());
            }
            stream.accept_waveform(RATE as i32, pcm);
            self.recognizer.decode(&stream);
            Ok(stream
                .get_result()
                .map(|r| r.text.trim().to_string())
                .unwrap_or_default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Starts a pass that decodes at every Final: the mechanics these tests are about (windows, the newest
    /// extent, the queue). The default is Enter-only (VB PM-M1), which `counting` and the
    /// `Predecode` tests ask for by name.
    fn start(decoder: Box<dyn Decode>, window: Window) -> anyhow::Result<FinalPass> {
        FinalPass::start(decoder, window).map(|p| p.with_predecode(Predecode::EveryFinal))
    }

    fn span(start_ms: u64, end_ms: u64) -> Span {
        Span { start_ms, end_ms }
    }

    /// Audio whose every sample is its own streamer-clock index, so a decode can say what it was cut.
    fn clock_audio(from: u64, ms: u64) -> Audio {
        let mut a = Audio::starting_at(from);
        let n = ms * RATE / 1000;
        a.extend(&(from..from + n).map(|i| i as f32).collect::<Vec<_>>());
        a
    }

    /// Answers each decode with the cut's extent in ms ("a-b"), after waiting for a go if gated.
    #[derive(Default)]
    struct Fake {
        gate: Option<Receiver<()>>,
        fail: bool,
        /// Every decode answers nothing (noise).
        empty: bool,
        /// Decodes run.
        runs: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Decode for Fake {
        fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
            // Counted before the gate, so a test can tell a held decode has started.
            self.runs.fetch_add(1, Ordering::SeqCst);
            if let Some(g) = &self.gate {
                let _ = g.recv();
            }
            anyhow::ensure!(!self.fail, "the model failed");
            if self.empty {
                return Ok(String::new());
            }
            let ms = |s: f32| s as u64 * 1000 / RATE;
            Ok(match (pcm.first(), pcm.last()) {
                (Some(&a), Some(&b)) => format!("{}-{}", ms(a), ms(b + 1.0)),
                _ => String::new(),
            })
        }
    }

    fn pass(window: Window) -> FinalPass {
        start(
            Box::new(Fake {
                gate: None,
                fail: false,
                ..Default::default()
            }),
            window,
        )
        .unwrap()
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn windows_and_cuts_match_the_eval() {
        let s = [span(0, 2_000), span(2_500, 9_000), span(9_400, 12_000)];
        assert_eq!(windows(&s, Window::Segment), vec![(0, 1), (1, 2), (2, 3)]);
        assert_eq!(windows(&s, Window::Whole), vec![(0, 3)]);
        assert_eq!(windows(&s, Window::Long(8_000)), vec![(0, 2), (2, 3)]);
        let w = windows(&s, Window::Long(8_000));
        assert_eq!(cut(&s, &w, 0, Window::Long(8_000)), (0, 9_300));
        // Never into the next window's first segment, never more than 2 s back.
        assert_eq!(cut(&s, &w, 1, Window::Long(8_000)), (9_300, 12_300));
        let seg = windows(&s, Window::Segment);
        assert_eq!(cut(&s, &seg, 1, Window::Segment), (2_200, 9_300));
        assert!(Window::parse("long:0").is_err());
        assert_eq!(Window::parse("long:8").unwrap(), Window::Long(8_000));
        // Decision 94: the model follows the rung.
        assert_eq!(Window::Whole.default_model(), "v2");
        assert_eq!(Window::Long(8_000).default_model(), "v3");
        assert_eq!(Window::Segment.default_model(), "v3");
    }

    #[test]
    fn the_whole_dictation_is_decoded_again_at_every_pause() {
        let p = pass(Window::Whole);
        let mut d = p.begin();
        let audio = clock_audio(0, 6_000);
        d.on_final(span(500, 1_500), &audio);
        d.on_final(span(2_000, 3_000), &audio);
        d.on_final(span(3_500, 5_000), &audio);
        // The newest extent: the whole dictation, its opener's lookback and the last pad.
        assert_eq!(d.text(WAIT).as_deref(), Some("0-5300"));
    }

    #[test]
    fn long_windows_close_at_a_pause_and_the_tail_stays_open() {
        let p = pass(Window::Long(4_000));
        let mut d = p.begin();
        let audio = clock_audio(0, 12_000);
        for s in [
            span(0, 2_000),
            span(2_500, 4_500),
            span(5_000, 7_000),
            span(7_500, 9_000),
        ] {
            d.on_final(s, &audio);
        }
        assert_eq!(d.text(WAIT).as_deref(), Some("0-4800 4800-9300"));
    }

    #[test]
    fn the_streamer_clock_cuts_the_recording_at_its_offset() {
        // The recording started at streamer sample 160_000 (10 s in).
        let p = pass(Window::Segment);
        let mut d = p.begin();
        let audio = clock_audio(160_000, 3_000);
        d.on_final(span(10_500, 11_500), &audio);
        assert_eq!(d.text(WAIT).as_deref(), Some("10200-11800"));
    }

    #[test]
    fn a_barrier_keeps_the_context_out_of_later_windows() {
        let p = pass(Window::Whole);
        let mut d = p.begin();
        let audio = clock_audio(0, 10_000);
        d.on_final(span(0, 2_000), &audio);
        // "hey whisper, this is an email" ends at 4 s: the next window starts there, not 2 s back.
        d.barrier(4_000);
        d.on_final(span(4_500, 6_000), &audio);
        assert_eq!(d.text(WAIT).as_deref(), Some("0-2300 4000-6300"));
    }

    /// Audio with sound in it, `ms` long, from the streamer's sample `from`.
    fn loud(from: u64, ms: u64) -> Audio {
        let mut a = Audio::long_from(from);
        a.extend(&vec![0.3; (ms * RATE / 1000) as usize]);
        a
    }

    /// Says how long each clip was.
    struct Lengths;
    impl Decode for Lengths {
        fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
            Ok(format!("{}ms", pcm.len() as u64 * 1000 / RATE))
        }
    }

    /// Live words off: no Final comes, so the whole recording is the one window, past the built-in
    /// limit too, and a second Enter sends nothing more.
    #[test]
    fn without_finals_the_whole_recording_is_decoded_at_enter() {
        let p = FinalPass::start(Box::new(Lengths), Window::Long(8_000))
            .unwrap()
            .with_predecode(Predecode::EveryFinal)
            .without_finals();
        assert!(p.tells());
        let mut d = p.begin();
        let audio = loud(5_000, WHOLE_MAX_MS + 8_000);
        d.at_enter(&audio);
        d.at_enter(&audio);
        assert_eq!(d.parts(WAIT), Some(vec!["40000ms".to_string()]));
        assert!(!d.heard_nothing());
        // The same recording again through a pass set up for live takes (Retry after a change).
        let live = FinalPass::start(Box::new(Lengths), Window::Whole).unwrap();
        assert!(
            !live.tells(),
            "the built-in pass behind live words only logs"
        );
        let mut again = live.begin_recorded();
        again.at_enter(&audio);
        assert_eq!(again.text(WAIT).as_deref(), Some("40000ms"));
    }

    /// Silence is never decoded (a model makes words up for it), and isn't a failure.
    #[test]
    fn without_finals_silence_is_nothing_heard_not_a_failure() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fake = Fake {
            runs: runs.clone(),
            ..Default::default()
        };
        let p = FinalPass::start(Box::new(fake), Window::Whole)
            .unwrap()
            .without_finals();
        let mut d = p.begin();
        let mut audio = Audio::long();
        audio.extend(&vec![0.0; 32_000]);
        d.at_enter(&audio);
        assert_eq!(d.parts(WAIT), None);
        assert!(d.heard_nothing());
        assert_eq!(d.failed(), None);
        assert_eq!(runs.load(Ordering::SeqCst), 0);
    }

    /// A take can begin before its model is up; a model that doesn't load is the take's error.
    #[test]
    fn a_take_waits_for_the_load_and_hears_why_it_failed() {
        let (go, gate) = crossbeam_channel::bounded::<()>(1);
        let p = FinalPass::start_loading(
            move || {
                let _ = gate.recv();
                Ok(Box::new(Lengths) as Box<dyn Decode>)
            },
            Window::Whole,
        )
        .unwrap()
        .without_finals();
        let mut d = p.begin();
        d.at_enter(&loud(0, 1_000));
        assert_eq!(d.parts(Duration::from_millis(50)), None);
        go.send(()).unwrap();
        assert_eq!(d.text(WAIT).as_deref(), Some("1000ms"));

        let p = FinalPass::start_loading(|| anyhow::bail!("file missing"), Window::Whole)
            .unwrap()
            .without_finals();
        let mut d = p.begin();
        d.at_enter(&loud(0, 1_000));
        assert_eq!(d.parts(WAIT), None);
        assert_eq!(d.failed().as_deref(), Some("file missing"));
        assert!(!d.heard_nothing());
    }

    /// The built-in model gets a long recording a clip at a time, none longer than it was measured
    /// on; a short one goes as it is.
    #[test]
    fn a_long_recording_reaches_the_built_in_model_in_short_clips() {
        let mut d = InPieces(Box::new(Lengths));
        let clip = |ms: u64| vec![0.3; (ms * RATE / 1000) as usize];
        assert_eq!(d.decode(&clip(WHOLE_MAX_MS)).unwrap(), "32000ms");
        let parts = d.decode(&clip(100_000)).unwrap();
        let ms: Vec<u64> = parts
            .split(' ')
            .map(|p| p.trim_end_matches("ms").parse().unwrap())
            .collect();
        assert!(
            ms.len() >= 4 && ms.iter().all(|m| *m <= WHOLE_MAX_MS),
            "{ms:?}"
        );
        assert!(ms.iter().sum::<u64>().abs_diff(100_000) <= 5, "{ms:?}");
        let closed = AtomicBool::new(true);
        assert!(d.decode_until(&clip(1_000), &closed).is_err());
    }

    #[test]
    fn enter_gets_nothing_when_the_decode_is_not_ready_in_time() {
        let (go, gate) = crossbeam_channel::unbounded();
        let p = start(
            Box::new(Fake {
                gate: Some(gate),
                fail: false,
                ..Default::default()
            }),
            Window::Whole,
        )
        .unwrap();
        let mut d = p.begin();
        let audio = clock_audio(0, 3_000);
        d.on_final(span(0, 1_000), &audio);
        assert_eq!(d.text(Duration::from_millis(50)), None);
        go.send(()).unwrap();
        assert_eq!(d.text(WAIT).as_deref(), Some("0-1300"));
    }

    #[test]
    fn a_failed_decode_keeps_the_live_text() {
        let p = start(
            Box::new(Fake {
                gate: None,
                fail: true,
                ..Default::default()
            }),
            Window::Segment,
        )
        .unwrap();
        let mut d = p.begin();
        d.on_final(span(0, 1_000), &clock_audio(0, 2_000));
        assert_eq!(d.text(WAIT), None);
        assert_eq!(d.failed().as_deref(), Some("the model failed"));
    }

    #[test]
    fn no_final_means_no_pass_text() {
        assert_eq!(pass(Window::Whole).begin().text(WAIT), None);
    }

    #[test]
    fn an_older_extent_waiting_behind_a_newer_one_is_dropped() {
        let (go, gate) = crossbeam_channel::unbounded();
        let p = start(
            Box::new(Fake {
                gate: Some(gate),
                fail: false,
                ..Default::default()
            }),
            Window::Whole,
        )
        .unwrap();
        let mut d = p.begin();
        let audio = clock_audio(0, 8_000);
        // The first decode holds the worker; the next three queue behind it.
        d.on_final(span(0, 1_000), &audio);
        std::thread::sleep(Duration::from_millis(50));
        for s in [span(1_500, 2_500), span(3_000, 4_000), span(4_500, 5_500)] {
            d.on_final(s, &audio);
        }
        // Two go-aheads: the held decode and the newest extent; the two between are never run.
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(d.text(WAIT).as_deref(), Some("0-5800"));
        drop(go);
    }

    #[test]
    fn a_recording_past_its_cap_gives_up_the_pass() {
        let p = pass(Window::Whole);
        let mut d = p.begin();
        let mut audio = Audio::starting_at(0);
        audio.extend(&vec![0.0; (MAX_AUDIO_MS * RATE / 1000) as usize + 1]);
        assert!(audio.is_full());
        d.on_final(span(0, 1_000), &audio);
        assert_eq!(d.text(WAIT), None);
    }

    /// Decision 88: the budget is a ceiling. The wait ends when the last window is decoded (here at
    /// about +50 ms), not when a 30 s budget runs out.
    #[test]
    fn the_wait_ends_when_the_text_is_ready_not_at_the_budget() {
        let (go, gate) = crossbeam_channel::unbounded();
        let p = start(
            Box::new(Fake {
                gate: Some(gate),
                ..Default::default()
            }),
            Window::Whole,
        )
        .unwrap();
        let mut d = p.begin();
        d.on_final(span(0, 1_000), &clock_audio(0, 2_000));
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            go.send(()).unwrap();
        });
        let t = Instant::now();
        assert_eq!(d.text(Duration::from_secs(30)).as_deref(), Some("0-1300"));
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
        release.join().unwrap();
    }

    /// Decision 86 Q1: closed long windows are handed over once, in order, while the open one waits
    /// for Enter; `parts` lines up with them.
    #[test]
    fn closed_windows_are_handed_over_once_in_order() {
        let p = pass(Window::Long(4_000));
        let mut d = p.begin();
        let audio = clock_audio(0, 14_000);
        d.on_final(span(0, 2_000), &audio);
        d.on_final(span(2_500, 4_500), &audio);
        // (0, 2) is still the open window: nothing closed yet.
        let _ = d.text(WAIT);
        assert!(d.take_closed().is_empty());
        d.on_final(span(5_000, 7_000), &audio);
        let _ = d.text(WAIT);
        assert_eq!(d.take_closed(), ["0-4800"], "closed by the next window");
        assert!(d.take_closed().is_empty(), "each once");
        d.on_final(span(7_500, 9_500), &audio);
        d.on_final(span(10_000, 12_000), &audio);
        let parts = d.parts(WAIT).unwrap();
        assert_eq!(parts, ["0-4800", "4800-9800", "9800-12300"]);
        assert_eq!(
            d.taken_until(),
            2,
            "the first closed window covers Finals 0-1"
        );
        assert_eq!(d.take_closed(), ["4800-9800"]);
        assert_eq!(d.taken_until(), 4, "and the second, Finals 2-3");
        assert!(d.windowed());
        assert!(!pass(Window::Whole).begin().windowed());
    }

    /// A pass whose decode count a test can read.
    fn counting(
        window: Window,
        predecode: Predecode,
    ) -> (FinalPass, Arc<std::sync::atomic::AtomicUsize>) {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fake = Fake {
            runs: runs.clone(),
            ..Default::default()
        };
        let pass = start(Box::new(fake), window)
            .unwrap()
            .with_predecode(predecode);
        (pass, runs)
    }

    /// Waits for `runs` to reach `n`; false if it doesn't within `WAIT`.
    fn runs_reach(runs: &Arc<std::sync::atomic::AtomicUsize>, n: usize) -> bool {
        let until = Instant::now() + WAIT;
        while runs.load(Ordering::SeqCst) < n {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// Decision 105's CPU line: with `Predecode::AtEnter` nothing decodes while the user speaks; the
    /// whole clip is decoded once, at Enter.
    #[test]
    fn at_enter_the_pass_decodes_only_when_enter_comes() {
        let (p, runs) = counting(Window::Whole, Predecode::AtEnter);
        let mut d = p.begin();
        let audio = clock_audio(0, 6_000);
        d.on_final(span(0, 2_000), &audio);
        d.on_final(span(2_500, 4_000), &audio);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            runs.load(Ordering::SeqCst),
            0,
            "nothing decodes while talking"
        );
        assert_eq!(
            d.parts(Duration::from_millis(50)),
            None,
            "and nothing is ready"
        );
        d.at_enter(&audio);
        assert_eq!(d.text(WAIT).as_deref(), Some("0-4300"));
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "one decode, of the whole clip"
        );
    }

    /// With `Predecode::Pauses` only a Final followed by 700 ms of silence decodes; Enter queues the
    /// rest.
    #[test]
    fn a_pause_decodes_and_a_short_gap_waits_for_enter() {
        let (p, runs) = counting(Window::Whole, Predecode::Pauses);
        let mut d = p.begin();
        let audio = clock_audio(0, 6_000);
        d.on_final(span(0, 2_000), &audio);
        assert!(runs_reach(&runs, 1), "4 s of silence after it: a pause");
        let seen = runs.load(Ordering::SeqCst);
        // The next Final ends 100 ms before the recording's end: no pause, so no decode yet.
        d.on_final(span(5_500, 5_900), &audio);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            runs.load(Ordering::SeqCst),
            seen,
            "a short gap queues nothing"
        );
        d.at_enter(&audio);
        assert_eq!(d.text(WAIT).as_deref(), Some("0-6000"));
    }

    /// VB PM-L3: each Final records the silence the recording held after it, the endpoint rule's
    /// trailing silence that `PAUSE_MS` is checked against.
    #[test]
    fn each_final_records_the_silence_after_it() {
        let (p, _runs) = counting(Window::Whole, Predecode::AtEnter);
        let mut d = p.begin();
        let audio = clock_audio(0, 6_000);
        assert!(d.trailing_at_finals().is_empty());
        d.on_final(span(0, 2_000), &audio);
        d.on_final(span(5_500, 5_900), &audio);
        assert_eq!(d.trailing_at_finals(), [4_000, 100]);
    }

    /// Decision 105's CPU line (VB PM-M1): the default decodes only at Enter; every Final decoding while
    /// the user speaks is opt-in.
    #[test]
    fn at_enter_is_the_default_and_every_final_is_opt_in() {
        assert_eq!(Predecode::default(), Predecode::AtEnter);
        let (p, runs) = counting(Window::Whole, Predecode::EveryFinal);
        let mut d = p.begin();
        d.on_final(span(0, 2_000), &clock_audio(0, 6_000));
        assert!(runs_reach(&runs, 1), "decoded before Enter");
        assert_eq!(Predecode::parse("pause").unwrap(), Predecode::Pauses);
        assert_eq!(Predecode::parse("enter").unwrap(), Predecode::AtEnter);
        assert_eq!(Predecode::parse("every").unwrap(), Predecode::EveryFinal);
        assert!(Predecode::parse("later").is_err());
    }

    /// CoS ruling on FP-L1: under 40% of the live words keeps the live words; 40% and up keeps the
    /// pass's (filler and repeats removed); no live words keeps the pass's.
    #[test]
    fn a_catastrophic_drop_keeps_the_live_words() {
        assert!(keeps_live(0, 10), "nothing heard");
        assert!(keeps_live(11, 30), "under 40%");
        assert!(keeps_live(3, 20));
        assert!(!keeps_live(12, 30), "40% is enough");
        assert!(!keeps_live(25, 30), "filler removed");
        assert!(!keeps_live(40, 30), "more words");
        assert!(!keeps_live(0, 0), "nothing live either");
    }

    /// VB FP-L1: each window's Final range, in `parts`' order, across a barrier too, so an empty
    /// window can fall back to its own live words.
    #[test]
    fn window_ends_give_each_windows_finals() {
        let p = pass(Window::Long(4_000));
        let mut d = p.begin();
        let audio = clock_audio(0, 30_000);
        assert!(d.window_ends().is_empty());
        for (a, b) in [(0, 2_000), (2_500, 4_500), (5_000, 7_000)] {
            d.on_final(span(a, b), &audio);
        }
        assert_eq!(d.window_ends(), [2, 3], "Finals 0-1, then the open Final 2");
        d.barrier(8_000);
        d.on_final(span(9_000, 14_000), &audio);
        assert_eq!(d.window_ends(), [2, 3, 4], "a barrier's group counts on");
        assert_eq!(d.window_ends().len(), d.parts(WAIT).unwrap().len());
        assert!(pass(Window::Whole).begin().window_ends().is_empty());
    }

    /// VB M1: windows that all decode to nothing give no pass text, so the live words stand.
    #[test]
    fn an_empty_decode_keeps_the_live_text() {
        let p = start(
            Box::new(Fake {
                empty: true,
                ..Default::default()
            }),
            Window::Segment,
        )
        .unwrap();
        let mut d = p.begin();
        let audio = clock_audio(0, 4_000);
        d.on_final(span(0, 1_000), &audio);
        d.on_final(span(1_500, 2_500), &audio);
        assert_eq!(d.text(WAIT), None);
        assert_eq!(d.failed(), None);
    }

    /// VB L1: a closed dictation's queued decodes never run.
    #[test]
    fn a_closed_dictation_never_runs_its_queued_decodes() {
        let (go, gate) = crossbeam_channel::unbounded();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let p = start(
            Box::new(Fake {
                gate: Some(gate),
                runs: runs.clone(),
                ..Default::default()
            }),
            Window::Segment,
        )
        .unwrap();
        let audio = clock_audio(0, 6_000);
        let mut closed = p.begin();
        // Two segment windows: the first holds the worker, the second queues behind it.
        closed.on_final(span(0, 1_000), &audio);
        let until = Instant::now() + WAIT;
        while runs.load(Ordering::SeqCst) == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        closed.on_final(span(1_500, 2_500), &audio);
        drop(closed);
        // The next dictation's decode queues after them; once it is done, the worker has been past
        // the closed one's second decode.
        let mut next = p.begin();
        next.on_final(span(3_000, 4_000), &audio);
        for _ in 0..3 {
            go.send(()).unwrap();
        }
        assert_eq!(next.text(WAIT).as_deref(), Some("2700-4300"));
        // The held decode and the next dictation's: the closed one's queued decode never ran.
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    /// Window A (CoS ruling 3): a whole-clip pass over a recording past `WHOLE_MAX_MS` is never
    /// started, at a Final or at Enter, and gives up at once rather than after the budget. At the
    /// cap it still decodes.
    #[test]
    fn a_whole_clip_past_the_cap_is_never_started() {
        let (p, runs) = counting(Window::Whole, Predecode::EveryFinal);
        let mut d = p.begin();
        let audio = clock_audio(0, WHOLE_MAX_MS + 1_000);
        d.on_final(span(0, 2_000), &audio);
        d.at_enter(&audio);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(runs.load(Ordering::SeqCst), 0, "nothing decoded");
        let asked = Instant::now();
        assert_eq!(d.text(WAIT), None);
        assert!(asked.elapsed() < Duration::from_secs(1), "gave up at once");
        assert!(d.failed().unwrap().contains("whole-clip"));
    }

    #[test]
    fn a_whole_clip_at_the_cap_decodes() {
        let (p, runs) = counting(Window::Whole, Predecode::AtEnter);
        let mut d = p.begin();
        let audio = clock_audio(0, WHOLE_MAX_MS);
        d.on_final(span(0, 2_000), &audio);
        d.at_enter(&audio);
        assert!(d.text(WAIT).is_some());
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_cap_is_for_the_whole_clip_only() {
        let (p, _runs) = counting(Window::Long(8_000), Predecode::EveryFinal);
        let mut d = p.begin();
        let audio = clock_audio(0, WHOLE_MAX_MS + 20_000);
        d.on_final(span(0, 9_000), &audio);
        assert!(d.text(WAIT).is_some(), "a long window decodes past the cap");
    }
}
