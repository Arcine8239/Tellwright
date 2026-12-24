//! One live meeting: its capture, the two audio tracks on disk, and its clock.

use crate::audio::Frame;
use crate::ipc::meeting::CaptureSource;
use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Which side of the call a frame is from: the user's mic, or the call's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Mic,
    Call,
}

/// What a capture is recording: the call's browser or everything but Whisper, and whether the mic
/// has echo cancellation. Kept on the meeting and shown (Verification B H1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureInfo {
    pub source: CaptureSource,
    pub echo_cancelled: bool,
    /// Whether the user's mic is recorded; without one the call alone is (M3).
    pub mic: bool,
    /// The name of the mic recorded, when Windows gives one (decision 78 (d)).
    pub mic_name: Option<String>,
    /// The mic picked in Settings wasn't there, so the Windows default was recorded instead.
    pub mic_fallback: bool,
    /// Windows' privacy switches deny desktop apps the mic, so it wasn't opened (vc-hunt-M8).
    pub mic_blocked: bool,
}

/// The meeting's audio source: `capture::LiveCapture` (t7 Task 1's `Loopback` on the call's browser
/// plus the echo-cancelled `MicAec`); tests replay frames.
pub trait Capture: Send {
    /// Starts sending 16 kHz mono frames until `stop`, `t_ms` in ms since `origin`: the meeting's
    /// start, shared by both tracks and the reader events.
    /// `call_lost` is told when the call can no longer be heard: the recorded browser closed.
    /// `mic_changed` is told when the mic stops mid-meeting (vc-hunt-H1).
    fn start(
        &mut self,
        target_pid: Option<u32>,
        origin: Instant,
        frames: Sender<(Track, Frame)>,
        call_lost: CallLost,
        mic_changed: MicChanged,
    ) -> anyhow::Result<CaptureInfo>;
    fn stop(&mut self);
}

/// Records nothing. Until t7 Task 8 plugs in the real capture, a meeting still takes notes and flags.
pub struct NoCapture;

impl Capture for NoCapture {
    fn start(
        &mut self,
        _target_pid: Option<u32>,
        _origin: Instant,
        _frames: Sender<(Track, Frame)>,
        _call_lost: CallLost,
        _mic_changed: MicChanged,
    ) -> anyhow::Result<CaptureInfo> {
        Ok(CaptureInfo {
            source: CaptureSource::None,
            echo_cancelled: false,
            mic: false,
            mic_name: None,
            mic_fallback: false,
            mic_blocked: false,
        })
    }
    fn stop(&mut self) {}
}

/// Keeps work mode on while a meeting runs (the 30-minute idle timer must not end a meeting).
pub trait WorkHold: Send + Sync {
    fn hold(&self);
    fn release(&self);
}

/// No work mode to hold: the app had none to give (`service` logs it).
pub struct NoHold;

impl WorkHold for NoHold {
    fn hold(&self) {}
    fn release(&self) {}
}

/// The app's work mode, held as "meeting" while a meeting records and while its summary runs
/// (t7-3-vb-xbranch), so the idle timer can't turn it off mid-call.
pub struct WorkModeHold(pub crate::workmode::WorkMode);

impl WorkHold for WorkModeHold {
    fn hold(&self) {
        self.0.hold("meeting");
    }
    fn release(&self) {
        self.0.release("meeting");
    }
}

pub const SAMPLE_RATE: u32 = 16_000;
pub(crate) const FLUSH_EVERY: Duration = Duration::from_secs(1);

/// The meeting's audio files: `<audio dir>/mic.wav` and `call.wav`.
pub fn wav_paths(audio_dir: &Path) -> (PathBuf, PathBuf) {
    (audio_dir.join("mic.wav"), audio_dir.join("call.wav"))
}

/// How much audio a meeting's tracks hold, in ms, by their headers (flushed every second, so a crash
/// keeps all but the last second of it): the longer track; `None` when neither can be read
/// (vb-hunt-cr-M1, L3).
pub fn recorded_ms(audio_dir: &Path) -> Option<u64> {
    let (mic, call) = wav_paths(audio_dir);
    [mic, call]
        .iter()
        .filter_map(|p| hound::WavReader::open(p).ok())
        .map(|r| u64::from(r.duration()) * 1000 / u64::from(r.spec().sample_rate.max(1)))
        .max()
}

/// When a meeting's tracks were last written, if either is there (vb-hunt-cr-M1).
pub fn last_written(audio_dir: &Path) -> Option<std::time::SystemTime> {
    let (mic, call) = wav_paths(audio_dir);
    [mic, call]
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .max()
}

/// Where a track's samples go: a file on disk, or in tests one that fails (vc-hunt-M4).
pub trait TrackFile: std::io::Write + std::io::Seek + Send {
    /// A second handle on the file, to sync it to disk once the track is finished
    /// (vb-hunt-cr-L5); `None` for a track with no file on disk (a test's).
    fn sync_handle(&self) -> std::io::Result<Option<std::fs::File>> {
        Ok(None)
    }
}

impl TrackFile for std::fs::File {
    fn sync_handle(&self) -> std::io::Result<Option<std::fs::File>> {
        self.try_clone().map(Some)
    }
}

/// Opens a track's file: `disk_track`, unless a test gives one that fails.
pub type OpenTrack =
    std::sync::Arc<dyn Fn(&Path) -> std::io::Result<Box<dyn TrackFile>> + Send + Sync>;

/// The recorder couldn't write a track (vc-hunt-M4), with the io error's kind: no path, no audio.
pub type RecordingFailed = std::sync::Arc<dyn Fn(std::io::ErrorKind) + Send + Sync>;

/// A track's file on disk.
pub fn disk_track(path: &Path) -> std::io::Result<Box<dyn TrackFile>> {
    Ok(Box::new(std::fs::File::create(path)?))
}

type Wav = hound::WavWriter<std::io::BufWriter<Box<dyn TrackFile>>>;

/// A track's writer, and a second handle on its file to sync it to disk once it is finished
/// (vb-hunt-cr-L5): `None` for a test's track with no file on disk.
fn wav(path: &Path, open: &OpenTrack) -> anyhow::Result<(Wav, Option<std::fs::File>)> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let file = open(path).with_context(|| format!("creating {}", path.display()))?;
    let sync = file
        .sync_handle()
        .with_context(|| format!("opening {}", path.display()))?;
    let w = hound::WavWriter::new(std::io::BufWriter::new(file), spec)
        .with_context(|| format!("creating {}", path.display()))?;
    Ok((w, sync))
}

/// The io error's kind under a recorder error: all the app is told of it (vc-hunt-M4).
fn io_kind(e: &anyhow::Error) -> std::io::ErrorKind {
    e.chain()
        .find_map(|c| match c.downcast_ref::<hound::Error>() {
            Some(hound::Error::IoError(io)) => Some(io.kind()),
            _ => c.downcast_ref::<std::io::Error>().map(|io| io.kind()),
        })
        .unwrap_or(std::io::ErrorKind::Other)
}

fn write(w: &mut Wav, pcm: &[f32]) -> hound::Result<()> {
    for s in pcm {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    Ok(())
}

/// Watches for a call track that stays silent while the mic hears speech: the wrong browser, or one
/// that closed or restarted, is being recorded (Verification B M1). Judged over each 20 s of mic
/// audio (the mic always flows; a silent loopback may send nothing at all); says so once. Only a
/// call track with no sound for the last `HEARD_MEMORY_MS` counts, over two windows in a row, so
/// presenting to a quiet room for a while or waiting for others to join isn't taken for it
/// (Verification B M-4), while a browser that crashed or restarted mid-call is still caught once
/// its sound has been gone that long (F1).
#[derive(Default)]
pub(crate) struct CallSilence {
    mic_ms: u64,
    mic_loud_ms: u64,
    call_peak: f32,
    /// Mic time since the call track last had sound; `None` until it first has.
    since_heard_ms: Option<u64>,
    /// Windows in a row that looked like a silent call.
    strikes: u8,
    told: bool,
}

/// How long the call track's last sound vouches for the capture: within it, a quiet call is the
/// other side listening, not a broken capture. Ten minutes covers presenting or demoing to a muted
/// room (VB C-1, lead ruling); a closed browser is caught at once by its exit instead
/// (`capture::Sources::watch_exit`).
const HEARD_MEMORY_MS: u64 = 600_000;

/// Windows in a row of a silent call under speech before it is told.
const SILENT_WINDOWS: u8 = 2;

const SILENCE_WINDOW_MS: u64 = 20_000;
/// Speech on the mic: an RMS level well above room noise, for at least this much of the window.
const SPEECH_RMS: f32 = 0.02;
const SPEECH_MS: u64 = 5_000;
/// The call track counts as silent below this peak.
const SILENT_PEAK: f32 = 1e-4;

impl CallSilence {
    /// Takes one frame; true the first time a window shows a silent call while the mic hears speech.
    pub(crate) fn observe(&mut self, track: Track, pcm: &[f32]) -> bool {
        match track {
            Track::Call => {
                let peak = pcm.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                self.call_peak = self.call_peak.max(peak);
                if peak >= SILENT_PEAK {
                    self.since_heard_ms = Some(0);
                }
                false
            }
            Track::Mic => {
                let ms = pcm.len() as u64 * 1000 / SAMPLE_RATE as u64;
                self.mic_ms += ms;
                if let Some(since) = &mut self.since_heard_ms {
                    *since = since.saturating_add(ms);
                }
                if !pcm.is_empty() {
                    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt();
                    if rms > SPEECH_RMS {
                        self.mic_loud_ms += ms;
                    }
                }
                if self.mic_ms < SILENCE_WINDOW_MS {
                    return false;
                }
                let vouched = self.since_heard_ms.is_some_and(|ms| ms < HEARD_MEMORY_MS);
                let silent_call =
                    !vouched && self.call_peak < SILENT_PEAK && self.mic_loud_ms >= SPEECH_MS;
                // Saturating: a long silent meeting never overflows the count (F2).
                let strikes = if silent_call {
                    self.strikes.saturating_add(1)
                } else {
                    0
                };
                *self = CallSilence {
                    since_heard_ms: self.since_heard_ms,
                    strikes,
                    told: self.told,
                    ..CallSilence::default()
                };
                if strikes >= SILENT_WINDOWS && !self.told {
                    self.told = true;
                    return true;
                }
                false
            }
        }
    }
}

/// Told when the call can't be heard: its track silent while the mic hears speech, or the recorded
/// browser closed. The meeting keeps it and the UI says so, softly (VB C-1).
pub type CallLost = std::sync::Arc<dyn Fn() + Send + Sync>;

/// What happened to the user's mic mid-meeting, `at_ms` on the meeting clock (vc-hunt-H1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicChange {
    /// Its stream stopped: the mic was unplugged, or a Bluetooth headset dropped. Nothing of the
    /// user's voice is recorded from here.
    Lost { at_ms: u64 },
    /// A mic opened again (the Windows default): the user's voice is recorded from here. vc-mrec-M2:
    /// the mic it opened, as Windows names it, and whether it has echo cancellation.
    Back {
        at_ms: u64,
        name: Option<String>,
        echo_cancelled: bool,
    },
}

/// Told of each `MicChange`, on the capture's own thread.
pub type MicChanged = std::sync::Arc<dyn Fn(MicChange) + Send + Sync>;

/// What the recorder says of the mic's exact zeros (vc-hunt-M8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicQuiet {
    /// Only exact zeros for a silent take; `all_so_far` when the mic has sent no sound at all.
    Silent { all_so_far: bool },
    /// Sound again after a told silence (vb-mrec-M1).
    Heard,
}

/// Told of each `MicQuiet`, on the recorder's thread.
pub type MicQuietTold = std::sync::Arc<dyn Fn(MicQuiet) + Send + Sync>;

/// Told the meeting's sound level (RMS, 0 to 1), at most every `LEVEL_EVERY`, while it records.
pub type LevelTold = std::sync::Arc<dyn Fn(f32) + Send + Sync>;

const LEVEL_EVERY: Duration = Duration::from_millis(100);

/// The loudest frame of either track since the last one told: what the notepad's line draws.
#[derive(Default)]
struct LevelMeter {
    peak: f32,
    told: Option<Instant>,
}

impl LevelMeter {
    fn observe(&mut self, pcm: &[f32], now: Instant) -> Option<f32> {
        if !pcm.is_empty() {
            let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt();
            self.peak = self.peak.max(rms.min(1.0));
        }
        if self
            .told
            .is_some_and(|t| now.duration_since(t) < LEVEL_EVERY)
        {
            return None;
        }
        self.told = Some(now);
        Some(std::mem::take(&mut self.peak))
    }
}

/// Who a live meeting tells what its recording hears; each is optional (tests leave them out).
#[derive(Clone, Default)]
pub struct Told {
    /// The call track went silent while the mic heard speech (VB M1).
    pub silent_call: Option<CallLost>,
    /// The mic was lost mid-meeting, or came back (vc-hunt-H1).
    pub mic: Option<MicChanged>,
    /// The mic has sent only exact zeros for a silent take, or sound again (vc-hunt-M8).
    pub mic_silent: Option<MicQuietTold>,
    /// A track couldn't be written, so the recording stopped (vc-hunt-M4): told at once, on the
    /// recorder's thread, with the error's kind.
    pub failed: Option<RecordingFailed>,
    /// How each track's file is opened: on disk (`None`), or in tests one that fails.
    pub open_track: Option<OpenTrack>,
    /// The sound level, for the notepad's line.
    pub level: Option<LevelTold>,
}

/// Watches the mic track for nothing but exact zeros (vc-hunt-M8): a muted mic, or Windows' privacy
/// switch feeding silence instead of refusing the stream. A run of exact zeros as long as
/// dictation's silent take (`SILENT_TAKE_MIN`), at the meeting's start or later (vc-mrec-L2), is
/// told once; sound ends the run, is told too, and lets a later one be told. Only a run before any
/// sound is the whole recording's (vb-mrec-M1). It never stops the recording.
///
/// Padding isn't the mic: the first mic frame (the capture clock's padding up to the mic's first
/// packet) is left out, and a zero frame longer than `PAD_MIN` (the clocks pad gaps over 100 ms;
/// a device packet is about 10 ms) ends the run without adding to it.
#[derive(Default)]
struct MicZeros {
    /// Exact zeros in a row, in samples.
    run: u64,
    started: bool,
    told: bool,
    /// The mic has sent sound.
    heard: bool,
}

/// A zero frame longer than this many samples (100 ms) is a clock's padding.
const PAD_MIN: usize = 1_600;

impl MicZeros {
    /// Takes one mic frame; says when the mic has just sent only zeros for a silent take, or
    /// sound again after that.
    fn observe(&mut self, pcm: &[f32]) -> Option<MicQuiet> {
        self.heard |= pcm.iter().any(|&s| s != 0.0);
        if !std::mem::replace(&mut self.started, true) {
            return None;
        }
        let zeros = pcm.iter().rev().take_while(|&&s| s == 0.0).count();
        if zeros < pcm.len() {
            // Sound: a new run starts after it.
            self.run = zeros as u64;
            return std::mem::take(&mut self.told).then_some(MicQuiet::Heard);
        }
        if pcm.len() > PAD_MIN {
            self.run = 0;
            return None;
        }
        self.run += pcm.len() as u64;
        let silent_take =
            crate::audio::mic::SILENT_TAKE_MIN.as_millis() as u64 * u64::from(SAMPLE_RATE) / 1000;
        if self.told || self.run < silent_take {
            return None;
        }
        self.told = true;
        Some(MicQuiet::Silent {
            all_so_far: !self.heard,
        })
    }
}

/// Writes the two tracks as frames arrive. Flushes the WAV headers every second, so a crash keeps
/// what was recorded (Review Focus 4).
fn record(
    rx: Receiver<(Track, Frame)>,
    mut mic: Wav,
    mut call: Wav,
    files: [Option<std::fs::File>; 2],
    flush_every: Duration,
    told: Told,
) -> anyhow::Result<()> {
    let (on_silent_call, on_mic_silent, on_level) = (told.silent_call, told.mic_silent, told.level);
    // The first frame is flushed at once, so even a crash in the first second keeps audio.
    let mut flushed: Option<Instant> = None;
    let mut silence = CallSilence::default();
    let mut zeros = MicZeros::default();
    let mut meter = LevelMeter::default();
    for (track, frame) in rx {
        if let Some(tell) = &on_level {
            if let Some(level) = meter.observe(&frame.pcm, Instant::now()) {
                tell(level);
            }
        }
        if silence.observe(track, &frame.pcm) {
            log::warn!("meeting: the call audio is silent while the mic hears speech");
            if let Some(tell) = &on_silent_call {
                tell();
            }
        }
        if let Some(quiet) = (track == Track::Mic)
            .then(|| zeros.observe(&frame.pcm))
            .flatten()
        {
            if quiet != MicQuiet::Heard {
                log::warn!("meeting: the mic sends only silence (exact zeros); still recording");
            }
            if let Some(tell) = &on_mic_silent {
                tell(quiet);
            }
        }
        let w = match track {
            Track::Mic => &mut mic,
            Track::Call => &mut call,
        };
        write(w, &frame.pcm)?;
        if flushed.is_none_or(|t| t.elapsed() >= flush_every) {
            mic.flush()?;
            call.flush()?;
            flushed = Some(Instant::now());
        }
    }
    mic.finalize()?;
    call.finalize()?;
    // On disk when the stop returns, not just in Windows' cache; only here, not at each 1 s flush,
    // which would sync the disk every second (vb-hunt-cr-L5).
    for f in files.iter().flatten() {
        if let Err(e) = f.sync_all() {
            log::warn!("meeting: a track wasn't synced to disk: {e}");
        }
    }
    Ok(())
}

/// A live meeting's capture and recorder. `stop` ends both; dropping it without `stop` (a crash)
/// leaves the files as last flushed.
pub struct Session {
    capture: Box<dyn Capture>,
    info: CaptureInfo,
    tx: Option<Sender<(Track, Frame)>>,
    recorder: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Session {
    /// Starts recording into `audio_dir` and starts `capture` on the call's browser.
    pub fn start(
        capture: Box<dyn Capture>,
        target_pid: Option<u32>,
        audio_dir: &Path,
    ) -> anyhow::Result<Session> {
        Session::start_with(
            capture,
            target_pid,
            Instant::now(),
            audio_dir,
            FLUSH_EVERY,
            None,
        )
    }

    /// `start`, with the meeting's origin (its clock's zero), how often the WAV headers are flushed
    /// (tests flush every frame), and who to tell when the call track goes silent under speech.
    pub fn start_with(
        capture: Box<dyn Capture>,
        target_pid: Option<u32>,
        origin: Instant,
        audio_dir: &Path,
        flush_every: Duration,
        on_silent_call: Option<CallLost>,
    ) -> anyhow::Result<Session> {
        let told = Told {
            silent_call: on_silent_call,
            ..Told::default()
        };
        Session::start_told(capture, target_pid, origin, audio_dir, flush_every, told)
    }

    /// `start_with`, telling `told` everything the recording hears.
    pub fn start_told(
        mut capture: Box<dyn Capture>,
        target_pid: Option<u32>,
        origin: Instant,
        audio_dir: &Path,
        flush_every: Duration,
        told: Told,
    ) -> anyhow::Result<Session> {
        let (on_silent_call, on_mic_silent) = (told.silent_call, told.mic_silent);
        let on_failed = told.failed;
        let hearing = Told {
            silent_call: on_silent_call.clone(),
            mic_silent: on_mic_silent,
            level: told.level,
            ..Told::default()
        };
        let open: OpenTrack = told
            .open_track
            .unwrap_or_else(|| std::sync::Arc::new(disk_track));
        std::fs::create_dir_all(audio_dir)
            .with_context(|| format!("creating {}", audio_dir.display()))?;
        let (mic_path, call_path) = wav_paths(audio_dir);
        let ((mic, mic_file), (call, call_file)) =
            (wav(&mic_path, &open)?, wav(&call_path, &open)?);
        let files = [mic_file, call_file];
        let (tx, rx) = crossbeam_channel::unbounded();
        let call_lost: CallLost = on_silent_call
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        let recorder = std::thread::Builder::new()
            .name("meeting-recorder".into())
            .spawn(move || {
                let recorded = record(rx, mic, call, files, flush_every, hearing);
                // A write error ends the loop at once; the files keep what was written
                // (vc-hunt-M4).
                if let (Err(e), Some(tell)) = (&recorded, &on_failed) {
                    tell(io_kind(e));
                }
                recorded
            })?;
        let mic_changed: MicChanged = told.mic.unwrap_or_else(|| std::sync::Arc::new(|_| {}));
        let info = capture.start(target_pid, origin, tx.clone(), call_lost, mic_changed)?;
        Ok(Session {
            capture,
            info,
            tx: Some(tx),
            recorder: Some(recorder),
        })
    }

    /// What the capture is recording.
    pub fn capture_info(&self) -> CaptureInfo {
        self.info.clone()
    }

    /// Stops the capture and finishes both WAV files.
    pub fn stop(mut self) -> anyhow::Result<()> {
        self.capture.stop();
        self.tx.take();
        match self.recorder.take().map(|r| r.join()) {
            Some(Ok(result)) => result,
            Some(Err(_)) => anyhow::bail!("the meeting recorder crashed"),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A capture that replays fixed frames at start, like the WAV-fixture replay the plan names.
    pub struct ReplayCapture {
        pub frames: Vec<(Track, Frame)>,
        pub started_with: std::sync::Arc<std::sync::Mutex<Option<Option<u32>>>>,
        /// The origin it was started with.
        pub origin: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
        /// What it reports it records.
        pub info: CaptureInfo,
        /// When set, the frames are sent from a thread of their own once it opens (a test holds
        /// something first), not at start.
        pub gate: Option<Receiver<()>>,
        /// The call-lost hook it was started with, for a test to fire as a closing browser would.
        pub lost: std::sync::Arc<std::sync::Mutex<Option<CallLost>>>,
        /// What it says of the mic at start, in order (an unplugged mic, one that came back).
        pub mic_changes: Vec<MicChange>,
    }

    impl ReplayCapture {
        pub fn tone(ms: u64) -> Self {
            let n = (SAMPLE_RATE as u64 * ms / 1000) as usize;
            let pcm: Vec<f32> = (0..n)
                .map(|i| {
                    (i as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin() * 0.5
                })
                .collect();
            ReplayCapture {
                frames: vec![
                    (
                        Track::Mic,
                        Frame {
                            t_ms: 0,
                            pcm: pcm.clone(),
                        },
                    ),
                    (Track::Call, Frame { t_ms: 0, pcm }),
                ],
                started_with: Default::default(),
                origin: Default::default(),
                info: CaptureInfo {
                    source: CaptureSource::Browser,
                    echo_cancelled: true,
                    mic: true,
                    mic_name: None,
                    mic_fallback: false,
                    mic_blocked: false,
                },
                gate: None,
                lost: Default::default(),
                mic_changes: Vec::new(),
            }
        }
    }

    impl Capture for ReplayCapture {
        fn start(
            &mut self,
            target_pid: Option<u32>,
            origin: Instant,
            frames: Sender<(Track, Frame)>,
            call_lost: CallLost,
            mic_changed: MicChanged,
        ) -> anyhow::Result<CaptureInfo> {
            *self.lost.lock().unwrap() = Some(call_lost);
            *self.started_with.lock().unwrap() = Some(target_pid);
            *self.origin.lock().unwrap() = Some(origin);
            let replay = std::mem::take(&mut self.frames);
            match self.gate.take() {
                Some(gate) => {
                    std::thread::spawn(move || {
                        if gate.recv().is_ok() {
                            for f in replay {
                                let _ = frames.send(f);
                            }
                        }
                    });
                }
                None => {
                    // A recorder a write error stopped has gone (vc-hunt-M4): a real capture
                    // doesn't fail for that, so neither does this one.
                    for f in replay {
                        let _ = frames.send(f);
                    }
                }
            }
            for m in self.mic_changes.drain(..) {
                mic_changed(m);
            }
            Ok(self.info.clone())
        }
        fn stop(&mut self) {}
    }

    fn samples(path: &Path) -> usize {
        hound::WavReader::open(path).unwrap().len() as usize
    }

    /// A track file with no room left: every write fails as a full disk's does (vc-hunt-M4).
    struct FullDisk;

    impl std::io::Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TrackFile for FullDisk {}

    impl std::io::Seek for FullDisk {
        fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
            Ok(0)
        }
    }

    /// Opens `mic.wav` on a full disk, and `call.wav` on the real one.
    pub(crate) fn mic_on_a_full_disk() -> OpenTrack {
        std::sync::Arc::new(|path: &Path| {
            if path.ends_with("mic.wav") {
                Ok(Box::new(FullDisk) as Box<dyn TrackFile>)
            } else {
                disk_track(path)
            }
        })
    }

    /// vc-hunt-M4: a track that can't be written ends the recording at once, and says so with the
    /// error's kind only (nothing of the audio); what the other track wrote is kept.
    #[test]
    fn a_write_error_is_told_at_once_with_its_kind_and_the_written_audio_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut capture = ReplayCapture::tone(100);
        // The call's frame first, then the mic's.
        capture.frames.reverse();
        let kinds = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let told = kinds.clone();
        let failed: RecordingFailed = std::sync::Arc::new(move |k| told.lock().unwrap().push(k));
        let s = Session::start_told(
            Box::new(capture),
            None,
            Instant::now(),
            dir.path(),
            Duration::ZERO,
            Told {
                open_track: Some(mic_on_a_full_disk()),
                failed: Some(failed),
                ..Told::default()
            },
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while kinds.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Told while the meeting still runs, not at its stop.
        let full = std::io::ErrorKind::StorageFull;
        assert_eq!(*kinds.lock().unwrap(), vec![full]);
        assert!(
            s.stop().is_err(),
            "the stop still says the audio wasn't all saved"
        );
        assert_eq!(*kinds.lock().unwrap(), vec![full], "told once");
        let (_, call) = wav_paths(dir.path());
        assert_eq!(
            samples(&call),
            1_600,
            "the call written before the error is kept"
        );
    }

    #[test]
    fn records_both_tracks_to_wav() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::start(Box::new(ReplayCapture::tone(250)), Some(42), dir.path()).unwrap();
        s.stop().unwrap();
        let (mic, call) = wav_paths(dir.path());
        assert_eq!(samples(&mic), 4000);
        assert_eq!(samples(&call), 4000);
    }

    #[test]
    fn a_crash_keeps_what_was_flushed() {
        let dir = tempfile::tempdir().unwrap();
        let capture = Box::new(ReplayCapture::tone(100));
        let s = Session::start_with(
            capture,
            None,
            Instant::now(),
            dir.path(),
            Duration::ZERO,
            None,
        )
        .unwrap();
        // Simulates the app dying: the session is leaked, never stopped or finalized.
        std::mem::forget(s);
        let (mic, call) = wav_paths(dir.path());
        assert_eq!(
            flushed_samples(&mic),
            1600,
            "the mic audio survives a crash"
        );
        assert_eq!(flushed_samples(&call), 1600, "and the call audio");
    }

    /// Samples in a WAV as its header says, waiting up to 2 s for the recorder thread to flush.
    pub fn flushed_samples(path: &Path) -> usize {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let n = hound::WavReader::open(path)
                .map(|r| r.len() as usize)
                .unwrap_or(0);
            if n > 0 || Instant::now() > until {
                return n;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn tone(ms: u64, level: f32) -> Vec<f32> {
        (0..SAMPLE_RATE as u64 * ms / 1000)
            .map(|i| (i as f32 * 0.3).sin() * level)
            .collect()
    }

    /// VB M1: a call track that stays silent while the mic hears speech is told, once.
    #[test]
    fn the_level_is_the_loudest_frame_told_ten_times_a_second_at_most() {
        let mut meter = LevelMeter::default();
        let at = Instant::now();
        let ms = |n| at + Duration::from_millis(n);
        assert_eq!(meter.observe(&[0.0; 160], at), Some(0.0));
        assert_eq!(meter.observe(&[0.5; 160], ms(30)), None);
        assert_eq!(meter.observe(&[0.1; 160], ms(60)), None);
        let loud = meter.observe(&[0.0; 160], ms(100)).unwrap();
        assert!((loud - 0.5).abs() < 1e-4, "{loud}");
        assert_eq!(meter.observe(&[], ms(200)), Some(0.0));
    }

    #[test]
    fn a_silent_call_under_speech_is_told_once() {
        let mut w = CallSilence::default();
        let mut told = 0;
        for _ in 0..60 {
            told += w.observe(Track::Call, &[0.0; 16_000]) as usize;
            told += w.observe(Track::Mic, &tone(1_000, 0.3)) as usize;
        }
        assert_eq!(told, 1, "once, not every window");
    }

    #[test]
    fn a_live_call_or_a_quiet_room_is_not_told() {
        let mut call_heard = CallSilence::default();
        let mut quiet = CallSilence::default();
        for _ in 0..40 {
            assert!(!call_heard.observe(Track::Call, &tone(1_000, 0.2)));
            assert!(!call_heard.observe(Track::Mic, &tone(1_000, 0.3)));
            assert!(!quiet.observe(Track::Mic, &tone(1_000, 0.001)));
        }
    }

    #[test]
    fn the_recorder_tells_a_silent_call() {
        let dir = tempfile::tempdir().unwrap();
        let mut capture = ReplayCapture::tone(10);
        // 41 s of speech a second at a time, as the mic sends it; the call sends nothing ever.
        capture.frames = (0..41)
            .map(|s| {
                (
                    Track::Mic,
                    Frame {
                        t_ms: s * 1_000,
                        pcm: tone(1_000, 0.3),
                    },
                )
            })
            .collect();
        let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t = told.clone();
        let s = Session::start_with(
            Box::new(capture),
            None,
            Instant::now(),
            dir.path(),
            FLUSH_EVERY,
            Some(std::sync::Arc::new(move || {
                t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })),
        )
        .unwrap();
        s.stop().unwrap();
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// VB M-4: presenting to a quiet room, or a call that has had sound, isn't a silent call; one
    /// quiet window alone isn't either.
    #[test]
    fn a_call_that_has_had_sound_or_one_quiet_window_is_not_told() {
        let mut presenting = CallSilence::default();
        assert!(!presenting.observe(Track::Call, &tone(1_000, 0.2)));
        // Within the call's last sound's two minutes, plus the two windows it takes.
        for _ in 0..(HEARD_MEMORY_MS / 1_000) {
            assert!(!presenting.observe(Track::Call, &[0.0; 16_000]));
            assert!(!presenting.observe(Track::Mic, &tone(1_000, 0.3)));
        }
        let mut one_window = CallSilence::default();
        for _ in 0..20 {
            assert!(!one_window.observe(Track::Mic, &tone(1_000, 0.3)));
        }
        for _ in 0..20 {
            assert!(!one_window.observe(Track::Mic, &tone(1_000, 0.001)));
        }
    }

    /// F1: a call that had sound and then went silent for good (the browser crashed or restarted)
    /// is told once its sound has been gone for `HEARD_MEMORY_MS` and two windows.
    #[test]
    fn a_call_that_goes_silent_for_good_is_told() {
        let mut w = CallSilence::default();
        assert!(!w.observe(Track::Call, &tone(1_000, 0.2)));
        let mut told_at = None;
        for s in 1..=(HEARD_MEMORY_MS / 1_000 + 100) {
            w.observe(Track::Call, &[0.0; 16_000]);
            if w.observe(Track::Mic, &tone(1_000, 0.3)) {
                told_at.get_or_insert(s);
            }
        }
        let at = told_at.expect("told");
        let memory = HEARD_MEMORY_MS / 1_000;
        assert!(at > memory && at <= memory + 60, "told at {at} s");
    }

    /// F2: hours of a silent call never overflow the strike count.
    #[test]
    fn a_long_silent_meeting_does_not_overflow() {
        let mut w = CallSilence::default();
        for _ in 0..(20 * 300) {
            w.observe(Track::Mic, &tone(1_000, 0.3));
        }
        assert_eq!(w.strikes, u8::MAX);
    }

    /// `frames` mic frames of `ms` at `level`, after one frame of `pad_ms` zeros when above 0 (the
    /// capture clock's padding before the mic's first packet).
    fn mic_frames(pad_ms: u64, frames: u64, ms: u64, level: f32) -> Vec<(Track, Frame)> {
        let frame = |t_ms: u64, ms: u64, level: f32| Frame {
            t_ms,
            pcm: vec![level; (ms * 16) as usize],
        };
        let pad = (pad_ms > 0).then(|| (Track::Mic, frame(0, pad_ms, 0.0)));
        pad.into_iter()
            .chain((0..frames).map(|i| (Track::Mic, frame(pad_ms + i * ms, ms, level))))
            .collect()
    }

    /// What the recorder said of the mic's zeros over `frames`, and the mic samples it wrote.
    fn mic_silent_told(frames: Vec<(Track, Frame)>) -> (Vec<MicQuiet>, usize) {
        let dir = tempfile::tempdir().unwrap();
        let mut capture = ReplayCapture::tone(10);
        capture.frames = frames;
        let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let t = told.clone();
        let tell = Told {
            mic_silent: Some(std::sync::Arc::new(move |q| t.lock().unwrap().push(q))),
            ..Told::default()
        };
        let s = Session::start_told(
            Box::new(capture),
            None,
            Instant::now(),
            dir.path(),
            FLUSH_EVERY,
            tell,
        )
        .unwrap();
        s.stop().unwrap();
        let told = told.lock().unwrap().clone();
        (told, samples(&wav_paths(dir.path()).0))
    }

    /// vc-hunt-M8: a mic sending nothing but exact zeros for dictation's silent-take length
    /// (`SILENT_TAKE_MIN`) is told once, and the recording goes on.
    #[test]
    fn a_mic_sending_only_zeros_is_told_once_and_still_recorded() {
        let (told, written) = mic_silent_told(mic_frames(0, 30, 100, 0.0));
        let all = MicQuiet::Silent { all_so_far: true };
        assert_eq!((told, written), (vec![all], 30 * 1_600));
    }

    /// The clock's padding before the mic's first packet isn't the mic's silence; a mic with sound,
    /// or zeros shorter than a silent take, isn't told.
    #[test]
    fn padding_sound_or_a_short_silence_is_not_a_silent_mic() {
        assert_eq!(mic_silent_told(mic_frames(3_000, 30, 100, 0.2)).0, vec![]);
        assert_eq!(mic_silent_told(mic_frames(0, 5, 100, 0.0)).0, vec![]);
    }

    /// vc-mrec-L2: a mic that goes to exact zeros mid-meeting (muted, or the privacy switch turned
    /// off) is told too, not only at the start; again after it sent sound. A reopened mic's gap,
    /// which the clock pads with zeros a second at a time, is no silent mic.
    /// vb-mrec-M1: sound after a told silence is told, and a silence after sound isn't the whole
    /// recording's.
    #[test]
    fn a_mic_that_goes_to_zeros_mid_meeting_is_told() {
        let at = |level: f32, from_ms: u64, frames: u64| -> Vec<(Track, Frame)> {
            mic_frames(0, frames, 100, level)
                .into_iter()
                .map(|(t, f)| {
                    let t_ms = f.t_ms + from_ms;
                    (t, Frame { t_ms, pcm: f.pcm })
                })
                .collect()
        };
        let mut frames = at(0.2, 0, 20);
        frames.extend(at(0.0, 2_000, 20));
        let part = MicQuiet::Silent { all_so_far: false };
        assert_eq!(
            mic_silent_told(frames.clone()).0,
            vec![part],
            "zeros after sound"
        );
        frames.extend(at(0.2, 4_000, 10));
        frames.extend(at(0.0, 5_000, 20));
        assert_eq!(
            mic_silent_told(frames).0,
            vec![part, MicQuiet::Heard, part],
            "again after sound"
        );
        let mut late = at(0.0, 0, 20);
        late.extend(at(0.2, 2_000, 10));
        let all = MicQuiet::Silent { all_so_far: true };
        assert_eq!(
            mic_silent_told(late).0,
            vec![all, MicQuiet::Heard],
            "sound after silence from the start"
        );
        let mut gap = at(0.2, 0, 10);
        gap.extend((0..2u64).map(|i| {
            let pad = Frame {
                t_ms: 1_000 + i * 1_000,
                pcm: vec![0.0; 16_000],
            };
            (Track::Mic, pad)
        }));
        gap.extend(at(0.2, 3_000, 10));
        assert_eq!(
            mic_silent_told(gap).0,
            vec![],
            "a reopened mic's padded gap"
        );
    }

    /// VB C-1: presenting to a muted room for several minutes after the others last spoke isn't
    /// taken for a lost call.
    #[test]
    fn presenting_to_a_muted_room_for_minutes_is_not_told() {
        let mut w = CallSilence::default();
        assert!(!w.observe(Track::Call, &tone(1_000, 0.2)));
        for _ in 0..(9 * 60) {
            assert!(!w.observe(Track::Call, &[0.0; 16_000]));
            assert!(!w.observe(Track::Mic, &tone(1_000, 0.3)));
        }
    }
}
