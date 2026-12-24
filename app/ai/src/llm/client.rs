//! llama-server's OpenAI-style chat endpoint, streamed. `Prompt.prefix` is the system message and
//! `Prompt.suffix` the user message; the server applies the model's own chat template.

use super::Prompt;
use crate::providers::net::{runtime, AbortOnDrop};
use anyhow::Context;
use crossbeam_channel::RecvTimeoutError;
use serde_json::{json, Value};
use std::time::Duration;

/// The longest reply a job may produce. Callers keep this much of the context free for it; a reply
/// cut off at this length ends as `End::Truncated`.
pub const MAX_REPLY_TOKENS: u32 = 2048;

/// What the queue sends its requests through: the built-in llama-server (`Client`) or a model the
/// user picked (`providers::TextModel`).
pub(crate) trait Transport: Send + Sync {
    /// Streams one reply at this temperature and cap, calling `token` for each piece. `stop` is
    /// looked at all along, also while the server sends nothing; a stop drops the connection.
    fn stream_capped(
        &self,
        prompt: &Prompt,
        temperature: f32,
        max_tokens: u32,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End>;

    /// Reads `prefix` ahead of the real request, if the server can; `stop` as above.
    fn prefill(&self, prefix: &str, stop: &dyn Fn() -> bool) -> anyhow::Result<()>;
}

impl Transport for Client {
    fn stream_capped(
        &self,
        prompt: &Prompt,
        temperature: f32,
        max_tokens: u32,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End> {
        Client::stream_capped(self, prompt, temperature, max_tokens, token, stop)
    }

    fn prefill(&self, prefix: &str, stop: &dyn Fn() -> bool) -> anyhow::Result<()> {
        Client::prefill(self, prefix, stop)
    }
}

pub(crate) struct Client {
    http: reqwest::Client,
    url: String,
}

/// How a streamed request ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum End {
    Done,
    /// `stop()` said to stop; the connection was dropped mid-stream.
    Stopped,
    /// The server cut the reply at `MAX_REPLY_TOKENS`.
    Truncated,
}

impl Client {
    pub(crate) fn new(url: String) -> Client {
        // No timeout: a long reply streams for many seconds, and a caller that has waited enough
        // says so through `stop`. Connecting is loopback.
        let http = reqwest::Client::builder().build().expect("HTTP client");
        Client { http, url }
    }

    /// Streams one chat completion, calling `token` for each piece of text, until `stop`. Sends no temperature (the server's default); the queue uses `stream_capped`.
    // No caller since every request sends its temperature (decision 43); Dict AI decides whether
    // it goes.
    #[allow(dead_code)]
    pub(crate) fn stream(
        &self,
        prompt: &Prompt,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End> {
        self.send(stream_body(prompt, None), token, stop)
    }

    /// `stream` at this temperature (decision 43: every request sends its own) and with its own
    /// reply cap (LF-M1: `MAX_REPLY_TOKENS`, or more for the final meeting summary). The queue's
    /// caller.
    pub(crate) fn stream_capped(
        &self,
        prompt: &Prompt,
        temperature: f32,
        max_tokens: u32,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End> {
        let mut body = stream_body(prompt, Some(temperature));
        body["max_tokens"] = json!(max_tokens);
        self.send(body, token, stop)
    }

    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}/v1/chat/completions", self.url))
            .bearer_auth(super::server::api_key())
            .json(body)
    }

    fn send(
        &self,
        body: Value,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End> {
        // A reply is whole only when the server says it ended ([DONE] or a finish_reason); an error
        // event or a stream that just stops is an error, never a finished reply.
        let mut finish: Option<End> = None;
        let mut think = ThinkFilter::default();
        // Takes one line of the stream; `false` when it was the last.
        let mut read = |line: &[u8]| -> anyhow::Result<bool> {
            let line = std::str::from_utf8(line).context("the text model's stream broke")?;
            let event = sse(line.trim_end_matches(['\r', '\n']));
            if let Some(err) = event.error {
                anyhow::bail!("the text model server reported an error: {err}");
            }
            if let Some(t) = &event.text {
                let visible = think.push(t);
                if !visible.is_empty() {
                    token(&visible);
                }
            }
            match event.finish.as_deref() {
                Some("length") => finish = Some(End::Truncated),
                Some(_) => finish = finish.take().or(Some(End::Done)),
                None => {}
            }
            if event.done {
                finish = finish.take().or(Some(End::Done));
            }
            Ok(!event.done)
        };
        let mut unread = Vec::new();
        let mut more = true;
        let messages = (
            "the text model server did not answer",
            "the text model server refused the request",
        );
        let ran = exchange(self.post(&body), messages, stop, &mut |bytes| {
            unread.extend_from_slice(bytes);
            while let Some(end) = unread.iter().position(|b| *b == b'\n') {
                if stop() {
                    break;
                }
                let line: Vec<u8> = unread.drain(..=end).collect();
                more = read(&line)?;
                if !more {
                    break;
                }
            }
            Ok(more)
        })?;
        if !ran {
            return Ok(End::Stopped);
        }
        // A last line with no newline after it.
        if more && !unread.is_empty() {
            read(&unread)?;
        }
        let end = finish.context("the text model's stream ended before the reply did")?;
        let rest = think.finish()?;
        if !rest.is_empty() {
            token(&rest);
        }
        Ok(end)
    }

    /// Fills the server's cache slot with `prefix`, generating nothing.
    pub(crate) fn prefill(&self, prefix: &str, stop: &dyn Fn() -> bool) -> anyhow::Result<()> {
        let request = self.post(&chat_body(prefix, "", false));
        let messages = (
            "the text model server did not answer the prefill",
            "the text model server refused the prefill",
        );
        exchange(request, messages, stop, &mut |_| Ok(true))?;
        Ok(())
    }
}

/// How often a request looks at `stop` while the server sends nothing.
const STOP_POLL: Duration = Duration::from_millis(50);

/// What a request's task reports.
enum Piece {
    Bytes(Vec<u8>),
    End(anyhow::Result<()>),
}

/// Sends `request` off the queue's thread and hands `on_bytes` what arrives, until it wants no more.
/// `stop` is looked at every `STOP_POLL` whether or not the server says anything, and every way out
/// drops the request, which closes its connection. `Ok(false)`: stopped. `messages`: the errors for
/// no answer and a refusal.
fn exchange(
    request: reqwest::RequestBuilder,
    messages: (&'static str, &'static str),
    stop: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(&[u8]) -> anyhow::Result<bool>,
) -> anyhow::Result<bool> {
    if stop() {
        return Ok(false);
    }
    let (tx, rx) = crossbeam_channel::unbounded();
    let task = runtime()?.spawn(async move {
        let ended = async {
            let sent = request.send().await.context(messages.0)?;
            let mut reply = sent.error_for_status().context(messages.1)?;
            while let Some(bytes) = reply
                .chunk()
                .await
                .context("the text model's stream broke")?
            {
                if tx.send(Piece::Bytes(bytes.to_vec())).is_err() {
                    break;
                }
            }
            anyhow::Ok(())
        }
        .await;
        let _ = tx.send(Piece::End(ended));
    });
    let _abort = AbortOnDrop(task);
    loop {
        if stop() {
            return Ok(false);
        }
        match rx.recv_timeout(STOP_POLL) {
            Ok(Piece::Bytes(bytes)) => {
                if !on_bytes(&bytes)? {
                    return Ok(true);
                }
            }
            Ok(Piece::End(ended)) => return ended.map(|()| true),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("the text model's request ended early")
            }
        }
    }
}

/// The request body. Thinking is off: llama-server turns Gemma's `enable_thinking` on by default,
/// which made each short rewrite generate ~350 hidden tokens (~10 s). A prefill (`stream` false)
/// generates nothing and renders the same template, so its cached prefix matches the real request.
fn chat_body(system: &str, user: &str, stream: bool) -> Value {
    let mut body = json!({
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "cache_prompt": true,
        "id_slot": 0,
        "chat_template_kwargs": {"enable_thinking": false},
    });
    if stream {
        body["stream"] = json!(true);
        body["max_tokens"] = json!(MAX_REPLY_TOKENS);
    } else {
        body["n_predict"] = json!(0);
    }
    body
}

/// A streamed request's body, with its temperature when one is given.
fn stream_body(prompt: &Prompt, temperature: Option<f32>) -> Value {
    let mut body = chat_body(&prompt.prefix, &prompt.suffix, true);
    if let Some(t) = temperature {
        body["temperature"] = json!(t);
    }
    body
}

/// Thinking blocks, opening and closing tags: the common `<think>` and Gemma 4's channel markers.
const THINK_TAGS: [(&str, &str); 2] = [("<think>", "</think>"), ("<|channel>", "<channel|>")];

static THINK_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Removes a thinking block that opens the reply (a defence for a server build that ignores
/// `enable_thinking: false`), whatever the token boundaries. Only the reply's start is looked at: once
/// visible text has come, a literal `<think>` later is the user's text and passes through.
#[derive(Default)]
pub(crate) struct ThinkFilter {
    pending: String,
    /// Inside a block: its closing tag.
    inside: Option<&'static str>,
    /// Visible text has started; nothing more is filtered.
    through: bool,
}

impl ThinkFilter {
    pub(crate) fn push(&mut self, piece: &str) -> String {
        if self.through {
            return piece.to_string();
        }
        self.pending.push_str(piece);
        loop {
            if let Some(close) = self.inside {
                let Some(i) = self.pending.find(close) else {
                    // Keep only what could be the start of the closing tag.
                    let keep = partial_suffix(&self.pending, &[close]);
                    self.pending.drain(..self.pending.len() - keep);
                    return String::new();
                };
                self.pending.drain(..i + close.len());
                self.inside = None;
                continue;
            }
            let lead = self.pending.trim_start();
            if let Some(&(open, close)) = THINK_TAGS.iter().find(|(o, _)| lead.starts_with(o)) {
                let at = self.pending.len() - lead.len() + open.len();
                self.pending.drain(..at);
                self.inside = Some(close);
                if !THINK_WARNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    eprintln!("whisper: the text model sent a thinking block; it was removed");
                }
                continue;
            }
            // Still only whitespace, or the start of an opening tag: wait for more.
            if lead.is_empty() || THINK_TAGS.iter().any(|(o, _)| o.starts_with(lead)) {
                return String::new();
            }
            self.through = true;
            return std::mem::take(&mut self.pending);
        }
    }

    /// The text held back at the end of the reply; an error if a thinking block never closed.
    pub(crate) fn finish(&mut self) -> anyhow::Result<String> {
        anyhow::ensure!(
            self.inside.is_none(),
            "the text model's reply was only an unfinished thinking block"
        );
        Ok(std::mem::take(&mut self.pending))
    }
}

/// The length of the longest end of `text` that is a proper start of one of `tags`.
fn partial_suffix(text: &str, tags: &[&str]) -> usize {
    tags.iter()
        .flat_map(|tag| (1..tag.len()).rev().map(move |n| &tag[..n]))
        .filter(|start| text.ends_with(start))
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// What one server-sent-events line carries.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sse {
    text: Option<String>,
    /// The choice's finish_reason ("stop", "length", ...), when the reply ended.
    finish: Option<String>,
    /// The server's error message (llama-server sends `{"error": ...}` mid-stream).
    error: Option<String>,
    done: bool,
}

fn sse(line: &str) -> Sse {
    let Some(data) = line.strip_prefix("data:").map(str::trim) else {
        return Sse::default();
    };
    if data == "[DONE]" {
        return Sse {
            done: true,
            ..Sse::default()
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else {
        return Sse::default();
    };
    let error = v.get("error").map(|e| {
        e.get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| e.to_string())
    });
    let text = v
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let finish = v
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str);
    Sse {
        text: text.map(str::to_string),
        finish: finish.map(str::to_string),
        error,
        done: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn think_blocks_are_stripped_across_token_splits() {
        let run = |pieces: &[&str]| -> anyhow::Result<String> {
            let mut f = ThinkFilter::default();
            let mut out: String = pieces.iter().map(|p| f.push(p)).collect();
            out.push_str(&f.finish()?);
            Ok(out)
        };
        assert_eq!(run(&["Hi ", "Sam."]).unwrap(), "Hi Sam.");
        assert_eq!(run(&["<think>plan it</think>Hi Sam."]).unwrap(), "Hi Sam.");
        assert_eq!(
            run(&["<thi", "nk>pl", "an</th", "ink>", "Hi ", "Sam."]).unwrap(),
            "Hi Sam."
        );
        assert_eq!(run(&["  <|channel>thought<chan", "nel|>B"]).unwrap(), "B");
        assert_eq!(
            run(&["x < y and a <b> tag"]).unwrap(),
            "x < y and a <b> tag",
            "a lone < is text"
        );
        assert_eq!(
            run(&["<thi"]).unwrap(),
            "<thi",
            "held text comes back at the end"
        );
        // H4: only the reply's start is filtered; a literal tag later is the user's text.
        assert_eq!(
            run(&["Use the <think> tag ", "here."]).unwrap(),
            "Use the <think> tag here."
        );
        assert_eq!(
            run(&["ok <think>never closed"]).unwrap(),
            "ok <think>never closed"
        );
        // A reply that is only an unclosed block is an error, not an empty reply.
        assert!(run(&["<think>never closed"]).is_err());
    }

    #[test]
    fn stream_events_are_read() {
        let e = sse(r#"data: {"error":{"code":500,"message":"context size exceeded"}}"#);
        assert_eq!(e.error.as_deref(), Some("context size exceeded"));
        let e = sse(r#"data: {"choices":[{"delta":{"content":"end"},"finish_reason":"stop"}]}"#);
        assert_eq!(
            (e.text.as_deref(), e.finish.as_deref()),
            (Some("end"), Some("stop"))
        );
    }

    #[test]
    fn thinking_is_off_in_every_request() {
        for (body, stream) in [
            (chat_body("sys", "user", true), true),
            (chat_body("sys", "", false), false),
        ] {
            assert_eq!(
                body["chat_template_kwargs"]["enable_thinking"],
                json!(false)
            );
            assert_eq!(body["messages"][0]["content"], json!("sys"));
            assert_eq!(body["id_slot"], json!(0));
            assert_eq!(body.get("stream").is_some(), stream);
        }
        assert_eq!(
            chat_body("s", "u", true)["max_tokens"],
            json!(MAX_REPLY_TOKENS)
        );
        assert_eq!(chat_body("s", "", false)["n_predict"], json!(0));
    }

    // Decision 43: the temperature goes on the wire only when the queue gives one.
    #[test]
    fn stream_body_carries_the_temperature() {
        let p = Prompt {
            prefix: "sys".into(),
            suffix: "user".into(),
        };
        assert_eq!(stream_body(&p, Some(0.2))["temperature"], json!(0.2_f32));
        assert!(stream_body(&p, None).get("temperature").is_none());
        assert_eq!(stream_body(&p, None), chat_body("sys", "user", true));
        // A prefill generates nothing, so it never needs one.
        assert!(chat_body("sys", "", false).get("temperature").is_none());
    }

    #[test]
    fn reads_sse_lines() {
        let text = |t: &str| Sse {
            text: Some(t.into()),
            ..Sse::default()
        };
        assert_eq!(
            sse(r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#),
            text("Hi")
        );
        assert_eq!(
            sse("data: [DONE]"),
            Sse {
                done: true,
                ..Sse::default()
            }
        );
        assert_eq!(
            sse(r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#),
            Sse::default()
        );
        assert_eq!(sse(""), Sse::default());
        assert_eq!(sse(": keep-alive"), Sse::default());
        let cut = sse(r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#);
        assert_eq!(cut.finish.as_deref(), Some("length"));
    }

    // t6-llm-vb-m4: a server that refuses requests without this run's key (as llama-server with
    // LLAMA_API_KEY does) still answers our client, and refuses a request that has no key.
    #[test]
    fn our_client_sends_the_runs_key_and_a_keyless_request_is_refused() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let want = format!("authorization: bearer {}", super::super::server::api_key());
        std::thread::spawn(move || {
            for conn in listener.incoming().take(2) {
                let mut conn = conn.unwrap();
                // The whole request (head and body), so closing never resets an unread socket.
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                let head = loop {
                    let n = conn.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_lowercase();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len: usize = text[..end]
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map_or(0, |v| v.trim().parse().unwrap());
                        if got.len() >= end + 4 + len || n == 0 {
                            break text;
                        }
                    }
                };
                let status = if head.contains(&want) {
                    "200 OK"
                } else {
                    "401 Unauthorized"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                );
                conn.write_all(reply.as_bytes()).unwrap();
            }
        });
        Client::new(url.clone()).prefill("sys", &|| false).unwrap();
        let keyless = reqwest::blocking::Client::new()
            .post(format!("{url}/v1/chat/completions"))
            .json(&chat_body("sys", "", false))
            .send()
            .unwrap();
        assert_eq!(keyless.status(), reqwest::StatusCode::UNAUTHORIZED);
    }
}
