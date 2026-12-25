//! The numbers a text holds, in words or figures, for the missing-number check: "nine hundred" is
//! 900, "nineteen eighty four" is 19 and 84, "4.5k" is 4500.

use super::{core, digit_runs, NUMBER_WORDS, TENS};

/// A number said in words.
pub(super) struct Spoken {
    /// Its first and last word.
    pub first: usize,
    pub last: usize,
    /// One value, or one for each number of a reading ("five five five").
    pub parts: Vec<String>,
}

impl Spoken {
    /// The parts run together, as a reading is often written ("1984", "915", "55512").
    fn joined(&self) -> String {
        self.parts.concat().replace('.', "")
    }
}

/// Every number a draft holds.
pub(super) struct Written {
    values: Vec<String>,
    /// Digits run together ("9:15" is "915"), which only a reading of several numbers may match.
    joined: Vec<String>,
    /// The readings of several numbers it says in words, run together ("nine fifteen" is "915").
    readings: Vec<String>,
    /// The cents of its money figures ("$5.50" has 50).
    cents: Vec<String>,
}

impl Written {
    pub(super) fn of(words: &[String]) -> Self {
        let mut written = Written {
            values: Vec::new(),
            joined: Vec::new(),
            readings: Vec::new(),
            cents: Vec::new(),
        };
        // The digits of figures that stand side by side ("555 12").
        let mut row = String::new();
        for (i, word) in words.iter().enumerate() {
            let runs = digit_runs(word);
            if runs.is_empty() {
                row.clear();
                continue;
            }
            let digits: String = word.chars().filter(char::is_ascii_digit).collect();
            row.push_str(&digits);
            written.joined.push(digits);
            written.joined.push(row.clone());
            if !word.ends_with(char::is_alphanumeric) {
                row.clear();
            }
            if word.starts_with(['$', '\u{a3}', '\u{20ac}', '\u{20b9}']) {
                if let Some((_, cents)) = runs.first().and_then(|r| r.split_once('.')) {
                    written
                        .cents
                        .push(cents.trim_start_matches('0').to_string());
                }
            }
            match (&runs[..], figure_value(words, i)) {
                // "900 thousand" holds 900,000 and not 900.
                ([_], Some(value)) if scale_after(words, i).is_some() => written.values.push(value),
                (_, value) => written.values.extend(runs.into_iter().chain(value)),
            }
        }
        for number in spoken(words) {
            if number.parts.len() > 1 {
                written.joined.push(number.joined());
                written.readings.push(number.joined());
            }
            written.values.extend(number.parts);
        }
        written
    }

    pub(super) fn holds(&self, number: &Spoken) -> bool {
        let each = number.parts.iter().all(|p| self.values.contains(p));
        each || (number.parts.len() > 1 && self.joined.contains(&number.joined()))
    }

    /// Whether the figure `run`, at word `i` of the words said, is here: as figures, in words, or
    /// with what follows it ("2 million", "2 point 1").
    pub(super) fn holds_figure(&self, run: &str, words: &[String], i: usize) -> bool {
        self.values.iter().any(|v| v == run)
            || figure_value(words, i).is_some_and(|v| self.values.contains(&v))
            || self.readings.contains(&run.replace([':', '.', '/'], ""))
    }

    /// Whether `number` is here as a figure with the unit said after it: "fifty cents" in "$0.50",
    /// "five k" in "5k".
    pub(super) fn holds_with_unit(&self, number: &Spoken, words: &[String]) -> bool {
        let [part] = number.parts.as_slice() else {
            return false;
        };
        let unit = words.get(number.last + 1).map(|w| core(w).to_lowercase());
        match unit.as_deref() {
            Some("cent" | "cents") => self.cents.contains(part),
            Some("k") => self.values.contains(&scaled(part, 1_000)),
            _ => false,
        }
    }
}

/// The words of `text`, the last of each line marked, so that no number goes on to the next line.
pub(super) fn line_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        out.extend(line.split_whitespace().map(str::to_string));
        if let Some(last) = out.last_mut().filter(|w| !w.ends_with('\n')) {
            last.push('\n');
        }
    }
    out
}

/// What the figure in word `i` stands for with the words around it, when they change it: "900
/// thousand", "2 point 1", "1 and a half".
fn figure_value(words: &[String], i: usize) -> Option<String> {
    let figure = |at: usize| match digit_runs(words.get(at)?).as_slice() {
        [run] => Some(run.clone()),
        _ => None,
    };
    let is = |at: usize, word: &str| {
        words
            .get(at)
            .is_some_and(|w| core(w).eq_ignore_ascii_case(word))
    };
    let point = |at: usize| is(at, "point");
    if is(i + 1, "and") && is(i + 2, "a") && is(i + 3, "half") {
        let times = scale_after(words, i + 3).unwrap_or(1);
        return Some(scaled(&format!("{}.5", figure(i)?), times));
    }
    if point(i + 1) {
        return Some(format!("{}.{}", figure(i)?, figure(i + 2)?));
    }
    if i >= 2 && point(i - 1) {
        return Some(format!("{}.{}", figure(i - 2)?, figure(i)?));
    }
    Some(scaled(&figure(i)?, scale_after(words, i)?))
}

/// What the figure in word `i` is multiplied by: a suffix ("4.5k", "$2M", "£2bn") or the scale
/// words after it ("900 thousand").
fn scale_after(words: &[String], i: usize) -> Option<u64> {
    let word = core(&words[i]);
    let suffix = match word.trim_start_matches(|c: char| !c.is_ascii_digit()) {
        rest if rest.ends_with(['k', 'K']) => Some(1_000),
        rest if rest.ends_with('M') => Some(1_000_000),
        rest if rest.ends_with("bn") => Some(1_000_000_000),
        _ => None,
    };
    if suffix.is_some() {
        return suffix;
    }
    let mut times: Option<u64> = None;
    let mut at = i;
    while words[at].ends_with(char::is_alphanumeric) {
        let Some(s) = words
            .get(at + 1)
            .and_then(|w| scale(&core(w).to_lowercase()))
        else {
            break;
        };
        times = Some(times.unwrap_or(1).saturating_mul(s));
        at += 1;
    }
    times
}

/// `figure` ("2", "2.5") multiplied by `times`, as figures are compared.
fn scaled(figure: &str, times: u64) -> String {
    let (whole, fraction) = figure.split_once('.').unwrap_or((figure, ""));
    let Ok(all) = format!("{whole}{fraction}").parse::<u128>() else {
        return figure.to_string();
    };
    let one = 10u128.saturating_pow(fraction.len() as u32);
    let value = all.saturating_mul(u128::from(times));
    let rest = format!("{:0width$}", value % one, width = fraction.len());
    match rest.trim_end_matches('0') {
        "" => (value / one).to_string(),
        rest => format!("{}.{rest}", value / one),
    }
}

fn unit(w: &str) -> Option<u64> {
    NUMBER_WORDS.iter().position(|x| *x == w).map(|n| n as u64)
}

fn digit(w: &str) -> Option<u64> {
    unit(w).filter(|n| *n <= 9)
}

fn tens(w: &str) -> Option<u64> {
    TENS.iter()
        .position(|x| *x == w)
        .map(|n| (n as u64 + 2) * 10)
}

fn scale(w: &str) -> Option<u64> {
    match w {
        "hundred" => Some(100),
        "thousand" => Some(1_000),
        "million" => Some(1_000_000),
        "billion" => Some(1_000_000_000),
        _ => None,
    }
}

fn is_number_word(w: &str) -> bool {
    unit(w).is_some() || tens(w).is_some() || scale(w).is_some()
}

/// "first" to "ninth", which end a number after its tens or hundreds ("twenty first").
fn ordinal(w: &str) -> Option<u64> {
    const ORDINALS: [&str; 9] = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
    ];
    ORDINALS.iter().position(|x| *x == w).map(|n| n as u64 + 1)
}

/// A word, or one part of a hyphenated number ("twenty-five").
struct Piece {
    word: usize,
    text: String,
    /// Punctuation follows, so no number goes on past it.
    ends: bool,
}

fn pieces(words: &[String]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for (i, word) in words.iter().enumerate() {
        if !word.starts_with(char::is_alphanumeric) {
            if let Some(before) = out.last_mut() {
                before.ends = true;
            }
        }
        let text = core(word).to_lowercase();
        let parts: Vec<&str> = text.split('-').collect();
        let all = parts.iter().all(|p| {
            is_number_word(p) || ordinal(p).is_some() || p.chars().all(|c| c.is_ascii_digit())
        });
        let parts = if all && parts.iter().any(|p| is_number_word(p)) {
            parts
        } else {
            vec![text.as_str()]
        };
        let last = parts.len() - 1;
        for (k, part) in parts.iter().enumerate() {
            out.push(Piece {
                word: i,
                text: part.to_string(),
                ends: k == last && !word.ends_with(char::is_alphanumeric),
            });
        }
    }
    out
}

/// The number being read, until a word can't belong to it.
#[derive(Default)]
struct Group {
    total: u64,
    current: u64,
    /// The smallest thousand, million or billion so far; a later one must be smaller.
    scale: Option<u64>,
    open: bool,
    /// After "zero" nothing more belongs to the number.
    closed: bool,
}

impl Group {
    fn takes(&self, w: &str) -> bool {
        if !self.open {
            return true;
        }
        if self.closed {
            return false;
        }
        let rest = self.current % 100;
        if let Some(n) = unit(w) {
            (rest == 0 && n > 0) || (rest >= 20 && rest.is_multiple_of(10) && (1..=9).contains(&n))
        } else if tens(w).is_some() {
            rest == 0
        } else {
            match scale(w) {
                Some(100) => self.current < 100,
                Some(s) => self.scale.is_none_or(|before| s < before),
                None => false,
            }
        }
    }

    fn add(&mut self, w: &str) {
        self.open = true;
        if let Some(n) = unit(w).or_else(|| tens(w)) {
            self.current = self.current.saturating_add(n);
            self.closed = n == 0;
        } else if let Some(s) = scale(w) {
            let times = self.current.max(1).saturating_mul(s);
            if s == 100 {
                self.current = times;
            } else {
                self.total = self.total.saturating_add(times);
                self.current = 0;
                self.scale = Some(s);
            }
        }
    }

    /// Whether "and" with a number before `behind` is still this number: "six hundred" in "five
    /// hundred and six hundred" is another one.
    fn goes_on(&self, behind: Option<u64>) -> bool {
        match behind {
            Some(100) => self.current < 100,
            Some(s) => self.scale.is_none_or(|before| s < before),
            None => true,
        }
    }

    fn value(&self) -> u64 {
        self.total.saturating_add(self.current)
    }
}

/// The numbers said in words, in order. A scale word right after a figure ("9 hundred") belongs to
/// the figure, which the digits are checked for.
pub(super) fn spoken(words: &[String]) -> Vec<Spoken> {
    let pieces = pieces(words);
    let text = |i: usize| pieces.get(i).map_or("", |p| p.text.as_str());
    // Whether the piece after `i` is in the same phrase.
    let on = |i: usize| pieces.get(i).is_some_and(|p| !p.ends);
    // The scale word behind the number up to ninety-nine that starts at `i`.
    let scale_behind = |mut i: usize| {
        if tens(text(i)).is_some() && on(i) && unit(text(i + 1)).is_some() {
            i += 1;
        }
        scale(text(i + 1)).filter(|_| on(i))
    };
    let mut found = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        if !is_number_word(text(i)) {
            i += 1;
            continue;
        }
        let of_figure = scale(text(i)).is_some()
            && i > 0
            && on(i - 1)
            && text(i - 1).chars().any(|c| c.is_ascii_digit());
        let mut parts = Vec::new();
        let mut group = Group::default();
        let mut at = i;
        loop {
            let w = text(at);
            if !group.takes(w) {
                parts.push(group.value().to_string());
                group = Group::default();
            }
            group.add(w);
            if !on(at) {
                break;
            }
            let next = text(at + 1);
            if is_number_word(next) {
                at += 1;
            } else if next == "and"
                && on(at + 1)
                && scale(w).is_some()
                && (unit(text(at + 2)).is_some() || tens(text(at + 2)).is_some())
                && group.goes_on(scale_behind(at + 2))
            {
                at += 2;
            } else if next == "and"
                && on(at + 1)
                && text(at + 2) == "a"
                && on(at + 2)
                && text(at + 3) == "half"
            {
                let figure = format!("{}.5", group.value());
                at += 3;
                let times = scale(text(at + 1)).filter(|_| on(at));
                if times.is_some() {
                    at += 1;
                }
                parts.push(scaled(&figure, times.unwrap_or(1)));
                group = Group::default();
                break;
            } else if (next == "oh" || next == "o") && on(at + 1) && digit(text(at + 2)).is_some() {
                parts.push(group.value().to_string());
                parts.push("0".to_string());
                group = Group::default();
                at += 2;
            } else if next == "point" && on(at + 1) && digit(text(at + 2)).is_some() {
                let mut figure = format!("{}.", group.value());
                at += 1;
                while let Some(n) = digit(text(at + 1)).filter(|_| on(at)) {
                    figure.push_str(&n.to_string());
                    at += 1;
                }
                let times = scale(text(at + 1)).filter(|_| on(at));
                if times.is_some() {
                    at += 1;
                }
                parts.push(scaled(&figure, times.unwrap_or(1)));
                group = Group::default();
                break;
            } else if let Some(n) = ordinal(next).filter(|_| {
                (tens(w).is_some() || w == "hundred") && group.current.is_multiple_of(10)
            }) {
                group.current += n;
                at += 1;
                break;
            } else {
                break;
            }
        }
        if group.open {
            parts.push(group.value().to_string());
        }
        // "half a million", "a half million".
        let half = |k: usize| i >= k && text(i - k) == "half" && on(i - k);
        if let (Some(times), true) = (
            scale(text(i)).filter(|_| at == i),
            half(1) || (half(2) && text(i - 1) == "a"),
        ) {
            parts = vec![scaled("0.5", times)];
        }
        if !of_figure {
            found.push(Spoken {
                first: pieces[i].word,
                last: pieces[at].word,
                parts,
            });
        }
        i = at + 1;
    }
    found
}
