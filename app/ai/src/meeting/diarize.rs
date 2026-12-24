//! Speaker diarization and voice embeddings (t7 Task 5 part 2, M2-ASR): sherpa-onnx's offline
//! diarization with pyannote segmentation 3.0 and 3D-Speaker CAM++ English embeddings, on the CPU
//! with 2 threads, as M2-SPIKE measured it (`docs/room/notes/m2-spike.md`). It runs on the call
//! track after the meeting (3.6-5.0 s of compute per minute of audio).
//!
//! Clustering follows decision 37: the call track carries everyone but the user, so when the page
//! readers know the participant count, sherpa is given that count minus one (at least one);
//! with no count ever known, the distance threshold 0.9 decides (sherpa's default 0.5 split four
//! people into 34-49 clusters).

use super::{ReaderEventAi, ReaderKind, Readers};
use std::collections::HashSet;
use std::path::Path;

/// pyannote/segmentation-3.0 as exported by sherpa-onnx (manifest `pyannote-segmentation-3-0`).
pub const SEGMENTATION: &str = "pyannote-segmentation-3-0.onnx";
/// 3D-Speaker CAM++ English speaker embeddings (manifest `speaker-embedding-campplus-en`).
pub const EMBEDDING: &str = "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx";
/// The clustering threshold when no participant count was ever known (decision 37; M2-SPIKE: DER
/// 12.1 / 12.6 / 24.5% on three AMI meetings, 5-7 clusters for 4 speakers).
pub const THRESHOLD: f32 = 0.9;

/// A stretch of audio spoken by one speaker cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub cluster: u32,
}

/// How the diarizer groups voices into speakers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Clustering {
    /// This many speakers on the call track. `Count(1)` (or 0) puts every turn in cluster 0.
    Count(u32),
    /// Merge voices closer than this distance; the count follows from the audio.
    Threshold(f32),
}

/// The clustering for a meeting with `participants` people on the page, the user included
/// (decision 37): the participant count minus the user, at least one; with no count, `THRESHOLD`.
pub fn clustering(participants: Option<usize>) -> Clustering {
    match participants {
        Some(n) => {
            let others = n.saturating_sub(1).max(1);
            Clustering::Count(u32::try_from(others).unwrap_or(u32::MAX))
        }
        None => Clustering::Threshold(THRESHOLD),
    }
}

/// The meeting's participant count as the page readers last knew it, fed every reader event in
/// time order. A `Participants` list sent while its own tab's readers are lost isn't believed
/// (as in `names`), and an empty list isn't a count; neither changes it. When the readers drop,
/// the last known count stands (decision 37).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParticipantCount {
    last: Option<usize>,
    /// Tabs whose readers are lost right now; `None` (no tab sent) is one tab of its own.
    lost: HashSet<Option<i64>>,
}

impl ParticipantCount {
    /// Takes one reader event; events must come in time order.
    pub fn see(&mut self, event: &ReaderEventAi) {
        match &event.kind {
            ReaderKind::Status {
                readers: Readers::Lost,
                ..
            } => {
                self.lost.insert(event.tab);
            }
            ReaderKind::Status {
                readers: Readers::Ok,
                ..
            } => {
                self.lost.remove(&event.tab);
            }
            ReaderKind::Participants { names }
                if !names.is_empty() && !self.lost.contains(&event.tab) =>
            {
                self.last = Some(names.len());
            }
            _ => {}
        }
    }

    /// The count after a whole meeting's events, in any order (sorted by time here, stably).
    pub fn from_events(events: &[ReaderEventAi]) -> ParticipantCount {
        let mut sorted: Vec<&ReaderEventAi> = events.iter().collect();
        sorted.sort_by_key(|e| e.t_ms);
        let mut count = ParticipantCount::default();
        for e in sorted {
            count.see(e);
        }
        count
    }

    /// The last believed participant count, the user included.
    pub fn count(&self) -> Option<usize> {
        self.last
    }

    /// The clustering for this count (see `clustering`).
    pub fn clustering(&self) -> Clustering {
        clustering(self.last)
    }
}

/// The segmentation and embedding models' paths, checked before anything loads so a missing model
/// is named before sherpa-onnx's libraries are touched.
fn model_files(models: &Path) -> anyhow::Result<(String, String)> {
    let paths = [SEGMENTATION, EMBEDDING].map(|name| models.join(name));
    for path in &paths {
        anyhow::ensure!(
            path.is_file(),
            "speaker diarization model file missing: {}",
            path.display()
        );
    }
    let [segmentation, embedding] = paths;
    Ok((
        segmentation.to_string_lossy().into_owned(),
        embedding.to_string_lossy().into_owned(),
    ))
}

/// The diarizer: 16 kHz mono audio in, speaker turns and voice embeddings out. It is `Send + Sync`;
/// calls run one at a time.
pub struct Diarizer {
    #[cfg(feature = "sherpa")]
    engine: std::sync::Mutex<engine::Engine>,
    #[cfg(not(feature = "sherpa"))]
    _private: (),
}

impl Diarizer {
    /// Checks the model files in `models`, loads sherpa-onnx's libraries (`models::load_sherpa`,
    /// before any sherpa-onnx object), then the segmentation and embedding models.
    pub fn new(models: &Path) -> anyhow::Result<Diarizer> {
        let files = model_files(models)?;
        #[cfg(feature = "sherpa")]
        {
            // The engine can only be built from the token this returns.
            let libs = crate::models::load_sherpa(models)?;
            Ok(Diarizer {
                engine: std::sync::Mutex::new(engine::Engine::load(libs, files)?),
            })
        }
        #[cfg(not(feature = "sherpa"))]
        {
            let _ = files;
            anyhow::bail!(
                "this build has no speaker diarization (feature `sherpa` is off); models folder {}",
                models.display()
            )
        }
    }

    /// The speaker turns in `pcm` (16 kHz mono, starting at 0 ms), sorted by start. Empty audio has
    /// none.
    pub fn turns(&self, pcm: &[f32], clustering: Clustering) -> anyhow::Result<Vec<Turn>> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(feature = "sherpa")]
        {
            self.engine().turns(pcm, clustering)
        }
        #[cfg(not(feature = "sherpa"))]
        {
            let _ = clustering;
            anyhow::bail!("this build has no speaker diarization (feature `sherpa` is off)")
        }
    }

    /// The CAM++ voice embedding of `pcm` (16 kHz mono, one speaker). Every embedding has the same
    /// length. Fails for audio too short to embed.
    pub fn embed(&self, pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(!pcm.is_empty(), "no audio to make a voice embedding from");
        #[cfg(feature = "sherpa")]
        {
            self.engine().embed(pcm)
        }
        #[cfg(not(feature = "sherpa"))]
        {
            anyhow::bail!("this build has no speaker embeddings (feature `sherpa` is off)")
        }
    }

    #[cfg(feature = "sherpa")]
    fn engine(&self) -> std::sync::MutexGuard<'_, engine::Engine> {
        // A panic mid-call leaves no state worth refusing: each call sets its own config.
        self.engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The sherpa-onnx side: one offline diarizer and one embedding extractor.
#[cfg(feature = "sherpa")]
mod engine {
    use super::{Clustering, Turn, THRESHOLD};
    use crate::models::Sherpa;
    use anyhow::{anyhow, Context};
    use sherpa_onnx::{
        FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
        OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
        SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig,
    };

    /// CPU threads for each model, as M2-SPIKE measured.
    const THREADS: i32 = 2;
    /// Both models take 16 kHz mono.
    const RATE: i32 = 16_000;

    pub(super) struct Engine {
        /// The libraries were loaded from the models folder before any sherpa-onnx object.
        _libs: Sherpa,
        /// Kept whole because `set_config` takes it whole; only its clustering changes per call.
        config: OfflineSpeakerDiarizationConfig,
        diarizer: OfflineSpeakerDiarization,
        extractor: SpeakerEmbeddingExtractor,
    }

    impl Engine {
        /// `files` is (segmentation, embedding), checked by `model_files`.
        pub(super) fn load(libs: Sherpa, files: (String, String)) -> anyhow::Result<Engine> {
            let (segmentation, embedding) = files;
            let embedding_config = SpeakerEmbeddingExtractorConfig {
                model: Some(embedding.clone()),
                num_threads: THREADS,
                provider: Some("cpu".into()),
                ..Default::default()
            };
            // sherpa's defaults otherwise, as the spike ran: min_duration_on 0.3 s,
            // min_duration_off 0.5 s, window shift 0.1.
            let config = OfflineSpeakerDiarizationConfig {
                segmentation: OfflineSpeakerSegmentationModelConfig {
                    pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                        model: Some(segmentation.clone()),
                        ..Default::default()
                    },
                    num_threads: THREADS,
                    provider: Some("cpu".into()),
                    ..Default::default()
                },
                embedding: embedding_config.clone(),
                clustering: fast(Clustering::Threshold(THRESHOLD)),
                ..Default::default()
            };
            let diarizer = OfflineSpeakerDiarization::create(&config)
                .ok_or_else(|| anyhow!("sherpa-onnx could not load the diarization models"))
                .with_context(|| format!("{segmentation}, {embedding}"))?;
            let rate = diarizer.sample_rate();
            anyhow::ensure!(
                rate == RATE,
                "the diarization model wants {rate} Hz audio, not {RATE} Hz"
            );
            let extractor = SpeakerEmbeddingExtractor::create(&embedding_config)
                .ok_or_else(|| anyhow!("sherpa-onnx could not load the voice model {embedding}"))?;
            Ok(Engine {
                _libs: libs,
                config,
                diarizer,
                extractor,
            })
        }

        pub(super) fn turns(
            &mut self,
            pcm: &[f32],
            clustering: Clustering,
        ) -> anyhow::Result<Vec<Turn>> {
            self.config.clustering = fast(clustering);
            self.diarizer.set_config(&self.config);
            let result = self
                .diarizer
                .process(pcm)
                .ok_or_else(|| anyhow!("speaker diarization failed"))?;
            let one = matches!(clustering, Clustering::Count(n) if n <= 1);
            let turns = result
                .sort_by_start_time()
                .iter()
                .filter_map(|s| {
                    let cluster = if one {
                        0
                    } else {
                        u32::try_from(s.speaker).ok()?
                    };
                    let (start_ms, end_ms) = (ms(s.start), ms(s.end));
                    (end_ms > start_ms).then_some(Turn {
                        start_ms,
                        end_ms,
                        cluster,
                    })
                })
                .collect();
            Ok(turns)
        }

        pub(super) fn embed(&self, pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
            let stream = self
                .extractor
                .create_stream()
                .ok_or_else(|| anyhow!("sherpa-onnx gave no voice embedding stream"))?;
            // One call with all the audio, then the end: a stream takes its audio once.
            stream.accept_waveform(RATE, pcm);
            stream.input_finished();
            anyhow::ensure!(
                self.extractor.is_ready(&stream),
                "too little audio for a voice embedding ({} ms)",
                pcm.len() as u64 * 1000 / RATE as u64
            );
            let emb = self
                .extractor
                .compute(&stream)
                .ok_or_else(|| anyhow!("the voice embedding failed"))?;
            anyhow::ensure!(!emb.is_empty(), "the voice model gave an empty embedding");
            Ok(emb)
        }
    }

    /// sherpa's clustering settings. A count of one goes by the threshold (sherpa's fast clustering
    /// only takes counts above one) and `Engine::turns` then puts every turn in cluster 0.
    fn fast(clustering: Clustering) -> FastClusteringConfig {
        let (num_clusters, threshold) = match clustering {
            Clustering::Count(n) if n > 1 => (i32::try_from(n).unwrap_or(i32::MAX), THRESHOLD),
            Clustering::Count(_) => (-1, THRESHOLD),
            Clustering::Threshold(t) => (-1, t),
        };
        FastClusteringConfig {
            num_clusters,
            threshold,
            ..Default::default()
        }
    }

    /// Seconds to whole milliseconds; anything negative or not finite is 0.
    fn ms(seconds: f32) -> u64 {
        if seconds.is_finite() && seconds > 0.0 {
            (f64::from(seconds) * 1000.0).round() as u64
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::Platform;

    fn event(t_ms: u64, tab: i64, kind: ReaderKind) -> ReaderEventAi {
        ReaderEventAi {
            t_ms,
            platform: Platform::Meet,
            kind,
            tab: Some(tab),
        }
    }

    fn people(t_ms: u64, tab: i64, n: usize) -> ReaderEventAi {
        let names = (0..n).map(|i| format!("Person {i}")).collect();
        event(t_ms, tab, ReaderKind::Participants { names })
    }

    fn status(t_ms: u64, tab: i64, readers: Readers) -> ReaderEventAi {
        let reason = "test".into();
        event(t_ms, tab, ReaderKind::Status { readers, reason })
    }

    // Decision 37: the call track holds everyone but the user.
    #[test]
    fn num_clusters_excludes_user() {
        assert_eq!(clustering(Some(5)), Clustering::Count(4));
        assert_eq!(clustering(Some(2)), Clustering::Count(1));
        // Alone, or a list that somehow left the user out: still one speaker on the call.
        assert_eq!(clustering(Some(1)), Clustering::Count(1));
        assert_eq!(clustering(Some(0)), Clustering::Count(1));

        let count = ParticipantCount::from_events(&[people(1_000, 1, 5)]);
        assert_eq!(count.count(), Some(5));
        assert_eq!(count.clustering(), Clustering::Count(4));
    }

    #[test]
    fn no_count_uses_threshold() {
        assert_eq!(clustering(None), Clustering::Threshold(0.9));
        assert_eq!(
            ParticipantCount::default().clustering(),
            Clustering::Threshold(THRESHOLD)
        );
        // Speakers, captions, heartbeats and an empty list are no count.
        let events = [
            status(0, 1, Readers::Ok),
            event(
                1_000,
                1,
                ReaderKind::Speaking {
                    name: "Priya".into(),
                },
            ),
            event(
                2_000,
                1,
                ReaderKind::Caption {
                    name: "Priya".into(),
                    text: "hello".into(),
                },
            ),
            people(3_000, 1, 0),
        ];
        let count = ParticipantCount::from_events(&events);
        assert_eq!(count.count(), None);
        assert_eq!(count.clustering(), Clustering::Threshold(THRESHOLD));
    }

    #[test]
    fn last_count_kept_when_readers_lost() {
        let mut count = ParticipantCount::default();
        count.see(&people(1_000, 1, 5));
        count.see(&status(2_000, 1, Readers::Lost));
        assert_eq!(count.clustering(), Clustering::Count(4));
        // A list from the lost tab isn't believed; another tab's still is.
        count.see(&people(3_000, 1, 2));
        assert_eq!(count.clustering(), Clustering::Count(4));
        count.see(&people(3_500, 2, 6));
        assert_eq!(count.clustering(), Clustering::Count(5));
        // Readers back: the tab's next list counts again.
        count.see(&status(4_000, 1, Readers::Ok));
        count.see(&people(5_000, 1, 3));
        assert_eq!(count.clustering(), Clustering::Count(2));

        // Out of order, a whole meeting's events come out the same.
        let events = [
            people(3_000, 1, 2),
            status(2_000, 1, Readers::Lost),
            people(1_000, 1, 5),
        ];
        assert_eq!(
            ParticipantCount::from_events(&events).clustering(),
            Clustering::Count(4)
        );
    }

    // A missing model is named before sherpa-onnx's libraries load.
    #[test]
    fn missing_model_is_named() {
        let empty =
            std::env::temp_dir().join(format!("whisper-no-diarize-model-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let err = model_files(&empty).unwrap_err().to_string();
        let new_err = Diarizer::new(&empty).err().map(|e| e.to_string());
        std::fs::remove_dir_all(&empty).ok();
        assert!(err.contains(SEGMENTATION), "{err}");
        assert_eq!(new_err.as_deref(), Some(err.as_str()));
    }

    #[cfg(not(feature = "sherpa"))]
    #[test]
    fn new_without_the_engine_says_so() {
        // The model files come first; with them missing, that is the message.
        let err = Diarizer::new(Path::new("models"))
            .err()
            .expect("no engine in this build")
            .to_string();
        assert!(err.contains("missing") || err.contains("sherpa"), "{err}");
    }
}
