//! The one HTTP client for servers the user picked (text and speech). The rules live here, so no
//! caller can skip one:
//! - https only; plain http to this PC, or to a home-network address after the user's yes.
//! - No redirect is ever followed, so a key never reaches a second host.
//! - A plain-http name is resolved here and must give a loopback or home-network address.
//! - Replies are size-limited, and `stop` ends a request within about 50 ms, closing the connection.
//!
//! Calls block the calling thread; the request itself runs on this module's own runtime, so they
//! are safe from any thread. An async command still wants `spawn_blocking`.

use super::error::{classify, Error, Kind};
use super::key::ApiKey;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(10);
const STOP_POLL: Duration = Duration::from_millis(50);
/// How much of a refusal's body is read, to pick its kind.
const ERROR_BYTES: usize = 64 * 1024;
/// The longest line of a streamed reply.
const LINE_BYTES: usize = 1024 * 1024;

/// How the key is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// `Authorization: Bearer`.
    Openai,
    /// `x-api-key` with `anthropic-version`.
    Anthropic,
}

/// Where an address is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    ThisPc,
    HomeNetwork,
    Internet,
}

/// A checked address with its key. Its `Debug` hides the key.
#[derive(Debug, Clone)]
pub struct Endpoint {
    base: Url,
    place: Place,
    api: Api,
    key: Option<ApiKey>,
    who: String,
}

/// How long a request may take and how much it may bring back.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Until the reply starts (a local server may load its model first).
    pub first: Duration,
    /// Between two pieces of the reply.
    pub idle: Duration,
    pub max_bytes: usize,
}

impl Limits {
    pub fn within(time: Duration) -> Limits {
        Limits {
            first: time,
            idle: time,
            max_bytes: 16 * 1024 * 1024,
        }
    }
}

impl Endpoint {
    /// Checks `base_url` against the rules above. `allow_http` is the user's stored yes for this
    /// home-network address, never a value from the page. `who` is the name errors use ("OpenAI"); empty
    /// means the host.
    pub fn new(
        base_url: &str,
        allow_http: bool,
        api: Api,
        key: Option<ApiKey>,
        who: &str,
    ) -> Result<Endpoint, Error> {
        let (base, place) = check(base_url)?;
        if base.scheme() == "http" && place == Place::HomeNetwork && !allow_http {
            return Err(Error::new(
                Kind::NotConfirmed,
                "this home-network address isn't encrypted and hasn't been confirmed",
            ));
        }
        let who = match who.trim() {
            "" => base.host_str().unwrap_or_default().to_string(),
            name => name.to_string(),
        };
        Ok(Endpoint {
            base,
            place,
            api,
            key,
            who,
        })
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn api(&self) -> Api {
        self.api
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// The name errors use.
    pub fn who(&self) -> &str {
        &self.who
    }

    pub(crate) fn host(&self) -> &str {
        self.base.host_str().unwrap_or_default()
    }

    /// `scheme://host:port`: what a stored key is bound to.
    pub fn origin(&self) -> String {
        origin(&self.base)
    }

    /// Posts `body` to base + `path`; the whole reply. A refusal is an `Error` with its kind.
    pub fn post(
        &self,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
        limits: Limits,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, Error> {
        let mut whole = Vec::new();
        self.send(
            self.url(path),
            Some((content_type, body)),
            limits,
            stop,
            &mut |b| {
                whole.extend_from_slice(b);
                Ok(true)
            },
        )?;
        Ok(whole)
    }

    /// Gets base + `path`.
    pub fn get(
        &self,
        path: &str,
        limits: Limits,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, Error> {
        self.get_url(self.url(path), limits, stop)
    }

    /// Gets `path` at the server's root (Ollama's and LM Studio's own calls sit beside `/v1`).
    pub(crate) fn get_at_root(
        &self,
        path: &str,
        limits: Limits,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, Error> {
        self.get_url(format!("{}{path}", self.origin()), limits, stop)
    }

    fn get_url(
        &self,
        url: String,
        limits: Limits,
        stop: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, Error> {
        let mut whole = Vec::new();
        self.send(url, None, limits, stop, &mut |b| {
            whole.extend_from_slice(b);
            Ok(true)
        })?;
        Ok(whole)
    }

    /// Posts JSON and hands over the reply line by line (server-sent events). `on_line` returns
    /// false once it has what it needs; the connection then closes.
    pub(crate) fn post_lines(
        &self,
        path: &str,
        body: &serde_json::Value,
        limits: Limits,
        stop: &dyn Fn() -> bool,
        on_line: &mut dyn FnMut(&str) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let mut held: Vec<u8> = Vec::new();
        let mut more = true;
        let sent = Some(("application/json", body.to_string().into_bytes()));
        self.send(self.url(path), sent, limits, stop, &mut |b| {
            held.extend_from_slice(b);
            let mut at = 0;
            while let Some(n) = held[at..].iter().position(|c| *c == b'\n') {
                let line = String::from_utf8_lossy(&held[at..at + n]);
                at += n + 1;
                if !on_line(line.trim_end_matches('\r'))? {
                    more = false;
                    return Ok(false);
                }
            }
            held.drain(..at);
            if held.len() > LINE_BYTES {
                return Err(Error::new(
                    Kind::BadReply,
                    format!("{} sent too long a line", self.who),
                ));
            }
            Ok(true)
        })?;
        if more && !held.is_empty() {
            on_line(String::from_utf8_lossy(&held).trim_end_matches('\r'))?;
        }
        Ok(())
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base.as_str().trim_end_matches('/'))
    }

    fn headers(&self) -> Result<HeaderMap, Error> {
        let mut headers = HeaderMap::new();
        if self.api == Api::Anthropic {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        }
        if let Some(key) = &self.key {
            let (name, text) = match self.api {
                Api::Openai => (AUTHORIZATION, format!("Bearer {}", key.expose())),
                Api::Anthropic => (
                    reqwest::header::HeaderName::from_static("x-api-key"),
                    key.expose().to_string(),
                ),
            };
            let mut value = HeaderValue::from_str(&text)
                .map_err(|_| Error::new(Kind::BadKey, "the key has a character it can't have"))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Ok(headers)
    }

    fn send(
        &self,
        url: String,
        body: Option<(&str, Vec<u8>)>,
        limits: Limits,
        stop: &dyn Fn() -> bool,
        on_bytes: &mut dyn FnMut(&[u8]) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        if stop() {
            return Err(Error::stopped());
        }
        let client = client(self.place == Place::Internet)?;
        let mut request = match body {
            Some((kind, bytes)) => client.post(url).header(CONTENT_TYPE, kind).body(bytes),
            None => client.get(url),
        };
        request = request.headers(self.headers()?);
        let (tx, rx) = crossbeam_channel::unbounded();
        let who = self.who.clone();
        let task = runtime()?.spawn(async move {
            let ended = exchange(request, limits, &who, &tx).await;
            let _ = tx.send(Piece::End(ended));
        });
        // Dropping the request closes its connection, on every way out of here.
        let _abort = AbortOnDrop(task);
        read(&rx, stop, on_bytes)
    }
}

pub(crate) struct AbortOnDrop(pub(crate) tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Piece {
    Bytes(Vec<u8>),
    End(Result<(), Error>),
}

fn read(
    rx: &Receiver<Piece>,
    stop: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(&[u8]) -> Result<bool, Error>,
) -> Result<(), Error> {
    loop {
        if stop() {
            return Err(Error::stopped());
        }
        match rx.recv_timeout(STOP_POLL) {
            Ok(Piece::Bytes(b)) => {
                if !on_bytes(&b)? {
                    return Ok(());
                }
            }
            Ok(Piece::End(ended)) => return ended,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::new(Kind::Unreachable, "the request ended early"))
            }
        }
    }
}

async fn exchange(
    request: reqwest::RequestBuilder,
    limits: Limits,
    who: &str,
    tx: &Sender<Piece>,
) -> Result<(), Error> {
    let late = || Error::new(Kind::Timeout, format!("{who} took too long to answer"));
    // reqwest's own error text holds the address and the cause; only its kind is kept.
    let broke = |e: reqwest::Error| match (e.is_timeout(), e.is_connect()) {
        (true, _) => late(),
        (_, true) => Error::new(Kind::Unreachable, format!("{who} can't be reached")),
        _ => Error::new(Kind::Unreachable, format!("the connection to {who} broke")),
    };
    let mut reply = tokio::time::timeout(limits.first, request.send())
        .await
        .map_err(|_| late())?
        .map_err(broke)?;
    let status = reply.status();
    let refused = !status.is_success();
    let wait = reply.headers().get(RETRY_AFTER);
    let retry_after = wait.and_then(|v| v.to_str().ok()?.trim().parse().ok());
    let mut total = 0usize;
    let mut refusal = Vec::new();
    loop {
        let piece = tokio::time::timeout(limits.idle, reply.chunk()).await;
        let bytes = match piece {
            Ok(Ok(Some(b))) => b,
            Ok(Ok(None)) => break,
            // A refusal whose body breaks off is still that refusal.
            _ if refused => break,
            Err(_) => return Err(late()),
            Ok(Err(e)) => return Err(broke(e)),
        };
        total += bytes.len();
        if refused {
            refusal.extend_from_slice(&bytes);
            if total >= ERROR_BYTES {
                refusal.truncate(ERROR_BYTES);
                break;
            }
            continue;
        }
        if total > limits.max_bytes {
            return Err(Error::new(Kind::BadReply, format!("{who} sent too much")));
        }
        let _ = tx.send(Piece::Bytes(bytes.to_vec()));
    }
    if refused {
        return Err(Error {
            retry_after,
            ..classify(status.as_u16(), &refusal, who)
        });
    }
    Ok(())
}

pub(crate) fn runtime() -> Result<&'static tokio::runtime::Runtime, Error> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("whisper-ai-net")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
        .ok_or_else(|| Error::new(Kind::Unreachable, "the network client didn't start"))
}

/// `internet`: through the PC's proxy, if it has one. Otherwise straight, and only to this PC or
/// the home network, whatever a name resolves to.
fn client(internet: bool) -> Result<&'static reqwest::Client, Error> {
    static PROXIED: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    static DIRECT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let cell = if internet { &PROXIED } else { &DIRECT };
    cell.get_or_init(|| {
        let mut b = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .user_agent("Whisper")
            .connect_timeout(CONNECT)
            // Short, so no connection that died in the PC's sleep is reused.
            .pool_idle_timeout(Duration::from_secs(30))
            .tcp_keepalive(Duration::from_secs(15));
        if !internet {
            b = b.no_proxy().dns_resolver(std::sync::Arc::new(NearbyOnly));
        }
        b.build().ok()
    })
    .as_ref()
    .ok_or_else(|| Error::new(Kind::Unreachable, "the network client didn't start"))
}

/// Resolves names to loopback and home-network addresses only; `localhost` is always this PC.
struct NearbyOnly;

impl reqwest::dns::Resolve for NearbyOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_ascii_lowercase();
        Box::pin(async move {
            let found: Vec<SocketAddr> = if host == "localhost" {
                vec![
                    (Ipv4Addr::LOCALHOST, 0).into(),
                    (Ipv6Addr::LOCALHOST, 0).into(),
                ]
            } else {
                tokio::net::lookup_host((host.as_str(), 0))
                    .await?
                    .filter(|a| place_of(a.ip()) != Place::Internet)
                    .collect()
            };
            if found.is_empty() {
                return Err("not an address on this network".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn bad_address(why: &str) -> Error {
    Error::new(Kind::BadAddress, why)
}

fn insecure(why: &str) -> Error {
    Error::new(Kind::InsecureAddress, why)
}

fn origin(url: &Url) -> String {
    format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.port_or_known_default().unwrap_or_default()
    )
}

/// An address's origin (`scheme://host:port`), once it passes the rules that need no consent.
pub fn origin_of(base_url: &str) -> Result<String, Error> {
    Ok(origin(&check(base_url)?.0))
}

/// Where an address is, once it passes the rules that need no consent.
pub fn place_of_url(base_url: &str) -> Result<Place, Error> {
    Ok(check(base_url)?.1)
}

/// The host of an address, for "runs on".
pub fn host_of(base_url: &str) -> Option<String> {
    check(base_url).ok()?.0.host_str().map(str::to_string)
}

/// The address and where it is. Never quotes the address in an error: it may hold a secret.
fn check(base_url: &str) -> Result<(Url, Place), Error> {
    let url =
        Url::parse(base_url.trim()).map_err(|_| bad_address("the address isn't a web address"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad_address("the address holds a user name or password"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(bad_address("the address can't have a ? or # part"));
    }
    let place = place(&url)?;
    match (url.scheme(), place) {
        ("https", _) | ("http", Place::ThisPc | Place::HomeNetwork) => Ok((url, place)),
        ("http", Place::Internet) => Err(insecure("the address must start with https")),
        _ => Err(bad_address("the address must start with https")),
    }
}

fn place(url: &Url) -> Result<Place, Error> {
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| bad_address("the address has no host"))?
        .to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return Ok(place_of(ip));
    }
    if host == "localhost" {
        return Ok(Place::ThisPc);
    }
    // Names only a home network gives out. `NearbyOnly` checks what they resolve to.
    let home = !host.contains('.')
        || [".local", ".lan", ".home.arpa"]
            .iter()
            .any(|end| host.ends_with(end));
    Ok(match home && url.scheme() == "http" {
        true => Place::HomeNetwork,
        false => Place::Internet,
    })
}

/// This PC is exactly 127.0.0.1 or ::1 (contract K7): any other loopback form is refused as plain http.
fn place_of(ip: IpAddr) -> Place {
    let (this_pc, home) = match ip {
        IpAddr::V4(v4) => (v4 == Ipv4Addr::LOCALHOST, v4.is_private()),
        IpAddr::V6(v6) => (
            v6 == Ipv6Addr::LOCALHOST,
            v6.segments()[0] & 0xfe00 == 0xfc00,
        ),
    };
    match (this_pc, home) {
        (true, _) => Place::ThisPc,
        (_, true) => Place::HomeNetwork,
        _ => Place::Internet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_an_address_is() {
        for (url, want) in [
            ("http://localhost:11434/v1", Place::ThisPc),
            ("http://LOCALHOST:1234/v1", Place::ThisPc),
            ("http://127.0.0.1:8080/v1", Place::ThisPc),
            ("http://[::1]:8080/v1", Place::ThisPc),
            ("http://192.168.1.5:11434/v1", Place::HomeNetwork),
            ("http://10.0.0.2/v1", Place::HomeNetwork),
            ("http://172.31.0.1/v1", Place::HomeNetwork),
            ("http://[fd00::1]/v1", Place::HomeNetwork),
            ("http://nas:11434/v1", Place::HomeNetwork),
            ("http://nas.local/v1", Place::HomeNetwork),
            ("https://api.openai.com/v1", Place::Internet),
        ] {
            assert_eq!(place_of_url(url).unwrap(), want, "{url}");
        }
    }

    #[test]
    fn plain_http_to_the_internet_is_refused() {
        for url in [
            "http://api.openai.com/v1",
            "http://8.8.8.8/v1",
            "http://172.32.0.1/v1",
            "http://169.254.169.254/v1",
            "http://0.0.0.0:11434/v1",
            "http://127.9.9.9/v1",
            "http://[::ffff:127.0.0.1]/v1",
            "http://localhost.example.com/v1",
            "http://localhost.:80/v1",
        ] {
            let e = place_of_url(url).unwrap_err();
            assert_eq!(e.kind, Kind::InsecureAddress, "{url}");
        }
        for url in ["ftp://127.0.0.1/v1", "file:///c:/x", "not a url", ""] {
            let e = place_of_url(url).unwrap_err();
            assert_eq!(e.kind, Kind::BadAddress, "{url}");
        }
    }

    #[test]
    fn an_address_with_a_secret_in_it_is_refused_and_never_quoted() {
        for url in [
            "https://user:SECRET@api.example.com/v1",
            "https://SECRET@api.example.com/v1",
            "https://api.example.com/v1?key=SECRET",
            "https://api.example.com/v1#SECRET",
            "SECRET not a url",
        ] {
            let e = place_of_url(url).unwrap_err();
            assert_eq!(e.kind, Kind::BadAddress);
            assert!(!format!("{e} {e:?}").contains("SECRET"), "{e}");
        }
    }

    #[test]
    fn a_home_network_address_needs_the_users_yes() {
        let at = |yes| Endpoint::new("http://192.168.1.5:11434/v1", yes, Api::Openai, None, "");
        assert_eq!(at(false).unwrap_err().kind, Kind::NotConfirmed);
        assert_eq!(at(true).unwrap().origin(), "http://192.168.1.5:11434");
        // The yes covers the home network only.
        let e = Endpoint::new("http://example.com/v1", true, Api::Openai, None, "").unwrap_err();
        assert_eq!(e.kind, Kind::InsecureAddress);
    }

    #[test]
    fn an_origin_names_scheme_host_and_port() {
        let origin = |u| origin_of(u).unwrap();
        assert_eq!(
            origin("https://API.openai.com/v1/"),
            "https://api.openai.com:443"
        );
        assert_ne!(origin("https://nas.lan/v1"), origin("http://nas.lan/v1"));
        assert_ne!(
            origin("http://localhost:1/v1"),
            origin("http://localhost:2/v1")
        );
    }

    #[test]
    fn a_key_never_shows() {
        let key = ApiKey::new("  sk-SECRET\r\n").unwrap();
        assert_eq!(key.expose(), "sk-SECRET");
        let e = Endpoint::new(
            "https://x.example/v1",
            false,
            Api::Openai,
            Some(key.clone()),
            "",
        );
        for text in [format!("{key} {key:?}"), format!("{e:?}")] {
            assert!(!text.contains("SECRET"), "{text}");
        }
        for bad in ["", "  ", "a b", "a\nb", "ключ"] {
            assert!(ApiKey::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn each_refusal_has_its_kind() {
        for (status, body, want) in [
            (
                401,
                r#"{"error":{"message":"Incorrect API key provided: sk-SECRET"}}"#,
                Kind::BadKey,
            ),
            (403, "", Kind::BadKey),
            (
                404,
                r#"{"error":{"message":"model \"x\" not found, try pulling it first"}}"#,
                Kind::ModelNotFound,
            ),
            (
                404,
                r#"{"error":{"type":"not_found_error","message":"model: x"}}"#,
                Kind::ModelNotFound,
            ),
            (404, "<html>", Kind::Unsupported),
            (
                400,
                r#"{"error":{"code":"context_length_exceeded"}}"#,
                Kind::TooLong,
            ),
            (
                400,
                r#"{"error":{"message":"prompt is too long: 9 tokens > 8 maximum"}}"#,
                Kind::TooLong,
            ),
            (413, "", Kind::TooLong),
            (
                429,
                r#"{"error":{"code":"insufficient_quota"}}"#,
                Kind::OutOfQuota,
            ),
            (429, "", Kind::RateLimited),
            (529, "", Kind::RateLimited),
            (
                400,
                r#"{"error":{"message":"Your credit balance is too low"}}"#,
                Kind::OutOfQuota,
            ),
            (402, "", Kind::OutOfQuota),
            (500, "", Kind::Unreachable),
            (504, "", Kind::Timeout),
            (302, "", Kind::BadReply),
            (422, "", Kind::Unsupported),
        ] {
            let e = classify(status, body.as_bytes(), "Stub");
            assert_eq!(e.kind, want, "{status} {body}");
            assert!(!format!("{e} {e:?}").contains("SECRET"));
        }
    }

    #[test]
    fn a_code_survives_the_way_up() {
        let e = Error::new(Kind::BadKey, "OpenAI didn't accept the key (401)");
        let up = format!("the text model failed: {:#}", anyhow::Error::from(e));
        assert_eq!(super::super::code_in(&up), Some("bad_key"));
        assert_eq!(super::super::code_in("llama-server stopped"), None);
    }
}
