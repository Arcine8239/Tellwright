//! Audio from files for the real-app end-to-end tests (decision 111 §1). Compiled only into a
//! `desktop-tests` build and used only by a test instance (`WHISPER_TEST_INSTANCE=1`): a release
//! build contains none of it.
//!
//! `WHISPER_TEST_AUDIO` names a folder. Opening the mic plays `mic.wav` from it at real speed, then
//! silence until the mic is closed; a meeting also plays `call.wav` as the call. Both must be 16 kHz
//! mono 16-bit PCM. Fail closed: with the folder unset or a file missing or in another format,
//! opening fails, and a test instance never opens the real mic, the speakers' loopback or a
//! browser's audio.

use crate::audio::mic::{ChannelSink, MicInput, SAMPLE_RATE};
use crate::audio::Frame;
use crate::meeting::capture::{OpenedMic, Running, Sources};
use crate::meeting::session::CallLost;
use crossbeam_channel::Sender;
use handy_recorder::{AudioChunk, Sink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The variable that names the folder holding `mic.wav` and `call.wav`.
pub const AUDIO_ENV: &str = "WHISPER_TEST_AUDIO";
/// What a dictation and a meeting's mic play.
pub const MIC_FILE: &str = "mic.wav";
/// What a meeting plays as the call.
pub const CALL_FILE: &str = "call.wav";
/// Samples per chunk: 30 ms at 16 kHz, the size the recorder delivers.
pub const CHUNK: usize = 480;
/// How long one chunk lasts: the real speed.
pub const REAL_TIME: Duration = Duration::from_millis(30);

/// The folder `WHISPER_TEST_AUDIO` names, if it is set and not empty.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os(AUDIO_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The file `name` in `folder`: an error when the folder is unset or the file isn't there, so a
/// test instance with no test audio can't record at all (never the real devices).
pub fn file_in(folder: Option<&Path>, name: &str) -> anyhow::Result<PathBuf> {
    let Some(folder) = folder else {
        anyhow::bail!(
            "a test instance plays its audio from {AUDIO_ENV}, which is not set; it never opens a real mic or loopback"
        );
    };
    let path = folder.join(name);
    anyhow::ensure!(
        path.is_file(),
        "the test audio {} is missing; a test instance never opens a real mic or loopback",
        path.display()
    );
    Ok(path)
}

/// The samples of a 16 kHz mono 16-bit PCM WAV, as `f32` in -1..1. Any other format is an error.
pub fn read_wav(path: &Path) -> anyhow::Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| anyhow::anyhow!("reading the test audio {}: {e}", path.display()))?;
    let spec = reader.spec();
    anyhow::ensure!(
        spec.sample_rate == SAMPLE_RATE
            && spec.channels == 1
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int,
        "the test audio {} must be 16 kHz mono 16-bit PCM, not {} Hz, {} channel(s), {}-bit {:?}",
        path.display(),
        spec.sample_rate,
        spec.channels,
        spec.bits_per_sample,
        spec.sample_format
    );
    reader
        .samples::<i16>()
        .map(|s| {
            s.map(|v| f32::from(v) / 32_768.0)
                .map_err(|e| anyhow::anyhow!("reading the test audio {}: {e}", path.display()))
        })
        .collect()
}

/// A file playing on its own thread; dropping it stops the playing and joins the thread.
pub struct Playing {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Feeds `samples` to `feed` in `CHUNK`-sample chunks, one chunk every `tick` (`REAL_TIME` in the
/// app), then chunks of silence at the same pace until the returned `Playing` is dropped.
pub fn play(
    samples: Vec<f32>,
    mut feed: impl FnMut(&[f32]) + Send + 'static,
    tick: Duration,
) -> anyhow::Result<Playing> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let thread = std::thread::Builder::new()
        .name("test-audio".into())
        .spawn(move || {
            let silence = vec![0.0f32; CHUNK];
            let start = Instant::now();
            let mut n: u32 = 0;
            let mut chunks = samples.chunks(CHUNK);
            while !s.load(Ordering::Acquire) {
                // Paced from the start, so a slow feed doesn't stretch the clip.
                let due = start + tick * n;
                let now = Instant::now();
                if due > now {
                    std::thread::sleep(due - now);
                }
                feed(chunks.next().unwrap_or(&silence));
                n = n.saturating_add(1);
            }
        })?;
    Ok(Playing {
        stop,
        thread: Some(thread),
    })
}

/// The dictation mic in a test instance: `mic.wav` from `folder`, at real speed, through the same
/// `ChannelSink` the recorder feeds.
pub fn mic_into(
    folder: Option<&Path>,
    sink: ChannelSink,
    tick: Duration,
) -> anyhow::Result<Playing> {
    let samples = read_wav(&file_in(folder, MIC_FILE)?)?;
    let mut sink = sink;
    play(
        samples,
        move |pcm| {
            sink.process_chunk(AudioChunk {
                samples: pcm,
                sample_rate: SAMPLE_RATE,
                channels: 1,
                valid_frames: pcm.len(),
            })
        },
        tick,
    )
}

/// Plays `name` from `folder` as frames on `tx`, stamped in ms since `origin` as the real capture's
/// are.
fn frames_into(
    folder: Option<&Path>,
    name: &str,
    origin: Instant,
    tx: Sender<Frame>,
    tick: Duration,
) -> anyhow::Result<Playing> {
    let samples = read_wav(&file_in(folder, name)?)?;
    let from_ms = origin.elapsed().as_millis() as u64;
    let mut sent: u64 = 0;
    play(
        samples,
        move |pcm| {
            let t_ms = from_ms + sent * 1000 / u64::from(SAMPLE_RATE);
            sent += pcm.len() as u64;
            let _ = tx.send(Frame {
                t_ms,
                pcm: pcm.to_vec(),
            });
        },
        tick,
    )
}

/// A meeting's sources in a test instance: `call.wav` is the call (the browser or everything but
/// Whisper), `mic.wav` the mic. No real device, no process loopback, no exit watch.
pub struct FileSources {
    folder: Option<PathBuf>,
    tick: Duration,
}

impl FileSources {
    /// The sources from `WHISPER_TEST_AUDIO`, at real speed.
    pub fn from_env() -> FileSources {
        FileSources::new(folder(), REAL_TIME)
    }

    pub fn new(folder: Option<PathBuf>, tick: Duration) -> FileSources {
        FileSources { folder, tick }
    }
}

impl Sources for FileSources {
    fn process(&self, _pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
        Ok(Box::new(frames_into(
            self.folder.as_deref(),
            CALL_FILE,
            origin,
            tx,
            self.tick,
        )?))
    }
    fn all_but(&self, _pid: u32, origin: Instant, tx: Sender<Frame>) -> anyhow::Result<Running> {
        Ok(Box::new(frames_into(
            self.folder.as_deref(),
            CALL_FILE,
            origin,
            tx,
            self.tick,
        )?))
    }
    fn mic(
        &self,
        _device: Option<String>,
        origin: Instant,
        tx: Sender<Frame>,
        _lost: crate::audio::loopback::StreamLost,
    ) -> anyhow::Result<OpenedMic> {
        Ok(OpenedMic {
            running: Box::new(frames_into(
                self.folder.as_deref(),
                MIC_FILE,
                origin,
                tx,
                self.tick,
            )?),
            echo_cancelled: false,
            name: Some("test audio".into()),
        })
    }
    fn mic_inputs(&self) -> anyhow::Result<Vec<MicInput>> {
        Ok(Vec::new())
    }
    fn watch_exit(&self, _pid: u32, _gone: CallLost) -> anyhow::Result<Running> {
        Ok(Box::new(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAST: Duration = Duration::from_millis(1);

    fn wav(dir: &Path, name: &str, rate: u32, channels: u16, samples: &[i16]) -> PathBuf {
        let path = dir.join(name);
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for &s in samples {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn dir(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("whisper-test-audio-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Ramp samples, so each chunk is recognisable: sample i is i.
    fn ramp(n: usize) -> Vec<i16> {
        (0..n).map(|i| i as i16).collect()
    }

    #[test]
    fn a_16k_mono_16_bit_wav_is_read_and_anything_else_is_refused() {
        let d = dir("format");
        let ok = wav(&d, "ok.wav", 16_000, 1, &[0, 16_384, -32_768]);
        assert_eq!(read_wav(&ok).unwrap(), [0.0, 0.5, -1.0]);
        let rate = wav(&d, "rate.wav", 44_100, 1, &[0; 10]);
        assert!(read_wav(&rate)
            .unwrap_err()
            .to_string()
            .contains("16 kHz mono"));
        let stereo = wav(&d, "stereo.wav", 16_000, 2, &[0; 10]);
        assert!(read_wav(&stereo).is_err());
        let float = d.join("float.wav");
        let mut w = hound::WavWriter::create(
            &float,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        w.write_sample(0.5f32).unwrap();
        w.finalize().unwrap();
        assert!(read_wav(&float).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Fail closed: no folder, or no file, means no audio at all (never the real mic).
    #[test]
    fn with_no_folder_or_no_file_the_mic_does_not_open() {
        let (sink, _rx) = ChannelSink::bounded(8);
        let e = mic_into(None, sink, FAST).err().unwrap().to_string();
        assert!(
            e.contains(AUDIO_ENV) && e.contains("never opens a real mic"),
            "{e}"
        );
        let d = dir("missing");
        let (sink, _rx) = ChannelSink::bounded(8);
        let e = mic_into(Some(&d), sink, FAST).err().unwrap().to_string();
        // The folder's own name holds "missing", so the check is on the fail-closed message,
        // which a plain read error of the absent file would not carry.
        assert!(
            e.contains("mic.wav") && e.contains("never opens a real mic"),
            "{e}"
        );
        let sources = FileSources::new(Some(d.clone()), FAST);
        let (tx, _rx) = crossbeam_channel::unbounded();
        let Err(e) = sources.all_but(1, Instant::now(), tx) else {
            panic!("no call.wav, yet the call opened");
        };
        let e = e.to_string();
        assert!(
            e.contains("call.wav") && e.contains("never opens a real mic"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// mic.wav plays through the recorder's sink in 30 ms chunks, in order, then silence until
    /// the mic is closed.
    #[test]
    fn the_mic_plays_the_file_then_silence_until_closed() {
        let d = dir("mic");
        wav(&d, MIC_FILE, 16_000, 1, &ramp(1_000));
        let (sink, rx) = ChannelSink::bounded(10_000);
        let playing = mic_into(Some(&d), sink, FAST).unwrap();
        let mut got: Vec<f32> = Vec::new();
        while got.len() < 1_000 + CHUNK * 3 {
            got.extend(rx.recv_timeout(Duration::from_secs(5)).unwrap().pcm);
        }
        drop(playing);
        let expected: Vec<f32> = ramp(1_000)
            .iter()
            .map(|&v| f32::from(v) / 32_768.0)
            .collect();
        assert_eq!(&got[..1_000], &expected[..]);
        assert!(got[1_000..].iter().all(|&s| s == 0.0), "then silence");
        // Closed: nothing more arrives once what was queued is read.
        while rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(30));
        assert!(rx.try_recv().is_err(), "the playing stopped when dropped");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The real speed: 10 chunks of 30 ms take about 300 ms, not a burst.
    #[test]
    fn the_file_plays_at_real_speed() {
        let d = dir("speed");
        wav(&d, MIC_FILE, 16_000, 1, &ramp(CHUNK * 10));
        let (sink, rx) = ChannelSink::bounded(1_000);
        let started = Instant::now();
        let playing = mic_into(Some(&d), sink, REAL_TIME).unwrap();
        for _ in 0..10 {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        drop(playing);
        // The tenth chunk is due at 270 ms; a burst would take a few ms.
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "{:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A meeting's call and mic come from call.wav and mic.wav, stamped from the meeting's origin.
    #[test]
    fn a_meeting_plays_call_wav_as_the_call_and_mic_wav_as_the_mic() {
        let d = dir("meeting");
        wav(&d, CALL_FILE, 16_000, 1, &[100; CHUNK * 2]);
        wav(&d, MIC_FILE, 16_000, 1, &[200; CHUNK * 2]);
        let sources = FileSources::new(Some(d.clone()), FAST);
        let origin = Instant::now();
        let (ctx, crx) = crossbeam_channel::unbounded();
        let (mtx, mrx) = crossbeam_channel::unbounded();
        let call = sources.process(4242, origin, ctx).unwrap();
        let mic = sources.mic(None, origin, mtx, Arc::new(|| {})).unwrap();
        assert!(!mic.echo_cancelled);
        let (c1, c2) = (crx.recv().unwrap(), crx.recv().unwrap());
        assert_eq!(c1.pcm[0], 100.0 / 32_768.0);
        assert_eq!(c2.t_ms - c1.t_ms, 30, "stamped by samples, 30 ms a chunk");
        assert_eq!(mrx.recv().unwrap().pcm[0], 200.0 / 32_768.0);
        assert!(
            sources.mic_inputs().unwrap().is_empty(),
            "no real device is listed"
        );
        drop((call, mic));
        let _ = std::fs::remove_dir_all(&d);
    }
}
