//! Servers the user picked instead of the built-in models: the user's own (Ollama, LM Studio,
//! llama.cpp, vLLM) or an online one with the user's key. `net` holds the network rules and the
//! shared HTTP client (text and speech); `text` puts a text model behind the app's job queue; `models`
//! lists what a server offers; `error` holds the contract's codes; `key` the hidden key.

mod error;
mod key;
mod models;
pub(crate) mod net;
mod text;

pub use error::{code_in, Error, Kind};
pub use key::ApiKey;
pub use models::{context_of, list_models, Model};
pub use net::{host_of, origin_of, place_of_url, Api, Endpoint, Limits, Place};
pub use text::TextModel;
