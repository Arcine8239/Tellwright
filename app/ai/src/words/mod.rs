//! The user's private word list ("Words", t10, decision 56): the pure rules the store and the
//! replacement layer share. The list itself lives in the core's `whisper.db` (`lexicon`).

pub mod diff;
pub mod numbers;
pub mod replace;

use std::collections::HashSet;
use std::sync::OnceLock;

/// The longest spelling or heard form, in characters.
pub const MAX_CHARS: usize = 64;
/// The most words in one spelling or heard form ("Whisper Flow", "sherpa on x").
pub const MAX_WORDS: usize = 4;
/// An unpinned entry unused this many days goes back to suggested (decision 56).
pub const FADE_DAYS: i64 = 90;

const COMMON: &str = include_str!("common.txt");

fn common() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        COMMON
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

/// The sound path's guard list (`en_us_common.txt`): US English common words from SCOWL
/// 2020.12.07, sizes 10-50, words and contractions, no names or abbreviations (made
/// by scripts/words/make-en-us-common.py; credit in THIRD-PARTY-NOTICES.md).
const EN_US: &str = include_str!("en_us_common.txt");

fn en_us() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        EN_US
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

/// Common first names (decision 169): the room's own short list, so a name counts as a real word.
const FIRST_NAMES: &str = include_str!("first_names.txt");

/// Whether the guard list is there (it is built in; an empty one keeps the sound path off).
pub fn guard_ready() -> bool {
    !en_us().is_empty()
}

/// Whether one word is an English word the sound path must never take ("murmur", "don't",
/// "Color"): on the guard list or the common list, in any case. A name that is only a name
/// ("Vulcan") is not on it, so the user's word can still replace it.
pub fn is_english(word: &str) -> bool {
    let k = key(word);
    !k.is_empty() && (en_us().contains(k.as_str()) || is_common(word))
}

/// A word as the common list holds it: lower case, straight apostrophe, punctuation trimmed.
fn key(word: &str) -> String {
    word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'))
        .to_lowercase()
        .replace('\u{2019}', "'")
}

/// Whether one word is a common English word ("flow", "Whisper", "the"), in any case. Its plural
/// or `-ed`/`-ing` form counts as common too ("flows", "waited").
pub fn is_common(word: &str) -> bool {
    let k = key(word);
    if k.is_empty() {
        return false;
    }
    let set = common();
    set.contains(k.as_str())
        || ["s", "es", "ed", "ing", "'s"].iter().any(|suffix| {
            k.strip_suffix(suffix)
                .is_some_and(|stem| stem.len() > 1 && set.contains(stem))
        })
}

/// Whether one word is a real word (decision 168): an English word (`is_english`), a number ("15",
/// "3.5", "1,000", "3rd") or a common first name (`first_names.txt`, decision 169). A hyphenated word
/// is real when each part is.
pub fn is_real_word(word: &str) -> bool {
    real_with(word, true)
}

/// `is_real_word`, with or without the first names.
fn real_with(word: &str, names: bool) -> bool {
    let k = key(word);
    // A possessive is its word ("Priya's").
    let k = k
        .strip_suffix("'s")
        .filter(|s| !s.is_empty())
        .unwrap_or(k.as_str());
    let one = |k: &str| real_one(k, names);
    one(k) || (k.contains('-') && k.split('-').all(one))
}

/// One key (lower case, no "'s") that is a real word; a first name counts only with `names`.
fn real_one(k: &str, names: bool) -> bool {
    !k.is_empty() && (is_english(k) || is_number(k) || (names && first_names().contains(k)))
}

/// Whether every word of `text` is English or a number: `all_real` without the first names. The
/// words list's one-time pass (d228) uses it to tell a plain spelling ("16") from a name. Empty
/// text is not.
pub fn all_english_or_number(text: &str) -> bool {
    let mut words = text.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| real_with(w, false))
}

/// "15", "3.5", "1,000", "50%", "9:30", "3rd", "21st": digits with number punctuation, or an
/// ordinal.
fn is_number(k: &str) -> bool {
    let ordinal = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|s| k.strip_suffix(s).filter(|d| all_digits(d)));
    let digits = ordinal.unwrap_or(k);
    let mark = |c: char| c.is_ascii_digit() || matches!(c, ',' | '.' | ':' | '%');
    digits.chars().any(|c| c.is_ascii_digit()) && digits.chars().all(mark)
}

fn all_digits(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_digit())
}

fn first_names() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        FIRST_NAMES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

/// Whether every word of `text` is real (`is_real_word`); an empty text is not. A correction from
/// one real text to another is never learned on its own (decision 168).
pub fn all_real(text: &str) -> bool {
    let mut words = text.split_whitespace().peekable();
    words.peek().is_some() && words.all(is_real_word)
}

/// Whether every word of `text` is common: such a text is never learned on its own (decision 56).
/// An empty text counts as common.
pub fn all_common(text: &str) -> bool {
    text.split_whitespace().all(is_common)
}

/// Whether every word of `text` is an English word (`is_english`: the guard list or the common
/// list). An edit between two such texts ("fifteen" -> "fifty") is a different word, not a
/// mishearing, so it is never learned (vb-hunt-w-H1). A name is not on the list, so a text with
/// one in it can still be learned. An empty text counts as English.
pub fn all_english(text: &str) -> bool {
    text.split_whitespace().all(is_english)
}

/// Whether a correction looks like a mishearing of the same word, not a different word (CoS ruling
/// on VB t10-3 W5-M1): their sound keys (`replace::sound`) differ by at most half the longer key, or
/// their letters by at most 40% of the longer spelling. "Orivage" → "Oriven" and "Tori" →
/// "Tauri" pass; "Sam" → "Jo" and "Tuesday" → "Friday" don't. A short name must sound the same
/// (vb-hunt-w-M1): "Ian" → "Amy" and "Ben" → "Ken" don't pass, nor does "Maria" → "Mario"
/// (vb-wM1-L1).
pub fn close(heard: &str, text: &str) -> bool {
    let within = |a: &str, b: &str, num: usize, den: usize| {
        let longer = a.chars().count().max(b.chars().count()).max(1);
        replace::distance(a, b) * den <= longer * num
    };
    let letters = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (heard_key, text_key) = (replace::sound(heard), replace::sound(text));
    let (heard_letters, text_letters) = (letters(heard), letters(text));
    // vb-hunt-w-M1: a key of two sounds or fewer is a short name ("Ian" an, "Amy" am), and one
    // sound off is another name, not a mishearing. So a short name must sound the same, and a
    // spelling of four letters or fewer must also keep its vowels ("Tim" is not "Tom"). "Jon" ->
    // "John", "Kat" -> "Cat" and "Tori" -> "Tauri" still pass. A longer spelling must end on the
    // same vowel (vb-wM1-L1): "Maria" is not "Mario", but "Sara" is "Sarah".
    if heard_key.chars().count().max(text_key.chars().count()) <= 2 {
        let longer = heard_letters
            .chars()
            .count()
            .max(text_letters.chars().count());
        let (heard_vowels, text_vowels) = (vowels(&heard_letters), vowels(&text_letters));
        return heard_key == text_key
            && if longer > 4 {
                heard_vowels.chars().last() == text_vowels.chars().last()
            } else {
                heard_vowels == text_vowels
            };
    }
    within(&heard_key, &text_key, 1, 2) || within(&heard_letters, &text_letters, 2, 5)
}

/// A spelling's vowels in order, a silent final "e" left out ("Anne" and "Ann" both have "a").
fn vowels(letters: &str) -> String {
    letters
        .strip_suffix('e')
        .unwrap_or(letters)
        .chars()
        .filter(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
        .collect()
}

/// A spelling or heard form tidied for the list: trimmed, inner spaces collapsed. `None` when it is
/// empty, longer than `MAX_CHARS` or `MAX_WORDS`, or has a control character. The reason never
/// quotes the text, so it is safe to log (the list's words never reach a log; decision 56).
pub fn tidy(text: &str) -> Result<String, &'static str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let out = words.join(" ");
    if out.is_empty() {
        return Err("a word can't be empty");
    }
    if out.chars().count() > MAX_CHARS {
        return Err("a word is at most 64 characters");
    }
    if words.len() > MAX_WORDS {
        return Err("a word is at most 4 words long");
    }
    if out.chars().any(char::is_control) {
        return Err("a word can't contain control characters");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_words_are_common_in_any_case_and_form() {
        for w in [
            "the", "Flow", "whisper", "WHISPER", "shit", "flows", "waited", "Monday,", "don’t",
        ] {
            assert!(is_common(w), "{w}");
        }
        for w in [
            "Oriven",
            "Tauri",
            "Tori",
            "Wispr",
            "sherpa-onnx",
            "Vulkan",
            "WisprFlow",
            "",
            "s",
        ] {
            assert!(!is_common(w), "{w}");
        }
        assert!(all_common("Whisper Flow"));
        assert!(!all_common("Wispr Flow"));
    }

    /// vb-hunt-w-H1: ordinary English words are English on the guard list even when not common;
    /// a name or a mishearing of one is not.
    #[test]
    fn ordinary_words_are_english_and_names_are_not() {
        for text in [
            "fifteen",
            "Fifty",
            "effect",
            "affect",
            "dessert",
            "thirteen dollars",
            "the",
        ] {
            assert!(all_english(text), "{text}");
        }
        for text in [
            "Oriven",
            "Orivage",
            "Tauri",
            "Torai",
            "fifteen Oriven",
            "Vulkan",
        ] {
            assert!(!all_english(text), "{text}");
        }
    }

    /// CoS ruling on VB t10-3 W5-M1: only a fix that sounds or spells close is a mishearing.
    #[test]
    fn only_close_fixes_are_mishearings() {
        for (heard, text) in [
            ("Orivage", "Oriven"),
            ("Orivich", "Oriven"),
            ("Or Ivvik", "Oriven"),
            ("Tori", "Tauri"),
            ("Torai", "Tauri"),
            ("Sherpa on X", "sherpa-onnx"),
            ("Volcan", "Vulkan"),
        ] {
            assert!(close(heard, text), "{heard} -> {text}");
        }
        for (heard, text) in [
            ("Sam", "Jo"),
            ("Tuesday", "Friday"),
            ("Greg", "Priya"),
            ("python", "javascript"),
            ("four", "nine"),
        ] {
            assert!(!close(heard, text), "{heard} -> {text}");
        }
    }

    /// Decision 168: English words, numbers and common first names are real words; a user's term or
    /// a mishearing is not.
    #[test]
    fn real_words_include_numbers_and_first_names() {
        for w in [
            "fifteen", "Fifty,", "effect", "affect", "the", "don't", "15", "3.5", "1,000", "3rd",
            "21st", "Ian", "Amy", "Tim", "Tom", "TORI", "Priya's",
        ] {
            assert!(is_real_word(w), "{w}");
        }
        assert!(is_real_word("well-known"));
        for w in [
            "Tauri",
            "Oriven",
            "Orivage",
            "sherpa-onnx",
            "Vulkan",
            "Torai",
            "",
            "-",
            "3x9q",
        ] {
            assert!(!is_real_word(w), "{w}");
        }
        assert!(all_real("fifteen chairs"));
        assert!(all_real("Tim"));
        assert!(!all_real("Tauri app"));
        assert!(!all_real("   "));
    }

    /// Decision 169: the names list is the room's own, short, lower case, each name once.
    #[test]
    fn the_first_names_list_is_short_and_clean() {
        let names: Vec<&str> = FIRST_NAMES
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert!((100..1000).contains(&names.len()), "{}", names.len());
        let mut seen = HashSet::new();
        for n in &names {
            assert_eq!(*n, n.trim().to_lowercase(), "{n}");
            assert!(n.chars().all(|c| c.is_ascii_lowercase()), "{n}");
            assert!(seen.insert(*n), "{n} twice");
        }
        for n in ["ian", "amy", "tim", "tom", "tori"] {
            assert!(seen.contains(n), "{n}");
        }
        // The user's own terms are never on it.
        for n in ["tauri", "oriven", "vulkan"] {
            assert!(!seen.contains(n), "{n}");
        }
    }

    /// vb-hunt-w-M1: a short name's sound key is two consonants or fewer, so one sound of
    /// difference was within half of it, and the 40% letter rule passed three-letter swaps: one
    /// person's name was learned as another's. A short name is a mishearing only when it sounds
    /// the same; a short spelling also keeps its vowels. Spelling slips of one name still pass.
    #[test]
    fn short_name_swaps_are_not_mishearings() {
        for (heard, text) in [
            ("Ian", "Amy"),
            ("Ben", "Ken"),
            ("Bob", "Rob"),
            ("Jon", "Ron"),
            ("Tim", "Tom"),
            ("Sarah", "Susan"),
        ] {
            assert!(!close(heard, text), "{heard} -> {text} is another name");
        }
        for (heard, text) in [
            ("Jon", "John"),
            ("Kat", "Cat"),
            ("Sara", "Sarah"),
            ("Ann", "Anne"),
            ("Tori", "Tauri"),
            ("Torai", "Tauri"),
        ] {
            assert!(close(heard, text), "{heard} -> {text} is the same name");
        }
    }

    /// vb-wM1-L1: a name of five letters or more with a short sound key still passed when only
    /// its last vowel changed, so one person's name was learned as another's ("Maria" -> "Mario").
    /// Such a name must also end on the same vowel; spelling slips of one name still pass.
    #[test]
    fn longer_names_with_a_short_key_keep_their_last_vowel() {
        for (heard, text) in [
            ("Maria", "Mario"),
            ("Julia", "Julio"),
            ("Paula", "Paulo"),
            ("Ella", "Ellie"),
        ] {
            assert!(!close(heard, text), "{heard} -> {text} is another name");
        }
        for (heard, text) in [
            ("Sara", "Sarah"),
            ("Tori", "Tauri"),
            ("Torai", "Tauri"),
            ("Ann", "Anne"),
        ] {
            assert!(close(heard, text), "{heard} -> {text} is the same name");
        }
    }

    #[test]
    fn tidy_trims_and_refuses_without_quoting() {
        assert_eq!(tidy("  Wispr   Flow "), Ok("Wispr Flow".to_string()));
        assert!(tidy("   ").is_err());
        assert!(tidy(&"k".repeat(MAX_CHARS + 1)).is_err());
        assert!(tidy("one two three four five").is_err());
        let why = tidy("bad\u{7}word").unwrap_err();
        assert!(!why.contains("bad"), "{why}");
    }
}
