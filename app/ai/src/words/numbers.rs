//! Spoken numbers to digits (accuracy drive d257, item 2): a conservative, deterministic rule that
//! writes a number the recogniser spelled out as digits, the way the app writes numbers.
//!
//! The policy (the Planner's traps, `numbers_traps.toml`):
//! - a number of eleven or more written in words becomes digits ("twenty five" is `25`, "three hundred"
//!   is `300`, "twenty-five" is `25`); a quantity of 1000 or more takes thousands separators
//!   ("forty two thousand" is `42,000`, "two thousand five hundred" is `2,500`), a year never does
//!   ("two thousand and eight" is `2008`);
//! - zero to ten stay words when they stand alone in prose ("two options", "three of them"), and
//!   become digits only with a cue (`AFTER`, `BEFORE`): money, percent, a unit of time or measure, a
//!   clock time, or a prefix such as page, line, step, version, number ("five dollars" is `5 dollars`,
//!   "line three" is `line 3`);
//! - decimals stay words, and so does any number with "point" right before or after it ("two point
//!   one", "a twenty point lead"): "point" is as often the noun;
//! - a reading is converted whole or not at all: an ordinal, an "oh", a "point" or a scale word that
//!   the figure would leave behind keeps every word ("one hundred and first", "nine oh five a m");
//! - "one" is also the pronoun and the idiom, so it needs a real unit cue (a clock mark, money, a
//!   percentage, a measure) or to stand in a series of labels ("day three, not day one"; alone,
//!   "page one" stays words).
//! - everything that only looks like a number is left alone: the pronoun "one", ordinals ("twenty
//!   first", "thirty second one"), a name or title (a capital word that is not at a sentence start:
//!   "Three Rivers", "Catch Twenty Two", "Oceans Eleven"), "a hundred" / "a thousand" with an article,
//!   and any run of number words that is not one number ("nine fifteen", "five five five one two",
//!   "nineteen eighty four", "twenty twenty six"): such a run is left whole, never half-converted;
//! - text outside a converted run is kept byte for byte, and the rule is idempotent.
//!
//! No model, no list, no download: std only.

/// One word of the text: its bytes (letters and apostrophes).
#[derive(Debug, Clone, Copy)]
struct Tok {
    start: usize,
    end: usize,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        let word = c.is_alphabetic() || c == '\'' || c == '\u{2019}';
        match (word, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(Tok { start: s, end: i });
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(Tok {
            start: s,
            end: text.len(),
        });
    }
    out
}

const UNITS: [&str; 20] = [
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
const TENS: [&str; 8] = [
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const ORDINALS: [&str; 29] = [
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
    "thirtieth",
    "fortieth",
    "fiftieth",
    "sixtieth",
    "seventieth",
    "eightieth",
    "ninetieth",
    "hundredth",
    "thousandth",
];

/// Words after a small number that make it a quantity: money, percent, units of time and measure,
/// a clock time (the pinned cue list of the d257 traps).
const AFTER: [&str; 36] = [
    "dollar", "dollars", "bucks", "cent", "cents", "euro", "euros", "percent", "second", "seconds",
    "minute", "minutes", "hour", "hours", "day", "days", "week", "weeks", "month", "months",
    "year", "years", "kilo", "kilos", "kg", "gram", "grams", "mile", "miles", "km", "meter",
    "meters", "metre", "metres", "degree", "degrees",
];
/// More cue words: "inch", "inches", "foot", "feet", "o'clock", "pm".
const AFTER_MORE: [&str; 6] = ["inch", "inches", "foot", "feet", "o'clock", "pm"];
/// Words before a small number that make it a quantity or a label ("page six", "version two").
const BEFORE: [&str; 10] = [
    "page", "line", "step", "chapter", "room", "version", "number", "item", "row", "day",
];
/// Words that show the "one" beside them is the pronoun or an idiom ("one by one", "one of").
const PRONOUN_CUES: [&str; 4] = ["by", "of", "at", "another"];
/// Time units: "one day", "one second" are idioms as often as quantities.
const TIME: [&str; 14] = [
    "second", "seconds", "minute", "minutes", "hour", "hours", "day", "days", "week", "weeks",
    "month", "months", "year", "years",
];
/// Plural decades: "nineteen nineties" is a decade, not a number.
const DECADES: [&str; 8] = [
    "twenties",
    "thirties",
    "forties",
    "fifties",
    "sixties",
    "seventies",
    "eighties",
    "nineties",
];

fn unit(w: &str) -> Option<u64> {
    UNITS.iter().position(|u| *u == w).map(|i| i as u64)
}

fn tens(w: &str) -> Option<u64> {
    TENS.iter()
        .position(|t| *t == w)
        .map(|i| (i as u64 + 2) * 10)
}

/// A word that makes a doubtful "one" before it a figure: money, a percentage, a measure or a scale.
fn real_unit(w: &str) -> bool {
    (AFTER.contains(&w) && !TIME.contains(&w))
        || matches!(
            w,
            "inch" | "inches" | "foot" | "feet" | "thousand" | "million" | "billion"
        )
}

/// "oh" or "o" said for a zero inside a reading ("nine oh five").
fn is_oh(w: &str) -> bool {
    w == "oh" || w == "o"
}

fn is_scale(w: &str) -> bool {
    w == "million" || w == "billion"
}

fn is_number_word(w: &str) -> bool {
    unit(w).is_some() || tens(w).is_some() || w == "hundred" || w == "thousand"
}

/// One to ninety-nine: a unit, a teen, a tens word, or a tens word and a unit of one to nine.
fn small(ws: &[&str], pos: &mut usize) -> Option<u64> {
    let w = *ws.get(*pos)?;
    if let Some(t) = tens(w) {
        *pos += 1;
        if let Some(u) = ws
            .get(*pos)
            .and_then(|n| unit(n))
            .filter(|u| (1..=9).contains(u))
        {
            *pos += 1;
            return Some(t + u);
        }
        return Some(t);
    }
    let u = unit(w).filter(|u| *u >= 1)?;
    *pos += 1;
    Some(u)
}

/// One to nine hundred ninety-nine, also "twenty five hundred" (the multiplier is one to ninety-nine).
fn below_thousand(ws: &[&str], pos: &mut usize) -> Option<u64> {
    let s = small(ws, pos)?;
    if ws.get(*pos) != Some(&"hundred") {
        return Some(s);
    }
    *pos += 1;
    let mut v = s * 100;
    let mut p = *pos;
    if ws.get(p) == Some(&"and") {
        p += 1;
    }
    if let Some(r) = small(ws, &mut p) {
        v += r;
        *pos = p;
    } else if p != *pos {
        return None; // "hundred and" with nothing after it
    }
    Some(v)
}

/// The value of a run of number words as ONE number, or `None` when it is not one number.
fn parse(ws: &[&str]) -> Option<u64> {
    if ws == ["zero"] {
        return Some(0);
    }
    let mut pos = 0;
    let first = below_thousand(ws, &mut pos)?;
    let mut value = first;
    if ws.get(pos) == Some(&"thousand") {
        pos += 1;
        value = first * 1000;
        if pos < ws.len() {
            let mut p = pos;
            if ws.get(p) == Some(&"and") {
                p += 1;
            }
            value += below_thousand(ws, &mut p)?;
            pos = p;
        }
    }
    (pos == ws.len()).then_some(value)
}

/// An hour (one to twelve) and its minutes (ten to fifty-nine) as a clock time: "ten thirty" is
/// `10:30`, "twelve fifteen" is `12:15`. `None` for anything else.
fn clock(ws: &[&str]) -> Option<String> {
    let hour = unit(ws.first()?).filter(|h| (1..=12).contains(h))?;
    let mut pos = 1;
    let minutes = small(ws, &mut pos).filter(|m| (10..=59).contains(m))?;
    (pos == ws.len()).then(|| format!("{hour}:{minutes:02}"))
}

/// A digit word's digit: "zero" to "nine".
fn digit_word(w: &str) -> Option<char> {
    unit(w)
        .filter(|u| *u <= 9)
        .map(|u| char::from(b'0' + u as u8))
}

/// An integer as the app writes it: thousands separators from 1000 on, except a year (a run that
/// says "thousand" with a rest under a hundred and no "hundred": "two thousand and eight"). A number
/// with a unit next to it ("two thousand and fifty dollars") is a quantity, never a year.
fn write(value: u64, words: &[&str], quantity: bool) -> String {
    let year = !quantity && (2001..=2099).contains(&value) && !words.contains(&"hundred");
    if value < 1000 || year {
        return value.to_string();
    }
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Writes the spoken numbers in `text` as digits (see the module notes).
pub fn to_digits(text: &str) -> String {
    let toks = tokens(text);
    let n = toks.len();
    let lower: Vec<String> = toks
        .iter()
        .map(|t| text[t.start..t.end].to_lowercase().replace('\u{2019}', "'"))
        .collect();
    // Whether token `k` and the next one are one phrase: spaces (one or more, no line break) or a
    // single hyphen between them.
    let joined = |k: usize| {
        k + 1 < n && {
            let gap = &text[toks[k].end..toks[k + 1].start];
            gap == "-" || (!gap.is_empty() && gap.chars().all(|c| c == ' ' || c == '\t'))
        }
    };
    let capital = |k: usize| {
        text[toks[k].start..]
            .chars()
            .next()
            .is_some_and(char::is_uppercase)
    };
    let sentence_start = |k: usize| {
        let before = text[..toks[k].start].trim_end_matches(' ');
        before.is_empty() || before.ends_with(['.', '?', '!', '\n'])
    };

    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < n {
        if !is_number_word(&lower[i]) {
            i += 1;
            continue;
        }
        // The run of number words (with an "and" only inside hundred/thousand and its rest).
        let mut j = i + 1;
        while joined(j - 1) {
            if is_number_word(&lower[j]) {
                j += 1;
            } else if lower[j] == "and"
                && matches!(lower[j - 1].as_str(), "hundred" | "thousand")
                && joined(j)
                && is_number_word(&lower[j + 1])
            {
                j += 2;
            } else {
                break;
            }
        }
        let words: Vec<&str> = lower[i..j].iter().map(String::as_str).collect();
        let value = parse(&words);
        let int_end = j;
        // A decimal: "point" and one or more digit words, repeated ("two point one point three").
        let mut decimals: Vec<String> = Vec::new();
        if value.is_some() {
            while joined(j - 1)
                && lower[j] == "point"
                && joined(j)
                && digit_word(&lower[j + 1]).is_some()
            {
                let mut digits = String::new();
                j += 1;
                while let Some(d) = digit_word(&lower[j]) {
                    digits.push(d);
                    j += 1;
                    if !(j < n && joined(j - 1)) {
                        break;
                    }
                }
                decimals.push(digits);
            }
        }
        let end = j; // exclusive token index of the whole run
        let first_byte = toks[i].start;
        let last_byte = toks[end - 1].end;

        let capitals = (i..end).filter(|k| capital(*k)).count();
        // After the run: the next word, when it is joined to the run by a space or hyphen.
        let after_word = if joined(end - 1) { Some(end) } else { None };
        // A capital word that is not a sentence's first, or a capital run and a capital word after it
        // ("Nine Inch Nails"): a name or title.
        let name_shaped = capitals > 1
            || (capitals == 1 && !(capital(i) && sentence_start(i)))
            || (capitals == 1 && after_word.is_some_and(capital));
        let ordinal = joined(int_end - 1)
            && (ORDINALS.contains(&lower[int_end].as_str())
                || DECADES.contains(&lower[int_end].as_str()));
        // A reading that goes on past the run: converting the run alone would half-convert it.
        let word = |k: usize| lower[k].as_str();
        let partly_before = i > 0 && joined(i - 1) && {
            let p = word(i - 1);
            let q = (i > 1 && joined(i - 2)).then(|| word(i - 2));
            is_oh(p)
                || is_scale(p)
                || is_number_word(p)
                || p == "point"
                || (p == "and" && q.is_some_and(is_scale))
        };
        let partly_after = joined(end - 1) && {
            let a = word(end);
            let b = joined(end).then(|| word(end + 1));
            is_oh(a)
                || is_number_word(a)
                || a == "point"
                || (is_scale(a)
                    && b.is_some_and(|b| {
                        is_number_word(b)
                            || (b == "and" && joined(end + 1) && is_number_word(word(end + 2)))
                    }))
                // "one hundred and first": the "and" is part of the ordinal.
                || (a == "and"
                    && matches!(word(end - 1), "hundred" | "thousand")
                    && b.is_some_and(|b| ORDINALS.contains(&b)))
        };
        // A digit next to the run ("twenty 5", "10-fifteen"): the text already has a number there.
        let beside_digit = text[..first_byte]
            .trim_end_matches([' ', '-'])
            .ends_with(|c: char| c.is_ascii_digit())
            || text[last_byte..]
                .trim_start_matches([' ', '-'])
                .starts_with(|c: char| c.is_ascii_digit());
        // "a m" / "p m" / "a.m." / "pm" after the run: a clock time ("Four PM" is a time, not a title).
        let am_pm = decimals.is_empty()
            && joined(int_end - 1)
            && (matches!(lower[int_end].as_str(), "pm")
                || (matches!(lower[int_end].as_str(), "a" | "p")
                    && int_end + 1 < n
                    && lower[int_end + 1] == "m"
                    && (joined(int_end)
                        || &text[toks[int_end].end..toks[int_end + 1].start] == ".")));
        let cue_after = decimals.is_empty()
            && joined(int_end - 1)
            && (AFTER.contains(&lower[int_end].as_str())
                || AFTER_MORE.contains(&lower[int_end].as_str())
                || am_pm);
        // A lone capitalised number word with a cue after it and no capital word after that is a number
        // ("No wait, Four dollars"); one followed by a capital word is a title ("Seven Days").
        let capital_number =
            capitals == 1 && cue_after && (am_pm || !after_word.is_some_and(capital));
        let name = name_shaped && !capital_number;
        // A prefix word ("page six", "version two"), or "half past" / "quarter to" ("half past three").
        let cue_before = i > 0
            && joined(i - 1)
            && (BEFORE.contains(&lower[i - 1].as_str())
                || (matches!(lower[i - 1].as_str(), "past" | "to")
                    && i > 1
                    && joined(i - 2)
                    && matches!(lower[i - 2].as_str(), "half" | "quarter")));
        // "one" is also the pronoun and the idiom ("one by one", "page one more time"): a figure only
        // with a clock mark, with a real unit and no pronoun cue before it, or as a label in a series
        // ("day three, not day one") that ends its phrase.
        let pronoun_before = i > 0 && joined(i - 1) && PRONOUN_CUES.contains(&word(i - 1));
        let unit_next = if value == Some(1) {
            let clock_mark = cue_after && (am_pm || word(int_end) == "o'clock");
            let unit = cue_after && real_unit(word(int_end)) && !pronoun_before;
            let phrase_ends = after_word.is_none_or(|k| {
                matches!(word(k), "and" | "or") && joined(k) && BEFORE.contains(&word(k + 1))
            });
            // The same prefix numbers something else in this text.
            let series = i > 0
                && joined(i - 1)
                && BEFORE.contains(&word(i - 1))
                && (0..n).any(|k| {
                    k != i - 1
                        && word(k) == word(i - 1)
                        && ((joined(k) && is_number_word(word(k + 1)) && word(k + 1) != "one")
                            || text[toks[k].end..]
                                .trim_start_matches(' ')
                                .starts_with(|c: char| c.is_ascii_digit()))
                });
            clock_mark || unit || (series && phrase_ends)
        } else {
            cue_after || cue_before
        };
        // Decimals stay words (d325): "point" is as often the noun ("he raised two point three others
        // did not"), and no rule on the words alone tells them apart. The whole reading is kept.
        let guarded = name
            || ordinal
            || beside_digit
            || partly_before
            || partly_after
            || !decimals.is_empty();
        let written = match value {
            Some(v) if !guarded && (v >= 11 || unit_next) => Some(write(v, &words, cue_after)),
            // Not one number: an hour and its minutes before a m / p m are a clock time.
            None if !guarded && am_pm => clock(&words),
            _ => None,
        };
        if let Some(written) = written {
            out.push_str(&text[copied..first_byte]);
            out.push_str(&written);
            copied = last_byte;
        }
        i = end;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_numbers_become_digits() {
        for (said, written) in [
            ("I counted twenty five boxes.", "I counted 25 boxes."),
            ("There are three hundred seats.", "There are 300 seats."),
            ("Go to line forty two.", "Go to line 42."),
            (
                "We need one hundred and twenty chairs.",
                "We need 120 chairs.",
            ),
            ("It is twenty-five degrees.", "It is 25 degrees."),
            ("Eleven people came.", "11 people came."),
            ("He is ninety nine.", "He is 99."),
            ("Is it fifty or sixty?", "Is it 50 or 60?"),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
    }

    #[test]
    fn a_quantity_of_a_thousand_or_more_takes_separators_and_a_year_does_not() {
        for (said, written) in [
            (
                "The total is two thousand five hundred.",
                "The total is 2,500.",
            ),
            (
                "A grant of forty two thousand dollars.",
                "A grant of 42,000 dollars.",
            ),
            (
                "We shipped twelve thousand three hundred units.",
                "We shipped 12,300 units.",
            ),
            (
                "Costs are one hundred fifty thousand a year.",
                "Costs are 150,000 a year.",
            ),
            (
                "About one thousand people came.",
                "About 1,000 people came.",
            ),
            ("Order four thousand and twelve.", "Order 4,012."),
            ("A twenty five hundred dollar fee.", "A 2,500 dollar fee."),
            ("Two thousand and one was long ago.", "2001 was long ago."),
            (
                "In two thousand and eight the team grew by two thousand people.",
                "In 2008 the team grew by 2,000 people.",
            ),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
    }

    #[test]
    fn small_numbers_stay_words_without_a_cue() {
        for same in [
            "I have two options.",
            "Please order one more.",
            "She counted to ten.",
            "Zero chance.",
            "We made two hires last month.",
            "I want three of them and four for her.",
            "The team has five engineers and three designers.",
            "I need five.",
        ] {
            assert_eq!(to_digits(same), same);
        }
    }

    #[test]
    fn a_small_number_with_a_cue_becomes_digits() {
        for (said, written) in [
            (
                "That costs five dollars and fifty cents.",
                "That costs 5 dollars and 50 cents.",
            ),
            ("It closes at five o'clock.", "It closes at 5 o'clock."),
            (
                "It closes at five o\u{2019}clock.",
                "It closes at 5 o\u{2019}clock.",
            ),
            ("The fee is five percent.", "The fee is 5 percent."),
            ("The walk took ten minutes.", "The walk took 10 minutes."),
            (
                "I waited five minutes and then two hours.",
                "I waited 5 minutes and then 2 hours.",
            ),
            ("It was minus ten degrees.", "It was minus 10 degrees."),
            (
                "Open page six and read line three.",
                "Open page 6 and read line 3.",
            ),
            (
                "Step three comes after step two.",
                "Step 3 comes after step 2.",
            ),
            ("Version two is out.", "Version 2 is out."),
            ("It was a three-hour drive.", "It was a 3-hour drive."),
            ("Meet me at half past three.", "Meet me at half past 3."),
            ("We meet at quarter to five.", "We meet at quarter to 5."),
            ("We meet at nine a m.", "We meet at 9 a m."),
            ("It is two pm.", "It is 2 pm."),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
    }

    #[test]
    fn an_hour_and_minutes_before_a_m_or_p_m_are_a_clock_time() {
        for (said, written) in [
            (
                "We start at ten thirty a m on Monday.",
                "We start at 10:30 a m on Monday.",
            ),
            (
                "We meet at quarter to five and twelve thirty p m.",
                "We meet at quarter to 5 and 12:30 p m.",
            ),
            ("Lunch is at twelve fifteen pm.", "Lunch is at 12:15 pm."),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
        // Without a m / p m an hour and minutes are not told apart from two numbers: left alone.
        for same in [
            "The meeting is at nine fifteen.",
            "It was eleven thirty.",
            "We start at thirteen thirty a m.",
        ] {
            assert_eq!(to_digits(same), same);
        }
    }

    // d325: decimals stay words. "point" is as often the noun, and the whole reading is kept.
    #[test]
    fn decimals_stay_words() {
        for same in [
            "We shipped version two point one.",
            "Version one point two is out.",
            "Version two point one point three.",
            "Set it to zero point five.",
            "It is three point one four.",
            "It weighs two point five kilos.",
            "About twenty point five percent.",
            "We raised two point five million dollars.",
            "We paid one point two million.",
            "The rate stood at one point five percent.",
            "It grew point five percent.",
            "It is a point five dollar fee.",
            "He raised two point three others did not.",
            "On two point two people disagreed.",
            "I have two point one question.",
            "On one point one of them agreed.",
            "At one point five people were on call.",
            "At one point three days went by.",
            "That is the point one of us made.",
            "The point is clear.",
            "From that point five people left.",
        ] {
            assert_eq!(to_digits(same), same);
        }
    }

    #[test]
    fn a_run_that_is_not_one_number_is_left_whole() {
        for same in [
            "Call five five five one two one two.",
            "It was built in nineteen eighty four.",
            "The contract ends in twenty twenty six.",
            "It is room one twenty four.",
            "The room is seven eleven, not seven twelve.",
            "It was fifty fifty.",
            "I said a hundred and one reasons.",
            "A hundred percent sure.",
            "About a hundred people came.",
            "It is twelve ninety nine.",
            "I work nine to five, twenty four seven.",
        ] {
            assert_eq!(to_digits(same), same);
        }
    }

    #[test]
    fn ordinals_decades_names_and_titles_stay() {
        for same in [
            "It happened in the twenty first century.",
            "Take the first one, then the thirty second one.",
            "On the twenty-first of June.",
            "I grew up in the nineteen nineties.",
            "We read Catch Twenty Two in book club.",
            "Apollo Eleven landed and Oceans Eleven is on tonight.",
            "We met at Three Rivers on Friday.",
            "Nine Inch Nails played last night.",
            "She is called Fifty Cent.",
            "Henry the Eighth had six wives.",
            "Formula One is on tonight.",
        ] {
            assert_eq!(to_digits(same), same);
        }
        // A capital at a sentence start is only a capital.
        assert_eq!(
            to_digits("Meet at noon. Twenty five people. Fifty or sixty?"),
            "Meet at noon. 25 people. 50 or 60?"
        );
    }

    // d325: a "one" that may be the pronoun or an idiom is a figure only with a real unit cue.
    #[test]
    fn a_doubtful_one_needs_a_real_unit() {
        for same in [
            "We went through the list one by one.",
            "Check each item one by one.",
            "I was in a one on one with her.",
            "Give me one or two examples.",
            "Book the room one or two times.",
            "Go round the room one at a time.",
            "They help one another.",
            "Check the page one more time.",
            "Try that step one more time.",
            "Read the chapter one evening.",
            "Sort each row one after another.",
            "Turn to page one of the report.",
            "Now we are back to square one.",
            "One of them is here.",
            "This is the one and only.",
            "Wait one second.",
            "I knew her at one time.",
            "Turn to page one.",
            "Step one, open the lid.",
            "Meet at half past one.",
            "He took a non-room one.",
            "I want the bigger room one.",
        ] {
            assert_eq!(to_digits(same), same);
        }
        for (said, written) in [
            ("It costs one dollar.", "It costs 1 dollar."),
            ("The rate is one percent.", "The rate is 1 percent."),
            ("Call me at one p m.", "Call me at 1 p m."),
            ("It closes at one o'clock.", "It closes at 1 o'clock."),
            ("Open on day one and day three.", "Open on day 1 and day 3."),
            ("Compare line one or line two.", "Compare line 1 or line 2."),
            (
                "Be ready on day three, not day one.",
                "Be ready on day 3, not day 1.",
            ),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
    }

    // d325: an ordinal, "oh", "point" or scale word the figure would leave behind keeps the whole reading.
    #[test]
    fn a_reading_that_is_not_all_used_stays_whole() {
        for same in [
            "It is the one hundred and first episode.",
            "This is her two hundred and second day.",
            "You are the one thousand and third visitor.",
            "Meet at nine oh five a m.",
            "The flight is eleven oh five.",
            "It happened in twenty oh eight.",
            "Be there at oh five hundred.",
            "It reads twenty point oh five.",
            "It was two point twenty.",
            "Set it to twelve point five oh.",
            "It costs two million five hundred thousand dollars.",
            "We grew by one million and twenty.",
        ] {
            assert_eq!(to_digits(same), same);
        }
        for (said, written) in [
            ("One hundred and five came first.", "105 came first."),
            (
                "The first twenty five pages are done.",
                "The first 25 pages are done.",
            ),
            ("We had twenty, oh, five more.", "We had 20, oh, five more."),
            ("Twenty million and counting.", "20 million and counting."),
        ] {
            assert_eq!(to_digits(said), written, "{said}");
        }
    }

    // d325: a number with "point" right before or after it is never converted, whatever cue follows.
    #[test]
    fn a_number_beside_point_is_never_converted() {
        for same in [
            "two point five percent",
            "one point twenty five",
            "two point five million dollars",
            "version one point one",
            "three point five hours",
            "fifteen point agenda",
            "a twenty point lead",
            "at that point twenty five people left",
            "From that point twenty people left.",
            "At that point five dollars was enough.",
        ] {
            assert_eq!(to_digits(same), same);
        }
        // Punctuation between them: not beside the number any more.
        assert_eq!(
            to_digits("At that point, twenty five people left."),
            "At that point, 25 people left."
        );
    }

    #[test]
    fn text_next_to_digits_is_left_alone() {
        for same in [
            "I bought 3 apples and 12 pears.",
            "I have 3 apples and two pears.",
            "Call 555-1212 at 9:15.",
            "It is 5 twenty.",
            "Add twenty 5 more.",
            "It was 10-fifteen.",
        ] {
            assert_eq!(to_digits(same), same);
        }
    }

    #[test]
    fn everything_outside_a_run_is_kept_byte_for_byte() {
        let said = "  Caf\u{e9}\t\u{3042} thirty  seven, ok \u{2014} ";
        // Spaces and tabs between the words are one phrase; a line break is not.
        assert_eq!(to_digits(said), "  Caf\u{e9}\t\u{3042} 37, ok \u{2014} ");
        assert_eq!(
            to_digits("twenty\tfive and twenty\nfive"),
            "25 and 20\nfive"
        );
        assert_eq!(
            to_digits("  twenty five\tboxes \n and forty-two! "),
            "  25\tboxes \n and 42! "
        );
        assert_eq!(to_digits(""), "");
        assert_eq!(to_digits("   "), "   ");
        assert_eq!(to_digits("twenty"), "20");
    }

    // A unit next to a thousands quantity makes it a quantity, never a year.
    #[test]
    fn a_quantity_with_a_unit_is_not_a_year() {
        assert_eq!(
            to_digits("I paid two thousand fifty dollars."),
            "I paid 2,050 dollars."
        );
        assert_eq!(
            to_digits("It weighs two thousand twenty kilos."),
            "It weighs 2,020 kilos."
        );
        assert_eq!(to_digits("In two thousand twenty six."), "In 2026.");
    }

    // "one" with a time unit is a pronoun or an idiom; a capitalised number word with a cue is a number
    // (a recogniser capitalises after "No wait,"), but a title like "Seven Days" stays.
    #[test]
    fn one_day_stays_and_a_capital_number_with_a_cue_converts() {
        assert_eq!(to_digits("Wait one minute."), "Wait one minute.");
        assert_eq!(to_digits("It cost one dollar."), "It cost 1 dollar.");
        assert_eq!(
            to_digits("Let's meet at three PM No wait, Four PM."),
            "Let's meet at 3 PM No wait, 4 PM."
        );
        assert_eq!(
            to_digits("Seven Days and Ten Years After."),
            "Seven Days and Ten Years After."
        );
        assert_eq!(to_digits("Be there on day three."), "Be there on day 3.");
        assert_eq!(to_digits("at three p.m. today"), "at 3 p.m. today");
    }

    #[test]
    fn the_rule_is_idempotent() {
        for said in [
            "We counted twenty five boxes and 12 crates.",
            "That costs five dollars and fifty cents.",
            "Version two point one point three at nine a m.",
            "One of the twenty five boxes is broken.",
            "Two thousand and one.",
            "We start at ten thirty a m and pay forty two thousand dollars.",
        ] {
            let once = to_digits(said);
            assert_eq!(to_digits(&once), once, "{said}");
        }
    }

    // The traps (written apart from this rule: the Planner's d257-number-traps.toml and VC's
    // d257-vc-extra-traps.toml, copied here). Scoring as their headers say: the output decides by
    // expect / expect_any / contains only (a "never" hit only names the failure); a keep case may
    // change only to a listed form; the rule is idempotent on every case. Cases with a `setting` or
    // the light-edit path need the rewrite pipeline, not this function: they are tested where
    // `to_digits` is wired in.
    #[test]
    fn the_trap_files() {
        let strip = |s: &str| s.trim_end_matches('.').to_string();
        let (mut failed, mut missed, mut ran) = (Vec::new(), Vec::new(), 0);
        for file in [
            include_str!("numbers_traps.toml"),
            include_str!("numbers_traps_vc.toml"),
        ] {
            let file: toml::Value = file.parse().unwrap();
            for case in file["case"].as_array().unwrap() {
                let id = case["id"].as_str().unwrap();
                let class = case["class"].as_str().unwrap();
                if case.get("setting").is_some() || class == "light_edit_path" {
                    continue;
                }
                ran += 1;
                let input = case["input"].as_str().unwrap();
                let out = to_digits(input);
                let mut ok: Vec<String> = Vec::new();
                for key in ["expect", "expect_any"] {
                    match case.get(key) {
                        Some(toml::Value::String(s)) => ok.push(s.clone()),
                        Some(toml::Value::Array(a)) => {
                            ok.extend(a.iter().map(|s| s.as_str().unwrap().to_string()))
                        }
                        _ => {}
                    }
                }
                let mut why = Vec::new();
                if !ok.is_empty() && !ok.iter().any(|e| strip(e) == strip(&out)) {
                    why.push(format!("output {out:?} is not an expected form"));
                }
                if let Some(need) = case.get("contains").and_then(toml::Value::as_str) {
                    if !out.contains(need) {
                        why.push(format!("output lacks {need:?}"));
                    }
                }
                if to_digits(&out) != out {
                    why.push("not idempotent".to_string());
                }
                if !why.is_empty() {
                    let hits: Vec<String> = case["never"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b.as_str())
                        .filter(|b| out.to_lowercase().contains(&b.to_lowercase()))
                        .map(str::to_string)
                        .collect();
                    failed.push(format!("{id} ({class}): {} {hits:?}", why.join("; ")));
                } else if out == input && (class == "convert" || class == "mixed") {
                    missed.push(id.to_string());
                }
            }
        }
        assert!(ran >= 120, "only {ran} cases ran");
        // d325: decimals stay words, so h7 ("two point five kilos") is left as said.
        failed.retain(|f| !f.starts_with("h7 "));
        assert!(failed.is_empty(), "FAIL: {failed:#?}");
        // Left alone on purpose: c8 ("one twenty four" is not one number), m5 (an ordinal run) and x11
        // ("a hundred" has no number before it). Any other convert case left alone is a regression.
        assert_eq!(missed, ["c8", "m5", "x11"], "missed convert cases");
    }
}
