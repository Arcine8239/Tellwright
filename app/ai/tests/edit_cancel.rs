//! A cancelled edit ends its request at once, whether or not the model server ever says anything,
//! and the next request gets through. Local fake servers only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt, Queue, Sampling};
use whisper_ai::providers::{Api, Endpoint, TextModel};

/// How soon a cancelled job must be over.
const AT_ONCE: Duration = Duration::from_millis(200);
/// How long anything that should happen may take before the test gives up.
const SOON: Duration = Duration::from_secs(5);

/// What the server does with its first request; every later one is answered.
#[derive(Clone, Copy)]
enum First {
    /// Accepts it and never says a word.
    Silent,
    /// Sends the head and one piece of the reply, then nothing.
    Halfway,
}

struct Fake {
    url: String,
    /// Requests read so far.
    got: Arc<AtomicUsize>,
    /// How many of the stuck connections the app has closed.
    dropped: Arc<AtomicUsize>,
}

const HEAD: &str =
    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";

fn piece(text: &str) -> String {
    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\n")
}

fn fake(first: First) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let got = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let (seen, closed) = (got.clone(), dropped.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (seen, closed) = (seen.clone(), closed.clone());
            std::thread::spawn(move || {
                let mut stream = stream;
                if !read_request(&mut stream) {
                    return;
                }
                if seen.fetch_add(1, Ordering::SeqCst) > 0 {
                    let reply = format!("{HEAD}{}data: [DONE]\n\n", piece("edited"));
                    let _ = stream.write_all(reply.as_bytes());
                    return;
                }
                if let First::Halfway = first {
                    let _ = stream.write_all(format!("{HEAD}{}", piece("half")).as_bytes());
                }
                // Says nothing more; a read ends only when the app closes the connection.
                let mut buf = [0u8; 64];
                while matches!(stream.read(&mut buf), Ok(n) if n > 0) {}
                closed.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    Fake { url, got, dropped }
}

/// The whole request, head and body.
fn read_request(stream: &mut TcpStream) -> bool {
    let Ok(clone) = stream.try_clone() else {
        return false;
    };
    let mut r = BufReader::new(clone);
    let mut length = 0;
    loop {
        let mut line = String::new();
        if !matches!(r.read_line(&mut line), Ok(n) if n > 0) {
            return false;
        }
        let line = line.to_ascii_lowercase();
        if let Some(n) = line.strip_prefix("content-length:") {
            length = n.trim().parse().unwrap_or(0);
        }
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).is_ok()
}

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    let until = Instant::now() + SOON;
    while !ready() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn edit(queue: &Queue) -> JobHandle {
    let prompt = Prompt {
        prefix: "Tidy this.".into(),
        suffix: "um hello".into(),
    };
    queue.submit_sampled(prompt, Priority::Dictation, Sampling::Light)
}

/// Ends as cancelled within `AT_ONCE` of now.
fn over_at_once(job: &JobHandle, what: &str) {
    assert_eq!(
        job.outcome.recv_timeout(AT_ONCE),
        Ok(Outcome::Cancelled),
        "{what}"
    );
}

/// The next take's edit comes back whole.
fn gets_its_edit(queue: &Queue) {
    let job = edit(queue);
    assert_eq!(
        job.outcome.recv_timeout(SOON),
        Ok(Outcome::Done),
        "the next edit"
    );
    assert_eq!(job.tokens.try_iter().collect::<String>(), "edited");
}

type Make = Box<dyn Fn() -> Queue>;

/// Both clients: the built-in model's, and the one for a server the user picked (their own or an
/// online one).
fn queues(url: &str) -> [(&'static str, Make); 2] {
    let (built_in, own) = (url.to_string(), format!("{url}/v1"));
    [
        ("built-in", Box::new(move || Queue::new(built_in.clone()))),
        (
            "their server",
            Box::new(move || {
                let at = Endpoint::new(&own, false, Api::Openai, None, "Stub").unwrap();
                Queue::remote(TextModel::new(at, "m1"), 4096)
            }),
        ),
    ]
}

fn cancel_ends_it(first: First) {
    for which in 0..2 {
        let server = fake(first);
        let (name, make) = queues(&server.url).into_iter().nth(which).unwrap();
        let queue = make();
        let job = edit(&queue);
        wait_for("the request arrives", || {
            server.got.load(Ordering::SeqCst) == 1
        });
        if let First::Halfway = first {
            assert_eq!(
                job.tokens.recv_timeout(SOON).as_deref(),
                Ok("half"),
                "{name}"
            );
        }
        job.cancel();
        over_at_once(&job, name);
        wait_for("the connection is closed", || {
            server.dropped.load(Ordering::SeqCst) == 1
        });
        gets_its_edit(&queue);
    }
}

#[test]
fn a_cancel_ends_a_request_the_server_never_answers() {
    cancel_ends_it(First::Silent);
}

#[test]
fn a_cancel_ends_a_reply_that_stops_halfway() {
    cancel_ends_it(First::Halfway);
}

/// The built-in model reads the prompt's start ahead of the take's end; a server stuck on that must
/// not hold the edit, or the one after it.
#[test]
fn a_stuck_prefill_does_not_hold_a_cancelled_edit_or_the_next() {
    let server = fake(First::Silent);
    let queue = Queue::new(server.url.clone()).with_prefix_reuse(true);
    queue.prefill("Tidy this.");
    wait_for("the prefill arrives", || {
        server.got.load(Ordering::SeqCst) == 1
    });
    let job = edit(&queue);
    std::thread::sleep(Duration::from_millis(50));
    job.cancel();
    over_at_once(&job, "the edit waiting behind the prefill");
    gets_its_edit(&queue);
}

/// A meeting job on a silent server makes way for a dictation at once.
#[test]
fn a_dictation_takes_the_slot_from_a_silent_meeting_job() {
    let server = fake(First::Silent);
    let queue = Queue::new(server.url.clone());
    let prompt = Prompt {
        prefix: "Sum up.".into(),
        suffix: "a long meeting".into(),
    };
    let _meeting = queue.submit(prompt, Priority::Meeting);
    wait_for("the meeting request arrives", || {
        server.got.load(Ordering::SeqCst) == 1
    });
    gets_its_edit(&queue);
}

/// Not left behind: a server that stays silent for a reason of its own isn't cut off by us.
#[test]
fn an_edit_nobody_cancels_is_left_waiting() {
    let server = fake(First::Silent);
    let queue = Queue::new(server.url.clone());
    let job = edit(&queue);
    assert!(job
        .outcome
        .recv_timeout(Duration::from_millis(600))
        .is_err());
    assert_eq!(server.dropped.load(Ordering::SeqCst), 0);
    // A cancel then ends it, so the queue's thread is free when the test ends.
    job.cancel();
    over_at_once(&job, "after the wait");
}
