//! The models a server offers, and how much text one reads at once.

use super::error::{Error, Kind};
use super::net::{Api, Endpoint, Limits, Place};
use serde_json::Value;
use std::time::Duration;

const LIST: Duration = Duration::from_secs(15);
const ASK: Duration = Duration::from_secs(3);
const MOST: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub context_tokens: Option<u32>,
}

/// The server's model list, in its order.
pub fn list_models(endpoint: &Endpoint, stop: &dyn Fn() -> bool) -> Result<Vec<Model>, Error> {
    let path = match endpoint.api() {
        Api::Openai => "/models",
        Api::Anthropic => "/models?limit=1000",
    };
    let bytes = endpoint.get(path, Limits::within(LIST), stop)?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let rows = value["data"]
        .as_array()
        .or_else(|| value["models"].as_array())
        .or_else(|| value.as_array())
        .ok_or_else(|| {
            let who = endpoint.who();
            Error::new(Kind::BadReply, format!("{who} sent no list of models"))
        })?;
    Ok(rows.iter().take(MOST).filter_map(model).collect())
}

fn model(row: &Value) -> Option<Model> {
    let id = [row, &row["id"], &row["name"]]
        .into_iter()
        .find_map(Value::as_str)?;
    // Gemini lists "models/<id>"; the id alone is what its other calls show.
    let id = id.strip_prefix("models/").unwrap_or(id).trim();
    let ok = !id.is_empty() && id.len() <= 300 && !id.chars().any(char::is_control);
    ok.then(|| Model {
        id: id.to_string(),
        context_tokens: context(row),
    })
}

/// The context size under the name each service gives it: OpenRouter, Groq, Mistral, vLLM, Anthropic.
fn context(row: &Value) -> Option<u32> {
    [
        "context_length",
        "context_window",
        "max_context_length",
        "max_model_len",
        "max_input_tokens",
    ]
    .iter()
    .find_map(|k| tokens(&row[*k]))
}

fn tokens(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?).ok().filter(|n| *n > 0)
}

/// How much `model` reads at once, if the server says. The user's own servers are asked what they
/// run with (llama.cpp, Ollama, LM Studio): it can be far less than the model could read, and they
/// cut a longer prompt without a word.
pub fn context_of(endpoint: &Endpoint, model: &str, stop: &dyn Fn() -> bool) -> Option<u32> {
    if endpoint.place() != Place::Internet {
        if let Some(n) = running_context(endpoint, model, stop) {
            return Some(n);
        }
    }
    let listed = list_models(endpoint, stop).ok()?;
    listed.iter().find(|m| m.id == model)?.context_tokens
}

fn running_context(endpoint: &Endpoint, model: &str, stop: &dyn Fn() -> bool) -> Option<u32> {
    let ask = |path: &str| -> Option<Value> {
        let bytes = endpoint.get_at_root(path, Limits::within(ASK), stop).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    let named = |rows: &Value, field: &str| -> Option<u32> {
        let same = |r: &&Value| {
            ["id", "name", "model"].iter().any(|k| {
                let id = r[*k].as_str().unwrap_or_default();
                id == model || id.strip_suffix(":latest") == Some(model)
            })
        };
        tokens(&rows.as_array()?.iter().find(same)?[field])
    };
    ask("/props")
        .and_then(|v| tokens(&v["default_generation_settings"]["n_ctx"]))
        .or_else(|| ask("/api/ps").and_then(|v| named(&v["models"], "context_length")))
        .or_else(|| ask("/api/v0/models").and_then(|v| named(&v["data"], "loaded_context_length")))
}
