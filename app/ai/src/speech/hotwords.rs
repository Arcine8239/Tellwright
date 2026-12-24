//! The user's words as hotwords for the live Nemotron stream (t10 W3; decisions 57 and 60).
//!
//! sherpa-onnx boosts hotwords only under modified beam search, with a BPE vocabulary that the
//! Nemotron package doesn't ship; it is generated from the model's tokens.txt into the data folder
//! (never the models folder). Beam search runs only together with hotwords: with none, decoding
//! stays greedy (decision 57), so an empty list changes nothing.

use super::{Decoding, NEMOTRON_DIR};
use crate::words::all_common;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Active paths for beam search with hotwords.
pub const BEAM: i32 = 4;
/// The boost per hotword token (sherpa-onnx's default is 0, so it is always set).
pub const SCORE: f32 = 2.0;
/// The most words passed as hotwords.
pub const TOP: usize = 50;
/// Where the generated vocabulary goes, under the data folder.
pub const VOCAB_FILE: &str = "asr/nemotron-bpe.vocab";

/// sherpa-onnx's BPE vocabulary from a model's tokens.txt: each token with the score -1.0, as
/// sherpa-onnx's own CI makes it (`awk '{print $1 "\t-1.0"}'`).
pub fn bpe_vocab(tokens: &str) -> String {
    tokens
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(|token| format!("{token}\t-1.0\n"))
        .collect()
}

/// The BPE vocabulary in the data folder, and the characters its tokens can spell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vocab {
    pub path: PathBuf,
    pub chars: HashSet<char>,
}

/// The characters a model's tokens.txt can spell (its tokens, without sentencepiece's "▁").
pub fn token_chars(tokens: &str) -> HashSet<char> {
    tokens
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .flat_map(str::chars)
        .filter(|c| *c != '\u{2581}')
        .collect()
}

/// Writes Nemotron's BPE vocabulary to `data/VOCAB_FILE` unless it is there already with the same
/// contents, and returns it with the characters it can spell.
pub fn ensure_bpe_vocab(models: &Path, data: &Path) -> anyhow::Result<Vocab> {
    ensure_bpe_vocab_of(&models.join(NEMOTRON_DIR), &data.join(VOCAB_FILE))
}

/// As `ensure_bpe_vocab`, for any model folder's tokens.txt, written to `path` (the final pass's
/// Parakeet gets its own, `final_pass::parakeet::VOCAB_FILE`).
pub fn ensure_bpe_vocab_of(model_dir: &Path, path: &Path) -> anyhow::Result<Vocab> {
    let tokens = model_dir.join("tokens.txt");
    let tokens = std::fs::read_to_string(&tokens)
        .map_err(|e| anyhow::anyhow!("{} didn't read: {e}", tokens.display()))?;
    let chars = token_chars(&tokens);
    let vocab = bpe_vocab(&tokens);
    anyhow::ensure!(!vocab.is_empty(), "{} has no tokens", model_dir.display());
    let path = path.to_path_buf();
    if !std::fs::read_to_string(&path).is_ok_and(|old| old == vocab) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written aside and renamed, so a stream never loads half a file.
        let part = path.with_extension("vocab.part");
        std::fs::write(&part, &vocab)?;
        std::fs::rename(&part, &path)?;
    }
    Ok(Vocab { path, chars })
}

/// The words as sherpa-onnx takes them: trimmed, without its "/" separator or control characters,
/// each once (case-insensitively), at most `TOP`. Left out: a word with a character the model's
/// tokens can't spell (`chars`; one such word could make sherpa-onnx skip every hotword, VB t10-3
/// W3-L1), and a spelling made only of common words ("Whisper Flow"; boosting those helps nothing).
pub fn phrases(words: &[String], chars: &HashSet<char>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words {
        let clean: String = w
            .chars()
            .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
            .collect();
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        let spellable = clean
            .chars()
            .all(|c| c == ' ' || chars.contains(&c) || chars.contains(&c.to_ascii_lowercase()));
        if !clean.is_empty()
            && spellable
            && !all_common(&clean)
            && !out.iter().any(|o| o.to_lowercase() == clean.to_lowercase())
        {
            out.push(clean);
        }
        if out.len() == TOP {
            break;
        }
    }
    out
}

/// How the stream decodes for these words: beam search with them as hotwords, or greedy (the
/// default) when none is left or there is no vocabulary.
pub fn decoding(words: &[String], vocab: Option<Vocab>) -> Decoding {
    let Some(vocab) = vocab else {
        return Decoding::default();
    };
    let hotwords = phrases(words, &vocab.chars);
    if hotwords.is_empty() {
        return Decoding::default();
    }
    Decoding {
        beam: BEAM,
        hotwords,
        hotwords_score: SCORE,
        bpe_vocab: Some(vocab.path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_vocabulary_is_each_token_at_minus_one() {
        assert_eq!(
            bpe_vocab("<blk> 0\n\u{2581}the 1\r\nK 2\n\n"),
            "<blk>\t-1.0\n\u{2581}the\t-1.0\nK\t-1.0\n"
        );
    }

    #[test]
    fn the_vocabulary_is_written_once_into_the_data_folder() {
        let root = std::env::temp_dir().join(format!("whisper-w3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (models, data) = (root.join("models"), root.join("data"));
        let tokens = models.join(NEMOTRON_DIR).join("tokens.txt");
        std::fs::create_dir_all(tokens.parent().unwrap()).unwrap();
        assert!(
            ensure_bpe_vocab(&models, &data).is_err(),
            "no tokens.txt yet"
        );
        std::fs::write(&tokens, "a 0\nb 1\n").unwrap();
        let vocab = ensure_bpe_vocab(&models, &data).unwrap();
        let path = vocab.path.clone();
        assert_eq!(path, data.join(VOCAB_FILE));
        assert_eq!(vocab.chars, HashSet::from(['a', 'b']));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "a\t-1.0\nb\t-1.0\n"
        );
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(ensure_bpe_vocab(&models, &data).unwrap().path, path);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            written
        );
        // A new model's tokens replace it; nothing is left beside it.
        std::fs::write(&tokens, "c 0\n").unwrap();
        ensure_bpe_vocab(&models, &data).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "c\t-1.0\n");
        assert!(!path.with_extension("vocab.part").exists());
        assert!(!models.join("asr").exists(), "never in the models folder");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Latin letters, digits and the hyphen, as a stand-in for Nemotron's tokens.
    fn latin() -> HashSet<char> {
        token_chars("<blk> 0\n\u{2581}abcdefghijklmnopqrstuvwxyz 1\n0123456789- 2\n")
    }

    #[test]
    fn token_chars_leave_out_the_word_marker() {
        let chars = token_chars("\u{2581}th 0\nK 1\n");
        assert_eq!(chars, HashSet::from(['t', 'h', 'K']));
    }

    #[test]
    fn phrases_are_clean_unique_and_capped() {
        assert_eq!(
            phrases(
                &strings(&["Oriven", " sherpa-onnx ", "a/b", "oriven", "\u{7}", ""]),
                &latin()
            ),
            strings(&["Oriven", "sherpa-onnx", "a b"])
        );
        let many: Vec<String> = (0..80).map(|i| format!("w{i}")).collect();
        assert_eq!(phrases(&many, &latin()).len(), TOP);
    }

    /// VB t10-3 W3-L1: a word the tokens can't spell is left out, not the whole set.
    #[test]
    fn a_word_the_model_cant_spell_is_left_out() {
        assert_eq!(
            phrases(&strings(&["Zoë", "Oriven", "José", "Tauri"]), &latin()),
            strings(&["Oriven", "Tauri"])
        );
    }

    /// VB t10-3 W3-L2: a spelling of common words only isn't boosted.
    #[test]
    fn common_words_are_no_hotwords() {
        assert_eq!(
            phrases(&strings(&["Whisper Flow", "flow", "Wispr Flow"]), &latin()),
            strings(&["Wispr Flow"])
        );
    }

    /// Decision 57: beam search only with hotwords; no words (or no vocabulary) stays greedy.
    #[test]
    fn beam_search_only_with_hotwords() {
        let vocab = Vocab {
            path: PathBuf::from("v"),
            chars: latin(),
        };
        assert_eq!(decoding(&[], Some(vocab.clone())), Decoding::default());
        assert_eq!(decoding(&strings(&["Tauri"]), None), Decoding::default());
        assert_eq!(
            decoding(&strings(&["Zoë", "flow"]), Some(vocab.clone())),
            Decoding::default(),
            "nothing left to boost"
        );
        assert_eq!(
            decoding(&strings(&["Tauri", "Oriven"]), Some(vocab)),
            Decoding {
                beam: BEAM,
                hotwords: strings(&["Tauri", "Oriven"]),
                hotwords_score: SCORE,
                bpe_vocab: Some(PathBuf::from("v")),
            }
        );
    }
}
