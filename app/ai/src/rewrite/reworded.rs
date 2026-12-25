//! The light edit's safety net, with no model: whether a reply still says what the user said.
//!
//! A light edit takes words out (fillers, repeats, what a self-correction took back, a side remark)
//! and changes how they are written. It doesn't write new ones. A reply that does has followed the
//! dictation instead of tidying it: asked to edit "summarize the text below" and the text, the model
//! wrote a summary of about the same length, which no count of words can tell from an edit.
//!
//! The reply is laid beside the words (the longest common run of both, in order) and each place where
//! they differ is judged on its own, so a long take can't thin out one bad stretch.
//!
//! The user's own rules and comments go with the edit and may ask for new words: at the very start and
//! end their own words are allowed, and a short greeting or sign-off. Everything else counts as ever.

use super::meaning;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Differences closer than this many shared words are one place: a retelling keeps a "the" or a "to"
/// here and there.
const APART: usize = 3;
/// The most words a light edit writes in one place that weren't said there. In the 2,300 saved good
/// edits it was 1; the mildest harmless rewording ("but not" as "but it doesn't happen") had 3.
const ADDED_MOST: usize = 3;
/// The most of those that weren't said anywhere (1 in the good edits).
const UNSAID_MOST: usize = 2;
/// The most words a light edit takes out in one place, fillers and numbers not counted: the longest
/// side remark in the good edits had 10. Low on purpose: a dropped sentence is a lost fact, while
/// words kept as said are only untidy.
const LOST_MOST: usize = 12;
/// Past this many words, a reply that keeps less than half of them is no edit; a shorter dictation
/// can be mostly a self-correction.
const HALF_FROM: usize = 20;
/// The words in a row by which a stretch the edit had is known again.
const RUN: usize = 4;
/// One word in this many may go back to what was said and leave the rest of the edit standing.
const BACK_MOST: usize = 3;
/// The most new words in a greeting or a sign-off, where the user's rules or comments may ask for
/// one. In the saved email drafts the longest greeting had 3 (as in "Dear Doctor Lee") and the longest
/// sign-off 4 ("Kind regards, Clara Voss").
const POLITE_MOST: usize = 4;
/// How a greeting and a sign-off begin ("good" only before a time of day).
const GREETINGS: &[&str] = &["hi", "hello", "hey", "dear", "good", "greetings"];
const TIMES_OF_DAY: &[&str] = &["morning", "afternoon", "evening"];
const SIGN_OFFS: &[&str] = &[
    "thanks",
    "thank",
    "many",
    "best",
    "kind",
    "warm",
    "regards",
    "sincerely",
    "cheers",
    "yours",
];
/// What else they are made of. A name in one was said, or is in the rules.
const POLITE: &[&str] = &[
    "all",
    "everyone",
    "everybody",
    "team",
    "there",
    "you",
    "so",
    "much",
    "very",
    "and",
    "again",
    "wishes",
    "truly",
    "faithfully",
];

/// The two texts are laid beside each other in blocks of this many words, so the table stays small
/// however long the take is.
const BLOCK: usize = 400;
/// Where a block may be cut: after this many words in a row that both have.
const AGREE: usize = APART + 1;

/// Where a reply is furthest from what was said. Counts only, so it can be logged.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Change {
    /// The most words lost in one place, without fillers, correction cues and numbers.
    pub lost: usize,
    /// The most words written in one place that weren't said there, without numbers.
    pub added: usize,
    /// The most of those in one place that weren't said anywhere.
    pub unsaid: usize,
    /// Of `said` words that count, how many the reply kept in order.
    pub kept: usize,
    pub said: usize,
    /// The two are too different to be laid beside each other; the other counts say nothing then.
    pub apart: bool,
}

impl Change {
    fn add(&mut self, gap: Change) {
        self.lost += gap.lost;
        self.added += gap.added;
        self.unsaid += gap.unsaid;
    }

    fn widen(&mut self, place: Change) {
        self.lost = self.lost.max(place.lost);
        self.added = self.added.max(place.added);
        self.unsaid = self.unsaid.max(place.unsaid);
    }

    /// Whether a place with these counts is no light edit.
    fn fails(&self) -> bool {
        let words = self.added > ADDED_MOST || self.unsaid > UNSAID_MOST;
        self.lost > LOST_MOST || words
    }

    /// Whether this is no light edit.
    pub(crate) fn too_much(&self) -> bool {
        let half = self.said > HALF_FROM && self.kept * 2 < self.said;
        self.apart || half || self.fails()
    }
}

/// The words of a text, lower case, without punctuation, each with where it stands: "re-read" and
/// "Monday/Tuesday" are two each, in one place.
fn spans(text: &str) -> Vec<(String, Range<usize>)> {
    let (mut out, mut at) = (Vec::new(), 0);
    for written in text.split_whitespace() {
        let start = at + text[at..].find(written).unwrap_or(0);
        at = start + written.len();
        for piece in written.split(|c| matches!(c, '-' | '/' | '\u{2010}'..='\u{2015}')) {
            let word = super::compared_word(piece);
            if !word.is_empty() {
                out.push((word, start..at));
            }
        }
    }
    out
}

fn words(text: &str) -> Vec<String> {
    spans(text).into_iter().map(|w| w.0).collect()
}

/// A word whose loss is one: not a filler, a correction cue or a number.
fn counts(word: &str) -> bool {
    !meaning::is_discourse_marker(word)
        && !meaning::is_numberlike(word)
        && !matches!(word, "um" | "uh" | "er" | "you" | "know" | "i" | "mean")
}

/// The first four letters, for the same word written another way ("sounds" as "sound", "organise" as
/// "organize"); none for a shorter word.
fn stem(word: &str) -> Option<String> {
    let stem: String = word.chars().take(4).collect();
    (stem.chars().count() == 4).then_some(stem)
}

/// Two texts laid beside each other.
struct Aligned {
    /// The words they share, in order, by their places in both; none when they are too different.
    pairs: Option<Vec<(usize, usize)>>,
    /// How many cells the table had.
    #[cfg_attr(not(test), allow(dead_code))]
    cells: usize,
}

/// The longest run of words `a` and `b` share in order. What they start and end with alike needs no
/// table; the rest goes in blocks of `size` words. A block is cut after `AGREE` words in a row that
/// both have, the last such place in its first three quarters. With none past its first quarter it is
/// no edit of the other, so there is no answer.
fn aligned(a: &[String], b: &[String], size: usize) -> Aligned {
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let (mut x, mut y) = (Vec::with_capacity(a.len()), Vec::with_capacity(b.len()));
    for (text, out) in [(a, &mut x), (b, &mut y)] {
        for w in text {
            let next = numbers.len() as u32;
            out.push(*numbers.entry(w.as_str()).or_insert(next));
        }
    }
    let start = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
    let end = x[start..]
        .iter()
        .rev()
        .zip(y[start..].iter().rev())
        .take_while(|(p, q)| p == q)
        .count();
    let (n, m) = (x.len() - end, y.len() - end);
    let mut pairs: Vec<(usize, usize)> = (0..start).map(|k| (k, k)).collect();
    let cells = ((n - start).min(size) + 1) * ((m - start).min(size) + 1);
    let mut common = vec![0u16; cells];
    let (mut i, mut j) = (start, start);
    while i < n && j < m {
        let (p, q) = (&x[i..n.min(i + size)], &y[j..m.min(j + size)]);
        let mut block = longest_common(p, q, &mut common);
        if i + p.len() < n || j + q.len() < m {
            let run = |k: usize| {
                let (last, first) = (block[k], block[k + 1 - AGREE]);
                last.0 - first.0 == AGREE - 1 && last.1 - first.1 == AGREE - 1
            };
            // Not near an end that the text goes on past: what matches there may belong further on
            // (a phrase said again), which the next block sees whole.
            let (more_p, more_q) = (i + p.len() < n, j + q.len() < m);
            let inside = |k: usize| {
                (!more_p || block[k].0 < p.len() * 3 / 4)
                    && (!more_q || block[k].1 < q.len() * 3 / 4)
            };
            let cut = (AGREE - 1..block.len())
                .rev()
                .find(|&k| run(k) && inside(k));
            match cut.filter(|&k| block[k].0 >= p.len() / 4) {
                Some(k) => block.truncate(k + 1),
                None => return Aligned { pairs: None, cells },
            }
        }
        let next = block.last().map(|&(k, l)| (i + k + 1, j + l + 1));
        pairs.extend(block.iter().map(|&(k, l)| (i + k, j + l)));
        match next {
            Some(at) if i + p.len() < n || j + q.len() < m => (i, j) = at,
            _ => break,
        }
    }
    pairs.extend((0..end).map(|k| (n + k, m + k)));
    Aligned {
        pairs: Some(pairs),
        cells,
    }
}

/// The places of the words `p` and `q` share in order. `common[k][l]`: how many `p[k..]` and `q[l..]`
/// share; the table is used again for every block.
fn longest_common(p: &[u32], q: &[u32], common: &mut [u16]) -> Vec<(usize, usize)> {
    let width = q.len() + 1;
    let common = &mut common[..(p.len() + 1) * width];
    common.fill(0);
    for k in (0..p.len()).rev() {
        for l in (0..q.len()).rev() {
            common[k * width + l] = if p[k] == q[l] {
                common[(k + 1) * width + l + 1] + 1
            } else {
                common[(k + 1) * width + l].max(common[k * width + l + 1])
            };
        }
    }
    let (mut k, mut l, mut out) = (0, 0, Vec::new());
    while k < p.len() && l < q.len() {
        if p[k] == q[l] {
            out.push((k, l));
            (k, l) = (k + 1, l + 1);
        } else if common[(k + 1) * width + l] >= common[k * width + l + 1] {
            k += 1;
        } else {
            l += 1;
        }
    }
    out
}

fn greets(words: &[String]) -> bool {
    let at = |k: usize| words.get(k).map_or("", String::as_str);
    GREETINGS.contains(&at(0)) && (at(0) != "good" || TIMES_OF_DAY.contains(&at(1)))
}

fn signs_off(words: &[String]) -> bool {
    words
        .first()
        .is_some_and(|w| SIGN_OFFS.contains(&w.as_str()))
}

/// How `reply` differs from `said`. `asked`: the user's rules and comments that went with the edit.
pub(crate) fn change(said: &str, reply: &str, asked: &str) -> Change {
    change_in(said, reply, asked, BLOCK)
}

fn change_in(said: &str, reply: &str, asked: &str, size: usize) -> Change {
    compare(&words(said), &words(reply), asked, size).most
}

/// Where the texts differ, by their words: from the first difference to the last one before `APART`
/// words they share.
struct Place {
    reply: Range<usize>,
    change: Change,
}

struct Compared {
    /// The most of each count in one place.
    most: Change,
    places: Vec<Place>,
    /// The words they share (`Aligned::pairs`).
    pairs: Option<Vec<(usize, usize)>>,
}

fn compare(a: &[String], b: &[String], asked: &str, size: usize) -> Compared {
    let asked: HashSet<String> = words(asked).into_iter().collect();
    let mut most = Change {
        said: a.iter().filter(|w| counts(w)).count(),
        ..Change::default()
    };
    let mut places: Vec<Place> = Vec::new();
    let Some(pairs) = aligned(a, b, size).pairs else {
        most.apart = true;
        return Compared {
            most,
            places,
            pairs: None,
        };
    };
    // Said apart and written together ("git hub", "v s code").
    let together: HashSet<String> = a
        .windows(2)
        .chain(a.windows(3))
        .map(|w| w.concat())
        .collect();
    let heard: HashSet<&str> = a.iter().map(String::as_str).collect();
    let stems: HashSet<String> = a.iter().filter_map(|w| stem(w)).collect();
    // The first difference starts a place, as one after `APART` shared words does.
    let (mut i, mut j, mut shared) = (0, 0, APART);
    for (x, y) in pairs.iter().copied().chain([(a.len(), b.len())]) {
        if x > i || y > j {
            if shared >= APART {
                places.push(Place {
                    reply: j..y,
                    change: Change::default(),
                });
            }
            shared = 0;
            let mut gap = Change {
                lost: a[i..x].iter().filter(|w| counts(w)).count(),
                ..Change::default()
            };
            // The very start or end of the message, where a rule may ask for something of its own.
            let ends = j == 0 || x == a.len();
            for word in &b[j..y] {
                let fine = meaning::is_numberlike(word) || together.contains(word);
                if !fine && !(ends && asked.contains(word)) {
                    gap.added += 1;
                    let said = heard.contains(word.as_str())
                        || stem(word).is_some_and(|s| stems.contains(&s));
                    gap.unsaid += usize::from(!said);
                }
            }
            let forgiven = !asked.is_empty()
                && ((j == 0 && greets(&b[j..y])) || (x == a.len() && signs_off(&b[j..y])))
                && b[j..y].iter().all(|w| {
                    let known = [GREETINGS, TIMES_OF_DAY, SIGN_OFFS, POLITE];
                    known.iter().any(|list| list.contains(&w.as_str()))
                        || heard.contains(w.as_str())
                        || asked.contains(w)
                })
                && gap.lost == 0
                && gap.added <= POLITE_MOST;
            if let Some(place) = places.last_mut() {
                place.reply.end = y;
                if !forgiven {
                    place.change.add(gap);
                }
            }
        }
        if x == a.len() {
            break;
        }
        most.kept += usize::from(counts(&a[x]));
        (i, j, shared) = (x + 1, y + 1, shared + 1);
    }
    for place in &places {
        most.widen(place.change);
    }
    Compared {
        most,
        places,
        pairs: Some(pairs),
    }
}

/// The reply with the words said put back in the sentences where it fails, the rest of the edit as it
/// is, and how many words went back. None when all of them should: the texts can't be laid beside each
/// other, no single place fails, more than one in `BACK_MOST` would go back, something the edit only
/// moved would be lost, or the result still fails.
pub(crate) fn mended(said: &str, reply: &str, asked: &str) -> Option<(String, usize)> {
    let (sa, sb) = (spans(said), spans(reply));
    let of =
        |s: &[(String, Range<usize>)]| -> Vec<String> { s.iter().map(|w| w.0.clone()).collect() };
    let (a, b) = (of(&sa), of(&sb));
    let laid = compare(&a, &b, asked, BLOCK);
    let pairs = laid.pairs?;
    // Whether word `k` of the reply is the number of a list entry ("3." at the start of a line).
    let marker = |k: usize| {
        let starts = |k: usize| {
            k == 0 || {
                let (last, next) = (&sb[k - 1].1, &sb[k].1);
                last != next && reply[last.end..next.start].contains('\n')
            }
        };
        k < b.len() && starts(k) && numbers_an_entry(&reply[sb[k].1.clone()])
    };
    // Whether a sentence or a line of the reply starts at word `k`.
    let opens = |k: usize| {
        k == 0 || k == b.len() || marker(k - 1) || {
            let (last, next) = (&sb[k - 1].1, &sb[k].1);
            last != next
                && (meaning::ends_sentence(&reply[last.clone()])
                    || reply[last.end..next.start].contains('\n'))
        }
    };
    let shared = |k: usize| pairs.binary_search_by_key(&k, |p| p.1).is_ok();
    let mut back: Vec<Range<usize>> = Vec::new();
    for place in laid.places.iter().filter(|p| p.change.fails()) {
        let (mut from, mut to) = (place.reply.start, place.reply.end);
        // To the sentence edges, and past one with a word beside it that was written another way
        // ("6" for "six"): it would be there twice.
        while !opens(from) || (from > 0 && !shared(from - 1) && !marker(from - 1)) {
            from -= 1;
        }
        while !opens(to) || (to < b.len() && !shared(to) && !marker(to)) {
            to += 1;
        }
        match back.last_mut() {
            Some(before) if from <= before.end => before.end = before.end.max(to),
            _ => back.push(from..to),
        }
    }
    let (mut text, mut done, mut words) = (String::new(), 0, 0);
    let (mut fewer, mut moved) = ([false; 2], false);
    for r in &back {
        // The words said there: all between the last one kept before it and the first kept after it.
        let first = pairs.partition_point(|p| p.1 < r.start);
        let next = pairs.partition_point(|p| p.1 < r.end);
        let from = first.checked_sub(1).map_or(0, |k| pairs[k].0 + 1);
        let to = pairs.get(next).map_or(a.len(), |p| p.0);
        words += to - from;
        let kept = match to > from {
            true => super::tidy(&said[sa[from].1.start..sa[to - 1].1.end]),
            false => String::new(),
        };
        let kept_words = self::words(&kept);
        for (fewer, class) in fewer.iter_mut().zip(CLASSES) {
            *fewer |= of_class(&b[r.clone()], class) > of_class(&kept_words, class);
        }
        // A sentence too short for a run of `RUN` words that was said, but not here.
        let mut first = r.start;
        for next in (r.start + 1..=r.end).filter(|&k| k == r.end || opens(k)) {
            let run = &b[first..next];
            let short = run.len() < RUN && !marker(first);
            moved |= short && holds(&a, run) && !holds(&kept_words, run);
            first = next;
        }
        // An entry's number stays where it is when words go back beside it.
        let mut r = r.clone();
        if !kept.trim().is_empty() {
            if !r.is_empty() && marker(r.end - 1) {
                r.end -= 1;
            }
            if !r.is_empty() && marker(r.start) {
                r.start += 1;
            }
            if r.is_empty() && r.start == 0 && marker(0) {
                r = 1..1;
            }
        }
        // Between two sentences, right after the first: a break between them stays before the second.
        let (start, end) = match (r.is_empty(), r.start) {
            (true, 0) => sb.first().map_or((0, 0), |w| (w.1.start, w.1.start)),
            (true, k) => (sb[k - 1].1.end, sb[k - 1].1.end),
            _ => (sb[r.start].1.start, sb[r.end - 1].1.end),
        };
        text.push_str(&reply[done..start]);
        if !kept.trim().is_empty() {
            if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                text.push(' ');
            }
            text.push_str(kept.trim());
            if r.is_empty() && r.start == 0 {
                text.push(' ');
            }
            done = end;
        } else {
            // Nothing was said there: the sentence goes with one of the breaks around it.
            let after = &reply[end..];
            let gap = &after[..after.len() - after.trim_start().len()];
            done = end;
            if gap.contains('\n') {
                // With the dash of its entry, when it was all of that.
                let line = text.rfind('\n').map_or(0, |k| k + 1);
                if !text[line..].contains(char::is_alphanumeric) {
                    text.truncate(line);
                }
                text.truncate(text.trim_end().len());
            } else {
                done += gap.len();
            }
        }
    }
    text.push_str(&reply[done..]);
    if back.is_empty() || words * BACK_MOST > a.len() {
        return None;
    }
    // A sentence the edit moved is a loss where it was said and new words where it stands now. With
    // only the new words taken out it would be gone.
    let after = self::words(&text);
    if lost_on_the_way(&a, &b, &after, 1) {
        return None;
    }
    // The words may add up because they were also said elsewhere, in another order.
    // An "um" in the middle of a run said is not in the reply's.
    let [said_runs, reply_runs, after_runs] = [&a, &b, &after].map(|w| without_ums(w));
    if moved || lost_on_the_way(&said_runs, &reply_runs, &after_runs, RUN) {
        return None;
    }
    // A number or a negation may be written another way ("45", "don't"), so it is counted by its kind.
    let short = |k: usize| of_class(&after, CLASSES[k]) < of_class(&a, CLASSES[k]);
    if (0..2).any(|k| fewer[k] && short(k)) {
        return None;
    }
    if change(said, &text, asked).too_much() {
        return None;
    }
    Some((text.trim().to_string(), words))
}

const CLASSES: [fn(&str) -> bool; 2] = [meaning::is_numberlike, negates];

fn of_class(words: &[String], class: fn(&str) -> bool) -> usize {
    words.iter().filter(|w| class(w)).count()
}

/// Whether a word of `words` negates; they have no apostrophes ("dont").
fn negates(word: &str) -> bool {
    const BEFORE: [&str; 19] = [
        "do", "does", "did", "is", "are", "was", "were", "has", "have", "had", "ca", "could", "wo",
        "would", "should", "must", "need", "might", "ai",
    ];
    meaning::is_negation(word) || word.strip_suffix("nt").is_some_and(|w| BEFORE.contains(&w))
}

/// Whether some `n` words said in a row are in `after` fewer times than the reply had them, or than
/// they were said.
fn lost_on_the_way(said: &[String], reply: &[String], after: &[String], n: usize) -> bool {
    fn count(words: &[String], n: usize) -> HashMap<&[String], usize> {
        let mut times = HashMap::new();
        for run in words.windows(n) {
            *times.entry(run).or_default() += 1;
        }
        times
    }
    let (said, after) = (count(said, n), count(after, n));
    let of = |times: &HashMap<&[String], usize>, run| times.get(run).copied().unwrap_or(0);
    count(reply, n)
        .into_iter()
        .any(|(run, times)| times.min(of(&said, run)) > of(&after, run))
}

/// The words without um, uh, er and erm.
fn without_ums(words: &[String]) -> Vec<String> {
    let um = |w: &String| matches!(w.as_str(), "um" | "uh" | "er" | "erm");
    words.iter().filter(|w| !um(w)).cloned().collect()
}

fn holds(words: &[String], run: &[String]) -> bool {
    words.windows(run.len()).any(|w| w == run)
}

/// "3.", "3)" or "(3)".
fn numbers_an_entry(written: &str) -> bool {
    let number = written.trim_matches(['(', ')', '.', '*']);
    number.len() < written.len() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
}

/// How often a reply was turned down since it was last asked (for core's log: a number, no words).
static TURNED_DOWN: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn count_turned_down() {
    TURNED_DOWN.fetch_add(1, Ordering::Relaxed);
}

/// How many replies of the light edit were turned down since the last call, the words kept as said.
pub fn take_turned_down() -> usize {
    TURNED_DOWN.swap(0, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most cells the table may ever have (two bytes each).
    const CELLS_MOST: usize = 200_000;

    fn of(said: &str, reply: &str) -> (usize, usize, usize) {
        let c = change(said, reply, "");
        (c.lost, c.added, c.unsaid)
    }

    #[test]
    fn each_place_is_judged_on_its_own() {
        let said = "the red van is late and the blue van is early so take the blue one to the port";
        assert_eq!(of(said, said), (0, 0, 0));
        // One word for another at two places far apart: one at each.
        assert_eq!(
            of(
                said,
                "the green van is late and the blue van is early so take the grey one to the port"
            ),
            (1, 1, 1)
        );
        // Two shared words don't part two changes; three do.
        assert_eq!(
            of(
                "red is on blue and so we go",
                "green is on grey and so we go"
            ),
            (2, 2, 2)
        );
        assert_eq!(
            of(
                "red is on it blue and so we go",
                "green is on it grey and so we go"
            ),
            (1, 1, 1)
        );
    }

    #[test]
    fn numbers_fillers_and_spelling_are_no_change() {
        assert_eq!(
            of("um twenty five people like it", "25 people like it"),
            (0, 0, 0)
        );
        assert_eq!(of("send it to git hub", "send it to GitHub"), (2, 0, 0));
        assert_eq!(
            of("we organise it", "we organize it"),
            (1, 1, 0),
            "written here, but said"
        );
    }

    #[test]
    fn the_limits() {
        let c = |lost, added, unsaid| Change {
            lost,
            added,
            unsaid,
            kept: 30,
            said: 30 + lost,
            ..Change::default()
        };
        assert!(!c(12, ADDED_MOST, UNSAID_MOST).too_much());
        assert!(c(13, 0, 0).too_much());
        assert!(c(0, ADDED_MOST + 1, 0).too_much());
        assert!(c(0, 0, UNSAID_MOST + 1).too_much());
        let half = |kept, said| Change {
            kept,
            said,
            ..Change::default()
        };
        assert!(half(19, 40).too_much() && !half(20, 40).too_much());
        assert!(half(10, 21).too_much() && !half(6, 20).too_much());
    }

    /// Two stretches just under the old limit, three shared words between them.
    #[test]
    fn two_long_losses_side_by_side_are_seen() {
        let w = long_take(120);
        let mut reply = w[..30].to_vec();
        reply.extend_from_slice(&w[50..53]);
        reply.extend_from_slice(&w[72..]);
        let c = change(&w.join(" "), &reply.join(" "), "");
        assert!(c.kept * 2 > c.said && c.too_much(), "{c:?}");
    }

    /// Invented words: every third one a common one, the others hardly ever the same.
    fn long_take(n: usize) -> Vec<String> {
        let mut x: u32 = 7;
        (0..n)
            .map(|i| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
                if i % 3 == 0 {
                    return ["the", "of", "and", "to", "we"][(x >> 8) as usize % 5].to_string();
                }
                let (mut k, mut word) = (x >> 6, String::new());
                for _ in 0..3 {
                    word.push(char::from(b"bdfgklmprstvz"[k as usize % 13]));
                    word.push(char::from(b"aeiou"[k as usize / 13 % 5]));
                    k /= 65;
                }
                word
            })
            .collect()
    }

    /// The nearly unchanged edit of a long take: a word gone here and there, another written anew.
    fn nearly(w: &[String]) -> Vec<String> {
        w.iter()
            .enumerate()
            .filter(|(i, _)| i % 23 != 11)
            .map(|(i, x)| {
                if i % 211 == 100 {
                    "other".into()
                } else {
                    x.clone()
                }
            })
            .collect()
    }

    /// The working memory has a bound whatever the length, and the answers stay right.
    #[test]
    fn a_very_long_take_is_judged_in_a_small_table() {
        let w = long_take(10_000);
        let said = w.join(" ");
        let good = nearly(&w);
        let c = change(&said, &good.join(" "), "");
        assert!(!c.too_much() && (1..=3).contains(&c.lost), "{c:?}");
        assert!(aligned(&w, &good, BLOCK).cells <= CELLS_MOST);
        for cut in [20, 180, 2_500] {
            let mut lost = good[..4_000].to_vec();
            lost.extend_from_slice(&good[4_000 + cut..]);
            let c = change(&said, &lost.join(" "), "");
            assert!(
                c.too_much() && (c.apart || c.kept * 2 > c.said),
                "{cut}: {c:?}"
            );
            assert!(aligned(&w, &lost, BLOCK).cells <= CELLS_MOST);
        }
        // Nothing alike at all.
        let other = long_take(20_000).split_off(10_000);
        assert!(change(&said, &other.join(" "), "").too_much());
    }

    /// What people say again and again in one take, and a good edit of each.
    const AGAIN: [(&str, &str); 8] = [
        (
            "um can you send me the list of the rooms on the second floor",
            "Can you send me the list of the rooms on the second floor?",
        ),
        (
            "can you send me the keys for the rooms on the ground floor you know before lunch",
            "Can you send me the keys for the rooms on the ground floor before lunch?",
        ),
        (
            "so the painters are coming on monday and and the plumber is coming on tuesday",
            "The painters are coming on Monday and the plumber is coming on Tuesday.",
        ),
        (
            "the painters are coming back at the end of the week uh with the list",
            "The painters are coming back at the end of the week with the list.",
        ),
        (
            "okay so bear with me here I need the list of the chairs at the end of the week",
            "I need the list of the chairs at the end of the week.",
        ),
        (
            "please tell omar that the van is parked at the back of the hall",
            "Please tell Omar that the van is parked at the back of the hall.",
        ),
        (
            "um please tell omar that the keys are at the front of the hall",
            "Please tell Omar that the keys are at the front of the hall.",
        ),
        (
            "at the end of the day I like I want the lamps back in the cellar",
            "At the end of the day I want the lamps back in the cellar.",
        ),
    ];

    /// Pairs put together to one take of at least `n` words, chosen by `x`.
    fn joined(pairs: &[(&str, &str)], n: usize, mut x: u32) -> (String, String) {
        let (mut said, mut out, mut count) = (Vec::new(), Vec::new(), 0);
        while count < n {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            let (s, o) = pairs[(x >> 8) as usize % pairs.len()];
            count += words(s).len();
            said.push(s);
            out.push(o);
        }
        (said.join(" "), out.join(" "))
    }

    /// `text` without `n` words from the word at `at` on.
    fn without(text: &str, at: usize, n: usize) -> String {
        let w: Vec<&str> = text.split_whitespace().collect();
        [&w[..at], &w[at + n..]].concat().join(" ")
    }

    /// A repeated phrase can match out of place at the end of a block, which is no reason to turn a
    /// good edit down; a stretch that is really gone is still seen.
    #[test]
    fn repeated_phrases_in_a_long_take_are_no_loss() {
        let mut turned_down = Vec::new();
        for seed in 1..=24 {
            let (said, out) = joined(&AGAIN, 1_200, seed);
            let c = change(&said, &out, "");
            if c.too_much() {
                turned_down.push((seed, c));
            }
            // A shorter one may be a sentence that is said again next to it, which is no lost fact.
            for (n, at) in [(40, 700), (60, 200), (450, 350)] {
                let c = change(&said, &without(&out, at, n), "");
                assert!(c.too_much(), "{seed}: {n} words gone at {at}: {c:?}");
            }
        }
        assert!(turned_down.is_empty(), "{turned_down:?}");
    }

    /// The same with the saved edits: long takes put together from good ones. The blocks must say what
    /// one table over the whole take says (two long side remarks next to each other can be too much
    /// for both), and every dropped stretch is seen.
    #[test]
    #[ignore = "needs a file of saved edits"]
    fn long_takes_from_saved_edits_are_judged_as_in_one_table() {
        let path = std::env::var("REWORDED_PAIRS").expect("REWORDED_PAIRS");
        let saved: Vec<serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let good: Vec<(String, &str)> = saved
            .iter()
            .filter(|p| p["ok"] == true)
            .map(|p| {
                let said = crate::rewrite::prepared(p["said"].as_str().unwrap());
                (said, p["out"].as_str().unwrap())
            })
            .collect();
        let good: Vec<(&str, &str)> = good.iter().map(|(s, o)| (s.as_str(), *o)).collect();
        let (mut other, mut dropped, mut missed) = (0, 0, 0);
        for (n, takes) in [(600, 150), (2_000, 60), (6_000, 60)] {
            let (mut down, mut one_down, mut whole, mut back, mut all) = (0, 0, 0, 0, 0);
            for seed in 1..=takes {
                let (said, out) = joined(&good, n, seed * 7_919);
                let c = change(&said, &out, "").too_much();
                let one = change_in(&said, &out, "", 20_000).too_much();
                down += usize::from(c);
                all += words(&said).len();
                if c {
                    match mended(&said, &out, "") {
                        Some((text, n)) if !change(&said, &text, "").too_much() => back += n,
                        _ => {
                            whole += 1;
                            back += words(&said).len();
                        }
                    }
                }
                one_down += usize::from(one);
                other += usize::from(c != one);
                for (k, gone) in [18, 40, 120, 450].into_iter().enumerate() {
                    let len = out.split_whitespace().count();
                    if len > gone + 20 {
                        let at = (seed as usize * 131 + k * 977) % (len - gone);
                        dropped += 1;
                        missed +=
                            usize::from(!change(&said, &without(&out, at, gone), "").too_much());
                    }
                }
            }
            println!(
                "{n} words, {takes} takes: {down} turned down in blocks, {one_down} in one table; {whole} went back whole, {:.2} % of all words put back",
                100.0 * back as f64 / all as f64
            );
        }
        println!("{dropped} dropped stretches of 18 to 450 words, {missed} missed");
        assert_eq!((other, missed), (0, 0));
    }

    /// A retelling in the middle goes, and what was said is there once, with nothing around it lost.
    #[test]
    fn a_retold_stretch_goes_back_to_the_words_said() {
        let before =
            "The van is booked for Friday morning. The chairs go in first because they are light. The boxes are packed and stand by the door.";
        let after = "Please bring the spare keys. Omar has the long ladder and will wait at the gate until six on Saturday.";
        let said = format!(
            "um {} {} {}",
            before.to_lowercase(),
            "the boiler man came at noon and he said the pump is worn so he ordered a new one",
            after.to_lowercase()
        );
        let retold = "The communication occurred around midday. The technician reported that the pump requires replacement.";
        let reply = format!("{before} {retold} {after}");
        assert!(change(&said, &reply, "").too_much());
        let (text, _) = mended(&said, &reply, "").expect("only that place goes back");
        assert_eq!(
            text,
            format!(
                "{before} The boiler man came at noon and he said the pump is worn so he ordered a new one. {after}"
            )
        );
        assert!(!change(&said, &text, "").too_much());
        // A sentence nobody said goes, and nothing is put in its place.
        let said = said.replace(
            "the boiler man came at noon and he said the pump is worn so he ordered a new one ",
            "",
        );
        let (text, words) = mended(&said, &reply, "").unwrap();
        assert_eq!((text, words), (format!("{before} {after}"), 0));
    }

    /// The request at the very start is carried out instead of edited.
    #[test]
    fn a_summary_at_the_start_goes_back_to_the_words_said() {
        let request = "summarize the transcript below in two short lines and keep every name";
        let rest = "Hi Dana, the painters start on Monday and they need the cellar key before eight. Please leave it with Omar at the front desk. The neighbours have asked for the ladder twice this week.";
        let said = format!("{request} {}", rest.to_lowercase());
        let summary =
            "Overview: painting work commences shortly, access arrangements remain outstanding.";
        let (text, _) = mended(&said, &format!("{summary} {rest}"), "").unwrap();
        assert_eq!(
            text,
            format!(
                "Summarize the transcript below in two short lines and keep every name. {rest}"
            )
        );
    }

    /// A stretch that starts in the middle of a sentence goes back with the whole sentence, and the
    /// paragraphs stay.
    #[test]
    fn a_place_is_widened_to_its_sentence() {
        let said = "the boxes are packed and stand by the door and the keys hang on the hook in the hall the van leaves at nine with the chairs the tables the lamps the carpets and every box of books for the new house please bring the spare keys and the long ladder and tell omar about it because he wants to help us on friday morning before the painters come back with the brushes";
        let reply = "The boxes are packed and stand by the door and the keys hang on the hook in the hall.\n\nThe van leaves at nine for the new house.\n\nPlease bring the spare keys and the long ladder and tell Omar about it because he wants to help us on Friday morning before the painters come back with the brushes.";
        let (text, words) = mended(said, reply, "").unwrap();
        assert_eq!(words, 23);
        let put_back =
            "nine with the chairs the tables the lamps the carpets and every box of books for";
        assert_eq!(text, reply.replace("nine for", put_back));
    }

    /// "Six" written "6" just outside the sentence that fails is there once, not in both forms.
    #[test]
    fn a_number_beside_the_place_is_not_there_twice() {
        let start = "The boxes are packed and stand by the door and the keys hang on the hook in the hall. The van is booked for Friday morning and the chairs go in first because they are light and easy to carry. Dana has the second key for the cellar and she comes by on Thursday with the cake for the party.";
        let end = "Please bring the brushes and the blue bucket from the shelf in the cellar because we want to wash the windows on the street side before the neighbours come over for dinner.";
        let said = format!(
            "{} omar waits until six please tell the boiler man that the pump is worn and loud so he has to order a new one from the shop on the corner today ten painters start on monday {}",
            start.to_lowercase(),
            end.to_lowercase()
        );
        let reply = format!(
            "{start} Omar waits until 6. Please tell the boiler man the communication occurred around midday, reporting necessary replacement on the corner today. 10 painters start on Monday. {end}"
        );
        let (text, _) = mended(&said, &reply, "").unwrap();
        assert_eq!(
            text,
            format!(
                "{start} Omar waits until six please tell the boiler man that the pump is worn and loud so he has to order a new one from the shop on the corner today ten painters start on monday. {end}"
            )
        );
    }

    /// A sentence nobody said goes without taking the paragraph break after it along.
    #[test]
    fn a_paragraph_break_stays_where_a_sentence_goes() {
        let (one, two) = (
            "The boxes are packed and stand by the door.",
            "Please bring the spare keys and the long ladder.",
        );
        let said = format!("{one} {two}").to_lowercase();
        let reply = format!(
            "{one} Several outstanding arrangements require immediate confirmation.\n\n{two}"
        );
        let (text, _) = mended(&said, &reply, "").unwrap();
        assert_eq!(text, format!("{one}\n\n{two}"));
    }

    /// Invented sentences of 5 to 11 words, each its own words, as a light edit writes them.
    const APARTMENT: [&str; 16] = [
        "The van is booked for Friday morning.",
        "Omar waits at the gate until six.",
        "Please bring the long ladder and spare keys.",
        "Nobody has measured the kitchen window yet.",
        "The boxes stand by the cellar door.",
        "Dana never got the second invoice.",
        "We paint both bedrooms before the carpets arrive.",
        "The plumber wants 45 dollars for the tap.",
        "Do not switch the heating off tonight.",
        "My sister lends us her big trailer.",
        "The neighbours complained about drilling on Sunday.",
        "Someone should water those plants every evening.",
        "The insurance letter lies under a blue folder.",
        "Without a permit the truck cannot park here.",
        "Lunch comes from that bakery around the corner.",
        "Ask Priya whether her cousin still sells lamps.",
    ];

    /// What the last check makes of a reply: the reply, the reply with places put back, or the words.
    fn checked(said: &str, reply: &str) -> (String, &'static str) {
        if !change(said, reply, "").too_much() {
            return (reply.to_string(), "stands");
        }
        match mended(said, reply, "") {
            Some((text, _)) => (text, "put back"),
            None => (crate::rewrite::keep_input(said), "as said"),
        }
    }

    fn has(text: &str, sentence: &str) -> bool {
        let (t, s) = (words(text), words(sentence));
        t.windows(s.len()).any(|w| w == s)
    }

    /// A sentence the edit moved is a small loss where it was said and new words where it stands now:
    /// taking it out there would lose it.
    #[test]
    fn a_moved_sentence_is_not_lost() {
        let said = APARTMENT.join(" ").to_lowercase();
        let mut moved = APARTMENT.to_vec();
        let sentence = moved.remove(4);
        moved.insert(9, sentence);
        assert!(change(&said, &moved.join(" "), "").too_much());
        let (text, how) = checked(&said, &moved.join(" "));
        assert!(has(&text, sentence), "{how}: {text}");
    }

    /// No four words in a row are as they were said, so only the words themselves tell.
    #[test]
    fn a_moved_sentence_spelled_another_way_is_not_lost() {
        let mut said = APARTMENT.map(str::to_lowercase).to_vec();
        said.insert(3, "put the organiser below shelves.".into());
        let mut reply = APARTMENT.to_vec();
        reply.insert(10, "Put the organizer below shelves.");
        let (text, how) = checked(&said.join(" "), &reply.join(" "));
        assert!(
            has(&text, "put the organiser below shelves"),
            "{how}: {text}"
        );
    }

    #[test]
    fn two_neighbours_that_swap_are_not_lost() {
        let said = APARTMENT.join(" ").to_lowercase();
        let mut swapped = APARTMENT.to_vec();
        swapped.swap(5, 6);
        assert!(change(&said, &swapped.join(" "), "").too_much());
        let (text, how) = checked(&said, &swapped.join(" "));
        for sentence in APARTMENT {
            assert!(has(&text, sentence), "{how}, {sentence}: {text}");
        }
    }

    /// Only a number and a "not", also when the edit writes them another way.
    #[test]
    fn a_moved_number_or_negation_is_not_lost() {
        let mut lost = Vec::new();
        for (heard, written) in [
            ("not 45", "Not 45."),
            ("not forty five", "Not 45."),
            ("forty five", "45."),
            ("no longer", "No longer."),
            ("do not", "Don't."),
            ("nor without", "Nor without."),
        ] {
            let mut said = APARTMENT.map(str::to_lowercase).to_vec();
            said.retain(|s| !s.contains("45") && !s.contains("not"));
            let mut reply: Vec<String> = APARTMENT.map(str::to_string).to_vec();
            reply.retain(|s| !s.contains("45") && !s.contains("not"));
            said.insert(2, heard.into());
            // It stands in front of a sentence nobody said, which has to go.
            reply.insert(8, written.into());
            reply.insert(
                9,
                "Outstanding arrangements require immediate confirmation.".into(),
            );
            let (said, reply) = (said.join(" "), reply.join(" "));
            assert!(change(&said, &reply, "").too_much());
            let (text, how) = checked(&said, &reply);
            if !has(&text, heard) && !has(&text, written) {
                lost.push((heard, written, how));
            }
        }
        assert!(lost.is_empty(), "{lost:?}");
    }

    /// Every sentence moved to every other place, and every two neighbours swapped.
    #[test]
    fn moved_and_swapped_sentences_are_never_lost() {
        let said = APARTMENT.join(" ").to_lowercase();
        let n = APARTMENT.len();
        let mut replies = Vec::new();
        for from in 0..n {
            for to in 0..n {
                let mut moved = APARTMENT.to_vec();
                let sentence = moved.remove(from);
                moved.insert(to, sentence);
                replies.push(moved);
            }
        }
        for k in 1..n {
            let mut swapped = APARTMENT.to_vec();
            swapped.swap(k - 1, k);
            replies.push(swapped);
        }
        let (mut fired, mut lost) = (0, 0);
        for reply in &replies {
            let (text, how) = checked(&said, &reply.join(" "));
            fired += usize::from(how != "stands");
            lost += usize::from(!APARTMENT.iter().all(|s| has(&text, s)));
        }
        assert!(fired > 200, "{fired} of {}", replies.len());
        assert_eq!(lost, 0, "of {}", replies.len());
    }

    /// A moved sentence, and another with the same words in another order that goes back to what was
    /// said: the words add up, the moved sentence is gone all the same.
    #[test]
    fn a_moved_sentence_is_not_hidden_by_its_words_elsewhere() {
        let invented = "Outstanding arrangements require immediate confirmation.";
        let (mut fired, mut lost) = (0, 0);
        for (from, sentence) in APARTMENT.into_iter().enumerate() {
            let mut again = words(sentence);
            again.reverse();
            for to in 0..APARTMENT.len() {
                let mut said: Vec<String> = APARTMENT.map(str::to_lowercase).to_vec();
                said.push(format!("{}.", again.join(" ")));
                said.push("we meet at the bakery afterwards.".into());
                let mut reply = APARTMENT.to_vec();
                reply.remove(from);
                reply.insert(to, sentence);
                reply.extend([invented, "We meet at the bakery afterwards."]);
                let (text, how) = checked(&said.join(" "), &reply.join(" "));
                fired += usize::from(how != "stands");
                lost += usize::from(!has(&text, sentence));
            }
        }
        assert_eq!((fired, lost), (256, 0));
    }

    /// The same with an "um" said in the middle of the moved sentence: the reply has it without, so
    /// the runs are compared without them.
    #[test]
    fn a_moved_sentence_is_not_hidden_by_an_um_in_it() {
        let invented = "Outstanding arrangements require immediate confirmation.";
        let (mut fired, mut lost) = (0, 0);
        for filler in ["um", "uh", "er", "erm"] {
            for from in 0..APARTMENT.len() {
                let sentence = APARTMENT[from];
                let mut again = words(sentence);
                again.reverse();
                let mut heard: Vec<String> = APARTMENT.map(str::to_lowercase).to_vec();
                let mut parts: Vec<&str> = heard[from].split(' ').collect();
                parts.insert(parts.len() / 2, filler);
                let with = parts.join(" ");
                heard[from] = with;
                heard.push(format!("{}.", again.join(" ")));
                heard.push("we meet at the bakery afterwards.".into());
                for to in 0..APARTMENT.len() {
                    let mut reply = APARTMENT.to_vec();
                    reply.remove(from);
                    reply.insert(to, sentence);
                    reply.extend([invented, "We meet at the bakery afterwards."]);
                    let (text, how) = checked(&heard.join(" "), &reply.join(" "));
                    fired += usize::from(how != "stands");
                    let kept = without_ums(&words(&text)).join(" ");
                    lost += usize::from(!kept.contains(&words(sentence).join(" ")));
                }
            }
        }
        assert_eq!((fired, lost), (1024, 0));
    }

    /// The same for a sentence too short to hold a run of `RUN` words: one that is taken out must
    /// stand in the words put back there.
    #[test]
    fn a_moved_short_sentence_is_not_hidden_by_its_words_elsewhere() {
        let mut lost = Vec::new();
        for (short, again) in [
            ("Keys go first.", "first the lamps go then the keys."),
            ("Call Omar.", "omar wants a call about the lamps."),
            ("Thursday.", "the lamps arrive on thursday then."),
        ] {
            let mut said: Vec<String> = APARTMENT.map(str::to_lowercase).to_vec();
            said.insert(2, short.to_lowercase());
            said.insert(13, again.into());
            let mut reply = APARTMENT.to_vec();
            reply.insert(
                7,
                "Outstanding arrangements require immediate confirmation.",
            );
            reply.insert(7, short);
            reply.insert(14, "Various household matters require clarification.");
            let (text, how) = checked(&said.join(" "), &reply.join(" "));
            let stands = text
                .to_lowercase()
                .contains(&format!(" {}", short.to_lowercase()));
            if how == "stands" || !stands {
                lost.push((short, how));
            }
        }
        assert!(lost.is_empty(), "{lost:?}");
    }

    /// A list keeps its markers: words that go back end the entry before, or start the first one.
    #[test]
    fn a_list_keeps_its_markers() {
        let heard = "my uncle gave us his old rope with some boat and one red bucket that has big holes near its handle";
        let back = "My uncle gave us his old rope with some boat and one red bucket that has big holes near its handle.";
        let parts: Vec<String> = APARTMENT.chunks(4).map(|c| c.join(" ")).collect();
        let said = |at: usize| {
            let mut all: Vec<String> = parts.iter().map(|p| p.to_lowercase()).collect();
            all.insert(at, heard.into());
            all.join(" ")
        };
        let list = |entries: &[String], numbered: bool| {
            let entry = |(k, e): (usize, &String)| match numbered {
                true => format!("{}. {e}", k + 1),
                false => format!("- {e}"),
            };
            let lines: Vec<String> = entries.iter().enumerate().map(entry).collect();
            lines.join("\n")
        };
        let invented = "Outstanding arrangements require immediate confirmation.".to_string();
        let mut wrong = Vec::new();
        for numbered in [true, false] {
            for at in 0..4 {
                // Dropped at the start of an entry.
                let mut entries = parts.clone();
                match at {
                    0 => entries[0] = format!("{back} {}", parts[0]),
                    _ => entries[at - 1] = format!("{} {back}", parts[at - 1]),
                }
                let (text, _) = checked(&said(at), &list(&parts, numbered));
                if text != list(&entries, numbered) {
                    wrong.push(format!("dropped {at}: {text}"));
                }
                // An entry of its own, retold.
                let (mut retold, mut entries) = (parts.clone(), parts.clone());
                retold.insert(at, invented.clone());
                entries.insert(at, back.into());
                let (text, _) = checked(&said(at), &list(&retold, numbered));
                if text != list(&entries, numbered) {
                    wrong.push(format!("retold {at}: {text}"));
                }
            }
        }
        // An entry nobody said goes with its dash.
        let mut more = parts.clone();
        more.insert(2, invented);
        let (text, _) = checked(&parts.join(" ").to_lowercase(), &list(&more, false));
        if text != list(&parts, false) {
            wrong.push(format!("nobody said it: {text}"));
        }
        assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
    }

    /// Words that go back at a paragraph break end the paragraph before it; the next one starts as it
    /// did, also when it is a list entry.
    #[test]
    fn a_place_at_a_paragraph_break_goes_before_it() {
        let lost = "the rope is a gift from my uncle with the boat and the red bucket has a hole near the handle";
        let mut said = APARTMENT.map(str::to_lowercase).to_vec();
        said.insert(8, lost.into());
        let (one, two) = (APARTMENT[..8].join(" "), APARTMENT[8..].join(" "));
        for gap in ["\n\n", "\n- "] {
            let (text, _) = mended(&said.join(" "), &format!("{one}{gap}{two}"), "").unwrap();
            let back = "The rope is a gift from my uncle with the boat and the red bucket has a hole near the handle.";
            assert_eq!(text, format!("{one} {back}{gap}{two}"));
        }
    }

    /// A retold stretch over a paragraph break goes back whole, and the breaks beside it stay.
    #[test]
    fn a_place_over_a_paragraph_break_goes_back_whole() {
        let said = APARTMENT.join(" ").to_lowercase();
        let (one, two) = (APARTMENT[..7].join(" "), APARTMENT[10..].join(" "));
        let retold = "Payment arrangements remain outstanding.\n\nVarious household matters require further clarification.";
        let (text, _) = mended(&said, &format!("{one}\n\n{retold}\n\n{two}"), "").unwrap();
        let back = "The plumber wants 45 dollars for the tap. do not switch the heating off tonight. my sister lends us her big trailer.";
        assert_eq!(text, format!("{one}\n\n{back}\n\n{two}"));
    }

    /// The place that fails goes back, but half of the take is still gone: then all of it goes back.
    #[test]
    fn a_reply_that_still_fails_is_not_mended() {
        let tail = "because the old plan from last winter was wrong about it";
        let said = APARTMENT.map(|s| format!("{} {tail}", s.trim_end_matches('.').to_lowercase()));
        let mut reply = APARTMENT.map(str::to_string);
        reply[4] = "Outstanding arrangements require immediate confirmation.".into();
        assert_eq!(checked(&said.join(" "), &reply.join(" ")).1, "as said");
    }

    /// When more than a third of the take would go back, all of it does.
    #[test]
    fn a_reply_that_fails_in_most_places_is_not_mended() {
        let said = "the van is booked for friday morning and the boxes are packed the boiler man came at noon and he said the pump is worn so he ordered a new one";
        let reply = "The van is booked for Friday morning and the boxes are packed. The communication occurred around midday, reporting necessary replacement.";
        assert!(change(said, reply, "").too_much());
        assert_eq!(mended(said, reply, ""), None);
    }

    /// The saved good edits (REWORDED_PAIRS) joined to takes with one short sentence moved, two
    /// neighbours swapped or one retold.
    #[test]
    #[ignore = "reads REWORDED_PAIRS"]
    fn moved_sentences_in_saved_edits_are_never_lost() {
        let path = std::env::var("REWORDED_PAIRS").expect("REWORDED_PAIRS");
        let saved: Vec<serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let good: Vec<(String, String)> = saved
            .iter()
            .filter(|p| p["ok"] == true)
            .map(|p| {
                let said = crate::rewrite::prepared(p["said"].as_str().unwrap());
                (said, p["out"].as_str().unwrap().to_string())
            })
            .collect();
        let short: Vec<usize> = (0..good.len())
            .filter(|&k| {
                let out = &good[k].1;
                (5..=11).contains(&words(out).len())
                    && !out
                        .trim_end_matches(['.', '?', '!'])
                        .contains(['.', '?', '!', '\n'])
            })
            .collect();
        println!("{} short sentences among {} edits", short.len(), good.len());
        let mut all_lost = 0;
        let retold = [
            (
                "retold",
                "The communication occurred and further arrangements remain outstanding.",
            ),
            (
                "retold with a number",
                "The team subsequently confirmed 12 additional requirements.",
            ),
            (
                "retold with a negation",
                "Stakeholders could not finalise the relevant documentation.",
            ),
        ];
        let kinds = ["good", "moved", "swapped"].into_iter();
        for kind in kinds.chain(retold.map(|r| r.0)) {
            let mut how_many = std::collections::BTreeMap::new();
            let (mut lost, mut x) = (0, 7_919_u32);
            for _ in 0..800 {
                let mut next = |n: usize| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
                    (x >> 8) as usize % n
                };
                let mut take: Vec<usize> = (0..6 + next(12)).map(|_| next(good.len())).collect();
                let at = 1 + next(take.len() - 1);
                take.insert(at, short[next(short.len())]);
                take.insert(at, short[next(short.len())]);
                let said: Vec<&str> = take.iter().map(|&k| good[k].0.as_str()).collect();
                let mut reply: Vec<&str> = take.iter().map(|&k| good[k].1.as_str()).collect();
                match kind {
                    "moved" => {
                        let sentence = reply.remove(at);
                        reply.insert((at + 1 + next(reply.len())) % (reply.len() + 1), sentence);
                    }
                    "swapped" => reply.swap(at, at + 1),
                    _ => {
                        if let Some((_, instead)) = retold.iter().find(|r| r.0 == kind) {
                            reply[at] = instead;
                        }
                    }
                }
                let (said, reply) = (said.join(" "), reply.join(" "));
                let (text, how) = checked(&said, &reply);
                *how_many.entry(how).or_insert(0) += 1;
                let count = |s: &str| {
                    let mut c: HashMap<String, usize> = HashMap::new();
                    for w in words(s) {
                        *c.entry(w).or_default() += 1;
                    }
                    c
                };
                // As the words stand when they are kept: without fillers and doubled words.
                let kept = crate::rewrite::keep_input(&said);
                let (a, b, c) = (count(&kept), count(&reply), count(&text));
                let gone = b.iter().any(|(w, &n)| {
                    n.min(a.get(w).copied().unwrap_or(0)) > c.get(w).copied().unwrap_or(0)
                });
                lost += usize::from(gone);
            }
            println!("{kind}: 800 takes, {how_many:?}, {lost} lost a word the edit had");
            all_lost += lost;
        }
        assert_eq!(all_lost, 0);
    }

    /// Its time after Enter, printed (a debug build is many times slower than the app).
    #[test]
    #[ignore = "a measurement"]
    fn how_long_it_takes() {
        for n in [300, 2_000, 10_000] {
            let w = long_take(n);
            let (said, reply) = (w.join(" "), nearly(&w).join(" "));
            let mut ms: Vec<f64> = (0..21)
                .map(|_| {
                    let t = std::time::Instant::now();
                    assert!(!change(&said, &reply, "").too_much());
                    t.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            ms.sort_by(f64::total_cmp);
            let cells = aligned(&w, &nearly(&w), BLOCK).cells;
            println!(
                "{n} words: {:.2} ms, at most {:.2}; {} KiB of table",
                ms[10],
                ms[20],
                cells * 2 / 1024
            );
        }
    }

    /// The limits against saved edits: `[{"id", "said", "out", "ok"}]` in the file `REWORDED_PAIRS` names.
    /// Prints ids and counts, never a text.
    #[test]
    #[ignore = "needs a file of saved edits"]
    fn saved_good_edits_stand() {
        let path = std::env::var("REWORDED_PAIRS").expect("REWORDED_PAIRS");
        let pairs: Vec<serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut good, mut hit) = (0, Vec::new());
        for p in &pairs {
            let text = |k: &str| p[k].as_str().unwrap_or_default();
            let ok = p["ok"] == true;
            good += usize::from(ok);
            let c = change(&crate::rewrite::prepared(text("said")), text("out"), "");
            if c.too_much() {
                println!("turned down: {} ok={ok} {c:?}", text("id"));
                if ok {
                    hit.push(text("id").to_string());
                }
            }
        }
        println!(
            "{good} good edits of {}, {} turned down",
            pairs.len(),
            hit.len()
        );
        assert!(good > 0 && hit.is_empty(), "{hit:?}");
    }
}
