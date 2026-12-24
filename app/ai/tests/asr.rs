//! M2-ASR model suite (t7 Task 5 part 1): Parakeet TDT 0.6B v3 int8 and Silero VAD from models_dir()
//! on t6's speech clips (`scripts/make-speech-fixtures.ps1`, 16 kHz mono, 600 ms of silence around
//! each phrase). Run with `--features model-tests -- --test-threads=1` (under locks/model), so only
//! one Parakeet is loaded at a time, as in live use.
#![cfg(feature = "model-tests")]

use sherpa_onnx::Wave;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;
use whisper_ai::meeting::asr::{merge, Segment, Track, Transcriber, MAX_SEGMENT_MS, RATE_HZ};
use whisper_ai::models::{load_sherpa, models_dir};

/// The tests push 1 s frames (the cutter takes any frame size), so a whole clip fits the job
/// queue at once; live capture sends 20 ms frames in real time.
const FRAME: usize = 16_000;
const FRAME_MS: u64 = 1_000;

fn ms(samples: usize) -> u64 {
    samples as u64 * 1000 / 16_000
}

fn clip(name: &str) -> Vec<f32> {
    // Wave::read is a sherpa-onnx call: the libraries load from the models folder first.
    load_sherpa(&models_dir()).expect("sherpa-onnx libraries from the models folder");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/speech")
        .join(format!("{name}.wav"));
    let wave = Wave::read(&path.to_string_lossy())
        .unwrap_or_else(|| panic!("missing clip {}", path.display()));
    assert_eq!(wave.sample_rate(), 16_000, "{name} is not 16 kHz");
    wave.samples().to_vec()
}

/// A clip without its silence around the phrase (50 ms kept each side).
fn trimmed(name: &str) -> Vec<f32> {
    let audio = clip(name);
    let loud = |s: &f32| s.abs() > 0.02;
    let first = audio.iter().position(loud).unwrap_or(0);
    let last = audio.iter().rposition(loud).unwrap_or(audio.len());
    audio[first.saturating_sub(800)..(last + 800).min(audio.len())].to_vec()
}

/// One model test at a time, however the suite is run (app-check runs it without
/// `--test-threads=1`): only one Parakeet is loaded at once, as in live use, and realtime_factor
/// is never timed while another test decodes.
static MODEL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    MODEL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn transcriber() -> Transcriber {
    Transcriber::start(&models_dir()).expect("transcriber")
}

/// Everything `segments()` holds after `finish`; no frame may have been dropped.
fn collect(t: &Transcriber) -> Vec<Segment> {
    t.finish().expect("finish");
    assert_eq!(t.dropped_frames(), 0, "frames dropped");
    t.segments()
        .try_iter()
        .map(|s| s.expect("a segment"))
        .collect()
}

/// Pushes `audio` on `track` in frames from `t0_ms`, then finishes; returns the segments.
fn run(t: &Transcriber, track: Track, t0_ms: u64, audio: &[f32]) -> Vec<Segment> {
    for (i, frame) in audio.chunks(FRAME).enumerate() {
        t.push(track, t0_ms + FRAME_MS * i as u64, RATE_HZ, frame)
            .expect("push");
    }
    let segs = collect(t);
    println!("{segs:#?}");
    segs
}

/// Pushes two tracks side by side, a frame of each at a time; a track past its audio sends silence.
fn run_both(t: &Transcriber, mic: &[f32], call: &[f32]) -> Vec<Segment> {
    let frames = mic.len().max(call.len()).div_ceil(FRAME) + 2;
    for i in 0..frames {
        let at = FRAME_MS * i as u64;
        for (track, audio) in [(Track::Mic, mic), (Track::Call, call)] {
            let from = (i * FRAME).min(audio.len());
            let to = ((i + 1) * FRAME).min(audio.len());
            let mut frame = audio[from..to].to_vec();
            frame.resize(FRAME, 0.0);
            t.push(track, at, RATE_HZ, &frame).expect("push");
        }
    }
    let segs = merge(collect(t));
    println!("{segs:#?}");
    segs
}

/// Three phrases back to back (1.2 s of silence between them) give three segments, each inside its
/// own clip's time on the meeting clock and holding that phrase's words.
#[test]
fn segments_from_vad() {
    let _model = serial();
    let phrases = [
        ("plain", "report"),     // send the report by Friday
        ("mixed-05", "budget"),  // remind me to call Priya about the budget
        ("mixed-07", "tuesday"), // the meeting moved to Tuesday at three
    ];
    let mut audio = Vec::new();
    let mut spans = Vec::new();
    for (name, _) in phrases {
        let from = ms(audio.len());
        audio.extend(clip(name));
        spans.push((from, ms(audio.len())));
    }
    audio.extend(std::iter::repeat_n(0.0, 16_000));

    let t0 = 60_000;
    let segs = run(&transcriber(), Track::Call, t0, &audio);
    assert_eq!(segs.len(), 3, "{segs:#?}");
    for ((seg, (from, to)), (name, word)) in segs.iter().zip(spans).zip(phrases) {
        assert_eq!(seg.track, Track::Call);
        assert!(!seg.bleed);
        // The words start 600 ms into the clip; the cut may begin up to ~300 ms before them.
        assert!(
            seg.start_ms >= t0 + from && seg.start_ms <= t0 + from + 1_000,
            "{name}: start {} outside its clip {}..{}",
            seg.start_ms,
            t0 + from,
            t0 + to
        );
        assert!(
            seg.end_ms > seg.start_ms && seg.end_ms <= t0 + to + 200,
            "{name}: end {} past its clip's end {}",
            seg.end_ms,
            t0 + to
        );
        assert!(
            seg.text.to_lowercase().contains(word),
            "{name}: {:?} has no {word:?}",
            seg.text
        );
    }
}

/// VB H1: over 30 s of continuous speech is split only by the cutter, near 30 s and back to back,
/// never by the VAD's own limit (which left an extra cut and a half-word fragment).
#[test]
fn long_talk_is_split_only_by_the_cutter() {
    let _model = serial();
    let phrases = ["plain", "mixed-05", "mixed-07"].map(trimmed);
    let gap = vec![0.0; 2_400]; // 150 ms: a breath, far under the meeting silence
    let mut audio = Vec::new();
    for p in phrases.iter().cycle() {
        if audio.len() >= 45 * 16_000 {
            break;
        }
        audio.extend_from_slice(p);
        audio.extend_from_slice(&gap);
    }
    audio.extend(std::iter::repeat_n(0.0, 32_000));
    let talk_ms = ms(audio.len()) - 2_000;

    let segs = run(&transcriber(), Track::Call, 0, &audio);
    assert!(segs.len() >= 2, "{talk_ms} ms of talk gave {segs:#?}");
    for s in &segs {
        let len = s.end_ms - s.start_ms;
        assert!(len <= MAX_SEGMENT_MS, "a {len} ms segment");
        assert!(len >= 5_000, "a {len} ms fragment: {s:?}");
    }
    for pair in segs.windows(2) {
        assert!(
            pair[1].start_ms.abs_diff(pair[0].end_ms) <= 1,
            "not back to back: {pair:#?}"
        );
    }
    let text = segs
        .iter()
        .map(|s| s.text.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    for word in ["report", "budget", "tuesday"] {
        assert!(text.contains(word), "{word:?} missing from {text:?}");
    }
}

/// One segment straight through `transcribe`: the clip's words, case-insensitive, and its times.
#[test]
fn parakeet_transcribes() {
    let _model = serial();
    let audio = clip("plain");
    let t = transcriber();
    let seg = t
        .transcribe(Track::Mic, &audio, RATE_HZ, 5_000)
        .expect("transcribe");
    println!("{seg:?}");
    let text = seg.text.to_lowercase();
    assert!(
        text.contains("report") && text.contains("friday"),
        "{text:?}"
    );
    assert_eq!(seg.track, Track::Mic);
    assert_eq!(seg.start_ms, 5_000);
    assert_eq!(seg.end_ms, 5_000 + ms(audio.len()));
    assert!(!seg.bleed);
    // VB M4: 48 kHz audio is refused, not transcribed as noise.
    assert!(t.transcribe(Track::Mic, &audio, 48_000, 0).is_err());
    assert!(t.push(Track::Mic, 0, 48_000, &audio).is_err());
}

/// Mic and call audio pushed side by side come out on their own tracks.
#[test]
fn tracks_are_kept_apart() {
    let _model = serial();
    let segs = run_both(&transcriber(), &clip("plain"), &clip("mixed-07"));
    let words = |track: Track| {
        segs.iter()
            .filter(|s| s.track == track)
            .map(|s| s.text.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (on_mic, on_call) = (words(Track::Mic), words(Track::Call));
    assert!(
        on_mic.contains("report") && !on_mic.contains("tuesday"),
        "mic: {on_mic:?}"
    );
    assert!(
        on_call.contains("tuesday") && !on_call.contains("report"),
        "call: {on_call:?}"
    );
}

/// 60 s of meeting with speech on both tracks (VAD and Parakeet, model load excluded) is
/// transcribed at a tenth of the audio's length or better, so the meeting never falls behind.
#[test]
fn realtime_factor() {
    let _model = serial();
    let names = [
        "plain", "mixed-01", "mixed-02", "mixed-03", "mixed-04", "mixed-05", "mixed-06",
        "mixed-07", "mixed-08", "mixed-09", "mixed-10", "wake", "mid-wake", "no-wake",
    ];
    let clips: Vec<Vec<f32>> = names.iter().map(|n| clip(n)).collect();
    /// About 60 s of the clips, in the given order.
    fn fill<'a>(order: impl Iterator<Item = &'a Vec<f32>>) -> Vec<f32> {
        let mut audio = Vec::new();
        for c in order {
            if audio.len() >= 60 * 16_000 {
                break;
            }
            audio.extend_from_slice(c);
        }
        audio
    }
    let call = fill(clips.iter().cycle());
    let mic = fill(clips.iter().rev().cycle());
    let audio_s = (call.len() + mic.len()) as f64 / 16_000.0;
    let meeting_s = call.len().max(mic.len()) as f64 / 16_000.0;

    let t = transcriber();
    let start = Instant::now();
    let segs = run_both(&t, &mic, &call);
    let took = start.elapsed().as_secs_f64();
    println!(
        "{} segments: {meeting_s:.1} s of meeting ({audio_s:.1} s of audio on both tracks) in \
         {took:.2} s (per audio second {:.3}, per meeting second {:.3})",
        segs.len(),
        took / audio_s,
        took / meeting_s
    );
    assert!(segs.iter().any(|s| s.track == Track::Mic));
    assert!(segs.iter().any(|s| s.track == Track::Call));
    assert!(
        took <= audio_s / 10.0,
        "{took:.2} s for {audio_s:.1} s of audio"
    );
}

/// The model check is reached and names the file (it runs before the libraries load).
#[test]
fn start_names_the_missing_model() {
    let empty =
        std::env::temp_dir().join(format!("whisper-no-meeting-models-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let err = Transcriber::start(&empty)
        .err()
        .expect("start must fail without models")
        .to_string();
    std::fs::remove_dir_all(&empty).ok();
    assert!(err.contains("encoder.int8.onnx"), "{err}");
}
