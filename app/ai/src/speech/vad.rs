//! Segment edges from Silero VAD's per-window "speech now" flag. Silero flips on only after
//! `MIN_SPEECH_MS` of speech and off only after `MIN_SILENCE_MS` of silence, so the edges are moved
//! back by those amounts to land near where the speech really started and stopped.

/// Silero's window at 16 kHz.
pub(crate) const WINDOW: usize = 512;
pub(crate) const SAMPLE_RATE: u64 = 16_000;
/// Short enough that a 600 ms pause (the wake rule) always closes a segment.
pub(crate) const MIN_SILENCE_MS: u64 = 300;
pub(crate) const MIN_SPEECH_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    Start { at_ms: u64 },
    End { at_ms: u64 },
}

/// Tracks speech on and off across windows, counting time from the first sample pushed.
pub(crate) struct Segmenter {
    samples: u64,
    in_speech: bool,
    /// The VAD's minimum silence: how far an end edge is moved back.
    min_silence_ms: u64,
}

impl Segmenter {
    pub(crate) fn new() -> Segmenter {
        Segmenter::with_silence(MIN_SILENCE_MS)
    }

    /// For a VAD set up with a different minimum silence (meetings use a longer one).
    pub(crate) fn with_silence(min_silence_ms: u64) -> Segmenter {
        Segmenter {
            samples: 0,
            in_speech: false,
            min_silence_ms,
        }
    }

    /// One window has been fed to the VAD; `detected` is its flag after that window.
    pub(crate) fn window(&mut self, detected: bool) -> Option<Edge> {
        self.samples += WINDOW as u64;
        let now = self.samples * 1000 / SAMPLE_RATE;
        let window_ms = WINDOW as u64 * 1000 / SAMPLE_RATE;
        match (self.in_speech, detected) {
            (false, true) => {
                self.in_speech = true;
                Some(Edge::Start {
                    at_ms: now.saturating_sub(MIN_SPEECH_MS + window_ms),
                })
            }
            (true, false) => {
                self.in_speech = false;
                Some(Edge::End {
                    at_ms: now.saturating_sub(self.min_silence_ms),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn in_speech(&self) -> bool {
        self.in_speech
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_moved_back_to_the_speech() {
        let mut s = Segmenter::new();
        // 10 windows of silence (320 ms), then the flag turns on.
        for _ in 0..10 {
            assert_eq!(s.window(false), None);
        }
        // Window 11 ends at 352 ms; speech began about MIN_SPEECH_MS + one window earlier.
        assert_eq!(
            s.window(true),
            Some(Edge::Start {
                at_ms: 352 - 250 - 32
            })
        );
        assert!(s.in_speech());
        for _ in 0..20 {
            assert_eq!(s.window(true), None);
        }
        // Window 32 ends at 1024 ms.
        assert_eq!(s.window(false), Some(Edge::End { at_ms: 1024 - 300 }));
        assert!(!s.in_speech());
    }

    #[test]
    fn end_edge_follows_the_vad_silence() {
        let mut s = Segmenter::with_silence(600);
        assert!(matches!(s.window(true), Some(Edge::Start { .. })));
        // Window 2 ends at 64 ms; nothing is moved back past 0.
        assert_eq!(s.window(false), Some(Edge::End { at_ms: 0 }));
        let mut s = Segmenter::with_silence(600);
        for _ in 0..30 {
            s.window(true);
        }
        // Window 31 ends at 992 ms.
        assert_eq!(s.window(false), Some(Edge::End { at_ms: 992 - 600 }));
    }

    #[test]
    fn early_start_does_not_underflow() {
        let mut s = Segmenter::new();
        assert_eq!(s.window(true), Some(Edge::Start { at_ms: 0 }));
    }
}
