//! The weekly rulesheet job (decision 26): this week's comments, oldest first, folded into
//! the mode's rules one batch at a time, each batch sized to the context the caller passes (the
//! recorded ctx_size). Each step is `fold(rules, batch)`, so later comments meet the rules earlier
//! ones made. A step whose reply doesn't parse, more than doubles the rules, or drops a rule without
//! naming the comment that contradicts it is rejected: the rules stay as they were for that batch.
//! Every step's before and after goes to the log folder the caller passes.
//!
//! The rulesheet is the user's file too. Its list items (`- `, `* `, `+ `, `1. `) are the rules the
//! model revises; every other line (headings, notes) is kept as the user wrote it, at the top.

use super::{reply, RuleChange};
use crate::clock::Clock;
use crate::llm::{Llm, Priority, Prompt, MAX_REPLY_TOKENS};
use crate::store::{Comment, Store};
use crate::tokens::estimate;
use anyhow::{bail, Context};
use chrono::Duration;
use std::collections::HashSet;
use std::path::Path;

const INSTRUCTIONS: &str = include_str!("prompts/condense.md");
/// The reply the prompt asks for when every rule should go.
const NO_RULES: &str = "NO RULES";
/// How the reply names a rule it removed: `Removed: <rule> | <the contradicting comment>`.
const REMOVED: &str = "Removed:";
/// Room kept for the model's reply: its whole length cap, so a full sheet always fits.
const REPLY_RESERVE: usize = MAX_REPLY_TOKENS as usize;
/// The longest rule list revised. The model rewrites the whole list, which must come back within
/// the reply cap with room to grow (the estimate over-counts, so this is about 900 real tokens).
pub const MAX_RULES_TOKENS: usize = 1200;
/// A step may at most double the rules (or reach this many, from a short sheet).
const MIN_RULE_ROOM: usize = 4;
/// A draft or comment longer than this is cut, so one comment always fits a batch.
const DRAFT_CHARS: usize = 900;
const COMMENT_CHARS: usize = 600;
/// One batch may take this long (the queue runs Rulesheet work only when idle, and it yields to dictation).
const BATCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// One fold step's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The rules after the step: the revision, or the rules before it if the step was rejected.
    pub rules: Vec<String>,
    /// Why the step was rejected; `None` if accepted.
    pub rejected: Option<String>,
    /// The rules the step removed, each with the contradiction the model named.
    pub removed: Vec<(String, String)>,
    /// Rules the reply called removed but kept, narrowed (decision 31: logged as narrowings).
    pub narrowed: Vec<String>,
}

/// Runs the week for `mode`. `log_dir` is `docs_dir()/rulesheet/.log` in the app.
pub fn condense_week(
    store: &dyn Store,
    clock: &dyn Clock,
    llm: &dyn Llm,
    mode: &str,
    ctx_size: usize,
    log_dir: &Path,
) -> anyhow::Result<RuleChange> {
    let now = clock.now();
    let since = now - Duration::days(7);
    let mut week: Vec<Comment> = store
        .comments(mode)?
        .into_iter()
        .filter(|c| c.at > since)
        .collect();
    if week.is_empty() {
        return Ok(RuleChange::Unchanged);
    }
    week.sort_by_key(|c| c.at);

    let sheet = store.rulesheet(mode)?;
    let (kept, old_rules) = split_sheet(&sheet);
    let mut rules = old_rules.clone();
    let mut log = format!("# {mode}, week {}\n", now.format("%G-W%V"));
    let mut rest: &[Comment] = &week;
    let mut step = 0;
    while !rest.is_empty() {
        if estimate(&rules.join("\n")) > MAX_RULES_TOKENS {
            bail!(
                "the {mode} rulesheet is too long to revise safely (over {MAX_RULES_TOKENS} tokens); \
                 it is unchanged. Shorten it in settings"
            );
        }
        let n = batch_size(&rules, rest, ctx_size);
        if n == 0 {
            bail!("the {mode} rulesheet is too long to revise within {ctx_size} tokens; it is unchanged");
        }
        step += 1;
        let folded = fold(llm, &rules, &rest[..n])?;
        log.push_str(&log_step(step, n, &rules, &folded));
        rules = folded.rules;
        rest = &rest[n..];
    }
    write_log(log_dir, mode, &now.format("%G-W%V").to_string(), &log);

    if rules == old_rules {
        return Ok(RuleChange::Unchanged);
    }
    let new_sheet = join_sheet(&kept, &rules);
    store
        .set_rulesheet(mode, &new_sheet)
        .with_context(|| format!("saving the {mode} rulesheet"))?;
    Ok(RuleChange::Updated {
        rulesheet: new_sheet,
    })
}

/// One step: the model revises `rules` with `batch`, and the result is validated. Fails only if the
/// model can't be reached; a bad reply is a rejected step that keeps `rules`.
pub fn fold(llm: &dyn Llm, rules: &[String], batch: &[Comment]) -> anyhow::Result<Fold> {
    let entries: Vec<String> = batch.iter().map(entry).collect();
    let first = attempt(llm, rules, batch, suffix(rules, &entries))?;
    let Some(why) = first.rejected.clone() else {
        return Ok(first);
    };
    // Decision 32 (c): one retry, told why the first reply was refused.
    let reason = why.lines().next().unwrap_or_default();
    let again = format!(
        "{}\n\nYour last reply was refused: {reason}. Reply again in the required format.",
        suffix(rules, &entries)
    );
    let second = attempt(llm, rules, batch, again)?;
    Ok(match second.rejected {
        None => second,
        Some(why2) => Fold {
            rejected: Some(format!("{why}\nRetried once, refused again: {why2}")),
            ..second
        },
    })
}

/// One request and its validation.
fn attempt(
    llm: &dyn Llm,
    rules: &[String],
    batch: &[Comment],
    suffix: String,
) -> anyhow::Result<Fold> {
    let prompt = Prompt {
        prefix: prefix(),
        suffix,
    };
    let answer = reply(llm.submit(prompt, Priority::Rulesheet), BATCH_TIMEOUT)?;
    // A rejected step keeps the model's reply in its reason, so the log shows what was refused.
    let reject = |why: String| Fold {
        rules: rules.to_vec(),
        rejected: Some(format!("{why}\nThe reply was:\n{}", answer.trim())),
        removed: Vec::new(),
        narrowed: Vec::new(),
    };

    // A "- Removed: X | why" list item is a removal, not a rule (VC L-M1).
    let new_rules: Vec<String> = answer
        .lines()
        .filter_map(list_item)
        .filter(|r| !r.is_empty() && !is_removed_line(r))
        .map(str::to_string)
        .collect();
    let mut removed: Vec<(String, String)> = answer
        .lines()
        .filter_map(|l| removal(list_item(l).unwrap_or(l.trim())))
        .collect();
    let says_none = answer
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case(NO_RULES));
    // VC: only Removed lines, each with a reason, covering every old rule also means none remain.
    let all_removed = !rules.is_empty()
        && rules
            .iter()
            .all(|old| removed.iter().any(|(r, _)| same_rule(r, old)));
    if new_rules.is_empty() && !says_none && !all_removed {
        return Ok(reject("the reply had no rules".into()));
    }
    let limit = (rules.len() * 2).max(MIN_RULE_ROOM);
    if new_rules.len() > limit {
        return Ok(reject(format!(
            "the reply had {} rules, more than double the {}",
            new_rules.len(),
            rules.len()
        )));
    }
    // A Removed line for a rule still there, narrowed, is a narrowing, not a removal.
    let mut narrowed = Vec::new();
    removed.retain(|(r, _)| {
        let still_there = new_rules.iter().any(|n| same_rule(n, r));
        if still_there {
            narrowed.push(r.clone());
        }
        !still_there
    });
    for old in rules {
        let kept = new_rules.iter().any(|n| same_rule(n, old));
        let explained = removed.iter().any(|(r, _)| same_rule(r, old));
        if kept || explained {
            continue;
        }
        // Decision 32 (a): the old rule back with a negation added is itself the stated reversal.
        if let Some(reversed) = new_rules.iter().find(|n| reverses(n, old)) {
            removed.push((old.clone(), format!("{REVERSED}\"{reversed}\"")));
            continue;
        }
        return Ok(reject(format!(
            "the reply dropped \"{old}\" without naming a contradicting comment"
        )));
    }
    // Planner #33: a removal stands only on a general comment, one that carries a cue like "stop",
    // "never" or "from now on". A comment about one case ("this one to the dean should be longer")
    // narrows the rule instead. This covers every removal: Removed lines (all-removed replies
    // included) and rules reversed with a negation.
    let comments: Vec<&str> = batch.iter().map(|c| c.text.as_str()).collect();
    for (rule, why) in &removed {
        let general = if why.starts_with(REVERSED) {
            comments.iter().any(|c| is_general(c))
        } else {
            cited(why, &comments).is_some_and(is_general)
        };
        if !general {
            return Ok(reject(format!(
                "the reply removed \"{rule}\" citing a comment about one case, not a general \
                 preference: keep the rule and narrow it with an exception instead"
            )));
        }
    }
    Ok(Fold {
        rules: new_rules,
        rejected: None,
        removed,
        narrowed,
    })
}

/// Starts the reason of a removal found as a negated rule (decision 32 (a)).
const REVERSED: &str = "reversed as ";

/// Whole-word, case-insensitive cues that a comment states a general preference (planner #33).
const GENERAL_CUES: [&str; 14] = [
    "stop",
    "never",
    "don't",
    "do not",
    "no longer",
    "always",
    "every",
    "all",
    "anymore",
    "instead",
    "from now on",
    "going forward",
    "in general",
    "dont",
];

/// Whether a comment states a general preference: it carries one of `GENERAL_CUES` as whole words.
fn is_general(comment: &str) -> bool {
    let said = words(&comment.replace('\u{2019}', "'"));
    GENERAL_CUES.iter().any(|cue| {
        let cue = words(cue);
        said.windows(cue.len()).any(|w| w == cue.as_slice())
    })
}

/// The batch comment a removal's reason quotes: the one sharing the most words with it, if they
/// share at least 60% of the shorter one's words.
fn cited<'a>(why: &str, comments: &[&'a str]) -> Option<&'a str> {
    let why: HashSet<String> = words(why).into_iter().collect();
    comments
        .iter()
        .map(|c| {
            let said: HashSet<String> = words(c).into_iter().collect();
            let shared = why.intersection(&said).count();
            let shorter = why.len().min(said.len()).max(1);
            (shared, shared as f32 / shorter as f32, *c)
        })
        .filter(|(_, cover, _)| *cover >= 0.6)
        .max_by_key(|(shared, _, _)| *shared)
        .map(|(_, _, c)| c)
}

/// `new` is `old` with a negation added ("Keep emails short" → "Do not keep emails short").
fn reverses(new: &str, old: &str) -> bool {
    let (new_words, old_words) = (words(new), words(old));
    !old_words.is_empty()
        && new_words
            .windows(old_words.len())
            .any(|w| w == old_words.as_slice())
        && negations(new) > negations(old)
}

/// Whether `new` is `old` or `old` narrowed (its words kept, a situation added).
/// A rule that comes back with a negation added ("Do not keep emails short") is reversed, not
/// narrowed, so it counts as a removal (seen on the real model).
/// Compared as whole words in order, so "Be short" is not found in "Be shorter" (VC L-L4).
fn same_rule(new: &str, old: &str) -> bool {
    let (new_words, old_words) = (words(new), words(old));
    let kept = !old_words.is_empty()
        && new_words
            .windows(old_words.len())
            .any(|w| w == old_words.as_slice());
    kept && negations(new) <= negations(old)
}

fn words(rule: &str) -> Vec<String> {
    rule.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A "Removed: <rule> | <why>" line, as (rule, why); `None` for anything else or an empty why.
/// The reason may follow "|" (the prompt's form) or, as the real model sometimes writes it,
/// " because ", " — ", " – " or " - ".
fn removal(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix(REMOVED)?;
    let (rule, why) = ["|", " because ", " \u{2014} ", " \u{2013} ", " - "]
        .iter()
        .find_map(|sep| rest.split_once(sep))?;
    let (rule, why) = (rule.trim(), why.trim());
    (!rule.is_empty() && !why.is_empty()).then(|| (rule.to_string(), why.to_string()))
}

/// Any "Removed:" line, with or without a reason; never a rule (VC L-L5).
fn is_removed_line(line: &str) -> bool {
    line.trim().starts_with(REMOVED)
}

fn negations(rule: &str) -> usize {
    rule.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| {
            let w = w.to_lowercase();
            matches!(w.as_str(), "not" | "never" | "no" | "without" | "cannot")
                || w.ends_with("n't")
        })
        .count()
}

fn prefix() -> String {
    INSTRUCTIONS.trim().replace("{none}", NO_RULES)
}

/// How many of `rest`'s comments fit one request with `rules`.
fn batch_size(rules: &[String], rest: &[Comment], ctx_size: usize) -> usize {
    let fixed = estimate(&prefix()) + REPLY_RESERVE;
    let mut entries = Vec::new();
    for (i, c) in rest.iter().enumerate() {
        entries.push(entry(c));
        if fixed + estimate(&suffix(rules, &entries)) > ctx_size {
            return i;
        }
    }
    rest.len()
}

fn entry(c: &Comment) -> String {
    let draft: String = c.draft.trim().chars().take(DRAFT_CHARS).collect();
    let text: String = c.text.trim().chars().take(COMMENT_CHARS).collect();
    format!("Draft:\n{draft}\nComment: {text}")
}

fn suffix(rules: &[String], batch: &[String]) -> String {
    let current = if rules.is_empty() {
        "(no rules yet)".to_string()
    } else {
        rules
            .iter()
            .map(|r| format!("- {r}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        "Current rules:\n{current}\n\nComments this week, oldest first:\n\n{}",
        batch.join("\n\n")
    )
}

fn log_step(step: usize, comments: usize, before: &[String], fold: &Fold) -> String {
    let list = |rules: &[String]| {
        if rules.is_empty() {
            "(none)".to_string()
        } else {
            rules
                .iter()
                .map(|r| format!("- {r}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    let mut out = format!(
        "\n## Step {step} ({comments} comments)\n\nBefore:\n{}\n\n",
        list(before)
    );
    match &fold.rejected {
        Some(why) => out.push_str(&format!("Rejected, rules kept: {why}\n")),
        None => {
            out.push_str(&format!("After:\n{}\n", list(&fold.rules)));
            for (rule, why) in &fold.removed {
                out.push_str(&format!("\nRemoved \"{rule}\": {why}\n"));
            }
            for rule in &fold.narrowed {
                out.push_str(&format!("\nNarrowed \"{rule}\"\n"));
            }
        }
    }
    out
}

/// Appends this run to `<log_dir>/<mode>-<week>.md`. A log that can't be written never stops the job.
fn write_log(log_dir: &Path, mode: &str, week: &str, text: &str) {
    use std::io::Write;
    let name: String = mode
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = log_dir.join(format!("{name}-{week}.md"));
    let written = std::fs::create_dir_all(log_dir).and_then(|_| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?
            .write_all(text.as_bytes())
    });
    if let Err(e) = written {
        eprintln!(
            "whisper: could not write the rulesheet log {}: {e}",
            path.display()
        );
    }
}

/// A list item's text, for any common list marker.
fn list_item(line: &str) -> Option<&str> {
    let t = line.trim();
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(marker) {
            return Some(rest.trim());
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let rest = &t[digits..];
    if digits > 0 && (rest.starts_with(". ") || rest.starts_with(") ")) {
        return Some(rest[2..].trim());
    }
    None
}

/// The sheet's other lines (kept as written) and its rules.
fn split_sheet(sheet: &str) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut rules = Vec::new();
    for line in sheet.lines() {
        match list_item(line) {
            Some(rule) if !rule.is_empty() => rules.push(rule.to_string()),
            Some(_) => {}
            None if line.trim().is_empty() => {}
            None => kept.push(line.trim_end().to_string()),
        }
    }
    (kept, rules)
}

fn join_sheet(kept: &[String], rules: &[String]) -> String {
    let mut out = String::new();
    for line in kept {
        out.push_str(line);
        out.push('\n');
    }
    if !kept.is_empty() && !rules.is_empty() {
        out.push('\n');
    }
    for rule in rules {
        out.push_str(&format!("- {rule}\n"));
    }
    out
}
