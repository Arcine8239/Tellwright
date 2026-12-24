//! What went wrong with a provider, in the contract's codes (`AiErrorCode`). The text is always
//! ours: a server's own words are read only to pick the kind, then dropped, because a server can
//! echo the key or the user's text.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    NoKey,
    BadKey,
    /// Not a web address, or one holding a user name, password, `?` or `#`.
    BadAddress,
    /// Plain http to a server that isn't this PC or the home network.
    InsecureAddress,
    /// An address the user hasn't said yes to for this feature.
    NotConfirmed,
    /// Windows' credential store failed.
    KeyStore,
    Unreachable,
    Timeout,
    RateLimited,
    /// The account has no credit or quota left (contract code: `rate_limited`).
    OutOfQuota,
    ModelNotFound,
    /// The request is longer than the model reads (contract code: `unsupported`).
    TooLong,
    /// The model declined to answer (contract code: `bad_reply`).
    Refused,
    Unsupported,
    BadReply,
    /// The caller's `stop` ended it. Not an error to show.
    Stopped,
}

impl Kind {
    /// The contract's code (`AiErrorCode`, snake_case).
    pub fn code(self) -> &'static str {
        match self {
            Kind::NoKey => "no_key",
            Kind::BadKey => "bad_key",
            Kind::BadAddress => "bad_address",
            Kind::InsecureAddress => "insecure_address",
            Kind::NotConfirmed => "not_confirmed",
            Kind::KeyStore => "key_store",
            Kind::Unreachable => "unreachable",
            Kind::Timeout => "timeout",
            Kind::RateLimited | Kind::OutOfQuota => "rate_limited",
            Kind::ModelNotFound => "model_not_found",
            Kind::TooLong | Kind::Unsupported => "unsupported",
            Kind::Refused | Kind::BadReply | Kind::Stopped => "bad_reply",
        }
    }
}

/// A provider's failure. `detail` is safe to show and log: fixed words, a host name, a status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub detail: String,
    /// `Retry-After`, in seconds, when the server gave one.
    pub retry_after: Option<u32>,
    /// The optional request field a 400 or 422 complained about, if it is one Whisper sends.
    pub(crate) field: Option<&'static str>,
}

/// Request fields some models refuse. The first one a refusal names is taken out and the request
/// sent again (`text`).
const FIELDS: [&str; 7] = [
    "max_completion_tokens",
    "max_tokens",
    "temperature",
    "reasoning_effort",
    "output_config",
    "effort",
    "thinking",
];

impl Error {
    pub fn new(kind: Kind, detail: impl Into<String>) -> Error {
        Error {
            kind,
            detail: detail.into(),
            retry_after: None,
            field: None,
        }
    }

    pub fn stopped() -> Error {
        Error::new(Kind::Stopped, "stopped")
    }
}

impl fmt::Display for Error {
    /// Ends with the contract's code (`[ai:bad_key]`), which `code_in` finds again after the text
    /// has passed through `Outcome::Failed` and an `anyhow` chain.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [ai:{}]", self.detail, self.kind.code())
    }
}

impl std::error::Error for Error {}

/// The contract code in a failed job's text, when a provider (not the built-in model) failed.
pub fn code_in(text: &str) -> Option<&str> {
    let rest = &text[text.rfind("[ai:")? + 4..];
    rest.split_once(']').map(|(code, _)| code)
}

/// The kind of a refused request, from its status and the start of its body.
pub(crate) fn classify(status: u16, body: &[u8], who: &str) -> Error {
    let body = String::from_utf8_lossy(body).to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| body.contains(w));
    let quota = says(&[
        "insufficient_quota",
        "credit balance",
        "billing_error",
        "insufficient balance",
        "usage limits",
        "spend limit",
        "spend_limit",
    ]);
    let long = says(&[
        "context_length_exceeded",
        "context length",
        "context size",
        "prompt is too long",
        "too many tokens",
        "request_too_large",
    ]);
    let no_model = says(&[
        "model_not_found",
        "model_decommissioned",
        "does not exist",
        "not_found_error",
        "invalid model",
        "is not a valid model",
    ]) || (body.contains("model") && body.contains("not found"));
    let (kind, why) = match status {
        300..=399 => (
            Kind::BadReply,
            "sent the request on to another address, which Tellwright doesn't follow",
        ),
        _ if says(&["timeout_error"]) => (Kind::Timeout, "took too long"),
        _ if says(&["overloaded_error"]) => (Kind::RateLimited, "is busy or its limit was reached"),
        _ if quota => (Kind::OutOfQuota, "says this account has no credit left"),
        401 | 403 => (Kind::BadKey, "didn't accept the key"),
        402 => (Kind::OutOfQuota, "says this account has no credit left"),
        408 | 504 => (Kind::Timeout, "took too long"),
        413 => (Kind::TooLong, "says the request is too long"),
        429 | 529 => (Kind::RateLimited, "is busy or its limit was reached"),
        500..=599 => (Kind::Unreachable, "is having trouble"),
        _ if long => (Kind::TooLong, "says the text is too long for this model"),
        _ if no_model => (Kind::ModelNotFound, "doesn't have this model"),
        404 | 405 => (Kind::Unsupported, "has nothing at this address"),
        _ => (Kind::Unsupported, "didn't accept the request"),
    };
    let mut error = Error::new(kind, format!("{who} {why} ({status})"));
    if matches!(status, 400 | 422) {
        let named = FIELDS.iter().filter_map(|f| Some((body.find(f)?, *f)));
        error.field = named.min_by_key(|(at, _)| *at).map(|(_, f)| f);
    }
    error
}
