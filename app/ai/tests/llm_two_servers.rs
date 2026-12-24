//! t6 Task 15: the queue rules with two text model servers (the dictation model and the meeting
//! model), each a scripted llama-server (tiny_http). No real model runs (rule 7).
//! The fake replies with the user message's words, one token per word, `delay` apart.

use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    JobHandle, Launcher, Llm, Models, Priority, Prompt, Recorded, Role, Router, Running, Server,
};

struct FakeLlama {
    url: String,
    users: Arc<Mutex<Vec<String>>>,
}

struct SlowBody {
    chunks: Vec<Vec<u8>>,
    next: usize,
    pos: usize,
    delay: Duration,
}

impl Read for SlowBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.next >= self.chunks.len() {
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
    fn start(delay: Duration) -> FakeLlama {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let users = Arc::new(Mutex::new(Vec::new()));
        let (srv, log) = (server.clone(), users.clone());
        std::thread::spawn(move || {
            for mut req in srv.incoming_requests() {
                let log = log.clone();
                std::thread::spawn(move || {
                    if req.url() == "/health" {
                        let _ = req.respond(tiny_http::Response::empty(200));
                        return;
                    }
                    let mut body = String::new();
                    req.as_reader().read_to_string(&mut body).unwrap();
                    let v: Value = serde_json::from_str(&body).unwrap();
                    if v.get("n_predict").and_then(Value::as_i64) == Some(0) {
                        let _ = req.respond(tiny_http::Response::from_string("{}"));
                        return;
                    }
                    let user = v["messages"][1]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    log.lock().unwrap().push(user.clone());
                    let mut chunks: Vec<Vec<u8>> = user
                        .split_whitespace()
                        .map(|w| {
                            let d = serde_json::json!({"choices": [{"delta": {"content": format!("{w} ")}}]});
                            format!("data: {d}\n\n").into_bytes()
                        })
                        .collect();
                    chunks.push(b"data: [DONE]\n\n".to_vec());
                    let body = SlowBody {
                        chunks,
                        next: 0,
                        pos: 0,
                        delay,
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
        FakeLlama { url, users }
    }

    fn users(&self) -> Vec<String> {
        self.users.lock().unwrap().clone()
    }
}

/// "Starts" a model by watching the fake llama for its model name.
struct Fakes(HashMap<String, String>);

impl Launcher for Fakes {
    fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
        let url = self.0.get(&r.model).expect("a fake for the model").clone();
        Ok(Box::new(Server::watch(url)))
    }
}

fn recorded(model: &str) -> Recorded {
    let mut r = Recorded::load().unwrap();
    r.model = model.into();
    r
}

fn prompt(prefix: &str, suffix: &str) -> Prompt {
    Prompt {
        prefix: prefix.into(),
        suffix: suffix.into(),
    }
}

fn collect(h: &JobHandle) -> Vec<String> {
    h.tokens.iter().collect()
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

const FAST: Duration = Duration::from_millis(5);
const SLOW: Duration = Duration::from_millis(60);
const QUIET: Duration = Duration::from_millis(300);

/// Two servers: "small" (dictation) and "e4b" (meeting).
fn two() -> (FakeLlama, FakeLlama, Arc<Models>, Router) {
    let (small, e4b) = (FakeLlama::start(FAST), FakeLlama::start(SLOW));
    let fakes = Fakes(HashMap::from([
        ("small".to_string(), small.url.clone()),
        ("e4b".to_string(), e4b.url.clone()),
    ]));
    let models = Arc::new(Models::new(
        recorded("small"),
        recorded("e4b"),
        Box::new(fakes),
    ));
    let router = Router::new(models.clone(), Role::Dictation);
    (small, e4b, models, router)
}

#[test]
fn each_role_runs_on_its_own_server() {
    let (small, e4b, models, router) = two();
    models.ensure(Role::Dictation).unwrap();
    models.ensure(Role::Meeting).unwrap();
    let d = router.submit(prompt("d", "dictate this"), Priority::Dictation);
    let m = router.submit(prompt("m", "summarize that"), Priority::Meeting);
    assert_eq!(collect(&d), vec!["dictate ", "this "]);
    assert_eq!(collect(&m), vec!["summarize that ".to_string()]);
    assert_eq!(small.users(), vec!["dictate this"]);
    assert_eq!(e4b.users(), vec!["summarize that"]);
}

/// The queue rule across servers: a Dictation job cancels the meeting model's running job, which
/// restarts from the front of its class.
#[test]
fn dictation_preempts_meeting_on_the_other_server() {
    let (small, e4b, models, router) = two();
    models.ensure(Role::Dictation).unwrap();
    models.ensure(Role::Meeting).unwrap();
    let long = "a b c d e f g h i j k l";
    let m = router.submit(prompt("m", long), Priority::Meeting);
    wait_until("the meeting job to start", || e4b.users().len() == 1);
    std::thread::sleep(SLOW * 2);
    let d = router.submit(prompt("d", "dictate now"), Priority::Dictation);
    assert_eq!(collect(&d), vec!["dictate ", "now "]);
    assert_eq!(collect(&m), vec![format!("{long} ")]);
    assert_eq!(small.users(), vec!["dictate now"]);
    assert_eq!(e4b.users(), vec![long, long], "cut off and restarted");
}

/// The queue rule across servers: while a dictation session is open, no Meeting job starts on
/// either server, including one whose server starts meanwhile.
#[test]
fn no_meeting_job_while_dictation_is_open_on_either_server() {
    let (_small, e4b, models, router) = two();
    models.ensure(Role::Dictation).unwrap();
    models.set_dictation_open(true);
    models.ensure(Role::Meeting).unwrap();
    let m = router.submit(prompt("m", "chunk"), Priority::Meeting);
    std::thread::sleep(QUIET);
    assert!(e4b.users().is_empty(), "held while dictation is open");
    models.set_dictation_open(false);
    assert_eq!(collect(&m), vec!["chunk ".to_string()]);
}

/// Rule 9: one model for both roles is one server, and the one-queue rules hold as before.
#[test]
fn one_model_for_both_roles_keeps_one_queue() {
    let e4b = FakeLlama::start(SLOW);
    let fakes = Fakes(HashMap::from([("e4b".to_string(), e4b.url.clone())]));
    let models = Arc::new(Models::new(
        recorded("e4b"),
        recorded("e4b"),
        Box::new(fakes),
    ));
    let router = Router::new(models.clone(), Role::Dictation);
    models.ensure(Role::Dictation).unwrap();
    models.ensure(Role::Meeting).unwrap();
    assert_eq!(models.servers(), 1);
    let long = "a b c d e f g h";
    let m = router.submit(prompt("m", long), Priority::Meeting);
    wait_until("the meeting job to start", || e4b.users().len() == 1);
    let d = router.submit(prompt("d", "now"), Priority::Dictation);
    assert_eq!(collect(&d), vec!["now "]);
    collect(&m);
    assert_eq!(e4b.users(), vec![long, "now", long]);
}
