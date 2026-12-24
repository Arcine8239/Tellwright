//! The sherpa-onnx engine: Nemotron streaming recognition on the CPU, segments closed by Silero VAD.
//! One worker thread owns the models; audio arrives over a channel and events leave over another.

use super::vad::{Edge, Segmenter, MIN_SILENCE_MS, MIN_SPEECH_MS, SAMPLE_RATE, WINDOW};
use super::wake::WakeTracker;
use super::{run_feed, Decoding, Feed, SpeechEvent};
use crate::models::{load_sherpa, Sherpa};
use anyhow::{anyhow, Context};
use crossbeam_channel::{Receiver, Sender};
use sherpa_onnx::{
    OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineStream,
    OnlineTransducerModelConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};
use std::path::Path;

use super::{NEMOTRON_DIR, NEMOTRON_FILES, SILERO};
/// Silence fed at a segment's end so the model's last 560 ms chunk is decoded.
const FLUSH_MS: u64 = 800;
const THREADS: i32 = 2;

/// Loads the models on a worker thread and returns its audio input and event output. Fails (after
/// the thread has tried) if a model is missing or will not load.
pub(crate) fn spawn(
    models: &Path,
    decoding: &Decoding,
) -> anyhow::Result<(Sender<Feed>, Receiver<SpeechEvent>)> {
    let models = models.to_path_buf();
    let decoding = decoding.clone();
    let (audio_tx, audio_rx) = crossbeam_channel::unbounded::<Feed>();
    let (event_tx, event_rx) = crossbeam_channel::unbounded();
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<anyhow::Result<()>>(1);
    std::thread::Builder::new()
        .name("whisper-speech".into())
        .spawn(move || match Engine::load(&models, &decoding) {
            Ok(mut engine) => {
                let _ = ready_tx.send(Ok(()));
                run_feed(audio_rx, &event_tx, |chunk| engine.push(chunk));
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
        .context("starting the speech thread")?;
    ready_rx
        .recv()
        .map_err(|_| anyhow!("the speech thread stopped while loading"))??;
    Ok((audio_tx, event_rx))
}

struct Engine {
    /// The libraries were loaded by full path (`models::load_sherpa`) before any sherpa-onnx call.
    _libs: Sherpa,
    recognizer: OnlineRecognizer,
    stream: OnlineStream,
    vad: VoiceActivityDetector,
    segmenter: Segmenter,
    wake: WakeTracker,
    /// Samples waiting to fill a VAD window.
    pending: Vec<f32>,
    seg_start_ms: u64,
    last_partial: String,
}

impl Engine {
    fn load(models: &Path, decoding: &Decoding) -> anyhow::Result<Engine> {
        let libs = load_sherpa(models)?;
        let dir = models.join(NEMOTRON_DIR);
        let file = |name: &str| -> anyhow::Result<Option<String>> {
            let path = dir.join(name);
            anyhow::ensure!(
                path.is_file(),
                "speech model file missing: {}",
                path.display()
            );
            Ok(Some(path.to_string_lossy().into_owned()))
        };
        let [encoder, decoder, joiner, tokens] = NEMOTRON_FILES;
        let mut config = OnlineRecognizerConfig {
            model_config: OnlineModelConfig {
                transducer: OnlineTransducerModelConfig {
                    encoder: file(encoder)?,
                    decoder: file(decoder)?,
                    joiner: file(joiner)?,
                },
                tokens: file(tokens)?,
                num_threads: THREADS,
                ..Default::default()
            },
            ..Default::default()
        };
        // The app's default leaves sherpa-onnx's own (greedy search); the eval's variants set it.
        if decoding.beam > 0 {
            config.decoding_method = Some("modified_beam_search".into());
            config.max_active_paths = decoding.beam;
        }
        let hotwords = decoding.hotwords.join("/");
        if !hotwords.is_empty() {
            anyhow::ensure!(
                decoding.beam > 0,
                "hotwords need beam search (greedy ignores them)"
            );
            let vocab = decoding
                .bpe_vocab
                .as_ref()
                .ok_or_else(|| anyhow!("hotwords need a BPE vocabulary file"))?;
            anyhow::ensure!(
                vocab.is_file(),
                "BPE vocabulary missing: {}",
                vocab.display()
            );
            config.model_config.modeling_unit = Some("bpe".into());
            config.model_config.bpe_vocab = Some(vocab.to_string_lossy().into_owned());
            config.hotwords_score = decoding.hotwords_score;
        }
        let recognizer = OnlineRecognizer::create(&config)
            .ok_or_else(|| anyhow!("sherpa-onnx could not load Nemotron from {}", dir.display()))?;
        let stream = if hotwords.is_empty() {
            recognizer.create_stream()
        } else {
            recognizer.create_stream_with_hotwords(&hotwords)
        };

        let silero = models.join(SILERO);
        anyhow::ensure!(silero.is_file(), "VAD model missing: {}", silero.display());
        let vad_config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(silero.to_string_lossy().into_owned()),
                threshold: 0.5,
                min_silence_duration: MIN_SILENCE_MS as f32 / 1000.0,
                min_speech_duration: MIN_SPEECH_MS as f32 / 1000.0,
                window_size: WINDOW as i32,
                max_speech_duration: 30.0,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        };
        let vad = VoiceActivityDetector::create(&vad_config, 30.0).ok_or_else(|| {
            anyhow!(
                "sherpa-onnx could not load Silero VAD from {}",
                silero.display()
            )
        })?;

        Ok(Engine {
            _libs: libs,
            recognizer,
            stream,
            vad,
            segmenter: Segmenter::new(),
            wake: WakeTracker::new(),
            pending: Vec::with_capacity(WINDOW),
            seg_start_ms: 0,
            last_partial: String::new(),
        })
    }

    fn push(&mut self, pcm: &[f32]) -> Vec<SpeechEvent> {
        let mut out = Vec::new();
        self.stream.accept_waveform(SAMPLE_RATE as i32, pcm);
        self.decode();
        self.pending.extend_from_slice(pcm);
        let windows = self.pending.len() / WINDOW;
        for i in 0..windows {
            self.vad
                .accept_waveform(&self.pending[i * WINDOW..(i + 1) * WINDOW]);
            // Only the on/off flag is used; drop the VAD's own segment copies so its buffer stays small.
            while !self.vad.is_empty() {
                self.vad.pop();
            }
            match self.segmenter.window(self.vad.detected()) {
                Some(Edge::Start { at_ms }) => {
                    self.seg_start_ms = at_ms;
                    self.last_partial.clear();
                    self.wake.segment_start(at_ms);
                }
                Some(Edge::End { at_ms }) => out.extend(self.finish(at_ms)),
                None => {}
            }
        }
        self.pending.drain(..windows * WINDOW);

        if self.segmenter.in_speech() {
            let text = self.text();
            if !text.is_empty() && text != self.last_partial {
                out.extend(self.wake.partial(&text));
                self.last_partial = text;
            }
        }
        out
    }

    /// Closes the segment: flush the model's last chunk, read the final text, reset for the next.
    fn finish(&mut self, end_ms: u64) -> Vec<SpeechEvent> {
        let silence = vec![0.0; (FLUSH_MS * SAMPLE_RATE / 1000) as usize];
        self.stream.accept_waveform(SAMPLE_RATE as i32, &silence);
        self.decode();
        let text = self.text();
        self.recognizer.reset(&self.stream);
        self.last_partial.clear();
        if text.is_empty() {
            // A noise the VAD took for speech: nothing to report.
            return Vec::new();
        }
        self.wake.finish(&text, self.seg_start_ms, end_ms)
    }

    fn decode(&mut self) {
        while self.recognizer.is_ready(&self.stream) {
            self.recognizer.decode(&self.stream);
        }
    }

    fn text(&self) -> String {
        self.recognizer
            .get_result(&self.stream)
            .map(|r| r.text.trim().to_string())
            .unwrap_or_default()
    }
}
