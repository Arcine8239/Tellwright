//! What a typed edit of the draft teaches (t10 W5, decision 56): the words the user swapped. The
//! draft and the edited text are aligned word by word; each changed run of 1 to `MAX_SPAN` words
//! replaced by 1 to `MAX_SPAN` words is one correction. An edit that changes more than
//! `MAX_CORRECTIONS` runs, or a run longer than that, is a rewording, which teaches nothing (the
//! comments and the rulesheet are for style). Punctuation around words is ignored, so a comma moved
//! or added is no correction.

/// The most words on either side of one correction.
pub const MAX_SPAN: usize = 3;
/// The most corrections one edit can teach; more is a rewording.
pub const MAX_CORRECTIONS: usize = 3;

/// A word as the replacement layer's tokens read it: without the marks around it, quotes and
/// apostrophes included, nor a trailing "'s" (vc-hunt-L24, VB's w-L1: a learned "'Tori'" or
/// "Tori's" could never match; "Tori" does).
fn core(word: &str) -> &str {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric());
    ["'s", "\u{2019}s", "'S", "\u{2019}S"]
        .iter()
        .find_map(|s| w.strip_suffix(s).filter(|rest| !rest.is_empty()))
        .unwrap_or(w)
}

fn words(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(core)
        .filter(|w| !w.is_empty())
        .collect()
}

/// The corrections in an edit of `draft` into `edited`, as (what was there, what the user wrote),
/// in order. Empty for no change, a change of punctuation only, a pure insertion or deletion, or a
/// rewording.
pub fn corrections(draft: &str, edited: &str) -> Vec<(String, String)> {
    let (a, b) = (words(draft), words(edited));
    // The longest common subsequence of words, from the end.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut runs: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<(Vec<&str>, Vec<&str>)> = None;
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            runs.extend(open.take());
            i += 1;
            j += 1;
            continue;
        }
        let run = open.get_or_insert_with(|| (Vec::new(), Vec::new()));
        if j == b.len() || (i < a.len() && lcs[i + 1][j] >= lcs[i][j + 1]) {
            run.0.push(a[i]);
            i += 1;
        } else {
            run.1.push(b[j]);
            j += 1;
        }
    }
    runs.extend(open);
    if runs.len() > MAX_CORRECTIONS
        || runs
            .iter()
            .any(|(old, new)| old.len() > MAX_SPAN || new.len() > MAX_SPAN)
    {
        return Vec::new();
    }
    runs.into_iter()
        .filter(|(old, new)| !old.is_empty() && !new.is_empty())
        .map(|(old, new)| (old.join(" "), new.join(" ")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn swapped_words_are_corrections() {
        assert_eq!(
            corrections(
                "Ask Orivage to review the Tori build.",
                "Ask Oriven to review the Tauri build."
            ),
            pairs(&[("Orivage", "Oriven"), ("Tori", "Tauri")])
        );
        // Up to three words on either side.
        assert_eq!(
            corrections("We use Sherpa on X here.", "We use sherpa-onnx here."),
            pairs(&[("Sherpa on X", "sherpa-onnx")])
        );
        assert_eq!(
            corrections("Ping Or Ivvik today", "Ping Oriven today"),
            pairs(&[("Or Ivvik", "Oriven")])
        );
    }

    #[test]
    fn punctuation_insertions_and_rewording_teach_nothing() {
        for (draft, edited) in [
            ("Same text here.", "Same text here."),
            (
                "Meet at four, in the office.",
                "Meet at four in the office!",
            ),
            // A pure insertion or deletion.
            ("Meet at four.", "Meet at four in the office."),
            ("Meet at four in the office.", "Meet at four."),
            // A long run, or too many runs: a rewording.
            (
                "I think we should go now.",
                "Honestly, it would be wise to leave right away.",
            ),
            ("a b c d e f g h", "a X c Y e Z g W"),
            ("", ""),
        ] {
            assert_eq!(corrections(draft, edited), vec![], "{draft} -> {edited}");
        }
    }

    /// VB's w-L1: the replacement layer reads "Tori's" as "Tori" (replace.rs's tokens), so a fixed
    /// possessive teaches the word without its "'s"; a stored "Tori's" could never match.
    #[test]
    fn a_possessive_teaches_the_word_itself() {
        assert_eq!(
            corrections("Ship the Tori's build.", "Ship the Tauri\u{2019}s build."),
            pairs(&[("Tori", "Tauri")])
        );
        assert_eq!(
            corrections("Ask Orivage's team", "Ask Oriven's team"),
            pairs(&[("Orivage", "Oriven")])
        );
        // An "'s" alone is no word to keep.
        assert_eq!(corrections("it's 's", "it's 's"), vec![]);
    }

    /// vc-hunt-L24, VB's w-L1: the replacement layer drops every mark at a word's edges, quotes and
    /// apostrophes too, so a fix inside them teaches the bare word; a form kept with them could
    /// never match.
    #[test]
    fn a_quoted_word_or_a_plural_possessive_teaches_the_word_itself() {
        assert_eq!(
            corrections("Open the 'Tori' build", "Open the 'Tauri' build"),
            pairs(&[("Tori", "Tauri")])
        );
        assert_eq!(
            corrections("Read Orivage' notes", "Read Oriven\u{2019} notes"),
            pairs(&[("Orivage", "Oriven")])
        );
        assert_eq!(
            corrections(
                "Ship \u{2018}Tori\u{2019}s\u{2019} build",
                "Ship \u{2018}Tauri\u{2019}s\u{2019} build"
            ),
            pairs(&[("Tori", "Tauri")])
        );
        // Quotes put around a word change no word.
        assert_eq!(corrections("say Tori now", "say 'Tori' now"), vec![]);
    }

    #[test]
    fn a_case_change_is_reported_and_left_to_the_store() {
        // The store refuses case-only edits (`Db::word_learn`); the diff only reports them.
        assert_eq!(
            corrections("ask oriven", "ask Oriven"),
            pairs(&[("oriven", "Oriven")])
        );
    }
}
