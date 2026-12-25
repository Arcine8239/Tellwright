//! The draft card's safety net, with no model (decisions 29 and 30).
//! `check_meaning` finds numbers, names and negations the transcript has and the draft lost;
//! `tidy` is "Use my words instead": the transcript with fillers and repeats removed.

mod spoken;

/// What kind of thing went missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingKind {
    /// A number, time or date number ("6", "9:15", "2,100").
    Number,
    /// A capitalised word that doesn't start a sentence (a name, a month, a weekday).
    Name,
    /// A negation (not, n't, never, no, without, and the rest of `NEGATIONS`), found by count.
    Negation,
}

/// One thing the transcript had that the draft doesn't, as the user said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub kind: MissingKind,
    pub text: String,
}

/// Number words checked as numbers ("four" is kept by "four" or "4"). `spoken` reads them, with the
/// words around them, as one value ("twenty five" is kept by "25").
const NUMBER_WORDS: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
/// Words before "one" that make it a pronoun ("the one", "no one", "any one"), not a count.
const ONE_AS_PRONOUN: [&str; 10] = [
    "the", "this", "that", "which", "no", "any", "every", "each", "some", "another",
];
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// Whether this word (lower-cased, no punctuation) is a discourse marker the light edit is told to
/// delete ("so", "like", "okay", "actually no"...): the correction words and ramble words, and a few
/// more. The head guard does not count them as the words that must stay.
pub(crate) fn is_discourse_marker(word: &str) -> bool {
    CORRECTION_WORDS.contains(&word)
        || RAMBLE_WORDS.contains(&word)
        || matches!(
            word,
            "so" | "like"
                | "okay"
                | "ok"
                | "well"
                | "yeah"
                | "right"
                | "alright"
                | "basically"
                | "anyway"
                | "actually"
                | "oh"
                | "ugh"
                | "hey"
                | "never"
                | "mind"
                | "nevermind"
                | "whatever"
        )
}

/// Whether this word (lower-cased, no punctuation) is a number, spoken or written ("seven", "forty",
/// "hundred", "2026"): a light edit may rewrite those ("twenty five" to "25"), so they are never
/// taken for words that were dropped.
pub(crate) fn is_numberlike(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit())
        || NUMBER_WORDS.contains(&word)
        || TENS.contains(&word)
        || matches!(
            word,
            "hundred" | "thousand" | "million" | "billion" | "first" | "second" | "third"
        )
}

/// What the transcript has that the draft lost: each number, name and negation, once, in the
/// transcript's order. Empty when nothing is missing.
pub fn check_meaning(dictation: &str, draft: &str) -> Vec<Missing> {
    let said = words(dictation);
    let wrote = words(draft);
    let wrote_lower: Vec<String> = wrote.iter().map(|w| core(w).to_lowercase()).collect();
    // A number the draft wrote in words counts as its digits too ("four" keeps a spoken "4").
    let written = spoken::Written::of(&spoken::line_words(draft));
    // What a self-correction takes back, and its cue, is not a loss (t6-25, live L9).
    let taken_back = taken_back(&said);
    // A correction cue's own words are never listed as dropped (t6-28).
    let cue_words = cue_words(&said, &cue_keys(&said));
    // The numbers said in words; a taken back word is left as a break between them.
    let heard: Vec<String> = spoken::line_words(dictation)
        .into_iter()
        .zip(&taken_back)
        .map(|(w, &back)| if back { ",".to_string() } else { w })
        .collect();
    let numbers = spoken::spoken(&heard);
    let mut missing: Vec<Missing> = Vec::new();
    let add = |kind: MissingKind, text: &str, missing: &mut Vec<Missing>| {
        if !missing
            .iter()
            .any(|m| m.kind == kind && m.text.eq_ignore_ascii_case(text))
        {
            missing.push(Missing {
                kind,
                text: text.to_string(),
            });
        }
    };

    for (i, w) in said.iter().enumerate() {
        if taken_back[i] {
            continue;
        }
        let c = core(w);
        let lower = c.to_lowercase();
        // Numbers: every digit run, and every number said in words.
        for run in digit_runs(w) {
            if !written.holds_figure(&run, &heard, i) {
                add(MissingKind::Number, c, &mut missing);
            }
        }
        for number in numbers.iter().filter(|n| n.first == i) {
            let prev = if i > 0 {
                core(&said[i - 1]).to_lowercase()
            } else {
                String::new()
            };
            let next = said
                .get(i + 1)
                .map(|x| core(x).to_lowercase())
                .unwrap_or_default();
            // "the one we share", "no one", "one of them": a pronoun, not a count.
            let pronoun = number.last == i
                && lower == "one"
                && (ONE_AS_PRONOUN.contains(&prev.as_str()) || next == "of");
            if !pronoun && !written.holds(number) && !written.holds_with_unit(number, &heard) {
                let words: Vec<&str> = said[i..=number.last].iter().map(|w| core(w)).collect();
                add(MissingKind::Number, &words.join(" "), &mut missing);
            }
        }
        // Names: capitalised, not starting a sentence, not "I".
        let starts_sentence = i == 0 || may_end_sentence(&said[i - 1]);
        let name = c.trim_end_matches("'s").trim_end_matches("\u{2019}s");
        let capital = name.chars().next().is_some_and(char::is_uppercase);
        // A capitalised number word ("No, wait, Four PM") is a number, checked above.
        let number = is_number_word(&name.to_lowercase());
        // Nor is a capitalised cue word ("three PM No wait") a name.
        if capital
            && !starts_sentence
            && !is_i(name)
            && !number
            && !cue_words[i]
            && !is_cue_word(&negation_key(name))
            && !name.chars().any(|ch| ch.is_ascii_digit())
        {
            let lname = name.to_lowercase();
            if !wrote_lower
                .iter()
                .any(|x| x.trim_end_matches("'s").trim_end_matches("\u{2019}s") == lname)
            {
                add(MissingKind::Name, name, &mut missing);
            }
        }
    }

    // Negations (decision 49): counted, not matched word for word, so a reworded negation ("excluding
    // the vanity" for "not the vanity") keeps the meaning. One is missing only when the draft has fewer
    // than the transcript, so a dropped "not" can't hide behind a "without" the transcript also had.
    // A negation a self-correction took back, or the cue's own "no", isn't counted; every other one
    // is, so a dropped "not" still flags. Nor is a cue's "no" set off by punctuation or a capital
    // (t6-28: "three PM No wait, four PM").
    let in_said: Vec<&String> = said
        .iter()
        .enumerate()
        .filter(|&(i, w)| !taken_back[i] && !cue_words[i] && is_negation(w))
        .map(|(_, w)| w)
        .collect();
    let in_draft: Vec<String> = wrote
        .iter()
        .filter(|w| is_negation(w))
        .map(|w| negation_key(w))
        .collect();
    if in_said.len() > in_draft.len() {
        // Name the first one the draft has no word for at all; else the first beyond the draft's count.
        let lost = in_said
            .iter()
            .find(|w| !in_draft.contains(&negation_key(w)))
            .unwrap_or(&in_said[in_draft.len()]);
        add(MissingKind::Negation, core(lost), &mut missing);
    }
    missing
}

/// Self-correction cues (the light prompt's "actually no", "I mean", "scratch that", "wait", and
/// decision 42's "make that"), each with whether it must also end its own clause. Every cue counts
/// only when punctuation sets it off from what came before (CoS ruling on VB t6-25 M1: a missed loss
/// is worse than a false alarm): "I actually no longer work there", "don't scratch that table" and
/// "Hi Sam, sorry for the delay" take nothing back. Those that are also everyday words must end
/// their own clause, with the correction after them: "three pm, no wait, four pm", "sorry, five".
const CUES: [(&[&str], bool); 10] = [
    (&["no", "wait"], true),
    (&["wait", "no"], true),
    (&["actually", "no"], true),
    (&["no", "actually"], true),
    (&["scratch", "that"], false),
    (&["or", "rather"], false),
    (&["i", "mean"], false),
    (&["make", "that"], false),
    (&["wait"], true),
    (&["sorry"], true),
];
/// How far back a self-correction takes words: to the clause start, at most this many words ("at
/// three pm, no wait" takes back "meet at three pm"), and never past a sentence end.
const TAKEN_BACK_WORDS: usize = 4;

/// For each word of the transcript, whether a self-correction took it back: each cue's own words,
/// and the words just before it, back to the clause start or `TAKEN_BACK_WORDS`. Those the draft
/// rightly drops ("three pm, no wait, four pm" becomes "4 PM"), so they aren't checked.
fn taken_back(said: &[String]) -> Vec<bool> {
    let lower = cue_keys(said);
    let mut back = vec![false; said.len()];
    let mut i = 1;
    while i < said.len() {
        let Some(n) = cue_at(said, &lower, i) else {
            i += 1;
            continue;
        };
        back[reach_back(said, i)..i + n].fill(true);
        i += n;
    }
    // Decision 64's closed-class cues (t6-29): punctuated or not, and also opening the next
    // sentence, a cue between two values of the same closed class (a number or time, a day) takes
    // back the nearest such value before it, within `TAKEN_BACK_WORDS` words. "three pm No wait Four
    // p.m." takes back "three pm"; "there's no wait at the clinic" takes back nothing.
    for i in 1..said.len() {
        for words in CLOSED_CUES {
            let n = words.len();
            if i + n >= said.len() || !words.iter().enumerate().all(|(k, c)| lower[i + k] == *c) {
                continue;
            }
            let Some(kind) = closed_class(said, &lower, i + n) else {
                continue;
            };
            let mut from = None;
            for (taken, j) in (0..i).rev().enumerate() {
                // A sentence end right before the cue is allowed (the cue opens the next sentence).
                if taken == TAKEN_BACK_WORDS || (j + 1 < i && ends_sentence(&said[j])) {
                    break;
                }
                if closed_class(said, &lower, j) == Some(kind) {
                    from = Some(j);
                    break;
                }
                // Only a unit may stand between the old value and the cue ("three pm no wait"):
                // "Gate 3 has no wait, 4 has a long one" takes nothing back (VB t6-29 M1).
                if !UNITS.contains(&lower[j].as_str()) {
                    break;
                }
            }
            let Some(mut from) = from else { continue };
            // With the rest of its value ("three thirty").
            while from > 0
                && !ends_clause(&said[from - 1])
                && closed_class(said, &lower, from - 1) == Some(kind)
            {
                from -= 1;
            }
            back[from..i + n].fill(true);
        }
    }
    back
}

/// Decision 64's correction cues, which count without punctuation, but only between two values of
/// the same closed class (`closed_class`).
const CLOSED_CUES: [&[&str]; 4] = [
    &["no", "wait"],
    &["actually", "no"],
    &["i", "mean"],
    &["scratch", "that"],
];

/// Words that may follow a value before a closed-class cue: units of time, money and amount, as
/// the cue rules compare them (lower case, outer punctuation trimmed: "p.m." is "p.m").
const UNITS: [&str; 30] = [
    "am", "pm", "a.m", "p.m", "o'clock", "oclock", "minute", "minutes", "min", "mins", "hour",
    "hours", "hr", "hrs", "day", "days", "week", "weeks", "month", "months", "year", "years",
    "percent", "dollars", "bucks", "euros", "pounds", "rupees", "k", "th",
];

/// A closed-class value (decision 64): a number or time, or a day. Names are open class.
fn closed_class(said: &[String], lower: &[String], j: usize) -> Option<Value> {
    value_of(said, lower, j).filter(|v| *v != Value::Name)
}

/// The words as the cue rules compare them: lower case, straight apostrophe, punctuation trimmed.
fn cue_keys(said: &[String]) -> Vec<String> {
    said.iter().map(|w| negation_key(w)).collect()
}

/// Abbreviations whose dot ends no sentence for the cue rules ("three p.m. No wait Four p.m.";
/// t6-29). A title never ends one; the others may, so for the name check a capitalised word after
/// them starts a sentence ("at 5 p.m. Then we eat": "Then" is no name; VB t6-29 L1).
const TITLES: [&str; 4] = ["mr.", "mrs.", "ms.", "dr."];
const ABBREVIATIONS: [&str; 7] = ["a.m.", "p.m.", "e.g.", "i.e.", "etc.", "vs.", "st."];

/// The word, lower case, without leading punctuation ("(e.g." gives "e.g.").
fn abbreviation_key(word: &str) -> String {
    word.trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

pub(crate) fn ends_sentence(word: &str) -> bool {
    let key = abbreviation_key(word);
    word.ends_with(['.', '?', '!'])
        && !TITLES.contains(&key.as_str())
        && !ABBREVIATIONS.contains(&key.as_str())
}

/// For the name check: whether a capitalised word after `word` starts a sentence. Anything that
/// ends one does, and so does an abbreviation's dot (not a title's).
fn may_end_sentence(word: &str) -> bool {
    ends_sentence(word) || ABBREVIATIONS.contains(&abbreviation_key(word).as_str())
}

fn ends_clause(word: &str) -> bool {
    ends_sentence(word) || word.ends_with([',', ';', ':', '-', '\u{2013}', '\u{2014}'])
}

/// How many words the self-correction cue at word `i` has, when one starts there (t6-25's rules,
/// `CUES`): set off from what came before, and a must-end cue ends its own clause with words after.
fn cue_at(said: &[String], lower: &[String], i: usize) -> Option<usize> {
    if i == 0 || !ends_clause(&said[i - 1]) {
        return None;
    }
    CUES.iter()
        .find(|(words, must_end)| {
            let n = words.len();
            i + n <= said.len()
                && words.iter().enumerate().all(|(k, c)| lower[i + k] == *c)
                && (!must_end || (ends_clause(&said[i + n - 1]) && i + n < said.len()))
        })
        .map(|(words, _)| words.len())
}

/// Where the words a cue at word `i` takes back start: back to the clause start, at most
/// `TAKEN_BACK_WORDS`, never past a sentence end. `i` itself when it takes none.
fn reach_back(said: &[String], i: usize) -> usize {
    let mut start = i;
    for (taken, j) in (0..i).rev().enumerate() {
        let earlier_clause = taken > 0 && ends_clause(&said[j]);
        if taken == TAKEN_BACK_WORDS || ends_sentence(&said[j]) || earlier_clause {
            break;
        }
        start = j;
    }
    start
}

/// Whether a word is one of the cue phrases' own words ("no", "wait", "sorry", "mean").
fn is_cue_word(lower: &str) -> bool {
    CUES.iter().any(|(words, _)| words.contains(&lower))
}

/// For each word, whether it is a correction cue's own word, which is never listed as dropped (t6-28):
/// a `CUES` phrase that punctuation sets off on either side, or that starts with a capital mid-sentence
/// ("three PM No wait, four PM"). Wider than `cue_at`, which also decides what is taken back; a cue
/// phrase with no punctuation and no capital ("there's no wait time") is ordinary speech and stays.
fn cue_words(said: &[String], lower: &[String]) -> Vec<bool> {
    let mut cue = vec![false; said.len()];
    for i in 0..said.len() {
        for (words, _) in CUES.iter() {
            let n = words.len();
            // A correction has its new words after it, within the sentence (VB t6-28 M1: "Should we
            // wait? No, let's go." and "Tell him no, actually." are answers, not cues).
            if i + n >= said.len()
                || !words.iter().enumerate().all(|(k, c)| lower[i + k] == *c)
                || said[i..i + n].iter().any(|w| ends_sentence(w))
            {
                continue;
            }
            // Before a number, time or day, only the closed-class rule decides (`taken_back`):
            // "Gate 3 has no wait, 4 has a long one" keeps its "no" (CoS ruling on VB t6-29 M1).
            if closed_class(said, lower, i + n).is_some() {
                continue;
            }
            let after_clause = i > 0 && ends_clause(&said[i - 1]);
            let capital_mid = i > 0
                && !ends_sentence(&said[i - 1])
                && core(&said[i])
                    .chars()
                    .next()
                    .is_some_and(char::is_uppercase)
                && !is_i(core(&said[i]));
            if after_clause || ends_clause(&said[i + n - 1]) || capital_mid {
                cue[i..i + n].fill(true);
            }
        }
    }
    cue
}

/// What a value in a self-correction is, so the pre-pass knows which word the correction replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    /// Digits or a number word ("3", "4pm", "three", "thirty").
    Number,
    /// A weekday, or today, tonight, tomorrow or yesterday, in any case.
    Day,
    /// A capitalised word that doesn't start a sentence and isn't "I" or a cue word.
    Name,
}

const DAYS: [&str; 11] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "today",
    "tonight",
    "tomorrow",
    "yesterday",
];

fn value_of(said: &[String], lower: &[String], j: usize) -> Option<Value> {
    let key = lower[j].as_str();
    // "one" is as often a pronoun ("this one, actually no, one more thing"; VB t6-28 L2): no value.
    if key == "one" {
        return None;
    }
    if said[j].chars().any(|c| c.is_ascii_digit()) || is_number_word(key) {
        return Some(Value::Number);
    }
    if DAYS.contains(&key) {
        return Some(Value::Day);
    }
    let word = core(&said[j]);
    let starts_sentence = j == 0 || may_end_sentence(&said[j - 1]);
    let capital = word.chars().next().is_some_and(char::is_uppercase);
    (capital && !starts_sentence && !is_i(word) && !is_cue_word(key)).then_some(Value::Name)
}

/// The deterministic self-correction pre-pass before the light edit's model (t6-28). Each correction
/// the t6-25 cue rules find (`cue_at`, `reach_back`) is resolved to the later value when that is
/// certain: the correction starts with a number, day or name; the words taken back hold one of the
/// same kind; and whatever followed it there is repeated right after the correction. "at three pm,
/// no wait, four pm in the office" gives "at four pm in the office"; "make it 3, sorry, 4" gives
/// "make it 4". Anything less certain is left as said, for the model and the meaning check. The text
/// outside a resolved correction, its spacing and line breaks included, is kept byte for byte.
pub fn self_correct(dictation: &str) -> String {
    let mut spans: Vec<(usize, &str)> = Vec::new();
    let mut start: Option<usize> = None;
    for (at, c) in dictation.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                spans.push((s, &dictation[s..at]));
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(s) = start {
        spans.push((s, &dictation[s..]));
    }
    let said: Vec<String> = spans.iter().map(|(_, w)| w.to_string()).collect();
    let lower = cue_keys(&said);

    // Each resolved correction: the first word taken back and the first word of the correction.
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut i = 1;
    while i < said.len() {
        let Some(n) = cue_at(&said, &lower, i) else {
            i += 1;
            continue;
        };
        let floor = cuts.last().map_or(0, |&(_, to)| to);
        if let Some(from) = resolve(&said, &lower, i, n).filter(|&from| from >= floor) {
            let (a, b) = (spans[from].0, spans[i + n].0);
            let extends = cuts.last().is_some_and(|&(_, to)| to == from);
            // Never across a line break. A correction of the correction ("3, no wait, 4, sorry, 5")
            // extends the cut before it.
            match (dictation[a..b].contains('\n'), cuts.last_mut()) {
                (true, _) => {}
                (false, Some(last)) if extends => last.1 = i + n,
                (false, _) => cuts.push((from, i + n)),
            }
        }
        i += n;
    }
    if cuts.is_empty() {
        return dictation.to_string();
    }
    let mut out = String::with_capacity(dictation.len());
    let mut kept = 0;
    for (from, to) in cuts {
        out.push_str(&dictation[kept..spans[from].0]);
        let correction = spans[to].1;
        // A correction that now starts the sentence takes the capital the old value had.
        let starts_sentence = from == 0 || ends_sentence(&said[from - 1]);
        let capital = said[from].chars().next().is_some_and(char::is_uppercase);
        let mut chars = correction.chars();
        if let (true, true, Some(first)) = (starts_sentence, capital, chars.next()) {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        } else {
            out.push_str(correction);
        }
        kept = spans[to].0 + correction.len();
    }
    out.push_str(&dictation[kept..]);
    out
}

/// Where the words a resolved correction replaces start, for the cue of `n` words at word `i`:
/// `None` when it isn't certain (see `self_correct`).
fn resolve(said: &[String], lower: &[String], i: usize, n: usize) -> Option<usize> {
    let start = reach_back(said, i);
    let after = i + n;
    if start == i || after >= said.len() {
        return None;
    }
    let kind = value_of(said, lower, after)?;
    // "sorry" or "wait" alone never resolves a name: before one it is too often an apology ("Thanks
    // Sam, sorry, Jo, see you then"; CoS ruling on VB t6-28 M2). Two-word cues still may.
    if n == 1 && kind == Value::Name {
        return None;
    }
    // The correction's value: its first word and the same-kind words right after it ("four thirty").
    let mut end = after + 1;
    while end < said.len()
        && !ends_clause(&said[end - 1])
        && value_of(said, lower, end) == Some(kind)
    {
        end += 1;
    }
    // The value taken back: the last one of that kind before the cue, with its run.
    let last = (start..i)
        .rev()
        .find(|&j| value_of(said, lower, j) == Some(kind))?;
    let mut from = last;
    while from > start
        && !ends_clause(&said[from - 1])
        && value_of(said, lower, from - 1) == Some(kind)
    {
        from -= 1;
    }
    // What followed the old value ("pm") must follow the new one, or the correction is unclear.
    let tail = &lower[last + 1..i];
    if lower.get(end..end + tail.len()) != Some(tail) {
        return None;
    }
    // "sorry" and "wait" alone are as often an apology or an interjection ("Hi Sam, sorry, Jo asked
    // me"; VB t6-28 M2): with nothing after the old value to match, the new value must then stand
    // alone, ending its clause or the text ("make it 3, sorry, 4").
    let alone = end == said.len() || ends_clause(&said[end - 1]);
    (n > 1 || !tail.is_empty() || alone).then_some(from)
}
/// Words that negate (decisions 47 and 49): not, n't, never, no and its kin, and the rewordings a
/// light edit uses for them (cannot, without, except, excluding, none, nothing, nor).
const NEGATIONS: [&str; 14] = [
    "not",
    "cannot",
    "never",
    "no",
    "none",
    "nobody",
    "nothing",
    "nowhere",
    "neither",
    "nor",
    "without",
    "except",
    "excluding",
    "n't",
];

/// A word as `NEGATIONS` lists it: lower case, straight apostrophe, punctuation trimmed.
fn negation_key(word: &str) -> String {
    core(word).to_lowercase().replace('\u{2019}', "'")
}

/// Whether a word negates: one of `NEGATIONS`, or any "n't" word ("don't", "can't").
pub fn is_negation(word: &str) -> bool {
    let w = negation_key(word);
    NEGATIONS.contains(&w.as_str()) || w.ends_with("n't")
}

/// How many negating words a text has (`is_negation`). The eval compares these counts too.
pub fn negation_count(text: &str) -> usize {
    text.split_whitespace().filter(|w| is_negation(w)).count()
}

fn is_number_word(w: &str) -> bool {
    NUMBER_WORDS.contains(&w) || TENS.contains(&w) || w == "hundred" || w == "thousand"
}

fn is_i(w: &str) -> bool {
    let w = w.replace('\u{2019}', "'");
    matches!(w.as_str(), "I" | "I'm" | "I'll" | "I've" | "I'd")
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

/// A word without the punctuation around it ("Friday," gives "Friday"; "9:15." gives "9:15").
fn core(word: &str) -> &str {
    word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'))
}

/// The numbers in a word, with thousands separators dropped ("2,100" gives "2100"; "9:15" stays;
/// "3pm" gives "3").
fn digit_runs(word: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut run = String::new();
    let chars: Vec<char> = word.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let joins = matches!(c, ',' | '.' | ':')
            && !run.is_empty()
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() {
            run.push(c);
        } else if joins {
            if c != ',' {
                run.push(c);
            }
        } else if !run.is_empty() {
            runs.push(std::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

/// Fillers "Use my words instead" removes (decision 30's fixed list).
const FILLERS: [&str; 5] = ["you know", "i mean", "um", "uh", "er"];

/// The longest dictation the fast path takes, in words (decision 42).
pub const FAST_PATH_WORDS: usize = 25;

/// Words that may start or mark a self-correction (decision 42's cue list, read as single words so
/// "no wait", "scratch that" and "make that" are caught by "no", "wait", "scratch" and "make
/// that"; "I mean" is a filler). Any of them sends the dictation to the model.
const CORRECTION_WORDS: [&str; 8] = [
    "actually", "wait", "sorry", "rather", "instead", "scratch", "no", "nope",
];

/// Words that often open rambling or an aside ("So where was I, yeah, ...", "ugh, whatever").
/// The fast path can't tell an aside from the message, so any of them sends the dictation to the
/// model; an ordinary "so" or "like" only costs the model's time.
const RAMBLE_WORDS: [&str; 13] = [
    "so",
    "like",
    "okay",
    "ok",
    "yeah",
    "oh",
    "well",
    "anyway",
    "anyways",
    "whatever",
    "basically",
    "ugh",
    "hey",
];

/// The no-model fast path for basic (decision 42): when the transcript has nothing for the light
/// edit to do, it is the "Use my words" tidy, with no request. That is when it has at most
/// `FAST_PATH_WORDS` words, no filler (the fixed list, any spelling of um, uh, er or hmm), no
/// repeated word, no correction cue (`CORRECTION_WORDS`, "make that", or "not" followed later by
/// "but") and no word that often opens rambling (`RAMBLE_WORDS`, beyond decision 42's list: a
/// ramble with no filler would otherwise skip the model). Off while basic's rulesheet has any
/// rule, since a learned rule needs the model.
/// `None` means the model runs.
pub fn fast_path(dictation: &str, rules: &str) -> Option<String> {
    if rules.lines().any(|l| !l.trim().is_empty()) {
        return None;
    }
    let words: Vec<String> = dictation
        .split_whitespace()
        .map(|t| core(t).to_lowercase().replace('\u{2019}', "'"))
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() || words.len() > FAST_PATH_WORDS {
        return None;
    }
    let pairs = || words.windows(2).map(|p| (p[0].as_str(), p[1].as_str()));
    let filler = words.iter().any(|w| is_filler_word(w))
        || pairs().any(|p| matches!(p, ("you", "know") | ("i", "mean") | ("make", "that")));
    let repeat = pairs().any(|(a, b)| a == b);
    let cue = words
        .iter()
        .any(|w| CORRECTION_WORDS.contains(&w.as_str()) || RAMBLE_WORDS.contains(&w.as_str()))
        || words
            .iter()
            .position(|w| w == "not")
            .is_some_and(|i| words[i + 1..].iter().any(|w| w == "but"));
    if filler || repeat || cue {
        return None;
    }
    Some(tidy(dictation))
}

/// A one-word filler in any spelling: um, umm, uh, uhh, er, erm, hmm, ah, mm.
fn is_filler_word(w: &str) -> bool {
    let squeezed: String = w.chars().fold(String::new(), |mut s, c| {
        if !s.ends_with(c) {
            s.push(c);
        }
        s
    });
    matches!(
        squeezed.as_str(),
        "um" | "uh" | "er" | "erm" | "hm" | "ah" | "m"
    )
}

/// The user's own words, tidied with no model: fillers removed, repeated words collapsed, the first
/// letter capitalised and final punctuation added.
pub fn tidy(transcript: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let tokens: Vec<&str> = transcript.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        // A filler, one or two words, with any punctuation around it.
        let filler = FILLERS.iter().find_map(|f| {
            let n = f.split(' ').count();
            let got = tokens
                .get(i..i + n)?
                .iter()
                .map(|t| core(t).to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");
            if got != *f {
                return None;
            }
            // "you know" and "I mean" are fillers only when set off: at a clause start, and ending at
            // a comma or the clause's end ("do you know where" and "I mean it" stay; VC R-M2).
            if n > 1 {
                let starts = i == 0 || tokens[i - 1].ends_with([',', '.', '?', '!', ';']);
                let last = tokens[i + n - 1];
                let ends = last.ends_with([',', '.', '?', '!', ';']) || i + n == tokens.len();
                if !(starts && ends) {
                    return None;
                }
            }
            Some(n)
        });
        if let Some(n) = filler {
            // Keep a sentence end the filler carried ("um." ends the sentence).
            let last = tokens[i + n - 1];
            if last.ends_with(['.', '?', '!']) {
                if let Some(prev) = out.last_mut() {
                    let trimmed = prev.trim_end_matches([',', ';']).to_string();
                    *prev = format!("{trimmed}{}", &last[last.len() - 1..]);
                }
            }
            i += n;
            continue;
        }
        let word = tokens[i];
        let repeat = out.last().is_some_and(|prev| {
            core(prev).to_lowercase() == core(word).to_lowercase() && !core(word).is_empty()
        });
        if repeat {
            // "the the" keeps one; the second's punctuation wins ("I I," gives "I,").
            *out.last_mut().unwrap() = word.to_string();
        } else {
            out.push(word.to_string());
        }
        i += 1;
    }
    let mut text = out.join(" ");
    // A filler removed after a comma leaves ", ," or a leading comma.
    while text.contains(", ,") {
        text = text.replace(", ,", ",");
    }
    let text = text
        .trim_start_matches([',', ' '])
        .trim_end_matches([',', ' '])
        .to_string();
    let mut chars = text.chars();
    let mut text = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => return String::new(),
    };
    if !text.ends_with(['.', '?', '!']) {
        text.push('.');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(m: &[Missing]) -> Vec<(MissingKind, &str)> {
        m.iter().map(|m| (m.kind, m.text.as_str())).collect()
    }

    /// The edit's safety net leaves numbers to this check, which sees a changed one when it was written
    /// in digits or as one number word. The app writes a number said in several words as digits first.
    #[test]
    fn a_changed_number_is_missing() {
        let written = crate::words::numbers::to_digits("it costs nine hundred euros");
        assert_eq!(written, "it costs 900 euros");
        for said in [written.as_str(), "it costs nine euros"] {
            let m = check_meaning(said, "It costs 4500 euros.");
            assert_eq!(m.len(), 1, "{said}");
            assert_eq!(m[0].kind, MissingKind::Number);
        }
    }

    /// A number that reaches the edit in several words (with "numbers as digits" off, or one that step
    /// leaves alone, such as "nineteen eighty four") is compared too.
    #[test]
    fn a_changed_number_said_in_words_is_missing() {
        let m = check_meaning("it costs nine hundred euros", "It costs 4500 euros.");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].kind, MissingKind::Number);
        assert!(check_meaning("it costs nine hundred euros", "It costs 900 euros.").is_empty());
    }

    #[test]
    fn nothing_missing_gives_no_note() {
        let said = "um so can you send Priya the report by Friday, the one with the 2,100 rows. Don't be late.";
        let draft = "Can you send Priya the report by Friday? It's the one with the 2100 rows. Do not be late.";
        assert_eq!(check_meaning(said, draft), vec![]);
    }

    #[test]
    fn dropped_number_is_found() {
        let m = check_meaning(
            "Let's meet on June 6 at 9:15.",
            "Let's meet in June at 9:15.",
        );
        assert_eq!(kinds(&m), vec![(MissingKind::Number, "6")]);
        // A small number word counts, written either way.
        assert!(check_meaning("bring four chairs", "Bring 4 chairs.").is_empty());
        assert_eq!(
            kinds(&check_meaning("bring four chairs", "Bring chairs.")),
            vec![(MissingKind::Number, "four")]
        );
    }

    // Seen on the real model: "the one we share" is a pronoun, so its loss is not a dropped number.
    #[test]
    fn one_as_a_pronoun_is_not_a_number() {
        let said = "the one we share and no one else, one of them, but one chair";
        // Only the counted "one chair" is missing; "no one" became "nobody", still a negation.
        assert_eq!(
            kinds(&check_meaning(
                said,
                "We share it, and nobody else, but a chair."
            )),
            vec![(MissingKind::Number, "one")]
        );
    }

    #[test]
    fn dropped_name_is_found() {
        let m = check_meaning(
            "tell Greg and Priya's team it moved",
            "Tell Priya's team it moved.",
        );
        assert_eq!(kinds(&m), vec![(MissingKind::Name, "Greg")]);
        // A capital that only starts a sentence is not a name, nor is "I".
        assert!(check_meaning("Sure. I think so.", "I think so.").is_empty());
    }

    #[test]
    fn dropped_negation_is_found() {
        let m = check_meaning(
            "I can't make it and never on Fridays",
            "I can make it, never on Fridays.",
        );
        assert_eq!(kinds(&m), vec![(MissingKind::Negation, "can't")]);
        let m = check_meaning("do it without the logo", "Do it with the logo.");
        assert_eq!(kinds(&m), vec![(MissingKind::Negation, "without")]);
        // Reworded but still negative is fine.
        assert!(check_meaning("I don't want it", "I do not want it.").is_empty());
        assert!(check_meaning("we cannot ship", "We can't ship.").is_empty());
    }

    // Decision 47: a negation in the input that the draft lost is flagged, like a lost number.
    // The two drafts from the first E4B mode run at 0.8.
    #[test]
    fn lost_negation_flagged() {
        // chill-07 run 1 dropped "I'm not mad" altogether.
        let m = check_meaning(
            "honestly I, I'm not mad, um, I just think we should've, uh, should've talked about it first",
            "just think we should've talked about it first",
        );
        assert!(m.contains(&Missing {
            kind: MissingKind::Negation,
            text: "not".into()
        }));
        // "never" and "no" too.
        assert_eq!(
            kinds(&check_meaning(
                "we never merge on Fridays",
                "We merge on Fridays."
            )),
            vec![(MissingKind::Negation, "never")]
        );
        assert_eq!(
            kinds(&check_meaning("no sugar please", "Sugar please.")),
            vec![(MissingKind::Negation, "no")]
        );
    }

    // Decision 49: notes-04 run 2's two lines keep the meaning with reworded negations, so no note.
    #[test]
    fn reworded_negation_passes() {
        assert!(check_meaning(
            "The quote is 6,800 for everything including tiles, but not the vanity.",
            "Quote: 6,800 for everything including tiles, excluding vanity.",
        )
        .is_empty());
        assert!(check_meaning(
            "You know, he said we can't use the shower during that time at all.",
            "Cannot use shower during that time.",
        )
        .is_empty());
        // The other rewordings decision 49 lists.
        assert!(check_meaning("all of it but not the lid", "All of it except the lid.").is_empty());
        assert!(check_meaning("there was not anything left", "Nothing was left.").is_empty());
        assert!(check_meaning(
            "do it but not with the old logo",
            "Do it without the old logo."
        )
        .is_empty());
        assert!(check_meaning("not Sam and not Jo", "Neither Sam nor Jo.").is_empty());
    }

    // Decision 49: counts, so one dropped negation is flagged even when the other is reworded.
    #[test]
    fn one_dropped_of_two_flagged() {
        let m = check_meaning(
            "I'm not mad, but we can't use the shower",
            "I'm mad, but we cannot use the shower.",
        );
        assert_eq!(kinds(&m), vec![(MissingKind::Negation, "not")]);
        // The reworded one alone would pass; it is the count that catches the drop.
        assert!(check_meaning("we can't use the shower", "We cannot use the shower.").is_empty());
    }

    /// t6-25 (live L9): a correct self-correction is no loss. The draft keeps only the correction,
    /// so what was taken back ("three pm") and the cue ("no wait") aren't flagged, and the spoken
    /// "four" is kept by "4" however it was capitalised.
    #[test]
    fn a_self_correction_is_not_a_loss() {
        let draft = "Let's meet at 4 PM in the office.";
        assert_eq!(
            kinds(&check_meaning(
                "let's meet at three pm, no wait, four pm in the office",
                draft
            )),
            vec![]
        );
        // "Four" with a capital is a number, not a name.
        assert_eq!(
            kinds(&check_meaning(
                "let's meet at three pm, no, wait, Four pm in the office",
                draft
            )),
            vec![]
        );
        // Decision 64 (t6-29): a closed-class correction (a number or time for a number or time)
        // counts unpunctuated, and when the cue opens the next sentence.
        for said in [
            "Let's meet at three PM. No, wait, Four PM in the office.",
            "let's meet at three pm no wait four pm in the office",
        ] {
            assert_eq!(kinds(&check_meaning(said, draft)), vec![], "{said}");
        }
        // The safe side still holds for open-class words: an unpunctuated cue takes back no name.
        assert_eq!(
            kinds(&check_meaning(
                "send it to Greg no wait Priya",
                "Send it to Priya."
            )),
            vec![(MissingKind::Name, "Greg"), (MissingKind::Negation, "no")]
        );
        // The other cues the light prompt names.
        for said in [
            "send it to Greg, actually no, send it to Priya",
            "send it to Greg, I mean, send it to Priya",
            "send it to Greg, scratch that, send it to Priya",
        ] {
            assert_eq!(
                kinds(&check_meaning(said, "Send it to Priya.")),
                vec![],
                "{said}"
            );
        }
        // A number said in digits and written in words is kept.
        assert!(check_meaning("bring 4 chairs", "Bring four chairs.").is_empty());
    }

    /// Planner #49 stays: a self-correction excuses only what it took back. A "not" dropped from
    /// the correction itself, or from anywhere else, still flags.
    #[test]
    fn a_dropped_not_still_flags_around_a_correction() {
        assert_eq!(
            kinds(&check_meaning(
                "I'm not mad, no wait, I'm really not mad",
                "I'm really mad."
            )),
            vec![(MissingKind::Negation, "not")]
        );
        assert_eq!(
            kinds(&check_meaning(
                "I'm not coming tomorrow. Meet at three, no wait, four",
                "I'm coming tomorrow. Meet at 4."
            )),
            vec![(MissingKind::Negation, "not")]
        );
        // A cue word in ordinary use takes nothing back.
        assert_eq!(
            kinds(&check_meaning("tell Sam I mean it", "Tell them I mean it.")),
            vec![(MissingKind::Name, "Sam")]
        );
        assert_eq!(
            kinds(&check_meaning(
                "tell Sam to make that call",
                "Make that call."
            )),
            vec![(MissingKind::Name, "Sam")]
        );
        // VB's counterexamples (t6-25 M1): cue words in ordinary speech take nothing back.
        assert_eq!(
            kinds(&check_meaning(
                "I actually no longer work there",
                "I actually work there."
            )),
            vec![(MissingKind::Negation, "no")]
        );
        assert_eq!(
            kinds(&check_meaning(
                "don't scratch that table",
                "Scratch that table."
            )),
            vec![(MissingKind::Negation, "don't")]
        );
        assert_eq!(
            kinds(&check_meaning(
                "Hi Sam, sorry for the delay",
                "Hi, sorry for the delay."
            )),
            vec![(MissingKind::Name, "Sam")]
        );
        for said in ["make it at 3, sorry", "make it at 3, sorry."] {
            assert_eq!(
                kinds(&check_meaning(said, "Make it then, sorry.")),
                vec![(MissingKind::Number, "3")],
                "{said}"
            );
        }
        // Taking back stops at a sentence end.
        assert_eq!(
            kinds(&check_meaning(
                "Thanks, Sam. Wait, where is it?",
                "Thanks. Wait, where is it?"
            )),
            vec![(MissingKind::Name, "Sam")]
        );
        // Without a correction, the plain drop flags as before.
        assert_eq!(
            kinds(&check_meaning("I'm not mad", "I'm mad.")),
            vec![(MissingKind::Negation, "not")]
        );
    }

    /// t6-28: the pre-pass resolves a self-correction to the later value when the cue rules settle
    /// it, keeping the words before the old value.
    #[test]
    fn self_correct_resolves_to_the_later_value() {
        for (said, want) in [
            (
                "let's meet at three pm, no wait, four pm in the office",
                "let's meet at four pm in the office",
            ),
            (
                "let's meet at three pm, no, wait, Four pm in the office",
                "let's meet at Four pm in the office",
            ),
            (
                "Thursday, actually no, Friday afternoon",
                "Friday afternoon",
            ),
            (
                "thursday, actually no, friday afternoon",
                "friday afternoon",
            ),
            ("make it 3, sorry, 4", "make it 4"),
            ("make it three thirty, sorry, four", "make it four"),
            (
                "send it to Sam, I mean Jo, by Friday",
                "send it to Jo, by Friday",
            ),
            ("Thursday at 3, sorry, Friday at 3", "Friday at 3"),
            // A correction of the correction keeps the last value.
            ("meet at 3, no wait, 4, sorry, 5", "meet at 5"),
            // Line breaks and spacing elsewhere stay as they were.
            (
                "First, the plan.\n\nMake it 3, no wait, 4  copies",
                "First, the plan.\n\nMake it 4  copies",
            ),
            // The new value takes the sentence start's capital.
            (
                "Thanks. Thursday, actually no, friday works",
                "Thanks. Friday works",
            ),
            // "sorry" alone resolves when the new value stands alone.
            ("See you Monday, sorry, tomorrow.", "See you tomorrow."),
        ] {
            assert_eq!(self_correct(said), want, "{said}");
        }
    }

    /// t6-28: when the correction isn't certain, the text is left as said.
    #[test]
    fn self_correct_leaves_unclear_text_alone() {
        for said in [
            // Cue words in ordinary speech.
            "I actually no longer work there",
            "Hi Sam, sorry for the delay",
            "I mean it",
            "Yes, I mean it.",
            "don't scratch that table",
            "there's no wait time on Friday",
            // No punctuation sets the cue off, or a sentence end comes between.
            "let's meet at three pm no wait four pm in the office",
            "Let's meet at three PM. No, wait, four PM in the office.",
            // The correction drops what followed the old value, or names a different thing.
            "let's meet at three pm, no wait, four",
            "I have two cats, sorry, three dogs",
            // Nothing of the correction's kind was taken back.
            "Send it, I mean Jo",
            "it was fine, I mean, it was great",
            "yes, wait, four people came",
            // "sorry" or "wait" as an apology or interjection (VB t6-28 M2), and "one" (L2).
            "Hi Sam, sorry, Jo asked me to write",
            "Hey Sam, wait, Jo is here",
            "Thanks Sam, sorry, Jo, see you then",
            "Thanks Sam, wait, Jo.",
            "I've forwarded it to Sam, sorry, Jo, I forgot to cc you.",
            "See you Monday, sorry, tomorrow I'm busy",
            "I like this one, actually no, one more thing",
            // A cue with nothing after it, and a correction across a line break.
            "send it Friday, scratch that",
            "meet at three pm,\nno wait, four pm",
        ] {
            assert_eq!(self_correct(said), said, "{said}");
        }
    }

    /// t6-28 (live, installer #4): a correction cue's own words are never listed as dropped, however
    /// the transcript punctuated or capitalised them; the corrected value still is.
    #[test]
    fn a_cue_word_is_never_listed_as_dropped() {
        let draft = "Let's meet at 3 PM in the office.";
        for said in [
            "let's meet at three PM No wait, Four PM in the office",
            "Let's meet at three PM. No wait four PM in the office.",
            "let's meet at three PM, No wait four PM in the office",
        ] {
            let m = check_meaning(said, draft);
            assert!(
                m.iter()
                    .all(|x| !["no", "wait"].contains(&x.text.to_lowercase().as_str())),
                "{said}: {m:?}"
            );
            assert!(
                m.iter()
                    .any(|x| x.kind == MissingKind::Number && x.text.eq_ignore_ascii_case("four")),
                "{said}: {m:?}"
            );
        }
        // A "no" in ordinary speech still flags when dropped, and so does an answer's "no" (VB t6-28
        // M1): a cue never ends the sentence or the text, nor spans a sentence end.
        for (said, draft, no) in [
            ("there's no wait time", "There's wait time.", "no"),
            (
                "Should we wait? No, let's go.",
                "Should we wait? Yes, let's go.",
                "No",
            ),
            (
                "Is it ready? Actually no.",
                "Is it ready? Actually yes.",
                "no",
            ),
            ("Tell him no, actually.", "Tell him yes, actually.", "no"),
        ] {
            assert_eq!(
                kinds(&check_meaning(said, draft)),
                vec![(MissingKind::Negation, no)],
                "{said}"
            );
        }
    }

    /// t6-29, the orchestrator's live captures on installer #5: "p.m." is no sentence end, and an
    /// unpunctuated "No wait" between two times is a correction. Neither flags "three" or "No"
    /// when the draft says 4 p.m.
    #[test]
    fn live_time_corrections_are_no_loss() {
        let draft = "Let's meet at 4 p.m. in the office.";
        for said in [
            "Let's meet at three p.m. No wait Four p.m. in the office",
            "Let's meet at three pm No wait Four p.m. in the office",
        ] {
            assert_eq!(kinds(&check_meaning(said, draft)), vec![], "{said}");
        }
        // The other abbreviations end no sentence either: "Dr. Kim" is a name mid-sentence.
        assert_eq!(
            kinds(&check_meaning(
                "ask Dr. Kim at 9 a.m. today",
                "Ask Dr. Lee at 9 a.m. today."
            )),
            vec![(MissingKind::Name, "Kim")]
        );
        // VB t6-29 L1: after "p.m." a capital starts a sentence for the name check; a title's
        // dot never ends one.
        assert_eq!(
            kinds(&check_meaning(
                "we eat at 5 p.m. Then we go home",
                "We eat at 5 p.m. and go home."
            )),
            vec![]
        );
        assert!(!may_end_sentence("Dr."));
        assert!(may_end_sentence("p.m."));
        assert!(!ends_sentence("p.m."));
        assert!(!ends_sentence("(e.g."));
        assert!(ends_sentence("pm."));
        assert!(ends_sentence("today?"));
    }

    /// t6-29: a real "no" dropped from the draft still flags. A cue needs a value of the same closed
    /// class on both sides.
    #[test]
    fn a_real_no_still_flags_near_a_time() {
        for (said, draft) in [
            (
                "there's no wait at the clinic",
                "There's a wait at the clinic.",
            ),
            ("No wait four people came", "Wait, four people came."),
            ("meet Friday no wait four pm", "Meet at 4 pm."),
        ] {
            assert!(
                kinds(&check_meaning(said, draft)).contains(&(MissingKind::Negation, "no"))
                    || kinds(&check_meaning(said, draft)).contains(&(MissingKind::Negation, "No")),
                "{said}: {:?}",
                check_meaning(said, draft)
            );
        }
        // VB t6-29 M1: only a unit may stand between the old value and the cue. Here "has" does,
        // so nothing is taken back: a dropped "no", or a dropped 3, still flags.
        let said = "Gate 3 has no wait, 4 has a long one";
        assert_eq!(
            kinds(&check_meaning(said, "Gate 3 has a wait, 4 has a long one.")),
            vec![(MissingKind::Negation, "no")]
        );
        assert_eq!(
            kinds(&check_meaning(said, "Gate has no wait, 4 has a long one.")),
            vec![(MissingKind::Number, "3")]
        );
        // Different classes (a day, then a time): the day is still checked.
        assert!(kinds(&check_meaning(
            "meet Friday no wait four pm",
            "Meet at 4 pm."
        ))
        .contains(&(MissingKind::Name, "Friday")));
    }

    #[test]
    fn each_missing_thing_is_listed_once() {
        let m = check_meaning("not now, not ever, Sam and Sam", "Later.");
        let negations = m.iter().filter(|x| x.kind == MissingKind::Negation).count();
        let names: Vec<&str> = m
            .iter()
            .filter(|x| x.kind == MissingKind::Name)
            .map(|x| x.text.as_str())
            .collect();
        assert_eq!((negations, names), (1, vec!["Sam"]));
    }

    #[test]
    fn tidy_removes_fillers_and_repeats() {
        assert_eq!(
            tidy("um so I I think we should uh go"),
            "So I think we should go."
        );
        assert_eq!(
            tidy("you know, the the menu looks good, I mean, mostly"),
            "The menu looks good, mostly."
        );
        assert_eq!(tidy("send it by Friday?"), "Send it by Friday?");
        assert_eq!(tidy("ok um."), "Ok.");
        assert_eq!(tidy("   "), "");
        // Words that only contain a filler stay.
        assert_eq!(
            tidy("the umbrella is under the summer house"),
            "The umbrella is under the summer house."
        );
        // VC R-M2: "you know" and "I mean" in real use stay; set off as fillers they go.
        assert_eq!(tidy("do you know where it is"), "Do you know where it is.");
        assert_eq!(tidy("I mean it"), "I mean it.");
        assert_eq!(tidy("do you know, Sam, where"), "Do you know, Sam, where.");
        assert_eq!(tidy("it was late, you know."), "It was late.");
        assert_eq!(tidy("it was, you know, late"), "It was, late.");
        assert_eq!(tidy("so I mean, we could go"), "So I mean, we could go.");
    }

    #[test]
    fn tidy_keeps_every_meaning_word() {
        let said = "um I can't do June 6, uh, but Priya can't either";
        assert!(check_meaning(said, &tidy(said)).is_empty());
    }

    /// A number said in words is compared by its value, however many words it took.
    #[test]
    fn a_changed_number_said_in_words_is_found() {
        for (said, draft, lost) in [
            (
                "it costs nine hundred euros",
                "It costs 4500 euros.",
                "nine hundred",
            ),
            (
                "she was born in nineteen eighty four",
                "She was born in 1985.",
                "nineteen eighty four",
            ),
            ("order twenty boxes", "Order 30 boxes.", "twenty"),
            (
                "we need twenty five chairs",
                "We need 35 chairs.",
                "twenty five",
            ),
            ("the fee is two million", "The fee is 2,000.", "two million"),
            (
                "it costs nine hundred",
                "It costs 900 thousand.",
                "nine hundred",
            ),
            ("meet at nine fifteen", "Meet at 9:50.", "nine fifteen"),
            (
                "that is version two point one",
                "That is version 2.7.",
                "two point one",
            ),
            (
                "call me in a hundred days",
                "Call me in 200 days.",
                "hundred",
            ),
            (
                "we sold forty two thousand",
                "We sold 24,000.",
                "forty two thousand",
            ),
            ("it sold 2 million", "It sold 3 million.", "2"),
            ("born in 1984", "Born in nineteen eighty five.", "1984"),
            ("add fifty cents", "Add $0.40.", "fifty"),
            ("about half a million", "About a million.", "million"),
        ] {
            assert_eq!(
                kinds(&check_meaning(said, draft)),
                vec![(MissingKind::Number, lost)],
                "{said} / {draft}"
            );
        }
    }

    /// The same number written another way is no loss.
    #[test]
    fn a_number_said_in_words_and_kept_is_no_loss() {
        for (said, draft) in [
            (
                "it costs nine hundred euros",
                "It costs nine hundred euros.",
            ),
            ("it costs nine hundred euros", "It costs 900 euros."),
            ("it costs 900 euros", "It costs nine hundred euros."),
            ("born in nineteen eighty four", "Born in 1984."),
            (
                "born in nineteen eighty four",
                "Born in nineteen eighty-four.",
            ),
            ("in twenty twenty six", "In 2026."),
            ("in two thousand and twenty six", "In 2026."),
            ("back in nineteen hundred", "Back in 1900."),
            ("we need twenty five chairs", "We need 25 chairs."),
            ("we need twenty-five chairs", "We need twenty five chairs."),
            ("one hundred and five people", "105 people."),
            ("on May twenty first", "On May 21st."),
            ("we sold forty two thousand", "We sold 42,000."),
            ("we sold forty two thousand", "We sold 42k."),
            ("the fee is two million", "The fee is 2 million."),
            ("the fee is two million", "The fee is 2,000,000."),
            ("the fee is two million", "The fee is $2M."),
            ("about two point five million", "About 2,500,000."),
            ("about two point five million", "About 2.5 million."),
            ("it is nine hundred thousand", "It is 900 thousand."),
            ("it is 9 hundred", "It is 9 hundred."),
            ("that is version two point one", "That is version 2.1."),
            ("meet at nine fifteen", "Meet at 9:15."),
            ("meet at nine oh five", "Meet at 9:05."),
            ("the code is five five five one two", "The code is 555-12."),
            ("count one two three", "Count 1, 2, 3."),
            (
                "between five hundred and six hundred",
                "Between 500 and 600.",
            ),
            ("fifty percent off", "50% off."),
            ("this one two weeks ago", "This one, 2 weeks ago."),
            ("a couple hundred of them", "A couple hundred of them."),
            ("it is one in a million", "It is one in a million."),
            ("it sold 2 million copies", "It sold two million copies."),
            ("version 2 point 1", "Version two point one."),
            ("version two point one", "Version 2 point 1."),
            ("born in 1984", "Born in nineteen eighty four."),
            ("meet at 9:15", "Meet at nine fifteen."),
            (
                "on the twenty first of June",
                "On the twenty-first of June.",
            ),
            ("I counted twenty\nfive boxes", "I counted 20\nfive boxes."),
            ("add fifty cents", "Add $0.50."),
            ("about half a million", "About 500,000."),
            ("about half a million", "About half a million."),
            ("two and a half million", "2.5 million."),
            ("open at 7 eleven", "Open at 7-Eleven."),
            ("a five k run", "A 5k run."),
            (
                "it took 1 and a half hours",
                "It took one and a half hours.",
            ),
            (
                "it took one and a half hours",
                "It took 1 and a half hours.",
            ),
        ] {
            assert_eq!(
                kinds(&check_meaning(said, draft)),
                vec![],
                "{said} / {draft}"
            );
        }
    }

    /// The number traps of `words::numbers`, written apart from this check: an accepted way of
    /// writing a case keeps its numbers, said one way and written the other.
    #[test]
    fn the_number_traps_give_no_number_note() {
        let numbers = |said: &str, draft: &str| -> Vec<String> {
            check_meaning(said, draft)
                .into_iter()
                .filter(|m| m.kind == MissingKind::Number)
                .map(|m| m.text)
                .collect()
        };
        let mut flagged = Vec::new();
        for file in [
            include_str!("../words/numbers_traps.toml"),
            include_str!("../words/numbers_traps_vc.toml"),
        ] {
            let file: toml::Value = file.parse().unwrap();
            for case in file["case"].as_array().unwrap() {
                let id = case["id"].as_str().unwrap();
                let input = case["input"].as_str().unwrap();
                let mut written = vec![input.to_string()];
                for key in ["expect", "expect_any"] {
                    match case.get(key) {
                        Some(toml::Value::String(s)) => written.push(s.clone()),
                        Some(toml::Value::Array(a)) => {
                            written.extend(a.iter().map(|s| s.as_str().unwrap().to_string()))
                        }
                        _ => {}
                    }
                }
                for out in &written {
                    let lost = numbers(input, out);
                    if !lost.is_empty() {
                        flagged.push((id.to_string(), format!("{input:?} -> {out:?}: {lost:?}")));
                    }
                    let lost = numbers(out, input);
                    if !lost.is_empty() {
                        flagged.push((id.to_string(), format!("{out:?} -> {input:?}: {lost:?}")));
                    }
                }
            }
        }
        // Forms the check does not read, each noted before it read numbers said in words: fractions,
        // decades, "twelve ninety nine" as money, hyphenated units, "o'clock" and the like.
        const UNREAD: [&str; 13] = [
            "e3", "e5", "e6", "e8", "k19", "s3", "x18", "x19", "x20", "x3", "x38", "x5", "x6",
        ];
        flagged.dedup();
        for (id, case) in &flagged {
            println!("{id}: {case}");
        }
        let new: Vec<String> = flagged
            .iter()
            .filter(|(id, _)| !UNREAD.contains(&id.as_str()))
            .map(|(id, case)| format!("{id}: {case}"))
            .collect();
        assert!(new.is_empty(), "{}:\n{}", new.len(), new.join("\n"));
    }

    /// Saved good edits, `[{"id", "said", "out", "expected", "ok"}]` in the file `REWORDED_PAIRS`
    /// names: which of them get a number note. Prints ids and counts, never a text.
    #[test]
    #[ignore = "needs a file of saved edits"]
    fn saved_good_edits_number_notes() {
        let path = std::env::var("REWORDED_PAIRS").expect("REWORDED_PAIRS");
        let pairs: Vec<serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut good, mut noted) = (0, 0);
        let mut ids = std::collections::BTreeMap::new();
        for p in pairs.iter().filter(|p| p["ok"] == true) {
            let text = |k: &str| p[k].as_str().unwrap_or_default();
            good += 1;
            let said = text("said").to_string();
            let written = crate::words::numbers::to_digits(&said);
            for (form, said) in [("raw", &said), ("digits", &written)] {
                for key in ["out", "expected"] {
                    if text(key).is_empty() {
                        continue;
                    }
                    let lost = check_meaning(said, text(key))
                        .iter()
                        .filter(|m| m.kind == MissingKind::Number)
                        .count();
                    if lost > 0 {
                        noted += 1;
                        *ids.entry(format!("{} {form} {key} lost={lost}", text("id")))
                            .or_insert(0) += 1;
                    }
                }
            }
        }
        for (id, times) in &ids {
            println!("note: {id} x{times}");
        }
        println!("{good} good edits, {noted} number notes");
    }
}
