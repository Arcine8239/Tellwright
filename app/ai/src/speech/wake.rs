//! "hey whisper": a segment wakes when it starts with the phrase after a pause. The matcher works on
//! text, so it is tested without audio. `Wake` fires on the segment's first matching `Partial`; its
//! `Final` confirms it, or `WakeCancelled` sends the text back to dictation.

use super::SpeechEvent;

const PHRASE: [&str; 2] = ["hey", "whisper"];
/// The silence a wake needs before it (the first segment counts as after a pause).
pub(crate) const MIN_PAUSE_MS: u64 = 600;

/// The text after the wake phrase, if `text` starts with it. Fuzzy: each of the first two words may
/// be one edit off ("hay whisper", "hey whisperr"), but not more ("hey whiskey" is two).
pub(crate) fn match_phrase(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let mut end = 0;
    for target in PHRASE {
        let word = words.next()?;
        let clean: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if edit_distance(&clean, target) > 1 {
            return None;
        }
        // The byte offset just past this word in `text`.
        end = word.as_ptr() as usize - text.as_ptr() as usize + word.len();
    }
    let rest =
        text[end..].trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation());
    Some(rest.to_string())
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Undecided,
    Woke,
    NotWake,
}

/// Turns one segment's partial and final texts into speech events, deciding wakes.
pub(crate) struct WakeTracker {
    prev_end_ms: Option<u64>,
    seg_start_ms: u64,
    paused: bool,
    decision: Decision,
}

impl WakeTracker {
    pub(crate) fn new() -> WakeTracker {
        WakeTracker {
            prev_end_ms: None,
            seg_start_ms: 0,
            paused: true,
            decision: Decision::Undecided,
        }
    }

    pub(crate) fn segment_start(&mut self, start_ms: u64) {
        self.seg_start_ms = start_ms;
        self.paused = self
            .prev_end_ms
            .is_none_or(|end| start_ms.saturating_sub(end) >= MIN_PAUSE_MS);
        self.decision = Decision::Undecided;
    }

    pub(crate) fn partial(&mut self, text: &str) -> Vec<SpeechEvent> {
        let mut out = Vec::new();
        // Decide once the segment has both words of the phrase.
        if self.decision == Decision::Undecided && text.split_whitespace().nth(1).is_some() {
            self.decision = match (self.paused, match_phrase(text)) {
                (true, Some(_)) => {
                    out.push(SpeechEvent::Wake {
                        at_ms: self.seg_start_ms,
                    });
                    Decision::Woke
                }
                _ => Decision::NotWake,
            }
        }
        let text = match self.decision {
            Decision::Woke => match_phrase(text).unwrap_or_else(|| text.to_string()),
            _ => text.to_string(),
        };
        out.push(SpeechEvent::Partial { text });
        out
    }

    pub(crate) fn finish(&mut self, text: &str, start_ms: u64, end_ms: u64) -> Vec<SpeechEvent> {
        let mut out = Vec::new();
        let rest = if self.paused {
            match_phrase(text)
        } else {
            None
        };
        let text = match (self.decision, rest) {
            (Decision::Woke, Some(rest)) => rest,
            (Decision::Woke, None) => {
                out.push(SpeechEvent::WakeCancelled);
                text.to_string()
            }
            // The final text is the better read: a wake the partials missed still counts.
            (_, Some(rest)) => {
                out.push(SpeechEvent::Wake {
                    at_ms: self.seg_start_ms,
                });
                rest
            }
            (_, None) => text.to_string(),
        };
        out.push(SpeechEvent::Final {
            text,
            start_ms,
            end_ms,
        });
        self.prev_end_ms = Some(end_ms);
        self.decision = Decision::Undecided;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SpeechEvent::*;

    fn partial(t: &str) -> SpeechEvent {
        Partial { text: t.into() }
    }

    #[test]
    fn phrase_is_fuzzy_on_the_first_two_words() {
        assert_eq!(
            match_phrase("hey whisper I am drafting").as_deref(),
            Some("I am drafting")
        );
        assert_eq!(
            match_phrase("Hey, Whisper. I am drafting").as_deref(),
            Some("I am drafting")
        );
        assert_eq!(match_phrase("hey whisperr I am").as_deref(), Some("I am"));
        assert_eq!(match_phrase("hay whisper I am").as_deref(), Some("I am"));
        assert_eq!(match_phrase("hey whisper").as_deref(), Some(""));
        assert_eq!(match_phrase("hey whiskey I am"), None);
        assert_eq!(match_phrase("I told him hey whisper"), None);
        assert_eq!(match_phrase("hey"), None);
    }

    #[test]
    fn wake_requires_pause() {
        let mut w = WakeTracker::new();
        // The first segment counts as after a pause.
        w.segment_start(1000);
        assert_eq!(
            w.partial("hey whisper I am"),
            vec![Wake { at_ms: 1000 }, partial("I am")]
        );
        w.finish("hey whisper I am writing", 1000, 2500);

        // 300 ms after the last segment: no wake.
        w.segment_start(2800);
        assert_eq!(
            w.partial("hey whisper again"),
            vec![partial("hey whisper again")]
        );
        let out = w.finish("hey whisper again", 2800, 3600);
        assert_eq!(
            out,
            vec![Final {
                text: "hey whisper again".into(),
                start_ms: 2800,
                end_ms: 3600
            }]
        );

        // 700 ms later: wakes.
        w.segment_start(4300);
        assert_eq!(w.partial("hey whisper to my boss")[0], Wake { at_ms: 4300 });
    }

    #[test]
    fn phrase_mid_segment_does_not_wake() {
        let mut w = WakeTracker::new();
        w.segment_start(0);
        assert_eq!(w.partial("I told him"), vec![partial("I told him")]);
        assert_eq!(
            w.partial("I told him hey whisper"),
            vec![partial("I told him hey whisper")]
        );
        let out = w.finish("I told him hey whisper was the app", 0, 2000);
        assert_eq!(
            out,
            vec![Final {
                text: "I told him hey whisper was the app".into(),
                start_ms: 0,
                end_ms: 2000
            }]
        );
    }

    #[test]
    fn woken_segment_strips_the_phrase() {
        let mut w = WakeTracker::new();
        w.segment_start(0);
        assert_eq!(w.partial("hey"), vec![partial("hey")]);
        assert_eq!(
            w.partial("hey whisper"),
            vec![Wake { at_ms: 0 }, partial("")]
        );
        let out = w.finish("Hey whisper, I need an email for the landlord.", 0, 3000);
        let text = "I need an email for the landlord.".to_string();
        assert_eq!(
            out,
            vec![Final {
                text,
                start_ms: 0,
                end_ms: 3000
            }]
        );
    }

    #[test]
    fn wake_cancelled_when_final_disagrees() {
        let mut w = WakeTracker::new();
        w.segment_start(0);
        assert_eq!(w.partial("hey whisper")[0], Wake { at_ms: 0 });
        let out = w.finish("hey whiskey sour please", 0, 1500);
        assert_eq!(
            out,
            vec![
                WakeCancelled,
                Final {
                    text: "hey whiskey sour please".into(),
                    start_ms: 0,
                    end_ms: 1500
                }
            ]
        );
    }

    #[test]
    fn final_catches_a_wake_the_partials_missed() {
        let mut w = WakeTracker::new();
        w.segment_start(0);
        assert_eq!(w.partial("a whisper"), vec![partial("a whisper")]);
        let out = w.finish("hey whisper notes for the meeting", 0, 2000);
        assert_eq!(out[0], Wake { at_ms: 0 });
        assert_eq!(
            out[1],
            Final {
                text: "notes for the meeting".into(),
                start_ms: 0,
                end_ms: 2000
            }
        );
    }
}
