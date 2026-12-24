//! Whisper's AI layer. Depends on nothing in `whisper-core`; the core depends on this crate.

pub mod clock;
pub mod learn;
pub mod llm;
pub mod meeting;
pub mod models;
pub mod providers;
pub mod rewrite;
pub mod speech;
pub mod store;
pub mod tokens;
pub mod words;

// The speech engine links sherpa-onnx (models::load_sherpa loads its DLLs).
#[cfg(feature = "sherpa")]
use sherpa_onnx as _;
