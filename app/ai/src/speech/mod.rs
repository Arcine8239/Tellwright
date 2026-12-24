//! Live speech: streaming recognition, VAD segments and the "hey whisper" matcher.

pub mod final_pass;
pub mod hotwords;
pub mod pieces;
pub mod remote;
#[cfg(feature = "sherpa")]
mod stream;
// Without the engine, only the tests use these. `vad` is shared with meeting transcription
// (meeting::asr cuts each track with the same Segmenter).
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
pub(crate) mod vad;
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
mod wake;
pub mod wav;

use crossbeam_channel::{Receiver, Sender};
use final_pass::Audio;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Nemotron Speech Streaming EN 0.6B int8, 560 ms chunks, as unpacked by fetch-models.ps1.
pub const NEMOTRON_DIR: &str =
    "nemotron-speech-streaming-en-560ms-int8/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25";
/// Nemotron's files in `NEMOTRON_DIR`: encoder, decoder, joiner, tokens.
pub const NEMOTRON_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
/// The Silero VAD model live speech cuts segments with, in the models folder.
pub const SILERO: &str = "silero_vad.onnx";

/// Every file live speech loads from `models`, at the path the engine opens it: Nemotron's files
/// and Silero. The models page checks these, so the check and the engine can't drift apart (d155).
pub fn model_files(models: &Path) -> Vec<PathBuf> {
    let dir = models.join(NEMOTRON_DIR);
    let mut files: Vec<PathBuf> = NEMOTRON_FILES.iter().map(|f| dir.join(f)).collect();
    files.push(models.join(SILERO));
    files
}

/// How Nemotron decodes. The app uses the default (greedy search, no hotwords); t10's ASR eval
/// (`asr-decode`) compares beam search and hotwords on the same streaming path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decoding {
    /// 0: greedy search. n > 0: modified beam search with n active paths.
    pub beam: i32,
    /// Phrases to boost, as the model prints them ("Oriven"). Beam search only: greedy ignores them.
    pub hotwords: Vec<String>,
    /// The boost per hotword token (sherpa-onnx's `hotwords_score`).
    pub hotwords_score: f32,
    /// The BPE vocabulary sherpa-onnx encodes hotwords with. Needed with hotwords; Nemotron's
    /// package ships none, so it's generated from tokens.txt.
    pub bpe_vocab: Option<PathBuf>,
}

/// What the streamer reports. `Wake` fires on the first matching `Partial` of a segment; that
/// segment's `Final` confirms it, or `WakeCancelled` sends the text back to dictation. After a
/// `Wake`, the segment's texts come without the phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechEvent {
    Partial {
        text: String,
    },
    Final {
        text: String,
        start_ms: u64,
        end_ms: u64,
    },
    Wake {
        at_ms: u64,
    },
    WakeCancelled,
    /// vb-hunt-d-M4: the answer to `Streamer::mark(id)`: every event of the audio pushed before
    /// that mark came before this one.
    Mark {
        id: u64,
    },
}

/// What the speech thread is fed, in order: audio, or a mark it answers (`SpeechEvent::Mark`)
/// once everything fed before it is decoded (vb-hunt-d-M4).
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
pub(crate) enum Feed {
    Audio(Vec<f32>),
    Mark(u64),
}

/// The speech thread's loop: decodes each piece of audio with `decode` and sends its events, and
/// answers each mark in its place. Ends when the feed closes or no one hears the events.
#[cfg_attr(not(feature = "sherpa"), allow(dead_code))]
pub(crate) fn run_feed(
    feed: Receiver<Feed>,
    events: &Sender<SpeechEvent>,
    mut decode: impl FnMut(&[f32]) -> Vec<SpeechEvent>,
) {
    for item in feed {
        let heard = match item {
            Feed::Audio(pcm) => decode(&pcm),
            Feed::Mark(id) => vec![SpeechEvent::Mark { id }],
        };
        for event in heard {
            if events.send(event).is_err() {
                return;
            }
        }
    }
}

/// Streams 16 kHz mono audio into text events. The models run on their own thread; dropping the
/// streamer stops it.
pub struct Streamer {
    audio: Sender<Feed>,
    events: Receiver<SpeechEvent>,
    /// Samples fed so far: the clock a Final's `start_ms`/`end_ms` count on.
    fed: u64,
    /// What is fed while a dictation records it for the final pass (decision 78 h).
    recording: Option<Arc<Mutex<Audio>>>,
    /// The recording was started by `without_words`, before any take asked for one.
    unclaimed: bool,
    /// Live words come.
    words: bool,
}

impl Streamer {
    /// Loads Nemotron and Silero VAD from `models` (blocking until they load or fail).
    pub fn start(models: &Path) -> anyhow::Result<Streamer> {
        Streamer::start_with(models, &Decoding::default())
    }

    /// As `start`, decoding as `decoding` says (the ASR eval's variants).
    pub fn start_with(models: &Path, decoding: &Decoding) -> anyhow::Result<Streamer> {
        #[cfg(feature = "sherpa")]
        {
            let (audio, events) = stream::spawn(models, decoding)?;
            Ok(Streamer {
                audio,
                events,
                fed: 0,
                recording: None,
                unclaimed: false,
                words: true,
            })
        }
        #[cfg(not(feature = "sherpa"))]
        {
            let _ = decoding;
            anyhow::bail!(
                "this build has no speech engine (feature `sherpa` is off); models folder {}",
                models.display()
            )
        }
    }

    /// Live words are off: no speech model is loaded, and a take is only recorded for the final
    /// pass. The only events are the marks' answers, so there are no live words and no "hey
    /// whisper". It records from the start, so a take that opened first loses nothing (`record`).
    pub fn without_words() -> anyhow::Result<Streamer> {
        let (audio, feed) = crossbeam_channel::unbounded::<Feed>();
        let (event_tx, events) = crossbeam_channel::unbounded();
        std::thread::Builder::new()
            .name("whisper-speech-off".into())
            .spawn(move || run_feed(feed, &event_tx, |_| Vec::new()))?;
        Ok(Streamer {
            audio,
            events,
            fed: 0,
            recording: Some(Arc::new(Mutex::new(Audio::long()))),
            unclaimed: true,
            words: false,
        })
    }

    /// Whether live words come (`without_words` gives none).
    pub fn has_words(&self) -> bool {
        self.words
    }

    /// Queues audio for recognition; never blocks the caller (the mic thread).
    pub fn push(&mut self, pcm16k_mono: &[f32]) {
        self.fed += pcm16k_mono.len() as u64;
        if let Some(r) = &self.recording {
            r.lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend(pcm16k_mono);
        }
        if !self.words {
            return;
        }
        // A send fails only after the speech thread has stopped; there is nothing left to feed.
        let _ = self.audio.send(Feed::Audio(pcm16k_mono.to_vec()));
    }

    /// vb-hunt-d-M4: queues a mark after the audio pushed so far. The speech thread answers it
    /// with `SpeechEvent::Mark { id }` once that audio is decoded, so a listener can tell the
    /// events from before the mark from those after it.
    pub fn mark(&mut self, id: u64) {
        // The take ended before it asked for its recording: the next take must not get it.
        if std::mem::take(&mut self.unclaimed) {
            self.recording = None;
        }
        let _ = self.audio.send(Feed::Mark(id));
    }

    /// Asks for `SpeechEvent::Mark { id }` once everything fed so far is decoded, the take going on
    /// (`mark` is for a take's end: it also lets go of a recording nobody asked for).
    pub fn ask_decoded(&mut self, id: u64) {
        let _ = self.audio.send(Feed::Mark(id));
    }

    /// Keeps everything fed from now on (silence flushes included, so it stays on the Finals'
    /// clock) for the final pass, until `stop_recording` or the next `record`.
    pub fn record(&mut self) -> Arc<Mutex<Audio>> {
        if std::mem::take(&mut self.unclaimed) {
            if let Some(r) = &self.recording {
                return r.clone();
            }
        }
        let audio = Arc::new(Mutex::new(if self.words {
            Audio::starting_at(self.fed)
        } else {
            Audio::long_from(self.fed)
        }));
        self.recording = Some(audio.clone());
        audio
    }

    /// Stops `audio`'s recording, if it is still the one running (a newer `record` replaced it).
    pub fn stop_recording(&mut self, audio: &Arc<Mutex<Audio>>) {
        if self
            .recording
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, audio))
        {
            self.recording = None;
        }
    }

    pub fn events(&self) -> Receiver<SpeechEvent> {
        self.events.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live words off: no model, no events but a mark's answer, and the first take gets the audio fed
    /// before it asked to record; the next take only its own.
    #[test]
    fn without_words_records_every_take_and_answers_marks() {
        let mut s = Streamer::without_words().unwrap();
        assert!(!s.has_words());
        let events = s.events();
        s.push(&[0.1; 1_600]);
        let first = s.record();
        s.push(&[0.2; 1_600]);
        s.mark(1);
        assert_eq!(events.recv().unwrap(), SpeechEvent::Mark { id: 1 });
        assert!(events.try_recv().is_err());
        s.stop_recording(&first);
        s.push(&[0.3; 1_600]);
        let second = s.record();
        s.push(&[0.4; 800]);
        assert_eq!(first.lock().unwrap().len_ms(), 200);
        let second = second.lock().unwrap();
        assert_eq!((second.len_ms(), second.end_ms()), (50, 350));
    }

    /// A take cancelled before it asked for its recording leaves nothing for the next one.
    #[test]
    fn without_words_a_cancelled_take_is_not_in_the_next() {
        let mut s = Streamer::without_words().unwrap();
        s.push(&[0.1; 1_600]);
        s.mark(1);
        let next = s.record();
        s.push(&[0.2; 160]);
        assert_eq!(next.lock().unwrap().len_ms(), 10);
    }

    /// vb-hunt-d-M4: a mark fed after audio is answered only once that audio is decoded, so every
    /// event from before it comes first, in order.
    #[test]
    fn vb_hunt_d_m4_a_mark_is_answered_after_the_audio_fed_before_it() {
        let (feed, fed) = crossbeam_channel::unbounded::<Feed>();
        let (events, heard) = crossbeam_channel::unbounded::<SpeechEvent>();
        feed.send(Feed::Audio(vec![0.5; 160])).unwrap();
        feed.send(Feed::Mark(7)).unwrap();
        feed.send(Feed::Audio(vec![0.5; 320])).unwrap();
        drop(feed);
        run_feed(fed, &events, |pcm: &[f32]| {
            vec![SpeechEvent::Final {
                text: format!("{} samples", pcm.len()),
                start_ms: 0,
                end_ms: 0,
            }]
        });
        let got: Vec<SpeechEvent> = heard.try_iter().collect();
        let fin = |text: &str| SpeechEvent::Final {
            text: text.into(),
            start_ms: 0,
            end_ms: 0,
        };
        assert_eq!(
            got,
            vec![
                fin("160 samples"),
                SpeechEvent::Mark { id: 7 },
                fin("320 samples")
            ]
        );
    }
}
