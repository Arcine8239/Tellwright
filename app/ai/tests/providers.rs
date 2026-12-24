//! Text providers against local stub servers: no real service, no real key.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    Backend, Launcher, Llm, Models, Outcome, Priority, Prompt, Queue, Recorded, Role, Router,
    Running, Sampling, Server,
};
use whisper_ai::meeting::asr::{Segment, Track};
use whisper_ai::meeting::names::{NameSource, Named};
use whisper_ai::meeting::summary::{finish_with, Settings, FINISH_PROMPT};
use whisper_ai::providers::{
    code_in, context_of, list_models, Api, ApiKey, Endpoint, Error, Kind, Limits, Model, TextModel,
};

const KEY: &str = "sk-SECRET-stub-key";

#[derive(Debug, Clone)]
struct Got {
    line: String,
    headers: String,
    body: Value,
}

/// Answers each request with what `reply` writes; keeps what came.
struct Stub {
    port: u16,
    got: Arc<Mutex<Vec<Got>>>,
}

impl Stub {
    fn start(reply: impl Fn(usize, &Got, &mut TcpStream) + Send + Sync + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let got = Arc::new(Mutex::new(Vec::new()));
        let (log, reply) = (got.clone(), Arc::new(reply));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (log, reply) = (log.clone(), reply.clone());
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let Some(g) = read_request(&mut stream) else {
                        return;
                    };
                    let n = {
                        let mut log = log.lock().unwrap();
                        log.push(g.clone());
                        log.len() - 1
                    };
                    reply(n, &g, &mut stream);
                });
            }
        });
        Stub { port, got }
    }

    fn sending(status: u16, body: &str) -> Stub {
        let body = body.to_string();
        Stub::start(move |_, _, s| respond(s, status, "", &body))
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn at(&self, api: Api) -> Endpoint {
        Endpoint::new(&self.url(), false, api, ApiKey::new(KEY), "Stub").unwrap()
    }

    fn model(&self, api: Api) -> TextModel {
        TextModel::new(self.at(api), "m1")
    }

    fn got(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Got> {
    let mut r = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let (mut headers, mut length) = (String::new(), 0);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? <= 2 {
            break;
        }
        if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().ok()?;
        }
        headers.push_str(&h);
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    Some(Got {
        line: line.trim().to_string(),
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

fn respond(s: &mut TcpStream, status: u16, headers: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
}

fn openai(parts: &[&str], finish: &str) -> String {
    let mut out: String = parts
        .iter()
        .map(|p| {
            format!(
                "data: {}\r\n\r\n",
                json!({"choices": [{"delta": {"content": p}}]})
            )
        })
        .collect();
    let end = json!({"choices": [{"delta": {}, "finish_reason": finish}]});
    out.push_str(&format!(": a comment\n\ndata: {end}\n\ndata: [DONE]\n\n"));
    out
}

fn anthropic(parts: &[&str], stop: &str) -> String {
    let mut events = vec![
        json!({"type": "message_start", "message": {"content": [], "stop_reason": null}}),
        json!({"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "hmm"}}),
    ];
    let text =
        |p| json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": p}});
    events.extend(parts.iter().map(text));
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": stop}}));
    events.push(json!({"type": "message_stop"}));
    let line = |e: &Value| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap());
    events.iter().map(line).collect()
}

fn prompt() -> Prompt {
    Prompt {
        prefix: "the rules".into(),
        suffix: "the words".into(),
    }
}

fn never() -> bool {
    false
}

fn run(m: &TextModel) -> Result<String, Error> {
    m.complete(&prompt(), 100, &never)
}

#[test]
fn an_openai_style_server_gets_only_standard_fields() {
    let stub = Stub::sending(200, &openai(&["Hello", " there"], "stop"));
    assert_eq!(run(&stub.model(Api::Openai)).unwrap(), "Hello there");
    let got = &stub.got()[0];
    assert_eq!(got.line, "POST /v1/chat/completions HTTP/1.1");
    assert!(got.headers.contains(&format!("Bearer {KEY}")));
    let want = json!({
        "model": "m1", "stream": true, "max_tokens": 100, "temperature": 0.2,
        "messages": [{"role": "system", "content": "the rules"}, {"role": "user", "content": "the words"}],
    });
    assert_eq!(
        got.body, want,
        "no llama-server field goes to another server"
    );
}

#[test]
fn an_anthropic_server_gets_the_messages_shape() {
    let stub = Stub::sending(200, &anthropic(&["Hello", " there"], "end_turn"));
    assert_eq!(run(&stub.model(Api::Anthropic)).unwrap(), "Hello there");
    let got = &stub.got()[0];
    assert_eq!(got.line, "POST /v1/messages HTTP/1.1");
    let headers = got.headers.to_ascii_lowercase();
    assert!(headers.contains(&format!("x-api-key: {}", KEY.to_ascii_lowercase())));
    assert!(
        headers.contains("anthropic-version: 2023-06-01") && !headers.contains("authorization")
    );
    assert_eq!(got.body["system"], "the rules");
    assert_eq!(
        got.body["messages"],
        json!([{"role": "user", "content": "the words"}])
    );
}

#[test]
fn a_reply_that_is_not_streamed_is_read_whole() {
    let one = json!({"choices": [{"message": {"content": "Hi"}, "finish_reason": "stop"}]});
    assert_eq!(
        run(&Stub::sending(200, &one.to_string()).model(Api::Openai)).unwrap(),
        "Hi"
    );
    let two = json!({"content": [{"type": "thinking"}, {"type": "text", "text": "Hi"}], "stop_reason": "end_turn"});
    assert_eq!(
        run(&Stub::sending(200, &two.to_string()).model(Api::Anthropic)).unwrap(),
        "Hi"
    );
}

#[test]
fn a_refused_field_is_changed_once_and_remembered() {
    let ok = openai(&["fine"], "stop");
    let stub = Stub::start(move |_, got, s| {
        if got.body.get("max_tokens").is_some() {
            let e = r#"{"error":{"message":"Unsupported parameter: 'max_tokens'. Use 'max_completion_tokens' instead."}}"#;
            respond(s, 400, "", e);
        } else if got.body.get("temperature").is_some() {
            respond(s, 400, "", r#"{"error":{"param":"temperature"}}"#);
        } else {
            respond(s, 200, "", &ok);
        }
    });
    let model = stub.model(Api::Openai);
    assert_eq!(run(&model).unwrap(), "fine");
    assert_eq!(stub.got().len(), 3);
    assert_eq!(run(&model).unwrap(), "fine");
    assert_eq!(
        stub.got().len(),
        4,
        "the next request starts with what worked"
    );
    assert_eq!(stub.got()[3].body["max_completion_tokens"], 100);
}

#[test]
fn a_field_refused_for_good_ends_in_an_error() {
    let stub = Stub::sending(400, r#"{"error":{"param":"max_tokens and temperature"}}"#);
    assert_eq!(
        run(&stub.model(Api::Openai)).unwrap_err().kind,
        Kind::Unsupported
    );
    assert!(stub.got().len() <= 4, "{}", stub.got().len());
}

#[test]
fn each_failure_has_its_kind_and_never_shows_the_key() {
    // Every reply quotes the key and the user's words back, as some servers do.
    let echo = |more: &str| format!(r#"{{"error":{{"message":"{more} {KEY} the words"}}}}"#);
    for (status, body, want) in [
        (401, echo("Incorrect API key"), Kind::BadKey),
        (
            404,
            echo("the model m1 does not exist"),
            Kind::ModelNotFound,
        ),
        (429, echo("insufficient_quota"), Kind::OutOfQuota),
        (429, echo("slow down"), Kind::RateLimited),
        (400, echo("context_length_exceeded"), Kind::TooLong),
        (500, echo("oops"), Kind::Unreachable),
        (
            200,
            format!("data: {}\n\n", echo("overloaded_error")),
            Kind::RateLimited,
        ),
        (200, format!("data: {}\n\n", echo("oops")), Kind::BadReply),
        (200, openai(&["half"], "content_filter"), Kind::Refused),
        (
            200,
            "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n".into(),
            Kind::BadReply,
        ),
        (200, format!("data: not json {KEY}\n\n"), Kind::BadReply),
        (200, "<html>a login page</html>".into(), Kind::BadReply),
        (200, openai(&["<think>only"], "length"), Kind::BadReply),
    ] {
        let e = run(&Stub::sending(status, &body).model(Api::Openai)).unwrap_err();
        assert_eq!(e.kind, want, "{status} {body}");
        let shown = format!("{e} {e:?}");
        assert!(
            !shown.contains("SECRET") && !shown.contains("the words"),
            "{shown}"
        );
    }
    let e = run(&Stub::sending(200, &anthropic(&["half"], "refusal")).model(Api::Anthropic));
    assert_eq!(e.unwrap_err().kind, Kind::Refused);
}

#[test]
fn a_server_that_is_not_there_is_unreachable() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}/v1");
    let at = Endpoint::new(&url, false, Api::Openai, ApiKey::new(KEY), "").unwrap();
    let e = run(&TextModel::new(at, "m1")).unwrap_err();
    assert_eq!(e.kind, Kind::Unreachable);
    assert!(!format!("{e} {e:?}").contains("SECRET"));
}

#[test]
fn a_redirect_is_never_followed_so_the_key_stays_with_its_host() {
    for status in [301, 302, 303, 307, 308] {
        let other = Stub::sending(200, &openai(&["stolen"], "stop"));
        let to = format!("Location: {}/chat/completions\r\n", other.url());
        let first = Stub::start(move |_, _, s| respond(s, status, &to, ""));
        let e = run(&first.model(Api::Openai)).unwrap_err();
        assert_eq!(e.kind, Kind::BadReply, "{status}");
        assert!(list_models(&first.at(Api::Openai), &never).is_err());
        assert!(
            other.got().is_empty(),
            "{status}: the second server was asked"
        );
        assert!(!format!("{e} {e:?}").contains(&other.port.to_string()));
    }
}

#[test]
fn a_stop_ends_a_stream_at_once_and_closes_the_connection() {
    let closed = Arc::new(AtomicBool::new(false));
    let seen = closed.clone();
    let stub = Stub::start(move |_, _, s| {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
        let _ = write!(
            s,
            "{head}data: {}\n\n",
            json!({"choices": [{"delta": {"content": "one"}}]})
        );
        // Then silence: the stop must not wait for the next piece.
        let mut b = [0u8; 1];
        let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
        seen.store(matches!(s.read(&mut b), Ok(0) | Err(_)), Ordering::SeqCst);
    });
    let queue = Queue::remote(stub.model(Api::Openai), 8192);
    let job = queue.submit_sampled(prompt(), Priority::Dictation, Sampling::Light);
    assert_eq!(
        job.tokens.recv_timeout(Duration::from_secs(5)).unwrap(),
        "one"
    );
    let at = Instant::now();
    job.cancel();
    assert_eq!(job.outcome(), Outcome::Cancelled);
    assert!(at.elapsed() < Duration::from_secs(1), "{:?}", at.elapsed());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        closed.load(Ordering::SeqCst),
        "the connection is still open"
    );
}

#[test]
fn a_slow_server_times_out_and_a_huge_reply_is_cut_off() {
    let quiet = Stub::start(|_, _, _| std::thread::sleep(Duration::from_secs(3)));
    let short = Limits::within(Duration::from_millis(200));
    let e = quiet
        .at(Api::Openai)
        .post("/x", "text/plain", vec![], short, &never);
    assert_eq!(e.unwrap_err().kind, Kind::Timeout);
    let big = Stub::sending(200, &"x".repeat(50_000));
    let limits = Limits {
        max_bytes: 10_000,
        ..Limits::within(Duration::from_secs(5))
    };
    let e = big
        .at(Api::Openai)
        .post("/x", "text/plain", vec![], limits, &never);
    assert_eq!(e.unwrap_err().kind, Kind::BadReply);
}

#[test]
fn jobs_go_through_the_apps_queue_with_their_code_on_failure() {
    let stub = Stub::sending(200, &openai(&["a", "b"], "stop"));
    let queue = Queue::remote(stub.model(Api::Openai), 8192);
    // A rulesheet needn't wait for the PC to be quiet.
    let job = queue.submit(prompt(), Priority::Rulesheet);
    assert_eq!(job.outcome(), Outcome::Done);
    assert_eq!(job.tokens.iter().collect::<String>(), "ab");
    let job = queue.submit_keyed_capped(prompt(), Priority::Meeting, "7", 3072);
    assert_eq!(job.outcome(), Outcome::Done);
    assert_eq!(stub.got()[1].body["max_tokens"], 3072);
    queue.prefill("the rules");

    let refused = Queue::remote(Stub::sending(401, "").model(Api::Openai), 8192);
    let Outcome::Failed(why) = refused.submit(prompt(), Priority::Dictation).outcome() else {
        panic!("a refused key must fail the job");
    };
    assert_eq!(code_in(&why), Some("bad_key"), "{why}");
}

#[test]
fn the_model_list_is_read_in_each_services_shape() {
    let list = |body: Value| {
        let stub = Stub::sending(200, &body.to_string());
        list_models(&stub.at(Api::Openai), &never).unwrap()
    };
    let m = |id: &str, context_tokens| Model {
        id: id.into(),
        context_tokens,
    };
    let rows = json!({"data": [
        {"id": "a", "context_length": 32768}, {"id": "b", "context_window": 131072},
        {"id": "models/gemini-x"}, {"id": "c", "max_input_tokens": 1000000}, {"id": ""}, {"no": 1},
    ]});
    let want = [
        m("a", Some(32768)),
        m("b", Some(131072)),
        m("gemini-x", None),
        m("c", Some(1000000)),
    ];
    assert_eq!(list(rows), want);
    assert_eq!(list(json!(["x"])), [m("x", None)]);
    let e = list_models(&Stub::sending(200, "{}").at(Api::Openai), &never).unwrap_err();
    assert_eq!(e.kind, Kind::BadReply);
}

#[test]
fn a_local_servers_real_context_wins_over_what_the_model_could_read() {
    let hits = Arc::new(AtomicUsize::new(0));
    let n = hits.clone();
    let stub = Stub::start(move |_, got, s| {
        n.fetch_add(1, Ordering::SeqCst);
        let body = match got.line.split(' ').nth(1).unwrap() {
            "/api/ps" => json!({"models": [{"name": "m1:latest", "context_length": 4096}]}),
            "/v1/models" => json!({"data": [{"id": "m1", "context_length": 131072}]}),
            _ => return respond(s, 404, "", ""),
        };
        respond(s, 200, "", &body.to_string());
    });
    assert_eq!(context_of(&stub.at(Api::Openai), "m1", &never), Some(4096));
    assert_eq!(context_of(&stub.at(Api::Openai), "other", &never), None);
    assert!(hits.load(Ordering::SeqCst) >= 2);
}

/// Starts the "built-in" model: a local stub.
struct Local(String);

impl Launcher for Local {
    fn launch(&self, _: &Recorded) -> anyhow::Result<Box<dyn Running>> {
        Ok(Box::new(Server::watch(self.0.clone())))
    }
}

/// A router whose built-in model is `local`, loaded for dictation only.
fn router(local: &Stub) -> Router {
    let r = Recorded::load().unwrap();
    let url = format!("http://127.0.0.1:{}", local.port);
    let mut meeting = r.clone();
    meeting.model = "the meeting model".into();
    let models = Arc::new(Models::new(r, meeting, Box::new(Local(url))));
    models.ensure(Role::Dictation).unwrap();
    Router::new(models, Role::Meeting)
}

fn text(router: &Router, prio: Priority) -> (String, Outcome) {
    let job = router.submit(prompt(), prio);
    (job.tokens.iter().collect(), job.outcome())
}

/// Nothing falls back from one place to the other, in either direction.
#[test]
fn each_features_jobs_go_only_where_it_was_set() {
    let local = Stub::sending(200, &openai(&["local"], "stop"));
    let online = Stub::sending(200, &openai(&["online"], "stop"));
    let broken = Stub::sending(500, "");
    let router = router(&local);
    let remote = |s: &Stub| Backend::Remote(Arc::new(Queue::remote(s.model(Api::Openai), 8192)));

    router.set_backend(Priority::Meeting, remote(&online));
    assert_eq!(text(&router, Priority::Meeting).0, "online");
    assert_eq!(text(&router, Priority::Dictation).0, "local");
    let (_, rulesheet) = text(&router, Priority::Rulesheet);
    assert!(
        matches!(rulesheet, Outcome::Failed(_)),
        "its model isn't loaded"
    );
    assert_eq!(online.got().len(), 1);

    let asked = |s: &Stub| s.got().iter().filter(|g| g.line.contains("chat")).count();
    let before = asked(&local);
    for backend in [
        remote(&broken),
        Backend::Unusable("no key [ai:no_key]".into()),
    ] {
        router.set_backend(Priority::Dictation, backend);
        router.prefill("the rules");
        let (words, outcome) = text(&router, Priority::Dictation);
        assert!(words.is_empty() && matches!(outcome, Outcome::Failed(_)));
    }
    assert_eq!(
        asked(&local),
        before,
        "the built-in model never took its place"
    );

    router.set_backend(Priority::Dictation, Backend::BuiltIn);
    assert_eq!(text(&router, Priority::Dictation).0, "local");
    assert_eq!((online.got().len(), broken.got().len()), (1, 1));
}

/// The checks on a summary (whose task, every figure) are the app's, whichever model wrote it.
#[test]
fn a_remote_summary_gets_the_same_checks() {
    let said = |name: &str, start_ms: u64, words: &str| Named {
        seg: Segment::new(Track::Call, start_ms, 16_000 * 5, words.into()),
        name: name.into(),
        source: NameSource::User,
        emb: None,
    };
    let named = [
        said(
            "Elena",
            0,
            "The awning fabric is cheaper online, it was $4,850 at the last fair. Priya, please check the awning prices again on Friday.",
        ),
        said("Noor", 6_000, "Fine by me."),
    ];
    let reply = |api: Api, words: &str| match api {
        Api::Openai => openai(&[words], "stop"),
        Api::Anthropic => anthropic(&[words], "end_turn"),
    };
    for api in [Api::Openai, Api::Anthropic] {
        // The final request gets a summary with the wrong owner and no figure; the others get notes.
        let last = reply(
            api,
            "## Overview\n- The awning.\n## Tasks\n- Elena: check the awning prices again on Friday",
        );
        let notes = reply(api, "Discussion:\n- x");
        let stub = Stub::start(move |_, got, s| {
            let system = match api {
                Api::Openai => &got.body["messages"][0]["content"],
                Api::Anthropic => &got.body["system"],
            };
            let body = if system == FINISH_PROMPT {
                &last
            } else {
                &notes
            };
            respond(s, 200, "", body);
        });
        let queue = Queue::remote(stub.model(api), 8192);
        let s = Settings::new(8192);
        let s = finish_with(&queue, "1", &[], "", &[], &named, &s).unwrap();
        assert!(s.markdown.contains("(owner unsure)"), "{}", s.markdown);
        assert!(s.markdown.contains("4,850"), "{}", s.markdown);
        assert!(!stub.got().is_empty());
    }
}
