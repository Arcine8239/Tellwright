//! The replacement layer (t10 W2, decisions 56 and 57): fixes the recognizer's spelling of the
//! user's words before the light edit, deterministically.
//!
//! 1. Exact: a word's live heard form ("Tori", "Sherpa on X"), matched on whole words, gives the
//!    stored spelling. Longest phrase first. A span that already is a list word's spelling, in any
//!    case, is left alone ("cut me some slack" stays with Slack in the list; VB t10-3 M1).
//! 2. By sound, only when `Lexicon::by_sound` is on (off by default: CoS ruling on VB t10-3 M1) and
//!    the English guard list is there (`super::is_english`: SCOWL's US English words, sizes 10-50,
//!    plus the common list): 1 to 3 words that sound like a spelling
//!    (`sound`) and are spelled close to it (`MAX_DISTANCE`), for spellings of
//!    `MIN_FUZZY_LETTERS` letters or more.
//!
//! The guards, for zero wrong replacements (gate T3): a phrase never spans punctuation; the sound
//! path never takes a span that starts or ends with an English word, holds a digit, or is shorter than
//! `MIN_FUZZY_LETTERS` (so a short heard form like "Tori" changes only on an exact match); a spelling
//! made only of common words ("Whisper Flow") changes only through its heard forms; and when two
//! words could claim the same span, it is left as it was.
//!
//! `sound` and `distance` are our own (CoS ruling, t10 W2): the plan named rphonetic's Double
//! Metaphone, but that crate would be a new download, and the gate is zero wrong replacements, which
//! the guards above carry more than the key does.

use super::{all_common, guard_ready, is_english};

/// One word of the list as the layer sees it: its spelling and its heard forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub text: String,
    pub heard: Vec<String>,
}

/// The list as the layer uses it: the active words, and whether the sound path is on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lexicon {
    pub entries: Vec<Entry>,
    /// The sound path (step 2). Off by default (CoS ruling on VB t10-3 M1).
    pub by_sound: bool,
    /// Active words that only boost the recogniser (kind hotword): never replaced or replacing, only
    /// counted as used when said (VB's w-M3).
    pub seen: Vec<Entry>,
}

/// The text after replacement, and the words used (each once), to count their use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replaced {
    pub text: String,
    pub used: Vec<i64>,
}

/// The fewest letters a span or spelling needs for the sound path.
pub const MIN_FUZZY_LETTERS: usize = 6;
/// The most edits per letter the sound path allows (edit distance over the longer length).
pub const MAX_DISTANCE: f64 = 0.25;
/// The most words the sound path joins into one span ("sherpa onnx", "Or Ivvik").
pub const MAX_FUZZY_WORDS: usize = 3;

/// One whitespace-separated token: its bytes in the text, and the core's bytes inside it (the
/// word without punctuation around it, nor a trailing "'s").
#[derive(Debug, Clone, Copy)]
struct Token {
    start: usize,
    end: usize,
    core_start: usize,
    core_end: usize,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut start = None;
    let push = |s: usize, e: usize, out: &mut Vec<Token>| {
        let word = &text[s..e];
        let lead = word.len()
            - word
                .trim_start_matches(|c: char| !c.is_alphanumeric())
                .len();
        let mut core_end = s + word.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
        let core = &text[s + lead..core_end.max(s + lead)];
        for suffix in ["'s", "\u{2019}s", "'S", "\u{2019}S"] {
            if core.len() > suffix.len() && core.ends_with(suffix) {
                core_end -= suffix.len();
                break;
            }
        }
        out.push(Token {
            start: s,
            end: e,
            core_start: s + lead,
            core_end: core_end.max(s + lead),
        });
    };
    for (i, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                push(s, i, &mut out);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        push(s, text.len(), &mut out);
    }
    out
}

fn core<'a>(text: &'a str, t: &Token) -> &'a str {
    &text[t.core_start..t.core_end]
}

fn key(word: &str) -> String {
    word.to_lowercase().replace('\u{2019}', "'")
}

/// The letters and digits of a phrase, lower case ("Sherpa-onnx" gives "sherpaonnx").
fn letters(phrase: &str) -> String {
    phrase
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether tokens `i..j` form one phrase: no punctuation between them (only around the whole).
fn joined(tokens: &[Token], i: usize, j: usize) -> bool {
    (i..j).all(|k| {
        let t = tokens[k];
        let inner_end = k + 1 == j || t.core_end == t.end;
        let inner_start = k == i || t.core_start == t.start;
        inner_end && inner_start && t.core_start < t.core_end
    })
}

/// A rough English sound key: consonant sounds, voicing merged (b/p, d/t, g/k, v/f, z/s), vowels
/// dropped after the first letter, repeats collapsed. "Vulkan", "Vulcan" and "Volcan" share one.
pub fn sound(word: &str) -> String {
    let s: Vec<char> = letters(word).chars().collect();
    let at = |i: usize| s.get(i).copied().unwrap_or(' ');
    let soft = |c: char| matches!(c, 'e' | 'i' | 'y');
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let (c, next) = (s[i], at(i + 1));
        // How many letters after this one the code also covers ("ph", "sh", "th").
        let mut covers = 0;
        let raw: String;
        let code: &str = match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' if i == 0 => "a",
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h' | 'w' => "",
            'p' if next == 'h' => {
                covers = 1;
                "f"
            }
            'b' | 'p' => "p",
            'c' if next == 'h' => {
                covers = 1;
                "x"
            }
            'c' if soft(next) => "s",
            'c' | 'k' | 'q' => "k",
            'd' if next == 'g' && soft(at(i + 2)) => {
                covers = 1;
                "j"
            }
            't' if next == 'h' => {
                covers = 1;
                "0"
            }
            't' if next == 'i' && matches!(at(i + 2), 'a' | 'o') => "x",
            'd' | 't' => "t",
            'f' | 'v' => "f",
            'g' if next == 'h' => {
                covers = 1;
                ""
            }
            'g' if soft(next) => "j",
            'g' => "k",
            's' if next == 'h' => {
                covers = 1;
                "x"
            }
            's' | 'z' => "s",
            'x' if i == 0 => "s",
            'x' => "ks",
            // j, l, m, n, r, digits and letters outside English stand for themselves.
            _ => {
                raw = c.to_string();
                &raw
            }
        };
        for ch in code.chars() {
            if !out.ends_with(ch) {
                out.push(ch);
            }
        }
        i += 1 + covers;
    }
    out
}

/// The edit distance between two strings, in characters.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// A chosen replacement: tokens `i..j` become `entry`'s spelling.
#[derive(Debug, Clone, Copy)]
struct Hit {
    i: usize,
    j: usize,
    entry: usize,
}

/// Replaces the list's words in `text` (see the module notes). Text outside a replaced span is kept
/// byte for byte; the punctuation around a span stays.
pub fn replace(text: &str, lexicon: &Lexicon) -> Replaced {
    let entries = &lexicon.entries;
    let toks = tokens(text);
    let mut taken = vec![false; toks.len()];
    let mut hits: Vec<Hit> = Vec::new();

    // 1. Exact phrases: each heard form replaces; each spelling only claims its span, which then
    // stays as it was (no case-only change).
    let mut phrases: Vec<(Vec<String>, usize, bool)> = Vec::new();
    for (e, entry) in entries.iter().enumerate() {
        let heard = entry.heard.iter().map(|h| (h, false));
        for (p, spelling) in heard.chain([(&entry.text, true)]) {
            let words: Vec<String> = p.split_whitespace().map(key).collect();
            if !words.is_empty() {
                phrases.push((words, e, spelling));
            }
        }
    }
    let longest = phrases.iter().map(|(w, _, _)| w.len()).max().unwrap_or(0);
    let mut i = 0;
    while i < toks.len() {
        let mut found = None;
        for n in (1..=longest.min(toks.len() - i)).rev() {
            if !joined(&toks, i, i + n) {
                continue;
            }
            let span: Vec<String> = (i..i + n).map(|k| key(core(text, &toks[k]))).collect();
            let claims: Vec<(usize, bool)> = phrases
                .iter()
                .filter(|(w, _, _)| *w == span)
                .map(|(_, e, spelling)| (*e, *spelling))
                .collect();
            let mut owners: Vec<usize> = claims.iter().map(|(e, _)| *e).collect();
            owners.dedup();
            let a_spelling = claims.iter().any(|(_, spelling)| *spelling);
            match owners.as_slice() {
                [] => continue,
                [e] if !a_spelling => found = Some((n, Some(*e))),
                // A list word's own spelling, or two words claiming this phrase: it stays.
                _ => found = Some((n, None)),
            }
            break;
        }
        match found {
            Some((n, entry)) => {
                if let Some(entry) = entry {
                    hits.push(Hit { i, j: i + n, entry });
                }
                taken[i..i + n].fill(true);
                i += n;
            }
            None => i += 1,
        }
    }

    // 2. By sound, on what the exact pass left, when it is on.
    let mut fuzzy: Vec<(f64, usize, Hit)> = Vec::new();
    // Only with the English guard list there: without it, no span is known not to be a word.
    let sound_path = lexicon.by_sound && guard_ready();
    for i in (0..toks.len()).filter(|_| sound_path) {
        for n in 1..=MAX_FUZZY_WORDS.min(toks.len() - i) {
            let j = i + n;
            if taken[i..j].iter().any(|t| *t) || !joined(&toks, i, j) {
                continue;
            }
            let (first, last) = (core(text, &toks[i]), core(text, &toks[j - 1]));
            let span: String = (i..j).map(|k| core(text, &toks[k])).collect();
            let span = letters(&span);
            if is_english(first)
                || is_english(last)
                || span.chars().count() < MIN_FUZZY_LETTERS
                || span.chars().any(|c| c.is_ascii_digit())
            {
                continue;
            }
            let span_sound = sound(&span);
            let mut claims: Vec<(f64, usize)> = Vec::new();
            for (e, entry) in entries.iter().enumerate() {
                let target = letters(&entry.text);
                if all_common(&entry.text) || target.chars().count() < MIN_FUZZY_LETTERS {
                    continue;
                }
                let longer = span.chars().count().max(target.chars().count());
                let ratio = distance(&span, &target) as f64 / longer as f64;
                if ratio <= MAX_DISTANCE && sound(&target) == span_sound {
                    claims.push((ratio, e));
                }
            }
            // Two words could claim this span: it stays as it was.
            if let [(ratio, e)] = claims.as_slice() {
                fuzzy.push((*ratio, n, Hit { i, j, entry: *e }));
            }
        }
    }
    // The closest spans first, then the longer ones; an overlapping span loses.
    fuzzy.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(b.1.cmp(&a.1))
            .then(a.2.i.cmp(&b.2.i))
    });
    for (_, _, hit) in fuzzy {
        if !taken[hit.i..hit.j].iter().any(|t| *t) {
            taken[hit.i..hit.j].fill(true);
            hits.push(hit);
        }
    }

    hits.sort_by_key(|h| h.i);
    let mut out = String::with_capacity(text.len());
    let mut kept = 0;
    let mut used: Vec<i64> = Vec::new();
    for h in &hits {
        let entry = &entries[h.entry];
        let (a, b) = (toks[h.i].core_start, toks[h.j - 1].core_end);
        out.push_str(&text[kept..a]);
        out.push_str(&entry.text);
        kept = b;
        if !used.contains(&entry.id) {
            used.push(entry.id);
        }
    }
    out.push_str(&text[kept..]);
    // VB's w-M3: a list word said and spelled right is used too (in any case, as one phrase), and
    // so is a hotword-only word (`seen`), so neither fades at 90 days. Only counted: nothing
    // changes.
    let out_toks = tokens(&out);
    let said: Vec<String> = out_toks.iter().map(|t| key(core(&out, t))).collect();
    for entry in lexicon.entries.iter().chain(&lexicon.seen) {
        let words: Vec<String> = entry.text.split_whitespace().map(key).collect();
        let n = words.len();
        if n == 0 || used.contains(&entry.id) || n > said.len() {
            continue;
        }
        let at = |i: usize| said[i..i + n] == words[..] && joined(&out_toks, i, i + n);
        if (0..=said.len() - n).any(at) {
            used.push(entry.id);
        }
    }
    Replaced { text: out, used }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, text: &str, heard: &[&str]) -> Entry {
        Entry {
            id,
            text: text.to_string(),
            heard: heard.iter().map(|h| h.to_string()).collect(),
        }
    }

    /// Decision 57's real mishearings, learned as heard forms.
    fn learned() -> Vec<Entry> {
        vec![
            entry(1, "Tauri", &["Tori", "Torai"]),
            entry(2, "sherpa-onnx", &["Sherpa on X"]),
            entry(3, "Oriven", &["Orivage", "Orivich", "Or Ivvik"]),
            entry(4, "Vulkan", &[]),
        ]
    }

    fn lexicon(entries: &[Entry], by_sound: bool) -> Lexicon {
        Lexicon {
            entries: entries.to_vec(),
            by_sound,
            seen: Vec::new(),
        }
    }

    /// VB's w-M3: a list word said and spelled right counts as used, so it doesn't fade at 90 days,
    /// and so does a hotword-only word (`seen`), which never replaces nor is replaced, by sound
    /// either.
    #[test]
    fn words_said_right_count_as_used() {
        let e = learned();
        let r = replace("Ship the Tauri build, ask ORIVEN.", &lexicon(&e, false));
        assert_eq!(r.text, "Ship the Tauri build, ask ORIVEN.");
        assert_eq!(r.used, vec![1, 3]);
        let lex = Lexicon {
            entries: e,
            by_sound: true,
            seen: vec![
                entry(90, "Diarization", &[]),
                entry(100, "Whisper Flow", &[]),
            ],
        };
        let r = replace(
            "Tori runs diarization; the Diarisation step, then whisper flow.",
            &lex,
        );
        assert_eq!(
            r.text,
            "Tauri runs diarization; the Diarisation step, then whisper flow."
        );
        assert_eq!(r.used, vec![1, 90, 100]);
        // Not said: not used.
        assert_eq!(replace("nothing here", &lex).used, Vec::<i64>::new());
    }

    /// As the app runs tonight: exact heard forms only.
    fn fixed(text: &str, entries: &[Entry]) -> String {
        replace(text, &lexicon(entries, false)).text
    }

    /// With the sound path on (off by default).
    fn by_sound(text: &str, entries: &[Entry]) -> String {
        replace(text, &lexicon(entries, true)).text
    }

    #[test]
    fn heard_forms_give_the_stored_spelling() {
        let e = learned();
        assert_eq!(
            fixed("I built it with Tori and Sherpa on X.", &e),
            "I built it with Tauri and sherpa-onnx."
        );
        assert_eq!(
            fixed("Orivage said hi, Or Ivvik too, and orivich (again).", &e),
            "Oriven said hi, Oriven too, and Oriven (again)."
        );
        // Punctuation around the span stays; a possessive keeps its 's; spacing stays.
        assert_eq!(fixed("(Torai's)  build,", &e), "(Tauri's)  build,");
        // The spelling in another case is no heard form: it stays (VB t10-3 M1).
        assert_eq!(fixed("ask oriven", &e), "ask oriven");
        let r = replace("Tori, Torai and Orivage", &lexicon(&e, false));
        assert_eq!(r.used, vec![1, 3]);
    }

    #[test]
    fn the_sound_path_is_off_by_default() {
        let e = learned();
        assert!(!Lexicon::default().by_sound);
        assert_eq!(fixed("the Vulcan backend", &e), "the Vulcan backend");
        // Turned on, close spellings that sound alike are fixed.
        assert_eq!(by_sound("the Vulcan backend", &e), "the Vulkan backend");
        assert_eq!(
            by_sound("we use sherpa onnx here", &e),
            "we use sherpa-onnx here"
        );
        assert_eq!(sound("Vulkan"), sound("Volcan"));
    }

    /// Gate T3 (VB t10-3 M1): app names that are English words, and words that sound like a list
    /// word, stay as said.
    #[test]
    fn app_names_and_sound_alikes_stay_as_said() {
        let e = vec![
            entry(1, "Slack", &[]),
            entry(2, "Notion", &[]),
            entry(3, "Linear", &[]),
            entry(4, "Signal", &[]),
            entry(5, "Outlook", &[]),
            entry(6, "Teams", &[]),
            entry(7, "Taylor", &[]),
            entry(8, "Stewart", &[]),
        ];
        for text in [
            "cut me some slack",
            "a notion of fairness",
            "a linear model",
            "signal the waiter",
            "the outlook is good",
            "the teams met",
            "a nation of readers",
            "the tailor came",
            "the steward waved",
            "Slack and Notion are open",
        ] {
            assert_eq!(fixed(text, &e), text, "{text}");
        }
    }

    /// Gate T3: nothing that isn't the user's word changes.
    #[test]
    fn ordinary_words_are_never_replaced() {
        let e = learned();
        for text in [
            "Tory voters stayed home",
            // Common words alone, or a phrase across punctuation.
            "even, that's a lot of work",
            "I whisper so the flow isn't broken",
            "Sherpa, on X, said hello",
            "we went to the volcano on Friday",
            "the 2 vulcans",
            "Vulcanised rubber",
        ] {
            assert_eq!(fixed(text, &e), text, "{text}");
            assert_eq!(by_sound(text, &e), text, "{text} (by sound)");
        }
        // Without its heard forms, "Tori" stays: Tauri is too short to match by sound.
        let bare = vec![entry(1, "Tauri", &["Torai"])];
        assert_eq!(by_sound("Tori is here", &bare), "Tori is here");
    }

    #[test]
    fn a_spelling_of_common_words_changes_only_through_its_heard_forms() {
        // The user's choice decides (decision 57); seed neither. With no heard form, nothing moves.
        let bare = vec![entry(9, "Wispr Flow", &[])];
        for text in ["I use Whisper Flow daily", "whisper", "flow"] {
            assert_eq!(fixed(text, &bare), text, "{text}");
        }
        let taught = vec![entry(9, "Wispr Flow", &["Whisper Flow"])];
        assert_eq!(
            fixed("I use whisper flow daily", &taught),
            "I use Wispr Flow daily"
        );
        let other = vec![entry(10, "Whisper Flow", &["WisprFlow", "Wispr Flow"])];
        assert_eq!(
            fixed("I use WisprFlow, not Wispr Flow", &other),
            "I use Whisper Flow, not Whisper Flow"
        );
        // A spelling of common words alone is not matched in another case either.
        assert_eq!(fixed("the whisper flow", &other), "the whisper flow");
    }

    /// Saying "Whisper Flow" writes those words, not the other app's name: nothing built in ever
    /// turns it into "Wispr Flow" or "WisprFlow"; only an entry the user adds can.
    #[test]
    fn whisper_flow_stays_as_spoken() {
        for text in [
            "I use Whisper Flow daily",
            "whisper flow",
            "Whisper Flow, WisprFlow and Wispr Flow",
        ] {
            assert_eq!(fixed(text, &[]), text, "{text}");
            assert_eq!(fixed(text, &learned()), text, "{text}");
        }
        for e in learned() {
            let all = format!("{} {}", e.text, e.heard.join(" ")).to_lowercase();
            assert!(!all.contains("wispr"), "{all}");
        }
    }

    #[test]
    fn two_words_claiming_one_span_leave_it_alone() {
        let e = vec![entry(1, "Marlen", &[]), entry(2, "Marlin", &[])];
        assert_eq!(by_sound("ask Marlyn today", &e), "ask Marlyn today");
        let e = vec![entry(1, "Tauri", &["Torai"]), entry(2, "Torai", &[])];
        assert_eq!(fixed("Torai again", &e), "Torai again");
    }

    #[test]
    fn edit_distance_and_sound_keys() {
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(sound("sherpaonx"), sound("sherpa-onnx"));
        assert_ne!(sound("Tauri"), sound("Oriven"));
    }

    /// The guard list (SCOWL, US English, sizes 10-50): an English word that isn't on the short
    /// common list is never taken by sound ("murmur" stays, though "Murmer" sounds the same), while
    /// a mishearing that is no word still is.
    #[test]
    fn the_sound_path_never_takes_an_english_word() {
        assert!(super::super::guard_ready());
        let e = vec![entry(1, "Murmer", &[])];
        assert!(
            !super::super::is_common("murmur"),
            "only the guard list has it"
        );
        assert!(super::super::is_english("murmur"));
        assert_eq!(by_sound("a soft murmur", &e), "a soft murmur");
        assert_eq!(by_sound("the murmor started", &e), "the Murmer started");
    }

    /// What the guard list holds: US spellings, inflections and contractions; not British-only
    /// spellings, nor a name that is only a name.
    #[test]
    fn the_guard_list_is_us_english_words_without_names() {
        use super::super::is_english;
        for w in ["color", "running", "don't", "Murmur", "the"] {
            assert!(is_english(w), "{w}");
        }
        for w in ["colour", "Vulcan", "Oriven", "Tauri", "onnx", ""] {
            assert!(!is_english(w), "{w}");
        }
        let words = include_str!("en_us_common.txt")
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count();
        assert!((75_000..90_000).contains(&words), "{words} words");
    }
}
