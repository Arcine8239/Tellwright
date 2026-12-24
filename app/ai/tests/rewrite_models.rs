//! D1-REWRITE model suite: draft speed through the app's own path (recorded launch setting, the
//! queue with prefix reuse, rewrite::draft), against the user's targets: first words within 1.5 s,
//! a short message within 3 s, a paragraph within 8 s (medians of 5). Decision 29. Run with
//! `--features model-tests` under locks/model.
#![cfg(feature = "model-tests")]

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    ChildHandle, JobHandle, Llm, Priority, Prompt, Queue, Recorded, Sampling, Server, Spawner,
};
use whisper_ai::models::models_dir;
use whisper_ai::rewrite::{build_prompts, check_meaning, draft, Kind, RewriteInput};

const RUNS: usize = 5;

struct Plain;
struct PlainChild(Child);

impl ChildHandle for PlainChild {
    fn pid(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) -> anyhow::Result<()> {
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
}

impl Spawner for Plain {
    fn spawn(&self, mut cmd: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        Ok(Box::new(PlainChild(cmd.spawn()?)))
    }
}

fn input(mode: &str, kind: Kind, dictation: &str) -> RewriteInput {
    RewriteInput {
        mode: mode.into(),
        rules: String::new(),
        comments: vec![],
        context: None,
        dictation: dictation.into(),
        kind,
    }
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Times `RUNS` drafts the way the app makes them: prefill the prefix while the user speaks, then
/// draft at Enter. Returns (median first words, median total) in seconds.
fn time(q: &Queue, i: &RewriteInput) -> (f32, f32) {
    let mut firsts = Vec::new();
    let mut totals = Vec::new();
    for run in 1..=RUNS {
        q.prefill(&build_prompts(i)[0].prefix);
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        let mut first = None;
        let out = draft(q, i, &AtomicBool::new(false), &mut |_| {
            first.get_or_insert_with(|| start.elapsed());
        })
        .expect("a draft");
        let total = start.elapsed();
        let first = first.unwrap_or(total);
        println!(
            "{} run {run}: first {:.2} s, total {:.2} s, missing {:?}: {out:?}",
            i.mode,
            first.as_secs_f32(),
            total.as_secs_f32(),
            check_meaning(&i.dictation, &out)
        );
        firsts.push(first.as_secs_f32());
        totals.push(total.as_secs_f32());
    }
    (median(firsts), median(totals))
}

#[test]
fn draft_speed_meets_the_targets() {
    let r = Recorded::load().unwrap();
    let load = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain).expect("llama-server starts");
    while !server.ready() {
        assert!(
            load.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    println!(
        "llama-server ready after {:.1} s (recorded setting: {r:?})",
        load.elapsed().as_secs_f32()
    );
    let q = Queue::from_recorded(server.url(), &r);

    let short = input(
        "chill message",
        Kind::Mode,
        "um hey Sam so I can't make it tonight uh but I'm free on Friday after six if you are",
    );
    let paragraph = input(
        "email",
        Kind::Mode,
        "hi Ms Kim um I wanted to let you know that I won't be able to submit the lab report \
         by Thursday because uh the spectrometer in room 204 was down all week you know the one we \
         share with the other section so I'm asking if I could have until Monday the 9th instead \
         I've already finished the analysis for the first three samples and I can send those today \
         if that helps and I'll make sure the rest is done by Sunday night thanks so much",
    );
    let (short_first, short_total) = time(&q, &short);
    let (para_first, para_total) = time(&q, &paragraph);
    println!(
        "MEDIANS: short first {short_first:.2} s total {short_total:.2} s; \
         paragraph first {para_first:.2} s total {para_total:.2} s"
    );
    assert!(
        short_first <= 1.5 && para_first <= 1.5,
        "first words over 1.5 s"
    );
    assert!(short_total <= 3.0, "short message over 3 s");
    assert!(para_total <= 8.0, "paragraph over 8 s");
}

/// Counts the model requests a draft makes (the light edit is one; the aside pass's request is the second).
struct Counting<'a> {
    q: &'a Queue,
    requests: AtomicUsize,
}

impl Llm for Counting<'_> {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        self.requests.fetch_add(1, Ordering::SeqCst);
        self.q.submit(prompt, prio)
    }
    fn prefill(&self, prefix: &str) {
        self.q.prefill(prefix)
    }
    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        self.requests.fetch_add(1, Ordering::SeqCst);
        self.q.submit_sampled(prompt, prio, sampling)
    }
}

/// d263: the light edit's wall time (basic mode, the app's own path), six rows: a short line and a paragraph,
/// each (1) with no cue, (2) with only an ordinary-speech opener as the cue ("Let me see ...": the second
/// request is made and nothing is cut), (3) with a real aside the pass cuts ("anyway,", which the light edit
/// keeps). Medians of `RUNS`, seconds, and how many runs made the second request (counted at the queue,
/// so a cue the light edit dropped itself shows as no second request); the budgets are the user's
/// dictation targets, 1.5 s for a short line and 4 s for a paragraph.
#[test]
fn light_edit_latency_with_and_without_an_aside_cue() {
    let r = Recorded::load().unwrap();
    let load = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain).expect("llama-server starts");
    while !server.ready() {
        assert!(
            load.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let q = Queue::from_recorded(server.url(), &r);
    let timed = |label: &str, text: &str, want_second: bool| -> f32 {
        let i = input("basic", Kind::Basic, text);
        let mut totals = Vec::new();
        let mut second = 0;
        for run in 1..=RUNS {
            q.prefill(&build_prompts(&i)[0].prefix);
            std::thread::sleep(Duration::from_millis(300));
            let counting = Counting {
                q: &q,
                requests: AtomicUsize::new(0),
            };
            let start = Instant::now();
            let out = draft(&counting, &i, &AtomicBool::new(false), &mut |_| {}).expect("a draft");
            let total = start.elapsed().as_secs_f32();
            let requests = counting.requests.load(Ordering::SeqCst);
            second += usize::from(requests >= 2);
            println!("{label} run {run}: total {total:.2} s, {requests} request(s): {out:?}");
            totals.push(total);
        }
        let m = median(totals);
        println!("MEDIAN {label}: {m:.2} s ({second} of {RUNS} runs made the second request)");
        // The cue is decided on the light edit's OUTPUT (it may drop a remark itself), so a cue row that did
        // not make the second request in most runs measured a no-cue edit: fail instead of passing.
        if want_second && whisper_ai::rewrite::ASIDE_PASS {
            assert!(
                second >= 3,
                "{label}: only {second} of {RUNS} runs made the second request, the cue latency was not measured"
            );
        } else if !want_second {
            assert_eq!(
                second, 0,
                "{label}: a run made the second request, so it is not a no-cue measurement"
            );
        }
        m
    };
    let short_plain =
        "um hey Sam so I can't make it tonight uh but I'm free on Friday after six if you are";
    let short_opener =
        "um let me see the report and then call Sam about Friday after six if you are free";
    let short_aside = "The kickoff is moved to 2:30, um, I swear these calendar invites are cursed, anyway, the room is still B12.";
    let para_plain = "hi Ms Kim um I wanted to let you know that I won't be able to submit the lab report \
         by Thursday because uh the spectrometer in room 204 was down all week the one we share with \
         the other section so I'm asking if I could have until Monday the 9th instead I've already \
         finished the analysis for the first three samples and I can send those today if that helps";
    // The paragraph rows are the same paragraph with one extra sentence in front (opener) or behind (aside).
    let para_opener = format!("um let me see the report and then call Sam. {para_plain}");
    let para_aside = format!("{para_plain}. {short_aside}");
    let rows = [
        ("short, no cue", short_plain.to_string(), false),
        (
            "short, ordinary opener (let me see)",
            short_opener.to_string(),
            true,
        ),
        ("short, real aside (anyway)", short_aside.to_string(), true),
        ("paragraph, no cue", para_plain.to_string(), false),
        ("paragraph, ordinary opener (let me see)", para_opener, true),
        ("paragraph, real aside (anyway)", para_aside, true),
    ];
    let mut medians = Vec::new();
    for (label, text, second) in &rows {
        medians.push((*label, timed(label, text, *second)));
    }
    println!("LATENCY MEDIANS (s):");
    for (label, m) in &medians {
        println!("  {label}: {m:.2}");
    }
    for (label, m) in &medians {
        let budget = if label.starts_with("short") { 1.5 } else { 4.0 };
        assert!(*m <= budget, "{label}: {m:.2} s is over {budget} s");
    }
}

/// The words of `text`, lower case, punctuation gone (apostrophes kept).
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `passage`'s words stand in `text`, together and in order.
fn holds(text: &str, passage: &str) -> bool {
    let (text, passage) = (words(text), words(passage));
    text.windows(passage.len()).any(|w| w == passage.as_slice())
}

/// The eval fixture `id`: its mode, kind and dictation, read from `evals/dictation`.
fn eval_fixture(id: &str) -> (String, Kind, String) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/dictation");
    for entry in std::fs::read_dir(dir).expect("evals/dictation") {
        let text = std::fs::read_to_string(entry.expect("entry").path()).expect("a fixture file");
        let table: toml::Value = toml::from_str(&text).expect("toml");
        let fixtures = table.get("fixture").and_then(|f| f.as_array());
        for f in fixtures.into_iter().flatten() {
            let field = |k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or_default();
            if field("id") == id {
                let kind = if field("kind") == "mode" {
                    Kind::Mode
                } else {
                    Kind::Basic
                };
                return (field("mode").into(), kind, field("dictation").into());
            }
        }
    }
    panic!("no eval fixture {id}");
}

/// d283 (agent-ai-gatel-aside-content-cuts, check c): the ten passages the pass once cut and VB's six
/// sentences all survive the real model. The light edit is the streamed text; the side-remark pass works
/// on it afterwards. A passage the light edit itself dropped is printed, not charged to the pass.
#[test]
fn d283_the_lost_passages_survive_the_real_model() {
    const FILLER: &str = "The rest of the plan is the same as last week.";
    const LOST: &[(&str, &str)] = &[
        ("aiprompt-03", "I like food and walking"),
        ("aiprompt-08", "how do I stop it"),
        ("basic-02", "The build is broken again"),
        ("basic-05", "fine I guess"),
        ("basic-10", "Reminder for myself"),
        (
            "long-01",
            "getting a group rate with the travel agent this week",
        ),
        ("ramble-01", "Can someone call facilities about it"),
        ("selfcorrect-04", "this week"),
        ("selfcorrect-07", "if that works"),
        ("selfcorrect-12", "I think"),
    ];
    const SENTENCES: &[&str] = &[
        "Hold on to the receipt.",
        "What else is on the agenda?",
        "Let me see the contract before signing.",
        "I keep forgetting to renew the licence.",
        "I swear the key is under the mat.",
        "What a great proposal.",
    ];
    const TRIES: usize = 3;

    let mut cases: Vec<(String, RewriteInput, String)> = LOST
        .iter()
        .map(|(id, passage)| {
            let (mode, kind, dictation) = eval_fixture(id);
            (
                id.to_string(),
                input(&mode, kind, &dictation),
                passage.to_string(),
            )
        })
        .collect();
    for sentence in SENTENCES {
        let dictation = format!("{sentence} {FILLER}");
        let passage = sentence.trim_end_matches(['.', '?']).to_string();
        cases.push((
            passage.clone(),
            input("basic", Kind::Basic, &dictation),
            passage,
        ));
    }

    let r = Recorded::load().unwrap();
    let load = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain).expect("llama-server starts");
    while !server.ready() {
        assert!(
            load.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let q = Queue::from_recorded(server.url(), &r);

    let mut lost_by_the_pass = Vec::new();
    let mut never_checked = Vec::new();
    let (mut seen, mut with_a_cue, mut changed) = (0, 0, 0);
    for (name, i, passage) in &cases {
        let before = seen;
        for run in 1..=TRIES {
            let mut light = String::new();
            let out =
                draft(&q, i, &AtomicBool::new(false), &mut |c| light.push_str(c)).expect("a draft");
            // With no cue the pass makes no request; `changed` shows that it did something.
            with_a_cue += usize::from(whisper_ai::rewrite::has_aside_cue(&light));
            if out != light {
                changed += 1;
                println!("CHANGED {name} run {run}: {light:?} -> {out:?}");
            }
            if !holds(&light, passage) {
                println!(
                    "LIGHT {name} run {run}: the light edit itself has no {passage:?}: {light:?}"
                );
                continue;
            }
            seen += 1;
            if !holds(&out, passage) {
                lost_by_the_pass.push(format!("{name} run {run}: {light:?} -> {out:?}"));
            }
        }
        if seen == before {
            never_checked.push(name.as_str());
        }
    }
    let drafts = cases.len() * TRIES;
    println!(
        "d283: of {drafts} drafts, {seen} held their passage after the light edit, {with_a_cue} had an aside cue, {changed} came back different from the light edit"
    );
    assert!(lost_by_the_pass.is_empty(), "{lost_by_the_pass:#?}");
    // Every case must have been checked at least once. An unseen one is the light edit dropping the
    // passage in every run, not a loss by the pass, but it leaves that passage unproven.
    assert!(
        never_checked.is_empty(),
        "never checked (not a loss by the pass): {never_checked:?}"
    );
    // Too few light edits holding their passage would leave the pass barely tested.
    assert!(
        seen * 4 >= drafts * 3,
        "only {seen} of {drafts} light edits held their passage"
    );
}
