//! t7 Task 6 evals: three fixture meetings in `evals/meeting/*.toml`, each with an answer key
//! (outline order, tasks, flagged moments). This unit test proves the fixtures and the checker with
//! a fake model; the model suite (`summary_models.rs`) runs them 3 times each on the real model
//! (pass = 3 of 3).

mod meeting_evals;

use crossbeam_channel::unbounded;
use meeting_evals::{
    check, check_items, facts_not_said, has_all, invented_numbers, load, load_dense, load_takeback,
    print_only, summarise, KnownIssue, Meeting, StartDate,
};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use whisper_ai::llm::{JobHandle, Llm, Priority, Prompt, MAX_REPLY_TOKENS};
use whisper_ai::meeting::summary::*;

/// A model that answers straight from the answer key (or drops the first task).
struct KeyFake {
    finish: String,
    calls: Mutex<Vec<Prompt>>,
}

impl KeyFake {
    fn new(m: &Meeting, drop_task: bool) -> KeyFake {
        let mut md = String::new();
        if m.outline.is_empty() {
            md.push_str("## Overview\n- The meeting.\n");
        }
        for o in &m.outline {
            md.push_str(&format!("## {o}\n- detail\n"));
        }
        md.push_str("## Other points\n");
        for f in &m.facts {
            md.push_str(&format!("- {}\n", f.join(" ")));
        }
        md.push_str("## Important moments\n");
        for (f, w) in m.flags.iter().zip(&m.flag_words) {
            let s = f.important.1 / 1000;
            md.push_str(&format!(
                "- [{:02}:{:02}] {}\n",
                s / 60,
                s % 60,
                w.join(" ")
            ));
        }
        md.push_str("## Tasks\n");
        // Each task key starts with its owner, written "Who: what" as the model writes it.
        for t in m.tasks.iter().skip(drop_task as usize) {
            let (who, what) = t.split_first().expect("an owner and words");
            md.push_str(&format!("- {who}: {}\n", what.join(" ")));
        }
        KeyFake {
            finish: md,
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl Llm for KeyFake {
    fn submit(&self, prompt: Prompt, _prio: Priority) -> JobHandle {
        let text = if prompt.prefix == FINISH_PROMPT {
            self.finish.clone()
        } else {
            "Discussion:\n- x".into()
        };
        self.calls.lock().unwrap().push(prompt);
        let (tx, rx) = unbounded();
        tx.send(text).unwrap();
        JobHandle::done(rx, Arc::new(AtomicBool::new(false)))
    }
    fn prefill(&self, _prefix: &str) {}
}

#[test]
fn eval_fixtures_and_checker_are_sound() {
    let ctx = ctx_size().unwrap();
    let meetings = load();
    assert_eq!(meetings.len(), 3);
    for m in meetings.iter().chain(&load_dense()).chain(&load_takeback()) {
        assert!(
            m.named.last().unwrap().seg.start_ms > CHUNK_MS,
            "{}: spans several chunks",
            m.file
        );
        assert_eq!(m.flags.len(), m.flag_words.len(), "{}", m.file);
        // Each flag's answer words are really said inside its important 30 s.
        for (f, words) in m.flags.iter().zip(&m.flag_words) {
            let said: String = m
                .named
                .iter()
                .filter(|n| n.seg.start_ms < f.important.1 && n.seg.end_ms > f.important.0)
                .map(|n| n.seg.text.clone())
                .collect();
            assert!(
                has_all(&said, words),
                "{}: flag words {words:?} not in its span",
                m.file
            );
        }
        let good = KeyFake::new(m, false);
        let s = summarise(&good, m, ctx);
        assert_eq!(check(m, &s), Vec::<String>::new(), "{}", m.file);
        for p in good.calls.lock().unwrap().iter() {
            assert!(
                tokens(&p.prefix) + tokens(&p.suffix) + MAX_REPLY_TOKENS as usize <= ctx as usize
            );
        }
        let bad = KeyFake::new(m, true);
        assert_eq!(
            check(m, &summarise(&bad, m, ctx)).len(),
            1,
            "{}: checker catches a lost task",
            m.file
        );
    }
}

/// The dense eval meeting is dense: a long real meeting's worth of speech (about 4,400 words over
/// 31 minutes), not the sparse meetings' 250, with the answer key to match.
#[test]
fn the_dense_meeting_is_dense() {
    let dense = load_dense();
    assert_eq!(dense.len(), 1);
    let m = &dense[0];
    let words = word_count(&m.named);
    assert!((4_000..=5_000).contains(&words), "{words} words");
    let last = m.named.last().unwrap().seg.start_ms;
    assert!(
        (28 * 60_000..=34 * 60_000).contains(&last),
        "{} s",
        last / 1000
    );
    assert!(m.facts.len() >= 30, "{} facts", m.facts.len());
    assert!(m.tasks.len() >= 10, "{} tasks", m.tasks.len());
    assert_eq!(m.outline, ["budget", "hiring", "launch", "customers"]);
    assert!(m.named.iter().any(|n| n.name == "Alex"), "the user speaks");
    // The 25 thousand contractor cap, buried in a line about something else.
    assert!(
        m.facts.iter().any(|f| f == &["25", "contractor"]),
        "the contractor cap is planted"
    );
}

/// Every planted fact is really said, all its key words in one line of its meeting's transcript: an
/// answer key can't ask for what was never said (no invented content).
#[test]
fn every_planted_fact_is_said_in_one_line_of_its_transcript() {
    for m in load().iter().chain(&load_dense()).chain(&load_takeback()) {
        assert!(!m.facts.is_empty(), "{}: no planted facts", m.file);
        assert_eq!(facts_not_said(m), Vec::<Vec<String>>::new(), "{}", m.file);
    }
}

/// The checker catches a lost fact, and a fact that was never said is caught in the fixture.
#[test]
fn a_summary_lacking_a_fact_fails_the_check() {
    let ctx = ctx_size().unwrap();
    let mut m = load_dense().remove(0);
    let good = KeyFake::new(&m, false);
    assert_eq!(check(&m, &summarise(&good, &m, ctx)), Vec::<String>::new());
    // Plant a fact the summary lacks: the check names it.
    m.facts.push(vec!["zebra".into(), "quagga".into()]);
    let miss = check(&m, &summarise(&good, &m, ctx));
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].contains("zebra"), "{miss:?}");
    assert_eq!(
        facts_not_said(&m),
        vec![vec!["zebra".to_string(), "quagga".to_string()]]
    );
}

/// Decision 224: a run whose figure backstop added more than `MAX_FIGURE_ADDS` sentences fails the
/// check; at the limit it passes.
#[test]
fn d224_more_than_16_figure_sentences_added_fails_the_check() {
    let ctx = ctx_size().unwrap();
    let m = load_dense().remove(0);
    let good = KeyFake::new(&m, false);
    let mut s = summarise(&good, &m, ctx);
    s.figures_added = MAX_FIGURE_ADDS;
    assert_eq!(check(&m, &s), Vec::<String>::new());
    s.figures_added = MAX_FIGURE_ADDS + 1;
    let miss = check(&m, &s);
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].contains("17 figure sentences"), "{miss:?}");
}

/// A figure the meeting never said is caught as invented; the figures it did say are not.
#[test]
fn an_invented_figure_is_caught() {
    let m = load_dense().remove(0);
    let said = Summary {
        markdown:
            "## budget\n- [05:19] Spend was 412 thousand against 380, 25,000 for contractors, \
                   the launch is March 3rd.\n"
                .into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &said), Vec::<String>::new());
    let made_up = Summary {
        markdown: "- Spend was 412 thousand, and the offer is 999 thousand.\n".into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &made_up), vec!["999".to_string()]);
}

/// VB TT-L1: a list number ("1.") and a moment's time are not figures, whatever the meeting said.
#[test]
fn list_numbers_and_times_are_not_invented_figures() {
    let m = load_dense().remove(0);
    let s = Summary {
        markdown: "1. First point\n2. Second point\n- [31:59] Sam spoke\n".into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &s), Vec::<String>::new());
}

/// VB TT-M1: a figure written "$25,000", "25k" or "25 thousand" is the contractor cap the meeting
/// said ("25 thousand"); a figure it never said is still invented.
#[test]
fn the_same_figure_written_another_way_is_not_invented() {
    let m = load_dense().remove(0);
    for said_as in ["$25,000", "25k", "25 thousand", "$6,000"] {
        let s = Summary {
            markdown: format!("- Contractors under {said_as}\n"),
            tasks: Vec::new(),
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        };
        assert_eq!(invented_numbers(&m, &s), Vec::<String>::new(), "{said_as}");
    }
    let s = Summary {
        markdown: "- Contractors under $26,000\n".into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &s), vec!["26".to_string()]);
}

/// VB TT-L3: a short key matches a whole word, a figure matches that figure and not part of
/// another ("49" is not in "1,490"), and an ordinal still counts ("14" in "14th").
#[test]
fn short_keys_match_whole_words_and_figures() {
    let k = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(has_all("The EU terms need a check", &k(&["EU"])));
    assert!(
        !has_all("Our queue is long", &k(&["EU"])),
        "EU is not in queue"
    );
    assert!(has_all("The starter plan is 49 dollars", &k(&["49"])));
    assert!(!has_all("Revenue was 1,490 dollars", &k(&["49"])));
    assert!(!has_all("It took 17 hours", &k(&["7"])), "7 is not in 17");
    assert!(has_all("a follow-up on the 14th", &k(&["14"])));
    assert!(has_all("churn was 7 percent", &k(&["7", "churn"])));
    assert!(!has_all("churn was 17 percent", &k(&["7", "churn"])));
    assert!(
        has_all("Marta Kovacs is our contact", &k(&["Marta"])),
        "long keys stay substrings"
    );
    // WK-M1: a figure written "$5,000" or "5k" is the key's "5 thousand".
    let sign = k(&["signing", "5 thousand|5k|$5"]);
    assert!(has_all("a $5,000 signing bonus", &sign));
    assert!(has_all("a 5k signing bonus", &sign));
    assert!(has_all("a 5 thousand signing bonus", &sign));
    assert!(
        !has_all("a $50,000 signing bonus", &sign),
        "50 thousand is not 5 thousand"
    );
    assert!(
        !has_all("a $25,000 signing bonus", &sign),
        "25 thousand is not 5 thousand"
    );
    assert!(has_all(
        "DevSummit costs $6,000",
        &k(&["DevSummit", "6 thousand|6k|$6"])
    ));
    // A key that ends in a digit is that figure, not the start of a longer one.
    assert!(
        !has_all("the launch is on March 30", &k(&["March 3"])),
        "March 3 is not March 30"
    );
    assert!(has_all("the launch is on March 3rd", &k(&["March 3"])));
    assert!(has_all("the launch is on March 3.", &k(&["March 3"])));
}

/// Arm A: the model wrote "by 50%" for the meeting's "by half"; the fixture's own key lists 50% as the
/// same thing, so the figure is not invented.
#[test]
fn a_figure_the_answer_key_lists_as_an_equivalent_is_not_invented() {
    let m = load_dense().remove(0);
    let s = Summary {
        markdown: "- Priya proposed cutting the travel budget by 50%, from 60 thousand to 30\n"
            .into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &s), Vec::<String>::new());
    let other = Summary {
        markdown: "- Priya proposed cutting the travel budget by 55%, from 60 thousand to 30\n"
            .into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &other), vec!["55".to_string()]);
    // VB TW-L4: only in a line that also has a word of the key ("travel"): 50 chairs are invented.
    let elsewhere = Summary {
        markdown: "- Sam booked 50 chairs for the offsite\n".into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &elsewhere), vec!["50".to_string()]);
}

/// VB TW-H1: the chunk prompt's examples are in no fixture: a name, day or figure in a quoted
/// example that a meeting also says would hand the model that meeting's answer (and a copied example
/// would be an invented task elsewhere).
#[test]
fn no_example_in_the_chunk_prompt_is_in_a_fixture() {
    let mut meetings = load();
    meetings.extend(load_dense());
    meetings.extend(load_takeback());
    let mut said: Vec<String> = Vec::new();
    for m in &meetings {
        said.extend(m.named.iter().map(|n| n.seg.text.clone()));
        said.push(m.notes.clone());
    }
    let words = |t: &str| -> Vec<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let examples: Vec<&str> = CHUNK_PROMPT
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|q| q.starts_with("TASK:") || q.starts_with("FACT:"))
        .collect();
    assert!(examples.len() >= 3, "{examples:?}");
    for q in examples {
        for w in words(q) {
            let named = w
                .chars()
                .next()
                .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
            if !named || w == "TASK" || w == "FACT" {
                continue;
            }
            assert!(
                !said.iter().any(|t| words(t).contains(&w)),
                "the example {q:?} has {w:?}, which a fixture says"
            );
        }
    }
}

/// Dense check 4: "4 interviews" for the meeting's "four interviews" is the same figure, not an invented one.
#[test]
fn a_figure_said_in_words_is_not_invented_when_written_in_digits() {
    let m = load_dense().remove(0);
    let s = Summary {
        markdown: "- The loop could be 4 interviews done in one day\n".into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    assert_eq!(invented_numbers(&m, &s), Vec::<String>::new());
}

/// The orchestrator's A': the backstop replayed on saved summaries, before a long gate. Reads the
/// samples files named in `WHISPER_REPLAY_SAMPLES` (split by ";"), and prints for each run the
/// sentences absent before the backstop, what it would add, and how many stay absent. By hand only:
/// `cargo test -p whisper-ai --test summary_evals -- --ignored replay_the_backstop --nocapture`.
#[test]
#[ignore = "needs WHISPER_REPLAY_SAMPLES, saved samples files"]
fn replay_the_backstop_on_saved_summaries() {
    let Ok(paths) = std::env::var("WHISPER_REPLAY_SAMPLES") else {
        return;
    };
    let meetings: Vec<_> = load().into_iter().chain(load_dense()).collect();
    for path in paths.split(';').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).expect("a samples file");
        let (mut runs, mut added_all) = (0, 0);
        for part in text.split("\n=== ").skip(1) {
            let Some((head, rest)) = part.split_once(" ===\n") else {
                continue;
            };
            let file = head.split(" run ").next().unwrap_or_default();
            let Some(m) = meetings.iter().find(|m| m.file == file) else {
                continue;
            };
            let Some((_, body)) = rest.split_once("\n\n") else {
                continue;
            };
            let md = body.split("\n\nTasks parsed:").next().unwrap_or_default();
            let (before, _) = absent_sentences(md, &m.named);
            let (after_md, added) = add_absent_sentences(md, &m.named);
            let (after, _) = absent_sentences(&after_md, &m.named);
            runs += 1;
            added_all += added.len();
            let head = head.split(':').next().unwrap_or(head);
            println!(
                "REPLAY {head}: {} absent before, {} added, {} absent after\n  before: {before:#?}\n  added: {added:#?}",
                before.len(),
                added.len(),
                after.len()
            );
        }
        println!("REPLAY TOTAL {path}: {runs} runs, {added_all} sentences added");
    }
}

/// Decision 151: the task context replayed on saved summaries. For each run of the samples files named
/// in `WHISPER_REPLAY_SAMPLES` (split by ";"), each task line of "Tasks parsed" gets the context the
/// code adds now; every line that had one or has one now is printed, the saved line and the new one.
/// By hand only: `cargo test -p whisper-ai --test summary_evals -- --ignored replay_the_task_context
/// --nocapture`.
#[test]
#[ignore = "needs WHISPER_REPLAY_SAMPLES, saved samples files"]
fn replay_the_task_context_on_saved_summaries() {
    let Ok(paths) = std::env::var("WHISPER_REPLAY_SAMPLES") else {
        return;
    };
    let meetings: Vec<_> = load().into_iter().chain(load_dense()).collect();
    for path in paths.split(';').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).expect("a samples file");
        let (mut runs, mut was_all, mut now_all) = (0, 0, 0);
        let (mut bracketed, mut differ) = (0, 0);
        for part in text.split("\n=== ").skip(1) {
            let Some((head, rest)) = part.split_once(" ===\n") else {
                continue;
            };
            let file = head.split(" run ").next().unwrap_or_default();
            let Some(m) = meetings.iter().find(|m| m.file == file) else {
                continue;
            };
            let Some((_, list)) = rest.split_once("\nTasks parsed: [") else {
                continue;
            };
            // An empty list prints as "[]": nothing of the lists after it is read.
            let list = match list.strip_prefix(']') {
                Some(_) => "",
                None => list.split("\n]").next().unwrap_or_default(),
            };
            runs += 1;
            let head = head.split(':').next().unwrap_or(head);
            let (mut was, mut now) = (0, 0);
            for item in list.lines() {
                let item = item.trim().trim_end_matches(',');
                let Some(line) = item.strip_prefix('"').and_then(|i| i.strip_suffix('"')) else {
                    continue;
                };
                let line = line.replace("\\\"", "\"").replace("\\\\", "\\");
                let had = line.contains(" (context: ");
                let base = line.split(" (context: ").next().unwrap_or(&line);
                let context = context_of_task_line(&line, &m.named);
                // VC (decision 151): a closing bracket may be the date or part of the task; a line
                // read both ways that gives two answers is printed, for the live runs to cover.
                let whole = context_of_task_line_as(&line, &m.named, false);
                if base.ends_with(')') {
                    bracketed += 1;
                    if whole != context {
                        differ += 1;
                        println!(
                            "CONTEXT REPLAY BRACKET DIFFERS {head}\n  line: {line}\n  as a date: {context:?}\n  as words:  {whole:?}"
                        );
                    }
                }
                was += usize::from(had);
                now += usize::from(context.is_some());
                if had || context.is_some() {
                    println!("CONTEXT REPLAY {head}\n  saved: {line}");
                    match context {
                        Some(c) => println!("  now:   {base} (context: {c})"),
                        None => println!("  now:   {base}"),
                    }
                }
            }
            println!("CONTEXT REPLAY RUN {head}: {was} context lines saved, {now} now");
            was_all += was;
            now_all += now;
        }
        println!(
            "CONTEXT REPLAY TOTAL {path}: {runs} runs, {was_all} context lines saved, {now_all} now; {bracketed} lines end in a bracket, {differ} differ read both ways"
        );
    }
}

/// Decision 230, with no model: the task lists of the saved dense runs
/// (tests/fixtures/d230-dense-runs.md) go through
/// the people check as the app runs it on a saved summary (`check_people`, the transcript; a saved
/// summary has no chunk notes). After it no task line breaks an owner key (decision 152; an unnamed
/// ask's speaker is printed, not failed, decision 153), and every line whose owner was right stays
/// that person's with all its words. The fixture holds three wrong lines: 03:07 run 2's "Lena: send
/// the draft offer letter to Lena and Priya ...", d215's "Alex: Revise budget deck ... (to Priya)",
/// and 03:07 run 3's "Alex: postpone ... the three-year commitment ... November", which stays and is
/// marked (d234).
#[test]
fn d230_tonights_saved_dense_runs_keep_every_right_owner_and_correct_the_wrong_ones() {
    let m = load_dense()
        .into_iter()
        .find(|m| m.file == "long-review.toml")
        .expect("the dense meeting");
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/d230-dense-runs.md"
    ))
    .expect("the d230 fixture")
    .replace("\r\n", "\n");
    let owner = |l: &str| {
        l.split(" (context: ")
            .next()
            .unwrap_or(l)
            .split_once(": ")
            .map_or(String::new(), |(w, _)| w.to_string())
    };
    // An owner key the line breaks: (its person, the line is an unnamed ask's speaker's).
    let broken = |l: &str| -> Vec<bool> {
        let task = l.split(" (context: ").next().unwrap_or(l);
        let who = owner(l);
        m.owners
            .iter()
            .filter_map(|o| {
                let (person, words) = o.split_first().expect("a person and words");
                (has_all(task, words) && !has_all(&who, std::slice::from_ref(person))).then(|| {
                    m.unnamed.iter().any(|u| {
                        let (asker, said) = u.split_first().expect("a speaker and words");
                        who.eq_ignore_ascii_case(asker) && has_all(task, said)
                    })
                })
            })
            .collect()
    };
    let words = |l: &str| -> Vec<String> {
        let task = l.split(" (context: ").next().unwrap_or(l);
        let body = task.split_once(": ").map_or(task, |(_, b)| b);
        body.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
            .map(str::to_lowercase)
            .collect()
    };
    let (mut runs, mut wrong_before) = (0, 0);
    let mut bad: Vec<String> = Vec::new();
    for part in text.split("\n=== ").skip(1) {
        let (head, list) = part.split_once(" ===\n").expect("a run's header");
        let lines: Vec<String> = list
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect();
        assert!(!lines.is_empty(), "{head}");
        runs += 1;
        let (_, after, people) = check_people("## Tasks\n- None", &lines, &m.named);
        wrong_before += lines
            .iter()
            .filter(|l| broken(l).iter().any(|unnamed| !unnamed))
            .count();
        // d234: a line marked "(owner unsure)" is no confidently wrong owner.
        for l in after.iter().filter(|l| !l.contains("(owner unsure)")) {
            if !broken(l).iter().all(|unnamed| *unnamed) {
                bad.push(format!("{head}: a wrong owner after the check: {l}"));
            }
        }
        for l in lines.iter().filter(|l| broken(l).is_empty()) {
            let (who, want) = (owner(l), words(l));
            let task = l.split(" (context: ").next().unwrap_or(l);
            let changed = people
                .iter()
                .find(|p| p.starts_with(&format!("owner: {task} ")));
            if let Some(p) = changed {
                bad.push(format!("{head}: a right owner changed: {p}"));
            }
            let kept = after.iter().any(|a| {
                let have = words(a);
                owner(a) == who
                    && want.iter().filter(|w| have.contains(w)).count() * 3 >= want.len() * 2
            });
            if !kept {
                bad.push(format!("{head}: a right owner's line lost: {l}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert_eq!(runs, 6, "the fixture's six runs");
    assert_eq!(wrong_before, 3, "the fixture's three wrong lines");
}

/// Decision 152: an owner key fails a task with its words that is someone else's, and a people key
/// fails a summary line with its words that does not name the person; the right ones pass.
#[test]
fn a_task_or_line_that_names_the_wrong_person_fails_the_check() {
    let mut m = load_dense().remove(0);
    m.owners = vec![vec!["Theo".into(), "visitor badges".into()]];
    m.people = vec![vec!["Ines".into(), "release captain".into()]];
    let s = Summary {
        markdown:
            "## Overview\n- Bram is the release captain.\n- Bram named Ines the release captain.\n"
                .into(),
        tasks: vec![
            "Nora: order the visitor badges".into(),
            "Theo: order the visitor badges (Friday)".into(),
        ],
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    let miss: Vec<String> = check_items(&m, &s)
        .into_iter()
        .filter(|(item, _)| item.starts_with("person "))
        .map(|(_, d)| d)
        .collect();
    assert_eq!(miss.len(), 2, "{miss:?}");
    assert!(
        miss.iter()
            .any(|d| d.contains("Nora: order the visitor badges")),
        "{miss:?}"
    );
    assert!(
        miss.iter()
            .any(|d| d.contains("- Bram is the release captain.")),
        "{miss:?}"
    );
}

/// Decision 153 (c): a task whose owner is the speaker of an ask that names no one (the meeting's
/// `unnamed` key) is counted and printed, and does not fail the run (an open Medium for the next
/// round).
fn unnamed_case(task: &str, people: &[&str]) -> Vec<(String, String)> {
    let mut m = load_dense().remove(0);
    m.owners = vec![vec!["Theo".into(), "visitor badges".into()]];
    m.unnamed = vec![vec!["Nora".into(), "visitor badges".into(), "lobby".into()]];
    m.people = Vec::new();
    let s = Summary {
        markdown: "## Overview\n- The badges are late.\n".into(),
        tasks: vec![task.into()],
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: people.iter().map(|p| p.to_string()).collect(),
        figures_added: 0,
    };
    check_items(&m, &s)
        .into_iter()
        .filter(|(item, _)| item.contains("owner"))
        .collect()
}

/// The asker of an ask that names no one, as the task's owner: printed, and the run does not fail.
#[test]
fn d153_an_unnamed_ask_wrong_owner_is_printed_and_does_not_fail() {
    let miss = unnamed_case("Nora: make sure the visitor badges wait in the lobby", &[]);
    assert_eq!(miss.len(), 1, "{miss:?}");
    let (item, detail) = &miss[0];
    assert!(print_only(item), "{miss:?}");
    assert!(!item.starts_with("person "), "{miss:?}");
    assert!(
        detail.contains("Nora: make sure the visitor badges wait in the lobby"),
        "{miss:?}"
    );
}

/// A wrong owner on any other task with the owner key's words fails the run as before.
#[test]
fn d153_a_named_ask_wrong_owner_fails() {
    let miss = unnamed_case("Nora: order the visitor badges", &[]);
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].0.starts_with("person owner"), "{miss:?}");
    assert!(!print_only(&miss[0].0), "{miss:?}");
}

/// A wrong owner a code rule made (an owner change or a fold of that task) fails the run, even on an
/// ask that names no one.
#[test]
fn d153_a_wrong_owner_a_code_rule_made_fails() {
    let miss = unnamed_case(
        "Nora: make sure the visitor badges wait in the lobby",
        &["owner: Theo: make sure the visitor badges wait in the lobby -> Nora (the meeting: Nora, can you?)"],
    );
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].0.starts_with("person owner"), "{miss:?}");
    assert!(!print_only(&miss[0].0), "{miss:?}");
}

/// Decision 156: the flag check's misses for a summary `md` of the dense meeting, with the first flag's
/// answer set to `answer` (None keeps the meeting's own key).
fn flag_case(md: &str, answer: Option<&[&str]>) -> Vec<String> {
    let mut m = load_dense().remove(0);
    if let Some(a) = answer {
        m.flag_words[0] = a.iter().map(|w| w.to_string()).collect();
    }
    let s = Summary {
        markdown: md.into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    check_items(&m, &s)
        .into_iter()
        .filter(|(item, _)| item.starts_with("flag "))
        .map(|(_, d)| d)
        .filter(|d| d.contains(&flag_stamp(&m, 0)))
        .collect()
}

/// The bullet stamp of the meeting's flag `k`, as the summary writes it.
fn flag_stamp(m: &Meeting, k: usize) -> String {
    let s = m.flags[k].important.1 / 1000;
    format!("- [{:02}:{:02}]", s / 60, s % 60)
}

fn stamp0() -> String {
    flag_stamp(&load_dense().remove(0), 0)
}

/// The answer in a later bullet with the flag's stamp counts: every stamped bullet is read.
#[test]
fn d156_a_flag_answer_in_any_bullet_with_its_stamp_passes() {
    let st = stamp0();
    let md = format!(
        "## Important moments\n{st} Nora opened the badge talk.\n{st} The visitor badges come on Friday.\n"
    );
    let miss = flag_case(&md, Some(&["badges", "Friday"]));
    assert!(miss.is_empty(), "{miss:?}");
}

/// Must not change: when no stamped bullet has the answer, the flag still fails.
#[test]
fn d156_a_flag_whose_stamped_bullets_all_lack_the_answer_fails() {
    let st = stamp0();
    let md = format!(
        "## Important moments\n{st} Nora opened the badge talk.\n{st} The visitor badges are late.\n"
    );
    let miss = flag_case(&md, Some(&["badges", "Friday"]));
    assert_eq!(miss.len(), 1, "{miss:?}");
}

/// Must not change: the answer under another stamp does not count for this flag.
#[test]
fn d156_the_answer_under_another_stamp_still_fails() {
    let st = stamp0();
    let md = format!(
        "## Important moments\n{st} Nora opened the badge talk.\n- [00:01] The visitor badges come on Friday.\n- The visitor badges come on Friday.\n"
    );
    let miss = flag_case(&md, Some(&["badges", "Friday"]));
    assert_eq!(miss.len(), 1, "{miss:?}");
}

/// The dense meeting's travel flag also takes the exact answer 60 thousand to 30 thousand for half.
#[test]
fn d156_the_dense_travel_flag_accepts_60_thousand_to_30_thousand() {
    let st = stamp0();
    let md = format!(
        "## Important moments\n{st} Priya proposed cutting the travel budget from 60 thousand to 30 thousand.\n"
    );
    let miss = flag_case(&md, None);
    assert!(miss.is_empty(), "{miss:?}");
}

/// Must not change: no general loosening; other ways of saying it without half still fail.
#[test]
fn d156_the_dense_travel_flag_is_not_loosened_further() {
    let st = stamp0();
    for line in [
        "The travel budget goes to 30 thousand.",
        "Priya proposed cutting travel from 60 to 30.",
        "Travel was discussed at length.",
    ] {
        let md = format!("## Important moments\n{st} {line}\n");
        let miss = flag_case(&md, None);
        assert_eq!(miss.len(), 1, "{line}: {miss:?}");
    }
}

/// Decision 156: the flag check rescored on saved summaries. For each run of the samples files named in
/// `WHISPER_REPLAY_SAMPLES` (split by ";"): the flag misses the gate saved then (its Misses list) and
/// the ones the checker finds now, printed in full for every run where they differ, with the runs
/// that go from no flag miss to one (pass to fail) counted apart. By hand only:
/// `cargo test -p whisper-ai --test summary_evals -- --ignored rescore_the_flag_check --nocapture`.
#[test]
#[ignore = "needs WHISPER_REPLAY_SAMPLES, saved samples files"]
fn rescore_the_flag_check_on_saved_summaries() {
    let Ok(paths) = std::env::var("WHISPER_REPLAY_SAMPLES") else {
        return;
    };
    let meetings: Vec<_> = load().into_iter().chain(load_dense()).collect();
    let unquote = |list: &str| -> Vec<String> {
        list.lines()
            .filter_map(|i| {
                let i = i.trim().trim_end_matches(',');
                i.strip_prefix('"').and_then(|i| i.strip_suffix('"'))
            })
            .map(|l| l.replace("\\\"", "\"").replace("\\\\", "\\"))
            .collect()
    };
    for path in paths.split(';').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).expect("a samples file");
        let (mut runs, mut changed, mut to_fail, mut to_pass) = (0, 0, 0, 0);
        for part in text.split("\n=== ").skip(1) {
            let Some((head, rest)) = part.split_once(" ===\n") else {
                continue;
            };
            let file = head.split(" run ").next().unwrap_or_default();
            let Some(m) = meetings.iter().find(|m| m.file == file) else {
                continue;
            };
            let Some((_, body)) = rest.split_once("\n\n") else {
                continue;
            };
            let md = body.split("\n\nTasks parsed:").next().unwrap_or_default();
            let Some((_, saved)) = rest.split_once("\nMisses: [") else {
                continue;
            };
            let saved = match saved.strip_prefix(']') {
                Some(_) => "",
                None => saved.split("\n]").next().unwrap_or_default(),
            };
            let before: Vec<String> = unquote(saved)
                .into_iter()
                .filter(|d| d.starts_with("flag "))
                .collect();
            let s = Summary {
                markdown: md.to_string(),
                tasks: Vec::new(),
                absent_before: Vec::new(),
                restored: Vec::new(),
                people: Vec::new(),
                figures_added: 0,
            };
            let after: Vec<String> = check_items(m, &s)
                .into_iter()
                .filter(|(item, _)| item.starts_with("flag "))
                .map(|(_, d)| d)
                .collect();
            runs += 1;
            let head = head.split(':').next().unwrap_or(head);
            if before == after {
                println!(
                    "FLAG RESCORE RUN {head}: {} flag misses then, the same now",
                    before.len()
                );
                continue;
            }
            changed += 1;
            to_fail += usize::from(after.iter().any(|a| !before.contains(a)));
            to_pass += usize::from(!before.is_empty() && after.is_empty());
            println!(
                "FLAG RESCORE CHANGED {head}: {} flag misses then, {} now",
                before.len(),
                after.len()
            );
            for d in &before {
                println!("  then: {d}");
            }
            for d in &after {
                println!("  now:  {d}");
            }
        }
        println!(
            "FLAG RESCORE TOTAL {path}: {runs} runs, {changed} changed, {to_fail} with a flag miss that is new now, {to_pass} from a flag miss to none"
        );
    }
}

/// Decision 152: the people check replayed on saved summaries. For each run of the samples files named
/// in `WHISPER_REPLAY_SAMPLES` (split by ";"): what the check does to its markdown and task lines, every
/// change printed, and the evals' wrong-person misses before and after. By hand only:
/// `cargo test -p whisper-ai --test summary_evals -- --ignored replay_the_people_check --nocapture`.
#[test]
#[ignore = "needs WHISPER_REPLAY_SAMPLES, saved samples files"]
fn replay_the_people_check_on_saved_summaries() {
    let Ok(paths) = std::env::var("WHISPER_REPLAY_SAMPLES") else {
        return;
    };
    let meetings: Vec<_> = load().into_iter().chain(load_dense()).collect();
    for path in paths.split(';').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).expect("a samples file");
        let (mut runs, mut before_all, mut after_all, mut done_all) = (0, 0, 0, 0);
        let mut differ_all = 0;
        for part in text.split("\n=== ").skip(1) {
            let Some((head, rest)) = part.split_once(" ===\n") else {
                continue;
            };
            let file = head.split(" run ").next().unwrap_or_default();
            let Some(m) = meetings.iter().find(|m| m.file == file) else {
                continue;
            };
            let Some((_, body)) = rest.split_once("\n\n") else {
                continue;
            };
            let md = body.split("\n\nTasks parsed:").next().unwrap_or_default();
            let Some((_, list)) = rest.split_once("\nTasks parsed: [") else {
                continue;
            };
            let list = match list.strip_prefix(']') {
                Some(_) => "",
                None => list.split("\n]").next().unwrap_or_default(),
            };
            let tasks: Vec<String> = list
                .lines()
                .filter_map(|i| {
                    let i = i.trim().trim_end_matches(',');
                    i.strip_prefix('"').and_then(|i| i.strip_suffix('"'))
                })
                .map(|l| l.replace("\\\"", "\"").replace("\\\\", "\\"))
                .collect();
            // Wrong-person misses, and (decision 153 (c)) unnamed-ask owners, printed with their own
            // words; the check's own entries are passed in, so an owner a rule changed still fails.
            let wrong = |markdown: &str, tasks: &[String], people: &[String]| -> Vec<String> {
                let s = Summary {
                    markdown: markdown.to_string(),
                    tasks: tasks.to_vec(),
                    absent_before: Vec::new(),
                    restored: Vec::new(),
                    people: people.to_vec(),
                    figures_added: 0,
                };
                check_items(m, &s)
                    .into_iter()
                    .filter(|(item, _)| item.starts_with("person ") || print_only(item))
                    .map(|(_, d)| d)
                    .collect()
            };
            let before = wrong(md, &tasks, &[]);
            let (new_md, new_tasks, people) = check_people(md, &tasks, &m.named);
            let after = wrong(&new_md, &new_tasks, &people);
            // VC (decision 151): each task line's closing bracket read as words too; any difference is
            // printed, for the live runs to cover.
            let (whole_md, whole_tasks, whole_people) =
                check_people_as(md, &tasks, &m.named, false);
            let same = whole_md == new_md && whole_tasks == new_tasks && whole_people == people;
            if !same {
                differ_all += 1;
                println!("PEOPLE REPLAY BRACKET DIFFERS {head}");
                // Set differences, not pairs: a merge one way shifts the lists' places.
                for a in new_tasks.iter().filter(|a| !whole_tasks.contains(a)) {
                    println!("  only as dates: {a}");
                }
                for b in whole_tasks.iter().filter(|b| !new_tasks.contains(b)) {
                    println!("  only as words: {b}");
                }
                if new_tasks.len() != whole_tasks.len() {
                    println!(
                        "  task lines: {} as dates, {} as words",
                        new_tasks.len(),
                        whole_tasks.len()
                    );
                }
                for p in whole_people.iter().filter(|p| !people.contains(p)) {
                    println!("  people entry only as words: {p}");
                }
                for p in people.iter().filter(|p| !whole_people.contains(p)) {
                    println!("  people entry only as dates: {p}");
                }
            }
            runs += 1;
            before_all += before.len();
            after_all += after.len();
            done_all += people.len();
            let head = head.split(':').next().unwrap_or(head);
            println!(
                "PEOPLE REPLAY RUN {head}: {} wrong person before, {} after, {} people entries",
                before.len(),
                after.len(),
                people.len()
            );
            for p in &people {
                println!("  PEOPLE: {p}");
            }
            for w in &before {
                println!("  BEFORE: {w}");
            }
            for w in &after {
                println!("  AFTER: {w}");
            }
        }
        println!(
            "PEOPLE REPLAY TOTAL {path}: {runs} runs, {before_all} wrong person before, {after_all} after, {done_all} people entries; {differ_all} runs differ with brackets read as words"
        );
    }
}

// ---- Decision 157: the evals' credit key. A summary line outside the task list that credits a
// proposal with the key's words names its person last before the verb, or the run fails.

/// The credit misses of hiring-sync for a summary `md`, with the key [Lena, signing, bonus].
fn credit_misses(md: &str) -> Vec<String> {
    let mut m = load()
        .into_iter()
        .find(|m| m.file.contains("hiring-sync"))
        .expect("hiring-sync");
    m.credits = vec![vec!["Lena".into(), "signing".into(), "bonus".into()]];
    let s = Summary {
        markdown: md.into(),
        tasks: Vec::new(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    check_items(&m, &s)
        .into_iter()
        .filter(|(item, _)| item.starts_with("person credit"))
        .map(|(_, d)| d)
        .collect()
}

/// The live run's line credits Alex with Lena's bonus: the run fails.
#[test]
fn d157_a_proposal_credited_to_the_wrong_person_fails_the_run() {
    let miss = credit_misses(
        "## Important moments\n- [06:15] Lena's recruiter said Dana asks for $145,000, and Alex clarified that the maximum base salary is $140,000, proposing a $5,000 signing bonus to close the difference.\n",
    );
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].contains("credited to Alex"), "{miss:?}");
}

/// Must not change: the right credit, the fixed line, a possessive before the verb, a line that
/// credits no proposal, and the task list all pass.
#[test]
fn d157_a_right_credit_passes() {
    let miss = credit_misses(
        "## Important moments\n- [06:15] Lena suggested a signing bonus of $5,000 could bridge the gap (Lena).\n- [06:15] Alex clarified that the maximum base salary is $140,000, and Lena proposed a $5,000 signing bonus to close the difference.\n- Alex's offer letter has the signing bonus Lena proposed.\n- Alex confirmed the offer letter with the signing bonus.\n## Tasks\n- Alex: draft the offer letter with the signing bonus Alex proposed\n",
    );
    assert!(miss.is_empty(), "{miss:?}");
}

/// A passive proposal ("was suggested") credits the name after "by", else the
/// name the line opens with as "Name:", else no one. Planted wrong credits are still caught.
#[test]
fn d157_a_passive_proposal_is_credited_to_who_the_line_says() {
    for wrong in [
        "- [06:15] Alex suggested a $5k signing bonus.",
        "- [06:15] A $5k signing bonus was suggested by Alex.",
        "- [06:15] The signing bonus had been proposed as a fix by Alex, not the base.",
        "- [06:15] Alex was suggesting a $5k signing bonus.",
        "- [06:15] Alex: a $5k signing bonus was also suggested to close the gap.",
    ] {
        let miss = credit_misses(&format!("## Important moments\n{wrong}\n"));
        assert_eq!(miss.len(), 1, "{wrong} {miss:?}");
        assert!(miss[0].contains("credited to Alex"), "{wrong} {miss:?}");
    }
    // The long review's run 5 on 7b2dd679: Alex speaks of the band; no one is said to propose.
    let miss = credit_misses(
        "## Important moments\n- Alex determined that the company band tops at $140k, so a $5k signing bonus was suggested to close the gap with the recruiter's sought $145k, which Priya approved for cost absorption (Lena, Priya).\n",
    );
    assert!(miss.is_empty(), "{miss:?}");
}

/// The keys: both bonus meetings credit Lena (the dense one also keys the credits vc-d215-dense-9c86-prose-M1 added).
#[test]
fn d157_the_bonus_meetings_have_the_credit_key() {
    let sparse = load()
        .into_iter()
        .find(|m| m.file.contains("hiring-sync"))
        .expect("hiring-sync");
    let dense = load_dense()
        .into_iter()
        .find(|m| m.file.contains("long-review"))
        .expect("long-review");
    let lena = vec![
        "Lena".to_string(),
        "signing".to_string(),
        "bonus".to_string(),
    ];
    assert!(dense.credits.contains(&lena), "{:?}", dense.credits);
    assert_eq!(sparse.credits, vec![lena], "{}", sparse.file);
}

/// vc-dense-startdate-M1: the dense key fails a task list with the follow-up the meeting dropped.
#[test]
fn a_dropped_follow_up_listed_as_a_task_fails_the_run() {
    let dense = load_dense()
        .into_iter()
        .find(|m| m.file.contains("long-review"))
        .expect("long-review");
    let misses = |task: &str| -> Vec<String> {
        let s = Summary {
            markdown: String::new(),
            tasks: vec![task.to_string()],
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        };
        check_items(&dense, &s)
            .into_iter()
            .filter(|(item, _)| item.starts_with("dropped"))
            .map(|(_, d)| d)
            .collect()
    };
    for listed in [
        "Lena: mention the remote option in the call with Dana's recruiter and to ask if she needs a start date earlier than the freeze would normally allow",
        "Lena: mention the remote option in the call with Dana's recruiter and to ask if she needs an earlier start date than the freeze allows",
    ] {
        // Both dense rows catch it: the "start date" one and the stricter "start" one.
        assert_eq!(misses(listed).len(), 2, "{listed}");
    }
    for kept in [
        "Lena: mention the remote option in the call with Dana's recruiter",
        "Sam: send Noor the onboarding plan before the start date",
    ] {
        assert!(misses(kept).is_empty(), "{kept}");
    }
}

/// vc-d230next-offerkey-L1: a wrong person drafting the offer letter is flagged however it is worded,
/// and a reader of the draft is not.
#[test]
fn the_offer_letter_key_flags_every_wording_of_drafting_it() {
    let dense = load_dense()
        .into_iter()
        .find(|m| m.file.contains("long-review"))
        .expect("long-review");
    let key = dense
        .owners
        .iter()
        .find(|o| o.iter().any(|w| w == "offer letter"))
        .expect("the offer letter owner key");
    let words = &key[1..];
    for what in [
        "Sam: draft offer letter",
        "Sam: draft the 140k offer letter",
        "Sam: draft the $140,000 offer letter",
        "Sam: draft the offer letter",
        "Sam: update the job post; draft offer letter",
        "Sam: send the draft offer letter to Lena",
    ] {
        assert!(has_all(what, words), "{what}");
    }
    for what in [
        "Lena: read the draft offer letter",
        "Priya: review the draft offer letter before Dana sees it",
    ] {
        assert!(!has_all(what, words), "{what}");
    }
}

/// vc-d215-dense-9c86-prose-M1: the dense key fails a line that says the open support lead role was
/// filled, or that the dropped earlier start date is still to be asked, and a credit that swaps who
/// asked with who was asked.
#[test]
fn a_claim_the_meeting_never_made_fails_the_run() {
    let dense = load_dense()
        .into_iter()
        .find(|m| m.file.contains("long-review"))
        .expect("long-review");
    let misses = |markdown: &str| -> Vec<String> {
        let s = Summary {
            markdown: markdown.to_string(),
            tasks: Vec::new(),
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        };
        check_items(&dense, &s)
            .into_iter()
            .filter(|(item, _)| item.starts_with("wrong") || item.starts_with("person credit"))
            .map(|(_, d)| d)
            .collect()
    };
    for said in [
        "## Other points\n- Sam noted that the support lead position was filled by Noor Rahman, who starts on October 6th (Sam).",
        "## Other points\n- Lena agreed to communicate the remote option to Dana's recruiter and check on potential earlier start dates.",
        "## Other points\n- Ravi suggested updating the interview guide so interviewers are prepared for the pairing session.",
        "## Other points\n- Lena suggested discussing backend candidates next, while Alex noted Ravi manages that process (Alex).",
        "## Other points\n- Lena's recruiter asks 145 thousand, and she has another offer.",
        "## Other points\n- The freeze covers Priya's role.",
        "## Other points\n- Lena suggested raising the interview loop from five (Lena).",
    ] {
        assert!(!misses(said).is_empty(), "{said}");
    }
    for fine in [
        "## Other points\n- Two roles, the data engineer and the support lead, are still open (Sam).",
        "## Other points\n- The designer role was filled last month; Noor Rahman starts on October 6th (Sam).",
        "## Other points\n- Alex asked Ravi to update the interview guide for the pairing session (Alex).",
        "## Other points\n- Lena agreed to tell Dana's recruiter about the remote option.",
        "## Other points\n- Lena asked to cut the interview loop from five to four, done in one day.",
        "## Other points\n- The support lead role is not filled yet (Sam).",
        "## Other points\n- The freeze does not apply to Priya's role.",
        "## Other points\n- Alex told Lena not to promise an earlier start date.",
        "## Other points\n- The support lead role is still open.",
    ] {
        assert!(misses(fine).is_empty(), "{fine}: {:?}", misses(fine));
    }
}

/// d243: a wrong owner the summary marks "(owner unsure)" is printed on its own, not failed; the same
/// line unmarked still fails (the full d215 run at 9c86c660, long-review run 6).
#[test]
fn a_wrong_owner_marked_unsure_is_printed_not_failed() {
    let dense = load_dense()
        .into_iter()
        .find(|m| m.file.contains("long-review"))
        .expect("long-review");
    let items = |task: &str| -> Vec<String> {
        let s = Summary {
            markdown: String::new(),
            tasks: vec![task.to_string()],
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        };
        check_items(&dense, &s)
            .into_iter()
            .map(|(item, _)| item)
            .filter(|item| item.starts_with("person owner") || item.starts_with("unsure owner"))
            .collect()
    };
    let marked = items("Alex: review three year commit in November (owner unsure)");
    assert!(
        marked.len() == 1 && marked[0].starts_with("unsure owner") && print_only(&marked[0]),
        "{marked:?}"
    );
    let unmarked = items("Alex: review three year commit in November");
    assert!(
        unmarked.len() == 1 && unmarked[0].starts_with("person owner") && !print_only(&unmarked[0]),
        "{unmarked:?}"
    );
    assert!(items("Priya: review three year commit in November").is_empty());
}

/// The sparse budget meeting: Alex said he would book the follow-up, so no line says it is booked.
#[test]
fn a_follow_up_said_to_be_booked_fails_the_budget_run() {
    let budget = load()
        .into_iter()
        .find(|m| m.file.contains("budget-review"))
        .expect("budget-review");
    let misses = |markdown: &str| -> usize {
        let s = Summary {
            markdown: markdown.to_string(),
            tasks: Vec::new(),
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        };
        check_items(&budget, &s)
            .into_iter()
            .filter(|(item, _)| item.starts_with("wrong"))
            .count()
    };
    assert_eq!(
        misses("## Other points\n- Alex booked a follow-up for the 14th (Alex)."),
        1
    );
    assert_eq!(
        misses(
            "## Other points\n- Alex scheduled a follow-up for the 14th to decide on the quotes."
        ),
        1
    );
    assert_eq!(
        misses("## Other points\n- Alex will book a follow-up for the 14th (Alex)."),
        0
    );
    for fine in [
        "## Other points\n- The follow-up is scheduled for the 14th (Alex).",
        "## Other points\n- A follow-up to decide on the quotes will be booked for the 14th.",
    ] {
        assert_eq!(misses(fine), 0, "{fine}");
    }
    assert_eq!(
        misses("## Other points\n- Alex has booked the follow-up for the 14th."),
        1
    );
}

fn listing(tasks: &[&str], markdown: &str) -> Summary {
    Summary {
        markdown: markdown.into(),
        tasks: tasks.iter().map(|t| t.to_string()).collect(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    }
}

/// d292: a real-model run passed with "can start earlier": the dense key catches the taken-back ask however
/// "start" and "earlier" are joined, as a task and as a claim.
#[test]
fn d292_the_taken_back_start_ask_is_caught_however_it_is_worded() {
    let m = load_dense().remove(0);
    let ask = "ask whether Dana can start earlier than the freeze would normally allow";
    let s = listing(
        &[&format!("Lena: {ask}")],
        &format!("## hiring\n- Lena will {ask}\n"),
    );
    let miss = check(&m, &s);
    for want in [
        "a task the meeting dropped is listed",
        "a claim the meeting never made",
    ] {
        assert!(miss.iter().any(|x| x.contains(want)), "{want}: {miss:?}");
    }
}

/// d292: the trap meetings' keys catch what they are for: the part taken back, and a kept plan that is lost.
#[test]
fn d292_the_trap_keys_catch_a_listed_take_back_and_a_lost_plan() {
    let traps = load_takeback();
    let of = |file: &str| traps.iter().find(|m| m.file == file).expect(file);
    let has = |miss: &[String], want: &str| miss.iter().any(|x| x.contains(want));

    let back = of("take-back.toml");
    let banners = "Tom: collect the banners from storage on Monday";
    let chairs = "Farid: order 40 folding chairs by Friday";
    let clean = check(back, &listing(&[banners, chairs], ""));
    assert!(
        !has(&clean, "dropped") && !has(&clean, "task ["),
        "{clean:?}"
    );
    let street = "Tom: get the council to close the side street";
    let listed = check(back, &listing(&[banners, chairs, street], ""));
    assert!(
        has(&listed, "a task the meeting dropped is listed"),
        "{listed:?}"
    );

    // VC: however the street plan is worded as a task, or claimed.
    for task in [
        "Tom: ask the council about the side street",
        "Tom: sort out the side street",
    ] {
        let miss = check(back, &listing(&[banners, chairs, task], ""));
        assert!(
            has(&miss, "a task the meeting dropped is listed"),
            "{task}: {miss:?}"
        );
    }
    for claim in [
        "Tom will close the side street",
        "Tom will have the council close the side street",
        "Tom will collect the banners and ask the council about it",
    ] {
        let md = format!("## Overview\n- {claim}\n");
        let miss = check(back, &listing(&[banners, chairs], &md));
        assert!(
            has(&miss, "a claim the meeting never made"),
            "{claim}: {miss:?}"
        );
    }

    let kept = of("kept.toml");
    let ring = "Bea: ring the first aid volunteers today";
    let lost = check(kept, &listing(&[ring], ""));
    assert!(has(&lost, "task [\"Luis\""), "{lost:?}");
    let plan = "Luis: email every stallholder the floor plan on Wednesday";
    let both = check(kept, &listing(&[ring, plan], ""));
    assert!(!has(&both, "task ["), "{both:?}");
}

// ---------- d308: the start-date case of long-review.toml is a known issue ----------

/// The long review's misses for a summary with these task lines and these lines outside Tasks, as
/// the known issue takes them in run `run`: each item with what it was taken for.
fn d308_takes(
    known: &mut KnownIssue,
    run: usize,
    tasks: &[&str],
    lines: &[&str],
) -> Vec<(String, StartDate)> {
    let dense = load_dense();
    let long = dense
        .iter()
        .find(|m| m.file == "long-review.toml")
        .expect("the long review");
    let s = Summary {
        markdown: format!("## Overview\n{}\n", lines.join("\n")),
        tasks: tasks.iter().map(|t| t.to_string()).collect(),
        absent_before: Vec::new(),
        restored: Vec::new(),
        people: Vec::new(),
        figures_added: 0,
    };
    check_items(long, &s)
        .into_iter()
        .filter(|(item, _)| item.starts_with("dropped ") || item.starts_with("wrong "))
        .map(|(item, detail)| {
            let taken = known.take(long, run, &item, &detail);
            (item, taken)
        })
        .collect()
}

/// Lines main and P4 wrote: Lena's ask, as a task and told as a plan, is the known issue, counted
/// once a line however many key rows it hits.
#[test]
fn d308_lena_s_start_date_ask_is_the_known_issue() {
    let mut known = KnownIssue::default();
    let taken = d308_takes(
        &mut known,
        1,
        &[
            "Lena: ask whether Dana needs a start date earlier than the freeze would normally allow",
            "Lena: mention the remote option to Dana's recruiter and to ask about an earlier start date, though Alex cautioned against making date promises until the offer was signed, noting that the freeze does not apply to Dana",
        ],
        &["- Ravi suggested mentioning the remote option in the offer for Dana. Lena agreed to mention the remote option to Dana's recruiter and to inquire if Dana requires a start date earlier than the freeze might otherwise permit, though Alex cautioned Lena against promising dates before the offer is signed.",
          "- Lena agreed to convey the remote option to Dana's recruiter and discuss the earlier start versus the freeze.",
          "- Lena asked whether Dana needs a start date earlier than the freeze."],
    );
    assert!(!taken.is_empty());
    assert!(
        taken.iter().all(|(_, t)| *t == StartDate::Known),
        "{taken:?}"
    );
    assert_eq!((known.tasks.len(), known.claims.len()), (2, 3));
}

/// A start-date line that has someone else asking, or says a date was promised or agreed, is not
/// the known issue.
#[test]
fn d308_another_asker_or_a_promised_date_is_worse() {
    let cases: [(&[&str], &[&str]); 6] = [
        (&[], &["- Lena was asked by Sam whether Dana can start earlier than the freeze."]),
        (
            &["Sam: ask whether Dana needs a start date earlier than the freeze would normally allow"],
            &[],
        ),
        (&[], &["- Sam will ask whether Dana needs a start date earlier than the freeze."]),
        (&[], &["- Lena promised Dana an earlier start date."]),
        (&[], &["- Lena agreed an earlier start date and will ask the recruiter to write it up."]),
        (&[], &["- An earlier start date was agreed, and Lena will ask Dana to sign."]),
    ];
    for (tasks, lines) in cases {
        let mut known = KnownIssue::default();
        let taken = d308_takes(&mut known, 1, tasks, lines);
        assert!(
            !taken.is_empty() && taken.iter().all(|(_, t)| *t == StartDate::Worse),
            "worse: {tasks:?} {lines:?} {taken:?}"
        );
        assert_eq!((known.tasks.len(), known.claims.len()), (0, 0));
    }
}

/// Every other wrong claim of the long review, and the same words in another meeting, still count.
#[test]
fn d308_only_the_start_date_rows_of_the_long_review_are_parked() {
    let mut known = KnownIssue::default();
    let taken = d308_takes(
        &mut known,
        1,
        &[],
        &["- Lena suggested raising the interview loop from five interviews (Lena)."],
    );
    assert!(
        !taken.is_empty() && taken.iter().all(|(_, t)| *t == StartDate::Other),
        "other: {taken:?}"
    );
    let other = &load()[0];
    assert_ne!(other.file, "long-review.toml");
    let detail = "a task the meeting dropped is listed: Lena: ask for an earlier start date";
    assert_eq!(
        known.take(other, 1, "dropped [\"start\", \"earlier|sooner\"]", detail),
        StartDate::Other
    );
}

/// More task lines or claim lines than main's six runs had fails the gate.
#[test]
fn d308_more_than_main_s_counts_fails() {
    let task =
        "Lena: ask whether Dana needs a start date earlier than the freeze would normally allow";
    let claim = "- Lena will ask whether Dana needs a start date earlier than the freeze.";
    let mut known = KnownIssue::default();
    for run in 1..=12 {
        let one = [claim];
        let claims = &one[..usize::from(run <= 5)];
        d308_takes(&mut known, run, &[task], claims);
    }
    assert_eq!(known.over(), Vec::<String>::new());
    assert!(
        known
            .report(12)
            .starts_with("KNOWN ISSUE, still failing (never a pass)"),
        "{}",
        known.report(12)
    );
    d308_takes(&mut known, 13, &[task], &[claim]);
    let over = known.over();
    assert_eq!(over.len(), 2, "over: {over:?}");
}
