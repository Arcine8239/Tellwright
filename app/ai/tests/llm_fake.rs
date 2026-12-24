//! D1-LLM against a scripted llama-server (tiny_http): one test per queue rule, plus health.
//! The fake replies with the user message's words, one token per word, `delay` apart.

use serde_json::Value;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    JobHandle, Llm, Outcome, Priority, Prompt, Queue, Recorded, Sampling, Server, MAX_REPLY_TOKENS,
};

#[derive(Debug, Clone)]
struct Request {
    system: String,
    user: String,
    prefill: bool,
    /// The request said `chat_template_kwargs.enable_thinking: false`.
    thinking_off: bool,
    /// The temperature the request sent (decision 43).
    temperature: Option<f64>,
    /// The reply cap the request sent (LF-M1: a final meeting summary asks for more).
    max_tokens: Option<u64>,
    started: Instant,
    finished: Option<Instant>,
}

struct FakeLlama {
    url: String,
    log: Arc<Mutex<Vec<Request>>>,
}

/// Streams SSE chunks with a pause before each.
struct SlowBody {
    chunks: Vec<Vec<u8>>,
    next: usize,
    pos: usize,
    delay: Duration,
    on_end: Option<Box<dyn FnOnce() + Send>>,
}

impl Read for SlowBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.next >= self.chunks.len() {
            if let Some(f) = self.on_end.take() {
                f();
            }
            return Ok(0);
        }
        if self.pos == 0 {
            std::thread::sleep(self.delay);
        }
        let chunk = &self.chunks[self.next];
        let n = buf.len().min(chunk.len() - self.pos);
        buf[..n].copy_from_slice(&chunk[self.pos..self.pos + n]);
        self.pos += n;
        if self.pos == chunk.len() {
            self.next += 1;
            self.pos = 0;
        }
        Ok(n)
    }
}

impl FakeLlama {
    fn start(delay: Duration, ready_after: Duration) -> FakeLlama {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let born = Instant::now();
        let (srv, lg) = (server.clone(), log.clone());
        std::thread::spawn(move || {
            for mut req in srv.incoming_requests() {
                let lg = lg.clone();
                std::thread::spawn(move || {
                    if req.url() == "/health" {
                        let code: u16 = if born.elapsed() >= ready_after {
                            200
                        } else {
                            503
                        };
                        let _ = req.respond(tiny_http::Response::empty(code));
                        return;
                    }
                    let mut body = String::new();
                    req.as_reader().read_to_string(&mut body).unwrap();
                    let v: Value = serde_json::from_str(&body).unwrap();
                    let system = v["messages"][0]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let user = v["messages"][1]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let prefill = v.get("n_predict").and_then(Value::as_i64) == Some(0);
                    let thinking_off = v.pointer("/chat_template_kwargs/enable_thinking")
                        == Some(&Value::Bool(false));
                    let temperature = v.get("temperature").and_then(Value::as_f64);
                    let max_tokens = v.get("max_tokens").and_then(Value::as_u64);
                    let idx = {
                        let mut l = lg.lock().unwrap();
                        l.push(Request {
                            system,
                            user: user.clone(),
                            prefill,
                            thinking_off,
                            temperature,
                            max_tokens,
                            started: Instant::now(),
                            finished: None,
                        });
                        l.len() - 1
                    };
                    if prefill {
                        lg.lock().unwrap()[idx].finished = Some(Instant::now());
                        let _ = req.respond(tiny_http::Response::from_string("{}"));
                        return;
                    }
                    let mut chunks: Vec<Vec<u8>> = user
                        .split_whitespace()
                        .map(|w| {
                            let d = serde_json::json!({"choices": [{"delta": {"content": format!("{w} ")}}]});
                            format!("data: {d}\n\n").into_bytes()
                        })
                        .collect();
                    // A user message starting "CUT" ends as if it hit the reply length cap.
                    if user.starts_with("CUT") {
                        let d = serde_json::json!({"choices": [{"delta": {}, "finish_reason": "length"}]});
                        chunks.push(format!("data: {d}\n\n").into_bytes());
                    }
                    // "EOF" ends the stream with no end marker; "ERR" sends an error event instead.
                    if user.starts_with("ERR") {
                        chunks.push(
                            b"data: {\"error\":{\"code\":500,\"message\":\"boom\"}}\n\n".to_vec(),
                        );
                    } else if !user.starts_with("EOF") {
                        chunks.push(b"data: [DONE]\n\n".to_vec());
                    }
                    let done = lg.clone();
                    let body = SlowBody {
                        chunks,
                        next: 0,
                        pos: 0,
                        delay,
                        on_end: Some(Box::new(move || {
                            done.lock().unwrap()[idx].finished = Some(Instant::now())
                        })),
                    };
                    let resp = tiny_http::Response::new(
                        tiny_http::StatusCode(200),
                        vec![],
                        body,
                        None,
                        None,
                    );
                    let _ = req.respond(resp);
                });
            }
        });
        FakeLlama { url, log }
    }

    fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }

    /// The user messages of the chat requests (not prefills), in start order.
    fn users(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter(|r| !r.prefill)
            .map(|r| r.user)
            .collect()
    }
}

fn wait_until(what: &str, timeout: Duration, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn prompt(prefix: &str, suffix: &str) -> Prompt {
    Prompt {
        prefix: prefix.into(),
        suffix: suffix.into(),
    }
}

/// Everything the handle delivers until its channel closes.
fn collect(h: &JobHandle) -> Vec<String> {
    h.tokens.iter().collect()
}

const FAST: Duration = Duration::from_millis(5);
const SLOW: Duration = Duration::from_millis(60);
const QUIET: Duration = Duration::from_millis(300);

#[test]
fn tokens_stream_in_order() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let h = q.submit(
        prompt("sys", "one two three four five"),
        Priority::Dictation,
    );
    assert_eq!(
        collect(&h),
        vec!["one ", "two ", "three ", "four ", "five "]
    );
    let r = &fake.requests()[0];
    assert_eq!(
        (r.system.as_str(), r.user.as_str()),
        ("sys", "one two three four five")
    );
}

#[test]
fn queue_runs_dictation_first() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(Duration::ZERO);
    q.set_dictation_open(true);
    let r = q.submit(prompt("r", "rulesheet job"), Priority::Rulesheet);
    let m = q.submit(prompt("m", "meeting job"), Priority::Meeting);
    let d = q.submit(prompt("d", "dictation job"), Priority::Dictation);
    collect(&d);
    q.set_dictation_open(false);
    collect(&m);
    collect(&r);
    assert_eq!(
        fake.users(),
        vec!["dictation job", "meeting job", "rulesheet job"]
    );
}

#[test]
fn no_lower_job_during_open_dictation() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(Duration::ZERO);
    q.set_dictation_open(true);
    let m = q.submit(prompt("m", "meeting chunk"), Priority::Meeting);
    let r = q.submit(prompt("r", "rulesheet batch"), Priority::Rulesheet);
    std::thread::sleep(QUIET);
    assert!(
        fake.requests().is_empty(),
        "nothing may start while dictation is open"
    );
    q.set_dictation_open(false);
    assert_eq!(
        collect(&m),
        vec!["meeting chunk "],
        "a lower job's reply arrives whole"
    );
    assert_eq!(collect(&r), vec!["rulesheet batch "]);
}

#[test]
fn dictation_preempts_meeting() {
    let fake = FakeLlama::start(SLOW, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let long = "a b c d e f g h i j k l";
    let m = q.submit(prompt("m", long), Priority::Meeting);
    wait_until("the meeting job to start", Duration::from_secs(5), || {
        fake.requests().len() == 1
    });
    std::thread::sleep(SLOW * 2);
    let d = q.submit(prompt("d", "dictate now"), Priority::Dictation);
    assert_eq!(collect(&d), vec!["dictate ", "now "]);
    // Its reply comes once, whole, from the restart.
    assert_eq!(collect(&m), vec!["a b c d e f g h i j k l ".to_string()]);
    // The fake's own "finished" mark can't see a dropped client, so the restart is the evidence of the cut.
    assert_eq!(
        fake.users(),
        vec![long, "dictate now", long],
        "the meeting was cut off and restarted"
    );
}

#[test]
fn preempted_job_restarts_at_front() {
    let fake = FakeLlama::start(SLOW, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let m1 = q.submit(prompt("m1", "first meeting chunk here"), Priority::Meeting);
    wait_until("m1 to start", Duration::from_secs(5), || {
        fake.requests().len() == 1
    });
    let m2 = q.submit(prompt("m2", "second meeting chunk"), Priority::Meeting);
    let d = q.submit(prompt("d", "dictation"), Priority::Dictation);
    collect(&d);
    collect(&m1);
    collect(&m2);
    assert_eq!(
        fake.users(),
        vec![
            "first meeting chunk here",
            "dictation",
            "first meeting chunk here",
            "second meeting chunk"
        ]
    );
}

#[test]
fn dictation_cancels_rulesheet() {
    let fake = FakeLlama::start(SLOW, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(Duration::ZERO);
    let r = q.submit(prompt("r", "w1 w2 w3 w4 w5 w6 w7 w8"), Priority::Rulesheet);
    wait_until("the rulesheet job to start", Duration::from_secs(5), || {
        fake.requests().len() == 1
    });
    let d = q.submit(prompt("d", "quick"), Priority::Dictation);
    collect(&d);
    assert_eq!(collect(&r), vec!["w1 w2 w3 w4 w5 w6 w7 w8 ".to_string()]);
    assert_eq!(
        fake.users(),
        vec![
            "w1 w2 w3 w4 w5 w6 w7 w8",
            "quick",
            "w1 w2 w3 w4 w5 w6 w7 w8"
        ]
    );
}

#[test]
fn one_pending_prefill() {
    let fake = FakeLlama::start(SLOW, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_prefix_reuse(true);
    let d = q.submit(prompt("d", "busy busy busy busy"), Priority::Dictation);
    wait_until("the dictation job to start", Duration::from_secs(5), || {
        fake.requests().len() == 1
    });
    q.prefill("prefix one");
    q.prefill("prefix two");
    q.prefill("prefix three");
    collect(&d);
    wait_until("the prefill", Duration::from_secs(5), || {
        fake.requests().iter().any(|r| r.prefill)
    });
    std::thread::sleep(QUIET);
    let prefills: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|r| r.prefill)
        .map(|r| r.system)
        .collect();
    assert_eq!(prefills, vec!["prefix three"]);
}

#[test]
fn prefill_is_noop_when_reuse_off() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    q.prefill("a prefix");
    std::thread::sleep(QUIET);
    assert!(fake.requests().is_empty());
}

#[test]
fn meeting_chunks_coalesce() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    q.set_dictation_open(true);
    let a = q.submit_keyed(
        prompt("summarise", "chunk one"),
        Priority::Meeting,
        "meeting-1",
    );
    let b = q.submit_keyed(
        prompt("summarise", "chunk two"),
        Priority::Meeting,
        "meeting-1",
    );
    let other = q.submit_keyed(
        prompt("final summary", "all of it"),
        Priority::Meeting,
        "meeting-1",
    );
    q.set_dictation_open(false);
    assert!(
        collect(&a).is_empty(),
        "the older handle closes empty: its chunk rode in the next"
    );
    assert_eq!(collect(&b), vec!["chunk one chunk two ".to_string()]);
    collect(&other);
    assert_eq!(
        fake.users(),
        vec!["chunk one\n\nchunk two", "all of it"],
        "a different prefix never merges"
    );
}

// VB M2 (privacy): two meetings in flight never merge, even with the same prompt prefix; and a job
// sent without a merge key never merges.
#[test]
fn two_meetings_never_merge() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    q.set_dictation_open(true);
    let a = q.submit_keyed(
        prompt("summarise", "meeting A chunk"),
        Priority::Meeting,
        "meeting-A",
    );
    let b = q.submit_keyed(
        prompt("summarise", "meeting B chunk"),
        Priority::Meeting,
        "meeting-B",
    );
    let c = q.submit(prompt("summarise", "no key one"), Priority::Meeting);
    let d = q.submit(prompt("summarise", "no key two"), Priority::Meeting);
    q.set_dictation_open(false);
    for h in [&a, &b, &c, &d] {
        collect(h);
        assert_eq!(h.outcome(), Outcome::Done);
    }
    let users = fake.users();
    assert_eq!(users.len(), 4, "{users:?}");
    assert!(
        users
            .iter()
            .all(|u| !(u.contains("meeting A") && u.contains("meeting B"))),
        "{users:?}"
    );
}

#[test]
fn meeting_chunks_stay_within_ctx() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_ctx_size(1200);
    q.set_dictation_open(true);
    let big = "word ".repeat(250);
    let handles: Vec<JobHandle> = (0..2)
        .map(|_| q.submit_keyed(prompt("s", &big), Priority::Meeting, "meeting-1"))
        .collect();
    q.set_dictation_open(false);
    for h in &handles {
        collect(h);
    }
    assert_eq!(
        fake.users().len(),
        2,
        "two chunks that don't fit together stay apart"
    );
}

#[test]
fn rulesheet_waits_60s_idle() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let idle = Duration::from_millis(400);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(idle);
    let d = q.submit(prompt("d", "dictation"), Priority::Dictation);
    let r = q.submit(prompt("r", "rules"), Priority::Rulesheet);
    collect(&d);
    collect(&r);
    let reqs = fake.requests();
    let gap = reqs[1].started - reqs[0].finished.unwrap();
    assert!(
        gap >= idle - Duration::from_millis(50),
        "the rulesheet started {gap:?} after the last job"
    );
}

#[test]
fn final_summary_before_rulesheet() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(Duration::ZERO);
    q.set_dictation_open(true);
    let r = q.submit(prompt("r", "weekly rules"), Priority::Rulesheet);
    let f = q.submit(prompt("final", "final summary"), Priority::Meeting);
    std::thread::sleep(QUIET);
    assert!(
        fake.requests().is_empty(),
        "the final summary waits for the open dictation"
    );
    q.set_dictation_open(false);
    collect(&f);
    collect(&r);
    assert_eq!(fake.users(), vec!["final summary", "weekly rules"]);
}

// VB H2: every handle learns how its job ended, so a failed or cut-short draft shows an error card.
#[test]
fn outcome_reports_how_each_job_ended() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let ended = |h: &JobHandle| {
        collect(h);
        h.outcome()
    };
    assert_eq!(
        ended(&q.submit(prompt("d", "all fine"), Priority::Dictation)),
        Outcome::Done
    );
    assert_eq!(
        ended(&q.submit(prompt("d", "CUT at the cap"), Priority::Dictation)),
        Outcome::Truncated
    );
    assert!(matches!(
        ended(&q.submit(prompt("d", "ERR mid stream"), Priority::Dictation)),
        Outcome::Failed(_)
    ));
    let eof = ended(&q.submit(prompt("d", "EOF cut short"), Priority::Dictation));
    assert!(
        matches!(&eof, Outcome::Failed(why) if why.contains("ended before")),
        "{eof:?}"
    );

    q.set_dictation_open(true);
    let older = q.submit_keyed(prompt("s", "chunk one"), Priority::Meeting, "meeting-1");
    let newer = q.submit_keyed(prompt("s", "chunk two"), Priority::Meeting, "meeting-1");
    let dropped = q.submit(prompt("x", "never"), Priority::Meeting);
    dropped.cancel();
    q.set_dictation_open(false);
    assert_eq!(ended(&older), Outcome::Merged);
    assert_eq!(ended(&newer), Outcome::Done);
    assert_eq!(ended(&dropped), Outcome::Cancelled);

    // A server that isn't there: Failed, never a silent empty reply.
    let gone = Queue::new("http://127.0.0.1:9".into());
    assert!(matches!(
        ended(&gone.submit(prompt("d", "hi"), Priority::Dictation)),
        Outcome::Failed(_)
    ));
}

#[test]
fn cancelled_job_never_runs() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    q.set_dictation_open(true);
    let m = q.submit(prompt("m", "never"), Priority::Meeting);
    m.cancel();
    q.set_dictation_open(false);
    assert!(collect(&m).is_empty());
    assert!(fake.requests().is_empty());
}

#[test]
fn truncated_lower_reply_is_dropped() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_rulesheet_idle(Duration::ZERO);
    let r = q.submit(prompt("r", "CUT - rule one - rule tw"), Priority::Rulesheet);
    assert!(
        collect(&r).is_empty(),
        "a half reply must never be taken for a whole one"
    );
    let d = q.submit(prompt("d", "CUT streamed anyway"), Priority::Dictation);
    assert_eq!(
        collect(&d),
        vec!["CUT ", "streamed ", "anyway "],
        "dictation tokens are already out"
    );
}

// VB H1: a stream that stops without its end marker, or sends an error event, is not a whole reply.
#[test]
fn unfinished_or_failed_stream_is_not_a_reply() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    for text in ["EOF half a meeting summary", "ERR then nothing"] {
        let m = q.submit(prompt("m", text), Priority::Meeting);
        assert!(
            collect(&m).is_empty(),
            "{text:?} was taken as a finished reply"
        );
    }
}

// VB H3: opening a dictation hands the slot back at once; the running meeting job restarts later.
#[test]
fn dictation_open_preempts_running_meeting() {
    let fake = FakeLlama::start(SLOW, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let long = "a b c d e f g h i j k l";
    let m = q.submit(prompt("m", long), Priority::Meeting);
    wait_until("the meeting job to start", Duration::from_secs(5), || {
        fake.requests().len() == 1
    });
    q.set_dictation_open(true);
    std::thread::sleep(SLOW * 4);
    assert_eq!(
        fake.requests().len(),
        1,
        "nothing restarts while dictation is open"
    );
    q.set_dictation_open(false);
    assert_eq!(
        collect(&m),
        vec!["a b c d e f g h i j k l ".to_string()],
        "one whole reply, from the restart"
    );
    assert_eq!(fake.users(), vec![long, long]);
}

// Thinking is off on the wire, for both request kinds (a streamed job and a prefill).
#[test]
fn thinking_off_on_the_wire() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone()).with_prefix_reuse(true);
    q.prefill("a prefix");
    wait_until("the prefill", Duration::from_secs(5), || {
        fake.requests().iter().any(|r| r.prefill)
    });
    collect(&q.submit(prompt("sys", "hello there"), Priority::Dictation));
    let reqs = fake.requests();
    assert_eq!(reqs.iter().filter(|r| r.prefill).count(), 1);
    assert_eq!(reqs.iter().filter(|r| !r.prefill).count(), 1);
    assert!(
        reqs.iter().all(|r| r.thinking_off),
        "a request left thinking on: {reqs:?}"
    );
}

// A server that ignores enable_thinking: its thinking block never reaches the caller.
#[test]
fn think_block_never_reaches_the_caller() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let tokens = collect(&q.submit(
        prompt("d", "<think>hidden plan</think> visible words"),
        Priority::Dictation,
    ));
    let text: String = tokens.concat();
    assert_eq!(text.trim(), "visible words");
    assert!(
        !text.contains("hidden") && !text.contains("think"),
        "{text:?}"
    );
}

#[test]
fn ready_flips_after_health() {
    let fake = FakeLlama::start(FAST, Duration::from_secs(2));
    let started = Instant::now();
    let server = Server::watch(fake.url.clone());
    assert!(!server.ready());
    assert_eq!(server.url(), fake.url);
    wait_until("ready", Duration::from_secs(6), || server.ready());
    assert!(
        started.elapsed() >= Duration::from_millis(1900),
        "ready too early: {:?}",
        started.elapsed()
    );
}

/// The temperatures of the chat requests (not prefills), in start order.
fn temperatures(fake: &FakeLlama) -> Vec<f64> {
    fake.requests()
        .into_iter()
        .filter(|r| !r.prefill)
        .map(|r| r.temperature.expect("every request sends a temperature"))
        .collect()
}

fn close(got: f64, want: f64) -> bool {
    // f32 to JSON: 0.2 arrives as 0.20000000298...
    (got - want).abs() < 1e-6
}

/// Decision 43: a light edit sends the low temperature; a plain submit is styled.
#[test]
fn light_request_sends_low_temperature() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    collect(&q.submit_sampled(
        prompt("p", "light edit"),
        Priority::Dictation,
        Sampling::Light,
    ));
    collect(&q.submit(prompt("p", "styled"), Priority::Dictation));
    let t = temperatures(&fake);
    assert!(close(t[0], 0.2) && close(t[1], 0.8), "{t:?}");
}

/// Decision 43: a meeting job (keyed, styled) sends the styled temperature.
#[test]
fn styled_request_sends_recorded_temperature() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::from_recorded(fake.url.clone(), &Recorded::load().unwrap());
    collect(&q.submit_keyed(prompt("m", "chunk"), Priority::Meeting, "7"));
    let t = temperatures(&fake);
    assert!(close(t[0], 0.8), "{t:?}");
}

/// Decision 43: a model's own temperature in recorded.toml wins over the default.
#[test]
fn recorded_override_wins() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let r = Recorded {
        light_temperature: Some(0.1),
        ..Recorded::load().unwrap()
    };
    let q = Queue::from_recorded(fake.url.clone(), &r);
    collect(&q.submit_sampled(prompt("p", "light"), Priority::Dictation, Sampling::Light));
    collect(&q.submit_sampled(prompt("p", "styled"), Priority::Dictation, Sampling::Styled));
    let t = temperatures(&fake);
    assert!(close(t[0], 0.1) && close(t[1], 0.8), "{t:?}");
}

// LF-M1 (CoS ruling): a meeting reply cut at its cap is handed back, so a summary is never lost
// to the cap; and a capped submit (the final summary's 3072) sends its own max_tokens, while
// every other request keeps MAX_REPLY_TOKENS.
#[test]
fn a_cut_meeting_reply_is_handed_back_and_a_capped_job_sends_its_cap() {
    let fake = FakeLlama::start(FAST, Duration::ZERO);
    let q = Queue::new(fake.url.clone());
    let h = q.submit_keyed_capped(
        prompt("s", "CUT the final summary"),
        Priority::Meeting,
        "m1",
        3072,
    );
    let text = collect(&h).concat();
    assert_eq!(h.outcome(), Outcome::Truncated);
    assert_eq!(text.trim(), "CUT the final summary");
    let plain = q.submit_keyed(prompt("s", "a chunk"), Priority::Meeting, "m1");
    collect(&plain);
    let caps: Vec<Option<u64>> = fake.requests().iter().map(|r| r.max_tokens).collect();
    assert_eq!(caps, vec![Some(3072), Some(MAX_REPLY_TOKENS as u64)]);
}
