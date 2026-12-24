//! The real meeting capture (t7 Task 8 wiring t7 Task 1): the call's browser through per-process
//! loopback, falling back to everything but Whisper when there's no call browser or it can't be
//! followed, and the echo-cancelled mic. Both tracks are stamped against the one origin the meeting
//! starts with. What was captured (browser or everything but Whisper, echo cancellation or not) is
//! returned, so the meeting can say so (Verification B H1: never a silent fallback). A mic lost
//! mid-meeting is told and reopened on the Windows default by itself (vc-hunt-H1).

use super::session::{CallLost, Capture, CaptureInfo, MicChange, MicChanged, Track};
use crate::audio::aec::MicAec;
use crate::audio::loopback::{Loopback, StreamLost};
use crate::audio::mic::{open_picked, MicInput, Picked};
use crate::audio::Frame;
use crate::ipc::meeting::CaptureSource;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A running capture; dropping it stops it and closes its frame channel.
pub type Running = Box<dyn Send>;

/// How often a lost mic is tried again, on the Windows default, while the meeting runs
/// (vc-hunt-H1).
pub const MIC_RETRY: Duration = Duration::from_millis(1_500);

/// vc-mrec-H1: a working mic sends a packet every few ms, silence included; one that sends nothing
/// for this long has gone without its stream saying so (a removed mic that just stops).
pub const MIC_STALL: Duration = Duration::from_secs(3);

/// Where the audio comes from: WASAPI in the app, fakes in tests (which never open a real device).
/// Shared with the mic watch's thread, which reopens a lost mic.
pub trait Sources: Send + Sync {
    /// The call's browser and its child processes.
    fn process(&self, pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running>;
    /// Every process except `pid` (Whisper) and its child processes.
    fn all_but(&self, pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running>;
    /// The echo-cancelled mic: `device` is the mic picked in Settings (the dictation setting's
    /// device id), `None` the Windows default. It says whether echo cancellation is active, and
    /// the mic's name when there is one. `lost` is told, once, if its stream stops by itself (the
    /// mic unplugged, a headset dropped: vc-hunt-H1).
    fn mic(
        &self,
        device: Option<String>,
        origin: Instant,
        tx: Sender<Frame>,
        lost: StreamLost,
    ) -> anyhow::Result<OpenedMic>;
    /// The input devices, for a picked mic that didn't open (`audio::mic::open_picked`).
    fn mic_inputs(&self) -> anyhow::Result<Vec<MicInput>>;
    /// Why the mic mustn't be opened at all: Windows' privacy switches deny desktop apps the mic
    /// (vc-hunt-M8). `None` to open it; fakes and test audio never read the real switches.
    fn mic_blocked(&self) -> Option<anyhow::Error> {
        None
    }
    /// Calls `gone` once if process `pid` exits while the returned watch runs (VB C-1: a closed
    /// browser is told at once, not after minutes of silence).
    fn watch_exit(&self, pid: u32, gone: CallLost) -> anyhow::Result<Running>;
}

/// A mic `Sources::mic` opened.
pub struct OpenedMic {
    pub running: Running,
    pub echo_cancelled: bool,
    pub name: Option<String>,
}

/// The Windows endpoint id in a stored mic setting: the recorder's ids are the endpoint id after
/// `wasapi:` (`audio::mic::MicInput`).
fn endpoint_id(device: &str) -> &str {
    device.strip_prefix("wasapi:").unwrap_or(device)
}

/// The real sources: t7 Task 1's `Loopback` and `MicAec`.
pub struct Wasapi;

impl Sources for Wasapi {
    fn process(&self, pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
        Ok(Box::new(Loopback::process(pid, origin, tx)?))
    }
    fn all_but(&self, pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
        Ok(Box::new(Loopback::all_but(pid, origin, tx)?))
    }
    fn mic(
        &self,
        device: Option<String>,
        origin: Instant,
        tx: Sender<Frame>,
        lost: StreamLost,
    ) -> anyhow::Result<OpenedMic> {
        let device = device.as_deref().map(|d| endpoint_id(d).to_string());
        let (mic, echo_cancelled, name) = MicAec::start_on(device, None, origin, tx, Some(lost))?;
        Ok(OpenedMic {
            running: Box::new(mic),
            echo_cancelled,
            name,
        })
    }
    fn mic_inputs(&self) -> anyhow::Result<Vec<MicInput>> {
        crate::audio::mic::mic_inputs()
    }
    /// Dictation's check (d150 fix 1): only a clear Deny blocks.
    fn mic_blocked(&self) -> Option<anyhow::Error> {
        let status = crate::commands::audio::get_windows_microphone_permission_status();
        crate::audio::mic::privacy_block(&status)
    }
    fn watch_exit(&self, pid: u32, gone: CallLost) -> anyhow::Result<Running> {
        Ok(Box::new(exit::ExitWatch::start(pid, gone)?))
    }
}

/// Watches one process for its exit, polling its handle twice a second until dropped.
#[cfg(windows)]
mod exit {
    use super::CallLost;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    pub struct ExitWatch {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl ExitWatch {
        pub fn start(pid: u32, gone: CallLost) -> anyhow::Result<ExitWatch> {
            // SAFETY: a synchronize-only handle to a process, closed by the watch thread.
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid)? };
            // The raw handle crosses to the watch thread as an integer (HANDLE isn't Send).
            let raw = handle.0 as isize;
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = stop.clone();
            let thread = std::thread::Builder::new()
                .name("meeting-call-watch".into())
                .spawn(move || {
                    let handle = HANDLE(raw as *mut core::ffi::c_void);
                    while !stopping.load(Ordering::SeqCst) {
                        // SAFETY: the handle stays open until this thread closes it below.
                        if unsafe { WaitForSingleObject(handle, 500) } == WAIT_OBJECT_0 {
                            log::warn!("meeting: the recorded browser (pid {pid}) closed");
                            gone();
                            break;
                        }
                    }
                    // SAFETY: closed once, here.
                    let _ = unsafe { CloseHandle(handle) };
                })?;
            Ok(ExitWatch {
                stop,
                thread: Some(thread),
            })
        }
    }

    impl Drop for ExitWatch {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod exit {
    use super::CallLost;

    pub struct ExitWatch;

    impl ExitWatch {
        pub fn start(_pid: u32, _gone: CallLost) -> anyhow::Result<ExitWatch> {
            Ok(ExitWatch)
        }
    }
}

/// The call loopback plus the echo-cancelled mic; `stop` (or dropping it) ends both.
pub struct LiveCapture {
    sources: Arc<dyn Sources>,
    /// The mic picked in Settings (dictation's setting), `None` for the default (decision 78 (d)).
    picked: Option<String>,
    /// How often a lost mic is tried again (`MIC_RETRY`; tests make it short).
    mic_retry: Duration,
    /// vc-mrec-H1: how long the mic may send nothing before it is taken as lost (MIC_STALL on
    /// the real devices); None watches only for its stream saying it stopped.
    mic_stall: Option<Duration>,
    call: Option<Running>,
    /// The mic, kept by its watch, which reopens it when it is lost.
    mic: Option<MicWatch>,
    /// Watches the recorded browser for its exit.
    watch: Option<Running>,
    forwards: Vec<JoinHandle<()>>,
}

impl LiveCapture {
    /// The app's capture, on the real devices. In a test instance of a `desktop-tests` build, the
    /// test audio files instead, never a real device (decision 111 §1; `crate::test_audio`).
    pub fn new() -> LiveCapture {
        #[cfg(feature = "desktop-tests")]
        if crate::is_test_instance() {
            return LiveCapture::with(Box::new(crate::test_audio::FileSources::from_env()));
        }
        LiveCapture::with(Box::new(Wasapi)).mic_stall(Some(MIC_STALL))
    }

    pub fn with(sources: Box<dyn Sources>) -> LiveCapture {
        LiveCapture {
            sources: Arc::from(sources),
            picked: None,
            mic_retry: MIC_RETRY,
            mic_stall: None,
            call: None,
            mic: None,
            watch: None,
            forwards: Vec::new(),
        }
    }
}

impl LiveCapture {
    /// Records the mic picked in Settings, as dictation does (decision 78 (d)); a stored value
    /// that's empty or "default" means the Windows default.
    pub fn picking(mut self, picked: Option<String>) -> LiveCapture {
        self.picked = picked;
        self
    }

    /// Tries a lost mic again every `every` instead of `MIC_RETRY`.
    pub fn mic_retry(mut self, every: Duration) -> LiveCapture {
        self.mic_retry = every;
        self
    }

    /// Takes a mic that sends nothing for stall as lost (vc-mrec-H1); None turns that off.
    pub fn mic_stall(mut self, stall: Option<Duration>) -> LiveCapture {
        self.mic_stall = stall;
        self
    }
}

impl Default for LiveCapture {
    fn default() -> Self {
        LiveCapture::new()
    }
}

impl Capture for LiveCapture {
    fn start(
        &mut self,
        target_pid: Option<u32>,
        origin: Instant,
        frames: Sender<(Track, Frame)>,
        call_lost: CallLost,
        mic_changed: MicChanged,
    ) -> anyhow::Result<CaptureInfo> {
        let (call_tx, call_rx) = crossbeam_channel::unbounded();
        let own = std::process::id();
        let browser = match target_pid {
            Some(pid) => match self.sources.process(pid, origin, call_tx.clone()) {
                Ok(call) => Some(call),
                Err(e) => {
                    log::warn!(
                        "meeting: the call's browser (pid {pid}) can't be captured ({e:#}); \
                         recording everything but Whisper"
                    );
                    None
                }
            },
            None => {
                log::warn!("meeting: no call browser found; recording everything but Whisper");
                None
            }
        };
        let (call, source) = match browser {
            Some(call) => (call, CaptureSource::Browser),
            None => (
                self.sources.all_but(own, origin, call_tx)?,
                CaptureSource::AllButWhisper,
            ),
        };
        let (mic_tx, mic_rx) = crossbeam_channel::unbounded();
        // A mic that stops mid-meeting (unplugged, a headset dropped) reaches its watch at once,
        // which tells the meeting and reopens a mic (vc-hunt-H1).
        let (signal_tx, signal_rx) = crossbeam_channel::unbounded();
        let tell = signal_tx.clone();
        let lost: StreamLost = Arc::new(move || {
            let _ = tell.send(MicSignal::Lost(origin.elapsed().as_millis() as u64));
        });
        // Windows' privacy switches first, as dictation reads them (vc-hunt-M8): on a clear Deny
        // the mic isn't opened (Windows may feed it silence), the call alone is recorded, and the
        // meeting says why.
        let blocked = self.sources.mic_blocked();
        let mic_blocked = blocked.is_some();
        // The mic picked in Settings, as dictation opens it (decision 78 (d)): the stored id first;
        // a name only one device has opens that device; a mic that isn't there records the Windows
        // default, and the meeting says which mic it used.
        let sources = &self.sources;
        let (opened, picked) = match blocked {
            Some(e) => (Err(e), Picked::Default),
            None => open_picked(
                self.picked.as_deref(),
                |device| sources.mic(device, origin, mic_tx.clone(), lost.clone()),
                || sources.mic_inputs(),
            ),
        };
        let mic_fallback = picked == Picked::Missing;
        if mic_fallback {
            log::warn!(
                "meeting: the mic picked in Settings isn't connected; recording the default"
            );
        }
        // No mic (none plugged in, or access denied): the call alone is recorded, and the meeting
        // says so (M3).
        let (mic, echo_cancelled, mic_name) = match opened {
            Ok(m) => {
                if !m.echo_cancelled {
                    log::warn!(
                        "meeting: the mic has no echo cancellation; the call may be heard twice"
                    );
                }
                (Some(m.running), m.echo_cancelled, m.name)
            }
            Err(e) => {
                log::warn!("meeting: no mic ({e:#}); recording the call only");
                (None, false, None)
            }
        };
        let recorded_mic = mic.is_some();
        // vc-mrec-H1: the mic counts as heard from when it opened.
        let mic_heard = Arc::new(AtomicU64::new(origin.elapsed().as_millis() as u64));
        // The recorded browser closing is told at once (VB C-1). Without a watch the silence
        // check still catches it, later.
        if let (CaptureSource::Browser, Some(pid)) = (source, target_pid) {
            match self.sources.watch_exit(pid, call_lost) {
                Ok(watch) => self.watch = Some(watch),
                Err(e) => log::warn!("meeting: the browser (pid {pid}) can't be watched: {e:#}"),
            }
        }
        self.call = Some(call);
        // Without a mic its channel closes here; with one the watch keeps it, for a reopened mic.
        self.mic = match mic {
            Some(mic) => {
                let setup = MicSetup {
                    sources: self.sources.clone(),
                    origin,
                    tx: mic_tx,
                    lost,
                    told: mic_changed,
                    retry: self.mic_retry,
                    stall: self.mic_stall,
                    heard: mic_heard.clone(),
                };
                Some(MicWatch::start(setup, mic, signal_tx, signal_rx)?)
            }
            None => None,
        };
        self.forwards = vec![
            forward(call_rx, Track::Call, frames.clone(), None)?,
            forward(mic_rx, Track::Mic, frames, Some((mic_heard, origin)))?,
        ];
        Ok(CaptureInfo {
            source,
            echo_cancelled,
            mic: recorded_mic,
            mic_name,
            mic_fallback,
            mic_blocked,
        })
    }

    fn stop(&mut self) {
        // Dropping each capture stops it and closes its channel, which ends its forwarder. The mic
        // watch stops retrying, and lets its mic and channel go.
        self.watch.take();
        self.call.take();
        self.mic.take();
        for f in self.forwards.drain(..) {
            let _ = f.join();
        }
    }
}

impl Drop for LiveCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the mic watch is told.
enum MicSignal {
    /// The mic's stream stopped by itself, at this meeting time (ms).
    Lost(u64),
    /// The meeting stopped.
    Stop,
}

/// What the mic watch reopens a lost mic with.
struct MicSetup {
    sources: Arc<dyn Sources>,
    origin: Instant,
    /// The mic track's channel.
    tx: Sender<Frame>,
    /// Handed to each mic opened, so its stream stopping reaches the watch.
    lost: StreamLost,
    /// Told when the mic is lost and when it is back.
    told: MicChanged,
    retry: Duration,
    /// vc-mrec-H1: how long the mic may send nothing before it is taken as lost.
    stall: Option<Duration>,
    /// When the mic track last got a frame, in meeting ms (its forwarder sets it).
    heard: Arc<AtomicU64>,
}

/// Keeps the meeting's mic recording (vc-hunt-H1): holds the open mic and, when its stream stops,
/// tells the meeting, then opens the Windows default at once and every `retry` until one opens
/// (told as back) or the meeting stops. Dropping it stops it, and the mic with it.
struct MicWatch {
    tell: Sender<MicSignal>,
    thread: Option<JoinHandle<()>>,
}

impl MicWatch {
    fn start(
        setup: MicSetup,
        mic: Running,
        tell: Sender<MicSignal>,
        rx: Receiver<MicSignal>,
    ) -> anyhow::Result<MicWatch> {
        let thread = std::thread::Builder::new()
            .name("meeting-mic-watch".into())
            .spawn(move || watch_mic(setup, mic, rx))?;
        Ok(MicWatch {
            tell,
            thread: Some(thread),
        })
    }
}

impl Drop for MicWatch {
    fn drop(&mut self) {
        let _ = self.tell.send(MicSignal::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The mic watch's thread: waits for the mic to be lost, then reopens one, until the stop.
fn watch_mic(setup: MicSetup, mic: Running, rx: Receiver<MicSignal>) {
    let mut mic = Some(mic);
    // vc-mrec-M1: when the mic in hand opened, so one that fails at once waits out a retry.
    let mut opened_at = Instant::now();
    // vc-mrec-H1: with a stall limit, the mic is looked at a few times per limit.
    let check = setup.stall.map(|s| (s / 4).max(Duration::from_millis(10)));
    loop {
        let signal = match check {
            Some(every) => rx.recv_timeout(every),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let at_ms = match signal {
            Ok(MicSignal::Lost(at_ms)) => at_ms,
            Ok(MicSignal::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => match gone_quiet(&setup) {
                Some(at_ms) => at_ms,
                None => continue,
            },
        };
        // The stopped capture is let go first: its thread has ended, or is ending.
        drop(mic.take());
        (setup.told)(MicChange::Lost { at_ms });
        let first = setup.retry.saturating_sub(opened_at.elapsed());
        match reopen(&setup, &rx, first) {
            Some(reopened) => {
                mic = Some(reopened);
                opened_at = Instant::now();
            }
            None => return,
        }
    }
}

/// vc-mrec-H1: when the mic has sent nothing for the stall limit, the meeting time it went quiet:
/// it is taken as lost, as a removed mic can stop without its stream saying so. Windows is asked
/// what inputs it lists, for the log.
fn gone_quiet(setup: &MicSetup) -> Option<u64> {
    let stall = setup.stall?.as_millis() as u64;
    let heard = setup.heard.load(AtomicOrdering::Relaxed);
    let now = setup.origin.elapsed().as_millis() as u64;
    if now.saturating_sub(heard) < stall {
        return None;
    }
    let listed = match setup.sources.mic_inputs() {
        Ok(inputs) => format!("{} input(s) listed", inputs.len()),
        Err(e) => format!("the inputs couldn't be listed ({e:#})"),
    };
    log::warn!(
        "meeting: the mic sent nothing for {} ms ({listed}); taken as lost",
        now - heard
    );
    Some(heard)
}

/// Opens the Windows default mic after `first` (at once for a mic that ran a while), then every
/// `retry`, until one opens (told as back) or the meeting stops (`None`). vc-mrec-M1: a lost
/// stream's word that comes during a wait doesn't cut it short, so nothing spins.
fn reopen(setup: &MicSetup, rx: &Receiver<MicSignal>, first: Duration) -> Option<Running> {
    let MicSetup {
        sources,
        origin,
        tx,
        lost,
        told,
        retry,
        heard,
        ..
    } = setup;
    let mut due = Instant::now() + first;
    let mut tries: u64 = 0;
    loop {
        match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(MicSignal::Stop) | Err(RecvTimeoutError::Disconnected) => return None,
            Ok(MicSignal::Lost(_)) => continue,
            Err(RecvTimeoutError::Timeout) => {}
        }
        match sources.mic(None, *origin, tx.clone(), lost.clone()) {
            Ok(m) => {
                let at_ms = origin.elapsed().as_millis() as u64;
                // vc-mrec-H1: the reopened mic gets a full stall limit to start sending.
                heard.store(at_ms, AtomicOrdering::Relaxed);
                let name = m.name.as_deref().unwrap_or("the Windows default");
                log::info!("meeting: the mic is back at {at_ms} ms on {name}");
                told(MicChange::Back {
                    at_ms,
                    name: m.name.clone(),
                    echo_cancelled: m.echo_cancelled,
                });
                return Some(m.running);
            }
            // Said once, then quietly: a meeting may go on for an hour without a mic.
            Err(e) if tries == 0 => log::warn!("meeting: no mic to reopen yet ({e:#}); retrying"),
            Err(e) => log::debug!("meeting: the mic still can't be reopened: {e:#}"),
        }
        tries += 1;
        due = Instant::now() + *retry;
    }
}

/// Samples per ms at the 16 kHz frame rate.
const PER_MS: u64 = 16;

/// A frame further than this behind what is written isn't rounding: it's a reopened capture's
/// padding.
const REWOUND_MS: u64 = 100;

/// Keeps one track on the meeting clock across a reopened capture (vc-hunt-H1). Each capture pads
/// from the meeting's origin to its first packet, so one reopened mid-meeting starts over audio
/// already written: that overlap is dropped, and what is left of its padding is the gap.
#[derive(Default)]
struct OnClock {
    /// Samples written so far.
    written: u64,
}

impl OnClock {
    /// The part of `frame` new to the track; none when there is none.
    fn place(&mut self, frame: Frame) -> Vec<Frame> {
        let mut out = Vec::new();
        // vc-mrec-M3: a capture's clock starts where it started, so the stretch the track missed
        // (a lost mic's gap) is padded here, a second at a time, and only that stretch.
        let start = frame.t_ms.saturating_mul(PER_MS);
        if start > self.written + REWOUND_MS * PER_MS {
            let mut gap = start - self.written;
            while gap > 0 {
                let n = gap.min(1_000 * PER_MS);
                out.push(Frame {
                    t_ms: self.written / PER_MS,
                    pcm: vec![0.0; n as usize],
                });
                self.written += n;
                gap -= n;
            }
        }
        out.extend(self.place_one(frame));
        out
    }

    fn place_one(&mut self, mut frame: Frame) -> Option<Frame> {
        let start = frame.t_ms.saturating_mul(PER_MS);
        if start.saturating_add(REWOUND_MS * PER_MS) < self.written {
            let behind = (self.written - start).min(frame.pcm.len() as u64) as usize;
            frame.pcm.drain(..behind);
            frame.t_ms = self.written / PER_MS;
        }
        if frame.pcm.is_empty() {
            return None;
        }
        self.written += frame.pcm.len() as u64;
        Some(frame)
    }
}

/// Tags one capture's frames with their track for the recorder, on the meeting clock (`OnClock`),
/// until the capture closes.
fn forward(
    rx: Receiver<Frame>,
    track: Track,
    tx: Sender<(Track, Frame)>,
    heard: Option<(Arc<AtomicU64>, Instant)>,
) -> anyhow::Result<JoinHandle<()>> {
    Ok(std::thread::Builder::new()
        .name(format!("meeting-{track:?}").to_lowercase())
        .spawn(move || {
            let mut clock = OnClock::default();
            // vc-mrec-H1: each frame from the device marks the track heard, overlap included.
            let mark = |f: Frame| {
                if let Some((heard, origin)) = &heard {
                    heard.store(origin.elapsed().as_millis() as u64, AtomicOrdering::Relaxed);
                }
                f
            };
            for frame in rx.into_iter().map(mark).flat_map(|f| clock.place(f)) {
                if tx.send((track, frame)).is_err() {
                    break;
                }
            }
        })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// Fake sources: record what was asked, fail on request, and hold each channel open like a
    /// running capture. No real device is ever opened (rule 7).
    #[derive(Default, Clone)]
    struct Fake {
        asked: Arc<Mutex<Vec<String>>>,
        process_fails: bool,
        no_aec: bool,
        no_mic: bool,
        /// Windows' privacy switches deny desktop apps the mic.
        mic_blocked: bool,
        /// The input devices; the first is the Windows default. A picked id opens only if listed.
        devices: Vec<MicInput>,
        /// The exit watch's callback, to "close" the browser by hand.
        exits: Arc<Mutex<Vec<CallLost>>>,
        /// Each opened mic's "the stream stopped" callback, to "unplug" the mic by hand.
        mic_lost: Arc<Mutex<Vec<StreamLost>>>,
        /// While set no mic opens, as with `no_mic`, but switchable mid-meeting.
        mics_down: Arc<AtomicBool>,
        /// While set each mic opens and its stream stops at once (a mic that keeps failing).
        mics_die: Arc<AtomicBool>,
        /// Each opened capture's frame channel, to send frames as its device would.
        call_txs: Arc<Mutex<Vec<Slot>>>,
        mic_txs: Arc<Mutex<Vec<Slot>>>,
    }

    /// A capture's channel, held as a device stream holds it: emptied when the capture is dropped.
    type Slot = Arc<Mutex<Option<Sender<Frame>>>>;

    /// A fake running capture: dropping it closes its channel, as stopping a stream does.
    struct Open(Slot);

    impl Drop for Open {
        fn drop(&mut self) {
            self.0.lock().unwrap().take();
        }
    }

    /// A running capture on `tx`, kept in `slots` so a test can send as its device would.
    fn open(slots: &Mutex<Vec<Slot>>, tx: Sender<Frame>) -> Running {
        let slot: Slot = Arc::new(Mutex::new(Some(tx)));
        slots.lock().unwrap().push(slot.clone());
        Box::new(Open(slot))
    }

    impl Sources for Fake {
        fn process(&self, pid: u32, _: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
            self.asked.lock().unwrap().push(format!("process {pid}"));
            anyhow::ensure!(!self.process_fails, "the process is gone");
            Ok(open(&self.call_txs, tx))
        }
        fn all_but(&self, pid: u32, _: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
            self.asked.lock().unwrap().push(format!("all_but {pid}"));
            Ok(open(&self.call_txs, tx))
        }
        fn mic(
            &self,
            device: Option<String>,
            _: Instant,
            tx: Sender<Frame>,
            lost: StreamLost,
        ) -> anyhow::Result<OpenedMic> {
            self.asked
                .lock()
                .unwrap()
                .push(format!("mic {}", device.as_deref().unwrap_or("default")));
            anyhow::ensure!(!self.no_mic, "no microphone");
            anyhow::ensure!(!self.mics_down.load(Ordering::SeqCst), "no microphone");
            let name = match &device {
                Some(id) => {
                    let d = self.devices.iter().find(|d| &d.id == id);
                    anyhow::ensure!(d.is_some(), "no such device");
                    d.map(|d| d.name.clone())
                }
                None => self.devices.first().map(|d| d.name.clone()),
            };
            self.mic_lost.lock().unwrap().push(lost.clone());
            let running = open(&self.mic_txs, tx);
            if self.mics_die.load(Ordering::SeqCst) {
                lost();
            }
            Ok(OpenedMic {
                running,
                echo_cancelled: !self.no_aec,
                name,
            })
        }
        fn mic_inputs(&self) -> anyhow::Result<Vec<MicInput>> {
            Ok(self.devices.clone())
        }
        fn mic_blocked(&self) -> Option<anyhow::Error> {
            let denied = crate::audio::mic::PRIVACY_DENIED;
            self.mic_blocked.then(|| anyhow::anyhow!(denied))
        }
        fn watch_exit(&self, pid: u32, gone: CallLost) -> anyhow::Result<Running> {
            self.asked.lock().unwrap().push(format!("watch {pid}"));
            self.exits.lock().unwrap().push(gone);
            Ok(Box::new(()))
        }
    }

    fn start(fake: &Fake, pid: Option<u32>) -> (LiveCapture, CaptureInfo) {
        start_told(fake, pid, Arc::new(|| {}))
    }

    fn start_told(fake: &Fake, pid: Option<u32>, lost: CallLost) -> (LiveCapture, CaptureInfo) {
        let mut c = LiveCapture::with(Box::new(fake.clone()));
        let (tx, _rx) = crossbeam_channel::unbounded();
        let info = c
            .start(pid, Instant::now(), tx, lost, Arc::new(|_| {}))
            .unwrap();
        (c, info)
    }

    /// How long a test waits for what should happen at once, and how often a lost mic is retried.
    const SOON: std::time::Duration = std::time::Duration::from_secs(5);
    const RETRY: std::time::Duration = std::time::Duration::from_millis(20);

    /// Starts a capture on `fake` (recording `picked`), retrying a lost mic every `RETRY`; what it
    /// says of the mic arrives on the returned receiver, and the frames the recorder gets on the
    /// other.
    fn start_watching_mic(
        fake: &Fake,
        picked: Option<&str>,
    ) -> (LiveCapture, Receiver<MicChange>, Receiver<(Track, Frame)>) {
        let mut c = LiveCapture::with(Box::new(fake.clone()))
            .picking(picked.map(String::from))
            .mic_retry(RETRY);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (told_tx, told_rx) = crossbeam_channel::unbounded();
        let told: MicChanged = Arc::new(move |m| {
            let _ = told_tx.send(m);
        });
        c.start(Some(4242), Instant::now(), tx, Arc::new(|| {}), told)
            .unwrap();
        (c, told_rx, rx)
    }

    /// The mic's stream stopping, as WASAPI reports an unplugged mic or a dropped headset.
    fn unplug(fake: &Fake) {
        let lost = fake.mic_lost.lock().unwrap().last().cloned();
        lost.expect("the mic was given a way to say it stopped")();
    }

    /// vc-hunt-H1 (a): a mic that stops mid-meeting is told at once, not left to look recorded.
    #[test]
    fn a_mic_lost_mid_meeting_is_told_at_once() {
        let fake = Fake::default();
        let (mut c, told, _frames) = start_watching_mic(&fake, None);
        assert!(told.try_recv().is_err(), "the mic is recording");
        unplug(&fake);
        match told.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(MicChange::Lost { .. }) => {}
            other => panic!("expected the mic lost at once, got {other:?}"),
        }
        c.stop();
    }

    /// Waits up to `SOON` for `ok`.
    fn eventually(mut ok: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + SOON;
        while Instant::now() < until {
            if ok() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        ok()
    }

    /// Sends `frame` as the newest capture in `slots` would.
    fn send_on(slots: &Mutex<Vec<Slot>>, frame: Frame) {
        let slot = slots.lock().unwrap().last().cloned();
        let tx = slot.expect("a capture opened").lock().unwrap().clone();
        tx.expect("it is still open").send(frame).unwrap();
    }

    fn told_next(told: &Receiver<MicChange>) -> Option<MicChange> {
        told.recv_timeout(SOON).ok()
    }

    /// The next frame with sound on the recorder's channel. The silence before it (what the track
    /// missed, vc-mrec-M3) is on the same track and leads straight up to it.
    fn after_the_gap(frames: &Receiver<(Track, Frame)>, track: Track) -> Option<Frame> {
        let mut silent_to = 0;
        loop {
            let (on, frame) = frames.recv_timeout(SOON).ok()?;
            assert_eq!(on, track);
            assert_eq!(frame.t_ms, silent_to, "no hole before it");
            if frame.pcm.iter().any(|&s| s != 0.0) {
                return Some(frame);
            }
            silent_to += frame.pcm.len() as u64 / PER_MS;
        }
    }

    /// vc-hunt-H1 (b): a lost mic reopens by itself on the Windows default; the meeting is told it
    /// is back, and the mic's frames reach the recorder again.
    #[test]
    fn a_lost_mic_reopens_on_the_default_and_records_again() {
        let fake = with_devices();
        let (mut c, told, frames) = start_watching_mic(&fake, Some("wasapi:{jabra}"));
        unplug(&fake);
        assert!(matches!(told_next(&told), Some(MicChange::Lost { .. })));
        assert!(matches!(told_next(&told), Some(MicChange::Back { .. })));
        assert_eq!(mics_asked(&fake), ["mic wasapi:{jabra}", "mic default"]);
        let spoken = Frame {
            t_ms: 5_000,
            pcm: vec![0.5; 160],
        };
        send_on(&fake.mic_txs, spoken.clone());
        assert_eq!(after_the_gap(&frames, Track::Mic), Some(spoken));
        c.stop();
    }

    /// vc-mrec-H1: a removed mic that just stops sending, with no word from its stream, is taken
    /// as lost once it has sent nothing for the stall limit, told, and reopened on the default. A
    /// mic that keeps sending is never taken as lost.
    #[test]
    fn a_mic_that_goes_quiet_without_a_word_is_lost_and_reopened() {
        let stall = std::time::Duration::from_millis(300);
        let fake = with_devices();
        let mut c = LiveCapture::with(Box::new(fake.clone()))
            .picking(Some("wasapi:{jabra}".into()))
            .mic_retry(RETRY)
            .mic_stall(Some(stall));
        let (tx, _frames) = crossbeam_channel::unbounded();
        let (told_tx, told) = crossbeam_channel::unbounded();
        let mic_changed: MicChanged = Arc::new(move |m| {
            let _ = told_tx.send(m);
        });
        c.start(Some(4242), Instant::now(), tx, Arc::new(|| {}), mic_changed)
            .unwrap();
        // Sending every 50 ms for twice the limit: still recording.
        for i in 0..12 {
            send_on(
                &fake.mic_txs,
                Frame {
                    t_ms: i * 50,
                    pcm: vec![0.0; 800],
                },
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(told.try_recv().is_err(), "a mic that sends is not lost");
        // Then nothing, and its stream never says so.
        assert!(matches!(told_next(&told), Some(MicChange::Lost { .. })));
        assert!(matches!(told_next(&told), Some(MicChange::Back { .. })));
        assert_eq!(
            mics_asked(&fake)[..2],
            ["mic wasapi:{jabra}", "mic default"]
        );
        c.stop();
    }

    /// vc-mrec-M2: the mic coming back names the mic it opened (the Windows default) and says
    /// whether it has echo cancellation, so the meeting never switches mics without saying so.
    #[test]
    fn a_mic_that_comes_back_names_the_mic_and_its_echo_state() {
        let fake = Fake {
            no_aec: true,
            ..with_devices()
        };
        let (mut c, told, _frames) = start_watching_mic(&fake, Some("wasapi:{jabra}"));
        unplug(&fake);
        assert!(matches!(told_next(&told), Some(MicChange::Lost { .. })));
        let default = fake.devices[0].name.clone();
        match told_next(&told) {
            Some(MicChange::Back {
                name,
                echo_cancelled,
                ..
            }) => {
                assert_eq!(name, Some(default));
                assert!(!echo_cancelled);
            }
            other => panic!("expected the mic back, got {other:?}"),
        }
        c.stop();
    }

    /// vc-mrec-M1: a mic that opens and fails at once again and again is tried once per retry
    /// wait, never in a tight loop.
    #[test]
    fn a_mic_that_keeps_failing_is_tried_once_per_retry_wait() {
        let fake = with_devices();
        let retry = std::time::Duration::from_millis(100);
        let mut c = LiveCapture::with(Box::new(fake.clone())).mic_retry(retry);
        let (tx, _frames) = crossbeam_channel::unbounded();
        c.start(
            Some(4242),
            Instant::now(),
            tx,
            Arc::new(|| {}),
            Arc::new(|_| {}),
        )
        .unwrap();
        fake.mics_die.store(true, Ordering::SeqCst);
        unplug(&fake);
        std::thread::sleep(std::time::Duration::from_millis(550));
        let tries = mics_asked(&fake).len() - 1;
        c.stop();
        // At once, then about every 100 ms: some 6 in 550 ms. A tight loop makes thousands.
        assert!((1..=8).contains(&tries), "{tries} reopen tries in 550 ms");
    }

    /// vc-hunt-H1 (c): with no mic to reopen it keeps trying while the meeting goes on, the call is
    /// still recorded, and a mic plugged back in is picked up.
    #[test]
    fn with_no_mic_it_keeps_trying_and_the_call_still_records() {
        let fake = Fake::default();
        let (mut c, told, frames) = start_watching_mic(&fake, None);
        fake.mics_down.store(true, Ordering::SeqCst);
        unplug(&fake);
        assert!(matches!(told_next(&told), Some(MicChange::Lost { .. })));
        assert!(
            eventually(|| mics_asked(&fake).len() >= 4),
            "it keeps trying: {:?}",
            mics_asked(&fake)
        );
        assert!(told.try_recv().is_err(), "not back while no mic opens");
        let call = Frame {
            t_ms: 7_000,
            pcm: vec![0.25; 160],
        };
        send_on(&fake.call_txs, call.clone());
        assert_eq!(after_the_gap(&frames, Track::Call), Some(call));
        fake.mics_down.store(false, Ordering::SeqCst);
        assert!(matches!(told_next(&told), Some(MicChange::Back { .. })));
        c.stop();
    }

    /// vc-hunt-H1 (d): stopping the meeting stops the retrying, and closes the mic's channel.
    #[test]
    fn stopping_the_meeting_stops_retrying_the_mic() {
        let fake = Fake::default();
        let (mut c, told, frames) = start_watching_mic(&fake, None);
        fake.mics_down.store(true, Ordering::SeqCst);
        unplug(&fake);
        assert!(matches!(told_next(&told), Some(MicChange::Lost { .. })));
        assert!(eventually(|| mics_asked(&fake).len() >= 3));
        c.stop();
        let tried = mics_asked(&fake).len();
        std::thread::sleep(RETRY * 10);
        assert_eq!(
            mics_asked(&fake).len(),
            tried,
            "no mic is tried after the stop"
        );
        assert!(told.try_recv().is_err(), "nothing is told after the stop");
        assert!(
            frames.recv_timeout(SOON).is_err(),
            "every frame channel closed with the stop"
        );
    }

    /// vc-hunt-H1: a reopened mic's clock pads from the meeting's start again. What overlaps the
    /// audio already written is dropped, so the track stays on the meeting clock and the gap is
    /// silence; a frame a few samples early (rounding) is kept whole.
    #[test]
    fn a_reopened_capture_keeps_its_track_on_the_meeting_clock() {
        let frame = |t_ms: u64, level: f32, ms: usize| Frame {
            t_ms,
            pcm: vec![level; ms * 16],
        };
        let mut c = OnClock::default();
        assert_eq!(c.place(frame(0, 0.5, 1_000)), vec![frame(0, 0.5, 1_000)]);
        // Lost at 1 s; the reopened mic's first packet, at 3 s, comes after 3 s of padding.
        assert_eq!(
            c.place(frame(0, 0.0, 3_000)),
            vec![frame(1_000, 0.0, 2_000)]
        );
        let packet = frame(3_000, 0.5, 10);
        assert_eq!(c.place(packet.clone()), vec![packet]);
        let early = Frame {
            t_ms: 3_009,
            pcm: vec![0.5; 160],
        };
        assert_eq!(c.place(early.clone()), vec![early]);
        // Padding wholly inside what's written is dropped.
        assert_eq!(c.place(frame(0, 0.0, 500)), vec![]);
    }

    /// vc-mrec-M3: a mic reopened late in a meeting starts its frames where it started, so the
    /// track pads only the gap it missed, in pieces of a second at most: never the whole meeting
    /// again (some 230 MB an hour).
    #[test]
    fn a_track_pads_only_the_gap_a_reopened_capture_missed() {
        let mut c = OnClock::default();
        assert_eq!(
            c.place(Frame {
                t_ms: 0,
                pcm: vec![0.5; 16_000]
            })
            .len(),
            1
        );
        // Lost at 1 s; the reopened mic's first packet is at 3.5 s, with no padding of its own.
        let first = Frame {
            t_ms: 3_500,
            pcm: vec![0.5; 160],
        };
        let out = c.place(first.clone());
        let (pad, last) = out.split_at(out.len() - 1);
        assert_eq!(last, [first]);
        assert_eq!(pad.iter().map(|f| f.pcm.len()).sum::<usize>(), 2_500 * 16);
        assert!(pad
            .iter()
            .all(|f| f.pcm.len() <= 16_000 && f.pcm.iter().all(|s| *s == 0.0)));
        assert_eq!(pad.first().map(|f| f.t_ms), Some(1_000));
    }

    /// VB H1: the call's browser first; everything but Whisper only when there's none or it fails,
    /// and the meeting is told which it got.
    #[test]
    fn the_call_browser_first_then_everything_but_whisper() {
        let own = std::process::id();
        let fake = Fake::default();
        let (mut c, info) = start(&fake, Some(4242));
        c.stop();
        assert_eq!(info.source, CaptureSource::Browser);
        assert!(info.echo_cancelled);
        assert_eq!(
            *fake.asked.lock().unwrap(),
            ["process 4242", "mic default", "watch 4242"]
        );

        let fake = Fake {
            process_fails: true,
            ..Fake::default()
        };
        let (_c, info) = start(&fake, Some(4242));
        assert_eq!(info.source, CaptureSource::AllButWhisper);
        assert_eq!(
            *fake.asked.lock().unwrap(),
            [
                "process 4242".to_string(),
                format!("all_but {own}"),
                "mic default".into()
            ]
        );

        let fake = Fake::default();
        let (_c, info) = start(&fake, None);
        assert_eq!(info.source, CaptureSource::AllButWhisper);
        assert_eq!(
            *fake.asked.lock().unwrap(),
            [format!("all_but {own}"), "mic default".to_string()]
        );
    }

    #[test]
    fn a_mic_without_echo_cancellation_is_reported() {
        let fake = Fake {
            no_aec: true,
            ..Fake::default()
        };
        let (_c, info) = start(&fake, Some(1));
        assert!(!info.echo_cancelled);
    }

    #[test]
    fn frames_reach_the_recorder_tagged_with_their_track_until_the_capture_closes() {
        let (cap_tx, cap_rx) = crossbeam_channel::unbounded();
        let (rec_tx, rec_rx) = crossbeam_channel::unbounded();
        let f = forward(cap_rx, Track::Call, rec_tx, None).unwrap();
        let frame = Frame {
            t_ms: 40,
            pcm: vec![0.5; 320],
        };
        cap_tx.send(frame.clone()).unwrap();
        drop(cap_tx);
        f.join().unwrap();
        assert_eq!(
            rec_rx.try_iter().collect::<Vec<_>>(),
            vec![(Track::Call, frame)]
        );
    }

    /// M3: with no mic the call is still recorded, and the meeting is told the mic isn't.
    #[test]
    fn without_a_mic_the_call_alone_is_recorded() {
        let fake = Fake {
            no_mic: true,
            ..Fake::default()
        };
        let (mut c, info) = start(&fake, Some(4242));
        assert_eq!(info.source, CaptureSource::Browser);
        assert!(!info.mic);
        assert!(!info.echo_cancelled);
        c.stop();
        assert_eq!(
            *fake.asked.lock().unwrap(),
            ["process 4242", "mic default", "watch 4242"]
        );
    }

    /// vc-hunt-M8: with Windows' privacy switches denying desktop apps the mic (it may feed silence
    /// rather than refuse), the mic isn't opened: the call alone is recorded, and the meeting is
    /// told why.
    #[test]
    fn a_mic_windows_blocks_is_left_closed_and_the_call_records_alone() {
        let fake = Fake {
            mic_blocked: true,
            ..Fake::default()
        };
        let (mut c, info) = start(&fake, Some(4242));
        assert_eq!(info.source, CaptureSource::Browser);
        assert!(!info.mic && info.mic_blocked);
        assert!(mics_asked(&fake).is_empty(), "the mic isn't opened");
        c.stop();
        let fake = Fake::default();
        let (_c, info) = start(&fake, Some(4242));
        assert!(info.mic && !info.mic_blocked);
    }

    /// VB C-1: the recorded browser closing is told; everything-but-Whisper has no browser to watch.
    #[test]
    fn the_recorded_browser_closing_is_told() {
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t = told.clone();
        let fake = Fake::default();
        let (_c, _) = start_told(
            &fake,
            Some(4242),
            Arc::new(move || {
                t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
        );
        let exits = fake.exits.lock().unwrap().clone();
        assert_eq!(exits.len(), 1);
        exits[0]();
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);

        let fake = Fake::default();
        let (_c, _) = start(&fake, None);
        assert!(fake.exits.lock().unwrap().is_empty());
    }

    fn input(id: &str, name: &str, is_default: bool) -> MicInput {
        MicInput {
            id: id.into(),
            name: name.into(),
            is_default,
        }
    }

    fn with_devices() -> Fake {
        Fake {
            devices: vec![
                input("wasapi:{realtek}", "Microphone (Realtek(R) Audio)", true),
                input("wasapi:{jabra}", "Headset Microphone (Jabra)", false),
            ],
            ..Fake::default()
        }
    }

    fn start_picking(fake: &Fake, picked: Option<&str>) -> CaptureInfo {
        let mut c = LiveCapture::with(Box::new(fake.clone())).picking(picked.map(String::from));
        let (tx, _rx) = crossbeam_channel::unbounded();
        let info = c
            .start(
                Some(4242),
                Instant::now(),
                tx,
                Arc::new(|| {}),
                Arc::new(|_| {}),
            )
            .unwrap();
        c.stop();
        info
    }

    fn mics_asked(fake: &Fake) -> Vec<String> {
        fake.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.starts_with("mic"))
            .cloned()
            .collect()
    }

    /// Decision 78 (d): a meeting records the mic picked in Settings, as dictation does, and names it.
    #[test]
    fn meetings_record_the_mic_picked_in_settings() {
        let fake = with_devices();
        let info = start_picking(&fake, Some("wasapi:{jabra}"));
        assert_eq!(mics_asked(&fake), ["mic wasapi:{jabra}"]);
        assert_eq!(info.mic_name.as_deref(), Some("Headset Microphone (Jabra)"));
        assert!(!info.mic_fallback);
        assert!(info.mic);
    }

    /// A picked mic that isn't connected: the Windows default is recorded and the meeting says so,
    /// naming the mic it used.
    #[test]
    fn a_missing_picked_mic_records_the_default_and_says_which() {
        let fake = with_devices();
        let info = start_picking(&fake, Some("wasapi:{unplugged}"));
        assert_eq!(mics_asked(&fake), ["mic wasapi:{unplugged}", "mic default"]);
        assert!(info.mic_fallback);
        assert_eq!(
            info.mic_name.as_deref(),
            Some("Microphone (Realtek(R) Audio)")
        );
    }

    /// No pick (or "default"): the default, with no notice.
    #[test]
    fn no_pick_records_the_default_quietly() {
        for picked in [None, Some("default"), Some("")] {
            let fake = with_devices();
            let info = start_picking(&fake, picked);
            assert_eq!(mics_asked(&fake), ["mic default"], "{picked:?}");
            assert!(!info.mic_fallback);
            assert_eq!(
                info.mic_name.as_deref(),
                Some("Microphone (Realtek(R) Audio)")
            );
        }
    }

    /// An older setting that stored the mic's name opens that device by its id, as dictation does.
    #[test]
    fn a_stored_name_opens_its_device() {
        let fake = with_devices();
        let info = start_picking(&fake, Some("Headset Microphone (Jabra)"));
        assert_eq!(
            mics_asked(&fake),
            ["mic Headset Microphone (Jabra)", "mic wasapi:{jabra}"]
        );
        assert!(!info.mic_fallback);
        assert_eq!(info.mic_name.as_deref(), Some("Headset Microphone (Jabra)"));
    }

    #[test]
    fn a_stored_id_is_opened_by_its_windows_endpoint_id() {
        assert_eq!(
            endpoint_id("wasapi:{0.0.1.00000000}.{abc}"),
            "{0.0.1.00000000}.{abc}"
        );
        assert_eq!(
            endpoint_id("{0.0.1.00000000}.{abc}"),
            "{0.0.1.00000000}.{abc}"
        );
    }
}
