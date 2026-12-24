//! The user's own text model behind the app's job queue: OpenAI-style chat completions (Ollama, LM
//! Studio, llama.cpp, vLLM, OpenAI, OpenRouter, Groq, Mistral, DeepSeek, Gemini's compatible
//! address) and Anthropic Messages, both streamed. The checks on what comes back (missing numbers
//! and names, task owners, figures) sit above the queue, so they run whichever model answered.
//!
//! Models differ in which optional fields they take. A request starts with the fields its service
//! documents; one a refusal names is dropped or renamed and the request sent again, and what worked
//! is kept for the next one. Nothing has been written to the caller by then.

use super::error::{classify, Error, Kind};
use super::net::{Api, Endpoint, Limits, Place};
use crate::llm::client::{End, ThinkFilter, Transport};
use crate::llm::Prompt;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

/// Room for a model's hidden thinking, which online services count in the reply's cap.
const THINKING_ROOM: u32 = 4096;
/// A reply that isn't a stream is kept up to this, to be read whole.
const PLAIN_BYTES: usize = 4 * 1024 * 1024;

/// One feature's model on a server the user picked.
pub struct TextModel {
    endpoint: Endpoint,
    model: String,
    /// The optional fields that last worked.
    shape: Mutex<Shape>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// Which way of giving the reply's cap: `caps` lists them.
    cap: usize,
    temperature: bool,
    /// Ask for little thinking (`little_thinking`).
    effort: bool,
}

impl TextModel {
    pub fn new(endpoint: Endpoint, model: &str) -> TextModel {
        // Anthropic takes no temperature (it was removed for current models).
        let temperature = endpoint.host() != "api.anthropic.com";
        TextModel {
            endpoint,
            model: model.to_string(),
            shape: Mutex::new(Shape {
                cap: 0,
                temperature,
                effort: true,
            }),
        }
    }

    /// One whole reply, for the test button.
    pub fn complete(
        &self,
        prompt: &Prompt,
        max_tokens: u32,
        stop: &dyn Fn() -> bool,
    ) -> Result<String, Error> {
        let mut text = String::new();
        self.stream(prompt, 0.2, max_tokens, &mut |t| text.push_str(t), stop)?;
        match text.trim() {
            "" => Err(self.error(Kind::BadReply, "sent an empty reply")),
            t => Ok(t.to_string()),
        }
    }

    fn stream(
        &self,
        prompt: &Prompt,
        temperature: f32,
        max_tokens: u32,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<End, Error> {
        let mut shape = *self.shape.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let body = self.body(prompt, temperature, max_tokens, shape);
            match self.once(&body, token, stop) {
                Err(e) => match e.field.and_then(|f| self.without(shape, f)) {
                    Some(next) => shape = next,
                    None => return Err(e),
                },
                Ok(end) => {
                    *self.shape.lock().unwrap_or_else(|e| e.into_inner()) = shape;
                    return Ok(end);
                }
            }
        }
    }

    /// `shape` with the refused field gone or given another way; `None` when nothing is left to try.
    fn without(&self, shape: Shape, field: &str) -> Option<Shape> {
        match field {
            "max_tokens" | "max_completion_tokens" => {
                let cap = shape.cap + 1;
                (cap < self.caps().len()).then_some(Shape { cap, ..shape })
            }
            "temperature" => shape.temperature.then_some(Shape {
                temperature: false,
                ..shape
            }),
            _ => (shape.effort && self.little_thinking().is_some()).then_some(Shape {
                effort: false,
                ..shape
            }),
        }
    }

    /// The ways to give the reply's cap, in the order tried: the field, and room for thinking.
    fn caps(&self) -> Vec<(&'static str, u32)> {
        let online = self.endpoint.place() == Place::Internet;
        let (old, new) = ("max_tokens", "max_completion_tokens");
        let names = match (self.endpoint.api(), self.endpoint.host()) {
            (Api::Anthropic, _) => vec![old],
            (_, "api.openai.com" | "api.groq.com") => vec![new, old],
            _ => vec![old, new],
        };
        let rooms: &[u32] = if online { &[THINKING_ROOM, 0] } else { &[0] };
        rooms
            .iter()
            .flat_map(|room| names.iter().map(move |name| (*name, *room)))
            .collect()
    }

    /// The field that asks this service for little or no thinking: a dictation can't wait for it.
    fn little_thinking(&self) -> Option<(&'static str, Value)> {
        match self.endpoint.host() {
            "api.anthropic.com" => Some(("output_config", json!({"effort": "low"}))),
            "api.openai.com" | "generativelanguage.googleapis.com" => {
                Some(("reasoning_effort", json!("low")))
            }
            "api.deepseek.com" => Some(("thinking", json!({"type": "disabled"}))),
            _ => None,
        }
    }

    fn body(&self, prompt: &Prompt, temperature: f32, max_tokens: u32, shape: Shape) -> Value {
        let user = json!({"role": "user", "content": prompt.suffix});
        let mut body = json!({"model": self.model, "stream": true});
        match self.endpoint.api() {
            Api::Openai => {
                body["messages"] = json!([{"role": "system", "content": prompt.prefix}, user]);
            }
            Api::Anthropic => {
                body["system"] = json!(prompt.prefix);
                body["messages"] = json!([user]);
            }
        }
        let (name, room) = self.caps()[shape.cap];
        body[name] = json!(max_tokens + room);
        if shape.temperature {
            // Rounded: an f32's 0.2 would be sent as 0.20000000298.
            body["temperature"] = json!((f64::from(temperature) * 100.0).round() / 100.0);
        }
        if let Some((name, value)) = self.little_thinking().filter(|_| shape.effort) {
            body[name] = value;
        }
        body
    }

    fn once(
        &self,
        body: &Value,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<End, Error> {
        let (path, read): (_, fn(&Value) -> Event) = match self.endpoint.api() {
            Api::Openai => ("/chat/completions", openai_event),
            Api::Anthropic => ("/messages", anthropic_event),
        };
        let mut finish: Option<End> = None;
        let mut think = ThinkFilter::default();
        let mut shown = false;
        let mut plain = String::new();
        self.endpoint
            .post_lines(path, body, self.limits(), stop, &mut |line| {
                let Some(data) = line.strip_prefix("data:") else {
                    let field = ["event:", "id:", "retry:", ":"];
                    if finish.is_none() && !field.iter().any(|f| line.starts_with(f)) {
                        if plain.len() + line.len() > PLAIN_BYTES {
                            return Err(self.error(Kind::BadReply, "sent too much"));
                        }
                        plain.push_str(line);
                        plain.push('\n');
                    }
                    return Ok(true);
                };
                let data = data.trim();
                if data == "[DONE]" {
                    finish = finish.take().or(Some(End::Done));
                    return Ok(false);
                }
                let Ok(value) = serde_json::from_str::<Value>(data) else {
                    return Err(self.error(Kind::BadReply, "sent a reply Tellwright can't read"));
                };
                let event = read(&value);
                if let Some(e) = self.failure(&value, &event) {
                    return Err(e);
                }
                if let Some(t) = &event.text {
                    let visible = think.push(t);
                    if !visible.is_empty() {
                        shown = true;
                        token(&visible);
                    }
                }
                if let Some(end) = event.finish {
                    finish = Some(end);
                }
                Ok(!event.last)
            })?;
        // A server that doesn't stream answers with one JSON body.
        if finish.is_none() && !plain.trim().is_empty() {
            let value = serde_json::from_str(&plain).unwrap_or(Value::Null);
            let whole = whole_reply(&value);
            if let Some(e) = self.failure(&value, &whole) {
                return Err(e);
            }
            if let Some(t) = &whole.text {
                let visible = think.push(t);
                shown |= !visible.is_empty();
                token(&visible);
                finish = Some(whole.finish.unwrap_or(End::Done));
            }
        }
        // Whole only when the server says so: a stream that just stops is never a finished reply.
        let end = finish.ok_or_else(|| self.error(Kind::BadReply, "stopped before the end"))?;
        let rest = think
            .finish()
            .map_err(|_| self.error(Kind::BadReply, "sent only its thinking"))?;
        if !rest.is_empty() {
            shown = true;
            token(&rest);
        }
        if end == End::Truncated && !shown {
            return Err(self.error(Kind::BadReply, "used its whole reply on thinking"));
        }
        Ok(end)
    }

    /// The error an event carries: the server's own, or a refusal to answer.
    fn failure(&self, value: &Value, event: &Event) -> Option<Error> {
        if event.refused {
            return Some(self.error(Kind::Refused, "declined to answer this"));
        }
        let error = value.get("error").filter(|e| !e.is_null())?;
        let e = classify(400, error.to_string().as_bytes(), self.endpoint.who());
        Some(match e.kind {
            Kind::Unsupported => self.error(Kind::BadReply, "stopped with an error"),
            // No status came with it, so none is told.
            kind => self.error(kind, "stopped with an error"),
        })
    }

    fn error(&self, kind: Kind, what: &str) -> Error {
        Error::new(kind, format!("{} {what}", self.endpoint.who()))
    }

    fn limits(&self) -> Limits {
        // The user's own server may load its model before it answers.
        let (first, idle) = match self.endpoint.place() {
            Place::Internet => (90, 60),
            _ => (180, 120),
        };
        Limits {
            first: Duration::from_secs(first),
            idle: Duration::from_secs(idle),
            max_bytes: 16 * 1024 * 1024,
        }
    }
}

impl Transport for TextModel {
    fn stream_capped(
        &self,
        prompt: &Prompt,
        temperature: f32,
        max_tokens: u32,
        token: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> anyhow::Result<End> {
        match self.stream(prompt, temperature, max_tokens, token, stop) {
            Err(e) if e.kind == Kind::Stopped => Ok(End::Stopped),
            other => Ok(other?),
        }
    }

    /// Nothing is sent before the user's text is: a prefill is the built-in server's.
    fn prefill(&self, _prefix: &str, _stop: &dyn Fn() -> bool) -> anyhow::Result<()> {
        Ok(())
    }
}

/// What one event of a stream (or a whole reply) says.
#[derive(Default)]
struct Event {
    text: Option<String>,
    finish: Option<End>,
    refused: bool,
    last: bool,
}

/// A message's text: a string, or a list of parts of which only the text ones count.
fn text_of(content: &Value) -> Option<String> {
    let parts = match content {
        Value::String(s) => return Some(s.clone()),
        Value::Array(parts) => parts,
        _ => return None,
    };
    let text = parts.iter().filter(|p| p["type"] == "text");
    Some(text.filter_map(|p| p["text"].as_str()).collect())
}

fn openai_end(choice: &Value) -> (Option<End>, bool) {
    match choice["finish_reason"].as_str() {
        Some("length" | "model_length") => (Some(End::Truncated), false),
        Some("content_filter") => (None, true),
        // The service stopped, not the model: never a finished reply.
        Some("error" | "insufficient_system_resource" | "aborted") | None => (None, false),
        Some(_) => (Some(End::Done), false),
    }
}

fn openai_event(value: &Value) -> Event {
    let choice = &value["choices"][0];
    let (finish, filtered) = openai_end(choice);
    let said_no = choice["delta"]["refusal"].as_str();
    Event {
        text: text_of(&choice["delta"]["content"]),
        finish,
        refused: filtered || said_no.is_some_and(|r| !r.is_empty()),
        last: false,
    }
}

fn anthropic_end(reason: &Value) -> (Option<End>, bool) {
    match reason.as_str() {
        Some("max_tokens" | "model_context_window_exceeded") => (Some(End::Truncated), false),
        Some("refusal") => (None, true),
        Some(_) => (Some(End::Done), false),
        None => (None, false),
    }
}

fn anthropic_event(value: &Value) -> Event {
    let (finish, refused) = anthropic_end(&value["delta"]["stop_reason"]);
    let text = (value["delta"]["type"] == "text_delta").then(|| &value["delta"]["text"]);
    Event {
        text: text.and_then(Value::as_str).map(str::to_string),
        finish,
        refused,
        last: value["type"] == "message_stop",
    }
}

/// A reply sent whole, in either API's shape.
fn whole_reply(value: &Value) -> Event {
    let choice = &value["choices"][0];
    let (text, (finish, refused)) = if choice.is_object() {
        (text_of(&choice["message"]["content"]), openai_end(choice))
    } else {
        (
            text_of(&value["content"]),
            anthropic_end(&value["stop_reason"]),
        )
    };
    Event {
        text,
        finish,
        refused,
        last: true,
    }
}
