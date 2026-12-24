//! Per-process loopback capture for meetings (t7 Task 1): the call browser's process tree, or
//! everything except Whisper's own process tree when the browser's audio can't be followed.
//! Built on the `wasapi` crate (MIT); `Capture` is shared with the echo-cancelled mic in `aec.rs`.

use super::Frame;
use crossbeam_channel::Sender;
use std::time::Instant;

/// Told once when a capture's stream stops by itself, on its own thread (the device went away: a
/// mic unplugged, a Bluetooth headset dropped), never when the capture is dropped.
pub type StreamLost = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Samples per millisecond at the 16 kHz frame rate.
const PER_MS: u64 = 16;

/// A later packet within this much of the expected time is scheduling jitter, not silence.
const GAP_MS: u64 = 100;

/// The most a packet loses to a fast device clock: 2 ms, too short to cut a word (vc-mrec-L1).
const TRIM_STEP: usize = 32;

/// Further ahead than this isn't a clock's drift (trimmed long before): the overlap goes at once.
const BIG_AHEAD_MS: u64 = 1_000;

/// When a packet of `samples` read at `read_at` was first heard, in ms since `origin` (the
/// meeting's start); never before it.
pub(crate) fn heard_ms(origin: Instant, read_at: Instant, samples: usize) -> u64 {
    (read_at.saturating_duration_since(origin).as_millis() as u64)
        .saturating_sub(samples as u64 / PER_MS)
}

/// Places captured packets on the meeting clock (ms since the meeting's origin), filling gaps with
/// silence so the call and mic tracks stay aligned when the source plays nothing, and dropping what
/// a device clock running fast has put ahead of it (vc-hunt-L10).
#[derive(Default)]
pub(crate) struct Clocked {
    written: u64,
}

impl Clocked {
    /// vc-mrec-M3: a clock for a capture that started at `start_ms` on the meeting clock: nothing
    /// before it is padded (a mic reopened late in a meeting).
    pub(crate) fn starting_at(start_ms: u64) -> Clocked {
        Clocked {
            written: start_ms.saturating_mul(PER_MS),
        }
    }

    /// `at_ms` is when the packet's first sample was heard. Returns the frames to send (none when
    /// all of it was already written).
    pub(crate) fn place(&mut self, at_ms: u64, mut pcm: Vec<f32>) -> Vec<Frame> {
        let mut out = Vec::with_capacity(2);
        let now_ms = self.written / PER_MS;
        if at_ms > now_ms + GAP_MS {
            let gap = at_ms * PER_MS - self.written;
            out.push(Frame {
                t_ms: now_ms,
                pcm: vec![0.0; gap as usize],
            });
            self.written += gap;
        } else if now_ms > at_ms + GAP_MS {
            // Ahead by more than jitter: a fast device clock's drift is trimmed back TRIM_STEP a
            // packet, never a word at once (vc-mrec-L1); further than BIG_AHEAD_MS isn't drift,
            // and the whole overlap with what's written is dropped.
            let overlap = (self.written - at_ms * PER_MS) as usize;
            let ahead = if now_ms > at_ms + BIG_AHEAD_MS {
                overlap
            } else {
                overlap.min(TRIM_STEP)
            };
            if ahead >= pcm.len() {
                return out;
            }
            pcm.drain(..ahead);
        }
        let len = pcm.len() as u64;
        out.push(Frame {
            t_ms: self.written / PER_MS,
            pcm,
        });
        self.written += len;
        out
    }
}

/// A running loopback capture; dropping it stops the capture.
pub struct Loopback {
    _capture: imp::Capture,
}

impl Loopback {
    /// Captures `pid` and its child processes (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`).
    /// `pid` must be the browser's top process. Frames are stamped in ms since `origin`, the
    /// meeting's start, so every track of a meeting shares one clock.
    pub fn process(pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Loopback> {
        let (capture, ()) = imp::Capture::start(
            "call capture",
            move || imp::open_loopback(pid, true),
            origin,
            tx,
            None,
        )?;
        Ok(Loopback { _capture: capture })
    }

    /// Captures every process except `exclude_pid` and its child processes
    /// (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`); plain endpoint loopback can't exclude one.
    /// Frames are stamped in ms since `origin`, as in [`Loopback::process`].
    pub fn all_but(
        exclude_pid: u32,
        origin: Instant,
        tx: Sender<Frame>,
    ) -> anyhow::Result<Loopback> {
        let (capture, ()) = imp::Capture::start(
            "fallback call capture",
            move || imp::open_loopback(exclude_pid, false),
            origin,
            tx,
            None,
        )?;
        Ok(Loopback { _capture: capture })
    }
}

#[cfg(windows)]
pub(super) mod imp {
    use super::{heard_ms, Clocked, Frame, StreamLost};
    use crossbeam_channel::Sender;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::Instant;
    use wasapi::{
        AudioCaptureClient, AudioClient, Direction, Handle, SampleType, StreamMode, WaveFormat,
    };

    /// Every capture asks for 16 kHz mono float and lets the audio engine convert
    /// (AUTOCONVERTPCM), so no resampler runs here. Process-loopback clients have no mix format.
    pub(in crate::audio) fn format() -> WaveFormat {
        WaveFormat::new(32, 32, SampleType::Float, 16_000, 1, None)
    }

    pub(in crate::audio) fn mode() -> StreamMode {
        StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 200_000,
        }
    }

    pub(super) fn open_loopback(pid: u32, include_tree: bool) -> anyhow::Result<(AudioClient, ())> {
        let mut client = AudioClient::new_application_loopback_client(pid, include_tree)?;
        client.initialize_client(&format(), Direction::Capture, mode(), None)?;
        Ok((client, ()))
    }

    /// A capture thread; dropping it stops the stream and closes the frame channel.
    pub(in crate::audio) struct Capture {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Capture {
        /// Runs `open` on a new COM (MTA) thread, then streams the client's audio to `tx` until
        /// dropped. Returns once the stream has started, with what `open` returned beside the client.
        /// A stream that fails by itself (the device went away) tells `lost`, then ends.
        pub(in crate::audio) fn start<T: Send + 'static>(
            name: &str,
            open: impl FnOnce() -> anyhow::Result<(AudioClient, T)> + Send + 'static,
            origin: Instant,
            tx: Sender<Frame>,
            lost: Option<StreamLost>,
        ) -> anyhow::Result<(Capture, T)> {
            let stop = Arc::new(AtomicBool::new(false));
            let (ready_tx, ready_rx) = crossbeam_channel::bounded::<anyhow::Result<T>>(1);
            let thread_stop = stop.clone();
            let label = name.to_string();
            let thread = std::thread::Builder::new()
                .name(label.clone())
                .spawn(move || match open_stream(open) {
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                    Ok((client, event, capture, extra)) => {
                        let _ = ready_tx.send(Ok(extra));
                        let pumped = pump(&event, &capture, origin, &tx, &thread_stop);
                        let _ = client.stop_stream();
                        // Nothing more is sent from this stream once `lost` is told.
                        drop(tx);
                        if let Err(e) = pumped {
                            log::error!("{label} stopped: {e:#}");
                            let told = lost.filter(|_| !thread_stop.load(Ordering::Relaxed));
                            if let Some(lost) = told {
                                lost();
                            }
                        }
                    }
                })?;
            let extra = ready_rx
                .recv()
                .map_err(|_| anyhow::anyhow!("{name} thread ended before starting"))??;
            Ok((
                Capture {
                    stop,
                    thread: Some(thread),
                },
                extra,
            ))
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Joins COM (MTA) on this thread, opens the client and starts its stream.
    fn open_stream<T>(
        open: impl FnOnce() -> anyhow::Result<(AudioClient, T)>,
    ) -> anyhow::Result<(AudioClient, Handle, AudioCaptureClient, T)> {
        wasapi::initialize_mta().ok()?;
        let (client, extra) = open()?;
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        client.start_stream()?;
        Ok((client, event, capture, extra))
    }

    /// Reads packets until `stop`, placing each on the meeting clock by when it was heard. wasapi
    /// already zeroes packets flagged SILENT; a DATA_DISCONTINUITY (a glitch) needs no handling here,
    /// since each packet is stamped from the clock, so a lost stretch becomes a padded gap.
    fn pump(
        event: &Handle,
        capture: &AudioCaptureClient,
        origin: Instant,
        tx: &Sender<Frame>,
        stop: &AtomicBool,
    ) -> anyhow::Result<()> {
        // vc-mrec-M3: the clock starts where this capture started; the track pads anything before.
        let mut clock = Clocked::starting_at(origin.elapsed().as_millis() as u64);
        let mut bytes = VecDeque::new();
        while !stop.load(Ordering::Relaxed) {
            // A timeout only means the source played nothing; the stop flag is checked each 100 ms.
            if event.wait_for_event(100).is_err() {
                continue;
            }
            while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                if capture
                    .read_from_device_to_deque(&mut bytes)?
                    .flags
                    .data_discontinuity
                {
                    log::debug!("capture glitch (data discontinuity); the gap is padded by time");
                }
            }
            if bytes.is_empty() {
                continue;
            }
            let pcm: Vec<f32> = bytes
                .make_contiguous()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            bytes.clear();
            let at = heard_ms(origin, Instant::now(), pcm.len());
            for frame in clock.place(at, pcm) {
                if tx.send(frame).is_err() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// Off Windows (the app ships for Windows only; this keeps the crate building) there is no capture.
#[cfg(not(windows))]
pub(super) mod imp {
    use super::{Frame, StreamLost};
    use crossbeam_channel::Sender;

    pub(in crate::audio) struct Capture;

    pub(super) fn open_loopback(_pid: u32, _include_tree: bool) -> anyhow::Result<((), ())> {
        anyhow::bail!("meeting capture needs Windows")
    }

    impl Capture {
        pub(in crate::audio) fn start<C, T>(
            _name: &str,
            open: impl FnOnce() -> anyhow::Result<(C, T)>,
            _origin: std::time::Instant,
            _tx: Sender<Frame>,
            _lost: Option<StreamLost>,
        ) -> anyhow::Result<(Capture, T)> {
            let (_, extra) = open()?;
            Ok((Capture, extra))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ms` milliseconds of `level`, stamped at `t_ms`.
    fn frame(t_ms: u64, level: f32, ms: usize) -> Frame {
        Frame {
            t_ms,
            pcm: vec![level; ms * 16],
        }
    }

    #[test]
    fn packets_are_stamped_on_the_meeting_clock() {
        let origin = Instant::now();
        let read_at = origin + std::time::Duration::from_millis(500);
        // A 10 ms packet read 500 ms after the meeting started was heard at 490 ms.
        assert_eq!(heard_ms(origin, read_at, 160), 490);
        // Never before the meeting's start.
        assert_eq!(heard_ms(read_at, origin, 160), 0);
    }

    #[test]
    fn first_packet_after_the_origin_is_padded_from_zero() {
        let mut c = Clocked::default();
        // A capture started 300 ms into the meeting: its first packet keeps its meeting time.
        assert_eq!(
            c.place(300, vec![0.5; 160]),
            vec![frame(0, 0.0, 300), frame(300, 0.5, 10)]
        );
    }

    /// vc-mrec-M3: a capture started 40 minutes into a meeting (a reopened mic) pads nothing before
    /// it started: its first packet is sent alone, at its own time.
    #[test]
    fn a_capture_started_late_pads_nothing_before_it_started() {
        let mut c = Clocked::starting_at(2_400_000);
        assert_eq!(
            c.place(2_400_300, vec![0.5; 160]),
            vec![frame(2_400_000, 0.0, 300), frame(2_400_300, 0.5, 10)]
        );
    }

    #[test]
    fn packets_follow_each_other() {
        let mut c = Clocked::default();
        assert_eq!(c.place(0, vec![0.5; 160]), vec![frame(0, 0.5, 10)]);
        assert_eq!(c.place(10, vec![0.5; 160]), vec![frame(10, 0.5, 10)]);
    }

    #[test]
    fn gap_is_filled_with_silence() {
        let mut c = Clocked::default();
        c.place(0, vec![0.5; 160]);
        // Nothing played for 490 ms, then a packet.
        let out = c.place(500, vec![0.5; 160]);
        assert_eq!(out, vec![frame(10, 0.0, 490), frame(500, 0.5, 10)]);
    }

    #[test]
    fn jitter_is_not_padded_and_late_packets_are_kept() {
        let mut c = Clocked::default();
        c.place(0, vec![0.5; 160]);
        // 50 ms late is scheduling jitter, not silence.
        assert_eq!(c.place(60, vec![0.5; 160]), vec![frame(10, 0.5, 10)]);
        // A packet stamped before what's written is appended, never dropped.
        assert_eq!(c.place(5, vec![0.5; 160]), vec![frame(20, 0.5, 10)]);
    }

    /// vc-hunt-L10: a device clock running fast puts its track ahead of the meeting clock. Past the
    /// jitter allowance it is trimmed back, `TRIM_STEP` a packet (vc-mrec-L1), as a slow clock's
    /// gap is filled, so the call and the mic stay aligned. Over `BIG_AHEAD_MS` ahead isn't a
    /// clock's drift: the overlap goes at once.
    #[test]
    fn a_fast_device_clock_is_trimmed_back_to_the_meeting_clock() {
        let mut c = Clocked::default();
        // 300 ms written by 0 ms on the meeting clock ...
        c.place(0, vec![0.5; 300 * 16]);
        // ... so a packet heard at 150 ms is 150 ms ahead: it loses TRIM_STEP from its start, not
        // the whole overlap, and follows what's written.
        let trimmed = Frame {
            t_ms: 300,
            pcm: vec![0.5; 200 * 16 - TRIM_STEP],
        };
        assert_eq!(c.place(150, vec![0.5; 200 * 16]), vec![trimmed]);
        // Within the jitter allowance it is appended, as before (498 ms written).
        assert_eq!(c.place(400, vec![0.5; 160]), vec![frame(498, 0.5, 10)]);
        // 2 s more within the allowance, then a packet heard 1.5 s before what's written: no
        // drift does that, so it adds nothing.
        c.place(500, vec![0.5; 2_000 * 16]);
        assert!(c.place(1_000, vec![0.5; 160]).is_empty());
    }

    /// vc-mrec-L1: a device clock 5% fast is trimmed back a little at a time: no packet loses more
    /// than `TRIM_STEP`, so no stretch of speech is cut, and the track stays within the jitter
    /// allowance (and two packets) of the meeting clock.
    #[test]
    fn a_fast_device_clock_is_trimmed_a_little_at_a_time() {
        let mut c = Clocked::default();
        // Every 10 ms on the meeting clock brings 10.5 ms of audio.
        for i in 0..1_000u64 {
            let kept: usize = c
                .place(i * 10, vec![0.5; 168])
                .iter()
                .map(|f| f.pcm.len())
                .sum();
            assert!(
                kept >= 168 - TRIM_STEP,
                "packet {i} lost {} samples",
                168 - kept
            );
        }
        let ahead = c.written / PER_MS - 9_990;
        assert!(ahead <= GAP_MS + 21, "{ahead} ms ahead");
    }
}
