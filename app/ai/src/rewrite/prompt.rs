//! Prompt building: sections, budgets and splitting a long text into paragraph groups.

use super::{Kind, RewriteInput};
use crate::llm::Prompt;
use crate::store::Comment;
use crate::tokens::estimate;

/// The whole prompt (prefix plus suffix) stays at or under this many tokens, whatever ctx_size is
/// (planner #21: dictation stays small for speed).
pub const PROMPT_CAP: usize = 2000;
/// The mode's rules and comments together stay at or under this many tokens.
pub const RULES_COMMENTS_CAP: usize = 800;
/// A text over this many tokens is rewritten in paragraph groups of at most this size. Small enough
/// that a part's reply stays far below the model's reply cap (`llm::MAX_REPLY_TOKENS`).
pub const DICTATION_CHUNK: usize = 800;
/// The spoken context and the user's comment are cut to these sizes (they guide; they aren't kept).
pub const CONTEXT_CAP: usize = 120;
pub const COMMENT_CAP: usize = 200;

const SYSTEM: &str = include_str!("prompts/system.md");
/// The light edit (decisions 41 and 43): the user's words and sentence order stay.
const LIGHT: &str = include_str!("prompts/light.md");
const MODE: &str = include_str!("prompts/mode.md");
const COMMENT: &str = include_str!("prompts/comment.md");

/// Modes that get the light edit (planner decisions 41 and 43): plain
/// dictation keeps the user's words and sentence order. "AI prompt" is the mode the app picks for
/// a ChatGPT window, and a dictated prompt is still dictation, so it is light too. Every other mode keeps
/// its liberty to rephrase for the application. Compared case-insensitively.
pub const LIGHT_MODES: [&str; 2] = ["basic", "ai prompt"];

/// Whether a dictation in `mode` gets the light edit rather than the mode's restyle.
pub fn is_light(mode: &str) -> bool {
    let mode = mode.trim();
    LIGHT_MODES.iter().any(|m| m.eq_ignore_ascii_case(mode))
}

/// A prompt file's text with Windows line endings made plain `\n`: a checkout with CRLF (git's
/// autocrlf) must send the model the same bytes, and count the same tokens, as one without.
pub(crate) fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

pub(crate) fn system_text() -> String {
    lf(SYSTEM.trim())
}

/// Whether this rewrite uses the light edit: a basic cleanup, or a mode rewrite in a light mode.
/// A comment rewrite does what the comment asks, in any mode.
pub(crate) fn light(kind: &Kind, mode: &str) -> bool {
    match kind {
        Kind::Basic => true,
        Kind::Mode => is_light(mode),
        Kind::Comment { .. } => false,
    }
}

pub(crate) fn kind_text(kind: &Kind, mode: &str) -> String {
    let text = if light(kind, mode) {
        LIGHT
    } else if matches!(kind, Kind::Comment { .. }) {
        COMMENT
    } else {
        MODE
    };
    lf(text.trim()).replace("{mode}", mode)
}

/// The text the requests rewrite: the dictation, or for a comment rewrite the previous draft.
pub(crate) fn body(input: &RewriteInput) -> &str {
    match &input.kind {
        Kind::Comment { draft, .. } => draft,
        _ => &input.dictation,
    }
}

/// One prompt per part of the body, all sharing one prefix. Rules and comments are trimmed (oldest
/// comments first, then oldest rules) until they fit 800 tokens and the prompt fits 2000.
pub(crate) fn build(input: &RewriteInput) -> Vec<Prompt> {
    let parts = split_dictation(body(input), DICTATION_CHUNK);
    // A dictation's prefix reserves a whole chunk, so it doesn't depend on the dictation's length: the
    // prefix prefilled at the keypress is the one sent at Enter. A comment rewrite isn't prefilled.
    let room = match input.kind {
        Kind::Comment { .. } => parts.iter().map(|p| estimate(p)).max().unwrap_or(0),
        _ => DICTATION_CHUNK,
    };
    let mut rules: Vec<&str> = input
        .rules
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let mut comments: Vec<&Comment> = input.comments.iter().collect();
    comments.sort_by_key(|c| c.at);
    loop {
        let rc = rules_and_comments(&rules, &comments);
        let prefix = prefix(input, &rc);
        // The separator after these sections counts toward their cap.
        let rc_fits = estimate(&format!("{rc}\n\n")) <= RULES_COMMENTS_CAP;
        let fits = rc_fits && estimate(&prefix) + room <= PROMPT_CAP;
        if fits || (rules.is_empty() && comments.is_empty()) {
            return parts
                .into_iter()
                .map(|suffix| Prompt {
                    prefix: prefix.clone(),
                    suffix,
                })
                .collect();
        }
        if comments.is_empty() {
            rules.remove(0);
        } else {
            comments.remove(0);
        }
    }
}

fn rules_and_comments(rules: &[&str], comments: &[&Comment]) -> String {
    let mut sections = Vec::new();
    if !rules.is_empty() {
        sections.push(format!("Rules for this mode:\n{}", rules.join("\n")));
    }
    if !comments.is_empty() {
        let list: Vec<String> = comments
            .iter()
            .map(|c| format!("- {}", c.text.trim()))
            .collect();
        sections.push(format!(
            "Comments the user left on past drafts in this mode, oldest first:\n{}",
            list.join("\n")
        ));
    }
    sections.join("\n\n")
}

fn prefix(input: &RewriteInput, rules_and_comments: &str) -> String {
    let mut sections = vec![system_text(), kind_text(&input.kind, &input.mode)];
    // A light edit leaves out the mode's name: a mode name invites a restyle, and without it the
    // prefix is the same for every basic dictation (a stable cached prefix).
    if !light(&input.kind, &input.mode) {
        sections.push(format!("Mode: {}", input.mode));
    }
    if !rules_and_comments.is_empty() {
        sections.push(rules_and_comments.to_string());
    }
    if let Some(context) = input
        .context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        sections.push(format!(
            "Context from the user:\n{}",
            cap(context, CONTEXT_CAP)
        ));
    }
    match &input.kind {
        // The previous draft is the suffix (part by part); the comment says what to change in it.
        Kind::Comment { comment, .. } => {
            sections.push(format!(
                "The user's comment on the previous draft:\n{}",
                cap(comment.trim(), COMMENT_CAP)
            ));
            sections
                .push("The previous draft (or one part of it) is in the next message.".to_string());
        }
        _ => sections.push("The dictation to rewrite is in the next message.".to_string()),
    }
    sections.join("\n\n")
}

/// The start of `text`, at most `tokens` by the estimate.
fn cap(text: &str, tokens: usize) -> String {
    text.chars()
        .take(tokens * 3)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Splits a text over `cap` tokens into groups of at most `cap`: whole paragraphs where they fit,
/// else sentences, else word runs. Groups keep the text's order; paragraphs inside a group are
/// joined by a blank line, so joining the groups with "\n\n" restores the paragraphs.
pub(crate) fn split_dictation(dictation: &str, cap: usize) -> Vec<String> {
    if estimate(dictation) <= cap {
        return vec![dictation.to_string()];
    }
    // (piece, starts a new paragraph)
    let mut pieces: Vec<(String, bool)> = Vec::new();
    for para in paragraphs(dictation) {
        if estimate(&para) <= cap {
            pieces.push((para, true));
        } else {
            for (i, unit) in sentence_units(&para, cap).into_iter().enumerate() {
                pieces.push((unit, i == 0));
            }
        }
    }
    let mut groups = Vec::new();
    let mut current = String::new();
    for (piece, new_para) in pieces {
        if current.is_empty() {
            current = piece;
            continue;
        }
        let joined = format!("{current}{}{piece}", if new_para { "\n\n" } else { " " });
        if estimate(&joined) <= cap {
            current = joined;
        } else {
            groups.push(std::mem::replace(&mut current, piece));
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// Paragraphs separated by blank lines, trimmed, empty ones dropped.
fn paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !lines.is_empty() {
                out.push(lines.join("\n").trim().to_string());
                lines.clear();
            }
        } else {
            lines.push(line);
        }
    }
    out
}

/// A paragraph's sentences (ending in . ? or ! before whitespace); a sentence over `cap` becomes
/// word runs of at most `cap`.
fn sentence_units(para: &str, cap: usize) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut chars = para.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let ends = matches!(c, '.' | '?' | '!')
            && chars.peek().is_none_or(|&(_, next)| next.is_whitespace());
        if ends {
            let end = i + c.len_utf8();
            sentences.push(para[start..end].trim().to_string());
            start = end;
        }
    }
    sentences.push(para[start..].trim().to_string());
    let mut units = Vec::new();
    for sentence in sentences.into_iter().filter(|s| !s.is_empty()) {
        if estimate(&sentence) <= cap {
            units.push(sentence);
            continue;
        }
        let mut run = String::new();
        for word in sentence.split_whitespace() {
            if !run.is_empty() && estimate(&format!("{run} {word}")) > cap {
                units.push(std::mem::take(&mut run));
            }
            if !run.is_empty() {
                run.push(' ');
            }
            run.push_str(word);
        }
        if !run.is_empty() {
            units.push(run);
        }
    }
    units
}

/// Openers of a model aside before the rewrite ("Here is the rewritten text:").
const ASIDE_OPENERS: [&str; 5] = ["here is", "here's", "sure", "okay", "certainly"];
/// What such an aside talks about.
const ASIDE_ABOUT: [&str; 8] = [
    "rewrit",
    "cleaned",
    "revised",
    "polished",
    "edited",
    "version",
    "here it is",
    "here you go",
];

/// The model's reply without what isn't the rewrite: code fence lines, a first line that is an aside
/// about the rewrite ("Here is the rewritten text:"), and quotes wrapped around the whole reply.
/// A heading of the user's own ("Revised agenda:") is kept: an aside must open like one (VC R-M3).
/// Thinking blocks are removed earlier, by the client, and only at the reply's start.
pub(crate) fn clean(reply: &str) -> String {
    let mut lines: Vec<&str> = reply
        .trim()
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect();
    if lines.first().is_some_and(|first| is_aside(first)) {
        lines.remove(0);
    }
    let text = lines.join("\n").trim().to_string();
    for (open, close) in [('"', '"'), ('\u{201c}', '\u{201d}')] {
        let inner = text.strip_prefix(open).and_then(|t| t.strip_suffix(close));
        if let Some(inner) = inner.filter(|i| !i.contains(open) && !i.contains(close)) {
            return inner.trim().to_string();
        }
    }
    text
}

fn is_aside(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    l.ends_with(':')
        && ASIDE_OPENERS.iter().any(|o| l.starts_with(o))
        && ASIDE_ABOUT.iter().any(|a| l.contains(a))
}

/// The part of a reply still streaming that is certain to stay after `clean`, so the overlay never
/// shows text the insert won't have (VC R-M3). Held back while undecided: a first line that could be
/// an aside, a reply opening with a quote mark (it may close at the end), and a line starting a code
/// fence. Everything returned is the start of `clean` of the finished reply.
pub(crate) fn settled(reply: &str) -> String {
    // R-M6: clean()'s fence filter first, so the aside and quote holds below see the lines clean()
    // sees ("```\nHere is the rewritten text:\n…", "Here is…:\n```\n\"Hi Sam.\"\n```"). Finished
    // fence lines go; an unfinished last line that may be a fence is held.
    let (done, last) = match reply.rfind('\n') {
        Some(i) => (&reply[..i + 1], &reply[i + 1..]),
        None => ("", reply),
    };
    let mut kept: String = done
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .map(|l| format!("{l}\n"))
        .collect();
    if !last.trim_start().starts_with('`') {
        kept.push_str(last);
    }
    let t = kept.trim_start();
    // The body, past a finished aside line ("Here is the rewritten text:\n\"Hi…\"", VC R-M5): if it
    // opens with a quote, clean() may strip it at the end, so hold the whole reply until then.
    let body = match t.split_once('\n') {
        Some((first, rest)) if is_aside(first) => rest.trim_start(),
        _ => t,
    };
    if body.starts_with(['"', '\u{201c}']) {
        return String::new();
    }
    let first_done = t.contains('\n');
    let opener = t.to_lowercase();
    if !first_done
        && (opener.is_empty()
            || ASIDE_OPENERS
                .iter()
                .any(|o| o.starts_with(opener.as_str()) || opener.starts_with(o)))
    {
        return String::new();
    }
    // The finished text is never shorter there: trailing spaces aside, clean() only drops whole lines.
    clean(t)
}
