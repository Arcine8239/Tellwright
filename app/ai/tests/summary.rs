//! t7 Task 6 (M2-SUMMARY) unit tests, against a scripted fake `Llm`.

use crossbeam_channel::{bounded, unbounded};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt, Recorded, MAX_REPLY_TOKENS};
use whisper_ai::meeting::asr::{Segment, Track};
use whisper_ai::meeting::names::{NameSource, Named};
use whisper_ai::meeting::summary::*;
use whisper_ai::tokens::estimate;

type Reply = Box<dyn Fn(&Prompt) -> String + Send + Sync>;

/// The meeting id the single-meeting tests pass.
const ID: &str = "meeting-1";

/// A scripted text model. Each call takes the next scripted outcome (`Done` once the script runs
/// out). A `Done` job sends the reply; a `Failed` one sends half of it first, like a stream cut
/// short, so a test can see the half is never used; the rest send nothing, like the queue.
/// It records each request's merge key; summary requests must all be keyed (VB M2). It also
/// records when each request came, so a test can see the waits between resends.
struct Fake {
    calls: Mutex<Vec<(Prompt, Priority)>>,
    /// Each request's reply cap: `None` for a plain `submit_keyed` (LF-M1).
    caps: Mutex<Vec<Option<u32>>>,
    keys: Mutex<Vec<String>>,
    times: Mutex<Vec<Instant>>,
    reply: Reply,
    outcomes: Mutex<VecDeque<Outcome>>,
}

impl Fake {
    fn new(reply: impl Fn(&Prompt) -> String + Send + Sync + 'static) -> Fake {
        Fake {
            calls: Mutex::new(Vec::new()),
            caps: Mutex::new(Vec::new()),
            keys: Mutex::new(Vec::new()),
            times: Mutex::new(Vec::new()),
            reply: Box::new(reply),
            outcomes: Mutex::new(VecDeque::new()),
        }
    }
    /// When each request came, in call order.
    fn times(&self) -> Vec<Instant> {
        self.times.lock().unwrap().clone()
    }
    /// The outcomes of the first calls, in order.
    fn scripted(self, outcomes: Vec<Outcome>) -> Fake {
        *self.outcomes.lock().unwrap() = outcomes.into();
        self
    }
    fn calls(&self) -> Vec<(Prompt, Priority)> {
        self.calls.lock().unwrap().clone()
    }
    /// The merge key of each request, in call order.
    fn keys(&self) -> Vec<String> {
        self.keys.lock().unwrap().clone()
    }

    fn job(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        let text = (self.reply)(&prompt);
        self.times.lock().unwrap().push(Instant::now());
        self.calls.lock().unwrap().push((prompt, prio));
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Outcome::Done);
        let (tx, rx) = unbounded();
        let cancel = Arc::new(AtomicBool::new(outcome == Outcome::Cancelled));
        let sent: Vec<&str> = text.split_inclusive(' ').collect();
        let sent = match outcome {
            Outcome::Done => &sent[..],
            // A reply cut at the cap: the queue hands back what came (LF-M1).
            Outcome::Failed(_) | Outcome::Truncated => &sent[..sent.len() / 2],
            _ => &sent[..0],
        };
        for word in sent {
            tx.send(word.to_string()).unwrap();
        }
        if outcome == Outcome::Done {
            return JobHandle::done(rx, cancel);
        }
        let (otx, orx) = bounded(1);
        otx.send(outcome).unwrap();
        JobHandle {
            tokens: rx,
            cancel,
            outcome: orx,
        }
    }
}

impl Llm for Fake {
    fn submit(&self, _prompt: Prompt, _prio: Priority) -> JobHandle {
        panic!("a meeting summary request must be sent with submit_keyed and the meeting id");
    }
    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        // Pushed in the same order as `calls` (job() pushes the call).
        self.keys.lock().unwrap().push(merge_key.to_string());
        self.caps.lock().unwrap().push(None);
        self.job(prompt, prio)
    }
    fn submit_keyed_capped(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: &str,
        max_tokens: u32,
    ) -> JobHandle {
        self.keys.lock().unwrap().push(merge_key.to_string());
        self.caps.lock().unwrap().push(Some(max_tokens));
        self.job(prompt, prio)
    }
    fn prefill(&self, _prefix: &str) {}
}

/// Every request the fake saw carried meeting `id` as its merge key.
fn assert_keyed(llm: &Fake, id: &str) {
    let keys = llm.keys();
    assert_eq!(keys.len(), llm.calls().len());
    assert!(!keys.is_empty());
    assert!(keys.iter().all(|k| k == id), "keys {keys:?}, expected {id}");
}

fn said(at_s: u64, name: &str, text: &str) -> Named {
    Named {
        seg: Segment {
            track: Track::Call,
            start_ms: at_s * 1000,
            end_ms: at_s * 1000 + 4000,
            text: text.to_string(),
            bleed: false,
        },
        name: name.to_string(),
        source: NameSource::Page,
        emb: None,
    }
}

/// A flag clicked at `at_s`: the 30 s before it important, the 30 s before that context.
fn flag_at(at_s: u64) -> Flag {
    let at = at_s * 1000;
    Flag {
        important: (at.saturating_sub(30_000), at),
        context: (at.saturating_sub(60_000), at.saturating_sub(30_000)),
    }
}

/// What a request needs: its estimate (the one the queue merges by) plus the reply room.
fn needs(p: &Prompt) -> usize {
    assert!(
        [CHUNK_PROMPT, MERGE_PROMPT, FINISH_PROMPT, REREAD_PROMPT].contains(&p.prefix.as_str()),
        "unknown prompt"
    );
    let reply = if p.prefix == FINISH_PROMPT {
        FINISH_REPLY_TOKENS
    } else {
        MAX_REPLY_TOKENS as usize
    };
    estimate(&p.prefix) + estimate(&p.suffix) + reply
}

fn assert_fits(calls: &[(Prompt, Priority)], ctx: u32) {
    assert!(!calls.is_empty());
    for (p, prio) in calls {
        assert_eq!(*prio, Priority::Meeting);
        let need = needs(p);
        assert!(
            need <= ctx as usize,
            "request needs {need} tokens, ctx is {ctx}"
        );
    }
}

fn recorded_ctx() -> u32 {
    Recorded::load().unwrap().ctx_size
}

fn words(n: usize, seed: &str) -> String {
    (0..n)
        .map(|i| format!("{seed}{i} "))
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// About `n` characters of numbered words, `{seed}0 {seed}1 ...`.
fn text_of(seed: &str, n: usize) -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < n {
        s.push_str(&format!("{seed}{i} "));
        i += 1;
    }
    s.truncate(n);
    s.trim_end().to_string()
}

/// Chunk notes for `finish`, one window each.
fn win(chunks: &[String]) -> Vec<Option<String>> {
    chunks.iter().cloned().map(Some).collect()
}

/// Chunk notes for a one-window meeting.
fn one(notes: &str) -> Vec<Option<String>> {
    vec![Some(notes.to_string())]
}

/// `ctx` with four resends and no waits between them, so failure tests stay fast.
fn fast(ctx: u32) -> Settings {
    Settings {
        ctx,
        backoff: Backoff {
            waits: vec![Duration::ZERO; 4],
        },
        cancel: None,
        second_reading: false,
    }
}

/// Echoes the transcript into chunk notes; a fixed final summary.
fn echo() -> Fake {
    Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            format!("Discussion:\n- {}", p.suffix.replace('\n', " "))
        }
    })
}

fn final_request(llm: &Fake) -> Prompt {
    let calls = llm.calls();
    let finals: Vec<&Prompt> = calls
        .iter()
        .map(|(p, _)| p)
        .filter(|p| p.prefix == FINISH_PROMPT)
        .collect();
    assert_eq!(finals.len(), 1, "exactly one final request");
    finals[0].clone()
}

fn requests(llm: &Fake, prompt: &str) -> Vec<Prompt> {
    llm.calls()
        .into_iter()
        .map(|(p, _)| p)
        .filter(|p| p.prefix == prompt)
        .collect()
}

#[test]
fn chunk_every_5_minutes_low_priority() {
    assert_eq!(CHUNK_MS, 5 * 60_000);
    let llm = Fake::new(|_| "Discussion:\n- Priya: budget is 40k\n".into());
    let out = chunk_ctx(&llm, ID, &[said(65, "Priya", "The budget is 40k.")], 5504).unwrap();
    assert_eq!(
        out,
        ChunkNotes::Notes("Discussion:\n- Priya: budget is 40k".into())
    );
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        Priority::Meeting,
        "chunks are low priority: dictation runs first"
    );
    assert_eq!(calls[0].0.prefix, CHUNK_PROMPT);
    assert!(calls[0]
        .0
        .suffix
        .contains("[01:05] Priya: The budget is 40k."));
}

#[test]
fn chunk_of_silence_asks_nothing() {
    let llm = Fake::new(|_| "x".into());
    assert_eq!(
        chunk_ctx(&llm, ID, &[], 5504).unwrap(),
        ChunkNotes::Notes(String::new())
    );
    assert!(llm.calls().is_empty());
}

#[test]
fn chunk_window_shrinks_to_fit() {
    // A dense 5-minute window: 60 lines of ~100 words, far over one request even at 8192.
    let named: Vec<Named> = (0..60)
        .map(|i| {
            said(
                i * 5,
                if i % 2 == 0 { "Priya" } else { "Sam" },
                &words(100, &format!("w{i}x")),
            )
        })
        .collect();
    for ctx in [8192, 5504] {
        let llm = Fake::new(|p| format!("Discussion:\n- part {}", p.suffix.len()));
        let out = chunk_ctx(&llm, ID, &named, ctx).unwrap();
        let calls = llm.calls();
        assert!(calls.len() > 1, "ctx {ctx}: the window must be split");
        assert_fits(&calls, ctx);
        assert_keyed(&llm, ID);
        for n in &named {
            let hits = calls
                .iter()
                .filter(|(p, _)| p.suffix.contains(&n.seg.text))
                .count();
            assert_eq!(hits, 1, "every line goes to exactly one request");
        }
        let out = out.notes().expect("notes, not merged");
        assert_eq!(out.matches("Discussion:").count(), calls.len());
    }
}

#[test]
fn chunk_splits_one_giant_line() {
    let named = vec![said(0, "Priya", &words(4000, "g"))];
    let llm = Fake::new(|_| "Discussion:\n- long".into());
    chunk_ctx(&llm, ID, &named, 5504).unwrap();
    let calls = llm.calls();
    assert!(calls.len() > 1);
    assert_fits(&calls, 5504);
    assert_keyed(&llm, ID);
    assert!(calls.iter().any(|(p, _)| p.suffix.contains("g0 ")));
    assert!(calls.iter().any(|(p, _)| p.suffix.contains("g3999")));
}

#[test]
fn requests_fit_ctx() {
    let llm = Fake::new(|_| "## Tasks\n- None".into());
    let named: Vec<Named> = (0..40)
        .map(|i| said(i * 15, "Sam", &words(40, "t")))
        .collect();
    let chunks: Vec<String> = (0..6).map(|i| words(300, &format!("c{i}"))).collect();
    let flags = [flag_at(120), flag_at(400)];
    finish_ctx(
        &llm,
        ID,
        &win(&chunks),
        "1. budget\n2. hiring",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    assert_fits(&llm.calls(), 5504);
    assert_keyed(&llm, ID);
    // The public entry points read ctx_size() from recorded.toml (8192 from P0-SPIKE).
    assert_eq!(ctx_size().unwrap(), recorded_ctx());
    let llm = Fake::new(|_| "Discussion:\n- x".into());
    chunk(&llm, ID, &named).unwrap();
    assert_fits(&llm.calls(), recorded_ctx());
    assert_keyed(&llm, ID);
}

/// A 2-hour meeting: 24 chunk summaries of ~600 tokens each, one task per chunk.
fn two_hour_meeting() -> (Vec<String>, Vec<Named>, [Flag; 2]) {
    let chunks: Vec<String> = (0..24)
        .map(|i| {
            format!(
                "Discussion:\n- {}\nTasks:\nTASK: Priya | send item {i} | Friday",
                words(270, &format!("c{i}w"))
            )
        })
        .collect();
    let named: Vec<Named> = (0..24)
        .map(|i| said(i * 300 + 10, "Sam", &format!("line {i}")))
        .collect();
    (chunks, named, [flag_at(1800), flag_at(5400)])
}

/// A model that drops every task from its merges and its summary: the code keeps them.
fn forgets_tasks() -> Fake {
    Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Budget\n- talked\n## Hiring\n- talked\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- merged".into()
        }
    })
}

fn merges(calls: &[(Prompt, Priority)]) -> usize {
    calls
        .iter()
        .filter(|(p, _)| p.prefix == MERGE_PROMPT)
        .count()
}

#[test]
fn long_meeting_merges_in_batches() {
    let (chunks, named, flags) = two_hour_meeting();
    let notes = "1. budget\n2. hiring";
    let llm = forgets_tasks();
    let summary = finish_ctx(&llm, ID, &win(&chunks), notes, &flags, &named, 5504).unwrap();
    let calls = llm.calls();
    assert_fits(&calls, 5504);
    assert_keyed(&llm, ID);
    let merges = merges(&calls);
    assert!(
        merges >= 2,
        "a 2-hour meeting merges in batches ({merges} merges)"
    );
    let finals: Vec<&Prompt> = calls
        .iter()
        .map(|(p, _)| p)
        .filter(|p| p.prefix == FINISH_PROMPT)
        .collect();
    assert_eq!(finals.len(), 1, "exactly one final request");
    assert!(finals[0].suffix.contains("## budget\n## hiring"));
    assert!(finals[0].suffix.contains("[30:00]") && finals[0].suffix.contains("[1:30:00]"));
    // Tasks go to the final request as a list, not through the merges.
    assert!(calls
        .iter()
        .all(|(p, _)| p.prefix != MERGE_PROMPT || !p.suffix.contains("TASK")));
    assert_eq!(summary.tasks.len(), 24, "{:?}", summary.tasks);
    for i in 0..24 {
        assert!(summary
            .tasks
            .contains(&format!("Priya: send item {i} (Friday) (owner unsure)")));
    }
    // The final request never carries the whole transcript.
    assert!(!finals[0].suffix.contains("line 5"));
}

#[test]
fn batches_use_recorded_ctx() {
    // finish() and chunk() read recorded.toml's ctx_size, and every request (by the estimate the
    // queue merges by) leaves MAX_REPLY_TOKENS free within it.
    let ctx = recorded_ctx();
    let (chunks, named, flags) = two_hour_meeting();
    let notes = "1. budget\n2. hiring";
    let llm = forgets_tasks();
    let summary = finish(&llm, ID, &win(&chunks), notes, &flags, &named).unwrap();
    assert_eq!(summary.tasks.len(), 24, "{:?}", summary.tasks);
    let calls = llm.calls();
    assert_fits(&calls, ctx);
    assert_keyed(&llm, ID);
    if ctx > 5504 {
        // The batches grow with the recorded size: fewer merges than at 5504, and requests a
        // 5504 context could not hold.
        let small = forgets_tasks();
        finish_ctx(&small, ID, &win(&chunks), notes, &flags, &named, 5504).unwrap();
        assert!(merges(&calls) < merges(&small.calls()));
        let big = calls.iter().map(|(p, _)| needs(p)).max().unwrap();
        assert!(big > 5504, "the largest request needs {big} tokens");
    }
    let window: Vec<Named> = (0..60)
        .map(|i| said(i * 5, "Priya", &words(100, &format!("w{i}x"))))
        .collect();
    let llm = Fake::new(|_| "Discussion:\n- x".into());
    chunk(&llm, ID, &window).unwrap();
    assert_fits(&llm.calls(), ctx);
    assert_keyed(&llm, ID);
}

#[test]
fn failed_chunk_is_an_error_not_a_partial_summary() {
    let named = [said(1, "Sam", "We ship on Monday.")];
    // Failed every time (the request and its four resends): an error, and the half reply is not
    // used.
    let llm = Fake::new(|_| "Discussion:\n- Sam: we ship on Monday".into())
        .scripted(vec![Outcome::Failed("stream cut short".into()); 5]);
    let err = chunk_with(&llm, ID, &named, &fast(5504)).unwrap_err();
    assert!(format!("{err:#}").contains("stream cut short"), "{err:#}");
    assert!(format!("{err:#}").contains("5 times"), "{err:#}");
    assert_eq!(llm.calls().len(), 5, "four resends, then an error");
    assert_keyed(&llm, ID);

    // Failed once: the resend's whole reply is used, and the notes say it was resent.
    let llm = Fake::new(|_| "Discussion:\n- Sam: we ship on Monday".into())
        .scripted(vec![Outcome::Failed("server loading".into())]);
    let out = chunk_with(&llm, ID, &named, &fast(5504)).unwrap();
    assert_eq!(out.notes(), Some("Discussion:\n- Sam: we ship on Monday"));
    assert!(out.resent() && !out.rode());
    assert_eq!(llm.calls().len(), 2);

    // A final request that fails every time gives no summary at all.
    let llm = Fake::new(|_| "## Overview\n- half a summary".into()).scripted(vec![
        Outcome::Failed(
            "server down".into()
        );
        5
    ]);
    let s = fast(5504);
    assert!(finish_with(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], &s).is_err());
}

#[test]
fn failed_request_backs_off_then_succeeds() {
    // S-M1: while llama-server loads (4-9 s) every request fails within about 0.5 s, so resends
    // wait first. The waits come from the settings; the default covers about 10 s.
    let total: Duration = Backoff::default().waits.iter().sum();
    assert!(
        total >= Duration::from_secs(9) && total <= Duration::from_secs(15),
        "the default waits cover a model load: {total:?}"
    );
    assert_eq!(Settings::new(5504).backoff, Backoff::default());

    let named = [said(1, "Sam", "We ship on Monday.")];
    let waits = vec![
        Duration::from_millis(20),
        Duration::from_millis(40),
        Duration::from_millis(60),
    ];
    let s = Settings {
        ctx: 5504,
        backoff: Backoff {
            waits: waits.clone(),
        },
        cancel: None,
        second_reading: false,
    };
    // Fails three times, then the server is up: the text comes back.
    let llm = Fake::new(|_| "Discussion:\n- Sam: we ship on Monday".into())
        .scripted(vec![Outcome::Failed("503 loading model".into()); 3]);
    let out = chunk_with(&llm, ID, &named, &s).unwrap();
    assert_eq!(out.notes(), Some("Discussion:\n- Sam: we ship on Monday"));
    let times = llm.times();
    assert_eq!(times.len(), 4);
    for (i, wait) in waits.iter().enumerate() {
        let gap = times[i + 1] - times[i];
        assert!(
            gap >= *wait,
            "resend {} came after {gap:?}, not {wait:?}",
            i + 1
        );
    }
    assert_keyed(&llm, ID);

    // One failure more than the waits: an error after the last resend.
    let llm = Fake::new(|_| "Discussion:\n- x".into()).scripted(vec![
        Outcome::Failed(
            "503 loading model".into()
        );
        4
    ]);
    let err = chunk_with(&llm, ID, &named, &s).unwrap_err();
    assert!(format!("{err:#}").contains("4 times"), "{err:#}");
    assert_eq!(llm.calls().len(), 4);

    // A final request backs off the same way.
    let llm = Fake::new(|_| "## Overview\n- ok\n## Tasks\n- None".into())
        .scripted(vec![Outcome::Failed("503 loading model".into()); 3]);
    let sum = finish_with(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], &s).unwrap();
    assert!(sum.markdown.contains("## Overview"));
    assert_eq!(llm.calls().len(), 4);
}

#[test]
fn cancel_ends_the_backoff_wait() {
    // A stop or shutdown during a backoff wait: the call ends within a wait step with a
    // "cancelled" error, and nothing more is sent.
    let cancel = Arc::new(AtomicBool::new(false));
    let s = Settings {
        ctx: 5504,
        backoff: Backoff {
            waits: vec![Duration::from_secs(5); 4],
        },
        cancel: Some(cancel.clone()),
        second_reading: false,
    };
    let llm = Fake::new(|_| "Discussion:\n- x".into())
        .scripted(vec![Outcome::Failed("503 loading model".into())]);
    let setter = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::SeqCst);
        })
    };
    let start = Instant::now();
    let err = chunk_with(&llm, ID, &[said(1, "Sam", "hi")], &s).unwrap_err();
    let took = start.elapsed();
    setter.join().unwrap();
    assert!(format!("{err:#}").contains("cancelled"), "{err:#}");
    assert!(
        took < Duration::from_secs(2),
        "the wait ended {took:?} after the cancel, not after 5 s"
    );
    assert_eq!(llm.calls().len(), 1, "no request after the cancel");

    // Already cancelled: nothing is sent at all.
    let llm = Fake::new(|_| "## Overview\n- x".into());
    assert!(finish_with(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], &s).is_err());
    assert!(llm.calls().is_empty());
}

/// LF-M1: a reply cut at its cap is kept as far as its complete lines go (see
/// `a_cut_final_reply_is_kept_and_marked`); one cut before any line was complete is still an
/// error, and is not retried.
#[test]
fn a_reply_cut_before_one_complete_line_is_an_error() {
    let llm = Fake::new(|_| "Discussion: x y".into()).scripted(vec![Outcome::Truncated]);
    assert!(chunk_ctx(&llm, ID, &[said(1, "Sam", "hi")], 5504).is_err());
    assert_eq!(llm.calls().len(), 1, "a cut-off reply is not retried");
    let llm = Fake::new(|_| "## Overview x y".into()).scripted(vec![Outcome::Truncated]);
    assert!(finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).is_err());
}

#[test]
fn merged_chunk_is_reported_as_merged() {
    // The queue piled this window into a later chunk's request: nothing to add, not an error.
    let llm = Fake::new(|_| "unused".into()).scripted(vec![Outcome::Merged]);
    let out = chunk_ctx(&llm, ID, &[said(1, "Sam", "hi")], 5504).unwrap();
    assert_eq!(out, ChunkNotes::Merged);
    assert_eq!(out.notes(), None);
    assert_eq!(llm.calls().len(), 1, "a merged chunk is not sent again");
    assert_keyed(&llm, ID);

    // A merge or final request belongs to this summary alone: merged away, it is an error.
    let llm = Fake::new(|_| "unused".into()).scripted(vec![Outcome::Merged]);
    assert!(finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).is_err());
}

#[test]
fn two_meetings_keep_their_own_keys() {
    // Two meetings' chunks and final summaries interleave on one model (a crashed meeting being
    // finished while a live one chunks). Each request carries its own meeting's id, and no
    // request holds the other meeting's words.
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            format!("Discussion:\n- {}", p.suffix.replace('\n', " "))
        }
    });
    let a: Vec<Named> = (0..4)
        .map(|i| said(i * 150, "Alice", &format!("alpha point {i}")))
        .collect();
    let b: Vec<Named> = (0..4)
        .map(|i| said(i * 150, "Bob", &format!("bravo point {i}")))
        .collect();
    let window = |x: &Named, y: &Named| x.seg.start_ms / CHUNK_MS == y.seg.start_ms / CHUNK_MS;
    let a_win: Vec<&[Named]> = a.chunk_by(window).collect();
    let b_win: Vec<&[Named]> = b.chunk_by(window).collect();
    assert_eq!((a_win.len(), b_win.len()), (2, 2));
    let mut a_notes = Vec::new();
    let mut b_notes = Vec::new();
    for (wa, wb) in a_win.iter().zip(&b_win) {
        let na = chunk_ctx(&llm, "meeting-a", wa, 5504).unwrap();
        let nb = chunk_ctx(&llm, "meeting-b", wb, 5504).unwrap();
        a_notes.push(Some(na.notes().unwrap().to_string()));
        b_notes.push(Some(nb.notes().unwrap().to_string()));
    }
    finish_ctx(&llm, "meeting-a", &a_notes, "", &[flag_at(200)], &a, 5504).unwrap();
    finish_ctx(&llm, "meeting-b", &b_notes, "", &[flag_at(200)], &b, 5504).unwrap();

    let calls = llm.calls();
    let keys = llm.keys();
    assert_eq!(calls.len(), keys.len());
    assert_eq!(
        calls.len(),
        6,
        "two chunks and one final request per meeting"
    );
    for ((p, prio), key) in calls.iter().zip(&keys) {
        assert_eq!(*prio, Priority::Meeting);
        let (own, other) = match key.as_str() {
            "meeting-a" => (("Alice", "alpha"), ("Bob", "bravo")),
            "meeting-b" => (("Bob", "bravo"), ("Alice", "alpha")),
            k => panic!("unexpected merge key {k:?}"),
        };
        assert!(
            p.suffix.contains(own.0) && p.suffix.contains(own.1),
            "{key}: its own words are in its request"
        );
        assert!(
            !p.suffix.contains(other.0) && !p.suffix.contains(other.1),
            "{key}: a request holds the other meeting's words: {}",
            p.suffix
        );
    }
    for id in ["meeting-a", "meeting-b"] {
        assert_eq!(keys.iter().filter(|k| *k == id).count(), 3, "{id}");
    }
}

#[test]
fn notes_are_the_outline() {
    let llm =
        Fake::new(|_| "## Budget\n- 40k agreed\n## Hiring\n- two roles\n## Tasks\n- None".into());
    let notes = "1. budget\n2. hiring";
    let summary = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget 40k; two roles"),
        notes,
        &[],
        &[],
        5504,
    )
    .unwrap();
    let suffix = &llm.calls()[0].0.suffix;
    let n = suffix
        .find("## budget\n## hiring")
        .expect("the notes' headings are in the final request");
    let c = suffix
        .find("budget 40k")
        .expect("chunk notes are in the final request");
    assert!(n < c, "the outline comes before the meeting notes");
    // The headings are the user's own words, as the outline gives them (decision 34).
    let md = &summary.markdown;
    assert!(
        md.find("## budget").unwrap() < md.find("## hiring").unwrap(),
        "{md}"
    );
}

#[test]
fn flags_appear() {
    let named = vec![
        said(100, "Sam", "Unrelated chat about lunch."),
        said(250, "Priya", "Context: last quarter we overspent."),
        said(285, "Priya", "We cut the travel budget by half."),
    ];
    let flags = [flag_at(300)];
    // The model forgot the flagged moment: the code adds it.
    let llm = Fake::new(|_| "## Overview\n- budget talk\n## Tasks\n- None".into());
    let summary = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    let suffix = &llm.calls()[0].0.suffix;
    assert!(suffix.contains("[05:00]"));
    assert!(suffix.contains("We cut the travel budget by half."));
    assert!(suffix.contains("last quarter we overspent"));
    assert!(
        !suffix.contains("lunch"),
        "only the flagged spans go to the final request"
    );
    let md = &summary.markdown;
    let imp = md
        .find("## Important moments")
        .expect("an important section");
    let line = md[imp..]
        .lines()
        .find(|l| l.starts_with("- [05:00]"))
        .expect("the flag's bullet");
    assert!(line.contains("We cut the travel budget by half."), "{line}");
    assert!(md.find("## Important moments").unwrap() < md.find("## Tasks").unwrap());

    // The model kept it: nothing is added twice.
    let llm = Fake::new(|_| {
        "## Overview\n- x\n## Important moments\n- [05:00] Travel budget halved.\n## Tasks\n- None"
            .into()
    });
    let summary = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(
        summary.markdown.matches("[05:00]").count(),
        1,
        "{}",
        summary.markdown
    );
}

#[test]
fn tasks_listed() {
    let llm = Fake::new(|_| {
        "## Overview\n- x\n## Tasks\n- Priya: send the deck (Friday)\n- [ ] Sam: book the room\n\nTrailing words.".into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Tasks:\n- Priya: send the deck (Friday)"),
        "",
        &[],
        &[],
        5504,
    )
    .unwrap();
    assert_eq!(
        s.tasks,
        vec!["Priya: send the deck (Friday)", "Sam: book the room"]
    );

    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let s = finish_ctx(&llm, ID, &one("Tasks:\n- none"), "", &[], &[], 5504).unwrap();
    assert!(s.tasks.is_empty());
}

#[test]
fn no_notes_still_summarises() {
    let llm = Fake::new(|_| "## Overview\n- We met.\n## Tasks\n- None".into());
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- met"), "  \n", &[], &[], 5504).unwrap();
    assert!(s.markdown.contains("## Overview"));
    assert!(llm.calls()[0].0.suffix.contains("(no notes)"));
}

#[test]
fn empty_meeting_needs_no_model() {
    let llm = Fake::new(|_| unreachable!());
    let s = finish_ctx(&llm, ID, &[], "", &[], &[], 5504).unwrap();
    assert!(s.markdown.contains("No speech was recorded"));
    let s = finish_ctx(
        &llm,
        ID,
        &one(""),
        "call Sam back",
        &[flag_at(10)],
        &[],
        5504,
    )
    .unwrap();
    assert!(
        s.markdown.contains("call Sam back"),
        "the user's notes are kept"
    );
    assert!(llm.calls().is_empty());
}

#[test]
fn cancelled_job_is_an_error() {
    let llm = Fake::new(|_| "Discussion:\n- half".into()).scripted(vec![Outcome::Cancelled]);
    assert!(chunk_ctx(&llm, ID, &[said(1, "Sam", "hi")], 5504).is_err());
    assert_eq!(llm.calls().len(), 1, "a cancelled job is not retried");
}

#[test]
fn empty_reply_is_an_error() {
    let llm = Fake::new(|_| "  \n".into());
    assert!(chunk_ctx(&llm, ID, &[said(1, "Sam", "hi")], 5504).is_err());
}

#[test]
fn huge_notes_and_flags_still_fit() {
    let named: Vec<Named> = (0..400)
        .map(|i| said(i * 5, "Priya", &words(20, "f")))
        .collect();
    let flags: Vec<Flag> = (1..=30).map(|i| flag_at(i * 60)).collect();
    let notes = words(5000, "n");
    let chunks: Vec<String> = (0..8).map(|i| words(300, &format!("c{i}"))).collect();
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- x\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- m".into()
        }
    });
    let s = finish_ctx(&llm, ID, &win(&chunks), &notes, &flags, &named, 5504).unwrap();
    assert_fits(&llm.calls(), 5504);
    assert_keyed(&llm, ID);
    // Every flag still has its bullet, even when its text had to be shortened.
    for f in &flags {
        let stamp = format!(
            "[{:02}:{:02}]",
            f.important.1 / 60_000,
            f.important.1 / 1000 % 60
        );
        assert!(s.markdown.contains(&stamp), "missing {stamp}");
    }
}

/// Three windows of one meeting: 01:00, 06:00 and 11:00.
fn three_windows() -> Vec<Named> {
    vec![
        said(60, "Alice", "alpha words"),
        said(360, "Bob", "bravo words"),
        said(660, "Cara", "charlie words"),
    ]
}

#[test]
fn missing_window_is_rebuilt_from_the_transcript() {
    // S-M2: a window with no notes (its chunk failed, was cancelled, or rode in one that did) is
    // made from its transcript, and only that window is.
    let named = three_windows();
    let idx: Vec<usize> = windows(&named).iter().map(|(i, _)| *i).collect();
    assert_eq!(idx, vec![0, 1, 2]);
    let llm = echo();
    let notes = vec![
        Some("Discussion:\n- alpha notes".to_string()),
        None,
        Some("Discussion:\n- charlie notes".to_string()),
    ];
    finish_ctx(&llm, ID, &notes, "", &[], &named, 5504).unwrap();
    let chunks = requests(&llm, CHUNK_PROMPT);
    assert_eq!(chunks.len(), 1, "only the missing window is sent again");
    assert!(chunks[0].suffix.contains("bravo words"));
    assert!(!chunks[0].suffix.contains("alpha") && !chunks[0].suffix.contains("charlie"));
    let fin = final_request(&llm).suffix;
    let a = fin.find("alpha notes").expect("window 1's notes");
    let b = fin
        .find("bravo words")
        .expect("window 2's words reach the summary");
    let c = fin.find("charlie notes").expect("window 3's notes");
    assert!(a < b && b < c, "the windows stay in meeting order");
    assert_keyed(&llm, ID);

    // Windows past the end of the notes are made too. The last one (still open at stop) goes into
    // the final request as transcript, with no chunk request of its own (decision 34, option a).
    let llm = echo();
    finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- alpha notes"),
        "",
        &[],
        &named,
        5504,
    )
    .unwrap();
    let chunks = requests(&llm, CHUNK_PROMPT);
    assert_eq!(
        chunks.len(),
        2,
        "the middle window is chunked, and the open one is read once for its facts"
    );
    assert!(chunks[0].suffix.contains("bravo words"));
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("bravo words"));
    let tail = fin
        .find("last minutes")
        .expect("the last window as transcript");
    assert!(fin[tail..].contains("[11:00] Cara: charlie words"));

    // No notes at all: every window but the last is chunked from the transcript, and the last one is
    // read once more for its facts.
    let llm = echo();
    finish_ctx(&llm, ID, &[], "", &[], &named, 5504).unwrap();
    assert_eq!(requests(&llm, CHUNK_PROMPT).len(), 3);
    let fin = final_request(&llm).suffix;
    for w in ["alpha words", "bravo words", "charlie words"] {
        assert!(fin.contains(w), "{w}");
    }

    // A last window too long for the final request is chunked like the others.
    let long: Vec<Named> = (0..40)
        .map(|i| said(i * 7, "Dev", &words(60, &format!("d{i}x"))))
        .collect();
    let llm = echo();
    finish_ctx(&llm, ID, &[], "", &[], &long, 5504).unwrap();
    assert!(!requests(&llm, CHUNK_PROMPT).is_empty());
    assert!(!final_request(&llm).suffix.contains("last minutes"));
}

#[test]
fn merged_window_counts_only_when_its_ride_came_back() {
    let notes = |t: &str| -> anyhow::Result<ChunkNotes> { Ok(ChunkNotes::Notes(t.to_string())) };
    // Window 0 rode in window 1's request, which came back the first time: covered.
    let mut w = WindowNotes::new();
    w.record(0, &Ok(ChunkNotes::Merged));
    w.record(1, &notes("both windows"));
    assert_eq!(
        w.notes(),
        vec![Some(String::new()), Some("both windows".to_string())]
    );
    // That request failed or was cancelled: both windows are missing.
    let mut w = WindowNotes::new();
    w.record(0, &Ok(ChunkNotes::Merged));
    w.record(
        1,
        &Err(anyhow::anyhow!("the meeting summary job was cancelled")),
    );
    assert_eq!(w.notes(), vec![None, None]);
    // It was resent: the resend carried window 1 only, so window 0 is missing.
    w.record(
        1,
        &Ok(ChunkNotes::Mixed {
            notes: Some("window 1 only".into()),
            rode: false,
            resent: true,
        }),
    );
    assert_eq!(w.notes(), vec![None, Some("window 1 only".to_string())]);
    // Nothing later has come back yet: missing.
    let mut w = WindowNotes::new();
    w.record(0, &Ok(ChunkNotes::Merged));
    assert_eq!(w.notes(), vec![None]);
    // A silent window between is no result, and no failure.
    let mut w = WindowNotes::new();
    w.record(0, &Ok(ChunkNotes::Merged));
    w.record(2, &notes("later"));
    assert_eq!(
        w.notes(),
        vec![Some(String::new()), None, Some("later".to_string())]
    );

    // End to end: window 0 rides in window 1's request, which then fails on every try. Both
    // windows' words still reach the final summary.
    let named = vec![
        said(10, "Alice", "alpha words"),
        said(310, "Bob", "bravo words"),
    ];
    let s = fast(5504);
    let mut script = vec![Outcome::Merged];
    script.extend(vec![Outcome::Failed("server down".into()); 5]);
    let llm = echo().scripted(script);
    let mut w = WindowNotes::new();
    for (i, window) in windows(&named) {
        let r = chunk_with(&llm, ID, window, &s);
        w.record(i, &r);
    }
    assert_eq!(w.notes(), vec![None, None]);
    finish_with(&llm, ID, &w.notes(), "", &[], &named, &s).unwrap();
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("alpha words") && fin.contains("bravo words"));
    assert_keyed(&llm, ID);
}

#[test]
fn unshrinking_merges_keep_the_meetings_end() {
    // S-L1: merge replies that come back as long as they went in. The final request still fits,
    // keeps the meeting's start and end and every part's tasks, and the summary says it was cut.
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- x\n## Tasks\n- None".into()
        } else {
            p.suffix.clone()
        }
    });
    let chunks: Vec<String> = (0..6)
        .map(|i| {
            format!(
                "Discussion:\n- {}\n- END{i} final point\nTasks:\nTASK: Sam | item {i} | -",
                words(500, &format!("c{i}w"))
            )
        })
        .collect();
    let s = finish_ctx(&llm, ID, &win(&chunks), "", &[], &[], 5504).unwrap();
    assert_fits(&llm.calls(), 5504);
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("c0w0 "), "the meeting's start");
    for i in 0..6 {
        assert!(
            fin.contains(&format!("END{i} final point")),
            "part {i}'s end"
        );
        assert!(fin.contains(&format!("- Sam: item {i}")), "part {i}'s task");
        assert!(s.tasks.contains(&format!("Sam: item {i}")), "{:?}", s.tasks);
    }
    assert!(fin.contains("shortened to fit"));
    assert!(s.markdown.contains(CUT_NOTICE), "{}", s.markdown);
    // Notes that fit are never marked.
    let llm = echo();
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
    assert!(!s.markdown.contains(CUT_NOTICE));
}

#[test]
fn single_item_batch_passes_through() {
    // S-L4: three chunk summaries where two fit one merge request: the third is not re-summarised
    // on its own but reaches the final request as it was.
    // A merge request keeps the final reply's room free too (LF-M1).
    let room = 5504 - tokens(MERGE_PROMPT) - FINISH_REPLY_TOKENS - 200;
    let size = room * 3 * 2 / 5;
    let chunks: Vec<String> = (0..3).map(|i| text_of(&format!("s{i}w"), size)).collect();
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- x\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- merged".into()
        }
    });
    finish_ctx(&llm, ID, &win(&chunks), "", &[], &[], 5504).unwrap();
    assert_fits(&llm.calls(), 5504);
    let merges = requests(&llm, MERGE_PROMPT);
    assert_eq!(merges.len(), 1, "one merge request");
    assert!(merges[0].suffix.contains("s0w0 ") && merges[0].suffix.contains("s1w0 "));
    assert!(!merges[0].suffix.contains("s2w"));
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("Discussion:\n- merged"));
    assert!(
        fin.contains(&chunks[2]),
        "the lone summary goes on as it was"
    );
}

#[test]
fn tasks_heading_is_the_whole_word() {
    // S-L3: "## Multitasking" is not the task list.
    let llm = Fake::new(|_| {
        "## Multitasking\n- Sam juggles two projects\n## Tasks\n- Sam: send the plan (Monday)"
            .into()
    });
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
    assert_eq!(s.tasks, vec!["Sam: send the plan (Monday)"]);
    for heading in ["## Action items", "## To-do", "### Task"] {
        let md = format!("## Overview\n- x\n{heading}\n- Priya: book the room");
        let llm = Fake::new(move |_| md.clone());
        let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
        assert_eq!(s.tasks, vec!["Priya: book the room"], "{heading}");
    }
}

#[test]
fn flag_counts_only_under_important_moments() {
    // S-L3: the flag's time in the overview is not its bullet.
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm =
        Fake::new(|_| "## Overview\n- At [05:00] the budget came up.\n## Tasks\n- None".into());
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[flag_at(300)],
        &named,
        5504,
    )
    .unwrap();
    let md = &s.markdown;
    let imp = md
        .find("## Important moments")
        .expect("an important section");
    let line = md[imp..]
        .lines()
        .find(|l| l.starts_with("- [05:00] Flagged:"))
        .expect("the flag's bullet, under Important moments");
    assert!(line.contains("travel budget"), "{line}");
}

#[test]
fn two_flags_in_the_same_second_each_get_a_bullet() {
    // S-L3: two clicks within 05:00 are two flags, and the model's one bullet covers only one.
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let flags = [
        Flag {
            important: (270_200, 300_200),
            context: (240_200, 270_200),
        },
        Flag {
            important: (270_700, 300_700),
            context: (240_700, 270_700),
        },
    ];
    let important = |md: &str| -> usize {
        let imp = md
            .find("## Important moments")
            .expect("an important section");
        let end = md[imp..].find("## Tasks").map_or(md.len(), |e| imp + e);
        md[imp..end].matches("[05:00]").count()
    };
    let llm = Fake::new(|_| {
        "## Overview\n- x\n## Important moments\n- [05:00] Travel budget halved.\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(important(&s.markdown), 2, "{}", s.markdown);

    // The model wrote both: nothing is added.
    let llm = Fake::new(|_| {
        "## Important moments\n- [05:00] Travel budget halved.\n- [05:00] Again, half.\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(important(&s.markdown), 2, "{}", s.markdown);
    assert!(!s.markdown.contains("Flagged:"));
}

/// The summary's heading lines, in order.
fn headings(md: &str) -> Vec<&str> {
    md.lines().filter(|l| l.starts_with('#')).collect()
}

#[test]
fn outline_headings_take_the_outline_level() {
    // Seen on the real model: the user's headings written as "# budget" (and bolded, at the wrong
    // depth). The code rewrites each to the outline's own line, so the notes are the outline.
    let notes = "- budget\n  - travel\n- hiring";
    let llm = Fake::new(|_| {
        "# budget\n- 40k agreed\n## **Travel**\n- halved\n#### hiring\n- two roles\n\
         ## Other points\n- lunch\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), notes, &[], &[], 5504).unwrap();
    assert_eq!(
        requests(&llm, FINISH_PROMPT).len(),
        1,
        "no retry: all were there"
    );
    assert_eq!(
        headings(&s.markdown),
        [
            "## budget",
            "### travel",
            "## hiring",
            "## Other points",
            "## Tasks"
        ]
    );
    assert!(!s.markdown.contains(NOTHING_CAPTURED));
}

#[test]
fn notes_headings_kept_in_order() {
    // Decision 34: each line of the user's notes is a heading, nested ones under their parent.
    let notes = "- budget\n  - travel\n- hiring\n\n3. timeline:";
    let llm = Fake::new(|_| {
        "## budget\n- 40k agreed\n### travel\n- halved\n## hiring\n- two roles\n## timeline\n\
         - March\n## Other points\n- lunch\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), notes, &[], &[], 5504).unwrap();
    let fin = final_request(&llm).suffix;
    assert!(
        fin.contains("Headings:\n## budget\n### travel\n## hiring\n## timeline\n"),
        "{fin}"
    );
    assert_eq!(
        headings(&s.markdown),
        [
            "## budget",
            "### travel",
            "## hiring",
            "## timeline",
            "## Other points",
            "## Tasks"
        ]
    );
    assert!(!s.markdown.contains(NOTHING_CAPTURED));

    // Out of order the first time: one retry, and its reply is used.
    let tries = Arc::new(Mutex::new(0));
    let seen = tries.clone();
    let llm = Fake::new(move |_| {
        let mut n = seen.lock().unwrap();
        *n += 1;
        if *n == 1 {
            "## hiring\n- two roles\n## budget\n- 40k\n## Tasks\n- None".into()
        } else {
            "## budget\n- 40k\n## hiring\n- two roles\n## Tasks\n- None".into()
        }
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- x"),
        "budget\nhiring",
        &[],
        &[],
        5504,
    )
    .unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 2, "one retry");
    assert!(
        s.markdown.starts_with("## budget\n- 40k\n\n## hiring"),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains(NOTHING_CAPTURED));

    // No notes: no headings are asked for, and the no-notes summary stands.
    let llm = Fake::new(|_| "## Overview\n- We met.\n## Tasks\n- None".into());
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 1);
    assert_eq!(headings(&s.markdown), ["## Overview", "## Tasks"]);
}

#[test]
fn missing_heading_inserted() {
    // The model leaves out "travel", "hiring" and "wrap-up" both times: code puts each in its
    // place with a line saying nothing was captured.
    let llm = Fake::new(|_| {
        "## budget\n- 40k agreed\n## timeline\n- March\n## Other points\n- lunch\n\
         ## Important moments\n- [01:00] x\n## Tasks\n- None"
            .into()
    });
    let notes = "budget\n  travel\nhiring\ntimeline\nwrap-up";
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), notes, &[], &[], 5504).unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 2, "one retry");
    let md = &s.markdown;
    assert_eq!(
        headings(md),
        [
            "## budget",
            "### travel",
            "## hiring",
            "## timeline",
            "## wrap-up",
            "## Other points",
            // Planner #52: the reply's "[01:00] x" is no flag's, so it and its section go.
            "## Tasks"
        ],
        "{md}"
    );
    for h in ["### travel", "## hiring", "## wrap-up"] {
        let at = md.find(h).unwrap();
        assert_eq!(md[at..].lines().nth(1), Some(NOTHING_CAPTURED), "{h}: {md}");
    }
    assert!(md.contains("## budget\n- 40k agreed\n\n### travel"), "{md}");
}

#[test]
fn tasks_merged_never_dropped() {
    // Decision 34: chunk tasks (TASK lines) are merged without repeats, across windows and a
    // rebuilt one; the final list is that list as given plus what the summary adds.
    let named = vec![
        said(10, "Priya", "the deck"),
        said(310, "Sam", "the room"),
        said(610, "Lena", "the job post"),
        said(910, "Alex", "legal"),
    ];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- x\n## Tasks\n- Priya: send the revised deck (Friday)\n\
             - Mei: fix the retry bug (Thursday)"
                .into()
        } else {
            "Discussion:\n- job post\nDecisions:\n- none\nTasks:\n\
             TASK: Lena | update the job post | today\nTASK: Priya | send the deck | Friday"
                .into()
        }
    });
    let notes = vec![
        Some(
            "Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | Friday\n\
             TASK: Sam | book the room | -"
                .to_string(),
        ),
        Some(
            "Discussion:\n- room\nTasks:\nTASK: Priya | Send the deck. | Friday\n\
             TASK: Alex | ask legal about the EU terms | this week"
                .to_string(),
        ),
        None,
        Some("Discussion:\n- legal\nTasks:\nTASK: none".to_string()),
    ];
    // At the recorded ctx_size (8192): at 5504 the task list's share of the final request is only a
    // few tokens once finish.md grew (decision 47's flag line), and this test is about the merge.
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(
        s.tasks,
        vec![
            "Priya: send the deck (Friday) (owner unsure)",
            "Sam: book the room (owner unsure)",
            "Alex: ask legal about the EU terms (this week) (owner unsure)",
            "Lena: update the job post (today) (owner unsure)",
            "Mei: fix the retry bug (Thursday) (owner unsure)",
        ]
    );
    assert_eq!(requests(&llm, CHUNK_PROMPT).len(), 1, "window 3 is rebuilt");
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("- Sam: book the room\n"), "{fin}");
    assert!(
        !fin.contains("TASK:"),
        "tasks go as a list, not inside the notes"
    );
}

#[test]
fn cleanup_normalises_bullets_and_dupes() {
    // Decision 34: no model; every bullet is "- ", repeats within a section go, spacing is even.
    let llm = Fake::new(|_| {
        "\n## Overview\n\n\n* Point one.\n+ point one\n• Another point\n   * nested point\n\
         ## Decisions\n* Ship it on Monday with the new pricing page\n\
         - ship it on monday, with the new pricing page.\n\n\n## Tasks\n- None\n\n"
            .into()
    });
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
    assert_eq!(
        s.markdown,
        "## Overview\n- Point one.\n- Another point\n   - nested point\n\n## Decisions\n\
         - Ship it on Monday with the new pricing page\n\n## Tasks\n- None"
    );

    // VC R3-H1 and R4-H1: only exact repeats go. Lines that differ in any word all stay: a
    // changed date, name, weekday or figure, or a negation, is a correction.
    let llm = Fake::new(|_| {
        "## Overview\n\
         - the launch moves to March 3\n\
         - the launch moves to April 3\n\
         - Sam owns the deck\n\
         - Priya owns the deck\n\
         - Lena sends the quotes on Tuesday\n\
         - Lena sends the quotes on Thursday\n\
         * The launch moves to March 3!\n\
         - Alex said the launch will move to March 3\n\
         - Alex said the launch will not move to March 3\n\
         - Alex said the launch won't move to March 3\n\
         - budget is 30 thousand\n\
         - budget is 60 thousand\n\
         - Priya said the Q3 travel budget for the sales team offsites is 30 thousand dollars\n\
         - Priya said the Q3 travel budget for the sales team offsites is 60 thousand dollars\n\
         ## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &[], 5504).unwrap();
    assert_eq!(
        s.markdown,
        "## Overview\n\
         - the launch moves to March 3\n\
         - the launch moves to April 3\n\
         - Sam owns the deck\n\
         - Priya owns the deck\n\
         - Lena sends the quotes on Tuesday\n\
         - Lena sends the quotes on Thursday\n\
         - Alex said the launch will move to March 3\n\
         - Alex said the launch will not move to March 3\n\
         - Alex said the launch won't move to March 3\n\
         - budget is 30 thousand\n\
         - budget is 60 thousand\n\
         - Priya said the Q3 travel budget for the sales team offsites is 30 thousand dollars\n\
         - Priya said the Q3 travel budget for the sales team offsites is 60 thousand dollars\n\
         \n## Tasks\n- None"
    );
}

/// A model whose first final reply is `first` and every later one `then`.
fn first_then(first: &'static str, then: &'static str) -> Fake {
    let n = Arc::new(Mutex::new(0));
    Fake::new(move |p| {
        if p.prefix != FINISH_PROMPT {
            return "Discussion:\n- x".into();
        }
        let mut n = n.lock().unwrap();
        *n += 1;
        if *n == 1 {
            first.into()
        } else {
            then.into()
        }
    })
}

#[test]
fn reask_for_a_missed_task() {
    // Decision 38: the body says Alex will draft the offer letter, the Tasks list lacks it: one
    // re-ask naming the line; the model's second reply lists it.
    let named = vec![said(30, "Alex", "I'll draft the offer letter at 140 base.")];
    let llm = first_then(
        "## offer\n- Alex will draft the offer letter at 140 base plus the signing bonus.\n\
         ## Tasks\n- None",
        // Decision 45 (a): the re-ask's reply is a patch, merged in code.
        "TASK: Alex | draft the offer letter at 140 base plus the signing bonus | -",
    );
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- offer"),
        "offer",
        &[],
        &named,
        5504,
    )
    .unwrap();
    let finals = requests(&llm, FINISH_PROMPT);
    assert_eq!(finals.len(), 2, "one re-ask");
    assert!(finals[1].suffix.starts_with(&finals[0].suffix));
    assert!(
        finals[1]
            .suffix
            .contains("- Alex will draft the offer letter at 140 base"),
        "{}",
        finals[1].suffix
    );
    assert_eq!(
        s.tasks,
        vec!["Alex: draft the offer letter at 140 base plus the signing bonus"]
    );
    assert_fits(&llm.calls(), 5504);
}

#[test]
fn reask_for_a_missing_date() {
    // Decision 38: the task is listed, but the body gives a day it lacks: one re-ask; the model's
    // second reply gives the day, and the listed task takes it.
    let named = vec![said(
        30,
        "Ravi",
        "I'll schedule Dana's final interview for Tuesday.",
    )];
    let notes = one("Discussion:\n- interview\nTasks:\n\
         TASK: Ravi | schedule Dana's final interview with the CTO | -");
    let llm = first_then(
        "## Other points\n- Ravi will schedule Dana's final interview for Tuesday.\n\
         ## Tasks\n- Ravi: schedule Dana's final interview with the CTO",
        "- TASK: Ravi | schedule Dana's final interview with the CTO | Tuesday",
    );
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 5504).unwrap();
    let finals = requests(&llm, FINISH_PROMPT);
    assert_eq!(finals.len(), 2, "one re-ask");
    assert!(finals[1]
        .suffix
        .contains("Ravi will schedule Dana's final interview for Tuesday"));
    assert_eq!(
        s.tasks,
        vec!["Ravi: schedule Dana's final interview with the CTO (Tuesday)"]
    );
}

#[test]
fn patch_fills_a_missing_heading() {
    // Decision 45 (a): the first reply lacks the user's "interview loop" heading; the patch writes
    // only that section, which goes in its place, before "offer". Nothing else is re-sent.
    let llm = first_then(
        "## candidates\n- Dana and Sam are in the final round.\n## offer\n- 140 base.\n\
         ## Tasks\n- None",
        "## interview loop\n- Two rounds, then a call with the CTO.",
    );
    let notes = "candidates\ninterview loop\noffer";
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), notes, &[], &[], 5504).unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 2, "one re-ask");
    let loop_at = s
        .markdown
        .find("## interview loop")
        .expect("heading merged");
    assert!(
        loop_at < s.markdown.find("## offer").unwrap(),
        "{}",
        s.markdown
    );
    assert!(
        s.markdown
            .contains("- Two rounds, then a call with the CTO."),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains(NOTHING_CAPTURED), "{}", s.markdown);
}

#[test]
fn patch_without_the_task_keeps_the_first_reply() {
    // A patch that finds nothing leaves the first reply (and the gap, for the planner's review).
    let named = vec![said(30, "Alex", "I'll draft the offer letter.")];
    let llm = first_then(
        "## offer\n- Alex will draft the offer letter.\n## Tasks\n- None",
        "Nothing more to add.",
    );
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- offer"),
        "offer",
        &[],
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 2, "one re-ask");
    assert!(s.markdown.contains("- Alex will draft the offer letter."));
    // Thorough mode (decision 38 amended): the re-ask found nothing, so the task is copied from the
    // body sentence, owner and wording as written there.
    assert_eq!(
        s.tasks,
        vec!["Alex: draft the offer letter"],
        "copied from the sentence: {:?}",
        s.tasks
    );
}
#[test]
fn reask_for_an_attributed_first_person_task() {
    // Seen on the model (app-check 18b, hiring-sync runs 1 and 3): the task is only in the body, as
    // "I'll … (Alex)" or "Alex agreed to …", and the list lacks it. Each is a re-ask; the patch's
    // TASK line puts it in the list.
    for body in [
        "- I'll draft the offer letter at 140 base plus the signing bonus (Alex)",
        "- Alex agreed to draft the offer letter at 140 base plus the signing bonus (Alex).",
    ] {
        let named = vec![said(30, "Alex", "I'll draft the offer letter at 140 base.")];
        let first: &'static str =
            Box::leak(format!("## offer\n{body}\n## Tasks\n- None").into_boxed_str());
        let llm = first_then(
            first,
            "TASK: Alex | draft the offer letter at 140 base plus the signing bonus | -",
        );
        let s = finish_ctx(
            &llm,
            ID,
            &one("Discussion:\n- offer"),
            "offer",
            &[],
            &named,
            5504,
        )
        .unwrap();
        let finals = requests(&llm, FINISH_PROMPT);
        assert_eq!(finals.len(), 2, "one re-ask for {body}");
        assert!(
            finals[1].suffix.contains(body.trim_start_matches("- ")),
            "{}",
            finals[1].suffix
        );
        assert_eq!(
            s.tasks,
            vec!["Alex: draft the offer letter at 140 base plus the signing bonus"],
            "{body}"
        );
    }
}

#[test]
fn no_reask_for_an_unattributed_first_person_line() {
    // "I'll …" with no "(Name)" names no owner, so it is no promise; nor is "I'll" by a non-speaker.
    // The meeting says the 140 (a figure no one said would be asked about: the figures check).
    let named = vec![said(30, "Alex", "Sure, the offer is 140 base.")];
    for body in [
        "- I'll draft the offer letter at 140 base.",
        "- I'll draft the offer letter at 140 base (Morgan)",
    ] {
        let first: &'static str =
            Box::leak(format!("## offer\n{body}\n## Tasks\n- None").into_boxed_str());
        let llm = first_then(first, "unused");
        finish_ctx(
            &llm,
            ID,
            &one("Discussion:\n- offer"),
            "offer",
            &[],
            &named,
            5504,
        )
        .unwrap();
        assert_eq!(
            requests(&llm, FINISH_PROMPT).len(),
            1,
            "no re-ask for {body}"
        );
    }
}
#[test]
fn tail_promise_triggers_patch() {
    // Planner #52 (hiring-sync run 3 in window 3): the day is only in the tail transcript, which goes
    // into the final request as it is. The summary lists the task without it: the tail line triggers
    // the patch, and the patch's TASK line gives the day.
    let named = vec![said(
        30,
        "Ravi",
        "I'll schedule Dana's final interview for Tuesday.",
    )];
    let llm = first_then(
        "## Other points\n- Dana still needs a final interview with the CTO (Ravi).\n\
         ## Tasks\n- Ravi: schedule Dana's final interview with the CTO",
        "TASK: Ravi | schedule Dana's final interview with the CTO | Tuesday",
    );
    let s = finish_ctx(&llm, ID, &[], "", &[], &named, 5504).unwrap();
    let finals = requests(&llm, FINISH_PROMPT);
    assert_eq!(finals.len(), 2, "one re-ask");
    let note = &finals[1].suffix[finals[0].suffix.len()..];
    assert!(
        note.contains("[00:30] Ravi: I'll schedule Dana's final interview for Tuesday."),
        "{note}"
    );
    assert_eq!(
        s.tasks,
        vec!["Ravi: schedule Dana's final interview with the CTO (Tuesday)"]
    );
}

#[test]
fn tail_question_is_not_a_promise() {
    // A question in the tail ("…, okay?", "Will you …?") promises nothing, and nor does a line
    // whose label is no speaker of this meeting.
    let named = vec![
        said(
            20,
            "Ravi",
            "I'll schedule Dana's final interview for Tuesday, okay?",
        ),
        said(30, "Lena", "Will you send the deck by Friday?"),
    ];
    let llm = first_then(
        "## Other points\n- Scheduling came up.\n## Tasks\n- None",
        "unused",
    );
    finish_ctx(&llm, ID, &[], "", &[], &named, 5504).unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 1, "no re-ask");
}

#[test]
fn patch_reply_over_cap_merges_complete_lines() {
    // Planner #52: the patch reply is capped at 300 tokens; only its complete lines merge, so the
    // line the cap cuts (Lena's) is not merged half-written.
    let named = vec![
        said(30, "Alex", "I'll draft the offer letter."),
        said(40, "Lena", "I'll update the job post today."),
    ];
    let then: &'static str = Box::leak(
        format!(
            "TASK: Alex | draft the offer letter | -\nTASK: Lena | update the job post {} | today\n",
            "and more ".repeat(150)
        )
        .into_boxed_str(),
    );
    let llm = first_then(
        "## Other points\n- Alex will draft the offer letter.\n\
         - Lena will update the job post today.\n## Tasks\n- None",
        then,
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    // The first ask found Alex's task (Lena's was cut), so it is asked again; the fake answers the
    // same, finds nothing new and the loop stops: three final requests (VB TR-L1).
    assert_eq!(
        requests(&llm, FINISH_PROMPT).len(),
        3,
        "a patch that found a task is asked again"
    );
    // Alex's task came in the patch; Lena's line was cut, so her task is copied from the body
    // sentence (thorough mode).
    assert_eq!(
        s.tasks,
        vec![
            "Alex: draft the offer letter",
            "Lena: update the job post today"
        ],
        "{:?}",
        s.tasks
    );
}

#[test]
fn unflagged_moment_bullet_dropped() {
    // Planner #52: an "Important moments" bullet whose time is no flag's is dropped; the flagged
    // one stays. With no flags at all, a section of invented moments goes.
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm = Fake::new(|_| {
        "## Overview\n- budget\n## Important moments\n- [05:00] Priya halved the travel budget.\n\
         - [04:10] Sam talked about lunch.\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[flag_at(300)],
        &named,
        5504,
    )
    .unwrap();
    assert!(
        s.markdown
            .contains("- [05:00] Priya halved the travel budget."),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("[04:10]"), "{}", s.markdown);
    let llm = Fake::new(|_| {
        "## Overview\n- budget\n## Important moments\n- [04:10] Sam talked about lunch.\n\
         ## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[],
        &named,
        5504,
    )
    .unwrap();
    assert!(!s.markdown.contains("Important moments"), "{}", s.markdown);
}
#[test]
fn no_reask_when_tasks_match() {
    // Every "will" line has its task and its date: no re-ask. "Will not" is no task.
    let named = vec![
        said(30, "Lena", "I'll update the job post today."),
        said(40, "Sam", "Sure."),
    ];
    let llm = first_then(
        "## Overview\n- Lena will update the job post with the remote option today.\n\
         - Sam is going to check the budget.\n- Sam will not travel in May.\n\
         ## Tasks\n- Lena: update the job post with the remote option (today)\n\
         - Sam: check the budget",
        "## Overview\n- unused",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 1, "nothing to re-ask");
    assert_eq!(
        s.tasks,
        vec![
            "Lena: update the job post with the remote option (today)",
            "Sam: check the budget (owner unsure)"
        ]
    );
}

/// d211 (vc-d207-resched-M1; it replaces "a rescheduled task keeps only the latest date"): no date
/// said in a meeting is dropped. A later window moves the date: the task lists both, in the order
/// they were said, the latest last; a repeat with no date adds none.
#[test]
fn d211_a_rescheduled_task_lists_both_dates_in_the_order_said() {
    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let notes = vec![
        Some("Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | Friday".to_string()),
        Some(
            "Discussion:\n- deck moved\nTasks:\nTASK: Priya | send the deck | Monday\n\
             TASK: Priya | send the deck | -"
                .to_string(),
        ),
    ];
    let s = finish_ctx(&llm, ID, &notes, "", &[], &[], 5504).unwrap();
    assert_eq!(s.tasks, vec!["Priya: send the deck (Friday, then Monday)"]);
}

/// d211: the same task said twice in one window with two dates is one task listing both, in the
/// order said (no claim that it was moved).
#[test]
fn d211_a_task_repeated_in_one_window_with_two_dates_lists_both() {
    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let notes = one(
        "Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | Friday\n\
         TASK: Priya | send the deck | Monday",
    );
    let s = finish_ctx(&llm, ID, &notes, "", &[], &[], 5504).unwrap();
    assert_eq!(s.tasks, vec!["Priya: send the deck (Friday, then Monday)"]);
}

/// d211: the same task found again in later windows: three dates are all listed in the order said,
/// and a date said twice is shown once.
#[test]
fn d211_a_task_found_again_across_windows_lists_each_date_once() {
    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let window = |when: &str| {
        Some(format!(
            "Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | {when}"
        ))
    };
    let notes = vec![
        window("Friday"),
        window("Friday"),
        window("Monday"),
        window("Wednesday"),
    ];
    let s = finish_ctx(&llm, ID, &notes, "", &[], &[], 5504).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Priya: send the deck (Friday, then Monday, then Wednesday)"]
    );
}

/// d211: a repeat that only says the same date again adds nothing: the date shows once.
#[test]
fn d211_a_repeat_with_the_same_date_shows_it_once() {
    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let notes = vec![
        Some("Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | Friday".to_string()),
        Some("Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | friday".to_string()),
    ];
    let s = finish_ctx(&llm, ID, &notes, "", &[], &[], 5504).unwrap();
    assert_eq!(s.tasks, vec!["Priya: send the deck (Friday)"]);
}

/// d211: a date said again after another is the latest said: it moves to the end, shown once.
#[test]
fn d211_a_date_said_again_after_another_is_the_latest() {
    let llm = Fake::new(|_| "## Overview\n- x\n## Tasks\n- None".into());
    let window = |when: &str| {
        Some(format!(
            "Discussion:\n- deck\nTasks:\nTASK: Priya | send the deck | {when}"
        ))
    };
    let notes = vec![window("Friday"), window("Monday"), window("Friday")];
    let s = finish_ctx(&llm, ID, &notes, "", &[], &[], 5504).unwrap();
    assert_eq!(s.tasks, vec!["Priya: send the deck (Monday, then Friday)"]);
}

/// M1(a), the live #11 meeting (0:28, one "Yeah."): a meeting too short for the model
/// (`too_little`) gets its summary from code. It says so, gives the lines as said and the flags at
/// their press times, and makes up nothing (no overview, no sentiment).
#[test]
fn too_short_a_meeting_is_said_as_it_was() {
    let named = vec![said(2, "You", "Yeah.")];
    let md = too_short(&named, &[flag_at(22)], "");
    assert!(md.contains("Too short to summarise"), "{md}");
    assert!(md.contains("[00:02] You: Yeah."), "{md}");
    assert!(md.contains("- [00:22]"), "the flag at its press time: {md}");
    assert!(
        !md.contains("## Overview") && !md.contains("sentiment"),
        "{md}"
    );
    assert!(too_little(&named));
    assert_eq!(word_count(&named), 1);
}

/// M1(a): the user's notes stay; with no speech it says no speech was recorded.
#[test]
fn too_short_keeps_the_notes_and_says_when_nothing_was_said() {
    let md = too_short(&[], &[], "Budget\nHiring");
    assert!(
        md.contains("## Your notes") && md.contains("Budget\nHiring"),
        "{md}"
    );
    assert!(md.contains("No speech was recorded"), "{md}");
    assert!(!md.contains("## Important moments"), "{md}");
}

/// M1(b), the live #11 meeting: every time under "Important moments" is a real flag time. A bullet
/// may keep its flag's time, but a time inside it that is no flag's is taken out (a made-up time
/// read as fact); the bullet itself stays.
#[test]
fn a_moment_never_names_a_time_that_is_no_flags() {
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm = Fake::new(|_| {
        "## Overview\n- budget\n## Important moments\n- [05:00] Priya halved the travel budget, first raised at [04:10].\n\
         ## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[flag_at(300)],
        &named,
        5504,
    )
    .unwrap();
    assert!(!s.markdown.contains("[04:10]"), "{}", s.markdown);
    assert!(
        s.markdown
            .contains("- [05:00] Priya halved the travel budget, first raised at."),
        "{}",
        s.markdown
    );
}

/// VB nit on M1(b): a flag's time written another way ("[5:00]" for 05:00) is the same moment. It
/// is kept, written as the flag's time, and not added a second time.
#[test]
fn a_flag_time_written_another_way_is_kept_once() {
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm = Fake::new(|_| {
        "## Overview\n- budget\n## Important moments\n- [5:00] Priya halved the travel budget.\n\
         ## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[flag_at(300)],
        &named,
        5504,
    )
    .unwrap();
    assert!(
        s.markdown
            .contains("- [05:00] Priya halved the travel budget."),
        "{}",
        s.markdown
    );
    assert_eq!(s.markdown.matches("[05:00]").count(), 1, "{}", s.markdown);
}

/// Decision 93 point 3: a meeting is too short for the model below 20 words or below 3 lines of
/// speech, a constant with a test on each side.
#[test]
fn too_short_is_under_20_words_or_3_lines() {
    let lines = |counts: &[usize]| -> Vec<Named> {
        counts
            .iter()
            .enumerate()
            .map(|(i, &n)| said(i as u64 * 10, "Sam", &words(n, "w")))
            .collect()
    };
    assert_eq!((TOO_SHORT_WORDS, TOO_SHORT_LINES), (20, 3));
    assert!(too_little(&lines(&[7, 6, 6])), "19 words over 3 lines");
    assert!(!too_little(&lines(&[7, 7, 6])), "20 words over 3 lines");
    assert!(too_little(&lines(&[20, 20])), "2 lines, however long");
    assert!(!too_little(&lines(&[30, 1, 1])));
}

/// Decision 93 point 4: "Important moments" holds the flagged moments only, each at its flag's
/// press time. A moment that names no flag (no time, or a time that is no flag's) is dropped.
#[test]
fn a_moment_that_is_no_flags_is_dropped() {
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm = Fake::new(|_| {
        "## Overview\n- budget\n## Important moments\n- [05:00] Priya halved the travel budget.\n\
         - Sam mentioned lunch.\n## Tasks\n- None"
            .into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[flag_at(300)],
        &named,
        5504,
    )
    .unwrap();
    assert!(!s.markdown.contains("lunch"), "{}", s.markdown);
    assert!(
        s.markdown
            .contains("- [05:00] Priya halved the travel budget."),
        "{}",
        s.markdown
    );
}

/// Decision 93 point 4: a time in the summary body is a real transcript line's start or a flag's
/// press time; any other is removed (the words around it stay).
#[test]
fn a_body_time_that_is_no_lines_is_removed() {
    let named = vec![
        said(100, "Sam", "Lunch first."),
        said(285, "Priya", "We cut the travel budget by half."),
    ];
    let llm = Fake::new(|_| {
        "## Overview\n- Priya cut travel at [04:45], agreed at [12:34].\n## Tasks\n- None".into()
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[],
        &named,
        5504,
    )
    .unwrap();
    assert!(
        s.markdown
            .contains("Priya cut travel at [04:45], agreed at."),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("[12:34]"), "{}", s.markdown);
}

/// Thorough summaries (CoS ruling 2): the length guide is in WORDS, always on:
/// about 550 for a meeting with enough said, else about 0.8 of the spoken words (never padded);
/// coverage beats length, so it is a guide and nothing cuts a summary to it.
#[test]
fn the_length_guide_is_550_words_or_0_8_of_the_spoken_words() {
    let said_words = |n: usize| vec![said(0, "Sam", &words(n, "w"))];
    assert_eq!(length_words(&said_words(688)), 550, "0.8 of 688 is 550");
    assert_eq!(length_words(&said_words(600)), 480);
    assert_eq!(length_words(&said_words(100)), 80);
    assert_eq!(
        length_words(&said_words(6)),
        5,
        "no floor: 0.8 of 6, rounded"
    );
    assert_eq!(length_words(&[]), 0);
}

/// The final request carries the guide, in words.
#[test]
fn the_final_request_carries_the_length_guide_in_words() {
    let named: Vec<Named> = (0..18)
        .map(|i| said(i * 10, "Sam", &format!("{} ok", words(8, "w"))))
        .collect();
    let n = length_words(&named);
    assert!(n > 0 && n <= word_count(&named), "{n}");
    let llm = echo();
    finish_ctx(&llm, ID, &[], "", &[], &named, 5504).unwrap();
    let last = final_request(&llm);
    assert!(
        last.suffix.contains(&format!("Length: about {n} words.")),
        "{}",
        last.suffix
    );
    assert!(!last.suffix.contains("characters."), "{}", last.suffix);
}

/// LF-M1 (CoS ruling): a final reply cut at its cap is kept, never dropped. Its complete lines
/// stay, the cut line goes, and a quiet line says the summary was cut short.
#[test]
fn a_cut_final_reply_is_kept_and_marked() {
    let named = vec![said(285, "Priya", "We cut the travel budget by half.")];
    let llm = Fake::new(|_| {
        "## Overview\n- alpha beta.\n- gamma delta epsilon zeta eta theta iota kappa lambda mu."
            .into()
    })
    .scripted(vec![Outcome::Truncated]);
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- budget"),
        "",
        &[],
        &named,
        recorded_ctx(),
    )
    .expect("a cut summary is kept");
    assert!(s.markdown.contains("- alpha beta."), "{}", s.markdown);
    assert!(
        !s.markdown.contains("gamma"),
        "the cut line goes: {}",
        s.markdown
    );
    assert!(s.markdown.contains("(summary cut short)"), "{}", s.markdown);
}

/// LF-M1: the final request asks for `FINISH_REPLY_TOKENS` (3072); chunk and merge requests keep
/// the queue's cap. The guide never asks for more than that reply holds.
#[test]
fn the_final_request_asks_for_a_longer_reply_and_the_guide_fits_it() {
    let llm = echo();
    let named: Vec<Named> = (0..40)
        .map(|i| said(i * 20, "Sam", &words(20, "w")))
        .collect();
    finish_ctx(&llm, ID, &[], "", &[], &named, recorded_ctx()).unwrap();
    let caps = llm.caps.lock().unwrap().clone();
    let calls = llm.calls();
    for (cap, (p, _)) in caps.iter().zip(&calls) {
        let want = (p.prefix == FINISH_PROMPT).then_some(FINISH_REPLY_TOKENS as u32);
        assert_eq!(*cap, want, "{}", &p.suffix[..40.min(p.suffix.len())]);
    }
    assert_eq!(FINISH_REPLY_TOKENS, 3072);
    let ninety: Vec<Named> = (0..90)
        .map(|m| said(m * 60 + 56, "Sam", &text_of("w", 2_000)))
        .collect();
    // 1000 words is about 6k characters: inside the 8.4k the reply holds, with room for the
    // facts the coverage pass adds.
    assert_eq!(
        length_words(&ninety),
        1000,
        "a very long meeting: the 1000-word ceiling"
    );
}

/// LF-M1: a 90-minute meeting still fits with the larger reply kept free: every final request's
/// estimate plus `FINISH_REPLY_TOKENS` is within the recorded context.
#[test]
fn a_90_minute_meeting_fits_with_the_reply_reserve() {
    let llm = echo();
    let named: Vec<Named> = (0..270)
        .map(|i| said(i * 20, "Sam", &words(25, "w")))
        .collect();
    let ctx = recorded_ctx();
    finish_ctx(&llm, ID, &[], "", &[], &named, ctx).unwrap();
    let last = final_request(&llm);
    let need = estimate(&last.prefix) + estimate(&last.suffix) + FINISH_REPLY_TOKENS;
    assert!(
        need <= ctx as usize,
        "the final request needs {need} of {ctx}"
    );
}

/// VB CUT-L1: a chunk reply cut at its cap (part of the meeting summarised short) also marks the
/// summary, so no part goes missing without a word.
#[test]
fn a_cut_chunk_marks_the_summary() {
    // Two windows: the first is rebuilt by a chunk request (cut), the last goes in the final.
    let named = vec![
        said(10, "Sam", "We should look at the budget first."),
        said(400, "Priya", "And then the hiring plan."),
    ];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- budget and hiring".into()
        } else {
            "Discussion:\n- alpha beta.\n- gamma delta epsilon zeta eta theta".into()
        }
    })
    .scripted(vec![Outcome::Truncated]);
    let s = finish_ctx(&llm, ID, &[], "", &[], &named, recorded_ctx()).unwrap();
    assert_eq!(
        llm.calls()[0].0.prefix,
        CHUNK_PROMPT,
        "the first request is the cut chunk"
    );
    assert!(s.markdown.contains("(summary cut short)"), "{}", s.markdown);
}

// ---- Thorough summaries: every figure, limit and named item is in the summary.
// Chunk notes carry FACT lines (like TASK lines); the code lists them for the final request, and a
// fact the summary lacks is added under "Other points" by the code, never dropped.

const CAP_FACT: &str =
    "Contractors must be kept under 25 thousand, as they come out of the 380 budget (Priya)";

/// Two windows of chunk notes, each with a Discussion and FACT lines, and a final reply that is
/// `reply`.
fn fact_meeting(reply: &'static str) -> (Fake, Vec<Option<String>>, Vec<Named>) {
    let named = vec![
        said(
            10,
            "Priya",
            "Contractors must be kept under 25 thousand, as they come out of the 380 budget.",
        ),
        said(20, "Alex", "The Port Ellery offsite cost 18 thousand."),
        said(310, "Lena", "Dana's recruiter asks 145 thousand."),
    ];
    let notes = vec![
        Some(format!(
            "Discussion:\n- budget\nFACT: {CAP_FACT}\nFACT: The Port Ellery offsite cost 18 thousand (Alex)\nTasks:\nTASK: none"
        )),
        Some(
            "Discussion:\n- hiring\nFACT: The Port Ellery offsite cost 18 thousand (Alex)\nFACT: Dana's recruiter asks 145 thousand (Lena)\nTasks:\nTASK: none"
                .to_string(),
        ),
    ];
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.to_string()
        } else {
            "Discussion:\n- x".into()
        }
    });
    (llm, notes, named)
}

#[test]
fn facts_come_out_of_the_notes_and_go_into_the_final_request_once_each() {
    let (llm, notes, named) = fact_meeting("## Overview\n- ok\n## Tasks\n- None");
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("Facts to include"), "{fin}");
    assert!(fin.contains(&format!("- {CAP_FACT}\n")), "{fin}");
    assert!(
        fin.contains("- Dana's recruiter asks 145 thousand (Lena)\n"),
        "{fin}"
    );
    assert_eq!(
        fin.matches("Port Ellery offsite").count(),
        1,
        "a repeat is listed once: {fin}"
    );
    assert!(
        !fin.contains("FACT:"),
        "facts go as a list, not inside the notes: {fin}"
    );
}

#[test]
fn a_fact_the_summary_lacks_is_added_under_other_points() {
    let (llm, notes, named) = fact_meeting(
        "## Overview\n- Budget and hiring\n## Decisions\n- Travel is halved\n## Tasks\n- None",
    );
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    let md = &s.markdown;
    assert!(md.contains(&format!("- {CAP_FACT}")), "{md}");
    assert!(
        md.contains("- The Port Ellery offsite cost 18 thousand (Alex)"),
        "{md}"
    );
    assert!(
        md.contains("- Dana's recruiter asks 145 thousand (Lena)"),
        "{md}"
    );
    let other = md.find("## Other points").expect("an Other points section");
    assert!(
        other < md.find("## Decisions").unwrap(),
        "before the closing sections: {md}"
    );
    assert!(other > md.find("## Overview").unwrap(), "{md}");
}

#[test]
// A fact needs 85% of its words in one bullet (dense 6-run): said in other words around the same key
// words it is not added again; a swapped key word ('wants' for 'asks') is another fact's wording.
fn a_fact_the_summary_has_in_other_words_is_not_added() {
    let (llm, notes, named) = fact_meeting(
        "## Overview\n- Budget and hiring\n## Other points\n\
         - Contractors must be kept under 25 thousand, they come out of the 380 budget\n\
         - Alex said the Port Ellery offsite cost 18 thousand\n\
         - Lena said Dana's recruiter asks 145 thousand\n## Tasks\n- None",
    );
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    let md = &s.markdown;
    assert_eq!(md.matches("25 thousand").count(), 1, "{md}");
    assert_eq!(md.matches("18 thousand").count(), 1, "{md}");
    assert_eq!(md.matches("145 thousand").count(), 1, "{md}");
    assert_eq!(md.matches("## Other points").count(), 1, "{md}");
}

#[test]
fn a_figure_in_the_wrong_place_does_not_cover_a_fact() {
    // "25 thousand" is in the summary, but about something else: the contractor cap is still missing.
    let (llm, notes, named) =
        fact_meeting("## Overview\n- Sam ordered 25 thousand leaflets\n## Tasks\n- None");
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert!(
        s.markdown.contains(&format!("- {CAP_FACT}")),
        "{}",
        s.markdown
    );
}

#[test]
fn facts_the_request_cannot_carry_are_still_added_in_code() {
    // Far more facts than the request has room for: the request says so and carries the first ones;
    // the code keeps the rest and adds each one the summary lacks.
    let named: Vec<Named> = (0..400)
        .map(|i| {
            said(
                5 + (i % 280) as u64,
                "Priya",
                &format!("Item number {i} costs {} thousand dollars.", 1000 + i),
            )
        })
        .collect();
    let many: Vec<String> = (0..400)
        .map(|i| {
            format!(
                "FACT: Item number {i} costs {} thousand dollars (Priya)",
                1000 + i
            )
        })
        .collect();
    let notes = vec![Some(format!(
        "Discussion:\n- budget\n{}\nTasks:\nTASK: none",
        many.join("\n")
    ))];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".to_string()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_fits(&llm.calls(), 8192);
    let fin = final_request(&llm).suffix;
    assert!(fin.contains("more facts: the app keeps them"), "{fin}");
    for i in [0usize, 150, 399] {
        assert!(
            s.markdown.contains(&format!(
                "- Item number {i} costs {} thousand dollars (Priya)",
                1000 + i
            )),
            "fact {i} missing"
        );
    }
}

/// A one-window meeting that said `said_lines`, whose chunk notes list `facts`, and whose final
/// reply is `reply`: the summary, and the fake (to see the final request).
fn fact_case(facts: &[&str], said_lines: &[&str], reply: &str) -> (Summary, Fake) {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, t)| said(10 + i as u64, "Alex", t))
        .collect();
    let lines: String = facts.iter().map(|f| format!("FACT: {f}\n")).collect();
    let notes = vec![Some(format!("Discussion:\n- x\n{lines}Tasks:\nTASK: none"))];
    let reply = reply.to_string();
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.clone()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    (s, llm)
}

// ---- Confirm gate on 23de5ef3 (CoS): a fact is never cut mid-sentence.

/// Jordan's fact from the dense meeting's run 1 (234 characters). The 200-character cap cut it to
/// "... so everything for", and the final model copied the cut fact as a task.
const JORDAN_FACT: &str = "Jordan will add the rule that everyone answers a few emails on launch day and anything uncertain goes to Sam to the launch plan today, together with the demo video and the email, so everything for March 3rd is in one document (Jordan)";

/// What the dense meeting said for `JORDAN_FACT` (29:00 and 29:12).
const JORDAN_SAID: [&str; 2] = [
    "Agreed. Everyone answers a few emails on launch day, and anything uncertain goes to Sam. Jordan, can you put that in the launch plan so people know it is expected?",
    "Yes, I will add it to the launch plan today, together with the demo video and the email, so everything for March 3rd is in one document.",
];

/// One sentence of `n` clauses, with no sentence end inside: far longer than any real fact.
fn runaway_sentence(n: usize) -> String {
    (0..n)
        .map(|i| format!("crate {i} goes to the north depot"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The facts listed in the final request: its "- " lines.
fn listed_facts(llm: &Fake) -> Vec<String> {
    final_request(llm)
        .suffix
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_long_real_fact_is_kept_whole() {
    let (s, llm) = fact_case(
        &[JORDAN_FACT],
        &JORDAN_SAID,
        "## Overview\n- Launch plan\n## Tasks\n- None",
    );
    let listed = listed_facts(&llm);
    assert!(
        listed.iter().any(|f| f == JORDAN_FACT),
        "listed whole: {listed:#?}"
    );
    assert!(
        s.markdown.lines().any(|l| l == format!("- {JORDAN_FACT}")),
        "added whole: {}",
        s.markdown
    );
    assert!(
        !s.markdown.contains("so everything for\n"),
        "{}",
        s.markdown
    );
}

#[test]
fn a_runaway_fact_with_no_sentence_end_is_left_out_not_cut() {
    let long = runaway_sentence(40);
    assert!(long.chars().count() > 1000, "{}", long.chars().count());
    let fact = format!("Kim said {long} (Kim)");
    let said_line = format!("Kim said {long}.");
    let (s, llm) = fact_case(
        &[fact.as_str()],
        &[said_line.as_str()],
        "## Overview\n- Depots\n## Tasks\n- None",
    );
    let listed = listed_facts(&llm);
    assert!(
        !listed.iter().any(|f| f.contains("north depot")),
        "no part of it is listed: {listed:#?}"
    );
    // The gate's symptom was a cut fact copied as a task (VB nit).
    assert!(
        !s.tasks.iter().any(|t| t.contains("north depot")),
        "{:?}",
        s.tasks
    );
}

#[test]
fn a_runaway_fact_is_cut_at_its_last_sentence_end() {
    let long = runaway_sentence(40);
    let fact = format!("Kim will email Ola at the quokka vendor today. Kim said {long} (Kim)");
    let said_lines = [
        "Kim will email Ola at the quokka vendor today.".to_string(),
        format!("Kim said {long}."),
    ];
    let said_lines: Vec<&str> = said_lines.iter().map(String::as_str).collect();
    let (s, llm) = fact_case(
        &[fact.as_str()],
        &said_lines,
        "## Overview\n- Depots\n## Tasks\n- None",
    );
    let listed = listed_facts(&llm);
    // VB L2: the cut takes the fact's end, where who said it is; it stays.
    assert!(
        listed
            .iter()
            .any(|f| f == "Kim will email Ola at the quokka vendor today (Kim)"),
        "kept up to its sentence end, with who said it: {listed:#?}"
    );
    assert!(
        !listed.iter().any(|f| f.contains("north depot")),
        "nothing past it: {listed:#?}"
    );
    assert!(
        !s.tasks.iter().any(|t| t.contains("north depot")),
        "{:?}",
        s.tasks
    );
}

// ---- Decision 110 (decision 115 point 3 reversed, the user: "keep every fact"): the app reads the
// meeting a second time, for facts and tasks only, in windows shifted by half a window.

/// Whether `p` is a second-reading request: not a chunk, merge or final one.
fn second_reading(p: &Prompt) -> bool {
    p.prefix != CHUNK_PROMPT && p.prefix != MERGE_PROMPT && p.prefix != FINISH_PROMPT
}

/// A meeting where Sam says `said_lines`, one a minute from 00:10, summarised as the app does
/// (`finish`, the recorded settings). Its chunk notes are `first`, its second reading gives `second`
/// and its final reply is `reply`.
fn two_readings(said_lines: &[&str], first: &str, second: &str, reply: &str) -> (Summary, Fake) {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, t)| said(10 + 60 * i as u64, "Sam", t))
        .collect();
    let (first, second, reply) = (first.to_string(), second.to_string(), reply.to_string());
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.clone()
        } else if second_reading(p) {
            second.clone()
        } else {
            first.clone()
        }
    });
    let s = finish(&llm, ID, &[], "", &[], &named).unwrap();
    (s, llm)
}

const NOOR_SAID: [&str; 3] = [
    "The designer role was filled last month.",
    "Noor Rahman accepted and starts on October 6.",
    "Mei, please order Noor a laptop by Friday.",
];

#[test]
fn the_second_reading_adds_a_fact_and_a_task_the_notes_missed() {
    let (s, llm) = two_readings(
        &NOOR_SAID,
        "Discussion:\n- The designer role was filled (Sam)\nFacts:\nFACT: none\nTasks:\nTASK: none",
        "Facts:\nFACT: Noor Rahman accepted the designer role and starts on October 6 (Sam)\n\
         Tasks:\nTASK: Mei | order a laptop for Noor | Friday",
        "## Overview\n- Hiring\n## Tasks\n- None",
    );
    assert!(
        llm.calls().iter().any(|(p, _)| second_reading(p)),
        "the meeting is read a second time"
    );
    assert!(
        s.markdown
            .contains("Noor Rahman accepted the designer role and starts on October 6"),
        "{}",
        s.markdown
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.contains("Mei") && t.contains("laptop")),
        "{:?}",
        s.tasks
    );
}

#[test]
fn the_second_reading_reads_windows_shifted_by_half() {
    // 13 minutes: the notes' windows end at 05:00 and 10:00; the second reading's at 02:30, 07:30
    // and 12:30, each read once.
    let lines: Vec<String> = (0..13)
        .map(|i| format!("Point number {i} is noted."))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, llm) = two_readings(
        &lines,
        "Discussion:\n- x",
        "Facts:\nFACT: none\nTasks:\nTASK: none",
        "## Overview\n- ok\n## Tasks\n- None",
    );
    let reads: Vec<String> = llm
        .calls()
        .into_iter()
        .map(|(p, _)| p)
        .filter(second_reading)
        .map(|p| p.suffix)
        .collect();
    assert_eq!(reads.len(), 3, "{reads:#?}");
    assert!(
        reads[0].contains("[02:10]") && !reads[0].contains("[03:10]"),
        "{reads:#?}"
    );
    assert!(
        reads[1].contains("[03:10]") && reads[1].contains("[07:10]"),
        "one part straddles 05:00: {reads:#?}"
    );
    assert!(
        reads[2].contains("[08:10]") && reads[2].contains("[12:10]"),
        "{reads:#?}"
    );
    for i in 0..13 {
        let stamp = format!("[{:02}:10]", i);
        assert_eq!(
            reads.iter().filter(|r| r.contains(&stamp)).count(),
            1,
            "{stamp} is read once"
        );
    }
}

#[test]
fn a_reworded_fact_or_task_of_the_second_reading_is_not_listed_twice() {
    let (s, llm) = two_readings(
        &[
            "The Port Ellery offsite cost 18 thousand.",
            "Mei will fix the payments retry bug by Thursday.",
        ],
        "Discussion:\n- budget\nFacts:\nFACT: The Port Ellery offsite cost 18 thousand (Sam)\n\
         Tasks:\nTASK: Mei | fix the payments retry bug | Thursday",
        "Facts:\nFACT: Sam reported that the offsite in Port Ellery came to roughly 18 thousand (Sam)\n\
         Tasks:\nTASK: Mei | get the payments retry bug fixed | Thursday",
        // The notes of the window open at stop don't list their tasks (the final request reads its
        // transcript): the final reply has the task, and the reworded one is not added to it.
        "## Overview\n- Budget\n## Tasks\n- Mei: fix the payments retry bug (Thursday)",
    );
    assert!(llm.calls().iter().any(|(p, _)| second_reading(p)));
    // VB L1: the second reading added nothing (not only that a merge hid it): its wording is
    // nowhere in the final request, and the one listed fact is the notes' own.
    let fin = final_request(&llm).suffix;
    assert!(!fin.contains("get the payments retry bug fixed"), "{fin}");
    assert!(!fin.contains("roughly"), "{fin}");
    let listed = listed_facts(&llm);
    let port_ellery: Vec<&String> = listed
        .iter()
        .filter(|f| f.contains("Port Ellery"))
        .collect();
    assert_eq!(
        port_ellery,
        ["The Port Ellery offsite cost 18 thousand (Sam)"],
        "{listed:#?}"
    );
    assert_eq!(
        s.markdown.matches("Port Ellery").count(),
        1,
        "{}",
        s.markdown
    );
    assert_eq!(
        s.tasks.iter().filter(|t| t.contains("retry")).count(),
        1,
        "{:?}",
        s.tasks
    );
}

/// VB L1b: the "the notes already have it" half of the second reading's filter on its own. The
/// line is in the meeting's own words (so the "the meeting said it" half lets it through), but the
/// notes have all of it: neither the fact nor the task is listed.
#[test]
fn a_line_of_the_second_reading_the_notes_already_have_is_not_added() {
    let (s, llm) = two_readings(
        &[
            "The Port Ellery offsite cost 18 thousand.",
            "Mei will fix the payments retry bug by Thursday.",
        ],
        "Discussion:\n- budget\nFacts:\nFACT: The Port Ellery offsite cost 18 thousand (Sam)\n\
         Tasks:\nTASK: Mei | fix the payments retry bug | Thursday",
        "Facts:\nFACT: Mei will fix the payments retry bug by Thursday (Sam)\n\
         Tasks:\nTASK: Mei | fix the payments retry bug | Thursday",
        "## Overview\n- Budget\n## Tasks\n- None",
    );
    assert!(llm.calls().iter().any(|(p, _)| second_reading(p)));
    let listed = listed_facts(&llm);
    assert!(
        !listed.iter().any(|f| f.contains("retry")),
        "neither the fact nor the task is listed: {listed:#?}"
    );
    assert!(
        !s.markdown
            .contains("Mei will fix the payments retry bug by Thursday (Sam)"),
        "{}",
        s.markdown
    );
}

#[test]
fn a_fact_of_the_second_reading_the_meeting_never_said_is_dropped() {
    let (s, llm) = two_readings(
        &NOOR_SAID,
        "Discussion:\n- hiring\nFacts:\nFACT: none\nTasks:\nTASK: none",
        "Facts:\nFACT: The Lisbon office lease costs 44 thousand a year (Sam)\nTasks:\nTASK: none",
        "## Overview\n- Hiring\n## Tasks\n- None",
    );
    assert!(llm.calls().iter().any(|(p, _)| second_reading(p)));
    assert!(!s.markdown.contains("Lisbon"), "{}", s.markdown);
    assert!(!s.markdown.contains("44"), "{}", s.markdown);
}

#[test]
fn finish_ctx_reads_the_meeting_once() {
    let named = vec![said(10, "Sam", "Noor Rahman starts on October 6.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".to_string()
        } else {
            "Discussion:\n- x".to_string()
        }
    });
    finish_ctx(&llm, ID, &[], "", &[], &named, 8192).unwrap();
    assert!(
        !llm.calls().iter().any(|(p, _)| second_reading(p)),
        "the fake-model tests' settings read once"
    );
}

/// VB TF-M1: a fact is covered by ONE bullet that has its figure and most of its words; a figure in
/// one bullet and a place name in another doesn't count.
#[test]
fn a_figure_in_another_bullet_does_not_cover_a_fact() {
    for reply in [
        "## Overview\n- Alex ordered 18 thousand leaflets; Port Ellery was shortlisted\n## Tasks\n- None",
        "## Overview\n- Alex ordered 18 thousand leaflets\n- Port Ellery was shortlisted\n## Tasks\n- None",
    ] {
        let (s, _) = fact_case(
            &["The Port Ellery offsite cost 18 thousand (Alex)"],
            &["The Port Ellery offsite cost 18 thousand."],
            reply,
        );
        assert!(
            s.markdown.contains("- The Port Ellery offsite cost 18 thousand (Alex)"),
            "{reply}: {}",
            s.markdown
        );
    }
}

/// VB TF-M1: a moment's time and a list number are not figures of a fact.
#[test]
fn a_time_or_a_list_number_is_not_a_figure() {
    let (s, _) = fact_case(
        &["The follow-up is on the 14th (Alex)"],
        &["The follow-up is on the 14th."],
        "## Overview\n- [14:05] Sam spoke about the follow-up\n14. Another point\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("- The follow-up is on the 14th (Alex)"),
        "{}",
        s.markdown
    );
}

/// VB lows: 25 thousand, 25,000 and 25k are one figure.
#[test]
fn a_figure_written_another_way_is_the_same_figure() {
    for said_as in ["25,000", "25k", "25 thousand"] {
        let reply = format!(
            "## Overview\n- Contractors must stay under {said_as} this quarter\n## Tasks\n- None"
        );
        let (s, _) = fact_case(
            &["Contractors must stay under 25 thousand (Priya)"],
            &["Contractors must stay under 25 thousand."],
            &reply,
        );
        assert_eq!(
            s.markdown.matches("Contractors must stay").count(),
            1,
            "{said_as}: {}",
            s.markdown
        );
    }
}

/// VB TF-M2 (the user's "no invented content" bar): a fact the chunk model made up, one whose figure or
/// whose words the transcript doesn't have, is dropped, never added to the summary or the request.
#[test]
fn a_fact_the_transcript_never_had_is_dropped() {
    let (s, llm) = fact_case(
        &[
            "The Zurich office costs 77 thousand (Sam)",
            "Contractors must stay under 99 thousand (Priya)",
            "Contractors must stay under 25 thousand (Priya)",
        ],
        &["Contractors must stay under 25 thousand."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    let fin = final_request(&llm).suffix;
    for made_up in ["Zurich", "99 thousand"] {
        assert!(!s.markdown.contains(made_up), "{}", s.markdown);
        assert!(!fin.contains(made_up), "{fin}");
    }
    assert!(
        s.markdown
            .contains("- Contractors must stay under 25 thousand (Priya)"),
        "{}",
        s.markdown
    );
}

/// VB lows: a fact was cut at about 200 characters. Confirm gate on 23de5ef3 (CoS): a fact under
/// the bound is kept whole (a runaway one past it: `a_runaway_fact_*`).
#[test]
fn a_long_fact_under_the_bound_is_kept_whole() {
    let long = format!("The budget notes say {}", words(120, "w"));
    assert!(long.chars().count() > 500, "{}", long.chars().count());
    let (s, _) = fact_case(
        &[long.as_str()],
        &[long.as_str()],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        s.markdown.lines().any(|l| l == format!("- {long}")),
        "added whole: {}",
        s.markdown
    );
}

/// VB lows: the window still open at stop goes into the final request as transcript, and its facts
/// are listed too (the chunk pass reads it for them).
#[test]
fn the_last_window_gives_facts_too() {
    let named = vec![
        said(10, "Priya", "The budget is on track."),
        said(310, "Lena", "Dana's recruiter asks 145 thousand."),
    ];
    // Window 0 has notes; window 1 (the open one) has none, so the final request carries it as it is.
    let notes = vec![
        Some("Discussion:\n- budget\nTasks:\nTASK: none".to_string()),
        None,
    ];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".to_string()
        } else {
            "Discussion:\n- hiring\nFACT: Dana's recruiter asks 145 thousand (Lena)\nTasks:\nTASK: none"
                .into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    let fin = final_request(&llm).suffix;
    assert!(
        fin.contains("Dana's recruiter asks 145 thousand."),
        "the tail transcript: {fin}"
    );
    assert!(
        fin.contains("- Dana's recruiter asks 145 thousand (Lena)\n"),
        "{fin}"
    );
    assert!(
        s.markdown
            .contains("- Dana's recruiter asks 145 thousand (Lena)"),
        "{}",
        s.markdown
    );
}

/// VB TT-L2: a fact is grounded in a few neighbouring lines of the transcript, not in the whole
/// meeting's bag of words: a figure from one place and words from another is no fact of the meeting.
#[test]
fn a_fact_recombined_from_far_apart_lines_is_dropped() {
    let mut said_lines: Vec<String> = vec!["The Port Ellery offsite was a good trip.".into()];
    said_lines.extend((0..10).map(|i| format!("Filler line number {i} about nothing much.")));
    said_lines.push("Ordering 18 thousand leaflets is too many.".into());
    let refs: Vec<&str> = said_lines.iter().map(String::as_str).collect();
    let (s, _) = fact_case(
        &["The Port Ellery offsite cost 18 thousand (Alex)"],
        &refs,
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        !s.markdown.contains("Port Ellery offsite cost"),
        "{}",
        s.markdown
    );
}

/// The other side of it: a fact made from two neighbouring lines is grounded.
#[test]
fn a_fact_from_two_neighbouring_lines_is_kept() {
    let (s, _) = fact_case(
        &["The Port Ellery offsite cost 18 thousand (Alex)"],
        &[
            "How much was the Port Ellery offsite?",
            "It cost 18 thousand in the end.",
        ],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- The Port Ellery offsite cost 18 thousand (Alex)"),
        "{}",
        s.markdown
    );
}

// ---- Thorough run, arm A findings (decision 106: speed does not matter for summaries).

/// The guide grows with a long meeting, up to 1000 words (CoS ruling): the 31-minute dense meeting
/// (about 4,500 spoken words) is guided to about 1000 words, a normal one stays at 550.
#[test]
fn the_length_guide_grows_for_a_long_meeting_up_to_1000_words() {
    let said_words = |n: usize| vec![said(0, "Sam", &words(n, "w"))];
    assert_eq!(
        length_words(&said_words(4_500)),
        990,
        "the dense 31-minute meeting"
    );
    assert_eq!(length_words(&said_words(2_500)), 550, "a normal meeting");
    assert_eq!(length_words(&said_words(3_000)), 660);
    assert_eq!(
        length_words(&said_words(30_000)),
        1000,
        "never more than 1000"
    );
}

/// A final reply cut at its cap that lacks a task is asked again (it was never asked again).
#[test]
fn a_cut_final_reply_that_lacks_a_task_is_asked_again() {
    let named = vec![said(30, "Alex", "I'll draft the offer letter.")];
    let llm = first_then(
        "## offer\n- Alex will draft the offer letter.\n- Sam agreed on the budget for the offer, \
         which also covers the signing bonus and more.\n## Tasks\n- None",
        "TASK: Alex | draft the offer letter | -",
    )
    .scripted(vec![Outcome::Truncated]);
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- offer"),
        "",
        &[],
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(
        requests(&llm, FINISH_PROMPT).len(),
        2,
        "a cut reply is asked again"
    );
    assert!(
        s.tasks.iter().any(|t| t.contains("draft the offer letter")),
        "{:?}",
        s.tasks
    );
}

/// A chunk reply cut at its cap is not lost from the cut on: the window is redone in two halves.
#[test]
fn a_chunk_reply_cut_at_its_cap_is_redone_in_halves() {
    let named: Vec<Named> = (0..6)
        .map(|i| said(10 + i, "Sam", &format!("Line number {i} was said here.")))
        .collect();
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            format!("Discussion:\n- notes of {} lines", p.suffix.lines().count())
        }
    })
    .scripted(vec![Outcome::Truncated]);
    let s = finish_ctx(&llm, ID, &[], "", &[], &named, recorded_ctx()).unwrap();
    let chunks = requests(&llm, CHUNK_PROMPT);
    assert_eq!(chunks.len(), 3, "the cut request, then each half");
    assert_eq!(chunks[1].suffix.lines().count(), 3);
    assert_eq!(chunks[2].suffix.lines().count(), 3);
    assert!(
        !s.markdown.contains("(summary cut short)"),
        "nothing was lost, so nothing is marked cut: {}",
        s.markdown
    );
}

/// A fact of under four words is a fragment, not a fact: never listed, never added.
#[test]
fn a_fact_of_under_four_words_is_not_listed_or_added() {
    let (s, llm) = fact_case(
        &["Eleven (Mei)", "We refunded all of them by hand (Mei)"],
        &["Eleven, and we refunded all of them by hand."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        !s.markdown.lines().any(|l| l.trim() == "- Eleven (Mei)"),
        "{}",
        s.markdown
    );
    assert!(!final_request(&llm).suffix.contains("- Eleven (Mei)\n"));
    assert!(
        s.markdown
            .contains("- We refunded all of them by hand (Mei)"),
        "{}",
        s.markdown
    );
}

/// A fact whose words and figures are all in a fuller fact is that fact: listed once.
#[test]
fn a_fact_inside_a_fuller_one_is_listed_once() {
    let (s, _) = fact_case(
        &[
            "Contractors stay under 25 thousand (Priya)",
            "Contractors must stay under 25 thousand, out of the 380 budget (Priya)",
        ],
        &["Contractors must stay under 25 thousand, out of the 380 budget."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert_eq!(
        s.markdown.matches("Contractors").count(),
        1,
        "{}",
        s.markdown
    );
    assert!(
        s.markdown.contains("out of the 380 budget"),
        "{}",
        s.markdown
    );
}

/// A task that says nothing ("Alex: -") is not a task.
#[test]
fn an_empty_task_is_not_a_task() {
    let named = vec![said(30, "Mei", "I will fix the bug by Thursday.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let notes = vec![Some(
        "Discussion:\n- x\nTASK: Alex | - | -\nTASK: Mei | fix the bug | Thursday".to_string(),
    )];
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Mei: fix the bug (Thursday)"],
        "{}",
        s.markdown
    );
}

// ---- VB on 565841f6 (TW-M1, TW-L1, TW-L2, TW-L3).

/// VB TW-M1: a wordier fact with fewer figures never replaces a terser one with more: the 40 stays.
#[test]
fn a_wordier_fact_with_fewer_figures_does_not_replace_one_with_more() {
    let (terse, wordy) = (
        "Cap 25 for pilot, 40 seats (Mei)",
        "The cap is 25 for the pilot (Mei)",
    );
    for order in [[terse, wordy], [wordy, terse]] {
        let (s, _) = fact_case(
            &order,
            &[
                "Cap 25 for pilot, 40 seats.",
                "The cap is 25 for the pilot.",
            ],
            "## Overview\n- ok\n## Tasks\n- None",
        );
        assert!(s.markdown.contains("40 seats"), "{order:?}: {}", s.markdown);
    }
}

/// VB TW-L3: grounding comes before the merge, so an embellished fuller fact (words the transcript
/// never had) cannot displace the grounded one and take both away.
#[test]
fn an_embellished_fuller_fact_does_not_displace_the_grounded_one() {
    let (s, _) = fact_case(
        &[
            "Dana is the clear front runner (Ravi)",
            "Dana is the clear front runner for the backend role, with a signing bonus, a relocation package, a company car, a parking spot, stock options, a gym membership and extra holiday (Ravi)",
        ],
        &["Dana is the clear front runner for the backend role."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("Dana is the clear front runner"),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("relocation"), "{}", s.markdown);
}

/// VB TW-L2: a three-word fact with a figure ("Cap is 5,000") is a fact, not a fragment.
#[test]
fn a_three_word_fact_with_a_figure_is_kept() {
    let (s, _) = fact_case(
        &["Cap is 5,000 (Sam)"],
        &["The cap is 5,000 for the pilot."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("- Cap is 5,000 (Sam)"),
        "{}",
        s.markdown
    );
}

/// VB TW-L1: a window whose every reply is cut is split only so far: at most 15 requests (three
/// levels of halving), not one per line.
#[test]
fn halving_a_cut_chunk_stops_after_three_levels() {
    let named: Vec<Named> = (0..16)
        .map(|i| said(10 + i, "Sam", &format!("Line number {i} was said here.")))
        .collect();
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok.\n- one two three four five six seven eight nine ten.\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- notes of the lines\n- more notes of the lines".into()
        }
    })
    .scripted(vec![Outcome::Truncated; 60]);
    finish_ctx(&llm, ID, &[], "", &[], &named, recorded_ctx()).unwrap();
    let chunks = requests(&llm, CHUNK_PROMPT).len();
    assert!(chunks <= 15, "{chunks} chunk requests");
    assert!(chunks > 1, "it did halve: {chunks}");
}

/// VB TW2-M1: a new fact that adds a word (a month, a place, a name) to one listed is not dropped as
/// "covered": the fuller one replaces it, in either order.
#[test]
fn a_fact_that_adds_a_month_is_not_dropped_as_covered() {
    let (old, new) = (
        "Grace joins the systems team (Alex)",
        "Grace joins the systems team in November (Alex)",
    );
    for order in [[old, new], [new, old]] {
        let (s, _) = fact_case(
            &order,
            &["Grace joins the systems team in November."],
            "## Overview\n- ok\n## Tasks\n- None",
        );
        assert!(s.markdown.contains("November"), "{order:?}: {}", s.markdown);
        assert_eq!(
            s.markdown.matches("Grace joins").count(),
            1,
            "{}",
            s.markdown
        );
    }
}

/// VB TW2-M1: two facts that differ in the person they name are two facts.
#[test]
fn a_fact_about_another_person_is_not_the_same_fact() {
    let (s, _) = fact_case(
        &[
            "Priya will present the budget deck Friday (Sam)",
            "Mei will present the budget deck Friday (Sam)",
        ],
        &[
            "Priya will present the budget deck Friday.",
            "Mei will present the budget deck Friday.",
        ],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("Priya will present"), "{}", s.markdown);
    assert!(s.markdown.contains("Mei will present"), "{}", s.markdown);
}

// ---- CoS ruling A (the arm A dense check): thorough coverage, merges that are not cut.

/// A bullet that has a fact's figure but not its key words ("reserved instance") does not cover it.
#[test]
fn a_bullet_without_the_facts_key_words_does_not_cover_it() {
    let (s, _) = fact_case(
        &["Reserved instance pricing with a three year commit saves 18 percent (Priya)"],
        &["Reserved instance pricing with a three year commit saves 18 percent."],
        "## Overview\n- Priya noted a three-year commit on the main cluster could save 18 percent\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("Reserved instance pricing"),
        "{}",
        s.markdown
    );
}

/// A bullet about someone else does not cover a fact about Dana: its names must all be in the bullet.
#[test]
fn a_bullet_without_the_facts_name_does_not_cover_it() {
    let (s, _) = fact_case(
        &["Dana is the clear front runner (Ravi)"],
        &["Dana is the clear front runner."],
        "## Overview\n- She is the clear front runner\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("Dana is the clear front runner"),
        "{}",
        s.markdown
    );
}

/// Tasks of one owner about the same thing, said a little differently, are one task.
#[test]
fn two_tasks_about_the_same_thing_are_merged_at_seventy_percent() {
    let notes = vec![Some(
        "Discussion:\n- x\nTASK: Ravi | update the interview guide for the pairing session | this week\nTASK: Ravi | update the interview guide notes | -"
            .to_string(),
    )];
    let named = vec![said(30, "Ravi", "I will update the guide.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
}

/// A merge reply cut at its cap is redone as its two halves, so the merge keeps what the cut would
/// have lost, and the summary is not marked cut.
#[test]
fn a_merge_reply_cut_at_its_cap_is_redone_in_halves() {
    let (chunks, named, flags) = two_hour_meeting();
    let notes = "1. budget\n2. hiring";
    let base = forgets_tasks();
    finish_ctx(&base, ID, &win(&chunks), notes, &flags, &named, 5504).unwrap();
    let llm = forgets_tasks().scripted(vec![Outcome::Truncated]);
    let s = finish_ctx(&llm, ID, &win(&chunks), notes, &flags, &named, 5504).unwrap();
    assert!(
        merges(&llm.calls()) >= merges(&base.calls()) + 2,
        "{} merges against {} without a cut",
        merges(&llm.calls()),
        merges(&base.calls())
    );
    assert!(
        !s.markdown.contains("(summary cut short)"),
        "{}",
        s.markdown
    );
}

/// VB TW3-M1: two tasks of one owner that differ in a name are two tasks.
#[test]
fn tasks_that_differ_in_a_name_are_two_tasks() {
    let notes = vec![Some(
        "Discussion:\n- x\nTASK: Alex | email Marta Kovacs about the EU terms | today\nTASK: Alex | email Jordan about the EU terms | -"
            .to_string(),
    )];
    let named = vec![said(30, "Alex", "I will email them.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
}

/// VB TW3-L2: a pronoun ("We") or a spoken number in a fact is not a name to find in the bullet: the
/// fact is covered by a bullet that says the same with the speaker named.
#[test]
fn a_pronoun_in_a_fact_is_not_a_name_to_find() {
    let (s, _) = fact_case(
        &["We refunded all of them by hand (Mei)"],
        &["We refunded all of them by hand."],
        "## Overview\n- Mei refunded all eleven by hand\n## Tasks\n- None",
    );
    assert_eq!(s.markdown.matches("refunded").count(), 1, "{}", s.markdown);
}

// ---- Dense check 2 (1d775199): a named three-word fact is a fact; the re-ask goes on while it helps.

/// "Omar withdrew yesterday" is 3 words and no figure, but it names a person: a fact, not a fragment.
#[test]
fn a_three_word_fact_that_names_someone_is_kept() {
    let (s, _) = fact_case(
        &["Omar withdrew yesterday (Ravi)"],
        &["Omar withdrew yesterday."],
        "## Overview\n- ok\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("- Omar withdrew yesterday (Ravi)"),
        "{}",
        s.markdown
    );
}

/// The patch re-ask is capped at 300 tokens, so a summary that lacks several tasks needs more than
/// one: it is asked again while each ask finds a task, until nothing is lacking.
#[test]
fn the_reask_repeats_while_it_finds_tasks() {
    let named = vec![
        said(30, "Alex", "I'll draft the offer letter."),
        said(40, "Mei", "I will fix the bug by Thursday."),
    ];
    let count = Arc::new(Mutex::new(0usize));
    let llm = Fake::new(move |p| {
        if p.prefix != FINISH_PROMPT {
            return "Discussion:\n- x".into();
        }
        let mut k = count.lock().unwrap();
        *k += 1;
        match *k {
            1 => "## offer\n- Alex will draft the offer letter.\n- Mei will fix the bug by Thursday.\n## Tasks\n- None".into(),
            2 => "TASK: Alex | draft the offer letter | -".into(),
            _ => "TASK: Mei | fix the bug | Thursday".into(),
        }
    });
    let s = finish_ctx(
        &llm,
        ID,
        &one("Discussion:\n- offer"),
        "",
        &[],
        &named,
        5504,
    )
    .unwrap();
    assert_eq!(
        requests(&llm, FINISH_PROMPT).len(),
        3,
        "the first, then one ask for each task"
    );
    assert!(
        s.tasks.iter().any(|t| t.contains("draft the offer letter")),
        "{:?}",
        s.tasks
    );
    assert!(
        s.tasks.iter().any(|t| t.contains("fix the bug")),
        "{:?}",
        s.tasks
    );
}

/// Dense check 3: the notes were cut in the middle (16,000 characters into the 4,500 the final request
/// holds) because a merge round did not shrink them. Each merge request now asks for a length that
/// fits beside the facts and tasks, so the merge compresses and the code has nothing to cut.
#[test]
fn merge_requests_ask_for_a_length_that_fits() {
    let (chunks, named, flags) = two_hour_meeting();
    let llm = forgets_tasks();
    finish_ctx(
        &llm,
        ID,
        &win(&chunks),
        "1. budget\n2. hiring",
        &flags,
        &named,
        5504,
    )
    .unwrap();
    let merges = requests(&llm, MERGE_PROMPT);
    assert!(!merges.is_empty());
    for p in merges {
        let words: usize = p
            .suffix
            .strip_prefix("Length: write at most ")
            .and_then(|r| r.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no length in the merge request: {}", &p.suffix[..60]));
        assert!((100..=900).contains(&words), "{words} words");
    }
}

// ---- CoS ruling A2 (decision 38 amended, thorough mode): a body promise the re-ask rounds could not
// turn into a task gets one copied from the sentence itself, with a named owner only.

/// The re-ask finds nothing, but the body says "Mei will fix the payments retry bug by Thursday": the
/// task is that sentence's own words.
#[test]
fn a_promise_the_reask_cannot_resolve_becomes_a_task_copied_from_the_sentence() {
    let named = vec![said(
        30,
        "Mei",
        "I will fix the payments retry bug by Thursday.",
    )];
    let llm = first_then(
        "## Overview\n- Mei will fix the payments retry bug by Thursday.\n## Tasks\n- None",
        "TASK: none",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Mei: fix the payments retry bug by Thursday"],
        "{}",
        s.markdown
    );
}

/// A promise whose sentence names no owner (not a speaker of the meeting) adds nothing.
#[test]
fn a_promise_without_a_named_owner_adds_no_task() {
    let named = vec![said(30, "Mei", "We should look at the payments retry bug.")];
    let llm = first_then(
        "## Overview\n- Someone will fix the payments retry bug by Thursday.\n## Tasks\n- None",
        "TASK: none",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// A promise whose task is already listed adds no second one.
#[test]
fn a_promise_that_has_its_task_adds_nothing() {
    let named = vec![said(
        30,
        "Mei",
        "I will fix the payments retry bug by Thursday.",
    )];
    let llm = first_then(
        "## Overview\n- Mei will fix the payments retry bug by Thursday.\n## Tasks\n- Mei: fix the payments retry bug (Thursday)",
        "unused",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Mei: fix the payments retry bug (Thursday)"],
        "{:?}",
        s.tasks
    );
}

/// VB TA2-M2: the copy stops where another speaker's promise starts, and drops the dangling "and".
#[test]
fn a_copied_task_stops_where_another_speakers_promise_starts() {
    let named = vec![
        said(30, "Mei", "I will fix the bug."),
        said(40, "Priya", "I will review it by Friday."),
    ];
    let llm = first_then(
        "## Overview\n- Mei will fix the bug, and Priya will review it by Friday.\n## Tasks\n- None",
        "TASK: none",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Mei: fix the bug", "Priya: review it by Friday"],
        "{:?}",
        s.tasks
    );
}

/// VB TA2-L1: a promise whose task is listed with another date is that task, not a second one.
#[test]
fn a_promise_whose_task_is_listed_with_another_date_adds_nothing() {
    let named = vec![said(30, "Mei", "I will fix the bug by Thursday.")];
    let llm = first_then(
        "## Overview\n- Mei will fix the bug by Thursday.\n## Tasks\n- Mei: fix the bug (Friday)",
        "unused",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert_eq!(s.tasks, vec!["Mei: fix the bug (Friday)"], "{:?}", s.tasks);
}

/// VB TA2-L2: "will be out" is a state and a question is no promise: neither becomes a task.
#[test]
fn a_state_or_a_question_is_not_copied_as_a_task() {
    let named = vec![said(30, "Mei", "I am away on Friday.")];
    let llm = first_then(
        "## Overview\n- Mei will be out on Friday.\n- Priya asked whether Mei will fix the bug by Thursday?\n## Tasks\n- None",
        "TASK: none",
    );
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

// ---- Sparse x6 (59e3eb3b): "At 10:02, Mei confirmed alignment with another party." was made up. A
// clock time in a summary line that the meeting never said takes the line out.

fn time_case(said_lines: &[&str], reply: &str) -> Summary {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, t)| said(10 + i as u64, "Mei", t))
        .collect();
    let reply = reply.to_string();
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.clone()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap()
}

/// A time the meeting never said (not bracketed) takes its line out; the other lines stay.
#[test]
fn a_clock_time_nobody_said_takes_its_line_out() {
    let s = time_case(
        &["We will look at the budget."],
        "## Overview\n- At 10:02, Mei confirmed alignment with another party.\n- The budget was discussed.\n## Tasks\n- None",
    );
    assert!(!s.markdown.contains("10:02"), "{}", s.markdown);
    assert!(!s.markdown.contains("alignment"), "{}", s.markdown);
    assert!(
        s.markdown.contains("The budget was discussed."),
        "{}",
        s.markdown
    );
}

/// A clock time the meeting said aloud stays.
#[test]
fn a_spoken_clock_time_stays() {
    let s = time_case(
        &["Let's meet at 10:30 on Friday."],
        "## Overview\n- The team will meet at 10:30 on Friday.\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("meet at 10:30"), "{}", s.markdown);
}

/// A time said in words ("nine forty five") is the time written 9:45: never dropped for being in words.
#[test]
fn a_time_said_in_words_stays() {
    for (said_line, written) in [
        ("We start at nine forty five.", "9:45"),
        ("The review is at three thirty tomorrow.", "3:30"),
        ("Call me at ten oh two.", "10:02"),
    ] {
        let reply = format!("## Overview\n- The point is at {written}.\n## Tasks\n- None");
        let reply: &'static str = Box::leak(reply.into_boxed_str());
        let (s, _) = figure_case(&[said_line], reply, "unused");
        assert!(s.markdown.contains(written), "{said_line}: {}", s.markdown);
    }
}

/// Two loose numbers on one transcript line are not a time: a made-up "10:02" is caught though a line says
/// "10 people and 2 rooms".
#[test]
fn two_loose_numbers_are_not_a_time() {
    let (s, _) = figure_case(
        &["We have 10 people and 2 rooms."],
        "## Overview\n- At 10:02, Mei confirmed alignment with another party.\n## Tasks\n- None",
        "- At 10:02, Mei confirmed alignment with another party.",
    );
    assert!(!s.markdown.contains("alignment"), "{}", s.markdown);
    assert!(!s.markdown.contains("10:02"), "{}", s.markdown);
}

/// A task with a time the meeting never said keeps the task, without the time.
#[test]
fn a_task_with_an_unsupported_time_keeps_the_task() {
    let notes = vec![Some(
        "Discussion:\n- x\nTASK: Priya | send the revised deck | 4:45 pm".to_string(),
    )];
    let named = vec![said(30, "Priya", "I will send the revised deck.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Priya: send the revised deck"],
        "{:?}",
        s.tasks
    );
}

/// A figure without a colon, and a bracketed moment, are not clock times: both stay.
#[test]
fn a_figure_without_a_colon_is_untouched() {
    let s = time_case(
        &["The budget is 10 thousand over 2 quarters."],
        "## Overview\n- The budget is 10 thousand over 2 quarters.\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains("10 thousand over 2 quarters"),
        "{}",
        s.markdown
    );
}

// ---- CoS ruling (the orchestrator's ship blocker, "never invent content"): every time, date and figure in
// a summary sentence must be in the meeting's own words. A sentence with one that is not is asked again
// (1-2 asks), then the item is stripped, and the rest stays only if the meeting said it too.

/// A one-window meeting that said `said_lines`, whose final replies are `first` and then `then`.
fn figure_case(said_lines: &[&str], first: &'static str, then: &'static str) -> (Summary, Fake) {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, t)| said(10 + i as u64, "Mei", t))
        .collect();
    let llm = first_then(first, then);
    let s = finish_ctx(&llm, ID, &one("Discussion:\n- x"), "", &[], &named, 5504).unwrap();
    (s, llm)
}

/// An unsupported date is stripped and the grounded rest stays.
#[test]
fn an_invented_date_is_stripped_and_the_grounded_rest_stays() {
    let (s, _) = figure_case(
        &["Mei sent the deck."],
        "## Overview\n- Mei sent the deck on March 14.\n## Tasks\n- None",
        "- Mei sent the deck on March 14.",
    );
    assert!(s.markdown.contains("Mei sent the deck."), "{}", s.markdown);
    assert!(!s.markdown.contains("March"), "{}", s.markdown);
}

/// A time that is not in the transcript is stripped from a sentence the meeting did say.
#[test]
fn an_unsupported_time_is_stripped_from_a_sentence_the_meeting_said() {
    let (s, _) = figure_case(
        &["The review meeting is set for tomorrow."],
        "## Overview\n- The review meeting is set for 3:30 pm tomorrow.\n## Tasks\n- None",
        "- The review meeting is set for 3:30 pm tomorrow.",
    );
    assert!(
        s.markdown
            .contains("The review meeting is set for tomorrow."),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("3:30"), "{}", s.markdown);
}

/// A sentence the meeting never said is dropped whole, not left with its time stripped.
#[test]
fn a_sentence_the_meeting_never_said_is_dropped_whole() {
    let (s, _) = figure_case(
        &["We will look at the budget."],
        "## Overview\n- At 10:02, Mei confirmed alignment with another party.\n- The budget was discussed.\n## Tasks\n- None",
        "- At 10:02, Mei confirmed alignment with another party.",
    );
    assert!(!s.markdown.contains("alignment"), "{}", s.markdown);
    assert!(!s.markdown.contains("10:02"), "{}", s.markdown);
    assert!(
        s.markdown.contains("The budget was discussed."),
        "{}",
        s.markdown
    );
}

/// The model's corrected line replaces the sentence when it is supported.
#[test]
fn a_reask_that_fixes_the_sentence_keeps_the_new_text() {
    let (s, llm) = figure_case(
        &["The review meeting is set for tomorrow."],
        "## Overview\n- The review meeting is set for 3:30 pm tomorrow.\n## Tasks\n- None",
        "- The review meeting takes place tomorrow.",
    );
    assert!(
        s.markdown
            .contains("The review meeting takes place tomorrow."),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("3:30"), "{}", s.markdown);
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 2, "one ask");
}

/// "$25,000" is "25 thousand", a year the meeting said stays, and a figure said in words ("eleven")
/// is the figure.
#[test]
fn a_figure_the_meeting_said_another_way_is_kept() {
    let (s, llm) = figure_case(
        &["The cap is 25 thousand.", "We launched in 2026.", "Eleven customers were refunded."],
        "## Overview\n- The cap is $25,000.\n- The launch was in 2026.\n- 11 customers were refunded.\n## Tasks\n- None",
        "unused",
    );
    assert!(s.markdown.contains("The cap is $25,000."), "{}", s.markdown);
    assert!(s.markdown.contains("in 2026"), "{}", s.markdown);
    assert!(
        s.markdown.contains("11 customers were refunded."),
        "{}",
        s.markdown
    );
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 1, "no ask");
}

/// VB TB-L1: a task with no name or figure is not "within" a named one just because it has nothing to
/// check: "send Jordan the deck today" and "send the deck to team today" are two tasks.
#[test]
fn a_nameless_task_is_not_the_same_as_a_named_one_of_equal_size() {
    let notes = vec![Some(
        "Discussion:\n- x\nTASK: Sam | send Jordan the deck today | -\nTASK: Sam | send the deck to team today | -"
            .to_string(),
    )];
    let named = vec![said(30, "Sam", "I will send the deck today.")];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
}

/// A figure worked out from two others (a sum) is not in the transcript: it is stripped.
#[test]
fn a_derived_figure_is_stripped() {
    let (s, _) = figure_case(
        &["The costs are 10 thousand and 5 thousand."],
        "## Overview\n- The costs are 10 thousand and 5 thousand, 15 thousand in all.\n## Tasks\n- None",
        "- The costs are 10 thousand and 5 thousand, 15 thousand in all.",
    );
    assert!(!s.markdown.contains("15 thousand"), "{}", s.markdown);
    assert!(
        s.markdown.contains("10 thousand and 5 thousand"),
        "{}",
        s.markdown
    );
}

// ---- VB round 5 (TF-M1 to TF-M3, TF-L1, TF-L4): the figures check.

/// TF-M3: a stripped last item gives its full stop back to the sentence.
#[test]
fn a_stripped_sentence_keeps_its_full_stop() {
    let (s, _) = figure_case(
        &["Mei sent the deck."],
        "## Overview\n- Mei sent the deck on March 14. The rest was fine.\n## Tasks\n- None",
        "- Mei sent the deck on March 14.",
    );
    assert!(
        s.markdown.contains("Mei sent the deck. The rest was fine."),
        "{}",
        s.markdown
    );
}

/// TF-M1: a corrected line that is not what the meeting said is not taken in its place; REMOVE with a
/// full stop is still REMOVE.
#[test]
fn a_reply_the_meeting_never_said_does_not_replace_the_sentence() {
    let (s, _) = figure_case(
        &["The review meeting is set for tomorrow."],
        "## Overview\n- The review meeting is set for 3:30 pm tomorrow.\n## Tasks\n- None",
        "- The review meeting is cancelled by order of the board.",
    );
    assert!(!s.markdown.contains("cancelled"), "{}", s.markdown);
    assert!(
        s.markdown
            .contains("The review meeting is set for tomorrow."),
        "{}",
        s.markdown
    );
}

/// TF-M1: "REMOVE." (any case, with punctuation) takes the sentence out.
#[test]
fn remove_with_punctuation_removes_the_sentence() {
    let (s, _) = figure_case(
        &["We will look at the budget."],
        "## Overview\n- At 10:02 the board confirmed the vendor.\n- The budget was discussed.\n## Tasks\n- None",
        "Remove.",
    );
    assert!(!s.markdown.contains("vendor"), "{}", s.markdown);
    assert!(!s.markdown.contains("Remove"), "{}", s.markdown);
    assert!(
        s.markdown.contains("The budget was discussed."),
        "{}",
        s.markdown
    );
}

/// TF-L1: a stripped figure takes the "by" before it.
#[test]
fn a_stripped_figure_takes_its_by_with_it() {
    let (s, _) = figure_case(
        &["Costs rose in the quarter."],
        "## Overview\n- Costs rose by 15% in the quarter.\n## Tasks\n- None",
        "- Costs rose by 15% in the quarter.",
    );
    assert!(!s.markdown.contains("by in"), "{}", s.markdown);
    assert!(
        s.markdown.contains("Costs rose in the quarter."),
        "{}",
        s.markdown
    );
}

/// TF-L4: "5 may attend" is not the 5th of May.
#[test]
fn a_may_that_is_a_verb_is_not_a_month() {
    let (s, llm) = figure_case(
        &["Priya said 5 may attend."],
        "## Overview\n- Priya said 5 may attend.\n## Tasks\n- None",
        "unused",
    );
    assert!(s.markdown.contains("5 may attend"), "{}", s.markdown);
    assert_eq!(requests(&llm, FINISH_PROMPT).len(), 1, "no ask");
}

/// VB on 50b800a7: a comma before the stripped last item does not stay in front of the full stop.
#[test]
fn a_comma_before_a_stripped_last_item_is_not_left_before_the_full_stop() {
    let (s, _) = figure_case(
        &["Mei sent the deck."],
        "## Overview\n- Mei sent the deck, on March 14.\n## Tasks\n- None",
        "- Mei sent the deck, on March 14.",
    );
    assert!(s.markdown.contains("Mei sent the deck."), "{}", s.markdown);
    assert!(!s.markdown.contains(",."), "{}", s.markdown);
}

// ---- Dense 6-run on 11b000d4, CoS ruling (3): ["reserved","18"] is missed in every run: the chunk model
// writes one FACT per sentence, so "save 18 percent" loses the thing it is about, named in the sentence
// before it. The chunk prompt says to take the subject from the sentence before, with an invented
// example that no meeting has.

/// The chunk prompt tells the model to take the subject of a figure from the sentence before when the
/// sentence with the figure does not name it, and shows how (an invented example).
#[test]
fn the_chunk_prompt_takes_a_figures_subject_from_the_sentence_before() {
    assert!(
        CHUNK_PROMPT.contains("take the name from the sentence before"),
        "the rule is missing from the chunk prompt"
    );
    assert!(
        CHUNK_PROMPT.contains("Orion hosting plan"),
        "the invented example is missing from the chunk prompt"
    );
}

// ---- Dense 6-run on 11b000d4, CoS rulings (2) and (4): a fact that says someone will do something is a
// promise too; a bullet that lost a key word of a fact does not cover it; the notes file.

/// A bullet that has most of a fact's words but lost a key one ("logistics") is not that fact said:
/// 7 of its 9 words is not enough, so the fact is added.
#[test]
fn a_bullet_that_lost_a_key_word_of_the_fact_does_not_cover_it() {
    let (s, _) = fact_case(
        &["Nina was strong on logistics planning but weak on the budget exercise (Omar)"],
        &["Nina was strong on logistics planning but weak on the budget exercise."],
        "## Overview\n- Omar noted that Nina was strong on planning but weak on budget\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("logistics"), "{}", s.markdown);
}

/// A bullet that says the whole fact in other words (8 of its 9 words) still covers it: no repeat.
#[test]
fn a_bullet_that_says_nearly_all_of_a_fact_still_covers_it() {
    let (s, _) = fact_case(
        &["Nina was strong on logistics planning but weak on the budget exercise (Omar)"],
        &["Nina was strong on logistics planning but weak on the budget exercise."],
        "## Overview\n- Omar noted that Nina was strong on logistics planning but weak on budget\n## Tasks\n- None",
    );
    assert_eq!(
        s.markdown.matches("Nina was strong").count(),
        1,
        "{}",
        s.markdown
    );
}

fn promise_case(facts: &[&str], tasks: &[&str], said_lines: &[&str]) -> Summary {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, t)| said(10 + i as u64, "Kim", t))
        .collect();
    let facts: String = facts.iter().map(|f| format!("FACT: {f}\n")).collect();
    let tasks: String = tasks.iter().map(|t| format!("TASK: {t}\n")).collect();
    let notes = vec![Some(format!("Discussion:\n- x\n{facts}Tasks:\n{tasks}"))];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- Kim wrote to the vendor.\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap()
}

/// A fact that says "Kim will ask the vendor ..." with no task covering it is copied as a task, as a
/// body promise is: the dense meeting's "ask legal" promise sat in a fact line and was never read.
#[test]
fn a_promise_in_a_fact_line_becomes_a_task_when_no_task_covers_it() {
    let s = promise_case(
        &["Kim will ask the vendor about the Berlin terms this week (Kim)"],
        &["Kim | email Ola at the vendor today and copy Sam | today"],
        &[
            "I will ask the vendor about the Berlin terms this week.",
            "I will email Ola at the vendor today and copy Sam.",
        ],
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Kim: ask the vendor about the Berlin terms")),
        "{:?}",
        s.tasks
    );
}

/// A fact that says what a listed task already says adds no second task.
#[test]
fn a_promise_in_a_fact_line_that_has_its_task_adds_nothing() {
    let s = promise_case(
        &["Kim will email Ola at the vendor today (Kim)"],
        &["Kim | email Ola at the vendor today and copy Sam | today"],
        &["I will email Ola at the vendor today and copy Sam."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
}

/// A fact that is not a promise adds no task.
#[test]
fn a_fact_that_is_no_promise_adds_no_task() {
    let s = promise_case(
        &["The Berlin terms say US only (Kim)"],
        &[],
        &["The Berlin terms say US only."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// The notes file (dense eval only): each chunk's notes, the facts and the tasks before the final
/// request, so a miss can be told apart: never written by the chunk, or lost later.
#[test]
fn the_notes_file_has_the_chunk_notes_the_facts_and_the_tasks() {
    let path =
        std::env::temp_dir().join(format!("whisper-notes-file-test-{}.md", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::env::set_var("WHISPER_SUMMARY_NOTES_FILE", &path);
    let named = vec![said(
        10,
        "Kim",
        "I will email Ola at the quokka vendor today.",
    )];
    let notes = vec![Some(
        "Discussion:\n- quokka notes of the chunk\nFACT: Kim will email Ola at the quokka vendor today (Kim)\nTasks:\nTASK: Kim | email Ola at the quokka vendor | today"
            .to_string(),
    )];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- ok\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    std::env::remove_var("WHISPER_SUMMARY_NOTES_FILE");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    assert!(text.contains("- quokka notes of the chunk"), "{text}");
    assert!(
        text.contains("Kim will email Ola at the quokka vendor today"),
        "{text}"
    );
    assert!(
        text.contains("Kim: email Ola at the quokka vendor (today)"),
        "{text}"
    );
    // CoS: how often a named item or figure of the meeting is missing from the final summary.
    assert!(
        text.contains("--- diagnostic:") && text.contains("transcript sentences"),
        "{text}"
    );
}

// ---- CoS ruling after the sparse x6 on 11b000d4 and VB TG-L1 (8b14bbd9).

/// The chunk prompt tells the model that a FACT line keeps every figure of its sentence (the sparse
/// meeting's "412 thousand against 380, so about 32 thousand over" came back without the 32).
#[test]
fn the_chunk_prompt_keeps_every_figure_of_a_fact_sentence() {
    assert!(
        CHUNK_PROMPT.contains("keeps every figure of its sentence"),
        "the rule is missing from the chunk prompt"
    );
}

/// VB TG-L1: a promise copied from a fact line (no date) and the same promise in the body ("by
/// Thursday") are one task, with the fuller wording: the date said in the body is not lost.
#[test]
fn a_promise_in_a_fact_and_in_the_body_is_one_task_with_the_date() {
    let named = vec![said(10, "Mei", "I will fix the login bug by Thursday.")];
    let notes = vec![Some(
        "Discussion:\n- x\nFACT: Mei will fix the login bug (Mei)\nTasks:\nTASK: none".to_string(),
    )];
    let llm = first_then(
        "## Overview\n- Mei will fix the login bug by Thursday.\n## Tasks\n- None",
        "TASK: none",
    );
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    assert_eq!(
        s.tasks,
        vec!["Mei: fix the login bug by Thursday"],
        "{:?}",
        s.tasks
    );
}

// ---- CoS ruling after the final gate on 83e9ce90: (A) a listed task adopts the fuller wording of the
// promise that matches it and two tasks about the same thing are one; (B) every figure the meeting said
// that the finished summary lacks is added as the meeting's own sentence.

/// The dense gate's "write that up as a ticket": a listed task that says "that" takes the wording of
/// the fact promise it is, and keeps its own date.
#[test]
fn a_listed_task_that_says_that_takes_the_fuller_promise_wording() {
    let s = promise_case(
        &["Kim will write up the password reset fix as a ticket and send it to Sam (Kim)"],
        &["Kim | write that up as a ticket and send it to Sam | today"],
        &["I will write up the password reset fix as a ticket and send it to Sam."],
    );
    assert_eq!(
        s.tasks,
        vec!["Kim: write up the password reset fix as a ticket and send it to Sam (today)"],
        "{:?}",
        s.tasks
    );
}

/// The dense gate's "update the guide": the same, with no name or figure in the task at all.
#[test]
fn a_listed_task_with_fewer_words_takes_the_fuller_promise_wording() {
    let s = promise_case(
        &["Kim will update the interview guide this week so the panel knows the new format (Kim)"],
        &["Kim | update the guide | this week"],
        &["I will update the interview guide this week so the panel knows the new format."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Kim: update the interview guide"),
        "{:?}",
        s.tasks
    );
    assert!(s.tasks[0].ends_with("(this week)"), "{:?}", s.tasks);
}

/// The dense gate's "ask legal": a promise with a word the listed task lacks ("legal") is its own
/// task, though most of its other words are in a longer task about the same terms.
#[test]
fn a_promise_with_a_word_the_listed_task_lacks_stays_a_task_of_its_own() {
    let s = promise_case(
        &["Kim will ask legal about the EU terms this week (Kim)"],
        &["Kim | email Marta Kovacs today and copy Jordan to ask about the EU terms this week | today"],
        &[
            "I will ask legal about the EU terms this week.",
            "I will email Marta Kovacs today and copy Jordan to ask about the EU terms this week.",
        ],
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
    assert!(s.tasks.iter().any(|t| t.contains("legal")), "{:?}", s.tasks);
    assert!(
        s.tasks.iter().any(|t| t.contains("Marta Kovacs")),
        "{:?}",
        s.tasks
    );
}

/// Two tasks of one owner with the same names and half the same other words are one task: the fuller
/// wording stays, and a date either has (a Lisbon-like pair: the same event, the same person to tell).
#[test]
fn two_tasks_with_the_same_names_and_half_the_words_are_one_task() {
    let s = promise_case(
        &[],
        &[
            "Kim | pick the two people for the Lisbon summit and send Ola the names | next week",
            "Kim | decide who goes to the Lisbon summit and send Ola the names | -",
        ],
        &["I will pick the two people."],
    );
    assert_eq!(
        s.tasks,
        vec!["Kim: pick the two people for the Lisbon summit and send Ola the names (next week) (owner unsure)"],
        "{:?}",
        s.tasks
    );
}

/// The other way round: the shorter task comes first and the fuller wording still wins.
#[test]
fn the_fuller_wording_wins_whichever_comes_first() {
    let s = promise_case(
        &[],
        &[
            "Kim | decide who goes to the Lisbon summit and send Ola the names | tomorrow",
            "Kim | pick the two people for the Lisbon summit and send Ola the names | -",
        ],
        &["I will pick the two people."],
    );
    assert_eq!(
        s.tasks,
        vec!["Kim: pick the two people for the Lisbon summit and send Ola the names (tomorrow) (owner unsure)"],
        "{:?}",
        s.tasks
    );
}

/// Two tasks about the same terms with other names are two tasks, in either order (VB TW3-M1).
#[test]
fn tasks_with_other_names_stay_apart_in_either_order() {
    let legal = "Kim | ask legal about the EU terms | this week";
    let email = "Kim | email Marta Kovacs and Jordan about the EU terms | today";
    for tasks in [[legal, email], [email, legal]] {
        let s = promise_case(&[], &tasks, &["I will ask legal."]);
        assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
    }
}

/// Two tasks of different owners are two tasks, though the words are the same.
#[test]
fn tasks_of_two_owners_stay_apart() {
    let s = promise_case(
        &[],
        &[
            "Kim | pick the two people for the Lisbon summit and send Ola the names | -",
            "Sam | pick the two people for the Lisbon summit and send Ola the names | -",
        ],
        &["I will pick the two people."],
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
}

/// A summary whose final reply is `reply`, for the lines Kim says (one per second).
fn figure_summary(lines: &[&str], reply: &str) -> Summary {
    let by: Vec<(&str, &str)> = lines.iter().map(|t| ("Kim", *t)).collect();
    figure_summary_by(&by, reply)
}

/// A summary whose final reply is `reply`, for the lines `(speaker, text)` said one per second.
fn figure_summary_by(lines: &[(&str, &str)], reply: &str) -> Summary {
    let named: Vec<Named> = lines
        .iter()
        .enumerate()
        .map(|(i, (who, t))| said(10 + i as u64, who, t))
        .collect();
    let notes = vec![Some("Discussion:\n- x\nTasks:\nTASK: none".to_string())];
    let reply = reply.to_string();
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.clone()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap()
}

/// Decision 224 (VB TH-L1): a summary that lacks 17 of the meeting's figures gets all 17 sentences
/// back, and the count fails the gate (more than `MAX_FIGURE_ADDS`); at 16 it passes.
#[test]
fn d224_every_figure_sentence_is_kept_and_more_than_16_fails_the_gate() {
    let reply = "## Overview\n- Kim went over the spending.\n## Tasks\n- None";
    for n in [MAX_FIGURE_ADDS, MAX_FIGURE_ADDS + 1] {
        let lines: Vec<String> = (0..n)
            .map(|i| format!("Line {i} came in {} percent under plan.", 10 + i))
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let s = figure_summary(&refs, reply);
        assert_eq!(s.figures_added, n, "{}", s.markdown);
        for line in &lines {
            assert_eq!(
                s.markdown.matches(line.as_str()).count(),
                1,
                "{line}\n{}",
                s.markdown
            );
        }
        let fail = too_many_figure_adds(&s);
        if n > MAX_FIGURE_ADDS {
            let why = fail.expect("more than 16 figure sentences added fails the gate");
            assert!(why.contains("17 figure sentences"), "{why}");
        } else {
            assert_eq!(fail, None, "{}", s.markdown);
        }
    }
}

/// The sparse gate's "32": the chunk model wrote the sentence without its last clause; the figure is
/// nowhere in the summary, so the meeting's own sentence is added under Other points, with its speaker.
#[test]
fn a_figure_the_summary_lacks_is_added_as_the_meeting_sentence() {
    let s = figure_summary(
        &["We spent 412 thousand against a plan of 380, so about 32 thousand over."],
        "## Overview\n- Kim went over the spending.\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("## Other points"), "{}", s.markdown);
    assert!(
        s.markdown.contains(
            "- Kim said: We spent 412 thousand against a plan of 380, so about 32 thousand over."
        ),
        "{}",
        s.markdown
    );
    // One sentence holds all three figures: it is added once.
    assert_eq!(s.markdown.matches("412").count(), 1, "{}", s.markdown);
}

/// A figure the summary has, in any bullet, is not added again.
#[test]
fn a_figure_the_summary_has_is_not_added() {
    let s = figure_summary(
        &["We spent 412 thousand against a plan of 380, so about 32 thousand over."],
        "## Overview\n- Spending was 412 thousand against 380, about 32 thousand over.\n## Tasks\n- None",
    );
    assert_eq!(s.markdown.matches("412").count(), 1, "{}", s.markdown);
    assert!(!s.markdown.contains("Kim said:"), "{}", s.markdown);
}

/// A figure said in words with a unit counts ("eighteen percent"); a bare small count does not ("two",
/// "5 chairs").
#[test]
fn a_spoken_figure_with_a_unit_is_added_and_a_small_count_is_not() {
    let s = figure_summary(
        &[
            "Reserved instances would save eighteen percent.",
            "We need two people and 5 chairs.",
        ],
        "## Overview\n- Kim talked about savings and the room.\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("eighteen percent"), "{}", s.markdown);
    assert!(!s.markdown.contains("chairs"), "{}", s.markdown);
}

/// Each missing figure is added once: a second sentence with the same figure adds nothing.
#[test]
fn a_figure_said_twice_is_added_once() {
    let s = figure_summary(
        &[
            "The budget is 380 thousand.",
            "Yes, the budget is 380 thousand for the quarter.",
        ],
        "## Overview\n- Kim went over the budget.\n## Tasks\n- None",
    );
    assert_eq!(s.markdown.matches("380").count(), 1, "{}", s.markdown);
}

/// The sentence before the one with the figure, from the same line of the same speaker, comes with it:
/// the figure's subject is in it ("We priced the Orion plan." before "...save about 32 thousand.").
#[test]
fn a_figure_sentence_comes_with_the_sentence_before_it_of_the_same_speaker() {
    let s = figure_summary(
        &["We priced the Orion plan. The two year term would save about 32 thousand over."],
        "## Overview
- Kim went over the plans.
## Tasks
- None",
    );
    assert!(
        s.markdown.contains(
            "- Kim said: We priced the Orion plan. The two year term would save about 32 thousand over."
        ),
        "{}",
        s.markdown
    );
}

/// A sentence of another speaker is not added with it.
#[test]
fn the_sentence_before_of_another_speaker_is_not_added() {
    let s = figure_summary_by(
        &[
            ("Ola", "We priced the Orion plan."),
            (
                "Kim",
                "The two year term would save about 32 thousand over.",
            ),
        ],
        "## Overview
- The team went over the plans.
## Tasks
- None",
    );
    assert!(
        s.markdown
            .contains("- Kim said: The two year term would save about 32 thousand over."),
        "{}",
        s.markdown
    );
    // Ola's sentence is never Kim's sentence before. Under the orchestrator's A' it may be added on its
    // own, as Ola's (a named item the summary lacks), but never in Kim's line.
    assert!(
        !s.markdown
            .lines()
            .any(|l| l.contains("Orion") && l.contains("32 thousand")),
        "{}",
        s.markdown
    );
    // VC vc-t7ap-L1: the added line itself, once, under Other points.
    let ola = "- Ola said: We priced the Orion plan.";
    assert_eq!(s.markdown.matches(ola).count(), 1, "{}", s.markdown);
    let other = s
        .markdown
        .find("## Other points")
        .expect("an Other points section");
    let at = s.markdown.find(ola).expect("Ola's line");
    let next = s.markdown[other + 1..]
        .find("\n## ")
        .map_or(s.markdown.len(), |i| other + 1 + i);
    assert!(other < at && at < next, "{}", s.markdown);
}

/// Two figure sentences in a row are each added once: the second does not repeat the first as its
/// "sentence before".
#[test]
fn a_sentence_added_for_its_figure_is_not_added_again_as_the_one_before() {
    let s = figure_summary(
        &["Rent is 4000 a month. The deposit is 9000 up front."],
        "## Overview
- Kim talked about the lease.
## Tasks
- None",
    );
    assert_eq!(
        s.markdown.matches("Rent is 4000").count(),
        1,
        "{}",
        s.markdown
    );
    assert!(s.markdown.contains("deposit is 9000"), "{}", s.markdown);
}

// ---- Orchestrator extension of the figure backstop (measured offline on the 83e9ce90 gate's summaries):
// a figure the summary has, in a bullet with no word of the sentence before it, still comes with that
// sentence ("save 18 percent" without "reserved instance").

/// "A three year commit would save 18 percent" is in a bullet; "reserved instance" is not: the pair is added.
#[test]
fn a_figure_in_a_bullet_without_its_subject_comes_with_the_sentence_before() {
    let s = figure_summary(
        &["I looked at the reserved instance pricing. A three year commit would save 18 percent."],
        "## Overview
- A three year commit would save 18 percent against what we pay.
## Tasks
- None",
    );
    assert!(
        s.markdown.contains(
            "- Kim said: I looked at the reserved instance pricing. A three year commit would save 18 percent."
        ),
        "{}",
        s.markdown
    );
}

/// A bullet that has a word of the sentence before ("reserved") covers the figure: nothing is added.
#[test]
fn a_figure_in_a_bullet_with_its_subject_adds_nothing() {
    let s = figure_summary(
        &["I looked at the reserved instance pricing. A three year commit would save 18 percent."],
        "## Overview
- Reserved instances: a three year commit would save 18 percent.
## Tasks
- None",
    );
    assert!(!s.markdown.contains("Kim said"), "{}", s.markdown);
}

/// A lead-in of fewer than three content words ("Noted.") is no subject: the figure is not paired.
#[test]
fn a_short_lead_in_is_not_paired_with_a_figure_the_summary_has() {
    let s = figure_summary(
        &["Noted. Contractors stay under 25 thousand."],
        "## Overview
- Kim went over the cap of 25 thousand for contractors.
## Tasks
- None",
    );
    assert!(!s.markdown.contains("Noted"), "{}", s.markdown);
}

/// A date word in a promise is not a word the listed task must have: "fix the bug by Thursday" is the
/// listed "fix the bug (Friday)" and does not make its wording fuller (VB TA2-L1 again).
#[test]
fn a_date_word_does_not_make_a_promise_fuller_than_its_listed_task() {
    let s = promise_case(
        &["Kim will fix the bug by Thursday (Kim)"],
        &["Kim | fix the bug | Friday"],
        &["I will fix the bug by Thursday."],
    );
    assert_eq!(s.tasks, vec!["Kim: fix the bug (Friday)"], "{:?}", s.tasks);
}

// ---- VB TH-M1, TH-M2, TH-L2 and the CoS ruling on pronoun tasks (after e6692cec).

/// VB TH-M1: one shared word of a two or three word remainder is not half a task: "send Marta the
/// budget" and "remind Marta about the budget" are two tasks (a task is never dropped, decision 34).
#[test]
fn tasks_that_share_one_word_besides_a_name_stay_two() {
    let s = promise_case(
        &[],
        &[
            "Kim | send Marta the budget | -",
            "Kim | remind Marta about the budget | -",
        ],
        &["I will send the budget."],
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
}

/// VB TH-M2: a listed task of one word ("send it") is not rewritten by a promise with another day.
#[test]
fn a_listed_task_of_one_word_keeps_its_wording_and_date() {
    let s = promise_case(
        &["Kim will send the invite to Marta on Monday (Kim)"],
        &["Kim | send it | Friday"],
        &["I will send the invite to Marta on Monday."],
    );
    assert_eq!(s.tasks, vec!["Kim: send it (Friday)"], "{:?}", s.tasks);
}

/// VB TH-M2: nor a listed task of two words when the promise says another day.
#[test]
fn a_promise_with_another_day_does_not_rewrite_a_listed_task() {
    let s = promise_case(
        &["Kim will send the invite to Marta on Monday (Kim)"],
        &["Kim | send the invite | Friday"],
        &["I will send the invite to Marta on Monday."],
    );
    assert_eq!(
        s.tasks,
        vec!["Kim: send the invite (Friday)"],
        "{:?}",
        s.tasks
    );
}

/// VB TH-L2: a sentence over the cap with its figure at the end is cut around the figure, not at its
/// start, so the figure is in the bullet.
#[test]
fn a_long_sentence_is_cut_around_its_figure() {
    let long = format!(
        "{}so in the end the total comes to 9000 dollars.",
        "alpha beta gamma delta epsilon ".repeat(14)
    );
    let s = figure_summary(
        &[long.as_str()],
        "## Overview
- Kim went over the totals.
## Tasks
- None",
    );
    assert!(s.markdown.contains("9000 dollars"), "{}", s.markdown);
}

/// A summary whose tasks are `tasks`, for the lines `(speaker, text)`.
fn context_case(lines: &[(&str, &str)], tasks: &[&str]) -> Summary {
    let named: Vec<Named> = lines
        .iter()
        .enumerate()
        .map(|(i, (who, t))| said(10 + i as u64, who, t))
        .collect();
    let tasks: String = tasks
        .iter()
        .map(|t| {
            format!(
                "TASK: {t}
"
            )
        })
        .collect();
    let notes = vec![Some(format!(
        "Discussion:
- x
Tasks:
{tasks}"
    ))];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview
- Kim wrote to the vendor.
## Tasks
- None"
                .into()
        } else {
            "Discussion:
- x"
            .into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap()
}

const SHEET: &str = "The Orion pricing sheet has errors in the totals.";

/// CoS: a task whose object is only "that" gets the sentence before the one it was said in, so the
/// subject sits in the task line.
#[test]
fn a_pronoun_task_gets_the_sentence_before_as_context() {
    let ask = format!("{SHEET} Kim, can you write that up as a ticket and send it to me?");
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Kim | write that up as a ticket and send it to Ola | today"],
    );
    assert_eq!(
        s.tasks,
        vec![format!(
            "Kim: write that up as a ticket and send it to Ola (today) (context: {SHEET})"
        )],
        "{:?}",
        s.tasks
    );
}

/// A task with a real object gets none.
#[test]
fn a_task_with_a_real_object_gets_no_context() {
    let ask = format!("{SHEET} Kim, can you write up the totals as a ticket and send it to me?");
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Kim | write up the totals as a ticket and send it to Ola | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// A previous sentence of fewer than three content words is no context.
#[test]
fn a_short_sentence_before_is_no_context() {
    let s = context_case(
        &[(
            "Sam",
            "Fine. Kim, can you write that up as a ticket and send it to me?",
        )],
        &["Kim | write that up as a ticket and send it to Ola | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// A sentence of another speaker's line is not the context.
#[test]
fn a_sentence_of_another_speakers_line_is_no_context() {
    let s = context_case(
        &[
            ("Ola", SHEET),
            (
                "Sam",
                "Kim, can you write that up as a ticket and send it to me?",
            ),
        ],
        &["Kim | write that up as a ticket and send it to Ola | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

// ---- Gate on 6a39ee59: the pronoun context was junk in 4 of 6 dense runs; run 5's promise sat in the
// chunk notes' Discussion lines only; a ranking sentence had no FACT line.

/// "tell them that ..." and "ask those ...": a pronoun that is not the thing talked about gets no
/// context, whatever the sentence before it.
#[test]
fn them_and_those_are_no_pronoun_object() {
    let s = context_case(
        &[(
            "Sam",
            "You are, Sam. Alex, can you tell them that in the kickoff?",
        )],
        &["Alex | tell them that in the kickoff | -"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
    let s = context_case(
        &[(
            "Sam",
            "Yes, I will tell the team leads this week. Alex, ask those with flights pencilled in to hold off.",
        )],
        &["Alex | ask those with flights pencilled in to hold off | this week"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The sentence before needs four content words once greetings, short answers and names are left out:
/// "You are, Sam." and "Yes, I will tell the team leads this week." are none.
#[test]
fn a_reply_before_a_pronoun_task_is_no_context() {
    let s = context_case(
        &[(
            "Sam",
            "You are, Sam. Kim, can you write that up as a ticket and send it to me?",
        )],
        &["Kim | write that up as a ticket and send it to Ola | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The real case still gets its context: the subject of "that" is in the sentence before.
#[test]
fn the_real_pronoun_task_keeps_its_context() {
    let ask = format!("{SHEET} Kim, can you write that up as a ticket and send it to me?");
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Kim | write that up as a ticket and send it to Ola | today"],
    );
    assert!(
        s.tasks[0].contains(&format!("(context: {SHEET})")),
        "{:?}",
        s.tasks
    );
}

/// A summary whose chunk notes have `bullets` as Discussion lines, for the lines `(speaker, text)`.
fn bullet_case(lines: &[(&str, &str)], bullets: &[&str], tasks: &[&str]) -> Summary {
    let named: Vec<Named> = lines
        .iter()
        .enumerate()
        .map(|(i, (who, t))| said(10 + i as u64, who, t))
        .collect();
    let bullets: String = bullets.iter().map(|b| format!("- {b}\n")).collect();
    let tasks: String = tasks.iter().map(|t| format!("TASK: {t}\n")).collect();
    let notes = vec![Some(format!("Discussion:\n{bullets}Tasks:\n{tasks}"))];
    let llm = Fake::new(|p| {
        if p.prefix == FINISH_PROMPT {
            "## Overview\n- The team went over the launch.\n## Tasks\n- None".into()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap()
}

/// Run 5 of the dense gate: "Alex will ask legal about the EU terms this week" was only a Discussion
/// line of the chunk notes; its task is copied from there, and no bullet is added to the summary.
#[test]
fn a_promise_in_a_discussion_line_becomes_a_task() {
    let s = bullet_case(
        &[("Alex", "I will ask legal about the EU terms this week.")],
        &["Alex will ask legal about the EU terms this week."],
        &[],
    );
    assert_eq!(
        s.tasks,
        vec!["Alex: ask legal about the EU terms this week"],
        "{:?}",
        s.tasks
    );
    // The task line only: no bullet for it is added to the summary.
    assert_eq!(s.markdown.matches("legal").count(), 1, "{}", s.markdown);
}

/// The Discussion line next to the Marta Kovacs email task: two tasks, as before.
#[test]
fn a_discussion_promise_stays_apart_from_the_email_task() {
    let s = bullet_case(
        &[
            ("Alex", "I will ask legal about the EU terms this week."),
            ("Alex", "I will email Marta Kovacs today and copy Jordan to ask about the EU terms this week."),
        ],
        &["Alex will ask legal about the EU terms this week."],
        &["Alex | email Marta Kovacs today and copy Jordan to ask about the EU terms | today"],
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
}

/// A Discussion line the meeting never said is not a promise to copy (the grounding test).
#[test]
fn an_ungrounded_discussion_promise_adds_nothing() {
    let s = bullet_case(
        &[("Alex", "We talked about the lunch menu.")],
        &["Alex will ask legal about the EU terms this week."],
        &[],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// Notes with no promise add no task.
#[test]
fn discussion_lines_with_no_promise_add_no_task() {
    let s = bullet_case(
        &[("Alex", "The terms say US only.")],
        &[
            "The terms say US only (Alex)",
            "Priya asked whether Mei will be out.",
        ],
        &[],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// The chunk prompt asks for a FACT line for a sentence that ranks, picks, recommends or decides.
#[test]
fn the_chunk_prompt_asks_for_a_fact_for_a_ranking_sentence() {
    assert!(
        CHUNK_PROMPT.contains("ranks, picks, recommends or decides"),
        "the rule is missing from the chunk prompt"
    );
}

// ---- VB TJ-L1 and the CoS ruling after the VB pass on beaa3a76: a Discussion line is a promise only when
// its owner is the one who promised, and a question or a reported request is none.

/// "Kim asked whether Mei will send the deck" is Kim's question, not a Mei task.
#[test]
fn a_discussion_question_makes_no_task() {
    let s = bullet_case(
        &[
            ("Kim", "I wonder whether Mei will send the deck on Friday."),
            ("Mei", "Not sure yet."),
        ],
        &["Kim asked whether Mei will send the deck."],
        &[],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// The owner and the other name swapped: the meeting said "Alex will email Nina", the notes say "Nina will
/// email Alex". No task.
#[test]
fn a_discussion_line_with_the_owner_swapped_makes_no_task() {
    let s = bullet_case(
        &[
            ("Alex", "I will email Nina about the contract today."),
            ("Nina", "Thanks."),
        ],
        &["Nina will email Alex about the contract today."],
        &[],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// The right owner, said in the first person: the task is copied.
#[test]
fn a_discussion_line_with_the_right_owner_copies() {
    let s = bullet_case(
        &[
            ("Alex", "I will email Nina about the contract today."),
            ("Nina", "Thanks."),
        ],
        &["Alex will email Nina about the contract today."],
        &[],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(s.tasks[0].starts_with("Alex:"), "{:?}", s.tasks);
}

/// The owner is the one asked: "Alex, can you ask legal ...", the notes say "Alex will ask legal ...".
#[test]
fn a_discussion_line_for_the_one_asked_copies() {
    let s = bullet_case(
        &[
            (
                "Sam",
                "Alex, can you ask legal about the EU terms this week?",
            ),
            ("Alex", "Yes."),
        ],
        &["Alex will ask legal about the EU terms this week."],
        &[],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(s.tasks[0].starts_with("Alex:"), "{:?}", s.tasks);
}

/// "confirm that the totals are final": "that" is no pronoun object there, it starts a clause.
#[test]
fn a_that_clause_is_no_pronoun_task() {
    let ask = format!("{SHEET} Kim, can you confirm that the totals are final?");
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Kim | confirm that the totals are final | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

// ---- Smoke on 0e0850d5 (CoS): "Alex agreed to this cut, and ..." was copied as the task "Alex: this cut,
// and ...". After "agreed to" a determiner means "to" is a preposition, not the start of a verb.

/// "Kim agreed to this cut, and ...": no task (the budget-review sentence of the smoke).
#[test]
fn agreed_to_a_noun_is_no_promise() {
    let s = promise_case(
        &["Kim agreed to this cut, and it was decided that internal offsites would move to video for the quarter (Kim)"],
        &[],
        &["Kim agreed to this cut, and it was decided that internal offsites would move to video for the quarter."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// "Kim agreed to send the deck by Friday": a verb comes next, the task is copied.
#[test]
fn agreed_to_a_verb_is_still_a_promise() {
    let s = promise_case(
        &["Kim agreed to send the deck by Friday (Kim)"],
        &[],
        &["I agreed to send the deck by Friday."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Kim: send the deck"),
        "{:?}",
        s.tasks
    );
}

/// "Kim is going to the offsite": a place, not a task.
#[test]
fn going_to_a_place_is_no_promise() {
    let s = promise_case(
        &["Kim is going to the offsite in Lisbon (Kim)"],
        &[],
        &["Kim is going to the offsite in Lisbon."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// A task line that starts with "this" is a broken sentence ("Alex: this reduction"): it is dropped.
#[test]
fn a_task_that_starts_with_this_is_dropped() {
    let s = promise_case(
        &[],
        &[
            "Kim | this reduction | -",
            "Kim | send the deck to Ola | Friday",
        ],
        &["Kim will send the deck to Ola on Friday."],
    );
    assert_eq!(
        s.tasks,
        vec!["Kim: send the deck to Ola (Friday)"],
        "{:?}",
        s.tasks
    );
}

// ---- VB TK-L1 and TK-L2 (CoS: take both before the re-smoke).

/// After "agreed to" a quantifier, a number or a possessive name starts a noun phrase: no task.
#[test]
fn agreed_to_a_quantity_or_a_possessive_is_no_promise() {
    for noun in [
        "some cuts in the travel budget",
        "each point on the list",
        "every change in the plan",
        "all of the options",
        "both offers",
        "3 hires in the second half",
        "three hires in the second half",
        "two options for the launch",
        "Dana's plan for the launch",
    ] {
        let said = format!("Kim agreed to {noun}.");
        let s = promise_case(&[&format!("{said} (Kim)")], &[], &[said.as_str()]);
        assert!(s.tasks.is_empty(), "{noun}: {:?}", s.tasks);
    }
}

/// "is going to both offsites": no task either.
#[test]
fn going_to_a_quantity_is_no_promise() {
    let said = "Kim is going to both offsites in May.";
    let s = promise_case(&[said], &[], &[said]);
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

/// A task that starts with "this" but has a verb right after keeps its place: "this needs sign-off".
#[test]
fn a_this_task_with_a_verb_is_kept() {
    let s = promise_case(
        &[],
        &["Kim | this needs sign-off from legal | Friday"],
        &["Kim will say this needs sign-off from legal by Friday."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Kim: this needs sign-off"),
        "{:?}",
        s.tasks
    );
}

/// The smoke's fragment, long: no verb cue right after "this".
#[test]
fn a_this_fragment_with_a_late_was_is_dropped() {
    let s = promise_case(
        &[],
        &["Kim | this cut, and it was decided that internal offsites would move to video | -"],
        &["Kim agreed to this cut, and it was decided that internal offsites would move to video."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

// ---- VB TL-L1 (CoS): a date phrase in front of the verb is no fragment.

/// "this week send the deck", "this Friday call Sam": a task with a day or a date word second is kept.
#[test]
fn a_task_with_a_leading_date_phrase_is_kept() {
    for what in [
        "this week send the deck to Ola",
        "this Friday call Sam about the quotes",
        "that afternoon call Sam about the quotes",
        "this month send the invoice",
    ] {
        let s = promise_case(
            &[],
            &[&format!("Kim | {what} | -")],
            &["Kim will send the deck to Ola this week and call Sam about the quotes."],
        );
        assert_eq!(s.tasks.len(), 1, "{what}: {:?}", s.tasks);
    }
}

/// The smoke's fragment stays dropped.
#[test]
fn a_this_cut_fragment_stays_dropped() {
    let s = promise_case(
        &[],
        &["Kim | this cut, and it was decided that internal offsites would move to video | -"],
        &["Kim agreed to this cut, and it was decided that internal offsites would move to video."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

// ---- Re-smoke on 6a9e382a (CoS, head for #16): "about 90 seconds" was missing next to "90 minute pairing
// session", and "Sam stated that he will get two contractor quotes by next Wednesday" gave no dated task.

/// A figure with a unit counts as present only with that unit: "90 seconds" is not "90 minutes".
#[test]
fn a_figure_with_another_unit_is_not_present() {
    let s = figure_summary(
        &["Marketing also wants a short demo video, about 90 seconds."],
        "## Overview@N- The pairing session is a single 90 minute session.@N## Tasks@N- None"
            .replace("@N", "\n")
            .as_str(),
    );
    assert!(
        s.markdown
            .contains("- Kim said: Marketing also wants a short demo video, about 90 seconds."),
        "{}",
        s.markdown
    );
}

/// The same figure with the same unit, written another way: nothing is added.
#[test]
fn a_figure_with_the_same_unit_adds_nothing() {
    for said in [
        "The demo video is about 90 seconds.",
        "The demo video is about 90 secs.",
        "The demo video is a 90-second clip.",
        "The demo video is about ninety seconds.",
    ] {
        let reply = format!("## Overview\n- {said}\n## Tasks\n- None");
        let s = figure_summary(
            &["Marketing also wants a short demo video, about 90 seconds."],
            &reply,
        );
        assert!(!s.markdown.contains("Kim said:"), "{said}: {}", s.markdown);
    }
}

/// A count of days or weeks the sentence has as a spoken number with no mark ("two weeks") is no figure
/// to keep: no sentence is added for it.
#[test]
fn a_small_spoken_duration_is_not_a_figure() {
    let s = figure_summary(
        &["It took me about two weeks to do."],
        "## Overview@N- Sam moved the jobs to the nightly batch.@N## Tasks@N- None"
            .replace("@N", "\n")
            .as_str(),
    );
    assert!(!s.markdown.contains("Kim said:"), "{}", s.markdown);
}

/// "Kim stated that she will get two contractor quotes by next Wednesday" gives the task, with its day.
#[test]
fn a_stated_promise_with_a_pronoun_becomes_a_task() {
    let s = promise_case(
        &["Kim stated that she will get two contractor quotes by next Wednesday (Kim)"],
        &[],
        &["I will get two contractor quotes by next Wednesday."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Kim: get two contractor quotes")
            && s.tasks[0].contains("Wednesday"),
        "{:?}",
        s.tasks
    );
}

/// The dateless listed task is replaced by the dated promise (it holds all of its words), not repeated.
#[test]
fn a_dated_stated_promise_replaces_a_dateless_listed_task() {
    let s = promise_case(
        &["Kim said she will get two contractor quotes by next Wednesday (Kim)"],
        &["Kim | get two contractor quotes | -"],
        &["I will get two contractor quotes by next Wednesday."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(s.tasks[0].contains("Wednesday"), "{:?}", s.tasks);
}

/// A listed task with another day keeps its day: the promise does not replace it.
#[test]
fn a_stated_promise_with_another_day_leaves_the_listed_task() {
    let s = promise_case(
        &["Kim said she will get two contractor quotes by next Wednesday (Kim)"],
        &["Kim | get two contractor quotes | Friday"],
        &["I will get two contractor quotes by next Wednesday."],
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(s.tasks[0].contains("Friday"), "{:?}", s.tasks);
}

/// "said she will not ..." and a question are no promise.
#[test]
fn a_stated_refusal_is_no_promise() {
    let s = promise_case(
        &["Kim said she will not send the deck (Kim)"],
        &[],
        &["I will not send the deck."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

// ---- VB TM-M1: "<Name> said that they will ..." may report someone else's promise.

/// "Kim mentioned that they will raise prices" where "they" is the vendor: no task for Kim.
#[test]
fn a_stated_promise_of_someone_else_is_no_task() {
    let s = promise_case(
        &["Kim mentioned that they will raise prices by 5 percent (Kim)"],
        &[],
        &["The vendor told me they will raise prices by 5 percent."],
    );
    assert!(s.tasks.is_empty(), "{:?}", s.tasks);
}

// ---- Option 1 (orchestrator, dense x2 smoke on 57bffcd0): speaker tags are tidied. Only a trailing
// tag that names a speaker or the task's owner may change; other words in brackets stay as they are,
// and a tag naming someone other than the task's owner is never dropped.

/// A one-window meeting of `said_lines` (speaker, words), whose chunk notes are `notes` and whose
/// final reply is `reply`: the summary, and the fake (to see the final request).
fn tag_case(said_lines: &[(&str, &str)], notes: &str, reply: &str) -> (Summary, Fake) {
    let named: Vec<Named> = said_lines
        .iter()
        .enumerate()
        .map(|(i, (who, t))| said(10 + i as u64, who, t))
        .collect();
    let notes = vec![Some(notes.to_string())];
    let reply = reply.to_string();
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply.clone()
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    (s, llm)
}

/// What the tag cases' meeting said: the dense meeting's lines that came back with junk tags.
const TAG_SAID: [(&str, &str); 6] = [
    (
        "Lena",
        "Two candidates said the interview process felt like a part time job.",
    ),
    ("Jordan", "Customer visits stay protected."),
    (
        "Priya",
        "The travel budget will be cut by half, from 60 thousand to 30.",
    ),
    ("Alex", "Alex agreed to keep Grace warm but quiet."),
    ("Mei", "Mei can shrink the staging environment on Fridays."),
    (
        "Sam",
        "Quotes from two agencies for contractors are needed by next Wednesday.",
    ),
];

/// The summary's bullets, without "- ".
fn bullets(md: &str) -> Vec<&str> {
    md.lines().filter_map(|l| l.strip_prefix("- ")).collect()
}

/// (a) "(<Lena>)" (the reread prompt's "(<who said it>)" copied), (b) ", (Jordan)" and (c)
/// "(Priya) (Priya)" on a fact of the notes: the fact is listed, and put in the summary, with one
/// plain tag.
#[test]
fn a_fact_s_speaker_tag_is_tidied() {
    let (s, llm) = tag_case(
        &TAG_SAID,
        "Discussion:\n- hiring\n\
         FACT: Two candidates said the interview process felt like a part time job (<Lena>)\n\
         FACT: Customer visits stay protected, (Jordan)\n\
         FACT: The travel budget will be cut by half, from 60 thousand to 30 (Priya) (Priya)\n\
         Tasks:\nTASK: none",
        "## Overview\n- Hiring\n## Tasks\n- None",
    );
    let want = [
        "Two candidates said the interview process felt like a part time job (Lena)",
        "Customer visits stay protected (Jordan)",
        "The travel budget will be cut by half, from 60 thousand to 30 (Priya)",
    ];
    let listed = listed_facts(&llm);
    let md = bullets(&s.markdown);
    for w in want {
        assert!(listed.iter().any(|f| f == w), "listed {w:?}: {listed:#?}");
        assert!(md.contains(&w), "in the summary {w:?}: {}", s.markdown);
    }
    for junk in ["(<", ", (", "(Priya) (Priya)"] {
        assert!(!s.markdown.contains(junk), "{junk:?} in {}", s.markdown);
        assert!(
            !listed.iter().any(|f| f.contains(junk)),
            "{junk:?} in {listed:#?}"
        );
    }
}

/// The final model's own lines get the same tidying: it copies tags from the notes.
#[test]
fn a_speaker_tag_the_final_reply_wrote_is_tidied() {
    let (s, _) = tag_case(
        &TAG_SAID,
        "Discussion:\n- hiring\nTasks:\nTASK: none",
        "## Overview\n- Alex agreed to keep Grace warm but quiet (<Alex>)\n\
         - Customer visits stay protected, (Jordan)\n\
         - Two candidates said the interview process felt like a part time job (Lena) (Lena)\n\
         ## Tasks\n- None",
    );
    let md = bullets(&s.markdown);
    for w in [
        "Alex agreed to keep Grace warm but quiet (Alex)",
        "Customer visits stay protected (Jordan)",
        "Two candidates said the interview process felt like a part time job (Lena)",
    ] {
        assert!(md.contains(&w), "{w:?}: {}", s.markdown);
    }
}

/// (c) on a task: a tag that names the task's owner says nothing "Owner:" doesn't, so it goes, and
/// a date after it stays: "Mei: ... (Mei) (Mei)" is "Mei: ...", "Sam: ... (Sam) (by next
/// Wednesday)" is "Sam: ... (by next Wednesday)".
#[test]
fn a_task_s_owner_tag_goes_and_its_date_stays() {
    let (s, _) = tag_case(
        &TAG_SAID,
        "Discussion:\n- costs\nTasks:\nTASK: none",
        "## Overview\n- Costs\n## Tasks\n\
         - Mei: shrink the staging environment on Fridays (Mei) (Mei)\n\
         - Sam: get quotes from two agencies for contractors (Sam) (by next Wednesday)\n\
         - Mei: give the contractors read only access to staging (Mei)",
    );
    let task = |start: &str| {
        s.tasks
            .iter()
            .find(|t| t.starts_with(start))
            .unwrap_or_else(|| panic!("{start:?}: {:?}", s.tasks))
            .clone()
    };
    let mei = task("Mei: shrink the staging environment on Fridays");
    assert!(!mei.contains("(Mei)"), "{mei}");
    let sam = task("Sam: get quotes from two agencies for contractors");
    assert!(!sam.contains("(Sam)"), "{sam}");
    assert!(sam.contains("(by next Wednesday)"), "{sam}");
    let access = task("Mei: give the contractors read only access to staging");
    assert!(!access.contains("(Mei)"), "{access}");
}

/// What must NOT change: words in brackets that name no speaker, two different speakers, a comma
/// before a bracket that names no speaker, and a task's tag naming someone other than its owner.
#[test]
fn a_bracket_that_is_no_speaker_tag_or_names_someone_else_stays() {
    let said_lines = [
        (
            "Priya",
            "The budget review moves to the third quarter, pending approval.",
        ),
        ("Alex", "Priya and I agreed the offsite moves to video."),
        ("Sam", "The vendor list stays as it is for now."),
        (
            "Jordan",
            "Who goes to DevSummit is still open, and Priya needs to know.",
        ),
        ("Sam", "The names go to Mei on Friday."),
    ];
    let facts = [
        "The budget review moves to the third quarter (pending approval)",
        "Priya and Alex agreed the offsite moves to video (Priya) (Alex)",
        "The vendor list stays as it is, (for now)",
    ];
    let notes = format!(
        "Discussion:\n- budget\n{}Tasks:\nTASK: none",
        facts
            .iter()
            .map(|f| format!("FACT: {f}\n"))
            .collect::<String>()
    );
    let (s, llm) = tag_case(
        &said_lines,
        &notes,
        "## Overview\n- Budget\n## Tasks\n\
         - Jordan: decide who goes to DevSummit and tell Priya (Priya)\n\
         - Sam: send the names to Mei (Mei) (Friday)",
    );
    let listed = listed_facts(&llm);
    for f in facts {
        assert!(
            listed.iter().any(|l| l == f),
            "listed as it was {f:?}: {listed:#?}"
        );
    }
    let jordan = s
        .tasks
        .iter()
        .find(|t| t.starts_with("Jordan: decide who goes to DevSummit"))
        .unwrap_or_else(|| panic!("{:?}", s.tasks));
    assert!(jordan.contains("tell Priya (Priya)"), "{jordan}");
    let sam = s
        .tasks
        .iter()
        .find(|t| t.starts_with("Sam: send the names to Mei"))
        .unwrap_or_else(|| panic!("{:?}", s.tasks));
    assert!(sam.contains("(Mei) (Friday)"), "{sam}");
}

// ---- Decision 134 (d): every task the code holds reaches the final summary whole, whatever the
// model does with a cut list (dense x2 smoke on 57bffcd0: "Lena: ask whether Dana need [more tasks:
// the app keeps them]").

/// `n` invoice tasks for Priya in the notes of the meeting's first window (the window open at stop
/// lists no tasks of its own), the meeting saying each invoice's number; `reply` makes the final
/// reply from the final request's text.
fn invoice_case(n: usize, reply: fn(&str) -> String) -> (Summary, Fake) {
    let mut named: Vec<Named> = (0..n)
        .map(|i| {
            said(
                5 + (i % 280) as u64,
                "Priya",
                &format!("Invoice number {i} is open."),
            )
        })
        .collect();
    named.push(said(320, "Sam", "That is all for today."));
    let tasks: String = (0..n)
        .map(|i| format!("TASK: Priya | check invoice number {i} for the vendor | -\n"))
        .collect();
    let notes = vec![Some(format!("Discussion:\n- invoices\nTasks:\n{tasks}"))];
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            reply(&p.suffix)
        } else {
            "Discussion:\n- x".into()
        }
    });
    let s = finish_ctx(&llm, ID, &notes, "", &[], &named, 8192).unwrap();
    (s, llm)
}

/// The "- " lines of the final request's "Tasks found so far:" list, and the list's whole text.
fn listed_tasks(request: &str) -> (Vec<String>, String) {
    let block = request
        .split("Tasks found so far:\n")
        .nth(1)
        .and_then(|r| r.split("\n\n").next())
        .unwrap_or_default()
        .to_string();
    let lines = block
        .lines()
        .filter(|l| l.starts_with("- "))
        .map(str::to_string)
        .collect();
    (lines, block)
}

/// Every one of the `n` invoice tasks is in the summary whole, and no task is a cut-off one.
fn assert_whole_invoices(s: &Summary, n: usize) {
    for i in 0..n {
        let whole = format!("Priya: check invoice number {i} for the vendor");
        assert!(
            s.tasks.iter().any(|t| t.starts_with(&whole)),
            "{whole:?} whole: {:?}",
            s.tasks
        );
    }
    for t in &s.tasks {
        assert!(!t.contains("[more"), "a request-only note in a task: {t}");
        if t.starts_with("Priya: check i") {
            assert!(t.contains("for the vendor"), "a cut-off task: {t}");
        }
    }
    assert!(!s.markdown.contains("[more tasks"), "{}", s.markdown);
}

/// The list is longer than the request has room for, and the model copies its last line and the
/// note after it into the summary (as it did with Lena's task). The request carries only whole
/// lines, and every task reaches the summary whole.
#[test]
fn a_task_list_cut_for_the_request_still_reaches_the_summary_whole() {
    let (s, llm) = invoice_case(300, |request| {
        let (lines, _) = listed_tasks(request);
        let last = lines.last().cloned().unwrap_or_default();
        format!("## Overview\n- Invoices\n## Tasks\n{last} [more tasks: the app keeps them]")
    });
    let fin = final_request(&llm).suffix;
    let (lines, block) = listed_tasks(&fin);
    assert!(
        block.contains("[more tasks: the app keeps them]"),
        "the list was cut: {block}"
    );
    for l in &lines {
        assert!(
            l.ends_with("for the vendor"),
            "the request cut a line: {l:?}"
        );
    }
    assert_whole_invoices(&s, 300);
}

/// The model cuts a listed task itself ("check inv"): that is no task of its own, and the whole one
/// stays.
#[test]
fn a_task_the_model_cut_short_is_no_task_and_the_whole_one_stays() {
    let (s, _) = invoice_case(3, |_| {
        "## Overview\n- Invoices\n## Tasks\n- Priya: check inv\n\
         - Priya: check invoice number 1 for the vendor"
            .to_string()
    });
    assert_whole_invoices(&s, 3);
    assert_eq!(s.tasks.len(), 3, "{:?}", s.tasks);
}

// ---- Decision 134: the long gate names each sentence the summary lacks. The names are for the
// evals' output only: the app logs the count, never the meeting's words.

/// A sentence with a figure or a named item the summary lacks is named; one the summary has is not,
/// and one with neither is not counted.
#[test]
fn the_diagnostic_names_each_sentence_the_summary_lacks() {
    let named = vec![said(
        10,
        "Priya",
        "Spending was 412 thousand. The office opens in Lisbon. We are fine.",
    )];
    let (absent, total) =
        absent_sentences("## Overview\n- Spending was 412 thousand (Priya)", &named);
    assert_eq!(total, 2, "{absent:?}");
    assert_eq!(absent, vec!["The office opens in Lisbon.".to_string()]);
}

// ---- VC vc-t7long-M1 (long gate on a3102ba5, dense run 3): the meeting asked "can you write that up
// as a ticket", and the model filled "that" from the owner's next line ("It is a small change"), so
// the task lost its subject. A task whose object the meeting said only as "that", "it" or "this"
// names it in the meeting's words: the sentence before the one that asked for it.

/// Sam asks Kim to write "that" up, where "that" is the sheet of the sentence before; Kim's reply calls
/// it a small change.
fn asked_for_that() -> String {
    format!("{SHEET} Kim, can you write that up as a ticket and send it to me?")
}

const REPLY: &str = "I will do that today. It is a small change, probably a day of work.";

/// The model's task says "the small change" where the meeting said "that": it gets the sentence before
/// the ask as its context, the thing "that" was.
#[test]
fn a_task_whose_object_the_meeting_said_as_that_gets_the_sentence_before() {
    let ask = asked_for_that();
    let s = context_case(
        &[("Sam", ask.as_str()), ("Kim", REPLY)],
        &["Kim | write up the small change as a ticket and send it to Sam | today"],
    );
    assert_eq!(
        s.tasks,
        vec![format!(
            "Kim: write up the small change as a ticket and send it to Sam (today) (context: {SHEET})"
        )],
        "{:?}",
        s.tasks
    );
}

/// A task that already names the thing in the meeting's words gets no context.
#[test]
fn a_task_that_names_what_that_was_gets_no_context() {
    let ask = asked_for_that();
    let s = context_case(
        &[("Sam", ask.as_str()), ("Kim", REPLY)],
        &["Kim | write up the Orion pricing sheet errors as a ticket and send it to Sam | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The ask was to someone else: a task of another owner with the same words gets no context from it.
#[test]
fn an_ask_to_someone_else_is_no_context() {
    let ask = asked_for_that();
    let s = context_case(
        &[("Sam", ask.as_str()), ("Kim", REPLY)],
        &["Ola | write up the small change as a ticket and send it to Sam | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The owner's own promise counts too: "I will write that up as a ticket" said by the owner.
#[test]
fn the_owner_s_own_that_gets_the_sentence_before() {
    let promise = format!("{SHEET} I will write that up as a ticket and send it to Sam.");
    let s = context_case(
        &[("Kim", promise.as_str())],
        &["Kim | write up the issue as a ticket and send it to Sam | -"],
    );
    assert!(
        s.tasks[0].contains(&format!("(context: {SHEET})")),
        "{:?}",
        s.tasks
    );
}

// ---- The orchestrator's A' (VC vc-t7long-M2 and M3, long gate on a3102ba5): a sentence of the meeting
// with a named item the summary lacks is added as the meeting said it, under Other points, at most
// `MAX_RESTORED` per summary; the model is measured before the backstop runs.

/// Alex's line: the ask, then a sentence that opens with "That" and names the Monday review.
const DECK_ASK: &str = "Can you send the revised deck to me by Friday?";
const WEEKEND: &str = "That gives me the weekend to read it before the review on Monday.";

/// A sentence that opens with a pronoun goes in with the sentence before it from the same line, so it
/// says what "That" is.
#[test]
fn a_sentence_with_a_name_the_summary_lacks_is_added_with_the_sentence_before() {
    let line = format!("{DECK_ASK} {WEEKEND}");
    let s = figure_summary_by(
        &[("Alex", line.as_str())],
        "## Overview\n- Alex wants the revised deck by Friday.\n## Tasks\n- None",
    );
    assert!(s.markdown.contains("## Other points"), "{}", s.markdown);
    assert!(
        s.markdown
            .contains(&format!("- Alex said: {DECK_ASK} {WEEKEND}")),
        "{}",
        s.markdown
    );
}

/// A sentence that opens with no pronoun goes in alone.
#[test]
fn a_sentence_with_a_name_the_summary_lacks_is_added_alone() {
    let s = figure_summary_by(
        &[(
            "Priya",
            "We went over the plan again. For what it is worth, most of that overspend was travel and the offsites in May.",
        )],
        "## Overview\n- Priya went over the plan.\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains(
            "- Priya said: For what it is worth, most of that overspend was travel and the offsites in May."
        ),
        "{}",
        s.markdown
    );
    assert!(
        !s.markdown.contains("We went over the plan again"),
        "{}",
        s.markdown
    );
}

/// Five such sentences: three are added (the first three the meeting said), never more.
#[test]
fn at_most_three_sentences_are_added() {
    let cities = ["Lisbon", "Porto", "Madrid", "Berlin", "Vienna"];
    let line: String = cities
        .iter()
        .map(|c| format!("The team met the partners in {c} last spring. "))
        .collect();
    let s = figure_summary_by(
        &[("Kim", line.trim_end())],
        "## Overview\n- Kim talked about the partners.\n## Tasks\n- None",
    );
    for c in &cities[..3] {
        assert!(s.markdown.contains(c), "{c}: {}", s.markdown);
    }
    for c in &cities[3..] {
        assert!(!s.markdown.contains(c), "{c}: {}", s.markdown);
    }
}

/// A sentence whose named items the summary has, and one with no named item, are not added: no chatter.
#[test]
fn a_covered_sentence_or_one_with_no_name_is_not_added() {
    let s = figure_summary_by(
        &[(
            "Kim",
            "The office opens in Lisbon. We are fine with that plan going forward.",
        )],
        "## Overview\n- The office opens in Lisbon.\n## Tasks\n- None",
    );
    assert!(!s.markdown.contains("Kim said"), "{}", s.markdown);
    assert!(!s.markdown.contains("## Other points"), "{}", s.markdown);
}

/// The model is measured before the backstop: the summary reports the sentences its model left out,
/// and the ones the backstop added.
#[test]
fn the_model_is_measured_before_the_backstop() {
    let cities = ["Lisbon", "Porto", "Madrid", "Berlin", "Vienna"];
    let line: String = cities
        .iter()
        .map(|c| format!("The team met the partners in {c} last spring. "))
        .collect();
    let s = figure_summary_by(
        &[("Kim", line.trim_end())],
        "## Overview\n- Kim talked about the partners.\n## Tasks\n- None",
    );
    assert_eq!(s.absent_before.len(), 5, "{:?}", s.absent_before);
    assert_eq!(
        s.restored,
        vec![
            "Kim said: The team met the partners in Lisbon last spring.".to_string(),
            "Kim said: The team met the partners in Porto last spring.".to_string(),
            "Kim said: The team met the partners in Madrid last spring.".to_string(),
        ]
    );
    let (after, _) = absent_sentences(&s.markdown, &[said(10, "Kim", line.trim_end())]);
    assert_eq!(after.len(), 2, "{after:?}");
}

// ---- The orchestrator's ruling on VC vc-t7ap-M1 (decision 144, option (a)): the cap counts the
// meeting's sentences, so a pronoun sentence and its lead-in cost 2. A lead-in the summary covers goes
// in only as that context, inside the same bullet. With 1 slot left, a sentence that needs its lead-in
// stays out (absent after, the gate run fails), and a later sentence that stands alone may take it.

/// Kim's sentences that each name a city the summary lacks; each stands alone.
fn city(c: &str) -> String {
    format!("The team met the partners in {c} last spring.")
}

/// The pair costs 2: one standalone sentence, then the pair, fill the 3; a later standalone stays out.
#[test]
fn a_pair_costs_two_of_the_three_sentences() {
    let pair = format!("{DECK_ASK} {WEEKEND}");
    let (lisbon, porto) = (city("Lisbon"), city("Porto"));
    let s = figure_summary_by(
        &[
            ("Kim", lisbon.as_str()),
            ("Alex", pair.as_str()),
            ("Kim", porto.as_str()),
        ],
        "## Overview\n- Alex wants the revised deck by Friday.\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains(&format!("- Kim said: {lisbon}")),
        "{}",
        s.markdown
    );
    assert!(
        s.markdown.contains(&format!("- Alex said: {pair}")),
        "{}",
        s.markdown
    );
    assert!(!s.markdown.contains("Porto"), "{}", s.markdown);
}

/// With 1 slot left the pair stays out, and the later standalone sentence takes the slot.
#[test]
fn with_one_slot_left_a_pair_stays_out_and_a_later_standalone_takes_it() {
    let pair = format!("{DECK_ASK} {WEEKEND}");
    let (lisbon, porto, madrid) = (city("Lisbon"), city("Porto"), city("Madrid"));
    let named = [
        ("Kim", lisbon.as_str()),
        ("Kim", porto.as_str()),
        ("Alex", pair.as_str()),
        ("Kim", madrid.as_str()),
    ];
    let s = figure_summary_by(
        &named,
        "## Overview\n- Alex wants the revised deck by Friday.\n## Tasks\n- None",
    );
    for c in [&lisbon, &porto, &madrid] {
        assert!(
            s.markdown.contains(&format!("- Kim said: {c}")),
            "{}",
            s.markdown
        );
    }
    assert!(!s.markdown.contains("Monday"), "{}", s.markdown);
    assert!(!s.markdown.contains("Alex said"), "{}", s.markdown);
}

/// A covered lead-in goes in only as the pronoun sentence's context: once, in that bullet.
#[test]
fn a_covered_lead_in_is_only_the_pronoun_sentence_s_context() {
    let pair = format!("{DECK_ASK} {WEEKEND}");
    let s = figure_summary_by(
        &[("Alex", pair.as_str())],
        "## Overview\n- Alex wants the revised deck by Friday.\n## Tasks\n- None",
    );
    assert_eq!(s.markdown.matches(DECK_ASK).count(), 1, "{}", s.markdown);
    assert_eq!(s.restored, vec![format!("Alex said: {pair}")]);
}

/// A lead-in that is absent itself is added once: the pronoun sentence joins its bullet, and the two
/// cost 2.
#[test]
fn an_absent_lead_in_and_its_pronoun_sentence_share_one_bullet() {
    let pair = format!("{DECK_ASK} {WEEKEND}");
    let s = figure_summary_by(
        &[("Alex", pair.as_str())],
        "## Overview\n- Alex talked about the deck.\n## Tasks\n- None",
    );
    assert_eq!(s.markdown.matches(DECK_ASK).count(), 1, "{}", s.markdown);
    assert_eq!(s.restored, vec![format!("Alex said: {pair}")]);
}

// ---- Decision 151 (a), the long gate on 4502c3a9: an uncertain match gives a task NO context line (a
// wrong line is worse than none). The ask must be to the task's owner (an ask that names another
// person is that person's), at least 2 of its words besides the verb must be in the task, its object
// must be "that" or "this" (they point at what was just said; "it" can point anywhere), an owner's own
// line must say "I" or "we" before the verb, and two asks with other sentences before them leave it
// open.

/// Sam's line of the dense meeting (11:55): the password reset sentence, then the ask to Mei.
const RESET: &str = "The password reset emails are about a fifth of the volume, and most of them are people who simply cannot find the link.";

fn reset_ask() -> String {
    format!(
        "That would be great. {RESET} Mei, can you write that up as a ticket and send it to me?"
    )
}

/// Must not change: Mei's task (dense r4) still gets the sentence before the ask.
#[test]
fn d151_the_owner_s_ask_still_gets_the_sentence_before() {
    let ask = reset_ask();
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Mei | write up the small change as a ticket and send it to Sam | today"],
    );
    assert_eq!(
        s.tasks,
        vec![format!(
            "Mei: write up the small change as a ticket and send it to Sam (today) (context: {RESET})"
        )],
        "{:?}",
        s.tasks
    );
}

/// Sam's own task gets nothing from his ask to Mei: the ask names Mei, so it is hers.
#[test]
fn d151_an_ask_that_names_another_person_is_no_context_for_the_speaker() {
    let ask = reset_ask();
    let s = context_case(
        &[("Sam", ask.as_str())],
        &["Sam | send Mei the names of the contractors | -"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The verb alone is not a match: "send that to you" has no word of the task but "send".
#[test]
fn d151_the_verb_alone_is_no_match() {
    let line = format!("{SHEET} I will send that to you.");
    let s = context_case(
        &[("Sam", line.as_str())],
        &["Sam | send Kim the names of the contractors | -"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// "it" can point anywhere (dense r2, Lena): her own "I will keep it to the offer" gets no context.
#[test]
fn d151_an_it_object_gets_no_context() {
    let line = "Understood, no promises about dates. I will keep it to the offer and the remote option and let her ask the rest.";
    let s = context_case(
        &[("Lena", line)],
        &["Lena | keep the discussion limited to the offer and the remote option and let her ask the rest | -"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// The owner asking "can you" asks someone else: no context for the owner's task.
#[test]
fn d151_the_owner_asking_someone_else_is_no_context() {
    let line = format!("{SHEET} Can you write that up as a ticket and send it to me?");
    let s = context_case(
        &[("Sam", line.as_str())],
        &["Sam | write up the small change as a ticket and send it to Kim | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// Two asks that match as well, with other sentences before them: which one it was is open, so none.
#[test]
fn d151_two_asks_with_other_sentences_before_are_no_context() {
    let first = format!("{SHEET} Kim, can you write that up as a ticket and send it to me?");
    let second = "The Vega budget is missing two rows of travel costs. Kim, can you write that up as a ticket and send it to me?";
    let s = context_case(
        &[("Sam", first.as_str()), ("Ola", second)],
        &["Kim | write up the small change as a ticket and send it to Sam | today"],
    );
    assert!(!s.tasks[0].contains("context"), "{:?}", s.tasks);
}

/// Decision 151: a saved summary's task line (its old context taken off) gives the context the app
/// would add now, so the fix can be replayed on saved runs.
#[test]
fn d151_a_shown_task_line_replays_its_context() {
    let ask = reset_ask();
    let named = vec![said(10, "Sam", &ask)];
    assert_eq!(
        context_of_task_line(
            "Mei: write up the small change as a ticket and send it to Sam (today) (context: an old one)",
            &named
        ),
        Some(RESET.to_string())
    );
    assert_eq!(
        context_of_task_line(
            "Sam: send Mei the names of the contractors (right after the follow-up on the 14th) (context: an old one)",
            &named
        ),
        None
    );
}

// ---- Decision 152 (option 1, VC vc-t7long2-M2): a summary that names the wrong person is worse than
// one that misses a detail. A task the owner asked a named person to do is that person's; a role the
// speaker gave someone else ("you will be ...") is not the speaker's. A wrong line goes only when the
// right one is in the summary or is put back in the same step; when two people could be meant, nothing
// changes and the case is printed. These meetings are not in the evals (decision 110).

/// The summary of `lines`, with the notes' `tasks` ("Who | what | when") and the final model's `md`.
fn people_case(lines: &[(&str, &str)], tasks: &[&str], md: &str) -> Summary {
    people_case_with_flags(lines, tasks, md, &[])
}

/// `people_case` with the meeting's `flags`: a model's "Important moments" line stays only at a flag's
/// time (decision 93, `unflagged_moment_bullet_dropped`).
fn people_case_with_flags(
    lines: &[(&str, &str)],
    tasks: &[&str],
    md: &str,
    flags: &[Flag],
) -> Summary {
    let named: Vec<Named> = lines
        .iter()
        .enumerate()
        .map(|(i, (who, t))| said(10 + i as u64, who, t))
        .collect();
    let tasks: String = tasks.iter().map(|t| format!("TASK: {t}\n")).collect();
    let notes = vec![Some(format!("Discussion:\n- x\nTasks:\n{tasks}"))];
    let md = md.to_string();
    let llm = Fake::new(move |p| {
        if p.prefix == FINISH_PROMPT {
            md.clone()
        } else {
            "Discussion:\n- x".into()
        }
    });
    finish_ctx(&llm, ID, &notes, "", flags, &named, 8192).unwrap()
}

/// dictfe-owner2-canyou-M2: the "can you" form. A first word with a comma that names no speaker is nobody: the task is
/// never renamed to it, and nothing shows the asker taking it.
#[test]
fn d243_can_you_after_a_first_word_that_is_no_speaker_stays_unsure() {
    for first in [
        "Anyway",
        "Team",
        "Maybe",
        "Everyone",
        "Otherwise",
        "Friday",
        "May",
    ] {
        let ask = format!(
            "The fair moves from May for the Design Team. The awning fabric is cheaper online. {first}, can you check the awning prices again on Friday?"
        );
        // A speaker-change mark before a sentence leaves its first word a first word.
        let reply = format!(">> {first}, fine by me. - {first}, noted.");
        let s = people_case(
            &[("Elena", ask.as_str()), ("Noor", reply.as_str())],
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert!(
            s.tasks.len() == 1
                && s.tasks[0].starts_with("Elena: check the awning prices")
                && s.tasks[0].contains("(owner unsure)"),
            "{first}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// VB on canyou-M2: a "please" ask to someone who never speaks leaves the task on the asker, unsure.
#[test]
fn d243_a_please_ask_to_a_non_speaker_stays_unsure() {
    for first in ["Priya", "Team"] {
        let ask = format!(
            "The awning fabric is cheaper online. {first}, please check the awning prices again on Friday."
        );
        let s = people_case(
            &[("Elena", ask.as_str()), ("Noor", "Fine by me.")],
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert!(
            s.tasks.len() == 1
                && s.tasks[0].starts_with("Elena: check the awning prices")
                && s.tasks[0].contains("(owner unsure)"),
            "{first}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// canyou-M2, the other side: a speaker called after such a word still gets the task.
#[test]
fn d243_a_speaker_called_after_an_opening_word_still_gets_the_task() {
    let s = people_case(
        &[
            (
                "Elena",
                "The awning fabric is cheaper online. Anyway, Noor, can you check the awning prices again on Friday?",
            ),
            ("Noor", "Yes, I will."),
        ],
        &[],
        "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
    );
    assert!(
        s.tasks.len() == 1 && s.tasks[0].starts_with("Noor: check the awning prices"),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// d307: a name called first that never speaks in the meeting is never made the owner: the task
/// stays where it was, marked unsure.
#[test]
fn d307_a_non_speaker_asked_by_name_leaves_it_unsure() {
    let s = people_case(
        &[(
            "Nora",
            "The old supplier closed in March. Theo, could you order the visitor badges before the open day?",
        )],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day (owner unsure)".to_string()],
        "{:?}",
        s.people
    );
}

const BADGES_MD: &str = "## Overview\n- The open day needs visitor badges.\n## Tasks\n- None";

/// Nora asks Theo by name: the task the model gave Nora is Theo's.
#[test]
fn d152_a_task_the_owner_asked_a_named_person_to_do_is_theirs() {
    let s = people_case(
        &[(
            "Nora",
            "The old supplier closed in March. Theo, could you order the visitor badges before the open day?",
        ), ("Theo", "Morning.")],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Theo: order the visitor badges before the open day".to_string()],
        "{:?}",
        s.people
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("owner:")),
        "{:?}",
        s.people
    );
}

/// The asker's copy folds into the named person's own task: one task, with its date.
#[test]
fn d152_the_asker_s_copy_folds_into_the_named_person_s_task() {
    let s = people_case(
        &[
            (
                "Nora",
                "The old supplier closed in March. Theo, could you order the visitor badges before the open day?",
            ),
            ("Theo", "Sure, I will order the visitor badges by Friday."),
        ],
        &[
            "Nora | order the visitor badges before the open day | -",
            "Theo | order the visitor badges | Friday",
        ],
        BADGES_MD,
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Theo: order the visitor badges"),
        "{:?}",
        s.tasks
    );
    assert!(s.tasks[0].contains("Friday"), "{:?}", s.tasks);
}

// ---- Decision 230 (d215's dense run 1 at ddd407c7; the orchestrator's ruling and addendum): the code
// checks each final task's owner against the chunk notes and the transcript and puts the right one
// back; when they don't settle it, the task stays and its owner is marked unsure. A corrected line is
// then folded into the task it repeats, keeping any detail only it has. The same check covers #16's
// "Lena: send ... to Lena" (owner and recipient the same person).

/// The dense meeting's deck turns: Alex asks Priya to send him the revised deck, Priya says she will.
const DECK_LINES: &[(&str, &str)] = &[
    (
        "Alex",
        "Can you send the revised deck to me by Friday? That gives me the weekend to read it before the review on Monday.",
    ),
    (
        "Priya",
        "Yes, I will send the revised deck by Friday. I will mark the changes in a different colour.",
    ),
];
const DECK_TASK: &str = "Priya | send the revised deck to Alex | by Friday";
const DECK_RIGHT: &str = "- Priya: send the revised deck to Alex (by Friday)";
const DECK_WRONG: &str = "- Alex: Revise budget deck and send by Friday (to Priya)";

fn deck_md(lines: &[&str]) -> String {
    format!(
        "## Overview\n- The exec review needs the revised budget deck.\n## Tasks\n{}",
        lines.join("\n")
    )
}

/// The run's own case: the right line and an extra one that gives the asker the task. The extra one
/// is corrected to Priya, then folded into her task, and its "budget" survives there.
#[test]
fn d230_a_wrong_owner_line_beside_the_right_one_is_corrected_then_folded_keeping_its_detail() {
    let s = people_case(
        DECK_LINES,
        &[DECK_TASK],
        &deck_md(&[DECK_RIGHT, DECK_WRONG]),
    );
    assert_eq!(s.tasks.len(), 1, "{:?} {:?}", s.tasks, s.people);
    assert!(
        s.tasks[0].starts_with("Priya: send the revised deck to Alex"),
        "{:?}",
        s.tasks
    );
    assert!(s.tasks[0].contains("budget"), "{:?}", s.tasks);
    assert!(
        s.people
            .iter()
            .any(|p| p.starts_with("owner: Alex: Revise budget deck") && p.contains("-> Priya")),
        "{:?}",
        s.people
    );
    assert!(
        s.people
            .iter()
            .any(|p| p.starts_with("folded: Priya: Revise budget deck")),
        "{:?}",
        s.people
    );
}

/// The dense run at e73d7aa9: the notes hold Priya's "put the ... review in the calendar", and the
/// model also gives the asker a "review ..." line. The held task's verb isn't in that line, but the
/// line's verb is in the held task: it is the same task, and it is Priya's.
#[test]
fn d230_a_held_task_whose_words_hold_the_line_s_verb_is_the_same_task() {
    let s = people_case(
        &[
            (
                "Priya",
                "Related to that, I looked at the reserved instance pricing. A three year commit on the main cluster would save 18 percent against what we pay now.",
            ),
            (
                "Alex",
                "Agreed. Let's not take the three year commit this quarter. Priya, can we look at it again in November when we know how the launch went?",
            ),
            (
                "Priya",
                "Yes, November works. I will put it in the calendar and bring the numbers back then, with the launch traffic included so we are not guessing.",
            ),
        ],
        &["Priya | put the reserved instance pricing review in the calendar and bring the numbers back in November with the launch traffic included | November"],
        "## Overview\n- The pricing review waits for November.\n## Tasks\n- Priya: put the reserved instance pricing review in the calendar and bring the numbers back in November with the launch traffic included (November)\n- Alex: review the reserved instance pricing again in November",
    );
    // d234: no line has Priya "reviewing", so Alex's line is not moved to her; it is marked.
    assert!(
        s.tasks.len() == 2
            && s.tasks.iter().any(|t| {
                t.starts_with("Priya: put the reserved instance pricing review")
                    && !t.contains("owner unsure")
            })
            && s.tasks.iter().any(|t| {
                t.starts_with("Alex: review the reserved instance pricing")
                    && t.contains("(owner unsure)")
            }),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The full suite at e73d7aa9, long-review run 1: "read the draft offer letter" has "draft" as a
/// thing, so Alex's "draft the offer letter" is not that task said another way. Lena reads it.
#[test]
fn d230_a_noun_after_the_is_not_the_held_task_s_verb() {
    let s = people_case(
        &[
            (
                "Alex",
                "Then I will draft the offer letter at 140 base. I will send it to Lena first, and nobody sends anything before you have read it.",
            ),
            ("Lena", "Fine."),
        ],
        &[
            "Alex | draft the offer letter and send it to Lena first | -",
            "Lena | read the draft offer letter | -",
        ],
        "## Tasks\n- None",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Lena: read the draft offer letter"))
            && !s.tasks.iter().any(|t| t.contains("; read the draft")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The same run: two "update ... today" tasks share a verb and a day, not a task. Lena's long one
/// is not unsure for Jordan's.
#[test]
fn d230_a_shared_verb_and_day_are_not_the_same_task() {
    let s = people_case(
        &[
            ("Jordan", "I will update the plan and tell marketing today."),
            (
                "Lena",
                "I will update the job post with the remote option today. I will also check the other listings, so we do not end up with three versions.",
            ),
        ],
        &[
            "Jordan | update the plan and tell marketing today | -",
            "Lena | update the job post with the remote option today and check the other listings to ensure there are no three versions saying different things | -",
        ],
        "## Tasks\n- None",
    );
    assert!(
        !s.tasks.iter().any(|t| t.contains("(owner unsure)")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The dense run at 22020ff5: "for the exec review" is a thing Priya's deck is for, not the
/// reviewing. Alex reviews the deck; Priya's line takes none of it.
#[test]
fn d230_a_thing_named_like_the_verb_is_not_the_held_task() {
    let s = people_case(
        &[
            (
                "Priya",
                "I need to update the budget deck with all these numbers for the exec review.",
            ),
            (
                "Alex",
                "Can you send the revised deck to me by Friday? That gives me the weekend to read it.",
            ),
        ],
        &[
            "Priya | update the budget deck with all these numbers for the exec review | -",
            "Alex | review the revised budget deck | by Friday",
        ],
        "## Tasks\n- None",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t == "Alex: review the revised budget deck (by Friday) (owner unsure)")
            && !s
                .tasks
                .iter()
                .any(|t| t.starts_with("Priya") && t.contains("review the revised")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The same run: "Lena, I think you wanted to talk about ..." gives the topic to Lena, so "Lena
/// suggested discussing ..." is not Alex's.
#[test]
fn d157_a_credit_the_first_sentence_gives_that_person_stays() {
    let line = "- Lena suggested discussing the backend candidates (Lena)";
    let s = people_case(
        &[
            (
                "Alex",
                "Lena, I think you wanted to talk about discussing the backend candidates next?",
            ),
            ("Lena", "Yes."),
        ],
        &[],
        &format!("## Other points\n{line}\n## Tasks\n- None"),
    );
    assert!(s.markdown.contains(line), "{}\n{:?}", s.markdown, s.people);
}

/// Decision 234: a named owner stays only where a line shows them taking the task or being given
/// it. Priya takes the sending in the next turn; no line has Priya reviewing the deck.
#[test]
fn d234_an_owner_no_line_shows_doing_it_is_unsure() {
    let s = people_case(
        &[
            (
                "Alex",
                "Can you send the revised deck to me by Friday? That gives me the weekend to read it.",
            ),
            ("Priya", "Yes, I will send the revised deck by Friday."),
        ],
        &[
            "Priya | review the revised budget deck | by Friday",
            "Priya | send the revised deck to Alex | by Friday",
        ],
        "## Tasks\n- None",
    );
    for want in [
        "Priya: review the revised budget deck (by Friday) (owner unsure)",
        "Priya: send the revised deck to Alex (by Friday)",
    ] {
        assert!(
            s.tasks.iter().any(|t| t == want),
            "{want}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// Decision 234: saying "I'll ...", being called by name and asked, and "Will do." each show it.
#[test]
fn d234_an_owner_a_line_shows_stays() {
    let s = people_case(
        &[
            (
                "Alex",
                "Priya, can you note the recruiting travel in the deck?",
            ),
            ("Priya", "Sure."),
            ("Sam", "I'll update the job post today."),
            ("Alex", "Can you book the room for the offsite?"),
            ("Jordan", "Will do."),
        ],
        &[
            "Priya | note the recruiting travel in the deck | -",
            "Sam | update the job post | today",
            "Jordan | book the room for the offsite | -",
        ],
        "## Tasks\n- None",
    );
    assert!(
        s.tasks.len() == 3 && !s.tasks.iter().any(|t| t.contains("(owner unsure)")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// Decision 234: a task going "to Lena" is not Lena's by that.
#[test]
fn d234_a_name_after_to_is_not_being_given_it() {
    let s = people_case(
        &[
            ("Alex", "Can you send the pricing sheet to Lena by Friday?"),
            ("Lena", "Thanks."),
        ],
        &["Lena | send the pricing sheet | by Friday"],
        "## Tasks\n- None",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t == "Lena: send the pricing sheet (by Friday) (owner unsure)"),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// Decision 234: each part of a joined task needs its own line.
#[test]
fn d234_each_part_of_a_joined_task_needs_its_own_line() {
    let s = people_case(
        &[(
            "Priya",
            "I need to update the budget deck for the exec review.",
        )],
        &["Priya | update the budget deck for the exec review; review the revised budget deck | -"],
        "## Tasks\n- None",
    );
    assert!(
        s.tasks.len() == 1 && s.tasks[0].ends_with("review the revised budget deck (owner unsure)"),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// VC vc-d230next-credit-M1: an ask by name credits the one asked with no suggestion.
#[test]
fn d157_an_ask_by_name_credits_the_one_asked_with_nothing() {
    let line = "- Priya suggested sending the revised deck (Priya)";
    let s = people_case(
        &[
            ("Alex", "Priya, can you send the revised deck?"),
            ("Priya", "Yes."),
        ],
        &[],
        &format!("## Other points\n{line}\n## Tasks\n- None"),
    );
    assert!(!s.markdown.contains(line), "{}\n{:?}", s.markdown, s.people);
}

/// VC vc-d234-ask-M1: asking someone for it, or saying who one will ask, is not taking the task.
#[test]
fn d234_asking_for_it_is_not_taking_it() {
    let s = people_case(
        &[
            ("Alex", "I need you to send the revised deck."),
            ("Priya", "Okay."),
            ("Kim", "I will ask Sam to draft the launch note."),
        ],
        &[
            "Alex | send the revised deck | -",
            "Kim | draft the launch note | -",
        ],
        "## Tasks\n- None",
    );
    for want in [
        "Alex: send the revised deck (owner unsure)",
        "Kim: draft the launch note (owner unsure)",
    ] {
        assert!(
            s.tasks.iter().any(|t| t == want),
            "{want}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// The wrong line alone: the model never wrote Priya's task and the notes hold none. The meeting
/// settles it (Priya said she would send it; Alex asked): its owner is corrected to Priya.
#[test]
fn d230_a_wrong_owner_line_alone_is_corrected_from_the_meeting() {
    let s = people_case(DECK_LINES, &[], &deck_md(&[DECK_WRONG]));
    assert_eq!(s.tasks.len(), 1, "{:?} {:?}", s.tasks, s.people);
    assert!(
        s.tasks[0].starts_with("Priya: Revise budget deck and send by Friday"),
        "{:?}",
        s.tasks
    );
    assert!(!s.tasks[0].contains("(to Priya)"), "{:?}", s.tasks);
}

/// The notes name Priya, the model names Alex, and the meeting says it of neither: the task stays as
/// the model wrote it and its owner is marked unsure.
#[test]
fn d230_an_owner_the_notes_and_meeting_do_not_settle_stays_marked_unsure() {
    let s = people_case(
        &[
            (
                "Alex",
                "The revised deck has to reach the exec team by Friday.",
            ),
            ("Priya", "Noted, the numbers are nearly final."),
        ],
        &[DECK_TASK],
        &deck_md(&[DECK_WRONG]),
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Alex: Revise budget deck and send by Friday")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    assert!(
        s.people
            .iter()
            .any(|p| p.starts_with("unsure owner: Alex: Revise budget deck")),
        "{:?}",
        s.people
    );
}

/// #16's case under the same check: owner and recipient the same person. Lena's line is corrected to
/// Alex (he said he would send it to Lena and Priya) and folds into his own, keeping "Dana".
#[test]
fn d230_a_task_sent_to_its_own_owner_is_corrected_then_folded_keeping_its_detail() {
    let s = people_case(
        &[
            (
                "Lena",
                "We could close the gap with a signing bonus of 5 thousand. It is a one time cost.",
            ),
            (
                "Alex",
                "Then I will draft the offer letter at 140 base plus the signing bonus. I will send it to Lena and Priya first, and nobody sends anything to Dana before you both have read it.",
            ),
        ],
        &["Alex | draft the offer letter at 140 base plus the signing bonus | -"],
        "## Hiring\n- The offer for Dana is 140 base plus the bonus.\n## Tasks\n\
         - Alex: draft the offer letter at 140 base plus the signing bonus\n\
         - Lena: send the draft offer letter to Lena and Priya first before anyone sends anything to Dana",
    );
    let letter: Vec<&String> = s
        .tasks
        .iter()
        .filter(|t| t.contains("offer letter"))
        .collect();
    assert_eq!(letter.len(), 1, "{:?} {:?}", s.tasks, s.people);
    assert!(
        letter.iter().all(|t| t.starts_with("Alex: ")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    assert!(
        letter.iter().any(|t| t.contains("Dana")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// Guards: a right owner stays. Alex reviews the deck Priya sends him (dense 03:07 run 2's "Alex:
/// Review revised budget deck by Friday"), and two people sending each other different things keep
/// both tasks; nothing is changed or folded. No line shows Alex reviewing, so that one is marked (d234).
#[test]
fn d230_right_owners_stay_as_they_are() {
    let s = people_case(
        DECK_LINES,
        &[DECK_TASK],
        &deck_md(&[DECK_RIGHT, "- Alex: Review revised budget deck by Friday"]),
    );
    assert_eq!(
        s.tasks,
        vec![
            "Priya: send the revised deck to Alex (by Friday)".to_string(),
            "Alex: Review revised budget deck by Friday (owner unsure)".to_string()
        ],
        "{:?}",
        s.people
    );
    assert!(
        s.people
            .iter()
            .all(|p| p.starts_with("unsure owner: Alex: Review")),
        "{:?}",
        s.people
    );
    let s = people_case(
        &[
            ("Alex", "I will send the signed contract to Priya today."),
            ("Priya", "And I will send the invoice to Alex once it is signed."),
        ],
        &[
            "Alex | send the signed contract to Priya | today",
            "Priya | send the invoice to Alex | -",
        ],
        "## Overview\n- The contract is ready.\n## Tasks\n- Alex: send the signed contract to Priya (today)\n- Priya: send the invoice to Alex",
    );
    assert_eq!(s.tasks.len(), 2, "{:?}", s.tasks);
    assert!(s.people.is_empty(), "{:?}", s.people);
}

/// vc-d230-takenask-us-L2: the same for a thing asked to be sent "to us": the asker's review of it is
/// the asker's own part.
#[test]
fn d230_the_askers_own_part_stays_when_the_thing_comes_to_us() {
    let s = people_case(
        &[
            ("Alex", "Can you send us the revised deck by Friday?"),
            ("Priya", "Yes, I will send the revised deck by Friday."),
        ],
        &["Priya | send the revised deck | by Friday"],
        &deck_md(&[
            "- Priya: send the revised deck (by Friday)",
            "- Alex: Review revised budget deck by Friday",
        ]),
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Alex: Review revised budget deck")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// vb-d230-L1: two people each saying they will send the other something alike (2+ telling words
/// shared, "send the revised ..."), each said by its owner: both tasks stay as they are; nothing is
/// changed, folded or marked.
#[test]
fn d230_two_people_sending_each_other_alike_things_keep_both() {
    let s = people_case(
        &[
            ("Alex", "I will send the revised budget to Priya tonight."),
            (
                "Priya",
                "And I will send the revised forecast to Alex tomorrow.",
            ),
        ],
        &[
            "Alex | send the revised budget to Priya | tonight",
            "Priya | send the revised forecast to Alex | tomorrow",
        ],
        "## Overview
- The numbers are ready.
## Tasks
- Alex: send the revised budget to Priya (tonight)
- Priya: send the revised forecast to Alex (tomorrow)",
    );
    assert_eq!(
        s.tasks,
        vec![
            "Alex: send the revised budget to Priya (tonight)".to_string(),
            "Priya: send the revised forecast to Alex (tomorrow)".to_string()
        ],
        "{:?}",
        s.people
    );
    assert!(s.people.is_empty(), "{:?}", s.people);
}

/// Decision 231 (the orchestrator, on d230's unsure mark): a task whose owner the notes and the meeting
/// don't settle says so on its own line, "(owner unsure)", where the user reads the task list, once,
/// before any context; the summary's task list has it too. A right owner's line has no mark.
#[test]
fn d231_an_unsure_owner_is_marked_on_its_task_line() {
    let s = people_case(
        &[
            (
                "Alex",
                "The revised deck has to reach the exec team by Friday.",
            ),
            ("Priya", "Noted, the numbers are nearly final."),
        ],
        &[DECK_TASK],
        &deck_md(&[DECK_WRONG]),
    );
    let line = s
        .tasks
        .iter()
        .find(|t| t.starts_with("Alex: Revise budget deck"))
        .unwrap_or_else(|| panic!("{:?} {:?}", s.tasks, s.people));
    let shown = line.split(" (context: ").next().unwrap_or(line);
    assert!(shown.ends_with(" (owner unsure)"), "{line}");
    assert_eq!(line.matches("(owner unsure)").count(), 1, "{line}");
    assert!(s.markdown.contains(&format!("- {line}")), "{}", s.markdown);
    let s = people_case(
        DECK_LINES,
        &[DECK_TASK],
        &deck_md(&[DECK_RIGHT, "- Alex: Review revised budget deck by Friday"]),
    );
    assert!(
        s.tasks
            .iter()
            .filter(|t| t.starts_with("Priya: "))
            .all(|t| !t.contains("owner unsure")),
        "{:?}",
        s.tasks
    );
}

/// Decision 231, the saved-summary replay: a marked line read back keeps one mark and its own date.
#[test]
fn d231_a_saved_marked_line_keeps_one_mark_when_checked_again() {
    let named: Vec<Named> = [
        (
            "Alex",
            "The revised deck has to reach the exec team by Friday.",
        ),
        ("Priya", "Noted, the numbers are nearly final."),
    ]
    .iter()
    .enumerate()
    .map(|(i, (who, t))| said(10 + i as u64, who, t))
    .collect();
    let line = "Alex: Revise budget deck and send by Friday (to Priya) (owner unsure)";
    let (_, after, people) = check_people("## Tasks\n- None", &[line.to_string()], &named);
    assert_eq!(after, vec![line.to_string()], "{people:?}");
}

/// d211, VC L1: a task folded into another owner's keeps the dates in the order they were said: the
/// asker's copy said after the named person's own task brings its date last, the due date.
#[test]
fn d211_a_task_folded_in_after_its_new_owners_own_brings_its_date_last() {
    let s = people_case(
        &[
            ("Theo", "I will order the visitor badges by Friday."),
            (
                "Nora",
                "The old supplier closed in March. Theo, could you order the visitor badges before the open day on Monday?",
            ),
        ],
        &[
            "Theo | order the visitor badges | Friday",
            "Nora | order the visitor badges before the open day | Monday",
        ],
        BADGES_MD,
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Theo: order the visitor badges"),
        "{:?}",
        s.tasks
    );
    assert!(
        s.tasks[0].ends_with("(Friday, then Monday)"),
        "{:?}",
        s.tasks
    );
}

/// d211, VC L1, must not change: the asker's copy said first folds into the named person's later
/// task with its date first.
#[test]
fn d211_a_task_folded_in_before_its_new_owners_own_brings_its_date_first() {
    let s = people_case(
        &[
            (
                "Nora",
                "The old supplier closed in March. Theo, could you order the visitor badges before the open day on Friday?",
            ),
            ("Theo", "Sure, I will order the visitor badges by Monday."),
        ],
        &[
            "Nora | order the visitor badges before the open day | Friday",
            "Theo | order the visitor badges | Monday",
        ],
        BADGES_MD,
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Theo: order the visitor badges"),
        "{:?}",
        s.tasks
    );
    assert!(
        s.tasks[0].ends_with("(Friday, then Monday)"),
        "{:?}",
        s.tasks
    );
}

/// Two people asked: which one does it is open, so the task stays and is printed.
#[test]
fn d152_two_people_named_leave_the_task_and_print_it() {
    let s = people_case(
        &[
            (
                "Nora",
                "Theo and Ines, can you order the visitor badges before the open day?",
            ),
            ("Theo", "We can."),
            ("Ines", "Yes."),
        ],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day (owner unsure)".to_string()]
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure owner:")),
        "{:?}",
        s.people
    );
}

/// An ask to no one by name: the owner stays and the task is printed.
#[test]
fn d152_an_ask_to_no_named_person_is_printed_not_changed() {
    let s = people_case(
        &[(
            "Nora",
            "Can you order the visitor badges before the open day?",
        )],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day (owner unsure)".to_string()]
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure owner:")),
        "{:?}",
        s.people
    );
}

/// Must not change: the owner's own promise keeps its owner, and nothing is printed.
#[test]
fn d152_the_owner_s_own_promise_keeps_its_owner() {
    let s = people_case(
        &[(
            "Nora",
            "Theo asked about the badges. I will order the visitor badges before the open day.",
        )],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day".to_string()]
    );
    assert!(s.people.is_empty(), "{:?}", s.people);
}

/// A promise that opens with a word like "Okay," or "Yes," is the owner's own: the opener is no name,
/// so the owner stays and nothing is printed (slot13: "Yes, I'll send the revised deck" was unsure).
#[test]
fn d152_a_promise_after_an_opener_keeps_its_owner_with_no_entry() {
    for opener in ["Okay,", "Yes,", "Sure,", "Fine,", "Right,"] {
        let s = people_case(
            &[
                (
                    "Nora",
                    "Theo, could you order the visitor badges before the open day?",
                ),
                (
                    "Theo",
                    &format!("{opener} I will order the visitor badges before the open day."),
                ),
            ],
            &["Theo | order the visitor badges before the open day | -"],
            BADGES_MD,
        );
        assert_eq!(
            s.tasks,
            vec!["Theo: order the visitor badges before the open day".to_string()],
            "{opener}"
        );
        assert!(s.people.is_empty(), "{opener} {:?}", s.people);
    }
}

/// Must not change: the person asked already owns the task.
#[test]
fn d152_the_person_asked_keeps_the_task() {
    let s = people_case(
        &[(
            "Nora",
            "The old supplier closed in March. Theo, could you order the visitor badges before the open day?",
        )],
        &["Theo | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Theo: order the visitor badges before the open day".to_string()]
    );
    assert!(s.people.is_empty(), "{:?}", s.people);
}

const CAPTAIN: &str = "Ines, you will be the release captain for the spring update.";

fn captain_lines() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Ines", "Who runs the spring update this time?"),
        ("Bram", "Ines, you will be the release captain for the spring update. I will announce it on Monday."),
    ]
}

/// The speaker gave the role to Ines: a line that gives it to Bram is replaced by the meeting's words.
#[test]
fn d152_a_role_given_to_someone_else_is_not_the_speaker_s() {
    let s = people_case(
        &captain_lines(),
        &[],
        "## Overview\n- Bram will be the release captain for the spring update (Bram).\n## Tasks\n- None",
    );
    assert!(
        !s.markdown.contains("Bram will be the release captain"),
        "{}",
        s.markdown
    );
    assert!(
        s.markdown.contains(&format!("- Bram said: {CAPTAIN}")),
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("put back:")),
        "{:?}",
        s.people
    );
}

/// The right line is there: the wrong one goes, and the right one stays.
#[test]
fn d152_a_wrong_role_line_goes_when_the_right_one_is_there() {
    let s = people_case(
        &captain_lines(),
        &[],
        "## Overview\n- Bram named Ines the release captain for the spring update.\n- Bram is the release captain for the spring update (Bram).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Bram named Ines the release captain for the spring update."),
        "{}",
        s.markdown
    );
    assert_eq!(
        s.markdown.matches("release captain").count(),
        1,
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("dropped:")),
        "{:?}",
        s.people
    );
}

/// Must not change: a line about what the speaker does (announce it) stays.
#[test]
fn d152_a_line_about_what_the_speaker_does_stays() {
    let s = people_case(
        &captain_lines(),
        &[],
        "## Overview\n- Ines will be the release captain for the spring update.\n- Bram will announce the release captain for the spring update on Monday (Bram).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Bram will announce the release captain"),
        "{}",
        s.markdown
    );
    assert!(s.people.is_empty(), "{:?}", s.people);
}

/// "You will be ..." with no name: who it was is open, so the line stays and is printed.
#[test]
fn d152_a_role_given_to_no_named_person_is_printed_not_changed() {
    let s = people_case(
        &[
            ("Ines", "Who runs the spring update this time?"),
            ("Bram", "You will be the release captain for the spring update. I will announce it on Monday."),
        ],
        &[],
        "## Overview\n- Bram is the release captain for the spring update (Bram).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Bram is the release captain for the spring update (Bram)."),
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure:")),
        "{:?}",
        s.people
    );
}

/// The people check replays on a saved summary: its markdown and task lines.
#[test]
fn d152_a_saved_summary_replays_the_people_check() {
    let named = vec![said(
        10,
        "Nora",
        "The old supplier closed in March. Theo, could you order the visitor badges before the open day?",
    ), said(12, "Theo", "Morning.")];
    let (_, tasks, people) = check_people(
        BADGES_MD,
        &["Nora: order the visitor badges before the open day".to_string()],
        &named,
    );
    assert_eq!(
        tasks,
        vec!["Theo: order the visitor badges before the open day".to_string()]
    );
    assert_eq!(people.len(), 1, "{people:?}");
}

// ---- Decision 157 (VC vc-t7norm-M1, the d153 unnamed-ask Medium, vc-t7norm-L3): a wrong name is worse
// than a missing detail. An ask that names no one belongs to whoever takes it in the very next turn
// ("Will do.", "Yes, I will ..."). A proposal is credited to whoever said it first. When the meeting
// doesn't settle who, nothing changes and the case is printed. These meetings are not in the evals
// (decision 110).

/// Alex's ask names no one, and Jordan takes it in the next turn: the task is Jordan's.
#[test]
fn d157_an_unnamed_ask_taken_with_will_do_is_the_taker_s() {
    let s = people_case(
        &[
            (
                "Jordan",
                "I'll write the launch email once the date is final.",
            ),
            ("Alex", "Make sure the email mentions the new pricing page."),
            (
                "Jordan",
                "Will do. Marketing also wants a short demo video.",
            ),
        ],
        &[
            "Jordan | write the launch email | -",
            "Alex | ensure the launch email mentions the new pricing page | -",
        ],
        BADGES_MD,
    );
    assert!(
        s.tasks.iter().all(|t| !t.starts_with("Alex:")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Jordan:") && t.contains("pricing page")),
        "{:?}",
        s.tasks
    );
    assert!(
        s.people
            .iter()
            .any(|p| p.starts_with("owner:") && p.contains("Will do")),
        "{:?}",
        s.people
    );
}

/// The Frankfurt case: Alex asks with "Can you" and no name, and Sam says "Yes, I will ..." next. The
/// ask's object is in Sam's words, not Alex's: the task is Sam's.
#[test]
fn d157_an_unnamed_ask_taken_with_yes_i_will_is_the_taker_s() {
    let s = people_case(
        &[
            (
                "Sam",
                "We would need a Frankfurt region for storage, and that is not something I can do in one afternoon.",
            ),
            (
                "Alex",
                "Can you look at what it would take and tell us by the 20th? Even a rough estimate would help.",
            ),
            (
                "Sam",
                "Yes, I will check the Frankfurt region and report back by the 20th. I will include the cost.",
            ),
        ],
        &[
            "Alex | tell us by the 20th what it would take for the Frankfurt region | -",
            "Sam | check the Frankfurt region and report back | by the 20th",
        ],
        BADGES_MD,
    );
    assert!(
        s.tasks.iter().all(|t| !t.starts_with("Alex:")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Sam:") && t.contains("what it would take")),
        "{:?}",
        s.tasks
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("owner:")),
        "{:?}",
        s.people
    );
}

/// Must not change: an unnamed ask that the next speaker turns down stays the asker's, printed.
#[test]
fn d157_an_unnamed_ask_turned_down_stays_and_prints() {
    let s = people_case(
        &[
            (
                "Nora",
                "Can you order the visitor badges before the open day?",
            ),
            ("Theo", "Not this week, the supplier is closed."),
        ],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day (owner unsure)".to_string()]
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure owner:")),
        "{:?}",
        s.people
    );
}

/// Must not change: "Will do" two turns later, after someone else spoke, takes nothing.
#[test]
fn d157_a_will_do_after_another_turn_takes_nothing() {
    let s = people_case(
        &[
            (
                "Nora",
                "Can you order the visitor badges before the open day?",
            ),
            ("Ines", "The open day is on the 9th."),
            ("Theo", "Will do."),
        ],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Nora: order the visitor badges before the open day (owner unsure)".to_string()]
    );
}

/// Must not change: the owner's own plan ("Let's ...", "I will ...") answered with "Will do" is still
/// the owner's, and nothing is printed.
#[test]
fn d157_the_owner_s_own_plan_answered_will_do_keeps_its_owner() {
    for (plan, mark) in [
        (
            "Let's order the visitor badges before the open day.",
            " (owner unsure)",
        ),
        ("I will order the visitor badges before the open day.", ""),
    ] {
        let s = people_case(
            &[("Nora", plan), ("Theo", "Will do.")],
            &["Nora | order the visitor badges before the open day | -"],
            BADGES_MD,
        );
        assert_eq!(
            s.tasks,
            vec![format!(
                "Nora: order the visitor badges before the open day{mark}"
            )],
            "{plan}"
        );
        // Nothing else is printed: only d234's note on the marked one.
        assert!(
            s.people.iter().all(|p| p.contains("(decision 234:"))
                && s.people.is_empty() == mark.is_empty(),
            "{plan} {:?}",
            s.people
        );
    }
}

/// Must not change: an ask by name is still the named person's, even when someone else says "Will
/// do".
#[test]
fn d157_a_named_ask_is_the_named_person_s() {
    let s = people_case(
        &[
            (
                "Nora",
                "Theo, could you order the visitor badges before the open day?",
            ),
            ("Ines", "Will do."),
            ("Theo", "Morning."),
        ],
        &["Nora | order the visitor badges before the open day | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Theo: order the visitor badges before the open day".to_string()]
    );
}

const BONUS_LENA: &str = "We could close the gap with a signing bonus of 5 thousand.";
const BONUS_ALEX: &str = "I'll draft the offer letter at 140 base plus the signing bonus.";

/// The summary of the bonus talk (Lena proposes, Alex drafts the letter later) with the model's `md`.
/// The meeting has a flag at 06:15, the time of the model's "Important moments" line in each case:
/// with no flag there, decision 93 takes the line out before the credit is read, and the case tests
/// nothing of decision 157.
fn credit_case(md: &str) -> Summary {
    people_case_with_flags(
        &[
            ("Priya", "Dana is asking for 145 base."),
            ("Alex", "Our ceiling for the role is 140."),
            ("Lena", BONUS_LENA),
            ("Alex", BONUS_ALEX),
        ],
        &["Alex | draft the offer letter at 140 base plus the signing bonus | -"],
        md,
        &[flag_at(6 * 60 + 15)],
    )
}

/// vc-t7norm-L3: "Alex proposed" a bonus that Lena proposed first becomes "Lena proposed", tag too.
#[test]
fn d157_a_proposal_credited_to_the_wrong_person_names_who_said_it() {
    let s = credit_case(
        "## Important moments\n- [06:15] Alex proposed a signing bonus of $5,000 to close the gap (Alex).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- [06:15] Lena proposed a signing bonus of $5,000 to close the gap (Lena)."),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
    assert!(
        s.people
            .iter()
            .any(|p| p.starts_with("credit:") && p.contains(BONUS_LENA)),
        "{:?}",
        s.people
    );
}

/// The live run's line: Alex's own point stays his, and the proposal after it gets Lena's name.
#[test]
fn d157_a_proposal_tacked_onto_another_person_s_point_gets_its_own_name() {
    let s = credit_case(
        "## Important moments\n- [06:15] Priya said Dana asks for $145,000, and Alex clarified that the maximum base salary is $140,000, proposing a $5,000 signing bonus to close the difference.\n## Tasks\n- None",
    );
    assert!(
        s.markdown.contains(
            "Alex clarified that the maximum base salary is $140,000, and Lena proposed a $5,000 signing bonus to close the difference."
        ),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
}

/// The dense run at 413a9a61: Lena's proposal runs over two sentences of one turn, and Priya's
/// reply repeats enough of its words in one. The credit is Lena's and stays.
#[test]
fn d157_a_proposal_told_over_two_sentences_of_one_turn_stays_its_speaker_s() {
    let line = "- [06:15] Lena suggested closing the gap with a signing bonus of 5 thousand as a one time cost (Lena)";
    let s = people_case_with_flags(
        &[
            (
                "Lena",
                "We could close the gap with a signing bonus of 5 thousand. It is a one time cost, it does not change the band, and the recruiter hinted that she would take it.",
            ),
            (
                "Priya",
                "A signing bonus is easy for me to absorb, as long as it is a one time cost and sits in this year's numbers.",
            ),
        ],
        &[],
        &format!("## Important moments\n{line}\n## Tasks\n- None"),
        &[flag_at(6 * 60 + 15)],
    );
    assert!(s.markdown.contains(line), "{}\n{:?}", s.markdown, s.people);
    assert!(
        !s.people.iter().any(|p| p.starts_with("credit:")),
        "{:?}",
        s.people
    );
}

/// vc-dense-e73d7aa9-M1: the speaker said "her recruiter" and "her role" of someone else. A line
/// that makes either the speaker's own, or a named colleague's, says "the" instead of a wrong name.
#[test]
fn d157_a_possessive_the_meeting_only_gave_as_her_loses_the_wrong_name() {
    let s = people_case(
        &[
            (
                "Lena",
                "Her recruiter called me this morning. She is asking for 145 thousand.",
            ),
            (
                "Priya",
                "The freeze covers new openings only, so this offer can go out.",
            ),
            (
                "Alex",
                "Careful on that point, Lena. The freeze does not apply to her role, as Priya said.",
            ),
        ],
        &[],
        "## Other points\n- Lena's recruiter is asking for 145 thousand (Lena)\n- Alex warned that the freeze does not apply to Priya's role (Alex)\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- The recruiter is asking for 145 thousand (Lena)"),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
    assert!(
        s.markdown
            .contains("- Alex warned that the freeze does not apply to the role (Alex)"),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
}

/// Must not change: "her slides" said just after naming Priya is Priya's, and "my budget" is the
/// speaker's own.
#[test]
fn d157_a_possessive_the_meeting_supports_keeps_its_name() {
    let lines = [
        "- Priya's slides move to Thursday (Alex)",
        "- Sam's budget covers the contractors (Sam)",
    ];
    let s = people_case(
        &[
            (
                "Alex",
                "Priya is out tomorrow, so her slides move to Thursday.",
            ),
            (
                "Sam",
                "My budget covers the contractors. Her budget does not.",
            ),
            ("Priya", "Fine by me."),
        ],
        &[],
        &format!(
            "## Other points\n{}\n{}\n## Tasks\n- None",
            lines[0], lines[1]
        ),
    );
    for line in lines {
        assert!(s.markdown.contains(line), "{}\n{:?}", s.markdown, s.people);
    }
}

/// vc-dense-e73d7aa9-M1: "Alex stated ... (Lena)" names two people for one remark. The meeting has
/// it from Lena only, so the line says Lena; where the named one did say it, the line stays.
#[test]
fn d157_a_report_naming_another_than_its_tag_takes_the_tag_s_name() {
    let right = "- Alex said the contractor budget needs another review (Priya)";
    let s = people_case(
        &[
            (
                "Lena",
                "The job post should also say the role can be fully remote. Right now it just says hybrid.",
            ),
            ("Alex", "The contractor budget needs another review."),
            ("Priya", "Agreed."),
        ],
        &[],
        &format!("## Other points\n- Alex stated that the job post should also say the role can be fully remote (Lena)\n{right}\n## Tasks\n- None"),
    );
    assert!(
        s.markdown.contains(
            "- Lena stated that the job post should also say the role can be fully remote (Lena)"
        ),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
    assert!(s.markdown.contains(right), "{}\n{:?}", s.markdown, s.people);
}

/// The full suite at e73d7aa9, launch-standup: the final list names the asker again beside the
/// notes' task, which the take-up already gave to Jordan. The meeting settles it: one line, Jordan's,
/// and no "owner unsure" copy.
#[test]
fn d230_an_unsure_owner_the_meeting_settles_takes_the_meeting_s_name() {
    let s = people_case(
        &[
            ("Alex", "Make sure the email mentions the new pricing page."),
            (
                "Jordan",
                "Will do. Marketing also wants a short demo video.",
            ),
        ],
        &["Alex | make sure the email mentions the new pricing page | -"],
        "## Tasks\n- Alex: make sure the email mentions the new pricing page",
    );
    let page: Vec<&String> = s
        .tasks
        .iter()
        .filter(|t| t.contains("pricing page"))
        .collect();
    assert_eq!(
        page,
        vec!["Jordan: make sure the email mentions the new pricing page"],
        "{:?}",
        s.people
    );
}

/// The same run: "Agreed, launch on March 3rd." answers someone and asks no one, so Mei's next
/// "I'll fix ..." takes nothing.
#[test]
fn d157_an_agreement_is_no_ask_for_the_next_speaker_to_take() {
    let s = people_case(
        &[
            ("Jordan", "Agreed, launch on March 3rd."),
            ("Mei", "I'll fix the payments retry bug by Thursday."),
        ],
        &["Jordan | launch on March 3rd | -"],
        "## Tasks\n- Jordan: launch on March 3rd",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t == "Jordan: launch on March 3rd (owner unsure)")
            && !s.tasks.iter().any(|t| t.starts_with("Mei: launch")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The same suite, hiring-sync run 6: "... suggesting a signing bonus to bridge the difference" is
/// Lena's proposal. What it is for is not in her words, and Alex's later "I'll draft ..." uses the
/// bonus without proposing it.
#[test]
fn d157_a_proposal_told_with_what_it_is_for_goes_to_who_made_it() {
    let s = people_case_with_flags(
        &[
            ("Alex", "Our band tops out below what she is asking."),
            ("Lena", "We could close the gap with a signing bonus."),
            ("Alex", "I'll draft the offer letter with the signing bonus."),
        ],
        &[],
        "## Important moments\n- [06:15] Alex noted the band limit, suggesting a signing bonus to bridge the difference.\n## Tasks\n- None",
        &[flag_at(6 * 60 + 15)],
    );
    assert!(
        s.markdown.contains(
            "Alex noted the band limit, and Lena suggested a signing bonus to bridge the difference."
        ),
        "{}\n{:?}",
        s.markdown,
        s.people
    );
}

/// vc-agreed-ask-L1: "Yeah, can you ... ?" opens with an agreement and still asks.
#[test]
fn d157_a_question_opening_with_yeah_is_still_an_ask() {
    let s = people_case(
        &[
            ("Alex", "Yeah, can you send the visitor list over?"),
            ("Jordan", "Will do."),
        ],
        &["Alex | send the visitor list over | -"],
        "## Tasks\n- None",
    );
    assert_eq!(
        s.tasks,
        vec!["Jordan: send the visitor list over"],
        "{:?}",
        s.people
    );
}

/// Must not change: the right credit stays, with nothing printed.
#[test]
fn d157_a_proposal_credited_to_who_said_it_stays() {
    let md = "## Important moments\n- [06:15] Lena suggested a signing bonus of $5,000 could bridge the salary gap (Lena).\n## Tasks\n- None";
    let s = credit_case(md);
    assert!(
        s.markdown
            .contains("- [06:15] Lena suggested a signing bonus"),
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().all(|p| !p.contains("credit")),
        "{:?}",
        s.people
    );
}

/// Must not change: when the credited person said it first, a later echo by someone else changes
/// nothing; and a proposal the meeting never says (under 2 words in one sentence) changes nothing.
#[test]
fn d157_a_credit_the_meeting_does_not_contradict_stays() {
    let s = people_case(
        &[
            ("Lena", BONUS_LENA),
            ("Alex", "Yes, a signing bonus of 5 thousand could close the gap."),
        ],
        &[],
        "## Decisions\n- Lena proposed a signing bonus to close the gap.\n- Alex proposed a quiet start date.\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Lena proposed a signing bonus to close the gap."),
        "{}",
        s.markdown
    );
    assert!(
        s.markdown.contains("- Alex proposed a quiet start date."),
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().all(|p| !p.contains("credit")),
        "{:?}",
        s.people
    );
}

/// Must not change, printed: when the credited person later says the proposal as fully as its first
/// speaker, who proposed it is open.
#[test]
fn d157_a_credit_two_people_said_as_fully_is_printed_not_changed() {
    let s = people_case(
        &[
            ("Lena", BONUS_LENA),
            (
                "Alex",
                "So we close the gap with a signing bonus of 5 thousand, agreed?",
            ),
        ],
        &[],
        "## Decisions\n- Alex proposed a signing bonus to close the gap.\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Alex proposed a signing bonus to close the gap."),
        "{}",
        s.markdown
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure credit:")),
        "{:?}",
        s.people
    );
}

/// The task list is not read for credits: a task line is the owner's by decision 152's rules.
#[test]
fn d157_the_task_list_is_not_read_for_credits() {
    let s = people_case(
        &[("Lena", BONUS_LENA)],
        &[],
        "## Overview\n- Hiring.\n## Tasks\n- Alex: write down that Lena proposed a signing bonus",
    );
    assert!(
        s.people.iter().all(|p| !p.contains("credit")),
        "{:?}",
        s.people
    );
}

/// A saved summary replays the credit check (check_people), so the evals can rescore saved runs.
#[test]
fn d157_a_saved_summary_replays_the_credit_check() {
    let named = vec![said(10, "Lena", BONUS_LENA), said(20, "Alex", BONUS_ALEX)];
    let (md, _, people) = check_people(
        "## Important moments\n- Alex proposed a signing bonus of $5,000 to close the gap.\n## Tasks\n- None",
        &[],
        &named,
    );
    assert!(md.contains("- Lena proposed a signing bonus"), "{md}");
    assert_eq!(people.len(), 1, "{people:?}");
}

// ---- VC vc-t7long2-L1 (dollar forms) and vc-t7norm-L2 (doubled tags): a figure must say what the
// meeting said. A "$" the model put on a number the meeting said in thousands ("$140 base" for "140
// thousand"), or on a count ("$2,400 active accounts"), says something else; "$49 dollars" says the unit
// twice. When the meeting says the number more than one way, nothing changes and the line is printed.

/// The meeting the dollar tests read: 140 said in thousands, 2,400 a count of accounts, 49 in dollars,
/// 6 both as a percent and in thousands.
fn dollar_meeting() -> Vec<Named> {
    vec![
        said(
            10,
            "Alex",
            "Our band tops out at 140 thousand, so we cannot meet 145 on base.",
        ),
        said(
            20,
            "Alex",
            "I'll draft the offer letter at 140 base plus the signing bonus.",
        ),
        said(30, "Jordan", "Our Q3 target is 2,400 active accounts."),
        said(40, "Priya", "Okay, I will use 2,400 in the forecast."),
        said(50, "Jordan", "The starter plan is 49 dollars a month."),
        said(60, "Priya", "Cloud came in 6 percent under plan."),
        said(70, "Sam", "The DevSummit trip is 6 thousand for two."),
    ]
}

/// "$140" for a number the meeting says in thousands gets its scale, in the meeting's words.
#[test]
fn l1_a_dollar_figure_that_drops_thousand_gets_it_back() {
    let (md, changed) = fix_dollars(
        "## Overview\n- The offer is $140 base plus a bonus.\n- The plan uses $140 in the model.",
        &dollar_meeting(),
    );
    assert_eq!(
        md,
        "## Overview\n- The offer is 140 thousand base plus a bonus.\n- The plan uses 140 thousand in the model."
    );
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert!(
        changed.iter().all(|c| c.starts_with("figure:")),
        "{changed:?}"
    );
}

/// A "$" on a count of things loses the "$"; a unit said twice is said once.
#[test]
fn l1_a_dollar_on_a_count_goes_and_a_doubled_unit_is_said_once() {
    let (md, _) = fix_dollars(
        "- The Q3 target is $2,400 active accounts.\n- The starter plan is $49 dollars a month.",
        &dollar_meeting(),
    );
    assert_eq!(
        md,
        "- The Q3 target is 2,400 active accounts.\n- The starter plan is $49 a month."
    );
}

/// Must not change: a figure with its scale ("$140,000", "$60k", "$5 thousand"), one the meeting never
/// says as written, or "$49" alone.
#[test]
fn l1_a_dollar_figure_with_its_scale_stays() {
    let md = "- The band tops out at $140,000.\n- Travel goes from $60k to $30k.\n- A bonus of $5 thousand.\n- The plan is $49 a month.\n- A $5,000 bonus.";
    let (out, changed) = fix_dollars(md, &dollar_meeting());
    assert_eq!(out, md);
    assert!(changed.is_empty(), "{changed:?}");
}

/// Must not change, printed: a number the meeting says both as a percent and in thousands.
#[test]
fn l1_a_number_said_two_ways_stays_and_prints() {
    let md = "- The trip costs $6 for two.";
    let (out, changed) = fix_dollars(md, &dollar_meeting());
    assert_eq!(out, md);
    assert!(
        changed.len() == 1 && changed[0].starts_with("unsure figure:"),
        "{changed:?}"
    );
}

/// The task list gets the same fix as the rest of the summary.
#[test]
fn l1_a_task_line_dollar_figure_gets_its_scale() {
    let s = people_case(
        &[
            (
                "Alex",
                "Our band tops out at 140 thousand, so we cannot meet 145 on base.",
            ),
            (
                "Alex",
                "I'll draft the offer letter at 140 base plus the signing bonus.",
            ),
        ],
        &["Alex | draft the offer letter at $140 base plus the signing bonus | -"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec![
            "Alex: draft the offer letter at 140 thousand base plus the signing bonus".to_string()
        ]
    );
    assert!(!s.markdown.contains("$140"), "{}", s.markdown);
}

/// vc-t7norm-L2: a task whose words end with its own date in brackets shows the date once.
#[test]
fn l2_a_task_ending_with_its_date_shows_it_once() {
    let s = people_case(
        &[(
            "Jordan",
            "I will decide who goes to DevSummit and tell Priya, for tracking.",
        )],
        &["Jordan | decide who goes to DevSummit and tell Priya (for tracking) | -"],
        "## Overview\n- DevSummit.\n## Tasks\n- Jordan: decide who goes to DevSummit and tell Priya (for tracking)",
    );
    assert!(
        s.tasks
            .iter()
            .all(|t| !t.contains("(for tracking) (for tracking)")),
        "{:?}",
        s.tasks
    );
    assert!(
        !s.markdown.contains("(for tracking) (for tracking)"),
        "{}",
        s.markdown
    );
    assert!(
        s.tasks.iter().any(|t| t.contains("(for tracking)")),
        "{:?}",
        s.tasks
    );
}

// ---- VC vc-t7norm-L1: twin task lines. One task listed twice, its date once in brackets and once in
// its words ("get quotes from two agencies (next Wednesday)", "get two contractor quotes by next
// Wednesday"), is one task: the date counts wherever it sits, and shows once.

/// The twins merge into one line with the date once.
#[test]
fn l1b_twins_with_the_date_in_brackets_and_in_words_are_one_task() {
    let s = people_case(
        &[(
            "Sam",
            "I will get quotes from two agencies by next Wednesday.",
        )],
        &[
            "Sam | get quotes from two agencies | next Wednesday",
            "Sam | get two contractor quotes by next Wednesday | -",
        ],
        BADGES_MD,
    );
    let sam: Vec<&String> = s.tasks.iter().filter(|t| t.starts_with("Sam:")).collect();
    assert_eq!(sam.len(), 1, "{:?}", s.tasks);
    assert_eq!(sam[0].matches("Wednesday").count(), 1, "{:?}", s.tasks);
}

/// Must not change: twins with two different dates stay two tasks, each with its date.
#[test]
fn l1b_tasks_with_different_dates_stay_two() {
    let s = people_case(
        &[("Sam", "I will get quotes from two agencies.")],
        &[
            "Sam | get quotes from two agencies | next Wednesday",
            "Sam | get two contractor quotes by next Friday | -",
        ],
        BADGES_MD,
    );
    let sam: Vec<&String> = s.tasks.iter().filter(|t| t.starts_with("Sam:")).collect();
    assert_eq!(sam.len(), 2, "{:?}", s.tasks);
    assert!(sam.iter().any(|t| t.contains("Wednesday")), "{:?}", s.tasks);
    assert!(sam.iter().any(|t| t.contains("Friday")), "{:?}", s.tasks);
}

/// Must not change: a date in brackets that the words do not end with still shows.
#[test]
fn l1b_a_date_the_words_do_not_end_with_still_shows() {
    let s = people_case(
        &[("Sam", "I will send the Friday notes.")],
        &["Sam | send the Friday notes to Mei | Monday"],
        BADGES_MD,
    );
    assert_eq!(
        s.tasks,
        vec!["Sam: send the Friday notes to Mei (Monday)".to_string()]
    );
}

// ---- VC vc-t7long2-L1 (junk lines) and VC L1 (a bullet repeated across sections): a "no date" tag
// says nothing, LaTeX marks are not words, and a topic bullet said word for word in an earlier topic is
// said once. Decisions, Important moments and the task list keep their own copies.

const JUNK_TALK: &[(&str, &str)] = &[
    ("Alex", "Let's move the launch to March 3rd."),
    ("Mei", "I will fix the retry bug."),
    ("Priya", "Cloud came in 6 percent under plan."),
];

/// "(Date: N/A)" and "(N/A)" go, from a bullet and as a task's date.
#[test]
fn l1c_no_date_tags_go() {
    let s = people_case(
        JUNK_TALK,
        &["Mei | fix the retry bug | N/A"],
        "## Decisions\n- The launch moves to March 3rd (Date: N/A) (Alex).\n- Mei fixes the retry bug (N/A).\n## Tasks\n- Mei: fix the retry bug (N/A)",
    );
    assert!(!s.markdown.contains("N/A"), "{}", s.markdown);
    assert!(
        s.markdown
            .contains("- The launch moves to March 3rd (Alex)."),
        "{}",
        s.markdown
    );
    assert_eq!(s.tasks, vec!["Mei: fix the retry bug".to_string()]);
}

/// LaTeX marks around a figure go: "$6\%$" is "6%".
#[test]
fn l1c_latex_marks_go() {
    let s = people_case(
        JUNK_TALK,
        &[],
        "## Overview\n- Cloud came in $6\\%$ under plan (Priya).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- Cloud came in 6% under plan (Priya)."),
        "{}",
        s.markdown
    );
}

/// A topic bullet said word for word in an earlier topic goes; Decisions keeps its copy.
#[test]
fn l1c_a_bullet_repeated_in_a_later_topic_goes() {
    let line = "- The launch moves to March 3rd (Alex).";
    let s = people_case(
        JUNK_TALK,
        &[],
        &format!("## launch\n{line}\n## payments\n{line}\n- Mei will fix the retry bug (Mei).\n## Decisions\n{line}\n## Tasks\n- None"),
    );
    assert_eq!(s.markdown.matches(line).count(), 2, "{}", s.markdown);
    let payments = s.markdown.split("## payments").nth(1).unwrap_or_default();
    let payments = payments.split("## Decisions").next().unwrap_or_default();
    assert!(!payments.contains(line), "{}", s.markdown);
    assert!(payments.contains("retry bug"), "{}", s.markdown);
}

/// Must not change: a bullet that differs by a word in a later topic stays.
#[test]
fn l1c_a_similar_bullet_in_a_later_topic_stays() {
    let s = people_case(
        JUNK_TALK,
        &[],
        "## launch\n- The launch moves to March 3rd (Alex).\n## payments\n- The launch moves to March 3rd for the fix (Alex).\n## Tasks\n- None",
    );
    assert!(
        s.markdown
            .contains("- The launch moves to March 3rd for the fix (Alex)."),
        "{}",
        s.markdown
    );
}

// ---- VB TJ-L5, TJ-L6 and TJ-L7: a Discussion line's owner, as the meeting said it.

/// TJ-L5: the owner says it of themselves with "let me", "I'd", "my action" or "we'll": the Discussion
/// line's task is kept.
#[test]
fn mfsum_tj_l5_let_me_and_other_first_person_forms_keep_the_task() {
    for said in [
        "Let me ask legal about the EU terms.",
        "I'd like to ask legal about the EU terms.",
        "My action is to ask legal about the EU terms.",
        "We'll ask legal about the EU terms.",
    ] {
        let s = bullet_case(
            &[("Alex", said)],
            &["Alex will ask legal about the EU terms."],
            &[],
        );
        assert_eq!(
            s.tasks,
            vec!["Alex: ask legal about the EU terms"],
            "{said}: {:?}",
            s.tasks
        );
    }
}

/// TJ-L6: "Kim asked Alex to review it. Alex agreed to send it Friday." The promise is Alex's own (the
/// mention right before its verb), not the request in the sentence before: the task is kept.
#[test]
fn mfsum_tj_l6_a_promise_after_an_earlier_request_keeps_its_task() {
    let s = bullet_case(
        &[
            ("Kim", "Alex, I asked you to review it."),
            ("Alex", "Agreed, I will send it Friday."),
        ],
        &["Kim asked Alex to review it. Alex agreed to send it Friday."],
        &[],
    );
    assert!(
        s.tasks.iter().any(|t| t.starts_with("Alex: send it")),
        "{:?}",
        s.tasks
    );
}

/// TJ-L6, must not change: "Kim asked whether Mei will send the deck" is still Kim's question.
#[test]
fn mfsum_tj_l6_a_reported_question_still_makes_no_task() {
    let s = bullet_case(
        &[
            ("Alex", "I agreed to review it."),
            ("Kim", "I wonder whether Mei will send the deck on Friday."),
            ("Mei", "Not sure yet."),
        ],
        &["Alex agreed to review it. Kim asked whether Mei will send the deck."],
        &[],
    );
    assert!(
        !s.tasks.iter().any(|t| t.starts_with("Mei:")),
        "{:?}",
        s.tasks
    );
}

/// TJ-L7: an earlier mention that is no vocative and no ask object does not make the named person the
/// one asked: "Alex's draft is late, Kim will fix it" gives Alex no task.
#[test]
fn mfsum_tj_l7_a_mention_that_is_no_ask_gives_no_task() {
    for said in [
        "Alex's draft is late, Kim will fix it.",
        "Alex sent the draft late, so I will fix it.",
    ] {
        let s = bullet_case(
            &[("Kim", said), ("Alex", "Sorry about that.")],
            &["Alex will fix it."],
            &[],
        );
        assert!(
            !s.tasks.iter().any(|t| t.starts_with("Alex:")),
            "{said}: {:?}",
            s.tasks
        );
    }
}

/// TJ-L7, must not change: "Alex, can you fix it?" (a vocative) and "I asked Alex to fix it" (an ask
/// object) still make Alex the one asked.
#[test]
fn mfsum_tj_l7_a_vocative_or_an_ask_object_still_counts() {
    for said in ["Alex, can you fix it?", "I asked Alex to fix it."] {
        let s = bullet_case(
            &[("Kim", said), ("Alex", "Sure.")],
            &["Alex will fix it."],
            &[],
        );
        assert!(
            s.tasks.iter().any(|t| t.starts_with("Alex: fix it")),
            "{said}: {:?}",
            s.tasks
        );
    }
}

// ---- Decision 152, option 3: the prompts say who a task's owner is (the model mixes up the one who asks
// and the one asked). Its effect needs a model run; this checks only that the words are there.

/// Each prompt that writes tasks says the owner is the one who will do it: the person asked.
#[test]
fn mfsum_d152_the_task_prompts_say_the_one_asked_is_the_owner() {
    const OWNER: &str = "The owner is the person who will do it; when someone asks another person to do something, the person asked is the owner.";
    for (name, prompt) in [
        ("chunk", CHUNK_PROMPT),
        ("finish", FINISH_PROMPT),
        ("reread", REREAD_PROMPT),
    ] {
        assert!(
            prompt.contains(OWNER),
            "the owner rule is missing from {name}.md"
        );
    }
}

// ---- d207 (#16's dense run 1): a fact with no name and no figure of its
// own is kept like any other. The chunk notes had these two only as Discussion bullets; the second
// reading gave each as a FACT, and each was dropped as "the notes have it" because its words were
// somewhere in the notes. A Discussion bullet is no fact the code keeps, so the final summary lost
// both ("a lock on the retry job and a test against the payment sandbox", "the bank connection step").

#[test]
fn d207_a_plain_fact_the_notes_only_discussed_is_kept() {
    let (s, llm) = two_readings(
        &[
            "The payments retry bug needs a fix before launch.",
            "A lock on the retry job and a test against the payment sandbox. Three days of work, and \
             that includes writing a regression test so it cannot come back.",
            "Marketing also wants a short demo video, about 90 seconds. They want to show the \
             dashboard and the bank connection step, and keep it simple enough for someone who has \
             never seen the product.",
        ],
        "Discussion:\n\
         - The fix for the payments retry bug requires a lock on the retry job and a test against \
         the payment sandbox, which will take three days of work, including writing a regression \
         test (Sam)\n\
         - Marketing wants a short demo video, about 90 seconds, to show the dashboard and the bank \
         connection step simply for someone who has never seen the product (Sam)\n\
         Facts:\nFACT: none\nTasks:\nTASK: none",
        "Facts:\n\
         FACT: The fix for the payments retry bug requires a lock on the retry job and a test \
         against the payment sandbox (Sam)\n\
         FACT: Marketing wants a short demo video, about 90 seconds, to show the dashboard and the \
         bank connection step (Sam)\n\
         Tasks:\nTASK: none",
        // The final reply keeps neither, as run 1's did.
        "## Overview\n- Payments and the launch video\n## Tasks\n- None",
    );
    assert!(llm.calls().iter().any(|(p, _)| second_reading(p)));
    let lines: Vec<&str> = s.markdown.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("lock") && l.contains("sandbox")),
        "{}",
        s.markdown
    );
    assert!(
        lines.iter().any(|l| l.contains("bank connection")),
        "{}",
        s.markdown
    );
}

// ---- d207 (#16's dense run 2): a task is never sent to its own owner. The chunk notes had "Lena will
// send the draft offer letter to Lena and Priya first ... (Alex)", and the final reply listed it as
// Lena's task, next to Alex's own (correct) one: Alex said he would send it to Lena and Priya.

#[test]
fn d207_a_task_sent_to_its_own_owner_is_the_one_who_said_they_would_send_it() {
    let named = vec![
        said(
            970,
            "Lena",
            "Dana asked for 140 base. I think we should add a signing bonus of 5 thousand.",
        ),
        said(
            990,
            "Alex",
            "Then I will draft the offer letter at 140 base plus the signing bonus. I will send it \
             to Lena and Priya first, and nobody sends anything to Dana before you both have read it.",
        ),
    ];
    let (_, tasks, people) = check_people(
        "## Tasks\n- None",
        &[
            "Alex: draft the offer letter at 140 base plus the signing bonus and send it to Lena and \
             Priya first"
                .to_string(),
            "Lena: send the draft offer letter to Lena and Priya first before anyone sends anything \
             to Dana"
                .to_string(),
        ],
        &named,
    );
    let letter: Vec<&String> = tasks
        .iter()
        .filter(|t| t.contains("offer letter"))
        .collect();
    assert!(!letter.is_empty(), "{tasks:?}");
    assert!(
        letter.iter().all(|t| t.starts_with("Alex: ")),
        "{tasks:?} {people:?}"
    );
}

/// d207: a task given to someone, not sent to them, keeps its owner ("Lena: send Priya the deck" is
/// Lena's), and so does one whose owner the meeting can't tell: nobody said "I" sending it to them.
#[test]
fn d207_a_task_sent_to_someone_else_or_with_no_sender_keeps_its_owner() {
    let named = vec![said(
        10,
        "Alex",
        "Lena, please send the deck to Priya. The draft goes to Lena and Priya as well.",
    )];
    let (_, tasks, _) = check_people(
        "## Tasks\n- None",
        &[
            "Lena: send the deck to Priya".to_string(),
            "Priya: send the draft to Priya and Lena".to_string(),
        ],
        &named,
    );
    assert!(
        tasks
            .iter()
            .any(|t| t.starts_with("Lena: send the deck to Priya")),
        "{tasks:?}"
    );
    assert!(
        tasks.iter().any(|t| t.starts_with("Priya: send the draft")),
        "{tasks:?}"
    );
}

/// Run 2's offer-letter turn: Lena proposes, Alex says he will send it to Lena and Priya.
fn offer_letter_said() -> Vec<Named> {
    vec![
        said(
            970,
            "Lena",
            "Dana asked for 140 base. I think we should add a signing bonus of 5 thousand.",
        ),
        said(
            990,
            "Alex",
            "Then I will draft the offer letter at 140 base plus the signing bonus. I will send it \
             to Lena and Priya first, and nobody sends anything to Dana before you both have read it.",
        ),
    ]
}

/// vc-d207-M1: the fact form of a task sent to its own owner. Run 2's summary also read "Lena will
/// send the draft offer letter to Lena and Priya first ..."; its subject is the one who said "I"
/// sending it to them.
#[test]
fn d207_a_fact_line_sent_to_its_own_subject_names_the_one_who_said_they_would_send_it() {
    let (md, _, _) = check_people(
        "## Hiring\n\
         - Lena will send the draft offer letter to Lena and Priya first before anyone sends \
         anything to Dana (Alex)\n\
         ## Tasks\n- None",
        &[],
        &offer_letter_said(),
    );
    assert!(
        md.contains("- Alex will send the draft offer letter to Lena and Priya first"),
        "{md}"
    );
    assert!(!md.contains("Lena will send the draft"), "{md}");
}

/// vc-d207-M1: a fact line sent to someone else, or one nobody said "I" sending, is left as it is.
#[test]
fn d207_a_fact_line_sent_to_someone_else_or_with_no_sender_is_untouched() {
    const MD: &str = "## Hiring\n\
                      - Lena will send the draft offer letter to Priya first (Alex)\n\
                      - Priya will send the signed contract to Priya and Dana (Alex)\n\
                      ## Tasks\n- None";
    let (md, _, _) = check_people(MD, &[], &offer_letter_said());
    assert!(
        md.contains("- Lena will send the draft offer letter to Priya first (Alex)"),
        "{md}"
    );
    assert!(
        md.contains("- Priya will send the signed contract to Priya and Dana (Alex)"),
        "{md}"
    );
}

/// vc-d207-L1: when two speakers each said "I" sending it to the owner, the task keeps its owner.
#[test]
fn d207_a_task_sent_to_its_own_owner_that_two_said_they_would_send_keeps_its_owner() {
    let named = vec![
        said(
            10,
            "Alex",
            "I will send the draft offer letter to Lena first, before anyone else sees it.",
        ),
        said(
            30,
            "Sam",
            "I will send the draft offer letter to Lena as well, so she has both versions.",
        ),
    ];
    let (_, tasks, _) = check_people(
        "## Tasks\n- None",
        &["Lena: send the draft offer letter to Lena first".to_string()],
        &named,
    );
    assert!(
        tasks
            .iter()
            .any(|t| t.starts_with("Lena: send the draft offer letter to Lena")),
        "{tasks:?}"
    );
}

/// vc-d207-L2: a speaker's full name opening the line is the subject, replaced whole: "Priya Shah
/// will send ..." becomes "Alex Moreno will send ...", not "Alex Moreno Shah will send ...".
#[test]
fn d207_a_fact_line_whose_subject_is_a_two_word_name_is_replaced_whole() {
    let named = vec![
        said(10, "Priya Shah", "Dana sent the numbers this morning."),
        said(
            30,
            "Alex Moreno",
            "I will send the deck to Priya Shah and Dana before the review.",
        ),
    ];
    let (md, _, _) = check_people(
        "## Budget\n\
         - Priya Shah will send the deck to Priya Shah and Dana before the review (Alex Moreno)\n\
         ## Tasks\n- None",
        &[],
        &named,
    );
    assert!(
        md.contains("- Alex Moreno will send the deck to Priya Shah and Dana before the review"),
        "{md}"
    );
    assert!(!md.contains("Shah will send"), "{md}");
}

/// vc-d207-L3: a speaker's whole name opening the line as a possessive ("Priya Shah's team") is not
/// the subject: the line is left as it is, though a speaker said "I" sending it to Priya Shah.
#[test]
fn d207_a_fact_line_opening_with_a_whole_name_possessive_is_untouched() {
    let named = vec![
        said(10, "Priya Shah", "Dana sent the numbers this morning."),
        said(
            30,
            "Alex Moreno",
            "I will send the deck to Priya Shah and Dana before the review.",
        ),
    ];
    for line in [
        "- Priya Shah's team will send the deck to Priya Shah and Dana before the review (Alex Moreno)",
        "- Priya Shah\u{2019}s team will send the deck to Priya Shah and Dana before the review (Alex Moreno)",
    ] {
        let (md, _, _) = check_people(
            &format!("## Budget\n{line}\n## Tasks\n- None"),
            &[],
            &named,
        );
        assert!(md.contains(line), "{md}");
    }
}

/// vc-d234r4-credit-M1: the live dense run's lines. Alex's own "Let's adopt that" is his proposal to
/// adopt it, though Lena said what "that" is.
fn loop_case(alex: &str) -> Summary {
    people_case(
        &[
            (
                "Lena",
                "Then the loop is four interviews, done in one day. That is much easier for candidates to schedule.",
            ),
            ("Alex", alex),
        ],
        &[],
        "## Hiring\n- Alex suggested adopting the four-interview, one-day loop format from next week (Alex).\n## Tasks\n- None",
    )
}

#[test]
fn d157_a_proposal_to_adopt_what_another_described_stays_the_proposer_s() {
    for alex in [
        "Let's adopt that from next week.",
        "I think we should adopt that from next week.",
        "Can we adopt that from next week?",
    ] {
        let s = loop_case(alex);
        assert!(
            s.markdown
                .contains("- Alex suggested adopting the four-interview"),
            "{alex}: {} {:?}",
            s.markdown,
            s.people
        );
    }
}

/// With no proposal of his own to adopt it, the credit is still Lena's.
#[test]
fn d157_a_credit_with_no_such_proposal_of_one_s_own_is_still_corrected() {
    let s = loop_case("Let's take a break after that.");
    assert!(
        s.markdown
            .contains("- Lena suggested adopting the four-interview"),
        "{} {:?}",
        s.markdown,
        s.people
    );
}

/// vc-dense-startdate-M1: Lena offered to ask about an earlier start date and then took it back; the
/// model listed it anyway. Every prompt that writes tasks says a plan taken back is no task.
#[test]
fn a_plan_the_meeting_takes_back_is_no_task_in_every_task_prompt() {
    for (name, prompt) in [
        ("chunk", CHUNK_PROMPT),
        ("finish", FINISH_PROMPT),
        ("reread", REREAD_PROMPT),
    ] {
        assert!(
            prompt.contains("taken back later in the meeting is not a task"),
            "{name}"
        );
    }
}

/// d292 (vc-dense-startdate-M1, P4): "taken back" alone did not move the model. Every task prompt says the general
/// rule, for part of a plan too and for decisions and open points, and that a questioned plan its owner keeps stays.
#[test]
fn d292_every_task_prompt_says_what_is_taken_back_and_what_stays() {
    for (name, prompt) in [
        ("chunk", CHUNK_PROMPT),
        ("finish", FINISH_PROMPT),
        ("reread", REREAD_PROMPT),
    ] {
        assert!(
            prompt.contains("not a task, a decision or an open point"),
            "{name}"
        );
        assert!(
            prompt.contains("and that its owner keeps, is still a task"),
            "{name}"
        );
    }
}

/// vc-d234left-credit-M1: the credited person proposing the same verb about another thing is not the
/// line's proposal; the credit is still corrected.
#[test]
fn d157_the_same_verb_about_another_thing_does_not_keep_a_credit() {
    const SAM: (&str, &str) = ("Sam", "We should move the staging job to next week.");
    let other: [&[(&str, &str)]; 3] = [
        &[SAM, ("Alex", "Let's move the launch to next week.")],
        &[SAM, ("Alex", "Let's move that launch.")],
        &[
            SAM,
            ("Priya", "The launch review clashes with the offsite."),
            ("Alex", "Let's move it."),
        ],
    ];
    for lines in other {
        let s = people_case(
            lines,
            &[],
            "## Ops\n- Alex suggested moving the staging job to next week (Alex).\n## Tasks\n- None",
        );
        assert!(
            s.markdown
                .contains("- Sam suggested moving the staging job"),
            "{lines:?}: {} {:?}",
            s.markdown,
            s.people
        );
    }
}

/// Naming the line's own thing is the proposal too.
#[test]
fn d157_a_proposal_naming_the_line_s_thing_keeps_the_credit() {
    let s = loop_case("Let's adopt the one-day loop from next week.");
    assert!(
        s.markdown
            .contains("- Alex suggested adopting the four-interview"),
        "{} {:?}",
        s.markdown,
        s.people
    );
}

/// Post-#17, owner = recipient: a task whose owner is also the one receiving it ("Mei: provide names
/// to Mei") is unsure, whatever else the meeting shows. Written apart from the eval meetings.
#[test]
fn a_task_whose_owner_also_receives_it_is_unsure() {
    let named = vec![
        said(
            10,
            "Owen",
            "I will provide the vendor list to the auditors on Friday.",
        ),
        said(
            30,
            "Tariq",
            "I will book the village hall and send a copy of the receipt round.",
        ),
        said(50, "Nadia", "I will send my seating plan to Owen tonight."),
    ];
    let (_, tasks, people) = check_people(
        "## Tasks\n- None",
        &[
            "Owen: provide the vendor list to Owen on Friday".to_string(),
            "Tariq: book the village hall and copy Tariq on the receipt".to_string(),
            "Nadia: send the seating plan to Owen tonight".to_string(),
        ],
        &named,
    );
    for (start, unsure) in [
        ("Owen: provide the vendor list", true),
        ("Tariq: book the village hall", true),
        ("Nadia: send the seating plan", false),
    ] {
        let line = tasks.iter().find(|t| t.starts_with(start));
        assert_eq!(
            line.map(|t| t.contains("(owner unsure)")),
            Some(unsure),
            "{start}: {tasks:?} {people:?}"
        );
    }
}

fn one_task_of_alex(what: &str) -> Summary {
    people_case(
        &[
            ("Alex", "No three year commit for now."),
            ("Priya", "Fine, noted."),
            ("Sam", "Noted as well."),
        ],
        &[],
        &format!("## Overview\n- The commit waits.\n## Tasks\n- Alex: {what}"),
    )
}

/// d234's dense run 2: "Alex: have Priya re-examine ..." says itself that Priya does it.
#[test]
fn d234_a_task_to_have_a_speaker_do_something_is_that_speaker_s() {
    for (what, want) in [
        (
            "have Priya re-examine the three-year commit in November",
            "Priya: re-examine the three-year commit in November",
        ),
        (
            "get Priya to re-examine the three-year commit",
            "Priya: re-examine the three-year commit",
        ),
        (
            "have Priya bring the numbers back",
            "Priya: bring the numbers back",
        ),
    ] {
        let s = one_task_of_alex(what);
        assert_eq!(s.tasks.len(), 1, "{:?} {:?}", s.tasks, s.people);
        assert!(s.tasks[0].starts_with(want), "{:?} {:?}", s.tasks, s.people);
    }
}

/// A task about a person, not done by them, stays its owner's.
#[test]
fn d234_a_task_that_only_has_a_speaker_in_it_stays_its_owner_s() {
    for what in [
        "have Priya on the call with the recruiter",
        "have Priya's numbers ready for Monday",
        "have Priya and Sam review the deck",
        "have Priya involved in the review",
        "have the deck ready by Friday",
        "have Dana sign the offer",
        "get Priya the numbers",
        "ask Priya to send the numbers",
    ] {
        let s = one_task_of_alex(what);
        assert!(
            s.tasks[0].starts_with(&format!("Alex: {what}")),
            "{what}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

// ---- "have/get <speaker> do it" on examples written apart from the eval meetings (a market stall
// and its suppliers), as the condition for merging the rule (CoS).

fn one_task_of_noor(what: &str) -> Summary {
    people_case(
        &[
            ("Noor", "The stall needs sorting before Saturday."),
            ("Hamid Rahimi", "Happy to help where I can."),
            ("Elena", "Same here."),
        ],
        &[],
        &format!("## Overview\n- The stall is booked.\n## Tasks\n- Noor: {what}"),
    )
}

/// A speaker named by their whole name or by their first name alone does what they are had to do.
#[test]
fn causative_new_examples_the_speaker_had_to_do_it_owns_it() {
    for (what, want) in [
        (
            "have Elena measure the stall frontage",
            "Elena: measure the stall frontage",
        ),
        (
            "get Elena to chase the awning supplier",
            "Elena: chase the awning supplier",
        ),
        (
            "have Hamid call the florist back",
            "Hamid Rahimi: call the florist back",
        ),
        (
            "get Hamid Rahimi to print the price cards",
            "Hamid Rahimi: print the price cards",
        ),
    ] {
        let s = one_task_of_noor(what);
        assert_eq!(s.tasks.len(), 1, "{what}: {:?} {:?}", s.tasks, s.people);
        assert!(
            s.tasks[0].starts_with(want),
            "{what}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// Having someone somewhere, or in some state, or getting them something, is the owner's task.
#[test]
fn causative_new_examples_a_task_about_a_speaker_stays_the_owner_s() {
    for what in [
        "have Elena back on the stall by noon",
        "have Elena there at six",
        "have Hamid available on Saturday",
        "have Elena over to look at the samples",
        "have Hamid ready with the van",
        "have Hamid's invoice paid",
        "get Elena a spare key",
        "get Hamid Rahimi the float on Friday",
        "have Elena up to speed",
    ] {
        let s = one_task_of_noor(what);
        assert!(
            s.tasks[0].starts_with(&format!("Noor: {what}")),
            "{what}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// The model can copy the request's "(no notes)" into its answer: the user never sees that line.
#[test]
fn the_no_notes_placeholder_never_reaches_the_summary() {
    for line in [
        "# (no notes)",
        "## (No notes)",
        "(no notes)",
        "- (no notes).",
    ] {
        let reply = format!(
            "## Overview\n- We met.\n- The stall (no notes) was agreed.\n{line}\n## Tasks\n- None"
        );
        let llm = Fake::new(move |_| reply.clone());
        let s = finish_ctx(&llm, ID, &one("Discussion:\n- met"), "", &[], &[], 5504).unwrap();
        assert!(
            !s.markdown.lines().any(|l| l.trim() == line),
            "{line}: {}",
            s.markdown
        );
        assert!(s.markdown.contains("We met."), "{line}: {}", s.markdown);
    }
}

/// Something done to a speaker is not their task, with a participle that has no "-ed" too.
#[test]
fn causative_something_done_to_a_speaker_stays_the_owner_s() {
    for what in [
        "have Elena kept in the loop",
        "have Elena brought up to speed",
        "have Hamid told about the gate code",
        "have Hamid Rahimi sent the floor plan",
        "have Elena met at the gate",
        "have Elena given a lift",
        "have Hamid taken through the checklist",
    ] {
        let s = one_task_of_noor(what);
        assert!(
            s.tasks[0].starts_with(&format!("Noor: {what}")),
            "{what}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// fe1-f3-ownerprefix-L1: "Owner" is the request's label, not a person.
#[test]
fn a_task_labelled_owner_is_the_named_person_s() {
    let lines = [
        (
            "Soraya",
            "Hugo, can you send the final menu to the printer?",
        ),
        ("Hugo", "I'll send it Monday morning."),
    ];
    let s = people_case(
        &lines,
        &[],
        "## Overview\n- The menu is settled.\n## Tasks\n- Owner: Hugo will send the final menu to the printer by Monday morning",
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    assert!(
        s.tasks[0].starts_with("Hugo: send the final menu to the printer"),
        "{:?}",
        s.tasks
    );
    assert!(
        !s.tasks.iter().any(|t| t.starts_with("Owner")),
        "{:?}",
        s.tasks
    );
}

/// With no name after the label the task is ownerless, and one the list already holds is not
/// listed again.
#[test]
fn a_task_labelled_owner_is_listed_once() {
    let lines = [
        (
            "Soraya",
            "Hugo, can you send the final menu to the printer?",
        ),
        ("Hugo", "I'll send it Monday morning."),
    ];
    let s = people_case(
        &lines,
        &[],
        "## Overview\n- The menu is settled.\n## Tasks\n- Owner: Hugo will send the final menu to the printer by Monday\n- Hugo: send the final menu to the printer (Monday)",
    );
    assert_eq!(s.tasks.len(), 1, "{:?}", s.tasks);
    let s = people_case(
        &lines,
        &[],
        "## Overview\n- The menu is settled.\n## Tasks\n- Owner: send the final menu to the printer",
    );
    assert!(
        !s.tasks.iter().any(|t| t.starts_with("Owner")),
        "{:?}",
        s.tasks
    );
}

// ---- d243: "Name, can we ..." asks the named person (new examples, apart from the fixtures).

/// The ask says the task's verb: the named person has it.
#[test]
fn d243_a_named_can_we_ask_with_the_verb_is_the_asked_person_s() {
    let s = people_case(
        &[
            (
                "Elena",
                "The awning fabric is cheaper online. Hamid, can we check the awning prices again on Friday?",
            ),
            ("Hamid", "Yes, Friday works."),
        ],
        &[],
        "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Hamid: check the awning prices")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// The ask says "it": the thing is the sentence before it, and the task's own verb ("recount") is not
/// in the ask.
#[test]
fn d243_a_named_can_we_ask_about_it_is_the_asked_person_s() {
    let s = people_case(
        &[
            (
                "Elena",
                "The cash float needs counting twice before the market opens. Noor, could we go over it again on Friday evening?",
            ),
            ("Noor", "Fine by me."),
        ],
        &[],
        "## Overview\n- The float.\n## Tasks\n- Elena: recount the cash float on Friday evening",
    );
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Noor: recount the cash float")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// No name, or "let's", or "we should", is the speaker's own plan (or open), never the named person's.
#[test]
fn d243_a_shared_plan_is_not_a_request_to_the_named_person() {
    for ask in [
        "The cash float needs counting twice before the market opens. Let's go over it again on Friday evening.",
        "The cash float needs counting twice before the market opens. Noor, we should go over it again on Friday evening.",
        "The cash float needs counting twice before the market opens. Can we go over it again on Friday evening?",
        "The cash float needs counting twice before the market opens. Noor, I can go over it again on Friday evening.",
    ] {
        let s = people_case(
            &[("Elena", ask), ("Noor", "Fine by me.")],
            &[],
            "## Overview\n- The float.\n## Tasks\n- Elena: recount the cash float on Friday evening",
        );
        assert!(
            s.tasks.iter().all(|t| !t.starts_with("Noor:")),
            "{ask}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// d243, vc-p4-prose-L1: the speaker asks "Name, can we ..." and then says they will do it
/// themselves: it is not moved to the named person; Elena's own "I will" keeps it hers, and the
/// meeting's mixed ask is printed.
#[test]
fn d243_a_named_ask_the_speaker_then_takes_back_stays_open() {
    let s = people_case(
        &[
            (
                "Elena",
                "The awning fabric is cheaper online. Hamid, can we check the awning prices again on Friday? Actually I will check the awning prices again on Friday myself.",
            ),
            ("Hamid", "Fine."),
        ],
        &["Elena | check the awning prices again on Friday | -"],
        "## Overview\n- The awning.\n## Tasks\n- None",
    );
    assert!(
        s.tasks.iter().all(|t| !t.starts_with("Hamid:")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    assert_eq!(
        s.tasks,
        vec!["Elena: check the awning prices again on Friday".to_string()],
        "{:?}",
        s.people
    );
    assert!(
        s.people.iter().any(|p| p.starts_with("unsure owner:")),
        "{:?}",
        s.people
    );
}

/// dictfe-owner2-anyway-M1: a first word with a comma that names nobody in the meeting is no request to a person:
/// the task's owner is never renamed to it.
#[test]
fn d243_a_first_word_that_is_no_speaker_never_becomes_the_owner() {
    for first in ["Anyway", "Team", "Maybe", "Everyone", "Otherwise"] {
        let ask = format!(
            "The awning fabric is cheaper online. {first}, can we check the awning prices again on Friday?"
        );
        let s = people_case(
            &[("Elena", ask.as_str()), ("Noor", "Fine by me.")],
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert!(
            s.tasks.len() == 1 && s.tasks[0].starts_with("Elena: check the awning prices"),
            "{first}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// VB on anyway-M1: a speaker whose name is also a common word ("Will") is still asked by name: the asker is not left
/// as the sure owner.
#[test]
fn d243_a_speaker_named_will_is_still_asked_by_name() {
    let s = people_case(
        &[
            (
                "Elena",
                "The awning fabric is cheaper online. Will, can we check the awning prices again on Friday?",
            ),
            ("Will", "Yes, Friday works."),
        ],
        &[],
        "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
    );
    assert!(
        s.tasks.len() == 1
            && (s.tasks[0].starts_with("Will:") || s.tasks[0].contains("(owner unsure)")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
}

/// dictfe-owner2-anyway-M1, when she also says she will: "Anyway, can we" asks nobody by name, so
/// her own promise keeps the task hers, not unsure.
#[test]
fn d243_an_opener_before_can_we_leaves_their_own_promise_theirs() {
    for first in ["Anyway", "Team", "Maybe", "Everyone", "Otherwise"] {
        let line = format!(
            "The awning fabric is cheaper online. {first}, can we check the awning prices again on Friday? I will check the awning prices again on Friday."
        );
        let s = people_case(
            &[("Elena", line.as_str()), ("Noor", "Fine by me.")],
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert_eq!(
            s.tasks,
            vec!["Elena: check the awning prices again on Friday".to_string()],
            "{first}: {:?}",
            s.people
        );
    }
}

/// dictfe-owner2-anyway-M1: "Anyway, can we, with Noor, check ..." asks nobody by name, so the task
/// is not handed to Noor, who is only joining in.
#[test]
fn d243_an_opener_before_can_we_hands_the_task_to_nobody_named_after_it() {
    for first in ["Anyway", "Team", "Maybe", "Everyone", "Otherwise"] {
        let line = format!(
            "The awning fabric is cheaper online. {first}, can we, with Noor, check the awning prices again on Friday?"
        );
        let s = people_case(
            &[("Elena", line.as_str()), ("Noor", "Fine by me.")],
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert!(
            s.tasks.len() == 1 && s.tasks[0].starts_with("Elena: check the awning prices"),
            "{first}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// VC on anyway-M1: "Theo, can we ..." with Theo silent no longer names Theo (d307), and the asker is
/// never left as the sure owner.
#[test]
fn d243_a_can_we_ask_to_a_silent_name_leaves_the_asker_unsure() {
    let ask =
        "The awning fabric is cheaper online. Theo, can we check the awning prices again on Friday?";
    for reply in ["Fine by me.", "Morning.", ""] {
        let mut lines = vec![("Elena", ask)];
        if !reply.is_empty() {
            lines.push(("Noor", reply));
        }
        let s = people_case(
            &lines,
            &[],
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        assert!(
            s.tasks.len() == 1
                && s.tasks[0].starts_with("Elena: check the awning prices")
                && s.tasks[0].contains("(owner unsure)"),
            "{reply:?}: {:?} {:?}",
            s.tasks,
            s.people
        );
    }
}

/// Real-model take-back run on 7b2dd679: the notes gave one task to two people, the list's check moved
/// the wrong copy to the one who said it, and the put-back guard then added the old copy again.
#[test]
fn d230_a_moved_task_is_not_put_back_under_its_old_owner() {
    let s = people_case(
        &[
            ("Farid", "I'll order 40 folding chairs by Friday."),
            ("Tom", "I'll book the hall on Monday."),
        ],
        &[
            "Farid | order 40 folding chairs | Friday",
            "Tom | order 40 folding chairs | Friday",
            "Tom | book the hall | Monday",
        ],
        "## Overview\n- The fete needs chairs and a hall.\n## Tasks\n\
         - Farid: order 40 folding chairs (Friday)\n- Tom: book the hall (Monday)",
    );
    assert!(
        !s.tasks
            .iter()
            .any(|t| t.starts_with("Tom") && t.contains("chairs")),
        "{:?} {:?}",
        s.tasks,
        s.people
    );
    // The one who said it keeps it, and the old owner's own task is still there.
    assert!(
        s.tasks
            .iter()
            .any(|t| t.starts_with("Farid: order 40 folding chairs")),
        "{:?}",
        s.tasks
    );
    assert!(
        s.tasks.iter().any(|t| t.starts_with("Tom: book the hall")),
        "{:?}",
        s.tasks
    );
    assert_eq!(s.tasks.len(), 2, "{:?} {:?}", s.tasks, s.people);
}
