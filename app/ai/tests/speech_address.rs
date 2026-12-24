//! Speech at a transcription address, against a stub server on this PC: what is sent, where the
//! words land on the clock, every way it can fail, and stopping. The audio is made here: tones whose
//! loudness says which "word" they are. No model, no microphone, no recording, no real service.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::meeting::asr::{MeetingSpeech, RemoteMeeting, Segment, Track};
use whisper_ai::providers::{Api, ApiKey, Endpoint, Kind};
use whisper_ai::speech::final_pass::{Audio, Decode, FinalPass, Span, Window};
use whisper_ai::speech::remote::{Remote, Retry};

const KEY: &str = "sk-stub-0123456789abcdef";

/// One request as the stub got it.
#[derive(Clone)]
struct Got {
    url: String,
    auth: Option<String>,
    form: String,
    pcm: Vec<i16>,
}

struct Reply {
    status: u16,
    body: String,
    location: Option<String>,
    wait: Duration,
}

fn ok(body: String) -> Reply {
    Reply {
        status: 200,
        body,
        location: None,
        wait: Duration::ZERO,
    }
}

fn status(status: u16, body: &str) -> Reply {
    Reply {
        status,
        ..ok(body.into())
    }
}

struct Stub {
    base: String,
    got: Arc<Mutex<Vec<Got>>>,
    server: Arc<tiny_http::Server>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

/// A server on a free loopback port answering with `reply(request number, request)`, each request
/// on its own thread.
fn stub(reply: impl Fn(usize, &Got) -> Reply + Send + Sync + 'static) -> Stub {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let base = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let got: Arc<Mutex<Vec<Got>>> = Arc::default();
    let (s, seen, reply) = (server.clone(), got.clone(), Arc::new(reply));
    std::thread::spawn(move || {
        for mut rq in s.incoming_requests() {
            let (seen, reply) = (seen.clone(), reply.clone());
            std::thread::spawn(move || {
                let mut body = Vec::new();
                let _ = rq.as_reader().read_to_end(&mut body);
                let at = body.windows(4).position(|w| w == b"RIFF").unwrap_or(0);
                let len = body
                    .get(at + 40..at + 44)
                    .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
                let pcm = body
                    .get(at + 44..at + 44 + len)
                    .unwrap_or_default()
                    .chunks(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]))
                    .collect();
                let one = Got {
                    url: rq.url().to_string(),
                    auth: rq
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("Authorization"))
                        .map(|h| h.value.to_string()),
                    form: String::from_utf8_lossy(&body[..at]).into_owned(),
                    pcm,
                };
                let n = {
                    let mut all = seen.lock().unwrap();
                    all.push(one.clone());
                    all.len() - 1
                };
                let r = reply(n, &one);
                std::thread::sleep(r.wait);
                let mut out = tiny_http::Response::from_string(r.body).with_status_code(r.status);
                if let Some(to) = r.location {
                    out.add_header(
                        tiny_http::Header::from_bytes(&b"Location"[..], to.as_bytes()).unwrap(),
                    );
                }
                let _ = rq.respond(out);
            });
        }
    });
    Stub { base, got, server }
}

impl Stub {
    fn remote(&self, provider: &str) -> Remote {
        let endpoint =
            Endpoint::new(&self.base, false, Api::Openai, ApiKey::new(KEY), "Stub").unwrap();
        Remote::at(endpoint, provider, "stub-model")
    }
    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }
}

/// `ms` of a tone for word `n`: its loudness is the word.
fn word(n: u32, ms: usize) -> Vec<f32> {
    (0..ms * 16)
        .map(|i| n as f32 / 20.0 * (i as f32 * 2.0 * std::f32::consts::PI / 40.0).sin())
        .collect()
}

fn quiet(ms: usize) -> Vec<f32> {
    vec![0.0; ms * 16]
}

/// What the stub "hears": each tone's word with its start and end in seconds.
fn hear(pcm: &[i16]) -> Vec<(f64, f64, String)> {
    let mut out: Vec<(f64, f64, i32)> = Vec::new();
    for (i, w) in pcm.chunks(160).enumerate() {
        let peak = w.iter().map(|s| s.unsigned_abs() as i32).max().unwrap_or(0);
        let n = (peak as f64 / 32767.0 * 20.0).round() as i32;
        let (a, b) = (i as f64 / 100.0, (i + 1) as f64 / 100.0);
        match out.last_mut() {
            _ if n == 0 => {}
            Some(l) if l.2 == n && a - l.1 < 0.3 => l.1 = b,
            _ => out.push((a, b, n)),
        }
    }
    // An edge frame can hold a sliver of a tone.
    out.retain(|o| o.1 - o.0 > 0.05);
    out.into_iter()
        .map(|(a, b, n)| (a, b, format!("w{n}")))
        .collect()
}

fn text(pcm: &[i16]) -> String {
    let words: Vec<String> = hear(pcm).into_iter().map(|h| h.2).collect();
    words.join(" ")
}

fn timed(pcm: &[i16]) -> String {
    let segments: Vec<_> = hear(pcm)
        .into_iter()
        .map(|(start, end, text)| serde_json::json!({"start": start, "end": end, "text": text}))
        .collect();
    serde_json::json!({"text": text(pcm), "segments": segments}).to_string()
}

fn plain(pcm: &[i16]) -> String {
    serde_json::json!({ "text": text(pcm) }).to_string()
}

fn assert_heard(got: &[Segment], want: &[(Track, u64, u64, &str)]) {
    let texts: Vec<_> = got.iter().map(|s| (s.track, s.text.as_str())).collect();
    let wanted: Vec<_> = want.iter().map(|w| (w.0, w.3)).collect();
    assert_eq!(texts, wanted);
    for (s, w) in got.iter().zip(want) {
        // The kept edges around speech are 200 ms.
        assert!(
            s.start_ms.abs_diff(w.1) <= 250 && s.end_ms.abs_diff(w.2) <= 250,
            "{s:?}, want {w:?}"
        );
    }
}

type Said = (Track, u64, u64, &'static str);

/// Two tracks, long enough for several requests at 20 s each, with a long silence.
fn meeting() -> (Vec<f32>, Vec<f32>, Vec<Said>) {
    let mic = [
        quiet(2_000),
        word(4, 3_000),
        quiet(40_000),
        word(6, 2_000),
        quiet(1_000),
    ]
    .concat();
    let call = [
        quiet(6_000),
        word(5, 9_000),
        quiet(1_000),
        word(8, 8_000),
        quiet(1_500),
        word(10, 7_000),
        quiet(500),
    ]
    .concat();
    let want = vec![
        (Track::Mic, 2_000, 5_000, "w4"),
        (Track::Call, 6_000, 15_000, "w5"),
        (Track::Call, 16_000, 24_000, "w8"),
        (Track::Call, 25_500, 32_500, "w10"),
        (Track::Mic, 45_000, 47_000, "w6"),
    ];
    (mic, call, want)
}

#[test]
fn a_meetings_words_land_where_they_were_said_across_requests() {
    let s = stub(|_, g| ok(timed(&g.pcm)));
    let (mic, call, want) = meeting();
    for at_once in [1, 3] {
        let m = RemoteMeeting::new(s.remote("custom").with_max_ms(20_000), at_once);
        let (got, dropped) = m.tracks(&mic, &call, &|| true).unwrap();
        assert_heard(&got, &want);
        assert_eq!(dropped, 0);
    }
    let got = s.got.lock().unwrap();
    assert_eq!(got.len(), 8, "two requests a track, twice over");
    for g in got.iter() {
        assert_eq!(g.url, "/v1/audio/transcriptions");
        assert_eq!(g.auth.as_deref(), Some(format!("Bearer {KEY}").as_str()));
        assert!(g.pcm.len() <= 20 * 16_000);
        assert!(g.form.contains("verbose_json") && g.form.contains("stub-model"));
        assert!(!g.form.contains(KEY));
    }
}

#[test]
fn a_service_without_times_still_gets_the_words_in_place() {
    let (mic, call, want) = meeting();
    // One that answers text only, one that refuses the request for times, one that fills in zeros.
    for kind in 0..3 {
        let s = stub(move |_, g| {
            let asked = g.form.contains("verbose_json");
            match kind {
                1 if asked => status(400, r#"{"error":{"message":"response_format"}}"#),
                2 if asked => ok(serde_json::json!({"text": text(&g.pcm),
                    "segments": [{"start": 0.0, "end": 0.0, "text": text(&g.pcm)}]})
                .to_string()),
                _ => ok(plain(&g.pcm)),
            }
        });
        let m = RemoteMeeting::new(s.remote("custom"), 1);
        let (got, _) = m.tracks(&mic, &call, &|| true).unwrap();
        assert_heard(&got, &want);
        let asked = |g: &&Got| g.form.contains("verbose_json");
        let n = s.got.lock().unwrap().iter().filter(asked).count();
        assert_eq!(n, 1, "it asks for times once, then knows (kind {kind})");
    }
}

#[test]
fn a_silent_meeting_sends_nothing() {
    let s = stub(|_, _| ok(r#"{"text":"Thank you."}"#.into()));
    let m = RemoteMeeting::new(s.remote("custom"), 3);
    let (got, _) = m.tracks(&quiet(5_000), &[], &|| true).unwrap();
    assert!(got.is_empty());
    assert_eq!(s.count(), 0);
}

#[test]
fn a_superseded_meeting_stops_at_once_and_sends_no_more() {
    let s = stub(|_, g| Reply {
        wait: Duration::from_secs(20),
        ..ok(timed(&g.pcm))
    });
    let (mic, call, _) = meeting();
    let m = RemoteMeeting::new(s.remote("custom").with_max_ms(20_000), 1);
    let started = Instant::now();
    let stub = &s;
    let r = m.tracks(&mic, &call, &|| stub.count() == 0);
    assert!(r.is_err());
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(s.count(), 1, "the other requests were never sent");
}

/// Every way a service can fail: its kind, words for the user, and never the key, the address or
/// what the server said (it can echo the words back).
#[test]
fn every_failure_has_its_kind_and_says_nothing_secret() {
    let echo = format!(r#"{{"error":{{"message":"SECRETWORDS Bearer {KEY}"}}}}"#);
    let cases = [
        (401, Kind::BadKey),
        (403, Kind::BadKey),
        (404, Kind::Unsupported),
        (413, Kind::TooLong),
        (415, Kind::Unsupported),
        (429, Kind::RateLimited),
        (500, Kind::Unreachable),
        (503, Kind::Unreachable),
    ];
    let check = |remote: Remote, want: Kind| {
        let e = remote.words(&word(5, 500), &|| false).unwrap_err();
        assert_eq!(e.kind, want);
        let mut d = remote.clone();
        let shown = format!("{:#}", d.decode(&word(5, 500)).unwrap_err());
        let m = RemoteMeeting::new(remote.clone(), 1);
        let meeting = m.tracks(&word(5, 500), &[], &|| true).unwrap_err();
        for t in [
            shown.clone(),
            format!("{meeting:#}"),
            format!("{e} {e:?}"),
            format!("{meeting:?}"),
        ] {
            assert!(!t.contains(KEY) && !t.contains("SECRETWORDS"), "{t}");
            assert!(!t.contains("127.0.0.1"), "{t}");
        }
        assert!(!shown.contains("[ai:"), "{shown}");
        assert!(!shown.is_empty());
    };
    for (code, want) in cases {
        let echo = echo.clone();
        let s = stub(move |_, _| status(code, &echo));
        check(s.remote("custom"), want);
    }
    let s = stub(|_, _| status(404, r#"{"error":{"code":"model_not_found"}}"#));
    check(s.remote("custom"), Kind::ModelNotFound);
    let s = stub(|_, _| ok("<html>SECRETWORDS</html>".into()));
    check(s.remote("custom"), Kind::BadReply);
    // Nothing listens there any more.
    let gone = {
        let s = stub(|_, _| ok(String::new()));
        s.remote("custom")
    };
    std::thread::sleep(Duration::from_millis(300));
    let e = gone.words(&word(5, 500), &|| false).unwrap_err();
    assert!(!format!("{e}").contains(KEY));
}

#[test]
fn a_redirect_is_not_followed() {
    let other = stub(|_, g| ok(plain(&g.pcm)));
    let to = format!("{}/audio/transcriptions", other.base);
    let s = stub(move |_, _| Reply {
        location: Some(to.clone()),
        ..status(307, "")
    });
    assert!(s.remote("custom").words(&word(5, 500), &|| false).is_err());
    assert_eq!(other.count(), 0, "neither the audio nor the key went on");
}

#[test]
fn a_meeting_outlasts_a_short_failure_but_not_a_lasting_one() {
    let quick = || Retry(vec![Duration::from_millis(10); 2]);
    let s = stub(|n, g| match n {
        0 => status(503, ""),
        1 => status(429, ""),
        _ => ok(timed(&g.pcm)),
    });
    let m = RemoteMeeting::new(s.remote("custom").with_retry(quick()), 1);
    let (got, _) = m.tracks(&word(5, 2_000), &[], &|| true).unwrap();
    assert_eq!(got.len(), 1);
    let s = stub(|_, _| status(503, ""));
    let m = RemoteMeeting::new(s.remote("custom").with_retry(quick()), 1);
    assert!(m.tracks(&word(5, 2_000), &[], &|| true).is_err());
    assert_eq!(s.count(), 3);
}

fn recorded(pcm: &[f32]) -> Audio {
    let mut a = Audio::starting_at(0);
    a.extend(pcm);
    a
}

/// The final pass at an address: nothing goes before Enter, a dictation past the built-in pass's
/// limit goes too, and one that isn't waited for any more is let go.
#[test]
fn the_final_pass_sends_the_take_once_at_enter() {
    let s = stub(|_, g| ok(plain(&g.pcm)));
    let pass = FinalPass::start(Box::new(s.remote("custom")), Window::Whole)
        .unwrap()
        .at_an_address();
    assert!(pass.tells());
    let audio = recorded(&[word(4, 20_000), quiet(1_000), word(7, 20_000), quiet(800)].concat());
    let mut take = pass.begin();
    let span = |start_ms, end_ms| Span { start_ms, end_ms };
    take.on_final(span(0, 20_000), &audio);
    take.on_final(span(21_000, 41_000), &audio);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(s.count(), 0, "nothing is sent while the user talks");
    take.at_enter(&audio);
    let words = take.text(Duration::from_secs(20));
    assert_eq!(words.as_deref(), Some("w4 w7"));
    assert_eq!(s.count(), 1);
}

#[test]
fn a_cancelled_take_lets_go_of_its_request() {
    let sent = Arc::new(AtomicUsize::new(0));
    let seen = sent.clone();
    let s = stub(move |n, g| {
        seen.fetch_add(1, Ordering::SeqCst);
        Reply {
            wait: Duration::from_secs(if n == 0 { 30 } else { 0 }),
            ..ok(plain(&g.pcm))
        }
    });
    let pass = FinalPass::start(Box::new(s.remote("custom")), Window::Whole)
        .unwrap()
        .without_finals();
    let audio = recorded(&word(4, 1_000));
    let mut first = pass.begin();
    first.at_enter(&audio);
    let closer = first.closer();
    let started = Instant::now();
    std::thread::scope(|t| {
        t.spawn(|| {
            while sent.load(Ordering::SeqCst) == 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
            closer.store(true, Ordering::SeqCst);
        });
        assert_eq!(first.parts(Duration::from_secs(60)), None);
    });
    // The worker is free for the next take: the first request was dropped, not waited out.
    let mut next = pass.begin();
    next.at_enter(&audio);
    assert_eq!(next.text(Duration::from_secs(20)).as_deref(), Some("w4"));
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[test]
fn a_stop_before_the_request_sends_nothing() {
    let s = stub(|_, g| ok(plain(&g.pcm)));
    let e = s.remote("custom").words(&word(4, 500), &|| true);
    assert_eq!(e.unwrap_err().kind, Kind::Stopped);
    let mut r = s.remote("custom");
    assert!(r
        .decode_until(&word(4, 500), &AtomicBool::new(true))
        .is_err());
    assert_eq!(s.count(), 0);
}
