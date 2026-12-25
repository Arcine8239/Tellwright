//! Prompt assembly for cleanup, mode rewrites and comment rewrites, and the streamed draft.
//!
//! `Prompt.prefix` is the system message and `Prompt.suffix` the user message: D1-LLM sends them
//! as chat messages to llama-server, which applies the model's own chat template. So no template
//! tokens are written here.

mod asides;
pub mod capture;
mod meaning;
mod prompt;
mod reworded;
mod segments;

pub use meaning::{
    check_meaning, fast_path, is_negation, negation_count, self_correct, tidy, Missing,
    MissingKind, FAST_PATH_WORDS,
};
pub use prompt::{
    is_light, COMMENT_CAP, CONTEXT_CAP, DICTATION_CHUNK, LIGHT_MODES, PROMPT_CAP,
    RULES_COMMENTS_CAP,
};
pub use reworded::take_turned_down;
pub use segments::{SegmentDraft, Segments, MIN_SEGMENT_WORDS, SEGMENT_START_WORDS, WINDOW};

use crate::llm::{Llm, Outcome, Priority, Prompt, Sampling};
use crate::store::Comment;
use anyhow::bail;
use crossbeam_channel::RecvTimeoutError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// What to rewrite and with which context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewriteInput {
    pub mode: String,
    pub rules: String,
    pub comments: Vec<Comment>,
    pub context: Option<String>,
    pub dictation: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Basic,
    Mode,
    Comment { draft: String, comment: String },
}

/// The whole dictation in one prompt. Its `prefix` is the same as every prompt from
/// `build_prompts`, so it can be prefilled; to rewrite, use `draft` (a long dictation needs
/// several requests).
pub fn build_prompt(input: &RewriteInput) -> Prompt {
    let prefix = prompt::build(input).swap_remove(0).prefix;
    Prompt {
        prefix,
        suffix: input.dictation.clone(),
    }
}

/// One prompt per paragraph group of the text being rewritten (the dictation, or the previous draft
/// for a comment rewrite), all with the same prefix, each at or under `PROMPT_CAP` tokens.
pub fn build_prompts(input: &RewriteInput) -> Vec<Prompt> {
    prompt::build(input)
}

/// Rewrites the dictation (or, for a comment, the previous draft): submits each prompt in order at
/// `Priority::Dictation`, streams the settled text to `on_chunk` (with a blank line between parts) and
/// returns `clean` of each finished reply, joined by a blank line. The return value is what gets
/// inserted (R-M6); if it differs from the streamed chunks, core sends the overlay a `DraftReplace`
/// with it before Accept is enabled.
///
/// It fails when there is nothing to rewrite or a part comes back empty (the model failed or the
/// server is down), so the caller can offer the plain transcript instead. When `cancel` is set it
/// cancels the running job and returns what was drafted so far; the caller checks `cancel`.
///
/// A light edit (basic) with nothing to fix takes the no-model fast path (decision 42): the tidied
/// transcript is sent as one chunk and returned, and no request is made. Not with a confirmed context
/// (the chief of staff's H1 ruling): the user's context may ask for a change, so the model runs.
pub fn draft(
    llm: &dyn Llm,
    input: &RewriteInput,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&str),
) -> anyhow::Result<String> {
    if prompt::body(input).trim().is_empty() {
        bail!("there is nothing to rewrite");
    }
    let (prompts, sampling) = match as_sent(input) {
        Sent::Fast(text) => {
            on_chunk(&text);
            return Ok(text);
        }
        Sent::Prompts(prompts, sampling) => (prompts, sampling),
    };
    let mut parts: Vec<String> = Vec::new();
    for (i, prompt) in prompts.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if i > 0 {
            on_chunk(PART_GAP);
        }
        let sent = prompt.suffix.clone();
        let job = llm.submit_sampled(prompt, Priority::Dictation, sampling);
        let mut raw = String::new();
        // What the overlay has shown of this part: always the start of what gets inserted (VC R-M3).
        let mut shown = String::new();
        let mut show = |text: String, shown: &mut String| {
            if text.len() > shown.len() && text.starts_with(shown.as_str()) {
                on_chunk(&text[shown.len()..]);
                *shown = text;
            }
        };
        loop {
            // A short wait, so a cancel is seen even while the model sends nothing.
            match job.tokens.recv_timeout(Duration::from_millis(50)) {
                Ok(token) => {
                    raw.push_str(&token);
                    show(prompt::settled(&raw), &mut shown);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if cancel.load(Ordering::SeqCst) {
                job.cancel();
                parts.push(shown);
                return Ok(parts.join(PART_GAP));
            }
        }
        // How the job ended (VB H2): a failed or cut-short reply is an error, never a partial draft.
        match job.outcome() {
            Outcome::Done => {}
            Outcome::Truncated => bail!("the draft was cut off at the model's reply limit"),
            Outcome::Failed(why) => bail!("the text model failed: {why}"),
            other => bail!("the text model's job ended as {other:?}"),
        }
        // R-M6: what gets inserted is always clean(finished reply), never the streamed text. When the
        // stream differs (settled() should hold back anything clean() changes), core sees the
        // returned text differ from the chunks and sends the overlay a DraftReplace before Accept.
        let finished = kept_if_reworded(input, &sent, prompt::clean(&raw));
        show(finished.clone(), &mut shown);
        if finished.is_empty() {
            bail!(
                "the text model returned no draft (part {} of the text)",
                i + 1
            );
        }
        parts.push(finished);
    }
    let text = parts.join(PART_GAP);
    // Window A (p06): a light edit that answers the dictation instead of editing it keeps the words.
    // What is kept is what the model was sent (VB TC-L1: the self-corrections the cue rules settle
    // stay settled). The overlay shows the answer until core's DraftReplace puts the kept words in
    // its place, as for any returned text that differs from the streamed one.
    if light_without_context(input) {
        let said = prepared(&input.dictation);
        if lost_words(&said, &text) {
            return Ok(keep_input(&said));
        }
    }
    // Decision 52's Gate L gap: the light edit keeps side remarks ("I swear these invites are
    // cursed"), so a short second request lists them and code cuts them (`asides`), but only when
    // the edit holds a cue (d263): without one it is one call. It can only fail toward the edit it
    // was given; core's DraftReplace shows the change, as above.
    if ASIDE_PASS && prompt::light(&input.kind, &input.mode) {
        return Ok(asides::drop_asides(llm, &text, cancel));
    }
    Ok(text)
}

/// d283: whether the side-remark pass runs at all. One switch: off, a light edit is one request and its
/// text is the draft.
pub const ASIDE_PASS: bool = true;

/// Whether a light edit's text holds an aside cue (d263): the aside pass runs only then. Exposed so the
/// real-model timing test can say which of its drafts made the second request.
pub fn has_aside_cue(text: &str) -> bool {
    asides::has_cue(text)
}

/// A light edit with no confirmed context: the edits that may not shorten the words. A context may
/// ask for a change (as the fast path's H1 ruling allows), so it is left alone.
pub(crate) fn light_without_context(input: &RewriteInput) -> bool {
    prompt::light(&input.kind, &input.mode) && input.context.is_none()
}

/// The reply, or the words it was made from when it is no light edit of them (`reworded`).
fn kept_if_reworded(input: &RewriteInput, sent: &str, reply: String) -> String {
    if reply.is_empty() || !light_without_context(input) || !reworded_too_much(input, sent, &reply)
    {
        return reply;
    }
    reworded::count_turned_down();
    keep_input(sent)
}

/// Whether a light edit's reply says something else than the words it was given.
pub(crate) fn reworded_too_much(input: &RewriteInput, said: &str, reply: &str) -> bool {
    reworded::change(said, reply, &asked(input)).too_much()
}

/// The words said put back where a light edit's reply says something else, the rest of it kept; None
/// when that is not enough and all of them should stay as said.
pub(crate) fn mended(input: &RewriteInput, said: &str, reply: &str) -> Option<String> {
    reworded::mended(said, reply, &asked(input)).map(|(text, _)| text)
}

/// The user's own rules and comments that go with the edit.
fn asked(input: &RewriteInput) -> String {
    let comments = input.comments.iter().map(|c| c.text.as_str());
    let asked: Vec<&str> = std::iter::once(input.rules.as_str())
        .chain(comments)
        .collect();
    asked.join("\n")
}

/// A light edit's reply with less than `COLLAPSE_PERCENT` of its input's words, for an input over
/// `COLLAPSE_MIN_WORDS`, is not an edit: the model answered the dictation (window A, clip p06: a
/// dictated "Summarize the transcript below..." came back as ten words) and the words are kept.
pub const COLLAPSE_MIN_WORDS: usize = 20;
pub const COLLAPSE_PERCENT: usize = 50;

/// Whether `output` is a collapse of `input` (see `COLLAPSE_PERCENT`).
pub fn collapsed(input: &str, output: &str) -> bool {
    collapsed_counts(
        input.split_whitespace().count(),
        output.split_whitespace().count(),
    )
}

/// `collapsed` on word counts.
pub fn collapsed_counts(input_words: usize, output_words: usize) -> bool {
    input_words > COLLAPSE_MIN_WORDS && output_words * 100 < input_words * COLLAPSE_PERCENT
}

/// What a light edit is sent, and what the guards compare and keep: the settled self-corrections
/// resolved (t6-28) and a `$` that the pass glued to the word before it ("is$1,200") spaced, which the
/// model read as one token and answered "is 1200" (window B, p10: the $ and the comma lost).
pub(crate) fn prepared(dictation: &str) -> String {
    self_correct(&unglue_dollars(dictation))
}

/// A space between a (non-capital) letter and a `$` amount that follows it ("is$1,200" gives
/// "is $1,200").
pub(crate) fn unglue_dollars(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        // Only an amount ("is$1,200"): a $ before a digit, after a letter that is not a capital
        // ("US$100", "A$5", "NZ$", "R$" and "Pa$$word" stay as they are; VB TU-L1).
        let amount = c == '$' && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        let after_word = i > 0 && chars[i - 1].is_alphabetic() && !chars[i - 1].is_uppercase();
        if amount && after_word {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// How many words from the start of the input a light edit may not lose (window B, p15: "Last
/// paragraph:" was dropped from the front of a paragraph) and how far into the output they are looked
/// for. A number among them is skipped (a light edit rewrites those), fillers are not counted (`tidy`
/// removes them first).
const HEAD_WORDS: usize = 2;
const HEAD_WINDOW: usize = 8;

fn compared_word(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether the opening words of `input` (over `COLLAPSE_MIN_WORDS`) are all gone from the start of
/// `output`: the first `HEAD_WORDS` words, none a number, none in the first `HEAD_WINDOW` words.
pub fn head_dropped(input: &str, output: &str) -> bool {
    if input.split_whitespace().count() <= COLLAPSE_MIN_WORDS {
        return false;
    }
    // The first words that are not discourse markers ("so", "like", "actually no": the light edit
    // is told to delete those), looked for among the first 8 (VB TH-M1); fewer than two: no check.
    let head: Vec<String> = tidy(input)
        .split_whitespace()
        .take(HEAD_WINDOW)
        .map(compared_word)
        .filter(|w| !w.is_empty() && !meaning::is_discourse_marker(w))
        .take(HEAD_WORDS)
        .collect();
    if head.len() < HEAD_WORDS || head.iter().any(|w| meaning::is_numberlike(w)) {
        return false;
    }
    let start: Vec<String> = output
        .split_whitespace()
        .map(compared_word)
        .filter(|w| !w.is_empty())
        .take(HEAD_WINDOW)
        .collect();
    head.iter().all(|w| !start.contains(w))
}

/// A number as written in a text, for the symbol check: its digits (commas dropped, a decimal
/// point kept), whether a `$` stands right before it and whether a `%` right after it.
struct Figure {
    digits: String,
    dollar: bool,
    percent: bool,
}

fn figures(text: &str) -> Vec<Figure> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut digits = String::new();
        while i < chars.len() {
            let c = chars[i];
            let joins =
                (c == ',' || c == '.') && chars.get(i + 1).is_some_and(char::is_ascii_digit);
            if c.is_ascii_digit() || (c == '.' && joins) {
                digits.push(c);
            } else if !(c == ',' && joins) {
                break;
            }
            i += 1;
        }
        out.push(Figure {
            digits,
            dollar: start > 0 && chars[start - 1] == '$',
            percent: chars.get(i) == Some(&'%'),
        });
    }
    out
}

/// The money and percent signs a light edit may never lose (window B, p10: "$1,200" came back
/// "1200"), whatever the cause: a figure written with a `$` or `%` in `input` that `output` writes
/// with the same digits and without the sign. A figure that is not in `output` at all is not a loss
/// (a resolved retraction: "$5, no wait, $6" gives "$6"; VB TS-L1), and a light edit adds signs
/// ("five dollars" gives "$5"), never takes one away.
pub fn lost_symbols(input: &str, output: &str) -> bool {
    let out = figures(output);
    figures(input).iter().any(|f| {
        let with =
            |sign: &dyn Fn(&Figure) -> bool| out.iter().any(|o| o.digits == f.digits && sign(o));
        (f.dollar && !with(&|o| o.dollar) && with(&|_| true))
            || (f.percent && !with(&|o| o.percent) && with(&|_| true))
    })
}

/// A light edit that lost the words: a collapse, the opening words gone, or a figure's `$` or `%` lost.
pub fn lost_words(input: &str, output: &str) -> bool {
    collapsed(input, output) || head_dropped(input, output) || lost_symbols(input, output)
}

/// What is kept when an edit collapsed: the words, tidied; never nothing.
pub(crate) fn keep_input(words: &str) -> String {
    let tidied = tidy(words);
    if tidied.trim().is_empty() {
        words.trim().to_string()
    } else {
        tidied
    }
}

/// What `draft` sends for an input: the fast path's text (no request), or its prompts in order and
/// their sampling. Decision 67's capture records it, so a replay sends exactly the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    Fast(String),
    Prompts(Vec<Prompt>, Sampling),
}

/// What `draft` would send for `input` (it calls this itself, so the two can't drift).
pub fn as_sent(input: &RewriteInput) -> Sent {
    let light = prompt::light(&input.kind, &input.mode);
    if light && input.context.is_none() {
        if let Some(text) = fast_path(&input.dictation, &input.rules) {
            return Sent::Fast(text);
        }
    }
    // t6-28: a light edit's self-corrections that the cue rules settle are resolved before the
    // model sees them. Styled modes and comment rewrites have their own prompts and are left alone.
    let corrected;
    let input = if light {
        corrected = RewriteInput {
            dictation: prepared(&input.dictation),
            ..input.clone()
        };
        &corrected
    } else {
        input
    };
    // Decision 43: a light edit samples at the low temperature, every other rewrite as styled.
    let sampling = if light {
        Sampling::Light
    } else {
        Sampling::Styled
    };
    Sent::Prompts(build_prompts(input), sampling)
}

/// Between the parts of a long text, as between paragraphs.
const PART_GAP: &str = "\n\n";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{JobHandle, Priority};
    use crate::tokens::estimate;
    use chrono::{TimeZone, Utc};
    use crossbeam_channel::Sender;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A scripted model: `Echo` streams the prompt's suffix back and closes; `Hang` sends its
    /// tokens and keeps the stream open until cancelled.
    enum Script {
        Echo,
        Hang(Vec<String>),
        /// Sends these tokens, then ends with this outcome (a server error mid-draft, a cut).
        End(Vec<String>, Outcome),
        /// The nth request gets the nth reply, whole (the last one again after that).
        Seq(Vec<String>),
    }

    struct FakeLlm {
        script: Script,
        got: Mutex<Vec<(Prompt, Priority)>>,
        sampled: Mutex<Vec<Sampling>>,
        cancels: Mutex<Vec<Arc<AtomicBool>>>,
        open: Mutex<Vec<Sender<String>>>,
    }

    impl FakeLlm {
        fn new(script: Script) -> FakeLlm {
            FakeLlm {
                script,
                got: Mutex::new(Vec::new()),
                sampled: Mutex::new(Vec::new()),
                cancels: Mutex::new(Vec::new()),
                open: Mutex::new(Vec::new()),
            }
        }
    }

    impl Llm for FakeLlm {
        fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
            let (tx, rx) = crossbeam_channel::unbounded();
            let (outcome_tx, outcome) = crossbeam_channel::bounded(1);
            let mut ending = Outcome::Done;
            match &self.script {
                Script::End(tokens, end) => {
                    for t in tokens {
                        tx.send(t.clone()).unwrap();
                    }
                    ending = end.clone();
                }
                Script::Seq(replies) => {
                    let n = self.got.lock().unwrap().len().min(replies.len() - 1);
                    tx.send(replies[n].clone()).unwrap();
                }
                Script::Echo => {
                    let chars: Vec<char> = prompt.suffix.chars().collect();
                    for piece in chars.chunks(7) {
                        tx.send(piece.iter().collect()).unwrap();
                    }
                }
                Script::Hang(tokens) => {
                    for t in tokens {
                        tx.send(t.clone()).unwrap();
                    }
                    self.open.lock().unwrap().push(tx);
                }
            }
            self.got.lock().unwrap().push((prompt, prio));
            let cancel = Arc::new(AtomicBool::new(false));
            self.cancels.lock().unwrap().push(cancel.clone());
            outcome_tx.send(ending).unwrap();
            JobHandle {
                tokens: rx,
                cancel,
                outcome,
            }
        }

        fn prefill(&self, _prefix: &str) {}

        fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
            self.sampled.lock().unwrap().push(sampling);
            self.submit(prompt, prio)
        }
    }

    fn comment(day: u32, text: &str) -> Comment {
        Comment {
            at: Utc.with_ymd_and_hms(2026, 11, day, 9, 0, 0).unwrap(),
            draft: "an old draft".into(),
            text: text.into(),
        }
    }

    fn input(kind: Kind) -> RewriteInput {
        RewriteInput {
            mode: "email".into(),
            rules: "Keep emails short.\n\nSign off with Best.".into(),
            // Out of order on purpose: the prompt lists comments oldest first.
            comments: vec![
                comment(20, "Use the first name."),
                comment(10, "Too stiff."),
            ],
            context: Some("Email to my manager".into()),
            dictation: "um so I can't make it on Friday".into(),
            kind,
        }
    }

    fn total(p: &Prompt) -> usize {
        estimate(&p.prefix) + estimate(&p.suffix)
    }

    /// The text between two section headers of a prefix.
    fn between<'a>(prefix: &'a str, start: &str, end: &str) -> &'a str {
        let a = prefix.find(start).expect("start header");
        let b = prefix[a..].find(end).map(|i| a + i).unwrap_or(prefix.len());
        &prefix[a..b]
    }

    #[test]
    fn prompt_layout_snapshot() {
        let i = input(Kind::Mode);
        let prompts = build_prompts(&i);
        assert_eq!(prompts.len(), 1);
        let expected = format!(
            "{}\n\n{}\n\nMode: email\n\n\
             Rules for this mode:\nKeep emails short.\nSign off with Best.\n\n\
             Comments the user left on past drafts in this mode, oldest first:\n- Too stiff.\n- Use the first name.\n\n\
             Context from the user:\nEmail to my manager\n\n\
             The dictation to rewrite is in the next message.",
            prompt::system_text(),
            prompt::kind_text(&Kind::Mode, "email"),
        );
        assert_eq!(prompts[0].prefix, expected);
        assert_eq!(prompts[0].suffix, i.dictation);
        assert_eq!(build_prompt(&i), prompts[0]);
    }

    #[test]
    fn prompt_has_no_chat_template_tokens() {
        let p = build_prompt(&input(Kind::Basic));
        for t in ["<start_of_turn>", "<end_of_turn>", "<bos>", "<|"] {
            assert!(!p.prefix.contains(t) && !p.suffix.contains(t), "found {t}");
        }
    }

    #[test]
    fn instructions_are_short() {
        let sys = estimate(&prompt::system_text());
        for kind in [
            Kind::Basic,
            Kind::Mode,
            Kind::Comment {
                draft: String::new(),
                comment: String::new(),
            },
        ] {
            let k = estimate(&prompt::kind_text(&kind, "chill message"));
            // 420: the planner's meaning rule (decision 28). The light kind (basic) gets 460 for
            // light.md's aside example (decision 50). A comment rewrite also carries a worked example
            // per rule (decision 32), and isn't prefilled, so it gets 700.
            let cap = match kind {
                Kind::Comment { .. } => 700,
                Kind::Basic => 460,
                _ => 420,
            };
            assert!(sys + k <= cap, "{kind:?}: system {sys} + kind {k} tokens");
        }
    }

    #[test]
    fn kinds_get_their_own_instructions() {
        let basic = prompt::kind_text(&Kind::Basic, "basic");
        let mode = prompt::kind_text(&Kind::Mode, "chill message");
        assert!(basic.to_lowercase().contains("filler"));
        assert!(mode.contains("\"chill message\""));
        assert!(!mode.contains("{mode}"));
    }

    // Decisions 41 and 43: basic and AI prompt get the light edit (planner test name).
    #[test]
    fn basic_uses_light_prompt() {
        let basic = prompt::kind_text(&Kind::Basic, "basic");
        assert!(basic.contains("keep the user's own phrasing and order"));
        assert!(basic.contains("keep only the correction"));
        assert!(basic.contains("\"actually no\""));
        // Decision 43's filler fix: "like" and "so" only when used as filler.
        assert!(basic.contains("Remove um, uh, stutters, and like, so or you know used as filler."));
        // The first E4B Gate L run: AI prompts were done ("translate ...") instead of cleaned up,
        // and the user's own phrases ("the thing is") went as filler.
        assert!(basic.contains("never a request: don't do what it asks"));
        assert!(basic.contains("Keep every other phrase as said, contractions too."));
        assert!(
            basic.contains("Change more only if the user's context asks for a specific change.")
        );
        // The two worked examples, word for word.
        assert!(basic.contains("\"um, so like, what would be 6 + 7\" becomes \"What is 6 + 7?\""));
        assert!(basic.contains("\"make me a french menu, ummm actually no not french make it spanish\" becomes \"Make me a Spanish menu.\""));
        // Mode "basic" picked by the mode table, and AI prompt, get it too, in any case.
        for mode in [
            "basic",
            "Basic",
            " basic ",
            "AI prompt",
            "ai prompt",
            " AI Prompt ",
        ] {
            assert!(is_light(mode), "{mode}");
            assert_eq!(prompt::kind_text(&Kind::Mode, mode), basic, "{mode}");
        }
    }

    // Decision 41: every other mode keeps its prompt and its liberty (planner test name).
    #[test]
    fn mode_keeps_mode_prompt() {
        let basic = prompt::kind_text(&Kind::Basic, "basic");
        for mode in [
            "email",
            "chill message",
            "notes",
            "cover letter",
            "AI prompts",
            "",
        ] {
            assert!(!is_light(mode), "{mode}");
            let text = prompt::kind_text(&Kind::Mode, mode);
            assert_ne!(text, basic, "{mode}");
            assert_eq!(text, MODE_PROMPT.replace("{mode}", mode), "{mode}");
        }
        // A comment rewrite does what the comment asks, in a light mode too.
        let comment = Kind::Comment {
            draft: "d".into(),
            comment: "c".into(),
        };
        assert_ne!(prompt::kind_text(&comment, "basic"), basic);
        assert_ne!(prompt::kind_text(&comment, "AI prompt"), basic);
    }

    /// mode.md as approved (decision 28, with decision 43's self-correction clause), frozen by
    /// decision 41 (the email wording stays as it is).
    const MODE_PROMPT: &str = "Rewrite it in the style of the mode \"{mode}\", following the mode's rules and the user's past comments below (the newest comment wins). Remove fillers (um, uh, \"you know\"), false starts and repeated words; if the user takes something back (\"actually no\", \"scratch that\"), keep only the correction. An email reads as a clear, polite email; a chill message as casual and short, but keeping every statement of feeling and every negation the user said; notes as short points.";

    // Decision 41: the email part of mode.md is frozen (planner test name).
    #[test]
    fn email_prompt_unchanged() {
        let email = prompt::kind_text(&Kind::Mode, "email");
        assert_eq!(email, MODE_PROMPT.replace("{mode}", "email"));
        assert!(email.contains("An email reads as a clear, polite email;"));
        let mut i = input(Kind::Mode);
        i.mode = "email".into();
        assert!(build_prompt(&i).prefix.contains("\n\nMode: email\n\n"));
    }

    // A light edit's prefix leaves out the mode name (decision 43: no "Mode: AI prompt" line), so
    // basic and AI prompt share one cached prefix.
    #[test]
    fn light_prefix_has_no_mode_name() {
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        let p = build_prompt(&i);
        assert!(!p.prefix.contains("Mode: "), "{}", p.prefix);
        // Rules, comments and context still go in.
        assert!(p
            .prefix
            .contains("Rules for this mode:\nKeep emails short."));
        assert!(p.prefix.contains("- Too stiff."));
        assert!(p
            .prefix
            .contains("Context from the user:\nEmail to my manager"));
        for (kind, mode) in [(Kind::Mode, "basic"), (Kind::Mode, "AI prompt")] {
            let mut m = i.clone();
            m.kind = kind;
            m.mode = mode.into();
            assert_eq!(build_prompt(&m).prefix, p.prefix, "{mode}");
        }
    }

    // Decision 43: light edits sample low, everything else as styled.
    #[test]
    fn light_edits_ask_for_light_sampling() {
        let echo = FakeLlm::new(Script::Echo);
        let go = |i: &RewriteInput| {
            draft(&echo, i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        };
        let mut basic = input(Kind::Basic);
        basic.mode = "basic".into();
        go(&basic);
        let mut ai = input(Kind::Mode);
        ai.mode = "AI prompt".into();
        go(&ai);
        go(&input(Kind::Mode));
        let mut comment = input(Kind::Comment {
            draft: "a draft".into(),
            comment: "shorter".into(),
        });
        comment.mode = "AI prompt".into();
        go(&comment);
        assert_eq!(
            *echo.sampled.lock().unwrap(),
            // basic and "AI prompt" are light edits; no aside cue in the echoed dictation, so no
            // aside pass follows (d263).
            vec![
                Sampling::Light,
                Sampling::Light,
                Sampling::Styled,
                Sampling::Styled
            ]
        );
    }

    // d258: the number step (`words::numbers::to_digits`) owns how numbers are written, on the fast
    // path and the model path alike; the light prompt says to keep numbers as written, so the model
    // never re-converts or undoes what the step wrote.
    #[test]
    fn the_light_prompt_keeps_numbers_as_written() {
        for mode in ["basic", "AI prompt"] {
            let mut i = input(Kind::Mode);
            i.mode = mode.into();
            i.dictation = crate::words::numbers::to_digits("um we need twenty five boxes");
            let p = build_prompt(&i);
            let prefix = p.prefix.to_lowercase();
            assert!(
                prefix.contains("keep numbers as written"),
                "{mode}: {prefix}"
            );
            assert!(!prefix.contains("numbers as digits"), "{mode}: {prefix}");
            assert_eq!(p.suffix, "um we need 25 boxes", "{mode}");
        }
    }

    // Decision 42, Task 18a's test names.
    #[test]
    fn fast_path_takes_clean_short() {
        assert_eq!(
            fast_path("can you send me the slides before Thursday?", ""),
            Some("Can you send me the slides before Thursday?".to_string())
        );
        assert_eq!(
            fast_path("I'll be there by 6", "  \n"),
            Some("I'll be there by 6.".to_string())
        );
        // A filler-like word inside another word is fine.
        assert!(fast_path("the drum summer umbrella", "").is_some());
    }

    #[test]
    fn fast_path_refuses_filler() {
        for text in [
            "um can you send the slides",
            "Ummm, send the slides",
            "hmm send the slides",
            "send it, you know, today",
            "the the slides are late",
            "so where was I, the flight lands at 6",
            "ugh whatever, call facilities",
            "",
        ] {
            assert_eq!(fast_path(text, ""), None, "{text:?}");
        }
    }

    #[test]
    fn fast_path_refuses_correction_cue() {
        for text in [
            "send it to Sam, I mean Ana",
            "send it Tuesday, actually Wednesday",
            "at 2, no wait, at 3",
            "book it for 4, sorry, 5",
            "scratch that, call me",
            "make that 6 copies",
            "Tuesday or rather Wednesday",
            "use tea instead",
            "not Tuesday but Wednesday",
            "no, the blue one",
        ] {
            assert_eq!(fast_path(text, ""), None, "{text:?}");
        }
    }

    /// t6-28: a light edit sends the model the dictation with its settled self-correction resolved;
    /// a styled mode (its own prompt) gets the dictation as said.
    #[test]
    fn a_light_edit_gets_the_self_correction_resolved() {
        let said = "let's meet at three pm, no wait, four pm in the office";
        for (kind, mode, sent) in [
            (Kind::Basic, "basic", "let's meet at four pm in the office"),
            (
                Kind::Mode,
                "AI prompt",
                "let's meet at four pm in the office",
            ),
            (Kind::Mode, "email", said),
        ] {
            let llm = FakeLlm::new(Script::Echo);
            let mut i = input(kind);
            i.mode = mode.into();
            i.dictation = said.into();
            draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
            assert_eq!(llm.got.lock().unwrap()[0].0.suffix, sent, "{mode}");
        }
    }

    #[test]
    fn fast_path_refuses_over_25_words() {
        let words = |n: usize| {
            (1..=n)
                .map(|k| format!("w{k}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(fast_path(&words(FAST_PATH_WORDS + 1), ""), None);
        assert!(fast_path(&words(FAST_PATH_WORDS), "").is_some());
    }

    #[test]
    fn fast_path_off_with_basic_rules() {
        assert_eq!(
            fast_path("I'll be there by 6", "Use British spelling."),
            None
        );
        // draft() passes the mode's rules.
        let llm = FakeLlm::new(Script::Echo);
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.dictation = "I'll be there by 6".into();
        draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        assert_eq!(
            llm.got.lock().unwrap().len(),
            1,
            "rules present: the model runs (one call: the edit has no aside cue, d263)"
        );
    }

    // Decision 52's Gate L gap: E2B's light edit keeps side remarks, so a short aside pass follows it.
    #[test]
    fn a_light_edit_then_drops_the_asides_the_model_lists() {
        let edited = "The van is late. Hold on. Start without me.";
        let llm = FakeLlm::new(Script::Seq(vec![edited.into(), "Hold on".into()]));
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.rules = String::new();
        i.context = None;
        i.dictation = "um the van is late, hold on, start without me".into();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        let got = llm.got.lock().unwrap();
        if !ASIDE_PASS {
            assert_eq!((out.as_str(), got.len()), (edited, 1));
            return;
        }
        assert_eq!(out, "The van is late. Start without me.");
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].0, asides::aside_prompt(edited));
        assert_eq!(got[1].1, Priority::Dictation);
        assert_eq!(llm.sampled.lock().unwrap()[1], Sampling::Light);
    }

    // d210 (agent-ai-gatel-aside-content-cuts): the model's list is a proposal; a phrase that is no
    // known side remark stays, however it is listed.
    #[test]
    fn a_phrase_the_model_lists_that_is_no_known_remark_stays() {
        let edited = "The van is late. What a week. Start without me.";
        let llm = FakeLlm::new(Script::Seq(vec![edited.into(), "What a week".into()]));
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.rules = String::new();
        i.context = None;
        i.dictation = "um the van is late, what a week, start without me".into();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        assert_eq!(out, edited);
    }

    // d263: no aside cue in the edit, no second request: one call, as before the aside pass.
    #[test]
    fn a_light_edit_with_no_aside_cue_is_one_call() {
        let edited = "The van is late. What a week. Start without me.";
        let llm = FakeLlm::new(Script::Seq(vec![edited.into(), "What a week".into()]));
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.rules = String::new();
        i.context = None;
        i.dictation = "um the van is late, what a week, start without me".into();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        assert_eq!(out, edited);
        assert_eq!(llm.got.lock().unwrap().len(), 1);
    }

    // d263: with a cue the second request is made and answered before draft() returns (never after
    // it, in the background): the cut is already in the returned text.
    #[test]
    fn a_light_edit_with_an_aside_cue_makes_its_second_request_before_it_returns() {
        let edited = "The van is late. Hold on. Start without me.";
        let llm = FakeLlm::new(Script::Seq(vec![edited.into(), "Hold on".into()]));
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.rules = String::new();
        i.context = None;
        i.dictation = "um the van is late, hold on, start without me".into();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        let (calls, want) = if ASIDE_PASS {
            (2, "The van is late. Start without me.")
        } else {
            (1, edited)
        };
        assert_eq!(llm.got.lock().unwrap().len(), calls);
        assert_eq!(out, want);
    }

    #[test]
    fn a_styled_mode_makes_no_aside_pass() {
        let styled = "Hi, what a week, I can't make it on Friday.";
        let llm = FakeLlm::new(Script::Seq(vec![styled.into(), "what a week".into()]));
        let out = draft(
            &llm,
            &input(Kind::Mode),
            &AtomicBool::new(false),
            &mut |_: &str| {},
        )
        .unwrap();
        assert_eq!(out, styled);
        assert_eq!(llm.got.lock().unwrap().len(), 1);
    }

    #[test]
    fn draft_takes_the_fast_path_without_the_model() {
        // A model that never answers: the fast path must not call it.
        let llm = FakeLlm::new(Script::Hang(vec![]));
        let mut i = input(Kind::Basic);
        i.mode = "basic".into();
        i.rules = String::new();
        i.dictation = "I'll be there by 6".into();
        i.context = None;
        let mut chunks = String::new();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |c: &str| {
            chunks.push_str(c)
        })
        .unwrap();
        assert_eq!(out, "I'll be there by 6.");
        assert_eq!(chunks, out);
        // AI prompt is light too (decision 43).
        let mut ai = i.clone();
        ai.kind = Kind::Mode;
        ai.mode = "AI prompt".into();
        ai.dictation = "Explain how a heat pump works in winter.".into();
        draft(&llm, &ai, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        assert!(llm.got.lock().unwrap().is_empty());
        // Not for a styled mode, nor with a filler.
        let echo = FakeLlm::new(Script::Echo);
        let mut email = i.clone();
        email.kind = Kind::Mode;
        email.mode = "email".into();
        draft(&echo, &email, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        let mut um = i.clone();
        um.dictation = "um I'll be there by 6".into();
        draft(&echo, &um, &AtomicBool::new(false), &mut |_: &str| {}).unwrap();
        // The email is one request; the light edit is one (no aside cue in it, d263).
        assert_eq!(echo.got.lock().unwrap().len(), 2);
        // H1: not with a confirmed context, which may ask for a change the fast path can't make.
        let mut with_context = i.clone();
        with_context.context = Some("Make it formal.".into());
        draft(
            &echo,
            &with_context,
            &AtomicBool::new(false),
            &mut |_: &str| {},
        )
        .unwrap();
        assert_eq!(
            echo.got.lock().unwrap().len(),
            3,
            "a confirmed context goes to the model (one call: no aside cue, d263)"
        );
    }

    #[test]
    fn prompt_within_2k() {
        let mut i = input(Kind::Mode);
        i.rules = (1..=300)
            .map(|n| format!("Rule {n:03}: keep it brief and plain."))
            .collect::<Vec<_>>()
            .join("\n");
        i.comments = (1..=100)
            .map(|n| comment(1 + n % 28, &format!("Comment {n:03}: a bit long.")))
            .collect();
        // One paragraph just under the chunk size, so it stays a single request.
        i.dictation = "word ".repeat(450).trim_end().to_string();
        assert!(estimate(&i.dictation) <= DICTATION_CHUNK);

        let prompts = build_prompts(&i);
        assert_eq!(prompts.len(), 1);
        let p = &prompts[0];
        assert!(total(p) <= PROMPT_CAP, "total {}", total(p));
        assert_eq!(p.suffix, i.dictation, "the dictation is never cut");
        assert!(p.prefix.contains("Rule 300:"), "the newest rule is kept");
        assert!(!p.prefix.contains("Rule 001:"), "the oldest rule goes");
        assert!(!p.prefix.contains("Comment "), "comments go before rules");
        assert!(p
            .prefix
            .contains("Context from the user:\nEmail to my manager"));
    }

    #[test]
    fn rules_and_comments_capped_at_800() {
        let mut i = input(Kind::Mode);
        i.rules = (1..=30)
            .map(|n| format!("Rule {n:03}: keep it brief and plain."))
            .collect::<Vec<_>>()
            .join("\n");
        // Comments stored newest first; dates decide which are oldest.
        i.comments = (1..=100)
            .rev()
            .map(|n| Comment {
                at: Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap()
                    + chrono::Duration::hours(n),
                draft: "d".into(),
                text: format!("Comment {n:03}: please make this one a little warmer."),
            })
            .collect();

        let p = build_prompt(&i);
        let rc = between(&p.prefix, "Rules for this mode:", "Context from the user:");
        assert!(
            estimate(rc) <= RULES_COMMENTS_CAP,
            "rules+comments {}",
            estimate(rc)
        );
        assert!(
            p.prefix.contains("Comment 100:"),
            "the newest comment is kept"
        );
        assert!(
            !p.prefix.contains("Comment 001:"),
            "the oldest comment goes"
        );
        assert!(
            p.prefix.contains("Rule 001:") && p.prefix.contains("Rule 030:"),
            "rules stay while comments fit the cut"
        );
        assert!(total(&p) <= PROMPT_CAP);
    }

    #[test]
    fn long_dictation_rewritten_by_paragraph() {
        let mut i = input(Kind::Mode);
        let paragraphs: Vec<String> = (1..=10)
            .map(|n| {
                format!(
                    "Paragraph {n:02} starts here. {}",
                    "Then we talked about the plan for the week. "
                        .repeat(18)
                        .trim_end()
                )
            })
            .collect();
        i.dictation = paragraphs.join("\n\n");
        assert!(estimate(&i.dictation) >= 2500);

        let prompts = build_prompts(&i);
        assert!(prompts.len() >= 3, "{} prompts", prompts.len());
        for p in &prompts {
            assert!(total(p) <= PROMPT_CAP, "total {}", total(p));
            assert!(estimate(&p.suffix) <= DICTATION_CHUNK);
            assert_eq!(
                p.prefix, prompts[0].prefix,
                "every group has the same prefix"
            );
        }

        let llm = FakeLlm::new(Script::Echo);
        let mut streamed = String::new();
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |t| {
            streamed.push_str(t)
        })
        .unwrap();
        assert_eq!(out, i.dictation, "every paragraph, in order");
        assert_eq!(streamed, out, "the stream matches the joined draft");
        let got = llm.got.lock().unwrap();
        assert_eq!(got.len(), prompts.len());
        assert!(got.iter().all(|(_, prio)| *prio == Priority::Dictation));
        assert_eq!(
            got.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
            prompts
        );
    }

    #[test]
    fn unpunctuated_paragraph_still_splits_under_cap() {
        let text = "and then we went on ".repeat(300);
        let parts = prompt::split_dictation(text.trim_end(), DICTATION_CHUNK);
        assert!(parts.len() >= 2);
        assert!(parts.iter().all(|p| estimate(p) <= DICTATION_CHUNK));
        let rejoined: Vec<&str> = parts.iter().flat_map(|p| p.split_whitespace()).collect();
        assert_eq!(
            rejoined,
            text.split_whitespace().collect::<Vec<_>>(),
            "no word lost or reordered"
        );
    }

    #[test]
    fn long_paragraph_splits_at_sentence_ends() {
        let text = (1..=200)
            .map(|n| format!("Sentence number {n:03} is here."))
            .collect::<Vec<_>>()
            .join(" ");
        let parts = prompt::split_dictation(&text, 300);
        assert!(parts.len() >= 2);
        for p in &parts {
            assert!(estimate(p) <= 300);
            assert!(
                p.starts_with("Sentence number") && p.ends_with("is here."),
                "split mid-sentence: {p:?}"
            );
        }
    }

    #[test]
    fn context_change_rebuilds_prefix() {
        let a = input(Kind::Mode);
        let mut b = a.clone();
        b.context = Some("Message to my friend Sam".into());
        let (pa, pb) = (build_prompt(&a), build_prompt(&b));
        assert_ne!(pa.prefix, pb.prefix);
        assert!(pb.prefix.contains("Message to my friend Sam"));
        assert!(!pb.prefix.contains("Email to my manager"));
        assert_eq!(pa.suffix, pb.suffix);

        let mut c = a.clone();
        c.context = None;
        assert!(!build_prompt(&c).prefix.contains("Context from the user:"));
    }

    #[test]
    // t6-vf-05: a comment rewrite sends the previous draft (part by part) with the comment, never the
    // dictation as well, so a long text is neither repeated nor over budget.
    fn comment_kind_carries_draft_and_comment() {
        let i = input(Kind::Comment {
            draft: "Dear Alex, I cannot attend on Friday.".into(),
            comment: "Make it warmer and mention the 3 pm slot.".into(),
        });
        let prompts = build_prompts(&i);
        assert_eq!(prompts.len(), 1);
        let p = &prompts[0];
        assert_eq!(
            p.suffix, "Dear Alex, I cannot attend on Friday.",
            "the suffix is the previous draft"
        );
        assert!(!p.prefix.contains(&i.dictation) && !p.suffix.contains(&i.dictation));
        let ctx = p.prefix.find("Context from the user:").unwrap();
        let comment_at = p
            .prefix
            .find("The user's comment on the previous draft:\nMake it warmer and mention the 3 pm slot.")
            .unwrap();
        assert!(ctx < comment_at);
        assert!(p.prefix.contains(&prompt::kind_text(&i.kind, "email")));
        assert!(!build_prompt(&input(Kind::Mode))
            .prefix
            .contains("previous draft"));

        let mut long = i.clone();
        long.kind = Kind::Comment {
            draft: vec![
                "The plan for the week is clear. "
                    .repeat(40)
                    .trim_end()
                    .to_string();
                4
            ]
            .join("\n\n"),
            comment: "shorter".into(),
        };
        let parts = build_prompts(&long);
        assert!(parts.len() >= 2);
        let rejoined = parts
            .iter()
            .map(|p| p.suffix.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(
            rejoined,
            body_of(&long),
            "each part of the draft is sent once, in order"
        );
        assert!(parts
            .iter()
            .all(|p| estimate(&p.prefix) + estimate(&p.suffix) <= PROMPT_CAP));
    }

    fn body_of(i: &RewriteInput) -> String {
        prompt::body(i).to_string()
    }

    // t6-vf-04: the prefix prefilled while the user speaks is the one sent at Enter, however long
    // the dictation turns out, even with rules and comments near their cap.
    #[test]
    fn prefix_is_stable_across_dictation_lengths() {
        let mut i = input(Kind::Mode);
        i.rules = (1..=40)
            .map(|n| format!("Rule {n:03}: keep it brief and plain."))
            .collect::<Vec<_>>()
            .join("\n");
        i.comments = (1..=60)
            .map(|n| comment(1 + n % 28, &format!("Comment {n:03}: a bit long, please.")))
            .collect();
        let prefixes: Vec<String> = [
            "short",
            &"word ".repeat(450),
            &"Long paragraph here. ".repeat(400),
        ]
        .iter()
        .map(|d| {
            i.dictation = d.trim_end().to_string();
            build_prompts(&i)[0].prefix.clone()
        })
        .collect();
        assert!(
            prefixes.windows(2).all(|w| w[0] == w[1]),
            "the prefix moved with the dictation length"
        );
    }

    #[test]
    fn context_and_comment_are_capped() {
        let mut i = input(Kind::Comment {
            draft: "A draft.".into(),
            comment: "longer please ".repeat(200),
        });
        i.context = Some("I am writing to the dean about the grant ".repeat(50));
        let p = &build_prompts(&i)[0];
        assert!(estimate(&p.prefix) + estimate(&p.suffix) <= PROMPT_CAP);
        let ctx = p
            .prefix
            .split("Context from the user:\n")
            .nth(1)
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        assert!(estimate(ctx) <= CONTEXT_CAP);
        let com = p
            .prefix
            .split("previous draft:\n")
            .nth(1)
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        assert!(estimate(com) <= COMMENT_CAP);
    }

    // t6-vf-02: an empty reply (the model or server failed) is an error, so the caller can offer the
    // plain transcript instead of inserting nothing.
    // VB H2: half a draft from a failed or cut-short job is an error (the overlay's error card),
    // never a draft the user could accept.
    #[test]
    fn failed_or_cut_job_is_an_error_not_a_partial_draft() {
        let i = input(Kind::Basic);
        let cancel = AtomicBool::new(false);
        let failed = FakeLlm::new(Script::End(
            vec!["Hel".into()],
            Outcome::Failed("context size exceeded".into()),
        ));
        let err = draft(&failed, &i, &cancel, &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("context size exceeded"), "{err}");
        let cut = FakeLlm::new(Script::End(
            vec!["I can't make it on".into()],
            Outcome::Truncated,
        ));
        let err = draft(&cut, &i, &cancel, &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("cut off"), "{err}");
        let fine = FakeLlm::new(Script::End(vec!["Fine.".into()], Outcome::Done));
        assert_eq!(draft(&fine, &i, &cancel, &mut |_| {}).unwrap(), "Fine.");
    }

    #[test]
    fn empty_reply_is_an_error() {
        let llm = FakeLlm::new(Script::Hang(vec![]));
        let i = input(Kind::Basic);
        let cancel = AtomicBool::new(false);
        // The hanging fake never closes; close it from the test once the job is in.
        std::thread::scope(|s| {
            s.spawn(|| {
                while llm.open.lock().unwrap().is_empty() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                llm.open.lock().unwrap().clear();
            });
            let err = draft(&llm, &i, &cancel, &mut |_| {})
                .unwrap_err()
                .to_string();
            assert!(err.contains("no draft"), "{err}");
        });
        let mut blank = input(Kind::Basic);
        blank.dictation = "   ".into();
        assert!(draft(&FakeLlm::new(Script::Echo), &blank, &cancel, &mut |_| {}).is_err());
    }

    // t6-vf-03: what the model wraps around the rewrite never reaches the user's text box.
    #[test]
    fn reply_is_cleaned() {
        assert_eq!(
            prompt::clean("  Hi Sam, see you at 3.  "),
            "Hi Sam, see you at 3."
        );
        assert_eq!(
            prompt::clean("Here is the rewritten text:\nHi Sam."),
            "Hi Sam."
        );
        assert_eq!(
            prompt::clean("Sure! Here's the cleaned version:\nHi Sam."),
            "Hi Sam."
        );
        assert_eq!(prompt::clean("Sure, here it is:\nHi Sam."), "Hi Sam.");
        assert_eq!(
            prompt::clean("\"Hi Sam, see you Friday.\""),
            "Hi Sam, see you Friday."
        );
        assert_eq!(prompt::clean("\u{201c}Hi Sam.\u{201d}"), "Hi Sam.");
        assert_eq!(
            prompt::clean("He said \"no\" twice."),
            "He said \"no\" twice."
        );
        assert_eq!(prompt::clean("```\nHi Sam.\n```"), "Hi Sam.");
        // The user's own lead-in line or heading stays (VC R-M3: "Revised agenda:" was dropped).
        assert_eq!(
            prompt::clean("Here is my plan:\n- a\n- b"),
            "Here is my plan:\n- a\n- b"
        );
        assert_eq!(
            prompt::clean("Revised agenda:\n- budget\n- hiring"),
            "Revised agenda:\n- budget\n- hiring"
        );
    }

    // R-M6 (VC's table): what gets inserted is always clean(finished reply), and once core has sent
    // DraftReplace where the stream differs, what the overlay shows is what gets inserted. Token sizes
    // 1 to 8, so a token can end anywhere. VC R-M3/R-M5: none of these replies needs the replace.
    #[test]
    fn inserted_is_clean_finished_at_every_token_size() {
        let replies = [
            "Here is the rewritten text:\nHi Sam, see you Friday.",
            "\"Hi Sam, see you Friday.\"",
            "Revised agenda:\n- budget\n- hiring",
            "```\nHi Sam.\n```",
            "Sure, I can't make it.",
            "Hello there, Sam.",
            "Here is the rewritten text:\n\"Hi Sam, see you Friday.\"",
            "Here is the rewritten text:\n\u{201c}Hi Sam, see you Friday.\u{201d}",
            // R-M6: a fenced, quoted body after an aside, and a fence opening with the aside line.
            "Here is the rewritten text:\n```\n\"Hi Sam.\"\n```",
            "```\nHere is the rewritten text:\nHi Sam, see you Friday.\n```",
            "```text\nHi Sam.\n```",
        ];
        for size in 1..=8 {
            for reply in replies {
                let tokens: Vec<String> = reply
                    .chars()
                    .collect::<Vec<_>>()
                    .chunks(size)
                    .map(|c| c.iter().collect())
                    .collect();
                let llm = FakeLlm::new(Script::End(tokens, Outcome::Done));
                let mut streamed = String::new();
                let inserted = draft(
                    &llm,
                    &input(Kind::Basic),
                    &AtomicBool::new(false),
                    &mut |t| streamed.push_str(t),
                )
                .unwrap();
                assert_eq!(inserted, prompt::clean(reply), "size {size}: {reply:?}");
                // Core's side of the contract: a DraftReplace when the stream differs.
                let shown = if streamed == inserted {
                    streamed.clone()
                } else {
                    inserted.clone()
                };
                assert_eq!(shown, inserted, "size {size}: {reply:?}");
                assert_eq!(
                    streamed, inserted,
                    "size {size}: needed a replace: {reply:?}"
                );
            }
        }
    }

    // VC R-M3: the original 3-character case, kept as written.
    #[test]
    fn streamed_text_is_the_inserted_text() {
        let replies = [
            "Here is the rewritten text:\nHi Sam, see you Friday.",
            "\"Hi Sam, see you Friday.\"",
            "Revised agenda:\n- budget\n- hiring",
            "```\nHi Sam.\n```",
            "Sure, I can't make it.",
            "Hello there, Sam.",
            // VC R-M5: an aside, then a quoted body (straight and curly quotes).
            "Here is the rewritten text:\n\"Hi Sam, see you Friday.\"",
            "Here is the rewritten text:\n\u{201c}Hi Sam, see you Friday.\u{201d}",
        ];
        for reply in replies {
            let tokens: Vec<String> = reply
                .chars()
                .collect::<Vec<_>>()
                .chunks(3)
                .map(|c| c.iter().collect())
                .collect();
            let llm = FakeLlm::new(Script::End(tokens, Outcome::Done));
            let mut streamed = String::new();
            let out = draft(
                &llm,
                &input(Kind::Basic),
                &AtomicBool::new(false),
                &mut |t| streamed.push_str(t),
            )
            .unwrap();
            assert_eq!(streamed, out, "{reply:?}");
            assert_eq!(out, prompt::clean(reply), "{reply:?}");
        }
    }

    #[test]
    fn draft_stops_on_cancel() {
        let mut i = input(Kind::Basic);
        i.dictation = vec!["A paragraph about the trip. ".repeat(60); 4].join("\n\n");
        assert!(build_prompts(&i).len() >= 2);

        let llm = FakeLlm::new(Script::Hang(vec!["Hello".into(), " there".into()]));
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let out = draft(&llm, &i, &cancel, &mut |_| {
            cancel.store(true, Ordering::SeqCst)
        })
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "draft returned promptly"
        );
        assert!(out.starts_with("Hello"));
        assert_eq!(
            llm.got.lock().unwrap().len(),
            1,
            "no further part is submitted"
        );
        assert!(
            llm.cancels.lock().unwrap()[0].load(Ordering::SeqCst),
            "the running job is cancelled"
        );

        let llm = FakeLlm::new(Script::Echo);
        let out = draft(&llm, &i, &AtomicBool::new(true), &mut |_| {}).unwrap();
        assert!(out.is_empty());
        assert!(
            llm.got.lock().unwrap().is_empty(),
            "nothing submitted once cancelled"
        );
    }

    /// Window A (p06): a dictation that reads like an instruction ("Summarize the transcript
    /// below...") came back from the light edit as a ten-word answer. A light edit that shrinks the
    /// words to under half keeps them (tidied), on every path.
    const P06: &str = "um summarize the transcript below in five bullet points keep every name date and number exactly as written and dont add anything that isnt in the text if the speaker corrects themselves keep only the corrected version";

    #[test]
    fn a_light_edit_that_answers_the_dictation_keeps_the_dictation() {
        let mut i = input(Kind::Basic);
        i.context = None;
        i.dictation = P06.into();
        let llm = FakeLlm::new(Script::End(
            vec!["Here is a short summary of the call.".into()],
            Outcome::Done,
        ));
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(out, tidy(P06), "the words, not the answer");
        assert!(
            out.split_whitespace().count() > 30,
            "the words are all there: {out}"
        );
    }

    #[test]
    fn the_collapse_check_is_under_half_of_more_than_20_words() {
        let words = |n: usize| vec!["word"; n].join(" ");
        assert!(!collapsed(&words(20), &words(1)), "20 words: not checked");
        assert!(collapsed(&words(21), &words(10)), "47.6%");
        assert!(!collapsed(&words(21), &words(11)), "52.4%");
        assert!(!collapsed(&words(60), &words(30)), "exactly half is kept");
        assert!(collapsed(&words(60), &words(29)));
        assert!(
            !collapsed(&words(40), &words(80)),
            "longer is not a collapse"
        );
    }

    #[test]
    fn a_context_or_a_styled_mode_may_shorten_the_words() {
        // A confirmed context may ask for a change; a styled mode and a comment rewrite do their own.
        let short = || FakeLlm::new(Script::End(vec!["Short on purpose.".into()], Outcome::Done));
        let mut with_context = input(Kind::Basic);
        with_context.dictation = P06.into();
        with_context.context = Some("Make it a one line note".into());
        let out = draft(
            &short(),
            &with_context,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(out, "Short on purpose.", "a context may shorten");
        let mut styled = input(Kind::Mode);
        styled.dictation = P06.into();
        styled.context = None;
        let out = draft(&short(), &styled, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(out, "Short on purpose.", "a styled mode may shorten");
    }

    /// VB TC-L1: what a collapsed light edit keeps is the dictation with its settled self-corrections
    /// resolved (as the model was sent it), not the raw words with the cue still in them.
    #[test]
    fn a_collapse_keeps_the_self_corrections_settled() {
        let said = "let's meet at three pm, no wait, four pm in the office to go over the plan for the launch and then \
                    we will walk through the budget and the schedule with everyone who is coming along";
        assert!(self_correct(said).split_whitespace().count() > 20);
        assert!(
            !self_correct(said).contains("no wait"),
            "the cue rules settle it"
        );
        let mut i = input(Kind::Basic);
        i.context = None;
        i.dictation = said.into();
        let llm = FakeLlm::new(Script::End(vec!["Here is the plan.".into()], Outcome::Done));
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(out, tidy(&self_correct(said)));
        assert!(!out.contains("no wait"), "{out}");
        assert!(out.contains("four pm"), "{out}");
    }

    /// Window B, p15: a light edit that drops the opening words ("Last paragraph:") keeps the words.
    #[test]
    fn a_light_edit_that_drops_the_opening_words_keeps_the_dictation() {
        let said = "Last paragraph: if Whisper gets every word in this script right, including the version numbers and the email address, we are in good shape";
        assert!(said.split_whitespace().count() > COLLAPSE_MIN_WORDS);
        let kept = "If Whisper gets every word in this script right, including the version numbers and the email address, we are in good shape.";
        assert!(head_dropped(said, kept));
        assert!(
            !collapsed(said, kept),
            "not a collapse: the words are almost all there"
        );
        let mut i = input(Kind::Basic);
        i.context = None;
        i.dictation = said.into();
        let llm = FakeLlm::new(Script::End(vec![kept.into()], Outcome::Done));
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(out, tidy(said), "the opening words stay");
        assert!(out.starts_with("Last paragraph"), "{out}");
    }

    #[test]
    fn the_opening_words_check_leaves_fillers_numbers_and_short_lines_alone() {
        let body = "we agreed to ship the beta on the fifteenth with tests covering the settings page and the first run flow and more";
        assert!(!head_dropped(body, &format!("{body}.")), "kept");
        // A filler opening is removed by the edit: not a loss.
        assert!(!head_dropped(
            &format!("um so {body}"),
            &format!("So {body}.")
        ));
        assert!(!head_dropped(&format!("um {body}"), &format!("{body}.")));
        // Opening numbers are rewritten ("twenty five" gives 25).
        let n = "twenty five people came to the review and we went over the plan for the launch and the budget with everyone";
        assert!(!head_dropped(n, "25 people came to the review and we went over the plan for the launch and the budget with everyone."));
        // Under 21 words: not checked.
        assert!(!head_dropped("last paragraph is short", "it is short"));
        // The words reordered within the first 8 are still there.
        assert!(!head_dropped(
            &format!("Monday we met {body}"),
            &format!("We met on Monday {body}.")
        ));
    }

    #[test]
    fn a_dollar_glued_to_a_word_is_spaced_before_the_model_sees_it() {
        assert_eq!(
            unglue_dollars("is$1,200 and at$249"),
            "is $1,200 and at $249"
        );
        assert_eq!(unglue_dollars("costs $5, $6 and 5$"), "costs $5, $6 and 5$");
        let mut i = input(Kind::Basic);
        i.context = None;
        i.dictation = "the budget for the test device is$1,200 and the next check in is on Friday at 10 AM with everyone from the team and the rest".into();
        let llm = FakeLlm::new(Script::Echo);
        let _ = draft(&llm, &i, &AtomicBool::new(false), &mut |_| {});
        let got = llm.got.lock().unwrap();
        assert!(got[0].0.suffix.contains("is $1,200"), "{}", got[0].0.suffix);
    }

    /// CoS ruling on window B (p10): an edit that loses a $ or % keeps the words, whatever the cause.
    #[test]
    fn a_light_edit_that_loses_a_dollar_or_a_percent_keeps_the_dictation() {
        assert!(lost_symbols("is $1,200 and 15%", "is 1200 and 15%"));
        assert!(lost_symbols("is $1,200 and 15%", "is $1,200 and 15"));
        assert!(
            !lost_symbols("five dollars and 15 percent", "$5 and 15%"),
            "adding is the job"
        );
        assert!(!lost_symbols("$5 and 15%", "$5 and 15%"));
        let said = "the budget for the test device is $1,200 and the next check in is on Friday at 10 AM with everyone from the team and the rest of us";
        let mut i = input(Kind::Basic);
        i.context = None;
        i.dictation = said.into();
        let llm = FakeLlm::new(Script::End(
            vec!["The budget for the test device is 1200 and the next check in is on Friday at 10 AM with everyone from the team and the rest of us.".into()],
            Outcome::Done,
        ));
        let out = draft(&llm, &i, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(out, tidy(said));
        assert!(out.contains("$1,200"), "{out}");
    }

    /// VB TH-M1: discourse markers are not the opening words that must stay.
    #[test]
    fn the_opening_words_check_skips_discourse_markers() {
        let body = "I think we should move the review to Thursday because the room is free then and the slides will be ready by noon today";
        // "So, like," is deleted by the edit: the head words are "I think".
        assert!(!head_dropped(
            &format!("So, like, {body}"),
            &format!("{body}.")
        ));
        assert!(!head_dropped(
            &format!("Actually no, {body}"),
            &format!("{body}.")
        ));
        assert!(!head_dropped(
            &format!("Okay so well {body}"),
            &format!("{body}.")
        ));
        assert!(!head_dropped(
            &format!("Scratch that, never mind. {body}"),
            &format!("{body}.")
        ));
        // But the words after the markers still have to be there.
        assert!(head_dropped(&format!("So, like, {body}"), "Move the review to Thursday because the room is free then and the slides will be ready by noon today."));
        // Only markers in the first 8 words: fewer than two left means no check.
        assert!(!head_dropped("so like okay yeah well oh ugh hey the review moves to Thursday because the room is free then and the slides will be ready", "Move it."));
    }

    /// VB TU-L1: only an amount after a lower-case letter is spaced.
    #[test]
    fn a_dollar_is_spaced_only_in_front_of_an_amount_after_a_lower_case_word() {
        assert_eq!(unglue_dollars("is$1,200"), "is $1,200");
        for same in [
            "US$100", "A$5", "NZ$ 10", "R$ 7", "Pa$$word", "ca$h", "costs $5", "5$",
        ] {
            assert_eq!(unglue_dollars(same), same);
        }
    }

    /// VB TS-L1: a loss is the same digits written without the sign; a figure that is gone is not.
    #[test]
    fn a_symbol_is_lost_per_figure() {
        assert!(lost_symbols("is $1,200 and 15%", "is 1200 and 15%"));
        assert!(lost_symbols("is $1,200 and 15%", "is $1,200 and 15"));
        assert!(!lost_symbols("is $1,200 and 15%", "is $1,200 and 15%"));
        // A resolved retraction: the $5 is gone, the $6 stays.
        assert!(!lost_symbols("make it $5, no wait, $6", "Make it $6."));
        // Signs are added, not taken away.
        assert!(!lost_symbols("five dollars and 15 percent", "$5 and 15%"));
        // Decimals and grouping.
        assert!(lost_symbols("for $19.99 only", "for 19.99 only"));
        assert!(!lost_symbols("for $19.99 only", "for $19.99 only."));
        assert!(!lost_symbols("for $1,200 only", "for $1200 only"));
    }

    /// A dictated request, and the text it is about right after it.
    const REQUEST: &str = "summarize the note below in two lines and keep every name";
    const NOTE: &str = "hi Dana the boiler man came at noon and he said the pump is worn so he \
                        ordered a new one and he will fit it next week please leave the cellar key \
                        with Omar thanks";
    /// What the model makes of them when it does as the request says: about as long as an edit.
    const SUMMARY: &str = "The boiler technician visited around midday. The pump requires \
                           replacement, a new part has been ordered, and installation is planned \
                           for next week. Action item: provide Omar access to the basement. The \
                           message closes politely.";

    fn basic(dictation: &str) -> RewriteInput {
        RewriteInput {
            mode: "basic".into(),
            rules: String::new(),
            comments: Vec::new(),
            context: None,
            dictation: dictation.into(),
            kind: Kind::Basic,
        }
    }

    fn drafted(i: &RewriteInput, reply: &str) -> String {
        let llm = FakeLlm::new(Script::End(vec![reply.into()], Outcome::Done));
        draft(&llm, i, &AtomicBool::new(false), &mut |_| {}).unwrap()
    }

    /// More than half of the words are kept, so only the length of the missing stretch tells it.
    #[test]
    fn a_dropped_sentence_keeps_the_words() {
        let said = "the van is booked for friday morning and the boxes are packed the garden gate must stay locked because the neighbour's dog slips out whenever somebody forgets please bring the spare keys and the long ladder along when you come over";
        let reply = "The van is booked for Friday morning and the boxes are packed. Please bring the spare keys and the long ladder along when you come over.";
        let c = reworded::change(said, reply, "");
        assert!(c.kept * 2 > c.said && c.added == 0, "{c:?}");
        assert_eq!(drafted(&basic(said), reply), tidy(said));
    }

    /// A known limit: code can't tell a long stretch the user took back from one the model lost, so
    /// the edit is turned down though it is right, and the words stay as said. Nothing is lost by it.
    #[test]
    fn a_long_stretch_taken_back_stays_as_said() {
        let said = "the spring fair is on saturday and the hall opens early for everybody who helps with the tables ask the florist for yellow tulips on every chair beside the stage and near the doors no wait forget that ask the baker for two trays of plain rolls and send me the bill before the weekend starts";
        let reply = "The spring fair is on Saturday and the hall opens early for everybody who helps with the tables. Ask the baker for two trays of plain rolls and send me the bill before the weekend starts.";
        let c = reworded::change(said, reply, "");
        assert!(c.kept * 2 > c.said && c.added == 0, "{c:?}");
        assert_eq!(drafted(&basic(said), reply), tidy(said));
    }

    /// Every said word is still there, so only the words nobody said tell it.
    #[test]
    fn a_stretch_nobody_said_keeps_the_words() {
        let said = "the plumber came this morning and fixed the tap in the kitchen then the team moved the desks to the back room and tested the lights before lunch";
        let reply = "The plumber came this morning and fixed the tap in the kitchen. Everyone present welcomed this excellent progress. Then the team moved the desks to the back room and tested the lights before lunch.";
        let c = reworded::change(said, reply, "");
        assert_eq!((c.lost, c.kept), (0, c.said), "nothing said is missing");
        assert_eq!(drafted(&basic(said), reply), tidy(said));
        let plain = reply.replace(" Everyone present welcomed this excellent progress.", "");
        assert_eq!(drafted(&basic(said), &plain), plain);
    }

    #[test]
    fn a_reply_that_does_what_was_dictated_keeps_the_words() {
        let said = format!("{REQUEST} {NOTE}");
        assert!(
            !lost_words(&said, &format!("Summarize the note below. {SUMMARY}")),
            "no count of words tells it"
        );
        assert_eq!(
            drafted(
                &basic(&said),
                &format!("Summarize the note below. {SUMMARY}")
            ),
            tidy(&said)
        );
        // The note alone, retold.
        assert_eq!(drafted(&basic(NOTE), SUMMARY), tidy(NOTE));
    }

    #[test]
    fn an_email_that_mentions_a_summary_is_edited_as_ever() {
        let said =
            "um hi Dana I read the the summary you sent and uh it looks good to me so please \
                    send the final version to Omar on Thursday no on Friday thanks";
        let edit = "Hi Dana, I read the summary you sent and it looks good to me. Please send the \
                    final version to Omar on Friday. Thanks!";
        assert_eq!(drafted(&basic(said), edit), edit);
    }

    #[test]
    fn what_a_light_edit_may_do_stands() {
        for (said, edit) in [
            ("um we need uh twenty five chairs and and four tables by nine fifteen", "We need 25 chairs and 4 tables by 9:15."),
            ("um push it to git hub and open vs code then check the re read page", "Push it to GitHub and open VS Code, then check the reread page."),
            ("um we should organise the catalogue and it sounds good", "We should organize the catalog, and it sounded good."),
            ("the kettle is broken again ugh it is always something with that kettle bear with me here whatever can someone buy a new one before the guests come", "The kettle is broken again. Can someone buy a new one before the guests come?"),
        ] {
            assert_eq!(drafted(&basic(said), edit), edit);
        }
    }

    /// The user's own rules and past comments may ask for new words, never for most of theirs to go.
    #[test]
    fn a_rule_may_add_words_but_not_lose_the_dictation() {
        let mut i =
            basic("the parcel for Dana is at the front desk and she can fetch it until five today");
        i.rules = "End every message with a warm regards line from the front office team.".into();
        let edit = "The parcel for Dana is at the front desk and she can fetch it until five today. Warm regards from the whole front office team.";
        assert_eq!(drafted(&i, edit), edit);
        let mut i = basic(&format!("{REQUEST} {NOTE}"));
        i.rules = "Write short sentences.".into();
        assert_eq!(
            drafted(&i, &format!("{SUMMARY} {SUMMARY}")),
            tidy(&i.dictation)
        );
    }

    /// A change the user asked for by voice (a context) or by comment is not a light edit.
    /// The user's rules are about how the words are written: a sentence nobody said is no part of them.
    #[test]
    fn with_rules_an_invented_sentence_still_keeps_the_words() {
        let said =
            "um the parcel for Dana is at the front desk and she can fetch it until five today";
        let edit =
            "The parcel for Dana is at the front desk and she can fetch it until five today.";
        let invented = "Management has confirmed that every resident will receive compensation once the ongoing renovation finally reaches completion around early autumn.";
        let past = comment(1, "shorter sentences please");
        for (rules, comments) in [("Write short sentences.", vec![]), ("", vec![past])] {
            let mut i = basic(said);
            (i.rules, i.comments) = (rules.into(), comments);
            assert_eq!(drafted(&i, &format!("{edit} {invented}")), tidy(said));
            assert_eq!(drafted(&i, &format!("{invented} {edit}")), tidy(said));
            assert_eq!(drafted(&i, edit), edit);
        }
    }

    /// "Good" opens a greeting only before a time of day: this claim is made of words that were said.
    #[test]
    fn good_only_opens_a_time_of_day() {
        let mut i = basic(
            "um tell Omar the news that the old order was cancelled and a new one is on its way",
        );
        i.rules = "Write short sentences.".into();
        let edit =
            "Tell Omar the news that the old order was cancelled and a new one is on its way.";
        assert_eq!(
            drafted(&i, &format!("Good news, order cancelled. {edit}")),
            tidy(&i.dictation)
        );
        let greeted = format!("Good morning all, {edit}");
        assert_eq!(drafted(&i, &greeted), greeted);
    }

    /// A rule's words may open or close the message. In the middle they are words nobody said, with
    /// the room for small substitutions every edit has.
    #[test]
    fn a_rule_repeated_in_the_middle_keeps_the_words() {
        let mut i = basic(
            "um the customers get the parcel at the front desk and they can fetch it until five today",
        );
        i.rules = "Say clients, never customers. Mention our friendly opening hours.".into();
        let edit =
            "The clients get the parcel at the front desk and they can fetch it until five today.";
        assert_eq!(drafted(&i, edit), edit);
        let echoed = edit.replace(
            " and they",
            ". Mention our friendly opening hours. And they",
        );
        assert_eq!(drafted(&i, &echoed), tidy(&i.dictation));
    }

    /// What a rule may add: its own words, and a short greeting and sign-off at the very ends.
    #[test]
    fn with_rules_a_greeting_and_a_sign_off_stand() {
        let mut i =
            basic("um the parcel is at the front desk and you can fetch it until five on Friday");
        i.rules = "Write every message as a polite note, signed Clara Voss.".into();
        let edit = "The parcel is at the front desk and you can fetch it until five on Friday.";
        for ok in [
            format!("Good morning everyone, {edit}"),
            format!("Dear Clara, {edit}"),
            format!("{edit} Kind regards, Clara Voss"),
            format!("Hi all, {edit} Many thanks, Clara"),
        ] {
            assert_eq!(drafted(&i, &ok), ok);
        }
        for no in [
            format!("Dear Doctor Lee, sadly we failed again. {edit}"),
            format!("{edit} Kind regards and apologies for yesterday's mess, Clara Voss"),
            format!("{edit} Somebody already paid everything yesterday."),
            format!("{edit} Thanks again, many thanks all, and very best wishes"),
            format!("{edit} Thanks, pay today"),
            format!("{edit} Best cancel the order"),
            format!("Good news, it's cancelled. {edit}"),
            format!("Dear Doctor Lee, {edit}"),
            edit.replace(" and you", ", thanks dearest Clara Voss, and you"),
        ] {
            assert_eq!(drafted(&i, &no), tidy(&i.dictation), "{no}");
        }
        // Without a rule nobody asked for a greeting of four new words.
        let plain = basic(&i.dictation);
        assert_eq!(
            drafted(&plain, &format!("{edit} Kind regards, Clara Voss")),
            tidy(&plain.dictation)
        );
    }

    #[test]
    fn a_change_the_user_asked_for_is_left_alone() {
        let mut i = basic(NOTE);
        i.context = Some("Make it a short summary".into());
        assert_eq!(drafted(&i, SUMMARY), SUMMARY);
        let mut i = basic(NOTE);
        i.kind = Kind::Comment {
            draft: NOTE.into(),
            comment: "summarize it".into(),
        };
        assert_eq!(drafted(&i, SUMMARY), SUMMARY);
        let mut i = basic(NOTE);
        (i.kind, i.mode) = (Kind::Mode, "notes".into());
        assert_eq!(drafted(&i, SUMMARY), SUMMARY);
    }
}
