//! The user's words on a meeting transcript (t10 W2): the same replacement layer as dictation, on
//! each segment's text. The pipeline from capture to transcript isn't wired yet (Meetings FE, t7-9);
//! its caller runs this right after `asr::merge`, before naming and the summary, so the summary
//! sees the stored spellings.

use crate::ipc::meeting::Segment;
use whisper_ai::words::numbers::to_digits;
use whisper_ai::words::replace::{replace, Lexicon};

/// Fixes each segment's text with the user's words, then (d258, `numbers`: the Settings switch "Write
/// numbers as digits") writes its spoken numbers as digits. Returns the words used, each once, to
/// count their use (`Db::word_used`).
pub fn apply_words(lexicon: &Lexicon, numbers: bool, segments: &mut [Segment]) -> Vec<i64> {
    let mut used: Vec<i64> = Vec::new();
    for s in segments {
        let fixed = replace(&s.text, lexicon);
        for id in fixed.used {
            if !used.contains(&id) {
                used.push(id);
            }
        }
        s.text = if numbers {
            to_digits(&fixed.text)
        } else {
            fixed.text
        };
    }
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use whisper_ai::words::replace::Entry;

    fn seg(label: &str, text: &str) -> Segment {
        Segment {
            label: label.into(),
            start_ms: 0,
            end_ms: 1,
            text: text.into(),
        }
    }

    #[test]
    fn each_segment_gets_the_stored_spellings() {
        let lexicon = Lexicon {
            entries: vec![
                Entry {
                    id: 1,
                    text: "Tauri".into(),
                    heard: vec!["Tori".into()],
                },
                Entry {
                    id: 2,
                    text: "Oriven".into(),
                    heard: vec!["Orivage".into()],
                },
            ],
            by_sound: false,
            seen: Vec::new(),
        };
        let mut segs = vec![
            seg("You", "Orivage, the Tori build is green."),
            seg("Speaker 1", "Great, cut me some slack on the Tori docs."),
            seg("You", "Whisper Flow stays as spoken."),
        ];
        assert_eq!(apply_words(&lexicon, false, &mut segs), vec![2, 1]);
        let texts: Vec<&str> = segs.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Oriven, the Tauri build is green.",
                "Great, cut me some slack on the Tauri docs.",
                "Whisper Flow stays as spoken.",
            ]
        );
        assert_eq!(segs[1].label, "Speaker 1");
    }

    // d258: the number step runs after the words, on each segment, only when the switch is on.
    #[test]
    fn spoken_numbers_become_digits_only_when_the_switch_is_on() {
        let lexicon = Lexicon::default();
        let said = "We need twenty five boxes at five dollars each.";
        let mut on = vec![
            seg("You", said),
            seg("Speaker 1", "Two hires start in March."),
        ];
        apply_words(&lexicon, true, &mut on);
        assert_eq!(on[0].text, "We need 25 boxes at 5 dollars each.");
        assert_eq!(on[1].text, "Two hires start in March.");
        let mut off = vec![seg("You", said)];
        apply_words(&lexicon, false, &mut off);
        assert_eq!(off[0].text, said, "off: byte for byte");
    }
}
