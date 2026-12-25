//! The t7 Task 6 eval meetings in `evals/meeting/*.toml`, each with an answer key (outline order,
//! tasks, flagged moments), and the checker. Shared by `summary_evals.rs` (fake model) and
//! `summary_models.rs` (the real model).
#![allow(dead_code)]

use std::path::Path;
use whisper_ai::llm::Llm;
use whisper_ai::meeting::asr::{Segment, Track};
use whisper_ai::meeting::names::{NameSource, Named};
use whisper_ai::meeting::summary::*;

pub struct Meeting {
    pub file: String,
    pub notes: String,
    pub flags: Vec<Flag>,
    pub named: Vec<Named>,
    pub outline: Vec<String>,
    pub tasks: Vec<Vec<String>>,
    pub flag_words: Vec<Vec<String>>,
    /// The planted facts: each a list of key words that one line of the summary must have.
    pub facts: Vec<Vec<String>>,
    /// Decision 152: each a person and key words; every task line with the words is that person's.
    pub owners: Vec<Vec<String>>,
    /// Decision 152: each a person and key words; every summary line with the words names that person.
    pub people: Vec<Vec<String>>,
    /// Decision 153 (c): each the speaker of an ask that names no one, and key words of the task
    /// asked. A task with an owner key's words that lists that speaker is counted and printed, not
    /// failed (an open Medium), unless a code rule changed or folded it.
    pub unnamed: Vec<Vec<String>>,
    /// Decision 157: each a person and key words of a proposal they made; a summary line outside the
    /// task list with the words that credits a proposal (proposed, suggested, recommended) names that
    /// person last before the verb.
    pub credits: Vec<Vec<String>>,
    /// vc-dense-startdate-M1: each the key words of a plan the meeting took back; no task has them.
    pub dropped: Vec<Vec<String>>,
    /// vc-d215-dense-9c86-prose-M1: each the key words of a claim the meeting never made ("the support
    /// lead was filled"); no summary line outside the task list has them all in one clause.
    pub wrong: Vec<Vec<String>>,
}

fn ms(stamp: &str) -> u64 {
    let (m, s) = stamp.split_once(':').expect("mm:ss");
    (m.parse::<u64>().unwrap() * 60 + s.parse::<u64>().unwrap()) * 1000
}

fn strings(v: &toml::Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

/// A flag clicked at `at` ms: the 30 s before it important, the 30 s before that context.
pub fn flag_at_ms(at: u64) -> Flag {
    Flag {
        important: (at.saturating_sub(30_000), at),
        context: (at.saturating_sub(60_000), at.saturating_sub(30_000)),
    }
}

/// The three sparse eval meetings (`evals/meeting`).
pub fn load() -> Vec<Meeting> {
    load_dir("evals/meeting")
}

/// The dense eval meeting (`evals/meeting-dense`): about 4,400 spoken words over 31 minutes.
pub fn load_dense() -> Vec<Meeting> {
    load_dir("evals/meeting-dense")
}

/// d292: the take-back traps (`evals/meeting-takeback`): a plan taken back, and plans questioned but kept.
pub fn load_takeback() -> Vec<Meeting> {
    load_dir("evals/meeting-takeback")
}

fn load_dir(sub: &str) -> Vec<Meeting> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(sub);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .map(|p| {
            let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
            let user = t["user"].as_str().unwrap();
            let rows: Vec<Vec<String>> = t["segments"]
                .as_array()
                .unwrap()
                .iter()
                .map(strings)
                .collect();
            let named = rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let start = ms(&r[0]);
                    let next = rows.get(i + 1).map_or(start + 10_000, |n| ms(&n[0]));
                    let track = if r[1] == user {
                        Track::Mic
                    } else {
                        Track::Call
                    };
                    Named {
                        seg: Segment {
                            track,
                            start_ms: start,
                            end_ms: next.min(start + 10_000),
                            text: r[2].clone(),
                            bleed: false,
                        },
                        name: r[1].clone(),
                        source: if track == Track::Mic {
                            NameSource::User
                        } else {
                            NameSource::Page
                        },
                        emb: None,
                    }
                })
                .collect();
            let flags = strings(&t["flags"])
                .iter()
                .map(|s| flag_at_ms(ms(s)))
                .collect();
            let a = t["answer"].as_table().unwrap();
            let lists = |k: &str| a[k].as_array().unwrap().iter().map(strings).collect();
            Meeting {
                file: p.file_name().unwrap().to_string_lossy().into_owned(),
                notes: t["notes"].as_str().unwrap().to_string(),
                flags,
                named,
                outline: strings(&a["outline"]),
                tasks: lists("tasks"),
                flag_words: lists("flags"),
                facts: a
                    .get("facts")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                owners: a
                    .get("owners")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                people: a
                    .get("people")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                unnamed: a
                    .get("unnamed")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                credits: a
                    .get("credits")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                dropped: a
                    .get("dropped")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
                wrong: a
                    .get("wrong")
                    .map(|v| v.as_array().unwrap().iter().map(strings).collect())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// The chunk notes of every window before `upto` (the pipeline the wiring runs during the
/// meeting), with the fixture's file name as the meeting id (the queue's merge key). Each result
/// goes into a `WindowNotes`, so a window that rode in a failed request is rebuilt at the end.
pub fn chunk_windows(llm: &dyn Llm, m: &Meeting, ctx: u32, upto: usize) -> Vec<Option<String>> {
    let mut notes = WindowNotes::new();
    for (i, w) in windows(&m.named) {
        if i >= upto {
            break;
        }
        let r = chunk_ctx(llm, &m.file, w, ctx);
        if let Err(e) = &r {
            eprintln!(
                "{} window {i}: chunk failed, rebuilt at the end: {e:#}",
                m.file
            );
        }
        notes.record(i, &r);
    }
    notes.notes()
}

/// The window still open at stop: the last one with speech.
pub fn last_window(m: &Meeting) -> usize {
    m.named.iter().map(window_of).max().unwrap_or(0)
}

/// The app's pipeline: chunks every 5 minutes during the call, then at stop the final summary,
/// which takes the last (open) window itself (decision 34, option a), with the app's settings
/// (`Settings::app`: the second reading, decision 110).
pub fn summarise(llm: &dyn Llm, m: &Meeting, ctx: u32) -> Summary {
    let notes = chunk_windows(llm, m, ctx, last_window(m));
    let s = Settings::app(ctx);
    finish_with(llm, &m.file, &notes, &m.notes, &m.flags, &m.named, &s).unwrap()
}

/// Every key word is in `line` (any case). A key may list alternatives that mean the same thing,
/// split by "|" ("half|50%|halv"), and then any one of them will do (decision 50: facts, not
/// wording; only true equivalents, never a different number). A key of three characters or fewer
/// ("EU") matches a whole word; a key that starts with a digit matches that figure and not part of
/// a longer one ("49" is not in "1,490"; "14" is in "14th"); longer keys match anywhere.
/// Decision 153 (c): a miss that is counted and printed but does not fail the run.
/// A clause that says something is not so ("the support lead role is not filled yet") claims nothing
/// a `wrong` key could catch: it is the true line.
fn negated(clause: &str) -> bool {
    let c = format!(" {} ", clause.to_lowercase());
    [
        " not ",
        "n't ",
        " never ",
        " no ",
        " yet ",
        " still open",
        " nothing ",
    ]
    .iter()
    .any(|n| c.contains(n))
}

pub fn print_only(item: &str) -> bool {
    item.starts_with("unnamed ") || item.starts_with("unsure owner ")
}

pub fn has_all(line: &str, words: &[String]) -> bool {
    let line = thousands(&line.to_lowercase());
    words.iter().all(|w| {
        w.split('|')
            .any(|alt| contains_key(&line, &thousands(&alt.trim().to_lowercase())))
    })
}

/// `text` with "5,000" and "5k" written "5 thousand", so one figure is one however it is written
/// ("$5,000", "5k", "5 thousand"). Applied to the line and to the key, so a key may use either.
fn thousands(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit()
            || (i > 0 && (chars[i - 1].is_ascii_digit() || chars[i - 1] == ','))
        {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        out.extend(&chars[start..i]);
        let rest = &chars[i..];
        let group = rest.starts_with(&[',', '0', '0', '0'])
            && !rest.get(4).is_some_and(|c| c.is_ascii_digit());
        let k = rest.first() == Some(&'k') && !rest.get(1).is_some_and(|c| c.is_alphanumeric());
        if group {
            out.push_str(" thousand");
            i += 4;
        } else if k {
            out.push_str(" thousand");
            i += 1;
        }
    }
    out
}

fn contains_key(line: &str, key: &str) -> bool {
    if key.is_empty() {
        return true;
    }
    let lead = key.starts_with(|c: char| c.is_ascii_digit());
    let trail = key.ends_with(|c: char| c.is_ascii_digit());
    if !lead && !trail && key.chars().count() > 3 {
        return line.contains(key);
    }
    let chars: Vec<char> = line.chars().collect();
    let k: Vec<char> = key.chars().collect();
    (0..chars.len().saturating_sub(k.len().saturating_sub(1))).any(|i| {
        if chars[i..i + k.len()] != k[..] {
            return false;
        }
        let before = i.checked_sub(1).map(|j| chars[j]);
        let after = chars.get(i + k.len()).copied();
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        // No digit next to it, and no "1,"-style group or "1."-style decimal point joining one.
        let clear_before = !digit(before)
            && !(matches!(before, Some(',' | '.')) && i >= 2 && chars[i - 2].is_ascii_digit());
        let clear_after = !digit(after)
            && !(matches!(after, Some(',' | '.')) && digit(chars.get(i + k.len() + 1).copied()));
        if lead || trail {
            // A figure: not part of a longer one at the end(s) that are digits.
            (!lead || clear_before) && (!trail || clear_after)
        } else {
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        }
    })
}

/// The planted facts that no single transcript line has all the words of: none, in a sound fixture.
pub fn facts_not_said(m: &Meeting) -> Vec<Vec<String>> {
    m.facts
        .iter()
        .filter(|f| !m.named.iter().any(|n| has_all(&n.seg.text, f)))
        .cloned()
        .collect()
}

/// The figures in `text`, read as the summary code reads them (`figures`: "25,000", "25k" and
/// "25 thousand" are one; no moment time, no list number).
fn numbers_in(text: &str) -> std::collections::BTreeSet<String> {
    figures(text).into_iter().collect()
}

/// The figures in the summary that the meeting never said (not in its transcript or notes): invented
/// content, as far as a check on figures can see. Empty in a sound summary.
pub fn invented_numbers(m: &Meeting, s: &Summary) -> Vec<String> {
    let said: String = m
        .named
        .iter()
        .map(|n| n.seg.text.as_str())
        .chain(std::iter::once(m.notes.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    // A figure said in words ("four") is the figure written in digits (4).
    let mut spoken = numbers_in(&said);
    // ("half" is 50 for the pipeline's check, but here only the key's listed equivalents count for it.)
    let no_half: String = said
        .split_whitespace()
        .filter(|w| {
            !w.trim_matches(|c: char| !c.is_alphanumeric())
                .eq_ignore_ascii_case("half")
        })
        .collect::<Vec<_>>()
        .join(" ");
    spoken.extend(spoken_numbers(&no_half).iter().map(u32::to_string));
    let said = spoken;
    let keys: Vec<&Vec<String>> = m
        .facts
        .iter()
        .chain(&m.flag_words)
        .chain(&m.tasks)
        .collect();
    let mut invented = std::collections::BTreeSet::new();
    for line in s.markdown.lines() {
        let low = line.to_lowercase();
        // A figure an answer key lists as the same thing as something said ("half|50%") is not
        // invented in a line that also has another word of that key ("travel", VB TW-L4).
        let mut allowed = std::collections::BTreeSet::new();
        for key in &keys {
            for (i, elem) in key.iter().enumerate() {
                let others = key.iter().enumerate().any(|(j, e)| {
                    j != i
                        && e.split('|')
                            .any(|a| contains_key(&low, &a.trim().to_lowercase()))
                });
                if others {
                    for alt in elem.split('|') {
                        allowed.extend(numbers_in(alt));
                    }
                }
            }
        }
        for f in numbers_in(line) {
            if !said.contains(&f) && !allowed.contains(&f) {
                invented.insert(f);
            }
        }
    }
    invented.into_iter().collect()
}

/// What the summary missed from the answer key; empty means a pass.
pub fn check(m: &Meeting, s: &Summary) -> Vec<String> {
    let mut miss: Vec<String> = check_items(m, s).into_iter().map(|(_, d)| d).collect();
    // Decision 224: more than `MAX_FIGURE_ADDS` sentences added by the figure backstop fails.
    miss.extend(too_many_figure_adds(s));
    miss
}

/// `check`, each miss with the answer-key item it is about (the same item across runs).
pub fn check_items(m: &Meeting, s: &Summary) -> Vec<(String, String)> {
    let mut miss = Vec::new();
    let headings: Vec<String> = s
        .markdown
        .lines()
        .filter(|l| l.starts_with("## "))
        .map(|l| l.to_lowercase())
        .collect();
    let mut from = 0;
    for o in &m.outline {
        match headings[from..]
            .iter()
            .position(|h| h.contains(&o.to_lowercase()))
        {
            Some(i) => from += i + 1,
            None => miss.push((
                format!("outline '{o}'"),
                format!("outline heading '{o}' missing or out of order"),
            )),
        }
    }
    for t in &m.tasks {
        if !s.tasks.iter().any(|line| has_all(line, t)) {
            miss.push((format!("task {t:?}"), format!("task {t:?}")));
        }
    }
    for f in &m.facts {
        if !s.markdown.lines().any(|l| has_all(l, f)) {
            miss.push((
                format!("fact {f:?}"),
                format!("fact {f:?} is not in the summary"),
            ));
        }
    }
    for words in &m.dropped {
        for line in &s.tasks {
            if has_all(line.split(" (context: ").next().unwrap_or(line), words) {
                miss.push((
                    format!("dropped {words:?}"),
                    format!("a task the meeting dropped is listed: {line}"),
                ));
            }
        }
    }
    // A claim the meeting never made, in one clause of a summary line that is no task.
    for words in &m.wrong {
        let mut in_tasks = false;
        for line in s.markdown.lines() {
            if let Some(h) = line.strip_prefix("## ") {
                in_tasks = h.trim().eq_ignore_ascii_case("tasks");
                continue;
            }
            if !in_tasks
                && line
                    .split(['.', ';', ','])
                    .any(|clause| has_all(clause, words) && !negated(clause))
            {
                miss.push((
                    format!("wrong {words:?}"),
                    format!("a claim the meeting never made: {line}"),
                ));
            }
        }
    }
    // Decision 152: a task with an owner key's words is that person's, and a summary line with a
    // people key's words names that person (a wrong person is worse than a missed detail).
    for o in &m.owners {
        let (who, words) = o.split_first().expect("a person and words");
        for line in &s.tasks {
            let task = line.split(" (context: ").next().unwrap_or(line);
            let owner = task.split_once(": ").map_or("", |(w, _)| w);
            if has_all(task, words) && !has_all(owner, std::slice::from_ref(who)) {
                // Decision 153 (c): the asker of an ask that names no one, as the owner, is printed
                // and does not fail; a code rule's owner change or fold of the task still fails.
                let unnamed = m.unnamed.iter().any(|u| {
                    let (asker, said) = u.split_first().expect("a speaker and words");
                    owner.eq_ignore_ascii_case(asker) && has_all(task, said)
                });
                let by_rule = s.people.iter().any(|p| {
                    (p.starts_with("owner: ") || p.starts_with("folded: ")) && has_all(p, words)
                });
                if unnamed && !by_rule {
                    miss.push((
                        format!("unnamed owner {o:?}"),
                        format!("an ask that names no one, its speaker as the owner (decision 153, printed, not failed): a task with {words:?} is not {who}'s: {line}"),
                    ));
                    continue;
                }
                // d243: a wrong owner the summary itself marks "(owner unsure)" is no confident
                // name (d234): it is counted and printed on its own, not failed.
                if task.ends_with(" (owner unsure)") && !by_rule {
                    miss.push((
                        format!("unsure owner {o:?}"),
                        format!(
                            "a task with {words:?} is marked unsure, and is not {who}'s: {line}"
                        ),
                    ));
                    continue;
                }
                miss.push((
                    format!("person owner {o:?}"),
                    format!("a task with {words:?} is not {who}'s: {line}"),
                ));
            }
        }
    }
    for p in &m.people {
        let (who, words) = p.split_first().expect("a person and words");
        for line in s.markdown.lines() {
            if has_all(line, words) && !has_all(line, std::slice::from_ref(who)) {
                miss.push((
                    format!("person {p:?}"),
                    format!("a line with {words:?} does not name {who}: {line}"),
                ));
            }
        }
    }
    // Decision 157: a proposal is credited to the person who made it.
    for c in &m.credits {
        let (who, words) = c.split_first().expect("a person and words");
        let mut in_tasks = false;
        for line in s.markdown.lines() {
            if let Some(h) = line.strip_prefix("## ") {
                in_tasks = h.trim().eq_ignore_ascii_case("tasks");
                continue;
            }
            if in_tasks || !has_all(line, words) {
                continue;
            }
            if let Some(credited) = credited(line, &m.named) {
                if !credited.eq_ignore_ascii_case(who) {
                    miss.push((
                        format!("person credit {c:?}"),
                        format!("a proposal with {words:?} is credited to {credited}, not {who}: {line}"),
                    ));
                }
            }
        }
    }
    for (f, words) in m.flags.iter().zip(&m.flag_words) {
        let s_ = f.important.1 / 1000;
        let stamp = format!("- [{:02}:{:02}]", s_ / 60, s_ % 60);
        let item = format!("flag {stamp}");
        // Decision 156: every bullet with the flag's stamp is read; one with the answer is enough.
        let stamped: Vec<&str> = s
            .markdown
            .lines()
            .filter(|l| l.starts_with(&stamp))
            .collect();
        match stamped.first() {
            None => miss.push((item, format!("flag {stamp} has no bullet"))),
            Some(_) if stamped.iter().any(|l| has_all(l, words)) => {}
            Some(l) => miss.push((item, format!("flag {stamp} lacks {words:?}: {l}"))),
        }
    }
    miss
}

/// Decision 157: the speaker a summary line credits with a proposal: the last one named before its
/// first "proposed", "suggested" or "recommended" (any tense), not as a possessive ("Lena's
/// recruiter"). A passive one ("was suggested") is credited to the name after "by" in its clause,
/// else to the name the line opens with as "Name:". None when the line credits no proposal or names
/// no speaker so.
pub fn credited(line: &str, named: &[Named]) -> Option<String> {
    const VERBS: &[&str] = &[
        "proposed",
        "proposes",
        "proposing",
        "suggested",
        "suggests",
        "suggesting",
        "recommended",
        "recommends",
        "recommending",
    ];
    let toks: Vec<&str> = line.split_whitespace().collect();
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let v = toks
        .iter()
        .position(|w| VERBS.contains(&bare(w).as_str()))?;
    let speaker = |w: &&str| {
        if w.ends_with("'s") || w.ends_with("\u{2019}s") {
            return None;
        }
        let b = bare(w);
        named
            .iter()
            .find(|n| n.name.to_lowercase() == b)
            .map(|n| n.name.clone())
    };
    // "was suggested", "had been also proposed": the one before may not be the one who did it.
    let helper = |w: &str| ["was", "were", "been"].contains(&bare(w).as_str());
    let adverb = |w: &str| {
        let w = bare(w);
        w.ends_with("ly") || ["also", "then", "later"].contains(&w.as_str())
    };
    let passive = bare(toks[v]).ends_with("ed")
        && (v >= 1 && helper(toks[v - 1]) || v >= 2 && adverb(toks[v - 1]) && helper(toks[v - 2]));
    if !passive {
        return toks[..v].iter().rev().find_map(speaker);
    }
    let end = (v..toks.len())
        .find(|&i| toks[i].ends_with([',', ';', '.']))
        .map_or(toks.len(), |i| i + 1);
    let by = toks[v..end]
        .windows(2)
        .find_map(|w| (bare(w[0]) == "by").then(|| speaker(&w[1])).flatten());
    by.or_else(|| {
        toks.iter()
            .find(|w| w.chars().any(char::is_alphabetic) && !w.starts_with('['))
            .filter(|w| w.ends_with(':'))
            .and_then(speaker)
    })
}

// ---------- d308: the start-date case of long-review.toml is a known issue ----------

/// The rows of the long review's key the known issue covers, as `check_items` names them: the ask
/// listed as a task (two rows) and told as a plan (one).
const KNOWN_ROWS: [&str; 3] = [
    "dropped [\"start date\", \"earlier|freeze\"]",
    "dropped [\"start\", \"earlier|sooner\"]",
    "wrong [\"start\", \"earlier|sooner\"]",
];
/// Main's own counts over six runs (dd32da3d): more than these fails.
pub const MAX_KNOWN_TASKS: usize = 12;
pub const MAX_KNOWN_CLAIMS: usize = 5;

/// What the known issue makes of one miss.
#[derive(Debug, PartialEq, Eq)]
pub enum StartDate {
    /// Not one of its rows: the miss counts as before.
    Other,
    /// Lena's ask, still listed: parked and counted, never a pass.
    Known,
    /// A start-date line that is not Lena's ask, or says a date was promised or agreed: fails.
    Worse,
}

/// The lines the known issue covered over a meeting's runs.
#[derive(Default)]
pub struct KnownIssue {
    pub tasks: std::collections::BTreeSet<(usize, String)>,
    pub claims: std::collections::BTreeSet<(usize, String)>,
}

impl KnownIssue {
    pub fn take(&mut self, m: &Meeting, run: usize, item: &str, detail: &str) -> StartDate {
        if m.file != "long-review.toml" || !KNOWN_ROWS.contains(&item) {
            return StartDate::Other;
        }
        let line = detail.split_once(": ").map_or(detail, |(_, l)| l);
        let task = item.starts_with("dropped ");
        let speakers: Vec<String> = m.named.iter().map(|n| n.name.to_lowercase()).collect();
        if !lenas_ask(line, task, &speakers) {
            return StartDate::Worse;
        }
        let set = if task {
            &mut self.tasks
        } else {
            &mut self.claims
        };
        set.insert((run, line.to_string()));
        StartDate::Known
    }

    /// The failures when a count is above main's.
    pub fn over(&self) -> Vec<String> {
        [
            ("task", self.tasks.len(), MAX_KNOWN_TASKS),
            ("claim", self.claims.len(), MAX_KNOWN_CLAIMS),
        ]
        .iter()
        .filter(|(_, n, most)| n > most)
        .map(|(what, n, most)| {
            format!("long-review.toml: the start-date ask in {n} {what} lines, main has {most}")
        })
        .collect()
    }

    /// The gate's line for the parked case, with both counts.
    pub fn report(&self, runs: usize) -> String {
        format!(
            "KNOWN ISSUE, still failing (never a pass): long-review.toml lists or tells the dropped \
             start-date ask: {} task lines (main {MAX_KNOWN_TASKS}), {} claim lines (main \
             {MAX_KNOWN_CLAIMS}), over {runs} runs",
            self.tasks.len(),
            self.claims.len()
        )
    }
}

/// True when every sentence of `line` that says the start date has Lena asking (the last speaker
/// named before the ask) and says no date was promised or agreed. A task must also be Lena's.
fn lenas_ask(line: &str, task: bool, speakers: &[String]) -> bool {
    let text = line.split(" (context: ").next().unwrap_or(line);
    if task && !text.starts_with("Lena: ") {
        return false;
    }
    let keys = [
        ["start".to_string(), "earlier|sooner".to_string()],
        ["start date".to_string(), "earlier|freeze".to_string()],
    ];
    let mut said = text
        .split(['.', ';'])
        .filter(|s| keys.iter().any(|k| has_all(s, k)))
        .peekable();
    if said.peek().is_none() {
        return false;
    }
    said.all(|sentence| {
        let words: Vec<String> = sentence
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|w| !w.is_empty())
            .collect();
        let Some(at) = (0..words.len()).find(|&i| {
            [
                "ask",
                "asks",
                "asking",
                "asked",
                "inquire",
                "inquires",
                "inquiring",
                "inquired",
                "enquire",
                "enquired",
                "discuss",
                "discussed",
            ]
            .contains(&words[i].as_str())
                || (words[i] == "check"
                    && words
                        .get(i + 1)
                        .is_some_and(|n| n == "whether" || n == "if"))
        }) else {
            return false;
        };
        // "Lena was asked" has someone else asking.
        let passive = words[at].ends_with("ed")
            && words[..at]
                .last()
                .is_some_and(|w| ["was", "is", "been", "being"].contains(&w.as_str()));
        let asker = words[..at].iter().rev().find(|w| speakers.contains(w));
        asker.is_some_and(|w| w == "lena") && !passive && !promised_or_agreed(&words)
    })
}

/// "promised" or "promise" not denied, or "agreed" of anything but to do something ("agreed to
/// ask"): a date said settled.
fn promised_or_agreed(words: &[String]) -> bool {
    (0..words.len()).any(|i| {
        let word = |j: usize| words.get(j).map_or("", String::as_str);
        let denied = words[i.saturating_sub(3)..i]
            .iter()
            .any(|w| ["not", "never", "no", "against"].contains(&w.as_str()));
        match words[i].as_str() {
            "promise" | "promised" => !denied,
            "agreed" => {
                let before = i.checked_sub(1).map_or("", word);
                ["was", "is", "been", "date"].contains(&before)
                    || word(i + 1) != "to"
                    || ["a", "an", "the", "that", "this", "her", "his"].contains(&word(i + 2))
            }
            _ => false,
        }
    })
}
