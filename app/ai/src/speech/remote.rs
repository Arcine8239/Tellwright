//! Speech to text at a transcription address: the OpenAI-style `POST {base}/audio/transcriptions`
//! that OpenAI, Groq, Mistral and local servers (whisper.cpp, vLLM, Speaches, LocalAI) answer. The
//! other way to run the final pass (`Decode`) and meeting speech (`meeting::asr::MeetingSpeech`).
//!
//! What goes out is the audio, the model's name and, for dictation, its language: never the user's
//! words list, a file name or a meeting's title. No error or log line carries the key, the address
//! or the server's reply (a server can echo the words).
//!
//! Request shapes, as documented (developers.openai.com, console.groq.com, docs.mistral.ai):
//! - `response_format` is `json` when left out. Times need `verbose_json`, whose segments come by
//!   default. At OpenAI only `whisper-1` has it; `gpt-transcribe` and the `gpt-4o` ones answer text only.
//! - Mistral takes `timestamp_granularities` = `segment` and documents no `response_format`.
//! - OpenAI and Groq's free tier take 25 MB a file.

use super::final_pass::{Decode, RATE};
use super::{pieces, wav};
use crate::providers::{Endpoint, Error, Kind, Limits};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Added to the base address.
pub const PATH: &str = "/audio/transcriptions";
/// The most audio in one request: a failed one costs little to send again, and 9.6 MB is well inside
/// every service's limit.
const MAX_REQUEST_MS: u64 = 5 * 60 * 1000;
/// The most bytes in one request, form fields included (25 MB is the smallest documented limit).
const MAX_REQUEST_BYTES: usize = 24_000_000;
/// Room for the form around the audio.
const FORM_BYTES: usize = 4_096;
/// Silence longer than this isn't sent: it costs money, and Whisper models make up words for it.
const MAX_GAP_MS: u64 = 10_000;
/// Words this far apart are two stretches when a service gives word times only.
const WORD_GAP_MS: u64 = 600;
/// A single timed stretch longer than this says nothing about who spoke when.
const MAX_SEGMENT_MS: u64 = 45_000;

/// Sends one finished request body to `PATH` under the address and key it was made for: the app's
/// shared client (`providers::Endpoint`, which holds the network rules), or a fake in the tests.
pub trait Post: Send + Sync {
    fn post(
        &self,
        content_type: &str,
        body: Vec<u8>,
        timeout: Duration,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, Error>;
}

impl Post for Endpoint {
    fn post(
        &self,
        content_type: &str,
        body: Vec<u8>,
        timeout: Duration,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, Error> {
        Endpoint::post(
            self,
            PATH,
            content_type,
            body,
            Limits::within(timeout),
            stop,
        )
    }
}

/// Worth asking again in a moment.
fn passing(kind: Kind) -> bool {
    matches!(kind, Kind::Unreachable | Kind::Timeout | Kind::RateLimited)
}

/// How this service is asked for times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Times {
    /// `response_format=verbose_json`.
    Verbose,
    /// Mistral's `timestamp_granularities=segment`.
    Granularity,
    /// It has none.
    None,
}

/// The model a preset uses when the user named none; `None` when the user must name one.
pub fn default_model(provider: &str) -> Option<&'static str> {
    match provider {
        "openai" => Some("gpt-transcribe"),
        "groq" => Some("whisper-large-v3-turbo"),
        "mistral" => Some("voxtral-mini-transcribe-3"),
        _ => None,
    }
}

/// Words with their time in the audio that was given, in ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timed {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// The waits before a request is sent again (meetings only: a dictation keeps its live words).
#[derive(Debug, Clone)]
pub struct Retry(pub Vec<Duration>);

impl Retry {
    pub fn none() -> Retry {
        Retry(Vec::new())
    }
    pub fn meeting() -> Retry {
        Retry([2, 8, 30].map(Duration::from_secs).to_vec())
    }
}

/// The most a service's own Retry-After is followed.
const MAX_WAIT: Duration = Duration::from_secs(60);

/// One transcription address with the model chosen for it.
#[derive(Clone)]
pub struct Remote {
    post: Arc<dyn Post>,
    service: String,
    model: String,
    times: Times,
    /// Sent as the audio's language when the model takes one hint.
    language: Option<&'static str>,
    max_samples: usize,
    retry: Retry,
}

impl Remote {
    /// The address, key and model the user chose. `provider` is the preset's id.
    pub fn at(endpoint: Endpoint, provider: &str, model: &str) -> Remote {
        let service = endpoint.who().to_string();
        Remote::new(Arc::new(endpoint), provider, &service, model)
    }

    /// `provider` is the preset's id, `service` the name shown to the user. An empty `model` is the
    /// preset's default, else left out (a server with one model needs none).
    pub fn new(post: Arc<dyn Post>, provider: &str, service: &str, model: &str) -> Remote {
        let model = match model.trim() {
            "" => default_model(provider).unwrap_or_default(),
            m => m,
        };
        let times = match provider {
            "mistral" => Times::Granularity,
            "openai" if !model.starts_with("whisper") => Times::None,
            _ => Times::Verbose,
        };
        Remote {
            post,
            service: service.to_string(),
            // A name with a line break could add form fields.
            model: model.chars().filter(|c| !c.is_control()).collect(),
            times,
            language: None,
            max_samples: pieces::samples(MAX_REQUEST_MS)
                .min((MAX_REQUEST_BYTES - FORM_BYTES - wav::HEADER) / 2),
            retry: Retry::none(),
        }
    }

    /// The audio is in this language (dictation is English, as its built-in models are).
    pub fn with_language(mut self, language: &'static str) -> Remote {
        self.language = Some(language);
        self
    }

    pub fn with_retry(mut self, retry: Retry) -> Remote {
        self.retry = retry;
        self
    }

    /// A smaller limit on one request's audio, for a test.
    pub fn with_max_ms(mut self, ms: u64) -> Remote {
        self.max_samples = self.max_samples.min(pieces::samples(ms));
        self
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    /// Whether this service may give times.
    pub fn has_times(&self) -> bool {
        self.times != Times::None
    }

    /// `pcm` cut into requests' worth, silence longer than `MAX_GAP_MS` left out.
    pub(crate) fn chunks(&self, pcm: &[f32]) -> Vec<pieces::Range> {
        let speech = pieces::speech(pcm, WORD_GAP_MS);
        pieces::chunks(pcm, &speech, self.max_samples, pieces::samples(MAX_GAP_MS))
    }

    /// The words in `pcm`, which must fit one request.
    pub fn words(&self, pcm: &[f32], stop: &(dyn Fn() -> bool + Sync)) -> Result<String, Error> {
        self.ask(pcm, Times::None, stop).map(|r| r.text)
    }

    /// As `words`, with times when the service gives usable ones (`Reply::timed`).
    pub(crate) fn timed(
        &self,
        pcm: &[f32],
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Reply, Error> {
        self.ask(pcm, self.times, stop)
    }

    fn ask(
        &self,
        pcm: &[f32],
        times: Times,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Reply, Error> {
        let ms = pieces::ms(pcm.len());
        // A server on the user's own processor can need longer than the audio lasts.
        let timeout = Duration::from_secs(60) + Duration::from_millis(ms * 2);
        let mut waits = self.retry.0.iter();
        loop {
            if stop() {
                return Err(Error::stopped());
            }
            let (content_type, body) = self.form(pcm, times);
            let e = match self.post.post(&content_type, body, timeout, stop) {
                Ok(body) => match reply(&body, ms) {
                    Some(r) => return Ok(r),
                    None => Error::new(
                        Kind::BadReply,
                        format!("{} sent a reply that isn't a transcription", self.service),
                    ),
                },
                Err(e) => e,
            };
            let Some(wait) = waits.next().filter(|_| passing(e.kind)) else {
                return Err(e);
            };
            let asked = Duration::from_secs(e.retry_after.unwrap_or(0).into()).min(MAX_WAIT);
            let wait = asked.max(*wait);
            if !pause(wait, stop) {
                return Err(Error::stopped());
            }
        }
    }

    /// The multipart body: the fields, then the audio.
    fn form(&self, pcm: &[f32], times: Times) -> (String, Vec<u8>) {
        use std::hash::{BuildHasher, Hasher};
        let random = || {
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        };
        let boundary = format!("whisper-{:016x}{:016x}", random(), random());
        let mut fields: Vec<(&str, &str)> = Vec::new();
        if !self.model.is_empty() {
            fields.push(("model", &self.model));
        }
        match times {
            Times::Verbose => fields.push(("response_format", "verbose_json")),
            Times::Granularity => fields.push(("timestamp_granularities", "segment")),
            Times::None => {}
        }
        // `gpt-transcribe` doesn't take the one-language hint.
        if let Some(l) = self.language.filter(|_| self.model != "gpt-transcribe") {
            fields.push(("language", l));
        }
        let mut body = Vec::with_capacity(pcm.len() * 2 + FORM_BYTES);
        for (name, value) in fields {
            body.extend_from_slice(
                format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                    .as_bytes(),
            );
        }
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&wav::encode(pcm));
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        (format!("multipart/form-data; boundary={boundary}"), body)
    }

    /// The words of a whole recording, in as many requests as it takes.
    fn whole(&self, pcm: &[f32], stop: &(dyn Fn() -> bool + Sync)) -> Result<String, Error> {
        if pcm.is_empty() {
            return Ok(String::new());
        }
        // One request goes as it was recorded: the caller already knows someone spoke, however quietly.
        let chunks = match pcm.len() <= self.max_samples {
            true => Vec::new(),
            false => self.chunks(pcm),
        };
        if chunks.is_empty() {
            let end = pcm.len().min(self.max_samples);
            return self.words(&pcm[..end], stop);
        }
        let mut out = Vec::new();
        for c in chunks {
            let text = self.words(&pcm[c.start..c.end], stop)?;
            if !text.is_empty() {
                out.push(text);
            }
        }
        Ok(out.join(" "))
    }
}

impl Decode for Remote {
    fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
        self.decode_until(pcm, &AtomicBool::new(false))
    }

    fn decode_until(&mut self, pcm: &[f32], closed: &AtomicBool) -> anyhow::Result<String> {
        self.whole(pcm, &|| closed.load(Ordering::SeqCst))
            .map_err(plain)
    }
}

/// An error in the words the user reads, without the code its `Display` ends with.
pub(crate) fn plain(e: Error) -> anyhow::Error {
    anyhow::anyhow!(e.detail)
}

/// Sleeps `d`; false when `stop` turned true first.
fn pause(d: Duration, stop: &(dyn Fn() -> bool + Sync)) -> bool {
    let until = std::time::Instant::now() + d;
    loop {
        if stop() {
            return false;
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// A read reply.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reply {
    pub(crate) text: String,
    /// Stretches with usable times, in order; `None` when the service gave none.
    pub(crate) timed: Option<Vec<Timed>>,
}

/// Reads a reply to `ms` of audio; `None` when it isn't a transcription.
fn reply(body: &[u8], ms: u64) -> Option<Reply> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let text = v.get("text")?.as_str()?.trim().to_string();
    let list = |key: &str| v.get(key).and_then(Value::as_array);
    let timed = if text.is_empty() {
        // Nothing was said: nothing to place.
        Some(Vec::new())
    } else {
        list("segments")
            .and_then(|s| segments(s, ms))
            .or_else(|| list("words").and_then(|w| words(w, ms)))
    };
    Some(Reply { text, timed })
}

/// An entry's start and end in ms, kept inside the audio; `None` when they make no sense.
fn span(v: &Value, ms: u64) -> Option<(u64, u64)> {
    let at = |key: &str| {
        let s = v.get(key)?.as_f64()?;
        (s.is_finite() && s >= 0.0).then_some((s * 1000.0).round() as u64)
    };
    let (start, end) = (at("start")?, at("end")?);
    // Whisper models give times a little past the end of the audio.
    (end >= start && start <= ms + 1_000).then_some((start.min(ms), end.min(ms)))
}

fn segments(list: &[Value], ms: u64) -> Option<Vec<Timed>> {
    let mut out = Vec::new();
    for s in list {
        let (start_ms, end_ms) = span(s, ms)?;
        let text = s.get("text")?.as_str()?.trim();
        // Whisper's own rule for words made up over silence.
        let n = |key: &str| s.get(key).and_then(Value::as_f64);
        let made_up = n("no_speech_prob").is_some_and(|p| p > 0.6)
            && n("avg_logprob").is_some_and(|p| p < -1.0);
        if !text.is_empty() && !made_up {
            out.push(Timed {
                start_ms,
                end_ms,
                text: text.to_string(),
            });
        }
    }
    usable(out, !list.is_empty())
}

fn words(list: &[Value], ms: u64) -> Option<Vec<Timed>> {
    let mut out: Vec<Timed> = Vec::new();
    for w in list {
        let (start_ms, end_ms) = span(w, ms)?;
        let text = w.get("word")?.as_str()?.trim();
        match out.last_mut() {
            Some(t)
                if start_ms.saturating_sub(t.end_ms) < WORD_GAP_MS
                    && end_ms.saturating_sub(t.start_ms) <= 30_000 =>
            {
                t.end_ms = t.end_ms.max(end_ms);
                t.text.push(' ');
                t.text.push_str(text);
            }
            _ => out.push(Timed {
                start_ms,
                end_ms,
                text: text.to_string(),
            }),
        }
    }
    usable(out, !list.is_empty())
}

/// Times worth using: there are some, they aren't all empty (a server that fills in zeros), and no
/// stretch is so long that it can't say who spoke.
fn usable(mut t: Vec<Timed>, any: bool) -> Option<Vec<Timed>> {
    let sane = any
        && (t.is_empty() || t.iter().any(|s| s.end_ms > s.start_ms))
        && t.iter().all(|s| s.end_ms - s.start_ms <= MAX_SEGMENT_MS);
    t.sort_by_key(|s| (s.start_ms, s.end_ms));
    sane.then_some(t)
}

const _: () = assert!(RATE == 16_000);

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{quiet, tone};
    use super::*;
    use std::sync::Mutex;

    type Answer = Box<dyn Fn(usize, &[u8]) -> Result<Vec<u8>, Error> + Send + Sync>;

    /// Answers each request with a function of its number and body, and keeps the bodies.
    struct Fake {
        seen: Mutex<Vec<Vec<u8>>>,
        answer: Answer,
    }

    impl Post for Fake {
        fn post(
            &self,
            content_type: &str,
            body: Vec<u8>,
            _: Duration,
            _: &(dyn Fn() -> bool + Sync),
        ) -> Result<Vec<u8>, Error> {
            let boundary = content_type.split("boundary=").nth(1).unwrap();
            assert!(body.ends_with(format!("--{boundary}--\r\n").as_bytes()));
            let n = {
                let mut seen = self.seen.lock().unwrap();
                seen.push(body.clone());
                seen.len() - 1
            };
            (self.answer)(n, &body)
        }
    }

    fn fake(
        answer: impl Fn(usize, &[u8]) -> Result<Vec<u8>, Error> + Send + Sync + 'static,
    ) -> Arc<Fake> {
        Arc::new(Fake {
            seen: Mutex::new(Vec::new()),
            answer: Box::new(answer),
        })
    }

    fn said(text: &str) -> Result<Vec<u8>, Error> {
        Ok(serde_json::json!({ "text": text }).to_string().into_bytes())
    }

    fn failed(kind: Kind) -> Result<Vec<u8>, Error> {
        Err(Error::new(kind, "no"))
    }

    /// The form's text before the audio.
    fn head(body: &[u8]) -> String {
        let at = body.windows(4).position(|w| w == b"RIFF").unwrap();
        String::from_utf8(body[..at].to_vec()).unwrap()
    }

    #[test]
    fn each_service_is_asked_in_its_own_shape() {
        let f = fake(|_, _| said("hi"));
        let ask = |provider: &str, model: &str| {
            let r = Remote::new(f.clone(), provider, "S", model).with_language("en");
            r.timed(&tone(200), &|| false).unwrap();
            head(f.seen.lock().unwrap().last().unwrap())
        };
        let openai = ask("openai", "");
        assert!(openai.contains("\r\n\r\ngpt-transcribe\r\n"), "{openai}");
        assert!(!openai.contains("response_format") && !openai.contains("language"));
        assert!(ask("openai", "whisper-1").contains("verbose_json"));
        let groq = ask("groq", "");
        assert!(groq.contains("whisper-large-v3-turbo") && groq.contains("verbose_json"));
        assert!(groq.contains("name=\"language\"\r\n\r\nen\r\n"));
        let mistral = ask("mistral", "");
        assert!(mistral.contains("name=\"timestamp_granularities\"\r\n\r\nsegment\r\n"));
        assert!(!mistral.contains("response_format"));
        let own = ask("custom", "");
        assert!(!own.contains("name=\"model\""), "no model named, none sent");
        assert!(own.contains("filename=\"audio.wav\""));
        let odd = ask("custom", "m\r\nContent-Disposition: x");
        assert!(
            odd.contains("mContent-Disposition: x\r\n"),
            "one line: {odd}"
        );
    }

    #[test]
    fn a_long_dictation_goes_in_pieces_and_comes_back_joined() {
        let f = fake(|n, body| {
            assert!(body.len() <= 4_000 * 32 + FORM_BYTES);
            said(&format!(" part{n} "))
        });
        let mut r = Remote::new(f.clone(), "custom", "S", "m").with_max_ms(4_000);
        let pcm = [
            tone(3_000),
            quiet(800),
            tone(3_000),
            quiet(800),
            tone(3_000),
        ]
        .concat();
        assert_eq!(r.decode(&pcm).unwrap(), "part0 part1 part2");
        assert_eq!(r.decode(&[]).unwrap(), "");
        assert_eq!(f.seen.lock().unwrap().len(), 3, "no audio, no request");
        assert_eq!(
            r.decode(&quiet(300)).unwrap(),
            "part3",
            "short audio goes as it is"
        );
    }

    #[test]
    fn five_minutes_fits_the_smallest_service_limit() {
        let r = Remote::new(fake(|_, _| said("")), "openai", "S", "");
        assert_eq!(pieces::ms(r.max_samples), MAX_REQUEST_MS);
        const { assert!(MAX_REQUEST_MS as usize * 32 + FORM_BYTES < MAX_REQUEST_BYTES) };
    }

    #[test]
    fn times_are_used_only_when_they_make_sense() {
        let timed = |v: Value| reply(v.to_string().as_bytes(), 60_000).unwrap().timed;
        let t = |start_ms, end_ms, text: &str| Timed {
            start_ms,
            end_ms,
            text: text.into(),
        };
        let seg =
            |s: f64, e: f64, text: &str| serde_json::json!({"start": s, "end": e, "text": text});
        assert_eq!(
            timed(
                serde_json::json!({"text": "a b", "segments": [seg(2.0, 60.4, "x"), seg(0.0, 1.5, " a ")]})
            ),
            None,
            "one stretch of nearly a minute says nothing about who spoke"
        );
        assert_eq!(
            timed(
                serde_json::json!({"text": "a b", "segments": [seg(30.0, 60.4, "b"), seg(0.0, 1.5, " a ")]})
            ),
            Some(vec![t(0, 1_500, "a"), t(30_000, 60_000, "b")])
        );
        assert_eq!(
            timed(serde_json::json!({"text": "a", "segments": []})),
            None
        );
        assert_eq!(
            timed(serde_json::json!({"text": "a", "segments": [seg(0.0, 0.0, "a")]})),
            None
        );
        assert_eq!(
            timed(
                serde_json::json!({"text": "a", "segments": [{"start": null, "end": null, "text": "a"}]})
            ),
            None
        );
        assert_eq!(
            timed(serde_json::json!({"text": "a", "segments": [seg(99.0, 100.0, "a")]})),
            None
        );
        assert_eq!(timed(serde_json::json!({"text": ""})), Some(vec![]));
        let made_up = serde_json::json!({"text": "Thank you.", "segments": [
            {"start": 0.0, "end": 2.0, "text": "Thank you.", "no_speech_prob": 0.9, "avg_logprob": -1.4}]});
        assert_eq!(timed(made_up), Some(vec![]));
        let word = |s: f64, e: f64, w: &str| serde_json::json!({"start": s, "end": e, "word": w});
        assert_eq!(
            timed(
                serde_json::json!({"text": "a b c", "words": [word(0.0, 0.4, "a"), word(0.5, 0.9, "b"), word(3.0, 3.2, "c")]})
            ),
            Some(vec![t(0, 900, "a b"), t(3_000, 3_200, "c")])
        );
        assert!(reply(b"<html>", 1).is_none());
        assert!(reply(br#"{"error":"no"}"#, 1).is_none());
    }

    #[test]
    fn a_passing_failure_is_tried_again_and_a_lasting_one_is_not() {
        let quick = Retry(vec![Duration::ZERO, Duration::ZERO]);
        let f = fake(|n, _| match n {
            0 => failed(Kind::RateLimited),
            1 => failed(Kind::Unreachable),
            _ => said("ok"),
        });
        let r = Remote::new(f.clone(), "groq", "Groq", "").with_retry(quick.clone());
        assert_eq!(r.words(&tone(100), &|| false).unwrap(), "ok");
        for kind in [
            Kind::BadKey,
            Kind::ModelNotFound,
            Kind::BadReply,
            Kind::Unsupported,
        ] {
            let f = fake(move |_, _| failed(kind));
            let r = Remote::new(f.clone(), "groq", "Groq", "").with_retry(quick.clone());
            assert_eq!(r.words(&tone(100), &|| false).unwrap_err().kind, kind);
            assert_eq!(f.seen.lock().unwrap().len(), 1, "{kind:?}");
        }
        let f = fake(|_, _| failed(Kind::Timeout));
        let r = Remote::new(f.clone(), "groq", "Groq", "").with_retry(quick);
        assert_eq!(
            r.words(&tone(100), &|| false).unwrap_err().kind,
            Kind::Timeout
        );
        assert_eq!(f.seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_stop_ends_the_wait_before_the_next_try() {
        let f = fake(|_, _| failed(Kind::Unreachable));
        let r = Remote::new(f.clone(), "groq", "Groq", "")
            .with_retry(Retry(vec![Duration::from_secs(60)]));
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::SeqCst);
            });
            let e = r
                .words(&tone(100), &|| stop.load(Ordering::SeqCst))
                .unwrap_err();
            assert_eq!(e.kind, Kind::Stopped);
        });
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(f.seen.lock().unwrap().len(), 1);
    }
}
