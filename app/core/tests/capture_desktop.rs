//! Desktop suite for meeting capture (t7 Task 1): plays real tones through the default output and
//! captures them. The tones play at about 1% of full scale (`QUIET`, d154) and every test that reads
//! one checks it was still heard clearly; the PC's volume is never touched. Run with `--features desktop-tests` (scripts/app-check.ps1 does, under
//! locks/desktop). Needs an output device. The tests that hear more than this suite's own tone
//! processes (the fallback hears every app; the mic tests hear the room) are `#[ignore]`d and run
//! only with the user present: `cargo test -p whisper-core --features desktop-tests --test
//! capture_desktop -- --ignored`. Tones are stopped by their own PID only.
#![cfg(all(windows, feature = "desktop-tests"))]

use crossbeam_channel::{unbounded, Receiver};
use rustfft::{num_complex::Complex, FftPlanner};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use whisper_core::audio::aec::MicAec;
use whisper_core::audio::loopback::Loopback;
use whisper_core::audio::Frame;

const RATE: f32 = 16_000.0;

/// The tone's level (d154): about 1% of full scale, so a gate run with nobody at the PC is barely
/// audible. The PC's volume and sound settings are never touched.
const QUIET: f32 = 0.01;

/// How far the tone must stand above the rest of the captured spectrum for a test to count it as
/// heard reliably at `QUIET` (d154). Each test prints the margin it measured.
const MARGIN_DB: f32 = 40.0;

/// A tone process, killed when dropped.
struct Tone(Child);

impl Tone {
    fn play(freq: u32, child: bool) -> Tone {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tone"));
        cmd.args([
            "--freq",
            &freq.to_string(),
            "--seconds",
            "6",
            "--level",
            &QUIET.to_string(),
        ]);
        if child {
            cmd.arg("--child");
        }
        Tone(cmd.spawn().expect("tone.exe starts"))
    }

    /// `ms` of silence, then `ms` of tone, repeated for 6 s.
    fn pulsed(freq: u32, ms: u32) -> Tone {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tone"));
        cmd.args([
            "--freq",
            &freq.to_string(),
            "--seconds",
            "6",
            "--pulse",
            &ms.to_string(),
            "--level",
            &QUIET.to_string(),
        ]);
        Tone(cmd.spawn().expect("tone.exe starts"))
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &self.0.id().to_string()])
            .output();
        let _ = self.0.wait();
    }
}

/// Collects `secs` of samples from `rx`, after letting the tone start.
fn collect(rx: &Receiver<Frame>, secs: f32) -> Vec<f32> {
    let end = Instant::now() + Duration::from_secs_f32(secs);
    let mut pcm = Vec::new();
    while Instant::now() < end {
        if let Ok(f) = rx.recv_timeout(Duration::from_millis(200)) {
            assert!(f.pcm.iter().all(|s| s.is_finite()));
            pcm.extend(f.pcm);
        }
    }
    pcm
}

/// The track `rx` delivers until `deadline`, plus what is already queued then (so a second track
/// read after the deadline is whole), each frame placed at its `t_ms`.
fn track(rx: &Receiver<Frame>, deadline: Instant) -> Vec<f32> {
    let mut pcm = Vec::new();
    let mut place = |f: Frame| {
        let at = f.t_ms as usize * 16;
        if pcm.len() < at + f.pcm.len() {
            pcm.resize(at + f.pcm.len(), 0.0);
        }
        pcm[at..at + f.pcm.len()].copy_from_slice(&f.pcm);
    };
    while Instant::now() < deadline {
        if let Ok(f) = rx.recv_timeout(Duration::from_millis(100)) {
            place(f);
        }
    }
    rx.try_iter().for_each(&mut place);
    pcm
}

/// Where the tone switches on, in ms on the track's clock: 10 ms blocks crossing half the loudest.
fn onsets(pcm: &[f32]) -> Vec<u64> {
    let rms: Vec<f32> = pcm
        .chunks(160)
        .map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let half = rms.iter().cloned().fold(0.0, f32::max) / 2.0;
    (1..rms.len())
        .filter(|&i| rms[i] >= half && rms[i - 1] < half)
        .map(|i| i as u64 * 10)
        .collect()
}

/// Magnitude spectrum of the loudest 16384-sample stretch; bin width is 16000/16384 Hz.
fn spectrum(pcm: &[f32]) -> Vec<f32> {
    const N: usize = 16_384;
    assert!(pcm.len() >= N, "only {} samples captured", pcm.len());
    let start = (0..=pcm.len() - N)
        .step_by(1600)
        .max_by(|&a, &b| {
            let e = |s: usize| pcm[s..s + N].iter().map(|x| x * x).sum::<f32>();
            e(a).total_cmp(&e(b))
        })
        .unwrap();
    let mut buf: Vec<Complex<f32>> = pcm[start..start + N]
        .iter()
        .map(|&x| Complex::new(x, 0.0))
        .collect();
    FftPlanner::new().plan_fft_forward(N).process(&mut buf);
    buf[..N / 2].iter().map(|c| c.norm()).collect()
}

fn bin(freq: f32) -> usize {
    (freq * 16_384.0 / RATE).round() as usize
}

/// The strongest magnitude within 3 bins of `freq`.
fn at(spec: &[f32], freq: f32) -> f32 {
    let b = bin(freq);
    spec[b - 3..=b + 3].iter().cloned().fold(0.0, f32::max)
}

/// Checks the tone at `freq` was played quietly and still heard clearly (d154): the captured audio
/// peaks at no more than twice `QUIET`, and the tone stands at least `MARGIN_DB` above the median
/// of the spectrum from 60 Hz to 4 kHz away from it. Prints the level and margin it measured.
fn assert_quiet_and_clear(pcm: &[f32], spec: &[f32], freq: f32, what: &str) {
    let peak = pcm.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let b = bin(freq);
    let mut rest: Vec<f32> = (bin(60.0)..bin(4_000.0))
        .filter(|&i| i.abs_diff(b) > 20)
        .map(|i| spec[i])
        .collect();
    rest.sort_by(f32::total_cmp);
    let floor = rest[rest.len() / 2].max(f32::MIN_POSITIVE);
    let margin = 20.0 * (at(spec, freq) / floor).log10();
    eprintln!(
        "{what}: captured peak {peak:.4} (QUIET {QUIET}); {freq} Hz stands {margin:.1} dB above the floor (needs {MARGIN_DB})"
    );
    assert!(
        peak <= 2.0 * QUIET,
        "{what}: the tone peaks at {peak:.4}, louder than about 1% of full scale"
    );
    assert!(
        margin >= MARGIN_DB,
        "{what}: {freq} Hz is only {margin:.1} dB above the floor"
    );
}

fn peak_hz(spec: &[f32]) -> f32 {
    let (i, _) = spec
        .iter()
        .enumerate()
        .skip(bin(60.0))
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    i as f32 * RATE / 16_384.0
}

#[test]
fn process_loopback_hears_tone() {
    let tone = Tone::play(440, false);
    let (tx, rx) = unbounded();
    let _cap = Loopback::process(tone.pid(), Instant::now(), tx).expect("process loopback starts");
    let pcm = collect(&rx, 3.0);
    let spec = spectrum(&pcm);
    let peak = peak_hz(&spec);
    assert!((peak - 440.0).abs() < 5.0, "peak at {peak} Hz");
    assert_quiet_and_clear(&pcm, &spec, 440.0, "process_loopback_hears_tone");
}

#[test]
fn process_loopback_ignores_others() {
    let target = Tone::play(440, false);
    let _other = Tone::play(880, false);
    let (tx, rx) = unbounded();
    let _cap = Loopback::process(target.pid(), Instant::now(), tx).unwrap();
    let pcm = collect(&rx, 3.0);
    let spec = spectrum(&pcm);
    assert_quiet_and_clear(&pcm, &spec, 440.0, "process_loopback_ignores_others");
    assert!(
        at(&spec, 880.0) < at(&spec, 440.0) / 20.0,
        "880 Hz {} vs 440 Hz {}",
        at(&spec, 880.0),
        at(&spec, 440.0)
    );
}

#[test]
fn include_tree_catches_child() {
    let parent = Tone::play(440, true);
    let (tx, rx) = unbounded();
    let _cap = Loopback::process(parent.pid(), Instant::now(), tx).unwrap();
    let pcm = collect(&rx, 3.0);
    let spec = spectrum(&pcm);
    let peak = peak_hz(&spec);
    assert!((peak - 440.0).abs() < 5.0, "peak at {peak} Hz");
    assert_quiet_and_clear(&pcm, &spec, 440.0, "include_tree_catches_child");
}

/// The fallback hears everything except the excluded process tree. The excluded process stands in
/// for Whisper: a tone child of this test can't stand in for "others", since excluding this test's
/// own tree would exclude it too.
#[test]
#[ignore = "user-present: captures system audio (all_but hears every app the user plays)"]
fn fallback_excludes_self() {
    let others = Tone::play(440, false);
    let whisper = Tone::play(660, false);
    let (tx, rx) = unbounded();
    let _cap = Loopback::all_but(whisper.pid(), Instant::now(), tx).unwrap();
    let spec = spectrum(&collect(&rx, 3.0));
    let _ = others.pid();
    assert!(
        at(&spec, 660.0) < at(&spec, 440.0) / 20.0,
        "660 Hz {} vs 440 Hz {}",
        at(&spec, 660.0),
        at(&spec, 440.0)
    );
}

#[test]
fn frames_carry_capture_clock() {
    let tone = Tone::play(440, false);
    let (tx, rx) = unbounded();
    let origin = Instant::now();
    let _cap = Loopback::process(tone.pid(), origin, tx).unwrap();
    let mut next = None;
    while origin.elapsed() < Duration::from_secs(2) {
        if let Ok(f) = rx.recv_timeout(Duration::from_millis(200)) {
            if let Some(n) = next {
                assert_eq!(f.t_ms, n, "frames are contiguous on the meeting clock");
            }
            next = Some(f.t_ms + f.pcm.len() as u64 / 16);
        }
    }
    // Stamped from the origin, the track 2 s in ends near 2 s. The window allows one 200 ms
    // buffer plus scheduling under load (round 1's 1.5-2.3 s counted from after the open).
    let end = next.expect("frames arrived");
    assert!(
        (1_500..=2_500).contains(&end),
        "2 s after the origin the track ends at {end} ms"
    );
}

/// Two captures started 300 ms apart stamp the same tone at the same meeting time. The tone
/// pulses 300 ms on, 300 ms off, so a capture on its own clock would be about half a period out.
#[test]
fn captures_share_the_meeting_clock() {
    let tone = Tone::pulsed(440, 300);
    let origin = Instant::now();
    let (tx_a, rx_a) = unbounded();
    let (tx_b, rx_b) = unbounded();
    let _a = Loopback::process(tone.pid(), origin, tx_a).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let _b = Loopback::process(tone.pid(), origin, tx_b).unwrap();
    let deadline = origin + Duration::from_secs(4);
    // Onsets in the first second may be where a capture began mid-pulse, not where the tone did.
    // b is checked over a stretch inside a's, so each of b's onsets has a's pulses on both sides.
    let within = |pcm: Vec<f32>, from: u64, to: u64| -> Vec<u64> {
        onsets(&pcm)
            .into_iter()
            .filter(|t| (from..to).contains(t))
            .collect()
    };
    let track_a = track(&rx_a, deadline);
    let loudest = track_a.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    eprintln!("captures_share_the_meeting_clock: captured peak {loudest:.4} (QUIET {QUIET})");
    assert!(
        loudest > 0.0 && loudest <= 2.0 * QUIET,
        "the pulses peak at {loudest:.4}, not about 1% of full scale"
    );
    let a = within(track_a, 1_000, 3_500);
    let b = within(track(&rx_b, deadline), 1_200, 3_300);
    assert!(a.len() >= 3 && b.len() >= 3, "onsets a {a:?} b {b:?}");
    for t in &b {
        let off = a.iter().map(|x| x.abs_diff(*t)).min().unwrap();
        assert!(
            off <= 100,
            "b's onset at {t} ms is {off} ms from a's nearest; a {a:?} b {b:?}"
        );
    }
}

#[test]
fn dropping_stops_capture() {
    let tone = Tone::play(440, false);
    let (tx, rx) = unbounded();
    let cap = Loopback::process(tone.pid(), Instant::now(), tx).unwrap();
    collect(&rx, 0.5);
    drop(cap);
    // The sender is gone with the capture thread.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            _ if Instant::now() > deadline => panic!("capture still sending after drop"),
            _ => {}
        }
    }
}

#[test]
#[ignore = "user-present: captures the room microphone"]
fn aec_reports_state() {
    let (tx, rx) = unbounded();
    let (_mic, active) =
        MicAec::start(None, Instant::now(), tx).expect("mic capture starts with or without AEC");
    println!("echo cancellation active: {active}");
    let pcm = collect(&rx, 1.0);
    assert!(pcm.len() > 8_000, "mic gave {} samples in 1 s", pcm.len());
}

/// The record_call example, in `<target>/<profile>/examples`: the first folder above the running
/// test binary that has it. The binary runs from `debug/deps`, or from `debug/build/<crate>/out`
/// with a shared `CARGO_TARGET_DIR`, so a fixed `parent().parent()` misses it (as testtarget_exe).
fn record_call_exe() -> std::path::PathBuf {
    let me = std::env::current_exe().unwrap();
    me.ancestors()
        .map(|a| a.join("examples").join("record_call.exe"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| me.with_file_name("examples").join("record_call.exe"))
}

/// The user-present record_call test needs the example, wherever this binary runs: `debug/deps`,
/// or `debug/build/<crate>/out` with a shared `CARGO_TARGET_DIR` (G4, d147). Only looks for a file.
#[test]
fn record_call_example_is_found() {
    let exe = record_call_exe();
    assert!(
        exe.is_file(),
        "no record_call.exe at {} (built with all targets: cargo test -p whisper-core --features desktop-tests)",
        exe.display()
    );
}

#[test]
#[ignore = "user-present: captures the room microphone (mic.wav)"]
fn record_call_writes_two_wavs() {
    let tone = Tone::play(440, false);
    let dir = tempfile::tempdir().unwrap();
    let exe = record_call_exe();
    let out = Command::new(&exe)
        .args(["--pid", &tone.pid().to_string(), "--seconds", "2", "--out"])
        .arg(dir.path())
        .output()
        .unwrap_or_else(|e| panic!("{} runs: {e}", exe.display()));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in ["mic.wav", "call.wav"] {
        let r = hound::WavReader::open(dir.path().join(name)).unwrap();
        assert_eq!(r.spec().sample_rate, 16_000);
        assert_eq!(r.spec().channels, 1);
        assert!(
            r.duration() > 16_000,
            "{name} holds {} samples",
            r.duration()
        );
    }
}
