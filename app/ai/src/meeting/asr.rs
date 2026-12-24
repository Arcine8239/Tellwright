//! Meeting transcription (t7 Task 5 part 1, M2-ASR): Parakeet TDT 0.6B v3 int8 on the CPU, one
//! speech segment at a time, through the same official `sherpa-onnx` crate and libraries as dictation
//! (t6). Each track (mic, call) is cut into segments on the meeting clock by Silero VAD and t6's
//! `Segmenter`. One worker thread owns every sherpa-onnx object; audio and requests arrive over a
//! channel and segments leave over another, as in `speech::stream`.

use crate::providers::{Error, Kind};
use crate::speech::pieces::{self, Range};
use crate::speech::remote::{self, Remote, Reply};
use crate::speech::vad::SAMPLE_RATE;
// The same Silero file dictation uses (`speech::stream`).
use crate::speech::SILERO;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// Parakeet TDT 0.6B v3 int8 as unpacked by fetch-models.ps1 (manifest `parakeet-tdt-0.6b-v3-int8`).
pub const PARAKEET_DIR: &str =
    "parakeet-tdt-0.6b-v3-int8/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
/// Parakeet's files in `PARAKEET_DIR`: encoder, decoder, joiner, tokens.
pub const PARAKEET_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
/// The longest segment sent to Parakeet. Longer speech is cut near here, at its quietest moment in
/// the last `CUT_SEARCH_MS`, and goes on in the next segment, so one long talk never holds the
/// transcript back. Only this cut splits long speech: the VAD's own limit is set far above it (VB H1).
pub const MAX_SEGMENT_MS: u64 = 30_000;
/// How far before `MAX_SEGMENT_MS` a long talk's cut may land, at the quietest 20 ms (VB M1).
const CUT_SEARCH_MS: u64 = 5_000;
/// The silence that ends a meeting segment. Dictation's 300 ms over-splits conversation (VB M3).
// shortcut: provisional, M2-SPIKE tunes it on the labelled recording.
const MEETING_SILENCE_MS: u64 = 600;
/// The only sample rate taken: 16 kHz mono (VB M4).
pub const RATE_HZ: u32 = 16_000;
/// Jobs waiting for the transcription thread: about 30 s of both tracks' 20 ms frames. A full queue
/// drops frames (counted by `dropped_frames`) instead of growing without bound (VB M2).
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
const JOB_QUEUE: usize = 3_000;

/// Refuses audio that isn't 16 kHz (a 48 kHz frame would come out three times too long, as noise).
fn check_rate(rate_hz: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        rate_hz == RATE_HZ,
        "meeting audio must be {RATE_HZ} Hz mono, got {rate_hz} Hz"
    );
    Ok(())
}

/// Every file meeting transcription loads from `models`, at the path the engine opens it
/// (`model_files`): Parakeet's files in `PARAKEET_DIR`, and Silero. The models page checks these,
/// so the check and the engine can't drift apart (d165).
pub fn model_paths(models: &Path) -> Vec<PathBuf> {
    let dir = models.join(PARAKEET_DIR);
    let mut files: Vec<PathBuf> = PARAKEET_FILES.iter().map(|f| dir.join(f)).collect();
    files.push(models.join(SILERO));
    files
}

/// Parakeet's files and Silero's, checked before anything loads, so a missing model is named
/// whatever else is missing.
fn model_files(models: &Path) -> anyhow::Result<([String; 4], String)> {
    let dir = models.join(PARAKEET_DIR);
    let mut parakeet: [String; 4] = Default::default();
    for (slot, name) in parakeet.iter_mut().zip(PARAKEET_FILES) {
        let path = dir.join(name);
        anyhow::ensure!(
            path.is_file(),
            "meeting speech model file missing: {}",
            path.display()
        );
        *slot = path.to_string_lossy().into_owned();
    }
    let silero: PathBuf = models.join(SILERO);
    anyhow::ensure!(silero.is_file(), "VAD model missing: {}", silero.display());
    Ok((parakeet, silero.to_string_lossy().into_owned()))
}

/// Which recording a segment came from: the user's mic or the call's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Mic,
    Call,
}

impl Track {
    pub const ALL: [Track; 2] = [Track::Mic, Track::Call];

    /// The track's label and file stem: `mic` or `call` (the meeting's `mic.wav` and `call.wav`).
    pub fn label(self) -> &'static str {
        match self {
            Track::Mic => "mic",
            Track::Call => "call",
        }
    }

    fn index(self) -> usize {
        match self {
            Track::Mic => 0,
            Track::Call => 1,
        }
    }
}

/// One transcribed speech segment. `bleed` is set by the core's wiring for a `Mic` segment that
/// overlaps call audio above M2-SPIKE's energy threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub track: Track,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub bleed: bool,
}

impl Segment {
    /// A segment of `samples` 16 kHz samples starting at `start_ms` on the meeting clock. `bleed` starts
    /// false; the core's wiring sets it.
    pub fn new(track: Track, start_ms: u64, samples: usize, text: String) -> Segment {
        Segment {
            track,
            start_ms,
            end_ms: start_ms.saturating_add(ms_of(samples as u64)),
            text,
            bleed: false,
        }
    }
}

/// Both tracks' segments in one transcript order: by start, then end, the mic first on a tie.
/// Segments with no words are dropped.
pub fn merge(segments: impl IntoIterator<Item = Segment>) -> Vec<Segment> {
    let mut out: Vec<Segment> = segments
        .into_iter()
        .filter(|s| !s.text.trim().is_empty())
        .collect();
    out.sort_by_key(|s| (s.start_ms, s.end_ms, s.track.index()));
    out
}

/// Milliseconds in `samples` 16 kHz samples.
fn ms_of(samples: u64) -> u64 {
    samples * 1000 / SAMPLE_RATE
}

/// 16 kHz samples in `ms` milliseconds.
fn samples_of(ms: u64) -> u64 {
    ms * SAMPLE_RATE / 1000
}

/// Work for the transcription thread, in arrival order.
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
enum Job {
    /// A capture frame: 16 kHz mono, `t_ms` on the meeting clock.
    Audio {
        track: Track,
        t_ms: u64,
        pcm: Vec<f32>,
    },
    /// One segment the caller cut itself.
    One {
        track: Track,
        pcm: Vec<f32>,
        start_ms: u64,
        reply: Sender<anyhow::Result<Segment>>,
    },
    /// The meeting stopped: close the speech in progress on both tracks.
    Finish { reply: Sender<()> },
}

/// The meeting recogniser. The models run on their own thread; dropping the transcriber tells it to
/// stop after the segment it is decoding, dropping queued audio (VB M2).
/// It is `Send + Sync`: every call only sends on a channel.
pub struct Transcriber {
    jobs: Sender<Job>,
    segments: Receiver<anyhow::Result<Segment>>,
    stop: Arc<AtomicBool>,
    dropped: AtomicU64,
}

impl Drop for Transcriber {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Transcriber {
    /// Checks the model files, loads sherpa-onnx's libraries (`models::load_sherpa`, before any
    /// sherpa-onnx object), then Parakeet and Silero VAD from `models`. Blocks until they load or fail.
    pub fn start(models: &Path) -> anyhow::Result<Transcriber> {
        let files = model_files(models)?;
        let stop = Arc::new(AtomicBool::new(false));
        #[cfg(feature = "sherpa")]
        {
            let (jobs, segments) = engine::spawn(models, files, stop.clone())?;
            Ok(Transcriber {
                jobs,
                segments,
                stop,
                dropped: AtomicU64::new(0),
            })
        }
        #[cfg(not(feature = "sherpa"))]
        {
            let _ = (files, stop);
            anyhow::bail!(
                "this build has no meeting transcription (feature `sherpa` is off); models folder {}",
                models.display()
            )
        }
    }

    /// Transcribes one segment the caller cut itself (`rate_hz` must be 16 kHz, mono, starting at
    /// `start_ms` on the meeting clock). It waits behind any audio already pushed. The text may be
    /// empty.
    pub fn transcribe(
        &self,
        track: Track,
        pcm: &[f32],
        rate_hz: u32,
        start_ms: u64,
    ) -> anyhow::Result<Segment> {
        check_rate(rate_hz)?;
        let (reply, answer) = crossbeam_channel::bounded(1);
        self.jobs
            .send(Job::One {
                track,
                pcm: pcm.to_vec(),
                start_ms,
                reply,
            })
            .map_err(|_| stopped())?;
        answer.recv().map_err(|_| stopped())?
    }

    /// Queues a capture frame (`rate_hz` must be 16 kHz, mono, `t_ms` on the meeting clock at its
    /// first sample). The VAD cuts each track into segments and every segment with words comes out of
    /// `segments()`. A gap in a track's frames counts as silence. Never blocks the capture thread:
    /// when the thread is too far behind, the frame is dropped and counted (`dropped_frames`), and the
    /// meeting clock still holds. Fails for a wrong rate or once the thread has stopped.
    pub fn push(&self, track: Track, t_ms: u64, rate_hz: u32, pcm: &[f32]) -> anyhow::Result<()> {
        check_rate(rate_hz)?;
        let job = Job::Audio {
            track,
            t_ms,
            pcm: pcm.to_vec(),
        };
        match self.jobs.try_send(job) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => Err(stopped()),
        }
    }

    /// Capture frames dropped because the transcription thread was too far behind.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// The meeting stopped: transcribes the speech still in progress on both tracks and returns once
    /// every segment of the audio pushed so far is in `segments()`. A later `push` starts each track
    /// afresh on its next frame's time.
    pub fn finish(&self) -> anyhow::Result<()> {
        let (reply, done) = crossbeam_channel::bounded(1);
        self.jobs
            .send(Job::Finish { reply })
            .map_err(|_| stopped())?;
        done.recv().map_err(|_| stopped())
    }

    /// The segments cut from pushed audio, in the order each track's speech ended.
    pub fn segments(&self) -> Receiver<anyhow::Result<Segment>> {
        self.segments.clone()
    }
}

fn stopped() -> anyhow::Error {
    anyhow::anyhow!("the meeting transcription thread has stopped")
}

/// A recorded meeting's speech to text, both tracks (16 kHz mono from 0 ms on the meeting clock): the
/// built-in Parakeet (`Transcriber`), or a transcription address (`RemoteMeeting`). Who spoke is
/// always worked out on this PC, from the times these segments carry.
pub trait MeetingSpeech {
    /// Every segment with words, and how many audio frames were dropped on the way. `live` turns
    /// false when the result isn't wanted any more; it may then return early with an error.
    fn tracks(
        &self,
        mic: &[f32],
        call: &[f32],
        live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)>;
}

/// The most jobs one track puts in the transcriber's queue (it holds `JOB_QUEUE` and drops beyond):
/// longer recordings go in as longer frames.
const MAX_JOBS_PER_TRACK: usize = 1_000;

/// Each track goes in as frames on the meeting clock and the VAD cuts it, as it would live.
impl MeetingSpeech for Transcriber {
    fn tracks(
        &self,
        mic: &[f32],
        call: &[f32],
        _live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)> {
        let out = self.segments();
        for (track, pcm) in [(Track::Mic, mic), (Track::Call, call)] {
            let frame = (pcm.len() / MAX_JOBS_PER_TRACK).max(RATE_HZ as usize);
            for (i, chunk) in pcm.chunks(frame).enumerate() {
                self.push(track, ms_of((i * frame) as u64), RATE_HZ, chunk)?;
            }
            // Closes the track's last speech before the next track starts at 0 ms again.
            self.finish()?;
        }
        let segments = out.try_iter().collect::<anyhow::Result<Vec<_>>>()?;
        Ok((segments, self.dropped_frames()))
    }
}

/// Meeting speech at a transcription address. Each track goes in stretches of a few minutes, cut at
/// silences. A service that gives times places its own words; for one that doesn't, the stretch goes
/// again a sentence or so at a time, cut where Parakeet's segments would be (`MEETING_SILENCE_MS`,
/// `MAX_SEGMENT_MS`), so the words still land near who said them.
pub struct RemoteMeeting {
    remote: Remote,
    /// Requests at once.
    parallel: usize,
    /// The service turned out to give no usable times.
    no_times: AtomicBool,
}

impl RemoteMeeting {
    /// `parallel`: 1 for a server on the user's own PC or network, which has one processor to share.
    pub fn new(remote: Remote, parallel: usize) -> RemoteMeeting {
        let no_times = AtomicBool::new(!remote.has_times());
        RemoteMeeting {
            remote,
            parallel: parallel.max(1),
            no_times,
        }
    }

    /// The segments of `pcm[at]`, a stretch of `track`.
    fn stretch(
        &self,
        track: Track,
        pcm: &[f32],
        at: Range,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Segment>, Error> {
        let audio = &pcm[at.start..at.end];
        let segment = |start_ms: u64, end_ms: u64, text: String| Segment {
            track,
            start_ms: at.start_ms() + start_ms,
            end_ms: at.start_ms() + end_ms,
            text,
            bleed: false,
        };
        let sentences = |audio: &[f32]| -> Vec<Range> {
            pieces::speech(audio, MEETING_SILENCE_MS)
                .into_iter()
                .flat_map(|r| {
                    let (max, search) = (samples_of(MAX_SEGMENT_MS), samples_of(CUT_SEARCH_MS));
                    pieces::split(audio, r, max as usize, search as usize)
                })
                .collect()
        };
        if !self.no_times.load(Ordering::SeqCst) {
            match self.remote.timed(audio, stop) {
                Ok(Reply {
                    timed: Some(timed), ..
                }) => {
                    return Ok(timed
                        .into_iter()
                        .map(|t| segment(t.start_ms, t.end_ms, t.text))
                        .collect())
                }
                // Words without times: good as they are when there is only one place for them.
                Ok(Reply { text, timed: None }) => {
                    self.no_times.store(true, Ordering::SeqCst);
                    if let [one] = sentences(audio)[..] {
                        return Ok(vec![segment(one.start_ms(), one.end_ms(), text)]);
                    }
                }
                // Asking for times is what it refused, perhaps: asked once without.
                Err(e) if e.kind == Kind::Unsupported => {
                    self.no_times.store(true, Ordering::SeqCst)
                }
                Err(e) => return Err(e),
            }
        }
        let mut out = Vec::new();
        for r in sentences(audio) {
            let text = self.remote.words(&audio[r.start..r.end], stop)?;
            if !text.is_empty() {
                out.push(segment(r.start_ms(), r.end_ms(), text));
            }
        }
        Ok(out)
    }
}

impl MeetingSpeech for RemoteMeeting {
    fn tracks(
        &self,
        mic: &[f32],
        call: &[f32],
        live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)> {
        let work: Vec<(Track, &[f32], Range)> = [(Track::Mic, mic), (Track::Call, call)]
            .into_iter()
            .flat_map(|(track, pcm)| {
                let cut = self.remote.chunks(pcm);
                cut.into_iter().map(move |r| (track, pcm, r))
            })
            .collect();
        // Set on the first failure, or when the result isn't wanted: every request under way ends.
        let stop = AtomicBool::new(false);
        let next = AtomicUsize::new(0);
        let (done, results) = crossbeam_channel::unbounded();
        let mut segments = Vec::new();
        let mut failed: Option<Error> = None;
        std::thread::scope(|s| {
            for _ in 0..self.parallel.min(work.len()) {
                let done = done.clone();
                let (work, stop, next) = (&work, &stop, &next);
                s.spawn(move || {
                    let stopped = || stop.load(Ordering::SeqCst);
                    while let Some(&(track, pcm, at)) =
                        work.get(next.fetch_add(1, Ordering::SeqCst))
                    {
                        if stopped() {
                            return;
                        }
                        let r = self.stretch(track, pcm, at, &stopped);
                        if done.send(r).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(done);
            loop {
                match results.recv_timeout(std::time::Duration::from_millis(50)) {
                    Ok(Ok(found)) => segments.extend(found),
                    Ok(Err(e)) => {
                        // The first failure is the reason; the rest were stopped by it.
                        failed.get_or_insert(e);
                        stop.store(true, Ordering::SeqCst);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if !live() {
                    stop.store(true, Ordering::SeqCst);
                }
            }
        });
        anyhow::ensure!(live(), "the transcription isn't wanted any more");
        if let Some(e) = failed {
            return Err(remote::plain(e));
        }
        Ok((merge(segments), 0))
    }
}

/// The sherpa-onnx side: one thread holding Parakeet and a Silero VAD per track.
#[cfg(feature = "sherpa")]
mod engine {
    use super::cut::{Cutter, Speech};
    use super::{ms_of, samples_of, Job, Segment, Track, JOB_QUEUE, MEETING_SILENCE_MS};
    use crate::models::{load_sherpa, Sherpa};
    use crate::speech::vad::{MIN_SPEECH_MS, SAMPLE_RATE, WINDOW};
    use anyhow::{anyhow, Context};
    use crossbeam_channel::{Receiver, Sender};
    use sherpa_onnx::{
        OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
        OfflineTransducerModelConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
    };
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// CPU threads for Parakeet; the realtime_factor model test checks it keeps up.
    const THREADS: i32 = 2;
    /// Silence after each segment so the model decodes its last word.
    const TAIL_MS: u64 = 300;
    /// The VAD's own longest speech, far above `MAX_SEGMENT_MS`: Silero forces a split there from
    /// its own speech start, a little off the Cutter's, which left half-word fragments (VB H1).
    const VAD_MAX_SPEECH_S: f32 = 3_600.0;
    /// The VAD's audio buffer. It holds the speech in progress and grows past this (sherpa-onnx
    /// resizes it) only for a talk longer than this.
    const VAD_BUFFER_S: f32 = 120.0;

    pub(super) fn spawn(
        models: &Path,
        (parakeet, silero): ([String; 4], String),
        stop: Arc<AtomicBool>,
    ) -> anyhow::Result<(Sender<Job>, Receiver<anyhow::Result<Segment>>)> {
        let models = models.to_path_buf();
        let (job_tx, job_rx) = crossbeam_channel::bounded::<Job>(JOB_QUEUE);
        let (seg_tx, seg_rx) = crossbeam_channel::unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<anyhow::Result<()>>(1);
        std::thread::Builder::new()
            .name("whisper-meeting-asr".into())
            .spawn(move || {
                // The libraries load first: the engine can only be built from the token this returns.
                let engine = load_sherpa(&models)
                    .and_then(|libs| Engine::load(libs, &parakeet, &silero, stop));
                match engine {
                    Ok(mut engine) => {
                        let _ = ready_tx.send(Ok(()));
                        engine.run(job_rx, seg_tx);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .context("starting the meeting transcription thread")?;
        ready_rx
            .recv()
            .map_err(|_| anyhow!("the meeting transcription thread stopped while loading"))??;
        Ok((job_tx, seg_rx))
    }

    /// One track's cutter and its own VAD (the VAD keeps state between windows).
    struct Lane {
        cutter: Cutter,
        vad: VoiceActivityDetector,
    }

    struct Engine {
        /// The libraries were loaded from the models folder before any sherpa-onnx object.
        _libs: Sherpa,
        recognizer: OfflineRecognizer,
        /// By `Track::index`.
        lanes: [Lane; 2],
        tail: Vec<f32>,
        /// Set when the `Transcriber` is dropped: stop, leaving queued audio undecoded (VB M2).
        stop: Arc<AtomicBool>,
    }

    impl Engine {
        /// `parakeet` is encoder, decoder, joiner, tokens (checked by `model_files`).
        fn load(
            libs: Sherpa,
            parakeet: &[String; 4],
            silero: &str,
            stop: Arc<AtomicBool>,
        ) -> anyhow::Result<Engine> {
            let [encoder, decoder, joiner, tokens] = parakeet.clone();
            let config = OfflineRecognizerConfig {
                model_config: OfflineModelConfig {
                    transducer: OfflineTransducerModelConfig {
                        encoder: Some(encoder.clone()),
                        decoder: Some(decoder),
                        joiner: Some(joiner),
                    },
                    tokens: Some(tokens),
                    // NeMo TDT transducer; sherpa-onnx reads the feature size from the model.
                    model_type: Some("nemo_transducer".into()),
                    num_threads: THREADS,
                    provider: Some("cpu".into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            let recognizer = OfflineRecognizer::create(&config)
                .ok_or_else(|| anyhow!("sherpa-onnx could not load Parakeet from {encoder}"))?;
            let lanes = [lane(libs, silero)?, lane(libs, silero)?];

            Ok(Engine {
                _libs: libs,
                recognizer,
                lanes,
                tail: vec![0.0; samples_of(TAIL_MS) as usize],
                stop,
            })
        }

        fn stopped(&self) -> bool {
            self.stop.load(Ordering::SeqCst)
        }

        fn run(&mut self, jobs: Receiver<Job>, out: Sender<anyhow::Result<Segment>>) {
            for job in jobs {
                if self.stopped() {
                    return;
                }
                match job {
                    Job::Audio { track, t_ms, pcm } => {
                        let speech = self.cut(track, t_ms, &pcm);
                        if !self.send(track, speech, &out) {
                            return;
                        }
                    }
                    Job::One {
                        track,
                        pcm,
                        start_ms,
                        reply,
                    } => {
                        let _ = reply.send(self.transcribe(track, &pcm, start_ms));
                    }
                    Job::Finish { reply } => {
                        for track in Track::ALL {
                            let lane = &mut self.lanes[track.index()];
                            let last: Vec<Speech> = lane.cutter.finish().into_iter().collect();
                            lane.vad.reset();
                            if !self.send(track, last, &out) {
                                return;
                            }
                        }
                        let _ = reply.send(());
                    }
                }
            }
        }

        fn cut(&mut self, track: Track, t_ms: u64, pcm: &[f32]) -> Vec<Speech> {
            let Lane { cutter, vad } = &mut self.lanes[track.index()];
            cutter.push(t_ms, pcm, |window| {
                vad.accept_waveform(window);
                // Only the on/off flag is used; drop the VAD's own segment copies so its buffer stays small.
                while !vad.is_empty() {
                    vad.pop();
                }
                vad.detected()
            })
        }

        /// Transcribes each cut segment and sends those with words; false once nobody is listening.
        fn send(
            &self,
            track: Track,
            speech: Vec<Speech>,
            out: &Sender<anyhow::Result<Segment>>,
        ) -> bool {
            for s in speech {
                if self.stopped() {
                    return false;
                }
                let seg = self.transcribe(track, &s.pcm, s.start_ms);
                if matches!(&seg, Ok(seg) if seg.text.is_empty()) {
                    // A noise the VAD took for speech.
                    continue;
                }
                if out.send(seg).is_err() {
                    return false;
                }
            }
            true
        }

        fn transcribe(&self, track: Track, pcm: &[f32], start_ms: u64) -> anyhow::Result<Segment> {
            if pcm.is_empty() {
                return Ok(Segment::new(track, start_ms, 0, String::new()));
            }
            // An offline stream takes its audio once: it finishes the features on the first call, and
            // a second call throws inside sherpa-onnx (seen on the model suite). So the silence tail
            // goes on in the same call.
            let mut audio = Vec::with_capacity(pcm.len() + self.tail.len());
            audio.extend_from_slice(pcm);
            audio.extend_from_slice(&self.tail);
            let stream = self.recognizer.create_stream();
            stream.accept_waveform(SAMPLE_RATE as i32, &audio);
            self.recognizer.decode(&stream);
            let result = stream.get_result().ok_or_else(|| {
                anyhow!(
                    "sherpa-onnx gave no result for a {} ms {} segment at {} ms",
                    ms_of(pcm.len() as u64),
                    track.label(),
                    start_ms
                )
            })?;
            Ok(Segment::new(
                track,
                start_ms,
                pcm.len(),
                result.text.trim().to_string(),
            ))
        }
    }

    /// A Silero VAD as dictation's but with the meeting silence (VB M3) and no split of its own
    /// (VB H1), and a Cutter whose Segmenter uses the same silence, so its edge offsets hold. The
    /// token proves the libraries loaded first.
    fn lane(_libs: Sherpa, silero: &str) -> anyhow::Result<Lane> {
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(silero.to_string()),
                threshold: 0.5,
                min_silence_duration: MEETING_SILENCE_MS as f32 / 1000.0,
                min_speech_duration: MIN_SPEECH_MS as f32 / 1000.0,
                window_size: WINDOW as i32,
                max_speech_duration: VAD_MAX_SPEECH_S,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        };
        let vad = VoiceActivityDetector::create(&config, VAD_BUFFER_S)
            .ok_or_else(|| anyhow!("sherpa-onnx could not load Silero VAD from {silero}"))?;
        Ok(Lane {
            cutter: Cutter::new(),
            vad,
        })
    }
}

/// Cutting one track into speech segments from the VAD's per-window flag. Pure logic: the flag comes
/// from a closure, so the tests drive it without a model.
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
mod cut {
    use super::{ms_of, samples_of, CUT_SEARCH_MS, MAX_SEGMENT_MS, MEETING_SILENCE_MS};
    use crate::speech::vad::{Edge, Segmenter, MIN_SPEECH_MS, SAMPLE_RATE, WINDOW};

    /// The quiet window a long talk's cut looks for (20 ms), and the step between candidates (10 ms).
    const QUIET_WIN: u64 = 320;
    const QUIET_STEP: u64 = 160;

    /// Capture jitter up to this is ignored; a longer gap in a track's frames is filled with silence.
    const GAP_MS: u64 = 200;
    /// The most silence filled for one gap (long enough to close any speech); the rest of a longer
    /// gap only moves the clock on.
    const MAX_FILL_MS: u64 = 2_000;
    /// Audio kept while nobody speaks, so a segment can start before the VAD noticed it (t6's
    /// Segmenter moves a start back by MIN_SPEECH_MS and one window).
    const PREROLL: u64 = MIN_SPEECH_MS * SAMPLE_RATE / 1000 + 2 * WINDOW as u64;

    /// A cut segment: 16 kHz mono from `start_ms` on the meeting clock.
    pub(crate) struct Speech {
        pub(crate) start_ms: u64,
        pub(crate) pcm: Vec<f32>,
    }

    /// One track's cutter. Samples are counted from the track's first frame (filled gaps included);
    /// the Segmenter sees the same windows, so its times convert straight to sample numbers.
    pub(crate) struct Cutter {
        /// Meeting-clock time of the track's first sample, once a frame has arrived.
        base_ms: Option<u64>,
        /// Clock moves from gaps longer than MAX_FILL_MS that the VAD has passed.
        shift_ms: u64,
        /// A clock move waiting for the VAD to pass its gap's silence: (sample, ms).
        pending_shift: Option<(u64, u64)>,
        segmenter: Segmenter,
        /// The track's recent audio; `buf[0]` is sample `buf_start`.
        buf: Vec<f32>,
        buf_start: u64,
        /// Samples received, and samples the VAD has seen (whole windows).
        fed: u64,
        done: u64,
        /// First sample of the speech in progress.
        open: Option<u64>,
    }

    impl Cutter {
        pub(crate) fn new() -> Cutter {
            Cutter {
                base_ms: None,
                shift_ms: 0,
                pending_shift: None,
                segmenter: Segmenter::with_silence(MEETING_SILENCE_MS),
                buf: Vec::new(),
                buf_start: 0,
                fed: 0,
                done: 0,
                open: None,
            }
        }

        /// Adds one frame (16 kHz mono, `t_ms` on the meeting clock at its first sample) and runs each
        /// full VAD window through `detect`, which returns the VAD's "speech now" flag after that
        /// window. Returns the segments this frame closed.
        pub(crate) fn push(
            &mut self,
            t_ms: u64,
            pcm: &[f32],
            mut detect: impl FnMut(&[f32]) -> bool,
        ) -> Vec<Speech> {
            let base = *self.base_ms.get_or_insert(t_ms);
            let pending = self.pending_shift.map_or(0, |(_, ms)| ms);
            let expected = base + self.shift_ms + pending + ms_of(self.fed);
            if t_ms > expected + GAP_MS {
                let gap = t_ms - expected;
                let fill = gap.min(MAX_FILL_MS);
                let n = samples_of(fill);
                self.buf.resize(self.buf.len() + n as usize, 0.0);
                self.fed += n;
                if gap > fill {
                    self.pending_shift = Some((self.fed, pending + gap - fill));
                }
            }
            self.buf.extend_from_slice(pcm);
            self.fed += pcm.len() as u64;

            let window = WINDOW as u64;
            let mut out = Vec::new();
            while self.fed - self.done >= window {
                let at = (self.done - self.buf_start) as usize;
                let detected = detect(&self.buf[at..at + WINDOW]);
                self.done += window;
                match self.segmenter.window(detected) {
                    Some(Edge::Start { at_ms }) => {
                        self.open = Some(samples_of(at_ms).max(self.buf_start));
                    }
                    Some(Edge::End { at_ms }) => {
                        if let Some(open) = self.open.take() {
                            let end = samples_of(at_ms).clamp(open, self.done);
                            out.extend(self.cut(open, end));
                        }
                    }
                    None => {}
                }
                // A long talk is cut once it reaches MAX_SEGMENT_MS, at its quietest moment in the
                // last CUT_SEARCH_MS (a breath, not mid-word, VB M1), and goes on in a new segment
                // from that sample, so the pieces are back to back.
                if let Some(open) = self.open {
                    let at = open + samples_of(MAX_SEGMENT_MS);
                    if self.done >= at {
                        let cut_at = self.quietest(open, at);
                        out.extend(self.cut(open, cut_at));
                        self.open = Some(cut_at);
                    }
                }
                if let Some((at, ms)) = self.pending_shift {
                    if self.done >= at {
                        self.shift_ms += ms;
                        self.pending_shift = None;
                    }
                }
                self.trim();
            }
            out
        }

        /// The track ended (the meeting stopped): returns the speech in progress, then starts over, so
        /// a later frame begins the track again on its own time.
        pub(crate) fn finish(&mut self) -> Option<Speech> {
            let last = self.open.and_then(|open| self.cut(open, self.fed));
            *self = Cutter::new();
            last
        }

        fn cut(&self, start: u64, end: u64) -> Option<Speech> {
            (end > start).then(|| Speech {
                start_ms: self.time(start),
                pcm: self.buf[(start - self.buf_start) as usize..(end - self.buf_start) as usize]
                    .to_vec(),
            })
        }

        /// The middle of the quietest 20 ms window in the last `CUT_SEARCH_MS` before `at`, as a
        /// sample number in (open, at]. Ties go to the later window, so pieces stay long.
        fn quietest(&self, open: u64, at: u64) -> u64 {
            let from = at
                .saturating_sub(samples_of(CUT_SEARCH_MS))
                .max(open + QUIET_STEP);
            let mut best: Option<(f32, u64)> = None;
            let mut c = from;
            while c + QUIET_WIN <= at {
                let i = (c - self.buf_start) as usize;
                let energy: f32 = self.buf[i..i + QUIET_WIN as usize]
                    .iter()
                    .map(|s| s * s)
                    .sum();
                if best.is_none_or(|(e, _)| energy <= e) {
                    best = Some((energy, c + QUIET_WIN / 2));
                }
                c += QUIET_STEP;
            }
            best.map_or(at, |(_, mid)| mid)
        }

        /// A sample's time on the meeting clock.
        fn time(&self, sample: u64) -> u64 {
            self.base_ms.unwrap_or(0) + self.shift_ms + ms_of(sample)
        }

        /// Drops audio no segment can need: before the open segment, or before the pre-roll.
        fn trim(&mut self) {
            let keep = self
                .open
                .unwrap_or_else(|| self.done.saturating_sub(PREROLL));
            if keep > self.buf_start {
                self.buf.drain(..(keep - self.buf_start) as usize);
                self.buf_start = keep;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const WINDOW_MS: u64 = WINDOW as u64 * 1000 / SAMPLE_RATE;
        /// 20 ms frames, as the capture sends.
        const FRAME: usize = 320;
        /// How far a cut edge may land from the true speech edge.
        const SLACK_MS: u64 = 100;

        /// Stands in for Silero: the flag turns on after MIN_SPEECH_MS of loud windows and off after
        /// MEETING_SILENCE_MS of quiet ones.
        struct Lagged {
            on: bool,
            run_ms: u64,
        }

        impl Lagged {
            fn new() -> Lagged {
                Lagged {
                    on: false,
                    run_ms: 0,
                }
            }

            fn detect(&mut self, w: &[f32]) -> bool {
                let loud = w.iter().any(|s| s.abs() > 0.1);
                if loud == self.on {
                    self.run_ms = 0;
                } else {
                    self.run_ms += WINDOW_MS;
                    let need = if self.on {
                        MEETING_SILENCE_MS
                    } else {
                        MIN_SPEECH_MS
                    };
                    if self.run_ms >= need {
                        self.on = loud;
                        self.run_ms = 0;
                    }
                }
                self.on
            }
        }

        fn tone(ms: u64) -> Vec<f32> {
            (0..samples_of(ms))
                .map(|n| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * n as f32 / 16_000.0).sin())
                .collect()
        }

        fn silence(ms: u64) -> Vec<f32> {
            vec![0.0; samples_of(ms) as usize]
        }

        /// Pushes `audio` in 20 ms frames from `t0_ms`.
        fn run(cutter: &mut Cutter, vad: &mut Lagged, t0_ms: u64, audio: &[f32]) -> Vec<Speech> {
            let mut out = Vec::new();
            for (i, frame) in audio.chunks(FRAME).enumerate() {
                out.extend(cutter.push(t0_ms + 20 * i as u64, frame, |w| vad.detect(w)));
            }
            out
        }

        fn end_ms(s: &Speech) -> u64 {
            s.start_ms + ms_of(s.pcm.len() as u64)
        }

        fn near(got: u64, want: u64) -> bool {
            got.abs_diff(want) <= SLACK_MS
        }

        #[test]
        fn three_utterances_give_three_segments_on_the_meeting_clock() {
            let audio = [
                silence(600),
                tone(1000),
                silence(1200),
                tone(1500),
                silence(1200),
                tone(800),
                silence(1000),
            ]
            .concat();
            let segs = run(&mut Cutter::new(), &mut Lagged::new(), 10_000, &audio);
            let want = [(10_600, 11_600), (12_800, 14_300), (15_500, 16_300)];
            assert_eq!(segs.len(), 3);
            for (s, (start, end)) in segs.iter().zip(want) {
                assert!(near(s.start_ms, start), "start {} want {start}", s.start_ms);
                assert!(near(end_ms(s), end), "end {} want {end}", end_ms(s));
            }
        }

        #[test]
        fn long_talk_is_cut_every_30s() {
            let audio = [silence(500), tone(70_000), silence(1000)].concat();
            let segs = run(&mut Cutter::new(), &mut Lagged::new(), 0, &audio);
            assert_eq!(segs.len(), 3);
            for pair in segs.windows(2) {
                assert_eq!(
                    pair[1].start_ms,
                    end_ms(&pair[0]),
                    "segments are back to back"
                );
            }
            // Cut within the last CUT_SEARCH_MS before 30 s, never past it.
            let shortest = samples_of(MAX_SEGMENT_MS - CUT_SEARCH_MS);
            for s in &segs[..2] {
                let n = s.pcm.len() as u64;
                assert!(n >= shortest && n <= samples_of(MAX_SEGMENT_MS), "{n}");
            }
            assert!(near(segs[0].start_ms, 500));
            assert!(near(end_ms(&segs[2]), 70_500));
        }

        // VB M1: a long talk is cut at its quietest moment near 30 s (a breath), not mid-word.
        #[test]
        fn long_talk_is_cut_at_a_breath() {
            // 27 s of talk, a 100 ms breath (too short to end the segment), then 10 s more.
            let audio = [
                silence(500),
                tone(27_000),
                silence(100),
                tone(10_000),
                silence(1000),
            ]
            .concat();
            let segs = run(&mut Cutter::new(), &mut Lagged::new(), 0, &audio);
            assert_eq!(segs.len(), 2, "one cut, at the breath");
            let cut = end_ms(&segs[0]);
            assert!((27_500..=27_600).contains(&cut), "cut at {cut} ms");
            assert_eq!(segs[1].start_ms, cut, "back to back");
            assert!(near(end_ms(&segs[1]), 37_600), "{}", end_ms(&segs[1]));
        }

        #[test]
        fn finish_closes_open_speech_and_starts_over() {
            let mut cutter = Cutter::new();
            let mut vad = Lagged::new();
            let open = [silence(500), tone(1000)].concat();
            assert!(run(&mut cutter, &mut vad, 0, &open).is_empty());
            let last = cutter.finish().expect("the speech in progress");
            assert!(near(last.start_ms, 500));
            assert_eq!(end_ms(&last), 1500, "runs to the last sample pushed");
            assert!(cutter.finish().is_none(), "nothing left after finishing");

            // The track starts again on the next frame's time.
            let mut vad = Lagged::new();
            let again = [silence(500), tone(1000), silence(1000)].concat();
            let segs = run(&mut cutter, &mut vad, 50_000, &again);
            assert_eq!(segs.len(), 1);
            assert!(near(segs[0].start_ms, 50_500), "{}", segs[0].start_ms);
        }

        #[test]
        fn gap_in_frames_keeps_the_meeting_clock() {
            let mut cutter = Cutter::new();
            let mut vad = Lagged::new();
            let first = [silence(500), tone(500), silence(1000)].concat();
            let mut segs = run(&mut cutter, &mut vad, 0, &first);
            // Capture drops out for 8 s, then speech resumes at 10.5 s.
            let second = [silence(500), tone(1000), silence(1000)].concat();
            segs.extend(run(&mut cutter, &mut vad, 10_000, &second));
            assert_eq!(segs.len(), 2);
            assert!(near(segs[0].start_ms, 500), "{}", segs[0].start_ms);
            assert!(near(segs[1].start_ms, 10_500), "{}", segs[1].start_ms);
            assert!(near(end_ms(&segs[1]), 11_500), "{}", end_ms(&segs[1]));
        }

        #[test]
        fn small_jitter_is_not_filled() {
            let mut cutter = Cutter::new();
            let frame = silence(20);
            cutter.push(0, &frame, |_| false);
            // 100 ms late: within GAP_MS, so no silence is added.
            cutter.push(120, &frame, |_| false);
            assert_eq!(cutter.fed, 2 * FRAME as u64);
            // 1 s late: filled.
            cutter.push(1_140, &frame, |_| false);
            assert_eq!(cutter.fed, 3 * FRAME as u64 + samples_of(1_100));
        }

        #[test]
        fn silence_gives_nothing_and_keeps_little() {
            let mut cutter = Cutter::new();
            let segs = run(&mut cutter, &mut Lagged::new(), 0, &silence(60_000));
            assert!(segs.is_empty());
            assert!(
                (cutter.buf.len() as u64) <= PREROLL + WINDOW as u64 + FRAME as u64,
                "buffer holds {} samples",
                cutter.buf.len()
            );
            assert!(cutter.finish().is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(track: Track, start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            track,
            start_ms,
            end_ms,
            text: text.into(),
            bleed: false,
        }
    }

    #[test]
    fn track_labels_match_the_audio_files() {
        assert_eq!(Track::Mic.label(), "mic");
        assert_eq!(Track::Call.label(), "call");
        assert_eq!(Track::ALL, [Track::Mic, Track::Call]);
    }

    #[test]
    fn segment_times_come_from_the_samples() {
        let s = Segment::new(Track::Call, 5_000, 16_000, "hello".into());
        assert_eq!((s.start_ms, s.end_ms), (5_000, 6_000));
        assert!(!s.bleed, "the core's wiring sets bleed");
        assert_eq!(Segment::new(Track::Mic, 7, 0, String::new()).end_ms, 7);
        assert_eq!(ms_of(samples_of(1234)), 1234);
    }

    #[test]
    fn merge_orders_both_tracks_and_drops_empty() {
        let mic = vec![
            seg(Track::Mic, 3_000, 4_000, "third"),
            seg(Track::Mic, 1_000, 2_000, "first, mic wins the tie"),
            seg(Track::Mic, 5_000, 5_500, "  "),
        ];
        let call = vec![
            seg(Track::Call, 1_000, 2_000, "first, call"),
            seg(Track::Call, 2_500, 2_900, "second"),
            seg(Track::Call, 6_000, 6_100, ""),
        ];
        let out = merge(mic.into_iter().chain(call));
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            ["first, mic wins the tie", "first, call", "second", "third"]
        );
    }

    // VB M4: only 16 kHz audio is taken.
    #[test]
    fn only_16khz_is_taken() {
        assert!(check_rate(16_000).is_ok());
        let err = check_rate(48_000).unwrap_err().to_string();
        assert!(err.contains("16000") && err.contains("48000"), "{err}");
    }

    // VB: a missing model is named before anything loads.
    #[test]
    fn missing_model_is_named() {
        let empty =
            std::env::temp_dir().join(format!("whisper-no-meeting-model-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let err = model_files(&empty).unwrap_err().to_string();
        std::fs::remove_dir_all(&empty).ok();
        assert!(err.contains("encoder.int8.onnx"), "{err}");
    }

    #[cfg(not(feature = "sherpa"))]
    #[test]
    fn start_without_the_engine_says_so() {
        // The model files come first; with them missing, that is the message.
        let err = Transcriber::start(Path::new("models"))
            .err()
            .expect("no engine in this build")
            .to_string();
        assert!(err.contains("missing") || err.contains("sherpa"), "{err}");
    }
}
