//! D1-SPEECH model suite: the real Nemotron and Silero models from models_dir() on the clips that
//! `scripts/make-speech-fixtures.ps1` writes. Run with `--features model-tests` (under locks/model).
#![cfg(feature = "model-tests")]

use sherpa_onnx::Wave;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use whisper_ai::models::models_dir;
use whisper_ai::speech::{SpeechEvent, Streamer};

/// 20 ms of 16 kHz audio.
const FRAME: usize = 320;

fn clip(name: &str) -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/speech")
        .join(format!("{name}.wav"));
    let wave = Wave::read(&path.to_string_lossy())
        .unwrap_or_else(|| panic!("missing clip {}", path.display()));
    assert_eq!(wave.sample_rate(), 16_000, "{name} is not 16 kHz");
    wave.samples().to_vec()
}

/// Pushes the clip in 20 ms frames (on a 20 ms timer when `real_time`), then 1.5 s of silence so
/// the last segment closes; returns every event with the time since the first frame.
fn run(name: &str, real_time: bool) -> Vec<(Duration, SpeechEvent)> {
    let mut streamer = Streamer::start(&models_dir()).expect("streamer");
    let events = streamer.events();
    let mut audio = clip(name);
    audio.extend(std::iter::repeat_n(0.0, 24_000));
    let start = Instant::now();
    let mut out = Vec::new();
    for (i, frame) in audio.chunks(FRAME).enumerate() {
        if real_time {
            let due = start + Duration::from_millis(20 * i as u64);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        streamer.push(frame);
        out.extend(events.try_iter().map(|e| (start.elapsed(), e)));
    }
    while let Ok(e) = events.recv_timeout(Duration::from_secs(3)) {
        out.push((start.elapsed(), e));
    }
    println!(
        "{name}: {:?}",
        out.iter().map(|(_, e)| e).collect::<Vec<_>>()
    );
    out
}

fn finals(events: &[(Duration, SpeechEvent)]) -> Vec<String> {
    events
        .iter()
        .filter_map(|(_, e)| match e {
            SpeechEvent::Final { text, .. } => Some(text.to_lowercase()),
            _ => None,
        })
        .collect()
}

fn wakes(events: &[(Duration, SpeechEvent)]) -> usize {
    events
        .iter()
        .filter(|(_, e)| matches!(e, SpeechEvent::Wake { .. }))
        .count()
}

#[test]
fn plain_clip_transcribes() {
    let text = finals(&run("plain", false)).join(" ");
    assert!(
        text.contains("report") && text.contains("friday"),
        "{text:?}"
    );
}

#[test]
fn first_partial_within_1s() {
    let events = run("plain", true);
    // The clip opens with 600 ms of silence; speech starts there.
    let first = events
        .iter()
        .find(|(_, e)| matches!(e, SpeechEvent::Partial { .. }))
        .expect("a partial")
        .0;
    println!(
        "first partial {} ms after the clip started (speech at 600 ms)",
        first.as_millis()
    );
    assert!(
        first <= Duration::from_millis(1600),
        "first partial at {first:?}"
    );
}

#[test]
fn wake_clip_wakes() {
    let events = run("wake", false);
    assert_eq!(wakes(&events), 1);
    let after: Vec<String> = finals(&events);
    let context = after.last().expect("a final");
    assert!(context.contains("landlord"), "{context:?}");
    assert!(
        !context.contains("whisper"),
        "the phrase is stripped: {context:?}"
    );
}

#[test]
fn mid_dictation_wake() {
    let events = run("mid-wake", false);
    let wake_at = events
        .iter()
        .position(|(_, e)| matches!(e, SpeechEvent::Wake { .. }))
        .expect("a wake");
    let before = finals(&events[..wake_at]).join(" ");
    let after = finals(&events[wake_at..]).join(" ");
    assert!(
        before.contains("report") && before.contains("friday"),
        "dictation before the wake: {before:?}"
    );
    assert!(
        after.contains("boss") && !after.contains("whisper"),
        "context after the wake: {after:?}"
    );
}

#[test]
fn no_wake_without_pause() {
    assert_eq!(wakes(&run("no-wake", false)), 0);
}

#[test]
fn false_triggers_zero() {
    let total: usize = (1..=10)
        .map(|n| wakes(&run(&format!("mixed-{n:02}"), false)))
        .sum();
    assert_eq!(total, 0, "false wakes across the ten mixed clips");
}

#[test]
fn start_names_the_missing_model() {
    let empty = std::env::temp_dir().join(format!("whisper-no-models-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let err = Streamer::start(&empty)
        .err()
        .expect("start must fail without models")
        .to_string();
    std::fs::remove_dir_all(&empty).ok();
    assert!(err.contains("missing"), "{err}");
}
