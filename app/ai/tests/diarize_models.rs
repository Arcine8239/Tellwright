//! Diarization model suite (t7 Task 5 part 2): pyannote segmentation 3.0 and CAM++ from
//! models_dir() on t6's speech clips (`scripts/make-speech-fixtures.ps1`, 16 kHz mono). There is no
//! two-speaker fixture: the two clips joined here are both Windows' one built-in voice, so this
//! checks that diarization runs and gives sane turns, not that it tells two people apart (the
//! spike's AMI runs measured that).
#![cfg(feature = "model-tests")]

use sherpa_onnx::Wave;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use whisper_ai::meeting::diarize::{clustering, Clustering, Diarizer, THRESHOLD};
use whisper_ai::meeting::names::VOICE_MATCH;
use whisper_ai::models::{load_sherpa, models_dir};

/// One model test at a time, however the suite is run: only one diarizer is loaded at once.
static MODEL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    MODEL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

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

fn diarizer() -> Diarizer {
    Diarizer::new(&models_dir()).expect("diarizer")
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na * nb)
}

/// "send the report by Friday" and "remind me to call Priya about the budget", 1 s apart (about
/// 7.3 s in all).
#[test]
fn turns_have_sane_times() {
    let _model = serial();
    let d = diarizer();
    let mut audio = clip("plain");
    audio.extend(std::iter::repeat_n(0.0, 16_000));
    audio.extend(clip("mixed-05"));
    let len_ms = ms(audio.len());

    // No count, a count of two call speakers, and a count of one (every turn in cluster 0).
    for c in [
        Clustering::Threshold(THRESHOLD),
        clustering(Some(3)),
        clustering(Some(2)),
    ] {
        let turns = d.turns(&audio, c).expect("turns");
        println!("{c:?}: {turns:#?}");
        assert!(!turns.is_empty(), "{c:?}: no turns");
        let mut speech = 0;
        for (i, t) in turns.iter().enumerate() {
            assert!(t.start_ms < t.end_ms, "{c:?}: {t:?}");
            assert!(t.end_ms <= len_ms + 100, "{c:?}: {t:?} past {len_ms} ms");
            if i > 0 {
                assert!(turns[i - 1].start_ms <= t.start_ms, "{c:?}: not sorted");
            }
            if let Clustering::Count(n) = c {
                assert!(t.cluster < n.max(1), "{c:?}: {t:?}");
            }
            speech += t.end_ms - t.start_ms;
        }
        // About 5 s of the 7.3 s is speech.
        assert!(speech >= 1_000, "{c:?}: only {speech} ms of speech");
    }
    assert!(d
        .turns(&[], Clustering::Threshold(THRESHOLD))
        .expect("empty audio")
        .is_empty());
}

#[test]
fn embeddings_are_fixed_length_and_match_themselves() {
    let _model = serial();
    let d = diarizer();
    let plain = clip("plain");
    let a = d.embed(&plain).expect("embed plain");
    let b = d.embed(&clip("mixed-05")).expect("embed mixed-05");
    assert!(!a.is_empty());
    assert_eq!(a.len(), b.len(), "every embedding has one length");
    assert!(a.iter().all(|x| x.is_finite()));

    let again = d.embed(&plain).expect("embed plain again");
    let same = cosine(&a, &again);
    println!("same clip {same}, other clip {}", cosine(&a, &b));
    assert!(same >= VOICE_MATCH, "same clip scored {same}");

    assert!(d.embed(&[]).is_err(), "no audio, no embedding");
}
