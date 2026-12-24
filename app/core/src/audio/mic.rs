//! Mic capture for dictation: 16 kHz mono `f32` frames on a channel. Wraps `handy-recorder`, which
//! resamples and mixes to mono itself.

use super::Frame;
use crossbeam_channel::{Receiver, Sender, TrySendError};
use handy_recorder::{AudioChunk, Recorder, RecorderConfig, Sink};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const SAMPLE_RATE: u32 = 16_000;

/// The raw event the overlay's waveform reads: an array of f32 levels (the waveform buckets), sent
/// only to the overlay window while listening (lead's ruling on VA's round; D1-FLOW sends it).
pub const MIC_LEVEL_EVENT: &str = "mic-level";

/// The raw event the first-run mic test reads: one f32 RMS level 0..1, about 20 times a second,
/// sent only to the window that called `mic_level_start`.
pub const MIC_METER_EVENT: &str = "mic-meter";

/// Samples per level reading: 50 ms at 16 kHz (20 Hz).
const LEVEL_SAMPLES: usize = 800;

/// Audio kept for a slow reader: 400 chunks of 30 ms, 12 s. Past that the oldest is dropped and
/// counted, so a stalled consumer never grows memory (VB M6).
pub const FRAME_CAPACITY: usize = 400;
/// Level readings kept: the overlay only wants the newest.
const LEVEL_CAPACITY: usize = 8;

/// A take shorter than this is never called silent (d150): a quick press and release.
pub const SILENT_TAKE_MIN: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether a take has been nothing but exact digital zeros so far (t16, d150): a muted mic, or a
/// Windows privacy denial that feeds silence instead of refusing the stream. The sink adds every
/// real sample; the dictation reads it when a take ends with no words.
#[derive(Default)]
pub struct ZeroWatch {
    /// Real samples so far (padding left out).
    frames: AtomicU64,
    /// Their sample rate (one stream, one rate).
    rate: AtomicU64,
    /// Any sample that wasn't exactly zero.
    heard: AtomicBool,
}

impl ZeroWatch {
    /// Adds real samples (never padding) at `rate`.
    pub(crate) fn add(&self, pcm: &[f32], rate: u64) {
        if pcm.iter().any(|&s| s != 0.0) {
            self.heard.store(true, Ordering::Relaxed);
        }
        self.rate.store(rate, Ordering::Relaxed);
        self.frames.fetch_add(pcm.len() as u64, Ordering::Relaxed);
    }

    /// True when every sample so far was exactly zero and there were `at_least` of them.
    pub fn silent_for(&self, at_least: std::time::Duration) -> bool {
        let rate = u128::from(self.rate.load(Ordering::Relaxed));
        let frames = u128::from(self.frames.load(Ordering::Relaxed));
        !self.heard.load(Ordering::Relaxed)
            && rate > 0
            && frames * 1_000_000_000 >= at_least.as_nanos() * rate
    }
}

/// What a blocked mic open says (d150 fix 1). `mic_code` reads "denied" in it, so the dictation
/// shows the overlay's mic-permission card.
pub const PRIVACY_DENIED: &str = "microphone access was denied by Windows privacy settings";

/// Windows' microphone privacy switches, read before a dictation opens the mic (d150 fix 1): an
/// error only on a clear Deny of a switch that blocks desktop apps, for the whole device or for
/// desktop apps. Anything else carries on: a missing key or unreadable value (Unknown), Allow, and
/// the apps-only switch alone (debloaters set it without blocking desktop apps; see
/// `commands::audio`). The silent-take card still covers a denial that feeds silence.
pub fn privacy_block(
    status: &crate::commands::audio::WindowsMicrophonePermissionStatus,
) -> Option<anyhow::Error> {
    use crate::commands::audio::PermissionAccess::Denied;
    let denied =
        status.supported && (status.device_access == Denied || status.desktop_app_access == Denied);
    denied.then(|| anyhow::anyhow!(PRIVACY_DENIED))
}

/// Sends `item`; if the bounded channel is full, takes the oldest out first. True if one was
/// dropped. A closed channel drops `item` quietly (nobody is listening).
fn send_newest<T>(tx: &Sender<T>, oldest: Option<&Receiver<T>>, item: T) -> bool {
    match tx.try_send(item) {
        Ok(()) | Err(TrySendError::Disconnected(_)) => false,
        Err(TrySendError::Full(item)) => {
            if let Some(rx) = oldest {
                let _ = rx.try_recv();
                let _ = tx.try_send(item);
            }
            true
        }
    }
}

/// Sends each chunk's real samples as a `Frame`, timed from the start of the stream.
pub struct ChannelSink {
    tx: Sender<Frame>,
    /// A handle on the same channel, to drop the oldest frame when it is full.
    oldest: Option<Receiver<Frame>>,
    dropped: Arc<AtomicU64>,
    /// Frames delivered so far, for each frame's time.
    frames: u64,
    levels: Option<(Sender<f32>, Option<Receiver<f32>>)>,
    /// Sum of squares and count for the level reading in progress.
    level_acc: (f64, usize),
    zero: Arc<ZeroWatch>,
}

impl ChannelSink {
    pub fn new(tx: Sender<Frame>) -> Self {
        ChannelSink {
            tx,
            oldest: None,
            dropped: Arc::new(AtomicU64::new(0)),
            frames: 0,
            levels: None,
            level_acc: (0.0, 0),
            zero: Arc::new(ZeroWatch::default()),
        }
    }

    /// Whether this stream has been all exact zeros so far (d150 fix 2).
    pub fn zero_watch(&self) -> Arc<ZeroWatch> {
        self.zero.clone()
    }

    /// A sink on a bounded channel of `capacity` frames that drops the oldest when full.
    pub fn bounded(capacity: usize) -> (Self, Receiver<Frame>) {
        let (tx, rx) = crossbeam_channel::bounded(capacity.max(1));
        let mut sink = ChannelSink::new(tx);
        sink.oldest = Some(rx.clone());
        (sink, rx)
    }

    /// Frames dropped because the reader fell behind.
    pub fn dropped(&self) -> Arc<AtomicU64> {
        self.dropped.clone()
    }

    /// Also sends an RMS level (0..1) for every `LEVEL_SAMPLES` samples on `levels`.
    pub fn with_levels(mut self, levels: Sender<f32>) -> Self {
        self.levels = Some((levels, None));
        self
    }

    /// Levels on a bounded channel that keeps the newest `capacity` readings.
    pub fn with_bounded_levels(mut self, capacity: usize) -> (Self, Receiver<f32>) {
        let (tx, rx) = crossbeam_channel::bounded(capacity.max(1));
        self.levels = Some((tx, Some(rx.clone())));
        (self, rx)
    }

    fn add_levels(&mut self, pcm: &[f32]) {
        let Some((levels, oldest)) = &self.levels else {
            return;
        };
        for &s in pcm {
            self.level_acc.0 += f64::from(s) * f64::from(s);
            self.level_acc.1 += 1;
            if self.level_acc.1 == LEVEL_SAMPLES {
                let rms = (self.level_acc.0 / LEVEL_SAMPLES as f64).sqrt() as f32;
                send_newest(levels, oldest.as_ref(), rms.clamp(0.0, 1.0));
                self.level_acc = (0.0, 0);
            }
        }
    }
}

impl Sink for ChannelSink {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        let rate = u64::from(chunk.sample_rate.max(1));
        let ch = usize::from(chunk.channels.max(1));
        let real = &chunk.samples[..chunk.valid_frames * ch];
        // The recorder is opened mono; mix down anyway if a chunk ever arrives with more channels.
        let pcm: Vec<f32> = if ch == 1 {
            real.to_vec()
        } else {
            real.chunks(ch)
                .map(|f| f.iter().sum::<f32>() / ch as f32)
                .collect()
        };
        self.add_levels(&pcm);
        self.zero.add(&pcm, rate);
        let t_ms = self.frames * 1000 / rate;
        self.frames += chunk.valid_frames as u64;
        if send_newest(&self.tx, self.oldest.as_ref(), Frame { t_ms, pcm }) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Mic {
    /// Opens `device` (`None`: the system default) and starts streaming. In a test instance of a
    /// `desktop-tests` build it plays `WHISPER_TEST_AUDIO`'s mic.wav instead, and never opens a real
    /// device (decision 111 §1; `crate::test_audio`).
    pub fn start(device: Option<String>) -> anyhow::Result<Mic> {
        let (sink, rx) = ChannelSink::bounded(FRAME_CAPACITY);
        let dropped = sink.dropped();
        let zero = sink.zero_watch();
        let (sink, levels) = sink.with_bounded_levels(LEVEL_CAPACITY);
        #[cfg(feature = "desktop-tests")]
        if crate::is_test_instance() {
            let _ = device;
            // The dictation path shows a mic error only on the overlay, so the suite reads it here.
            let playing = crate::test_audio::mic_into(
                crate::test_audio::folder().as_deref(),
                sink,
                crate::test_audio::REAL_TIME,
            )
            .inspect_err(|e| log::warn!("desktop test: {e:#}"))?;
            return Ok(Mic {
                source: Source::File(playing),
                rx,
                levels,
                dropped,
                zero,
            });
        }
        let recorder = Recorder::open(RecorderConfig {
            device,
            ..RecorderConfig::speech()
        })?;
        recorder
            .start(sink)
            .map_err(|e| anyhow::anyhow!("the mic did not start: {}", e.error))?;
        Ok(Mic {
            source: Source::Device(recorder),
            rx,
            levels,
            dropped,
            zero,
        })
    }

    pub fn format(&self) -> (u32, u16) {
        match &self.source {
            Source::Device(recorder) => {
                let f = &recorder.info().format;
                (f.sample_rate, f.channels)
            }
            #[cfg(feature = "desktop-tests")]
            Source::File(_) => (SAMPLE_RATE, 1),
        }
    }
}

/// An input device a mic can be picked from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicInput {
    /// What `Mic::start` opens and what the setting stores (cpal's device id).
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// The input devices, monitors (a speaker's output) left out.
pub fn mic_inputs() -> anyhow::Result<Vec<MicInput>> {
    let devices =
        handy_recorder::list_input_devices().map_err(|e| anyhow::anyhow!("listing mics: {e}"))?;
    Ok(devices
        .into_iter()
        .filter(|d| !d.is_monitor)
        .map(|d| MicInput {
            id: d.id,
            name: d.name,
            is_default: d.is_default,
        })
        .collect())
}

/// Whether a stored or sent mic means the default device: empty, or "default" in any case (the
/// UI's "Default" row; VB L4, it must not read as a mic that wasn't found).
pub fn means_default(device: &str) -> bool {
    let d = device.trim();
    d.is_empty() || d.eq_ignore_ascii_case("default")
}

/// How the stored microphone setting is opened (t6-23).
#[derive(Debug, PartialEq, Eq)]
pub enum MicChoice {
    /// Open this device id, or the default (`None`).
    Open(Option<String>),
    /// The setting holds a device's name (Settings used to save names), and exactly one device
    /// has it: open its id, and store the id instead.
    Migrate(String),
    /// No device has that id or name, or several share the name: open the default, and say so.
    Missing,
}

/// Matches the stored setting (`None`: the default) against the input devices: an id first, then
/// a name only one device has.
pub fn choose_mic(stored: Option<&str>, inputs: &[MicInput]) -> MicChoice {
    let Some(stored) = stored.filter(|s| !means_default(s)) else {
        return MicChoice::Open(None);
    };
    if inputs.iter().any(|d| d.id == stored) {
        return MicChoice::Open(Some(stored.to_string()));
    }
    let mut named = inputs.iter().filter(|d| d.name == stored);
    match (named.next(), named.next()) {
        (Some(d), None) => MicChoice::Migrate(d.id.clone()),
        _ => MicChoice::Missing,
    }
}

/// What opening the picked mic did, for the caller to act on (t6-23).
#[derive(Debug, PartialEq, Eq)]
pub enum Picked {
    /// No mic picked: the default.
    Default,
    /// The stored value was opened (or failed with its own error).
    AsStored,
    /// The stored name was opened by this id: store the id.
    Migrated(String),
    /// The picked mic wasn't found: the default was opened; say so.
    Missing,
}

/// Opens the picked mic: what's stored first, so an id opens with no device scan (a scan can
/// block on a busy audio driver and lose the first words, VB M1). Only if that open fails are the
/// devices listed (`list`) and the stored value matched as a name (`choose_mic`).
pub fn open_picked<M>(
    stored: Option<&str>,
    mut open: impl FnMut(Option<String>) -> anyhow::Result<M>,
    list: impl FnOnce() -> anyhow::Result<Vec<MicInput>>,
) -> (anyhow::Result<M>, Picked) {
    let Some(stored) = stored.filter(|s| !means_default(s)) else {
        return (open(None), Picked::Default);
    };
    let first = match open(Some(stored.to_string())) {
        Ok(mic) => return (Ok(mic), Picked::AsStored),
        Err(e) => e,
    };
    // Can't check the devices: the recorder's own error.
    let Ok(inputs) = list() else {
        return (Err(first), Picked::AsStored);
    };
    match choose_mic(Some(stored), &inputs) {
        // The device is there and failed to open: its own error.
        MicChoice::Open(_) => (Err(first), Picked::AsStored),
        MicChoice::Migrate(id) => (open(Some(id.clone())), Picked::Migrated(id)),
        MicChoice::Missing => (open(None), Picked::Missing),
    }
}

/// The device the first-run mic test opens (`mic_level_start`): `None`, "" or "default" is the
/// default; an id opens as it is; a name only one device has opens that device (older UI sent
/// names). A mic that isn't found is passed on as given, so the test shows the recorder's error
/// rather than quietly metering another mic. Nothing is stored here.
pub fn meter_device(device: Option<String>, inputs: &[MicInput]) -> Option<String> {
    let device = device.filter(|d| !means_default(d))?;
    match choose_mic(Some(&device), inputs) {
        MicChoice::Open(id) => id,
        MicChoice::Migrate(id) => Some(id),
        MicChoice::Missing => Some(device),
    }
}

/// What a running mic reads from: the device, or in a test instance the test audio file. Each is
/// held for its drop, which closes the stream.
// The size gap clippy flags exists only in a `desktop-tests` build, where `File` is the small
// variant; a release build has `Device` alone, so it stays unboxed.
#[allow(dead_code)]
#[cfg_attr(feature = "desktop-tests", allow(clippy::large_enum_variant))]
enum Source {
    Device(Recorder<ChannelSink>),
    #[cfg(feature = "desktop-tests")]
    File(crate::test_audio::Playing),
}

/// An open, running mic stream. Dropping it closes the mic.
pub struct Mic {
    source: Source,
    rx: Receiver<Frame>,
    levels: Receiver<f32>,
    dropped: Arc<AtomicU64>,
    zero: Arc<ZeroWatch>,
}

impl Mic {
    pub fn frames(&self) -> Receiver<Frame> {
        self.rx.clone()
    }

    /// RMS levels 0..1 at about 20 Hz: the `mic-meter` reading, and what D1-FLOW buckets into the
    /// overlay's `mic-level` waveform.
    pub fn levels(&self) -> Receiver<f32> {
        self.levels.clone()
    }

    /// Frames dropped because no one read them in time (logged by the reader).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Whether this take has been nothing but exact zeros for `SILENT_TAKE_MIN` or more (d150).
    pub fn whole_take_silent(&self) -> bool {
        self.zero.silent_for(SILENT_TAKE_MIN)
    }
}

/// The first-run mic test (`mic_level_start` / `mic_level_stop`): the mic open with its level
/// going to a callback, and no model or work mode. Starting again restarts it; dropping stops it.
#[derive(Default)]
pub struct MicTest(Mutex<Option<Running>>);

struct Running {
    /// The window that started the test (its close stops it).
    owner: String,
    _mic: Mic,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl MicTest {
    pub fn start(
        &self,
        device: Option<String>,
        owner: String,
        emit: impl Fn(f32) + Send + 'static,
    ) -> anyhow::Result<()> {
        self.stop();
        let mic = Mic::start(device)?;
        let (levels, frames) = (mic.levels(), mic.frames());
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("mic-test".into())
            .spawn(move || forward_levels(&levels, &frames, &s, emit))?;
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(Running {
            owner,
            _mic: mic,
            stop,
            thread,
        });
        Ok(())
    }

    /// Stops the test only if `window` started it (another window's close leaves it running).
    pub fn stop_if_owner(&self, window: &str) {
        let mine = self
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|r| r.owner == window);
        if mine {
            self.stop();
        }
    }

    /// Closes the mic. Harmless when nothing is running.
    pub fn stop(&self) {
        let running = self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(r) = running {
            r.stop.store(true, Ordering::Release);
            drop(r._mic);
            let _ = r.thread.join();
        }
    }
}

impl Drop for MicTest {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends each level to `emit` until `stop` or the mic closes. The audio itself isn't wanted here,
/// so it is drained and dropped (it would otherwise pile up).
pub(crate) fn forward_levels(
    levels: &Receiver<f32>,
    frames: &Receiver<Frame>,
    stop: &AtomicBool,
    emit: impl Fn(f32),
) {
    while !stop.load(Ordering::Acquire) {
        while frames.try_recv().is_ok() {}
        match levels.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(l) => emit(l),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::audio::{PermissionAccess, WindowsMicrophonePermissionStatus};

    fn chunk(samples: &[f32], valid_frames: usize) -> AudioChunk<'_> {
        AudioChunk {
            samples,
            sample_rate: SAMPLE_RATE,
            channels: 1,
            valid_frames,
        }
    }

    #[test]
    fn frames_carry_stream_time_and_drop_padding() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx);
        let a = vec![0.1; 480];
        sink.process_chunk(chunk(&a, 480));
        sink.process_chunk(chunk(&a, 480));
        sink.process_chunk(chunk(&a, 160)); // the final chunk: 320 frames of padding
        let frames: Vec<Frame> = rx.try_iter().collect();
        assert_eq!(
            frames
                .iter()
                .map(|f| (f.t_ms, f.pcm.len()))
                .collect::<Vec<_>>(),
            [(0, 480), (30, 480), (60, 160)]
        );
    }

    #[test]
    fn levels_are_rms_every_50_ms() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let (ltx, lrx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx).with_levels(ltx);
        let loud = vec![0.5; 480];
        for _ in 0..5 {
            sink.process_chunk(chunk(&loud, 480)); // 2400 samples: three 800-sample readings
        }
        let levels: Vec<f32> = lrx.try_iter().collect();
        assert_eq!(levels.len(), 3);
        for l in levels {
            assert!((l - 0.5).abs() < 1e-4, "{l}");
        }
        let (tx, _rx) = crossbeam_channel::unbounded();
        let (ltx, lrx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx).with_levels(ltx);
        sink.process_chunk(chunk(&[3.0; 800], 800)); // clipped input still reads at most 1
        assert_eq!(lrx.try_recv(), Ok(1.0));
    }

    /// d150 fix 2: a take is silent only when it is all exact zeros for a second or more.
    #[test]
    fn a_take_is_silent_after_a_whole_second_of_exact_zeros() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx);
        let zero = sink.zero_watch();
        let half = [0.0; 8_000];
        sink.process_chunk(chunk(&half, 8_000));
        assert!(
            !zero.silent_for(SILENT_TAKE_MIN),
            "half a second is not yet silent"
        );
        sink.process_chunk(chunk(&half, 7_999));
        assert!(
            !zero.silent_for(SILENT_TAKE_MIN),
            "one sample short of a second"
        );
        sink.process_chunk(chunk(&[0.0; 480], 1));
        assert!(zero.silent_for(SILENT_TAKE_MIN), "a whole second of zeros");
    }

    #[test]
    fn one_nonzero_sample_means_the_take_is_not_silent() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx);
        let zero = sink.zero_watch();
        sink.process_chunk(chunk(&[0.0; 16_000], 16_000));
        let mut one = [0.0; 480];
        one[200] = 1e-7;
        sink.process_chunk(chunk(&one, 480));
        sink.process_chunk(chunk(&[0.0; 32_000], 32_000));
        assert!(!zero.silent_for(SILENT_TAKE_MIN));
    }

    #[test]
    fn no_audio_and_padding_are_not_a_silent_take() {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut sink = ChannelSink::new(tx);
        let zero = sink.zero_watch();
        assert!(!zero.silent_for(SILENT_TAKE_MIN), "nothing delivered");
        // A final chunk's padding is not audio: 16 000 zeros of which 10 are real.
        sink.process_chunk(chunk(&[0.0; 16_000], 10));
        assert!(!zero.silent_for(SILENT_TAKE_MIN));
    }

    fn status(
        device: PermissionAccess,
        app: PermissionAccess,
        desktop: PermissionAccess,
    ) -> WindowsMicrophonePermissionStatus {
        WindowsMicrophonePermissionStatus {
            supported: true,
            // What the dictation must not lean on: its own rule reads the switches.
            overall_access: PermissionAccess::Unknown,
            device_access: device,
            app_access: app,
            desktop_app_access: desktop,
        }
    }

    /// d150 fix 1: a clear Deny of microphone access for the device, or for desktop apps, blocks
    /// the dictation with the permission error.
    #[test]
    fn a_clear_deny_blocks_the_mic() {
        use PermissionAccess::*;
        for s in [
            status(Denied, Allowed, Allowed),
            status(Denied, Unknown, Unknown),
            status(Allowed, Allowed, Denied),
            status(Unknown, Unknown, Denied),
        ] {
            let e = privacy_block(&s).unwrap_or_else(|| panic!("not blocked: {s:?}"));
            assert_eq!(e.to_string(), PRIVACY_DENIED);
        }
    }

    /// Anything but a clear Deny carries on as before: a missing key or unreadable value (Unknown),
    /// every switch allowed, the apps-only switch denied by a debloater while desktop apps are
    /// allowed or unknown, and a non-Windows build.
    #[test]
    fn anything_but_a_clear_deny_carries_on() {
        use PermissionAccess::*;
        for s in [
            status(Unknown, Unknown, Unknown),
            status(Allowed, Allowed, Allowed),
            status(Allowed, Unknown, Allowed),
            status(Allowed, Denied, Allowed),
            status(Unknown, Denied, Unknown),
        ] {
            assert!(privacy_block(&s).is_none(), "blocked: {s:?}");
        }
        let mut other = status(Denied, Denied, Denied);
        other.supported = false;
        assert!(privacy_block(&other).is_none(), "not Windows");
    }

    #[test]
    fn mic_test_forwards_levels_until_stopped_or_closed() {
        let (ltx, lrx) = crossbeam_channel::unbounded();
        let (ftx, frx) = crossbeam_channel::unbounded();
        ltx.send(0.2).unwrap();
        ltx.send(0.4).unwrap();
        ftx.send(Frame {
            t_ms: 0,
            pcm: vec![0.0; 480],
        })
        .unwrap();
        drop(ltx); // the mic closed
        let got = Mutex::new(Vec::new());
        forward_levels(&lrx, &frx, &AtomicBool::new(false), |l| {
            got.lock().unwrap().push(l)
        });
        assert_eq!(*got.lock().unwrap(), [0.2, 0.4]);
        assert!(frx.try_recv().is_err(), "audio drained");

        let (_ltx, lrx) = crossbeam_channel::unbounded::<f32>();
        let (_ftx, frx) = crossbeam_channel::unbounded();
        // Already stopped: returns at once without waiting on the open mic.
        forward_levels(&lrx, &frx, &AtomicBool::new(true), |_| {
            panic!("no level expected")
        });
    }

    #[test]
    fn stopping_an_idle_mic_test_is_harmless() {
        let t = MicTest::default();
        t.stop();
        t.stop();
    }

    /// VB M6: a stalled reader never grows memory; the newest audio is kept and drops are counted.
    #[test]
    fn full_channel_drops_the_oldest_and_counts() {
        let (mut sink, rx) = ChannelSink::bounded(3);
        let dropped = sink.dropped();
        let a = vec![0.1; 480];
        for _ in 0..5 {
            sink.process_chunk(chunk(&a, 480));
        }
        let kept: Vec<u64> = rx.try_iter().map(|f| f.t_ms).collect();
        assert_eq!(kept, [60, 90, 120]);
        assert_eq!(dropped.load(Ordering::Relaxed), 2);

        let (sink, _rx) = ChannelSink::bounded(100);
        let (mut sink, levels) = sink.with_bounded_levels(2);
        for _ in 0..4 {
            sink.process_chunk(chunk(&[0.5; 800], 800));
        }
        assert_eq!(
            levels.try_iter().count(),
            2,
            "only the newest levels are kept"
        );
    }

    fn inputs() -> Vec<MicInput> {
        let d = |id: &str, name: &str| MicInput {
            id: id.into(),
            name: name.into(),
            is_default: false,
        };
        vec![
            d(
                "wasapi:{0.0.1.00000000}.{a}",
                "CABLE Output (VB-Audio Virtual Cable)",
            ),
            d("wasapi:{0.0.1.00000000}.{b}", "Headset"),
            d("wasapi:{0.0.1.00000000}.{c}", "Headset"),
        ]
    }

    /// t6-23: Settings saved the mic's name, and the recorder opens by id. A name only one device
    /// has resolves to that device's id, which is stored from then on.
    #[test]
    fn a_stored_name_resolves_to_its_id_and_migrates() {
        assert_eq!(
            choose_mic(Some("CABLE Output (VB-Audio Virtual Cable)"), &inputs()),
            MicChoice::Migrate("wasapi:{0.0.1.00000000}.{a}".into())
        );
    }

    /// An id (what the tray and Settings store now) is opened as it is; no setting is the default.
    #[test]
    fn an_id_passes_through() {
        assert_eq!(
            choose_mic(Some("wasapi:{0.0.1.00000000}.{b}"), &inputs()),
            MicChoice::Open(Some("wasapi:{0.0.1.00000000}.{b}".into()))
        );
        assert_eq!(choose_mic(None, &inputs()), MicChoice::Open(None));
    }

    /// A name two devices share, or a mic that's gone (unplugged, renamed), opens the default and
    /// says so: never a silent "No microphone".
    #[test]
    fn an_ambiguous_or_missing_mic_is_missing() {
        assert_eq!(choose_mic(Some("Headset"), &inputs()), MicChoice::Missing);
        assert_eq!(choose_mic(Some("Yeti"), &inputs()), MicChoice::Missing);
        assert_eq!(
            choose_mic(Some("wasapi:{gone}"), &inputs()),
            MicChoice::Missing
        );
        assert_eq!(choose_mic(Some("Yeti"), &[]), MicChoice::Missing);
    }

    /// A fake recorder that opens the default and the listed ids only, and counts device scans.
    fn fake_open(device: Option<String>) -> anyhow::Result<Option<String>> {
        match &device {
            None => Ok(None),
            Some(d) if inputs().iter().any(|i| &i.id == d) => Ok(device),
            Some(d) => anyhow::bail!("No input device with ID {d:?}"),
        }
    }

    /// CoS ruling on VB M1: a stored id opens with no device scan (a scan can block on a busy
    /// driver at the keybind); nor does the default.
    #[test]
    fn a_stored_id_opens_without_a_scan() {
        let scans = std::cell::Cell::new(0);
        let list = || {
            scans.set(scans.get() + 1);
            Ok(inputs())
        };
        let (mic, picked) = open_picked(Some("wasapi:{0.0.1.00000000}.{b}"), fake_open, list);
        assert_eq!(mic.unwrap().as_deref(), Some("wasapi:{0.0.1.00000000}.{b}"));
        assert_eq!(picked, Picked::AsStored);
        let (mic, picked) = open_picked(None, fake_open, || {
            scans.set(scans.get() + 1);
            Ok(inputs())
        });
        assert_eq!((mic.unwrap(), picked), (None, Picked::Default));
        assert_eq!(scans.get(), 0, "no scan for an id or the default");
    }

    /// A stored name fails to open as an id; one scan then opens its device and migrates it, and a
    /// mic that isn't found opens the default.
    #[test]
    fn a_stored_name_scans_once_then_migrates_or_falls_back() {
        let scans = std::cell::Cell::new(0);
        let list = || {
            scans.set(scans.get() + 1);
            Ok(inputs())
        };
        let (mic, picked) = open_picked(
            Some("CABLE Output (VB-Audio Virtual Cable)"),
            fake_open,
            list,
        );
        assert_eq!(mic.unwrap().as_deref(), Some("wasapi:{0.0.1.00000000}.{a}"));
        assert_eq!(
            picked,
            Picked::Migrated("wasapi:{0.0.1.00000000}.{a}".into())
        );
        assert_eq!(scans.get(), 1);

        let (mic, picked) = open_picked(Some("Headset"), fake_open, || Ok(inputs()));
        assert_eq!((mic.unwrap(), picked), (None, Picked::Missing));

        // The scan itself failing: the recorder's own error.
        let (mic, picked) = open_picked(Some("Yeti"), fake_open, || anyhow::bail!("busy"));
        assert!(mic.unwrap_err().to_string().contains("Yeti"));
        assert_eq!(picked, Picked::AsStored);
    }

    /// VB L4: a stored "Default" (the UI's row, any case) or an empty value is the default device:
    /// no scan, no "not found" notice.
    #[test]
    fn default_in_any_case_is_the_default() {
        for d in ["Default", "default", "DEFAULT", "", "  "] {
            assert_eq!(
                choose_mic(Some(d), &inputs()),
                MicChoice::Open(None),
                "{d:?}"
            );
            let (mic, picked) = open_picked(Some(d), fake_open, || panic!("no scan for {d:?}"));
            assert_eq!((mic.unwrap(), picked), (None, Picked::Default), "{d:?}");
            assert_eq!(meter_device(Some(d.to_string()), &inputs()), None, "{d:?}");
        }
    }

    /// The first-run mic test takes an id or (older UI) a name; the default as before.
    #[test]
    fn the_mic_test_opens_ids_and_unique_names() {
        let id = |s: &str| Some(s.to_string());
        for default in [None, id(""), id("default")] {
            assert_eq!(meter_device(default, &inputs()), None);
        }
        assert_eq!(
            meter_device(id("wasapi:{0.0.1.00000000}.{b}"), &inputs()),
            id("wasapi:{0.0.1.00000000}.{b}")
        );
        assert_eq!(
            meter_device(id("CABLE Output (VB-Audio Virtual Cable)"), &inputs()),
            id("wasapi:{0.0.1.00000000}.{a}")
        );
        assert_eq!(
            meter_device(id("Headset"), &inputs()),
            id("Headset"),
            "not found: the recorder says so"
        );
    }

    #[test]
    fn closed_receiver_does_not_panic() {
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(rx);
        let mut sink = ChannelSink::new(tx);
        sink.process_chunk(chunk(&[0.0; 480], 480));
    }
}
