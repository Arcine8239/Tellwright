//! The aside pass (decision 52's Gate L gap): after a light edit, one short request asks the model
//! which side remarks the draft still has, and code removes them.
//!
//! E2B keeps thinking aloud and side remarks ("I swear these invites are cursed") that the light edit
//! is told to drop; two prompt-only steps did not fix it (decision 52). A narrow question, "list the
//! side remarks, word for word", is easier for a small model than one more rule in the edit. Code then
//! does the cutting, and it never cuts what the draft card protects:
//! - a listed phrase must be found word for word in the draft, at word boundaries;
//! - a phrase with a digit, a name (a capital not at a sentence start, "I" aside) or a negation stays;
//! - if the listed phrases add up to more than half the draft's words, nothing is cut (the model
//!   listed the message);
//! - the result must keep every number, name and negation the draft had (`check_meaning`), or the
//!   draft stands.
//!
//! Content-safe cutting (d210, agent-ai-gatel-aside-content-cuts): the model's list is only a
//! proposal, and code cuts a phrase only when it is an aside by its own words, never by the model's
//! say-so: a phrase must stand as a whole clause (punctuation or the text's edge on both sides) and
//! be nothing but the fixed side-remark words of `LEADS` (only ahead of a comma, so a user's whole
//! answer like "Whatever." stays; a longer phrase that starts with them loses just those words) and
//! `REMARKS`, a closed list of whole remarks ("hold on", "what else"). A remark word that starts a
//! longer clause ("Hold on to the receipt", "What else is on the agenda?") is the message, so a
//! user's own question, request or fact is never taken for an aside however the model lists it.
//!
//! The pass can only fail toward the draft: a failed, cancelled, cut or runaway reply keeps it. A
//! reply that copies the message out line by line is stopped early (`left_the_list`); the phrases it
//! had named by then are judged like any others.

use super::meaning::{check_meaning, is_negation};
use super::prompt::lf;
use crate::llm::{Llm, Outcome, Priority, Prompt, Sampling};
use crossbeam_channel::RecvTimeoutError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const ASIDE: &str = include_str!("prompts/aside.md");

/// The reply that means the draft has no side remark.
const NONE: &str = "none";

/// The aside pass's request: the instruction, then the draft as the user message.
pub(crate) fn aside_prompt(draft: &str) -> Prompt {
    Prompt {
        prefix: lf(ASIDE.trim()),
        suffix: draft.to_string(),
    }
}

/// Asks the model for the draft's side remarks and returns the draft without them, only when the
/// draft holds a cue (`has_cue`; d263: no cue, no request). The request is made and answered here,
/// before the draft is returned, never after it in the background. Any trouble (a failed or cut
/// reply, a cancel, a reply longer than the draft) returns the draft unchanged.
pub(crate) fn drop_asides(llm: &dyn Llm, draft: &str, cancel: &AtomicBool) -> String {
    if cancel.load(Ordering::SeqCst) || draft.trim().is_empty() || !has_cue(draft) {
        return draft.to_string();
    }
    let job = llm.submit_sampled(aside_prompt(draft), Priority::Dictation, Sampling::Light);
    // Phrases copied from the draft are never much longer than the draft: a longer reply is the
    // model rewriting it, so it is stopped there and costs no more time.
    let limit = draft.len() + RUNAWAY_SLACK;
    let mut raw = String::new();
    loop {
        // A short wait, so a cancel is seen even while the model sends nothing.
        match job.tokens.recv_timeout(Duration::from_millis(50)) {
            Ok(token) => {
                raw.push_str(&token);
                if raw.len() > limit {
                    job.cancel();
                    return draft.to_string();
                }
                if token.contains('\n') {
                    if let Some(lines) = left_the_list(draft, &raw) {
                        job.cancel();
                        return without(draft, &listed(lines));
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if cancel.load(Ordering::SeqCst) {
            job.cancel();
            return draft.to_string();
        }
    }
    match job.outcome() {
        Outcome::Done => without(draft, &listed(&raw)),
        _ => draft.to_string(),
    }
}

/// d263: whether the draft holds a CUE: a word of the closed lists `REMARKS` and `LEADS` at the start
/// of a clause. Those are the only phrases `without` can cut (`safe_extent` begins with them, at a
/// clause edge), so a draft with none cannot lose a word to the aside pass and the pass is not run
/// for it: no model request, one call as before the pass. Deterministic, no model guess. Not found
/// at a clause edge ("and anyway the rest waits") or inside a longer word ("mandate"): not a cue,
/// and not cuttable either.
pub(crate) fn has_cue(draft: &str) -> bool {
    draft.char_indices().any(|(i, c)| {
        c.is_alphabetic()
            && clause_edge_before(draft, i)
            && (starts_with_item(&draft[i..], REMARKS).is_some()
                || starts_with_item(&draft[i..], LEADS).is_some())
    })
}

/// Words that are a side remark at the start of a clause: cut alone, never with what follows them
/// ("Anyway, the council changes it every month" loses "Anyway,"), and only when a comma follows.
/// Never a word that says how the user means it (honestly, frankly, seriously, obviously, to be
/// honest): that is their own voice, and Gate L (wording-02) pins it.
const LEADS: &[&str] = &[
    "so basically",
    "by the way",
    "oh well",
    "you know",
    "i mean",
    "anyway",
    "anyways",
    "basically",
    "classic",
    "typical",
    "man",
    "ugh",
];

/// Whole remarks, a closed list: a phrase that is nothing but these (and `LEADS`, with commas
/// between) goes, however it ends. Never matched as the start of a longer phrase: "Hold on to the
/// receipt" and "What else is on the agenda?" are the message.
const REMARKS: &[&str] = &[
    "long story short",
    "how do i put this",
    "what was i saying",
    "what was i going to say",
    "where was i",
    "let me think",
    "let me see",
    "what else",
    "oh right",
    "oh yeah",
    "hold on",
    "bear with me",
];

/// How far past the draft's length a reply may run (list marks, quotes, a "NONE" for a short draft).
const RUNAWAY_SLACK: usize = 40;

/// How many finished lines that name nothing to cut a reply may have before it is stopped. One is
/// common (a complaint the closed lists don't hold) and a right phrase may follow it.
const WRONG_LINES: usize = 2;

/// The finished lines of `reply`, once enough of them are wrong that the model is copying the message
/// out instead of listing side remarks. A line is wrong when `without` would cut nothing for it.
fn left_the_list<'a>(draft: &str, reply: &'a str) -> Option<&'a str> {
    let (finished, _) = reply.rsplit_once('\n')?;
    let wrong = listed(finished)
        .into_iter()
        .filter(|line| without(draft, std::slice::from_ref(line)) == draft);
    (wrong.count() >= WRONG_LINES).then_some(finished)
}

/// The phrases in the model's reply, one per line, without list marks or quotes; none for NONE.
pub(crate) fn listed(reply: &str) -> Vec<String> {
    reply
        .lines()
        .map(|line| unquoted(without_mark(line.trim())).trim().to_string())
        .filter(|p| !p.is_empty() && !p.trim_end_matches('.').eq_ignore_ascii_case(NONE))
        .collect()
}

/// A line without its list mark ("- ", "* ", "• ", "1. ", "2) ").
fn without_mark(line: &str) -> &str {
    for mark in ["- ", "* ", "\u{2022} "] {
        if let Some(rest) = line.strip_prefix(mark) {
            return rest;
        }
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        let rest = &line[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return rest;
        }
    }
    line
}

/// A phrase without the quotes around it, when it has a matching pair.
fn unquoted(phrase: &str) -> &str {
    for (open, close) in [
        ('"', '"'),
        ('\'', '\''),
        ('\u{201c}', '\u{201d}'),
        ('\u{2018}', '\u{2019}'),
    ] {
        if phrase.chars().count() >= 2 && phrase.starts_with(open) && phrase.ends_with(close) {
            return &phrase[open.len_utf8()..phrase.len() - close.len_utf8()];
        }
    }
    phrase
}

/// `draft` without the listed side remarks, under the guards in the module notes.
pub(crate) fn without(draft: &str, phrases: &[String]) -> String {
    let total = draft.split_whitespace().count();
    let mut text = draft.to_string();
    let mut removed = 0;
    for phrase in phrases {
        let Some((start, end)) = find(&text, phrase) else {
            continue;
        };
        let Some(end) = safe_extent(&text, start, end) else {
            continue;
        };
        if !removable(&text, start, end) {
            continue;
        }
        removed += text[start..end].split_whitespace().count();
        // More than half the words listed as asides: the model listed the message, so cut nothing.
        if removed * 2 > total {
            return draft.to_string();
        }
        text = cut(&text, start, end);
    }
    if removed == 0 || !check_meaning(draft, &text).is_empty() {
        return draft.to_string();
    }
    text
}

/// How many bytes of `s` the word or words `item` take up at its start (case aside, a curly
/// apostrophe as a straight one), when `item` is followed by the end or a non-letter.
fn prefix_len(s: &str, item: &str) -> Option<usize> {
    let mut chars = s.char_indices();
    for want in item.chars() {
        let (_, got) = chars.next()?;
        let got = if got == '\u{2019}' { '\'' } else { got };
        if !got.eq_ignore_ascii_case(&want) {
            return None;
        }
    }
    let end = chars.next().map_or(s.len(), |(i, _)| i);
    let next = s[end..].chars().next();
    next.is_none_or(|c| !c.is_alphanumeric() && c != '\'')
        .then_some(end)
}

/// The longest of `items` that `s` starts with: its length in bytes.
fn starts_with_item(s: &str, items: &[&str]) -> Option<usize> {
    items.iter().filter_map(|item| prefix_len(s, item)).max()
}

/// Whether `text[..start]` ends where a clause could begin: the text's start, a line break or
/// sentence or clause punctuation.
fn clause_edge_before(text: &str, start: usize) -> bool {
    let before = text[..start].trim_end_matches(' ');
    before.is_empty() || before.ends_with(['.', '!', '?', ',', ';', ':', '\n'])
}

/// Where the side remark at `text[start..end]` (a phrase the model listed) really ends, if it is
/// one by the module's rules: all of the phrase, or just the `LEADS` it starts with. None: it stays.
fn safe_extent(text: &str, start: usize, end: usize) -> Option<usize> {
    if !clause_edge_before(text, start) {
        return None;
    }
    let phrase = &text[start..end];
    let mut at = 0;
    let mut only_leads = true;
    // Where the leading `LEADS` end (before any remark).
    let mut lead_end = 0;
    while at < phrase.len() {
        if let Some(n) = starts_with_item(&phrase[at..], REMARKS) {
            only_leads = false;
            at += n;
        } else if let Some(n) = starts_with_item(&phrase[at..], LEADS) {
            at += n;
            if only_leads {
                lead_end = at;
            }
        } else {
            break;
        }
        // The commas between side-remark words belong to the remark.
        at = phrase.len() - phrase[at..].trim_start_matches([',', ' ']).len();
    }
    let after = |e: usize| text[e..].trim_start_matches(' ');
    if at >= phrase.len() {
        // Nothing but side-remark words. Leads alone go only ahead of more message ("Anyway, ...");
        // a clause of just "Whatever" or "Classic." may be the user's answer.
        let closes =
            after(end).is_empty() || after(end).starts_with(['.', '!', '?', ',', ';', ':', '\n']);
        let ok = if only_leads {
            after(end).starts_with(',')
        } else {
            closes
        };
        return ok.then_some(end);
    }
    // A longer phrase that starts with `LEADS`: only those go, and only ahead of a comma.
    if lead_end > 0 {
        let e = start + lead_end;
        return after(e).starts_with([',', ';', ':']).then_some(e);
    }
    None
}

/// Where `phrase` stands in `text`, case aside, at word boundaries (the first such place).
fn find(text: &str, phrase: &str) -> Option<(usize, usize)> {
    let phrase = phrase
        .trim()
        .trim_matches(|c: char| ".,;:!?".contains(c))
        .trim();
    if !phrase.chars().any(char::is_alphanumeric) {
        return None;
    }
    // ASCII lower case keeps every byte where it was, so the places found are places in `text`.
    let hay = text.to_ascii_lowercase();
    let straight = phrase.replace('\u{2019}', "'").to_ascii_lowercase();
    let curly = straight.replace('\'', "\u{2019}");
    for needle in [straight, curly] {
        for (start, _) in hay.match_indices(needle.as_str()) {
            let end = start + needle.len();
            let open = hay[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            let close = hay[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
            if open && close {
                return Some((start, end));
            }
        }
    }
    None
}

/// Whether the text before a place ends a sentence (or is nothing, or a line break).
fn sentence_start(before: &str) -> bool {
    let before = before.trim_end_matches(' ');
    before.is_empty() || before.ends_with(['.', '!', '?', '\n'])
}

/// "I" and its contractions: capitals that are not names.
fn is_i(word: &str) -> bool {
    matches!(
        word.replace('\u{2019}', "'").as_str(),
        "I" | "I'm" | "I'll" | "I've" | "I'd"
    )
}

/// Whether the phrase at `text[start..end]` may go: no digit, no name, no negation.
fn removable(text: &str, start: usize, end: usize) -> bool {
    let phrase = &text[start..end];
    if phrase.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let opens_sentence = sentence_start(&text[..start]);
    phrase.split_whitespace().enumerate().all(|(i, word)| {
        let core =
            word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'));
        let capital = core.chars().next().is_some_and(char::is_uppercase);
        let name = capital && !(i == 0 && opens_sentence) && !is_i(core);
        !name && !is_negation(core)
    })
}

/// `text` without `text[start..end]`, its punctuation mended: the remark's own comma goes with it,
/// a whole-sentence remark takes its full stop, and the next word gets the capital a sentence needs.
fn cut(text: &str, start: usize, end: usize) -> String {
    let mut before = text[..start].trim_end_matches(' ').to_string();
    let mut after = text[end..].trim_start_matches(' ').to_string();
    let opens_sentence = sentence_start(&before);
    match after.chars().next() {
        // The remark's own separator goes with it.
        Some(c) if ",;:".contains(c) => {
            after = after[c.len_utf8()..].trim_start_matches(' ').to_string();
        }
        Some(c) if ".!?".contains(c) => {
            if opens_sentence {
                // A whole sentence: its full stop goes too.
                after = after[c.len_utf8()..].trim_start_matches(' ').to_string();
            } else if before.ends_with([',', ';', ':']) {
                // "..., remark." ends the sentence where the remark started.
                before.pop();
            }
        }
        None if before.ends_with([',', ';', ':']) => {
            before.pop();
        }
        _ => {}
    }
    if opens_sentence {
        after = capitalized(&after);
    }
    if before.is_empty() {
        after
    } else if after.is_empty() {
        before
    } else if before.ends_with('\n') || after.starts_with(['\n', '.', '!', '?', ',', ';', ':']) {
        before + &after
    } else {
        before + " " + &after
    }
}

/// `text` with its first letter in upper case.
fn capitalized(text: &str) -> String {
    let Some((i, c)) = text.char_indices().find(|(_, c)| !c.is_whitespace()) else {
        return text.to_string();
    };
    if !c.is_lowercase() {
        return text.to_string();
    }
    format!(
        "{}{}{}",
        &text[..i],
        c.to_uppercase(),
        &text[i + c.len_utf8()..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::JobHandle;
    use std::sync::{Arc, Mutex};

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    // d263: the aside pass runs only when the draft holds a CUE. The cue list is the closed lists
    // `LEADS` and `REMARKS`, the only words `without` can ever cut (`safe_extent`), found at the
    // start of a clause. A draft with none of them cannot lose a word to the pass, so skipping the
    // pass for it loses nothing (`with_no_cue_no_listed_phrase_could_be_cut` proves it for every
    // phrase of its words): the accepted loss of the gate is nil, by construction.
    #[test]
    fn every_closed_list_word_at_a_clause_edge_is_a_cue() {
        for item in LEADS.iter().chain(REMARKS.iter()) {
            let mut chars = item.chars();
            let cap: String = chars.next().unwrap().to_uppercase().chain(chars).collect();
            for draft in [
                format!("{item}, we ship Friday."),
                format!("{cap}, we ship Friday."),
                format!("We ship Friday. {cap}. Then we meet."),
                format!("We ship Friday, {item}, then we meet."),
                format!("We ship Friday!\n{cap} then we meet."),
            ] {
                assert!(has_cue(&draft), "{draft}");
            }
        }
    }

    const NO_CUE: &[&str] = &[
        "The plan for tomorrow is simple.",
        "The man said the mandate was classical.",
        "I swear these invites are cursed.",
        "What a week. Start without me.",
        "Please hold the door, it is a long story.",
        "We ship Friday and anyway the rest waits.",
        "So I can't make it on Friday, but I'm free after six.",
        "",
        "   ",
    ];

    #[test]
    fn a_draft_with_no_listed_word_at_a_clause_edge_has_no_cue() {
        for draft in NO_CUE {
            assert!(!has_cue(draft), "{draft:?}");
        }
    }

    #[test]
    fn a_cue_is_found_whatever_the_case_and_never_inside_a_longer_word() {
        assert!(has_cue("We ship Friday. HOLD ON. Then we meet."));
        assert!(has_cue("Man, that was fast."));
        assert!(!has_cue("Mandatory training starts Monday."));
        assert!(!has_cue("Anywaysomething is not a word."));
    }

    #[test]
    fn with_no_cue_no_listed_phrase_could_be_cut() {
        for draft in NO_CUE {
            let words: Vec<&str> = draft.split_whitespace().collect();
            for i in 0..words.len() {
                for j in i + 1..=words.len() {
                    let phrase = words[i..j].join(" ");
                    assert_eq!(
                        without(draft, &list(&[phrase.as_str()])),
                        *draft,
                        "{phrase}"
                    );
                }
            }
        }
    }

    // d263, VC's attack run as a test: over generated drafts the cue test calls cue-less, `without` cuts
    // nothing for any phrase the model could list (every word span, with and without its edge punctuation,
    // and every span at once as one reply). The generator mixes the closed-list words (lower case,
    // Capitalized, UPPER) with their near misses (their parts as plain words, "Man's", "mandate") and
    // clause edges of every kind, so a cue test weaker than `safe_extent` lets a cut through and fails here.
    struct Gen(u64);

    impl Gen {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[(self.next() % items.len() as u64) as usize]
        }
    }

    fn generated_draft(g: &mut Gen) -> String {
        const PLAIN: &[&str] = &[
            "we", "ship", "Friday", "the", "plan", "report", "is", "simple", "then", "meet", "at",
            "six", "room", "it", "a", "long", "story", "short", "hold", "door", "what", "else",
            "rock", "Man's", "mandate", "anywhere", "mean", "know", "by", "way", "so", "oh",
            "right", "think", "see", "let", "me", "where", "was", "I", "to", "be", "on", "with",
            "bear",
        ];
        const SEPS: &[&str] = &[
            " ", " ", " ", " ", " ", " ", " ", " ", ", ", ". ", "! ", "? ", "; ", ": ", "\n",
        ];
        let mut out = String::new();
        for _ in 0..3 + g.next() % 12 {
            if g.next().is_multiple_of(6) {
                let item = if g.next().is_multiple_of(2) {
                    g.pick(LEADS)
                } else {
                    g.pick(REMARKS)
                };
                match g.next() % 3 {
                    0 => out.push_str(item),
                    1 => {
                        let mut c = item.chars();
                        out.extend(c.next().unwrap().to_uppercase());
                        out.push_str(c.as_str());
                    }
                    _ => out.push_str(&item.to_uppercase()),
                }
            } else {
                out.push_str(g.pick(PLAIN));
            }
            out.push_str(g.pick(SEPS));
        }
        out.trim().to_string()
    }

    #[test]
    fn with_no_cue_nothing_is_cut_over_generated_drafts() {
        let mut g = Gen(0x9E37_79B9_7F4A_7C15);
        let (mut cueless, mut cued, mut cueless_with_list_word) = (0, 0, 0);
        for _ in 0..2500 {
            let draft = generated_draft(&mut g);
            if has_cue(&draft) {
                cued += 1;
                continue;
            }
            cueless += 1;
            let lower = draft.to_lowercase();
            if LEADS
                .iter()
                .chain(REMARKS.iter())
                .any(|i| lower.contains(i))
            {
                cueless_with_list_word += 1;
            }
            let words: Vec<&str> = draft.split_whitespace().collect();
            let mut phrases: Vec<String> = Vec::new();
            for i in 0..words.len() {
                for j in i + 1..=words.len() {
                    let span = words[i..j].join(" ");
                    phrases.push(
                        span.trim_matches(|c: char| !c.is_alphanumeric())
                            .to_string(),
                    );
                    phrases.push(span);
                }
            }
            for phrase in &phrases {
                assert_eq!(
                    without(&draft, &list(&[phrase.as_str()])),
                    draft,
                    "{draft:?} lost {phrase:?} without a cue"
                );
            }
            assert_eq!(
                without(&draft, &phrases),
                draft,
                "{draft:?} lost words when every span was listed at once"
            );
        }
        assert!(
            cueless > 500 && cued > 500 && cueless_with_list_word > 150,
            "the generator must reach both sides: {cueless} cue-less, {cued} with a cue, \
             {cueless_with_list_word} cue-less holding a list word as a near miss"
        );
    }

    #[test]
    fn the_reply_lists_one_phrase_per_line() {
        assert_eq!(listed("NONE"), Vec::<String>::new());
        assert_eq!(listed(" none.\n"), Vec::<String>::new());
        assert_eq!(listed(""), Vec::<String>::new());
        assert_eq!(
            listed("- hold on\n\n\"it's been a long week\"\n1. classic\n* what a day"),
            list(&["hold on", "it's been a long week", "classic", "what a day"])
        );
    }

    #[test]
    fn a_whole_sentence_aside_goes_with_its_full_stop() {
        assert_eq!(
            without(
                "The boiler man comes at 9. Hold on. Leave the side gate open.",
                &list(&["hold on"])
            ),
            "The boiler man comes at 9. Leave the side gate open."
        );
    }

    #[test]
    fn an_opening_aside_goes_and_the_message_gets_its_capital() {
        assert_eq!(
            without("Hold on, the boiler man comes at 9.", &list(&["hold on"])),
            "The boiler man comes at 9."
        );
        assert_eq!(
            without(
                "The van is late. Typical, so start without me.",
                &list(&["Typical"])
            ),
            "The van is late. So start without me."
        );
    }

    #[test]
    fn an_aside_between_commas_leaves_one_comma() {
        assert_eq!(
            without(
                "The boiler man comes at 9, classic, so leave the gate open.",
                &list(&["classic"])
            ),
            "The boiler man comes at 9, so leave the gate open."
        );
    }

    #[test]
    fn an_aside_at_the_end_leaves_the_full_stop() {
        assert_eq!(
            without(
                "Leave the gate open, bear with me.",
                &list(&["bear with me"])
            ),
            "Leave the gate open."
        );
        assert_eq!(
            without(
                "Leave the gate open, bear with me",
                &list(&["bear with me"])
            ),
            "Leave the gate open"
        );
    }

    #[test]
    fn several_asides_go_in_turn() {
        assert_eq!(
            without(
                "Hold on, how do I put this? The van is late and the gate is locked.",
                &list(&["hold on", "how do I put this"])
            ),
            "The van is late and the gate is locked."
        );
    }

    #[test]
    fn an_aside_starting_with_i_is_not_a_name() {
        assert_eq!(
            without(
                "The van is late, what was I saying, so start without me.",
                &list(&["what was I saying"])
            ),
            "The van is late, so start without me."
        );
    }

    #[test]
    fn a_phrase_not_in_the_draft_cuts_nothing() {
        let draft = "The van is late, so start without me.";
        assert_eq!(without(draft, &list(&["what a week"])), draft);
        // Word boundaries: "classic" is not cut out of "Classical".
        let draft = "Classical music plays at the side gate all week long.";
        assert_eq!(without(draft, &list(&["classic"])), draft);
    }

    #[test]
    fn a_number_a_name_or_a_negation_is_never_cut() {
        for (draft, phrase) in [
            (
                "Leave the gate open, the van comes at 9 again, so wait for it.",
                "the van comes at 9 again",
            ),
            (
                "Leave the gate open, Priya always forgets, so check it twice.",
                "Priya always forgets",
            ),
            (
                "Leave the gate open, I can't stand this, so check it twice.",
                "I can't stand this",
            ),
        ] {
            assert_eq!(without(draft, &list(&[phrase])), draft, "{phrase}");
        }
    }

    #[test]
    fn more_than_half_the_words_cuts_nothing() {
        let draft = "Leave the side gate open tonight.";
        assert_eq!(without(draft, &list(&["Leave the side gate open"])), draft);
    }

    #[test]
    fn paragraph_gaps_stay() {
        assert_eq!(
            without(
                "The van is late today. Hold on.\n\nLeave the side gate open for them.",
                &list(&["hold on"])
            ),
            "The van is late today.\n\nLeave the side gate open for them."
        );
    }

    /// d210 (agent-ai-gatel-aside-content-cuts): the ten phrases the model listed in the Gate L rerun
    /// that were the user's own words (drafts and listed phrases as the rerun had them). Each stays.
    #[test]
    fn the_users_own_words_are_never_cut_however_the_model_lists_them() {
        for (draft, phrase) in [
            (
                "I want you to act as a travel planner. I'm going to Lisbon for 4 days in April. I'm not into museums, I like food and walking. Keep everything under 50 euros a person.",
                "museums, I like food and walking",
            ),
            (
                "I'm debugging a React app. The useEffect hook runs twice on mount in development. Why does that happen and how do I stop it?",
                "Why does that happen and how do I stop it",
            ),
            (
                "The build is broken again, and we're never merging on a Friday, so it waits for Monday.",
                "The build is broken again, and",
            ),
            (
                "The internet doesn't get switched over until the 18th, so we'll be without it for about four days, which is fine I guess. And don't pack the router.",
                "which is fine I guess",
            ),
            (
                "Reminder for myself, call Dr. Okafor's office on Tuesday at 9:15 to move the appointment.",
                "Reminder for myself, call",
            ),
            (
                "Everyone needs to send me their dietary needs by Friday, and please don't book your own flights yet; I'm getting a group rate with the travel agent this week.",
                "I'm getting a group rate with the travel agent this week",
            ),
            (
                "The printer on the third floor is jammed again. Can someone call facilities about it?",
                "Can someone call facilities about it",
            ),
            (
                "The meeting is at the office on Main Street this week.",
                "Avenue this week",
            ),
            ("Call me back around four, if that works.", "if that works"),
            (
                "I think we should move the launch to Thursday.",
                "I think",
            ),
        ] {
            assert_eq!(without(draft, &list(&[phrase])), draft, "{phrase}");
        }
    }

    /// d210: a side remark is cut when it is one by its own words, so the model's list can't take a
    /// fact or a request with it.
    #[test]
    fn a_remark_by_its_own_words_goes() {
        for (draft, phrase, want) in [
            (
                "The kickoff is moved to 2:30. Bear with me. The room is still B12.",
                "Bear with me",
                "The kickoff is moved to 2:30. The room is still B12.",
            ),
            (
                "Let me think, what else? Oh right, the invoice for Harper and Co needs to go out by Friday.",
                "Let me think, what else",
                "Oh right, the invoice for Harper and Co needs to go out by Friday.",
            ),
            (
                "So basically, long story short, the client approved the second mockup.",
                "So basically, long story short",
                "The client approved the second mockup.",
            ),
        ] {
            assert_eq!(without(draft, &list(&[phrase])), want, "{phrase}");
        }
    }

    /// d210: a listed phrase that starts with a side-remark word loses that word and nothing else.
    #[test]
    fn only_the_leading_remark_word_goes_from_a_longer_phrase() {
        assert_eq!(
            without(
                "The bin collection moved to Thursday. Anyway, the council changes it every month, so put the recycling out tonight.",
                &list(&["Anyway, the council changes it every month"])
            ),
            "The bin collection moved to Thursday. The council changes it every month, so put the recycling out tonight."
        );
        assert_eq!(
            without(
                "The bike shop called. Man, I've been waiting forever for this. The new chain is in and it's 35 dollars.",
                &list(&["Man, I've been waiting forever for this"])
            ),
            "The bike shop called. I've been waiting forever for this. The new chain is in and it's 35 dollars."
        );
    }

    /// Gate L rerun3 (wording-02): a word that says how the user means it is theirs, never a side remark.
    #[test]
    fn a_stance_word_the_user_said_stays() {
        for word in [
            "Honestly",
            "Frankly",
            "Seriously",
            "Obviously",
            "To be honest",
        ] {
            let draft = format!("{word}, the new onboarding flow feels clunky to me.");
            assert_eq!(
                without(&draft, &list(&[format!("{word},").as_str()])),
                draft,
                "{word}"
            );
            assert_eq!(
                without(
                    &draft,
                    &list(&[
                        format!("{word}, the new onboarding flow feels clunky to me").as_str()
                    ])
                ),
                draft,
                "{word} with its clause"
            );
        }
    }

    /// d210: a remark word inside a request or a question is not a side remark.
    #[test]
    fn a_request_or_a_question_with_a_remark_word_stays() {
        for (draft, phrase) in [
            (
                "The van is late. Please let me think about it, and send the invoice.",
                "Please let me think about it",
            ),
            (
                "The van is late. Let me think, can you send the invoice to Harper?",
                "Let me think, can you send the invoice to Harper",
            ),
            (
                "The van is late. Hold on, you need to sign the form.",
                "Hold on, you need to sign the form",
            ),
            (
                "The van is late. Anyway the room is B12.",
                "Anyway the room is B12",
            ),
            // vb (asides b4d1ffdd): a remark word opens a request, a question or a fact.
            ("Hold on to the receipt.", "Hold on to the receipt"),
            ("Hold on to the receipt.", "Hold on"),
            ("What else is on the agenda?", "What else is on the agenda"),
            ("What else is on the agenda?", "What else"),
            (
                "Let me see the contract before signing.",
                "Let me see the contract before signing",
            ),
            (
                "I keep forgetting to renew the licence.",
                "I keep forgetting to renew the licence",
            ),
            (
                "I swear the key is under the mat.",
                "I swear the key is under the mat",
            ),
            ("What a great proposal.", "What a great proposal"),
            // A lead that is the user's whole answer.
            ("Is it fine? Whatever.", "Whatever"),
            ("Is it fine? Classic.", "Classic"),
        ] {
            assert_eq!(without(draft, &list(&[phrase])), draft, "{phrase}");
        }
    }

    #[test]
    fn the_aside_prompt_is_short_and_its_example_is_from_no_fixture() {
        let p = aside_prompt("text");
        assert_eq!(p.suffix, "text");
        // 214 now (a 200 cap was set before the prompt reached its present length).
        assert!(crate::tokens::estimate(&p.prefix) <= 220, "{}", p.prefix);
        assert!(p.prefix.contains("reply NONE"));
        // Decision 50's rule for a prompt example: not from a fixture, not on a fixture's topic.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/dictation");
        for entry in std::fs::read_dir(dir).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path())
                .unwrap()
                .to_lowercase();
            for word in ["boiler", "side gate", "hold on", "long week"] {
                assert!(!text.contains(word), "a fixture has {word:?}");
            }
        }
    }

    /// A model that answers each request with the next scripted reply.
    struct Replies {
        replies: Mutex<Vec<(String, Outcome)>>,
        got: Mutex<Vec<(Prompt, Priority, Sampling)>>,
        cancels: Mutex<Vec<Arc<AtomicBool>>>,
    }

    impl Replies {
        fn new(replies: &[(&str, Outcome)]) -> Replies {
            Replies {
                replies: Mutex::new(
                    replies
                        .iter()
                        .rev()
                        .map(|(r, o)| (r.to_string(), o.clone()))
                        .collect(),
                ),
                got: Mutex::new(Vec::new()),
                cancels: Mutex::new(Vec::new()),
            }
        }
    }

    impl Llm for Replies {
        fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
            self.submit_sampled(prompt, prio, Sampling::Styled)
        }

        fn prefill(&self, _prefix: &str) {}

        fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
            let (reply, end) = self
                .replies
                .lock()
                .unwrap()
                .pop()
                .expect("a scripted reply");
            let (tx, rx) = crossbeam_channel::unbounded();
            for piece in reply.chars().collect::<Vec<_>>().chunks(5) {
                tx.send(piece.iter().collect()).unwrap();
            }
            let (outcome_tx, outcome) = crossbeam_channel::bounded(1);
            outcome_tx.send(end).unwrap();
            self.got.lock().unwrap().push((prompt, prio, sampling));
            let cancel = Arc::new(AtomicBool::new(false));
            self.cancels.lock().unwrap().push(cancel.clone());
            JobHandle {
                tokens: rx,
                cancel,
                outcome,
            }
        }
    }

    const DRAFT: &str = "The boiler man comes at 9, classic, so leave the side gate open.";

    /// d283 (agent-ai-gatel-aside-content-cuts, check c): the ten passages the pass once cut out of the
    /// eval fixtures, in the fixtures' expected text, and VB's six sentences. Each sits after a real side
    /// remark, so the pass runs, and the model lists the remark and the passage: only the remark goes.
    /// The filler keeps every listed phrase under half the draft, so the half-the-words guard is not
    /// what saves them.
    #[test]
    fn d283_no_passage_the_pass_ever_cut_is_cut_when_the_model_lists_it() {
        const FILLER: &str =
            "The rest of the plan is the same as last week, so the team can go ahead today.";
        for (text, passage) in [
            (
                "I want you to act as a travel planner. I'm going to Lisbon for 4 days in April. I'm not into museums, I like food and walking. Keep everything under 50 euros a person.",
                "I like food and walking",
            ),
            (
                "I'm debugging a React app, the useEffect hook runs twice on mount in development. Why does that happen and how do I stop it?",
                "Why does that happen and how do I stop it",
            ),
            (
                "The build is broken again, and we're never merging on a Friday, so it waits for Monday.",
                "The build is broken again",
            ),
            (
                "The internet doesn't get switched over until the 18th, so we'll be without wifi for about four days, which is fine I guess.",
                "which is fine I guess",
            ),
            (
                "Reminder for myself: call Dr. Okafor's office on Tuesday at 9:15 to move the appointment.",
                "Reminder for myself",
            ),
            (
                "Please don't book your own flights yet, I'm getting a group rate with the travel agent this week.",
                "I'm getting a group rate with the travel agent this week",
            ),
            (
                "The printer on the third floor is jammed again. Can someone call facilities about it?",
                "Can someone call facilities about it",
            ),
            ("The meeting is at the office on Main Street this week.", "this week"),
            ("Call me back at around four, if that works.", "if that works"),
            ("I think we should move the meeting to Friday afternoon.", "I think"),
            ("Hold on to the receipt.", "Hold on to the receipt"),
            ("What else is on the agenda?", "What else is on the agenda"),
            (
                "Let me see the contract before signing.",
                "Let me see the contract before signing",
            ),
            (
                "I keep forgetting to renew the licence.",
                "I keep forgetting to renew the licence",
            ),
            (
                "I swear the key is under the mat.",
                "I swear the key is under the mat",
            ),
            ("What a great proposal.", "What a great proposal"),
        ] {
            let kept = format!("{text} {FILLER}");
            let draft = format!("Hold on. {kept}");
            let reply = format!("Hold on\n{passage}");
            let llm = Replies::new(&[(reply.as_str(), Outcome::Done)]);
            let out = drop_asides(&llm, &draft, &AtomicBool::new(false));
            assert_eq!(out, kept, "{passage}");
        }
    }

    #[test]
    fn the_pass_asks_the_model_and_cuts_what_it_lists() {
        let llm = Replies::new(&[("classic", Outcome::Done)]);
        let out = drop_asides(&llm, DRAFT, &AtomicBool::new(false));
        assert_eq!(
            out,
            "The boiler man comes at 9, so leave the side gate open."
        );
        let got = llm.got.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, aside_prompt(DRAFT));
        assert_eq!(got[0].1, Priority::Dictation);
        assert_eq!(got[0].2, Sampling::Light);
    }

    #[test]
    fn none_or_any_trouble_keeps_the_draft() {
        for (reply, end) in [
            ("NONE", Outcome::Done),
            ("classic", Outcome::Failed("server down".into())),
            ("classic", Outcome::Truncated),
        ] {
            let llm = Replies::new(&[(reply, end.clone())]);
            assert_eq!(
                drop_asides(&llm, DRAFT, &AtomicBool::new(false)),
                DRAFT,
                "{end:?}"
            );
        }
    }

    #[test]
    fn a_runaway_reply_is_cancelled_and_keeps_the_draft() {
        let long = format!("classic\n{}", "and more ".repeat(40));
        let llm = Replies::new(&[(long.as_str(), Outcome::Done)]);
        assert_eq!(drop_asides(&llm, DRAFT, &AtomicBool::new(false)), DRAFT);
        assert!(llm.cancels.lock().unwrap()[0].load(Ordering::SeqCst));
    }

    /// The model copies the message out line by line: the second line that names nothing to cut ends the
    /// reply, long before it is as long as the draft. What it named rightly by then still goes.
    #[test]
    fn a_reply_that_leaves_the_list_is_stopped_at_its_second_wrong_line() {
        const LONG: &str = "The boiler man comes at 9, classic, so leave the side gate open. \
            The spare key is under the blue pot. Ring me when he has gone.";
        const CUT: &str = "The boiler man comes at 9, so leave the side gate open. \
            The spare key is under the blue pot. Ring me when he has gone.";
        let (first, second) = (
            "The spare key is under the blue pot.",
            "Ring me when he has gone.",
        );
        for (lines, want, stopped) in [
            (vec![first, second, "The boiler"], LONG, true),
            (vec!["classic", first, second, "The boiler"], CUT, true),
            (vec![first, "classic", second, "The boiler"], CUT, true),
            // One wrong line is no reason to stop: a right one may follow.
            (vec![first, "", "classic", "The boiler"], CUT, false),
        ] {
            let reply = lines.join("\n");
            assert!(reply.len() < LONG.len() + RUNAWAY_SLACK, "{reply}");
            let llm = Replies::new(&[(reply.as_str(), Outcome::Done)]);
            let out = drop_asides(&llm, LONG, &AtomicBool::new(false));
            let cancelled = llm.cancels.lock().unwrap()[0].load(Ordering::SeqCst);
            assert_eq!((out.as_str(), cancelled), (want, stopped), "{reply}");
        }
    }

    #[test]
    fn a_cancelled_dictation_asks_nothing() {
        let llm = Replies::new(&[]);
        assert_eq!(drop_asides(&llm, DRAFT, &AtomicBool::new(true)), DRAFT);
        assert!(llm.got.lock().unwrap().is_empty());
    }
}
