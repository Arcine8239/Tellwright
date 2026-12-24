//! An API key in memory. It can't be printed, logged or serialized; `expose` is the one way out.

use std::fmt;

#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// A key as typed: trimmed. `None` when empty, or when it holds anything a header can't carry
    /// (a pasted line break, another alphabet), so it never reaches an error text.
    pub fn new(typed: &str) -> Option<ApiKey> {
        let key = typed.trim();
        let ok = !key.is_empty() && key.len() <= 2048 && key.bytes().all(|b| b.is_ascii_graphic());
        ok.then(|| ApiKey(key.to_string()))
    }

    /// The key itself: only for a request header, the credential store or the agent's own process.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(hidden)")
    }
}

impl fmt::Display for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(hidden)")
    }
}
