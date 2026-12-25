//! K1 and K2 of the AI choice contract on two local stub servers: a key stored for one address goes in
//! no request to another, whether the page asks for it or the first server redirects there.
//! No real service, no real key, and never Windows' credential store.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use whisper_ai::providers::ApiKey;
use whisper_core::agent::key::KeySource;
use whisper_core::ai_config::{
    Ai, AiApi, AiChoice, AiFeature, AiSettings, AiSource, KeyStore, StoreFailed,
};

const KEY: &str = "sk-STUB-key-for-the-first-server";
const ENV_KEY: &str = "sk-STUB-environment-key";

#[derive(Default)]
struct Memory(Mutex<HashMap<(AiFeature, String), ApiKey>>);

impl KeyStore for Memory {
    fn get(&self, feature: AiFeature, origin: &str) -> Result<Option<ApiKey>, StoreFailed> {
        let keys = self.0.lock().unwrap();
        Ok(keys.get(&(feature, origin.to_string())).cloned())
    }
    fn set(&self, feature: AiFeature, origin: &str, key: &ApiKey) -> Result<(), StoreFailed> {
        let mut keys = self.0.lock().unwrap();
        keys.insert((feature, origin.to_string()), key.clone());
        Ok(())
    }
    fn remove(&self, feature: AiFeature, origin: &str) -> Result<(), StoreFailed> {
        self.0
            .lock()
            .unwrap()
            .remove(&(feature, origin.to_string()));
        Ok(())
    }
    fn clear(&self, feature: AiFeature) -> Result<(), StoreFailed> {
        self.0.lock().unwrap().retain(|(f, _), _| *f != feature);
        Ok(())
    }
}

/// An environment that holds the agent's key.
struct Env;

impl KeySource for Env {
    fn user_env(&self, _: &str) -> Option<String> {
        Some(ENV_KEY.into())
    }
    fn process_env(&self, _: &str) -> Option<String> {
        None
    }
}

/// Answers every request the same way and keeps each one whole, as text.
struct Stub {
    port: u16,
    got: Arc<Mutex<Vec<String>>>,
}

impl Stub {
    fn start(answer: String) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let got = Arc::new(Mutex::new(Vec::new()));
        let log = got.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                if let Some(request) = read_request(&stream) {
                    log.lock().unwrap().push(request);
                    let _ = stream.write_all(answer.as_bytes());
                }
            }
        });
        Stub { port, got }
    }

    fn listing() -> Stub {
        Stub::start(answer("200 OK", "", r#"{"data": [{"id": "m1"}]}"#))
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn got(&self) -> Vec<String> {
        self.got.lock().unwrap().clone()
    }
}

fn answer(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn read_request(stream: &TcpStream) -> Option<String> {
    let mut r = BufReader::new(stream.try_clone().ok()?);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        let read = r.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().ok()?;
        }
        head.push_str(&line);
        if read <= 2 {
            break;
        }
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    Some(head + &String::from_utf8_lossy(&body))
}

fn at(url: &str, api: AiApi) -> AiChoice {
    AiChoice {
        source: AiSource::LocalServer,
        provider: "custom".into(),
        api,
        base_url: url.into(),
        model: "m1".into(),
        ..AiFeature::Writing.default_choice()
    }
}

fn ai() -> Ai {
    let ai = Ai::new(Arc::new(Memory::default()), Arc::new(Env));
    ai.load(AiSettings::default());
    ai
}

const ASKS: [(AiFeature, AiApi); 4] = [
    (AiFeature::Writing, AiApi::Openai),
    (AiFeature::MeetingSummary, AiApi::Anthropic),
    (AiFeature::Agent, AiApi::Openai),
    (AiFeature::Agent, AiApi::Anthropic),
];

#[test]
fn a_key_stored_for_one_address_goes_in_no_request_to_another() {
    for (feature, api) in ASKS {
        let (first, second) = (Stub::listing(), Stub::listing());
        let (ai, a, b) = (ai(), at(&first.url(), api), at(&second.url(), api));
        ai.set_key(feature, &a, KEY, &first.url()).unwrap();
        for choice in [&a, &b] {
            assert_eq!(ai.models(feature, choice).unwrap()[0].id, "m1");
            // The answer isn't one to a prompt or a sound; only what was sent matters here.
            let _ = ai.test(feature, choice, None);
        }
        let (at_first, at_second) = (first.got(), second.got());
        assert!(at_first.len() >= 2 && at_second.len() >= 2);
        // The control: the search would find a key that was sent.
        assert!(at_first.iter().all(|r| r.contains(KEY)), "{feature:?}");
        for request in at_second {
            assert!(!request.contains("sk-STUB"), "{feature:?} {api:?}");
        }
    }
}

#[test]
fn a_redirect_takes_no_key_to_another_address() {
    for (feature, api) in ASKS {
        for status in ["301 X", "302 X", "307 X", "308 X"] {
            let second = Stub::listing();
            let to = format!("Location: {}/models\r\n", second.url());
            let first = Stub::start(answer(status, &to, ""));
            let (ai, a) = (ai(), at(&first.url(), api));
            ai.set_key(feature, &a, KEY, &first.url()).unwrap();
            assert!(ai.models(feature, &a).is_err(), "{status}");
            assert!(ai.test(feature, &a, None).is_err(), "{status}");
            assert!(first.got().len() >= 2);
            assert!(second.got().is_empty(), "{feature:?} {status}");
        }
    }
}
