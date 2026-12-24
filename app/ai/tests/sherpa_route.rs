//! The sherpa-onnx route smoke test (t6 D1-SPEECH; t7 builds on it). Model suite: needs the pinned
//! libraries (SHERPA_ONNX_LIB_DIR at build time) and the
//! Nemotron model in models_dir(). Run with `--features model-tests`. The DLLs load from the models
//! folder (`models::load_sherpa`), so nothing needs to be on PATH or beside the test binary.
#![cfg(feature = "model-tests")]

use sherpa_onnx::{
    OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineTransducerModelConfig, Wave,
};
use whisper_ai::models::{load_sherpa, loaded_module, models_dir, SHERPA_LIB};

const NEMOTRON: &str = "nemotron-speech-streaming-en-560ms-int8/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25";

/// The crate links the pinned libraries, creates a streaming recogniser from Nemotron, and decodes
/// the model's own test clip to non-empty text.
#[test]
fn route_creates_recogniser_and_decodes() {
    load_sherpa(&models_dir()).expect("sherpa-onnx libraries from the models folder");
    // The ONNX Runtime in this process is the pinned models-folder copy, not System32's 1.17.
    let ort = loaded_module("onnxruntime.dll").expect("onnxruntime.dll is loaded");
    let want = models_dir().join(SHERPA_LIB).join("onnxruntime.dll");
    assert_eq!(
        ort.canonicalize().unwrap(),
        want.canonicalize().unwrap(),
        "loaded {}",
        ort.display()
    );
    assert!(!ort.to_string_lossy().to_lowercase().contains("system32"));
    let dir = models_dir().join(NEMOTRON);
    let path = |f: &str| Some(dir.join(f).to_string_lossy().into_owned());
    let config = OnlineRecognizerConfig {
        model_config: OnlineModelConfig {
            transducer: OnlineTransducerModelConfig {
                encoder: path("encoder.int8.onnx"),
                decoder: path("decoder.int8.onnx"),
                joiner: path("joiner.int8.onnx"),
            },
            tokens: path("tokens.txt"),
            num_threads: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let rec = OnlineRecognizer::create(&config).expect("recogniser from the Nemotron files");
    let wav = dir.join("test_wavs").join("0.wav");
    let wave = Wave::read(&wav.to_string_lossy()).expect("Nemotron test clip");
    let stream = rec.create_stream();
    stream.accept_waveform(wave.sample_rate(), wave.samples());
    // Trailing silence flushes the model's last 560 ms chunk.
    stream.accept_waveform(wave.sample_rate(), &vec![0.0; wave.sample_rate() as usize]);
    stream.input_finished();
    while rec.is_ready(&stream) {
        rec.decode(&stream);
    }
    let text = rec.get_result(&stream).expect("a result").text;
    println!("decoded: {text}");
    // The model's own clip, test_wavs/0.wav (trans.txt): the words must come out, not just any text.
    let lower = text.to_lowercase();
    assert!(
        lower.contains("yellow lamps") && lower.contains("nightfall"),
        "unexpected transcript: {text}"
    );
    // The linked library is the pinned release.
    assert!(
        sherpa_onnx::version().contains("2.0.3"),
        "linked sherpa-onnx {}",
        sherpa_onnx::version()
    );
}
