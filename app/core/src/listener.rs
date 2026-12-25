//! The local endpoint the meeting extension posts reader events to: a small HTTP/1.1 server on its
//! own thread, bound to 127.0.0.1, with a per-install token. Wire format: `app/ui/ext-meet/README.md`.
//!
//! - Only the extension may call it: a request carrying an `Origin` that isn't `chrome-extension://`
//!   gets 403, preflights included (planner decision #6). The extension's service worker sends
//!   `Origin: chrome-extension://<id>`; a request with no `Origin` (a local tool) still needs the token.
//! - `POST /events` with `X-Whisper-Token`: 204 when accepted (unknown kinds too, ignored), 401 for a
//!   missing or wrong token, 400 for a body that isn't a reader event.
//! - `OPTIONS /events`: CORS preflight, and Chrome's Private Network Access preflight
//!   (`Access-Control-Request-Private-Network` gets `Access-Control-Allow-Private-Network: true`).
//! - Hardened against local abuse (Verification B, M1 and t7-8 L-a): headers over 8 KiB get 431, a
//!   declared body over 64 KiB gets 413 before anything is read, chunked bodies get 411, `Expect` gets
//!   417, and a header line with a stray CR or LF gets 400. The headers must arrive within 0.5 s and
//!   the body within 2 s after them; every read waits only for the time left. Up to 4 connections are
//!   served at once (a fifth gets 503 at once), so idle connections can't starve the extension.
//!   Never more than 64 KiB of body is buffered per connection.

use crate::ipc::meeting::{ExtensionState, Pairing, ReaderEvent, ReaderKind};
use crate::meeting::readers::ReaderWatch;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::Manager;

/// The Meet listener, managed from startup by `crate::manage_feature_state`. It runs only while the
/// user has the extension paired (d237): until then no port is open.
#[derive(Default)]
pub struct ListenerState(Mutex<Option<Relay>>);

impl ListenerState {
    fn slot(&self) -> MutexGuard<'_, Option<Relay>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens or closes the port as the saved choice says, and tells which it is. `pairing` reads
    /// that choice with the port held, so an unpair can't land between the two (vb-listener-L2).
    /// Already listening, it keeps the port it has: the port and token are made once per install.
    /// A port that can't be opened is `NotListening`, and the next call tries again (M1).
    pub fn sync(
        &self,
        pairing: impl FnOnce() -> anyhow::Result<Option<Pairing>>,
        sink: impl Fn(ReaderEvent) + Send + 'static,
    ) -> anyhow::Result<ExtensionState> {
        let mut slot = self.slot();
        let Some(p) = pairing()? else {
            *slot = None;
            return Ok(ExtensionState::Off);
        };
        if slot.is_none() {
            match Relay::start(p.port, &p.token, sink) {
                Ok(relay) => *slot = Some(relay),
                Err(e) => {
                    log::warn!("the meeting extension isn't listening: {e:#}");
                    return Ok(ExtensionState::NotListening);
                }
            }
        }
        Ok(ExtensionState::Listening)
    }

    /// Opens the port, then `keep` saves the choice. When saving fails, the port opened here closes
    /// again (vb-listener-L1).
    pub fn pair(
        &self,
        pairing: &Pairing,
        sink: impl Fn(ReaderEvent) + Send + 'static,
        keep: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut slot = self.slot();
        let opened = slot.is_none();
        if opened {
            *slot = Some(Relay::start(pairing.port, &pairing.token, sink)?);
        }
        let kept = keep();
        if kept.is_err() && opened {
            *slot = None;
        }
        kept
    }

    /// The port it listens on, if it does.
    pub fn port(&self) -> Option<u16> {
        self.slot().as_ref().map(|r| r.0.port())
    }
}

/// A running listener whose events a thread of its own hands on. Dropping it closes the port, and
/// the thread ends once the last connection has let go.
struct Relay(Listener);

impl Relay {
    fn start(
        port: u16,
        token: &str,
        sink: impl Fn(ReaderEvent) + Send + 'static,
    ) -> anyhow::Result<Relay> {
        let (listener, events) = Listener::start(port, token)?;
        std::thread::Builder::new()
            .name("meeting-readers".into())
            .spawn(move || relay(&events, &sink))?;
        Ok(Relay(listener))
    }
}

/// How often a tab that went quiet is looked for.
const QUIET_TICK: Duration = Duration::from_secs(5);

/// Hands every event to `sink`, with a `Status lost silent` for a tab whose heartbeat stopped.
fn relay(events: &Receiver<ReaderEvent>, sink: &dyn Fn(ReaderEvent)) {
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    };
    let mut watch = ReaderWatch::default();
    loop {
        match events.recv_timeout(QUIET_TICK) {
            Ok(e) => {
                watch.observe(&e, now());
                sink(e);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        for lost in watch.tick(now()) {
            sink(lost);
        }
    }
}

/// The saved pairing, unless this is a trial copy: it opens no port, so it can't take the installed
/// app's.
fn unless_trial(
    trial: bool,
    saved: impl FnOnce() -> anyhow::Result<Option<Pairing>>,
) -> anyhow::Result<Option<Pairing>> {
    if trial {
        Ok(None)
    } else {
        saved()
    }
}

/// Opens or closes the port as the user's pairing says: at startup, after an unpair, and when
/// meeting settings open.
pub fn sync(app: &tauri::AppHandle) -> anyhow::Result<ExtensionState> {
    let meetings = crate::meeting::service(app)?;
    app.state::<ListenerState>().sync(
        || unless_trial(crate::trial::is_trial(), || meetings.listener_pairing()),
        move |e| meetings.keep_reader_event(&e),
    )
}

/// The user pairs or unpairs the extension. Pairing is kept only once the port is open, so a port
/// that is taken is told and nothing is left half paired.
pub fn pair(app: &tauri::AppHandle, on: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        !(on && crate::trial::is_trial()),
        "The meeting extension is off in the trial."
    );
    let meetings = crate::meeting::service(app)?;
    if on {
        let pairing = meetings.pairing()?;
        app.state::<ListenerState>().pair(
            &pairing,
            move |e| meetings.keep_reader_event(&e),
            || meetings.set_extension_paired(true),
        )
    } else {
        meetings.set_extension_paired(false)?;
        sync(app).map(|_| ())
    }
}

const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;
/// The request line and headers must arrive within this.
const HEAD_TIMEOUT: Duration = Duration::from_millis(500);
/// The body must arrive within this after the headers.
const BODY_TIMEOUT: Duration = Duration::from_secs(2);
/// Connections served at once; more get 503 straight away.
const MAX_CONNS: usize = 4;
const ALLOWED_ORIGIN: &str = "chrome-extension://";

/// The running listener; dropping it stops the server.
pub struct Listener {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Connections being served (the tests wait on it instead of sleeping).
    #[cfg_attr(not(test), allow(dead_code))]
    active: Arc<AtomicUsize>,
}

impl Listener {
    /// Listens on `127.0.0.1:port` (port 0 picks a free one; see `port()`). The port defaults to
    /// 47821 (a setting).
    pub fn start(port: u16, token: &str) -> anyhow::Result<(Listener, Receiver<ReaderEvent>)> {
        Listener::start_with(port, token, HEAD_TIMEOUT)
    }

    /// `start` with another header deadline (a test holds its idle connections longer).
    fn start_with(
        port: u16,
        token: &str,
        head_timeout: Duration,
    ) -> anyhow::Result<(Listener, Receiver<ReaderEvent>)> {
        anyhow::ensure!(!token.is_empty(), "the listener needs a pairing token");
        let socket = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| anyhow::anyhow!("Couldn't listen on 127.0.0.1:{port}: {e}"))?;
        let addr = socket.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        let token = token.to_string();
        let flag = stop.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let serving = active.clone();
        let thread = std::thread::Builder::new()
            .name("meeting-listener".into())
            .spawn(move || {
                for conn in socket.incoming() {
                    if flag.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut stream = match conn {
                        Ok(stream) => stream,
                        Err(e) => {
                            // Out of handles or similar: back off rather than spin.
                            log::debug!("meeting listener: accept failed: {e}");
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                    };
                    if active.load(Ordering::SeqCst) >= MAX_CONNS {
                        // Busy: answer at once, without lingering, so accepting never stalls.
                        let _ = stream.set_write_timeout(Some(HEAD_TIMEOUT));
                        let _ = stream.write_all(
                            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    active.fetch_add(1, Ordering::SeqCst);
                    let (token, tx, slot) = (token.clone(), tx.clone(), active.clone());
                    let spawned = std::thread::Builder::new()
                        .name("meeting-listener-conn".into())
                        .spawn(move || {
                            serve(stream, &token, &tx, head_timeout);
                            slot.fetch_sub(1, Ordering::SeqCst);
                        });
                    if spawned.is_err() {
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            })?;
        Ok((
            Listener {
                addr,
                stop,
                thread: Some(thread),
                active: serving,
            },
            rx,
        ))
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// How many connections are being served right now.
    #[cfg(test)]
    fn busy(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the blocking accept so the thread sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One parsed request head.
struct Head {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

enum ReadError {
    TooLarge,
    Bad,
    Gone,
}

/// A read that timed out (or was interrupted) rather than failed: the caller's loop checks its own
/// deadline again, so a socket timeout firing a tick early never cuts a connection off early.
fn early_timeout(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::Interrupted
    )
}

/// Reads up to the end of the headers, never more than `MAX_HEAD` bytes; returns the head and any
/// body bytes that came with it.
fn read_head(stream: &mut TcpStream, deadline: Instant) -> Result<(Head, Vec<u8>), ReadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() >= MAX_HEAD {
            return Err(ReadError::TooLarge);
        }
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            return Err(ReadError::Gone);
        };
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            // A read timeout can fire up to a timer tick (about 15.6 ms on Windows) before the
            // deadline as `Instant` measures it: the loop checks the deadline again.
            Err(e) if early_timeout(&e) => continue,
            Ok(0) | Err(_) => return Err(ReadError::Gone),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    if end > MAX_HEAD {
        return Err(ReadError::TooLarge);
    }
    let text = std::str::from_utf8(&buf[..end]).map_err(|_| ReadError::Bad)?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next().ok_or(ReadError::Bad)?.split(' ');
    let (method, target) = (
        first.next().ok_or(ReadError::Bad)?,
        first.next().ok_or(ReadError::Bad)?,
    );
    let headers = lines
        .map(|l| {
            if l.contains(['\r', '\n']) {
                return None;
            }
            l.split_once(':')
                .filter(|(k, _)| !k.trim().is_empty())
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(ReadError::Bad)?;
    let path = target.split('?').next().unwrap_or("").to_string();
    Ok((
        Head {
            method: method.to_string(),
            path,
            headers,
        },
        buf[end + 4..].to_vec(),
    ))
}

fn reason(status: u16) -> &'static str {
    match status {
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        417 => "Expectation Failed",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn reply(stream: &mut TcpStream, status: u16, headers: &[(&str, &str)]) {
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: 0\r\nConnection: close\r\n",
        reason(status)
    );
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    if let Err(e) = stream.write_all(out.as_bytes()) {
        log::debug!("meeting listener: reply not sent: {e}");
    }
    linger(stream);
}

/// Closes politely: stop sending, then discard what the client is still sending, bounded to 256 KiB
/// and half a second, so an early reply (413, 401) isn't lost to a connection reset. Bounded, unlike
/// draining a declared Content-Length.
fn linger(stream: &mut TcpStream) {
    const MAX_DISCARD: usize = 256 * 1024;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let until = Instant::now() + Duration::from_millis(500);
    let mut sink = [0u8; 8192];
    let mut discarded = 0;
    while discarded < MAX_DISCARD && Instant::now() < until {
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(n) => discarded += n,
        }
    }
}

/// Constant-time comparison, so the token can't be guessed byte by byte from timings.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Serves one connection: one request, one reply, then close. Never reads more than the caps.
fn serve(mut stream: TcpStream, token: &str, tx: &Sender<ReaderEvent>, head_timeout: Duration) {
    let _ = stream.set_write_timeout(Some(BODY_TIMEOUT));
    let (head, mut body) = match read_head(&mut stream, Instant::now() + head_timeout) {
        Ok(h) => h,
        Err(ReadError::TooLarge) => return reply(&mut stream, 431, &[]),
        Err(ReadError::Bad) => return reply(&mut stream, 400, &[]),
        Err(ReadError::Gone) => return,
    };

    // Only the extension: any other origin is refused outright (planner decision #6).
    let origin = head.header("Origin").map(str::to_string);
    if origin
        .as_deref()
        .is_some_and(|o| !o.starts_with(ALLOWED_ORIGIN))
    {
        return reply(&mut stream, 403, &[]);
    }
    let cors: Vec<(&str, &str)> = match origin.as_deref() {
        Some(o) => vec![("Access-Control-Allow-Origin", o), ("Vary", "Origin")],
        None => vec![],
    };

    if head.path != "/events" {
        return reply(&mut stream, 404, &cors);
    }
    match head.method.as_str() {
        "OPTIONS" => {
            let mut extra = cors.clone();
            extra.push(("Access-Control-Allow-Methods", "POST, OPTIONS"));
            extra.push((
                "Access-Control-Allow-Headers",
                "Content-Type, X-Whisper-Token",
            ));
            extra.push(("Access-Control-Max-Age", "600"));
            if origin.is_some()
                && head
                    .header("Access-Control-Request-Private-Network")
                    .is_some()
            {
                extra.push(("Access-Control-Allow-Private-Network", "true"));
            }
            reply(&mut stream, 204, &extra)
        }
        "POST" => {
            if !head
                .header("X-Whisper-Token")
                .is_some_and(|t| same(t, token))
            {
                return reply(&mut stream, 401, &cors);
            }
            if head.header("Transfer-Encoding").is_some() {
                return reply(&mut stream, 411, &cors);
            }
            // The extension never asks to continue; refusing keeps a client from parking a body.
            if head.header("Expect").is_some() {
                return reply(&mut stream, 417, &cors);
            }
            let Some(length) = head
                .header("Content-Length")
                .and_then(|l| l.parse::<usize>().ok())
            else {
                return reply(&mut stream, 411, &cors);
            };
            if length > MAX_BODY {
                return reply(&mut stream, 413, &cors);
            }
            // Never more than the declared (and capped) length, within the body deadline.
            let deadline = Instant::now() + BODY_TIMEOUT;
            let mut chunk = [0u8; 4096];
            while body.len() < length {
                let Some(left) = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|d| !d.is_zero())
                else {
                    return reply(&mut stream, 408, &cors);
                };
                let _ = stream.set_read_timeout(Some(left));
                match stream.read(&mut chunk) {
                    // As for the header: an early timeout checks the deadline again.
                    Err(e) if early_timeout(&e) => continue,
                    Ok(0) | Err(_) => return reply(&mut stream, 408, &cors),
                    Ok(n) => body.extend_from_slice(&chunk[..n.min(length - body.len())]),
                }
            }
            body.truncate(length);
            match serde_json::from_slice::<ReaderEvent>(&body) {
                Ok(e) if e.kind == ReaderKind::Unknown => reply(&mut stream, 204, &cors),
                Ok(e) => {
                    // No receiver means meeting notes aren't running: accepted and dropped.
                    let _ = tx.send(e);
                    reply(&mut stream, 204, &cors)
                }
                Err(_) => reply(&mut stream, 400, &cors),
            }
        }
        _ => {
            let mut extra = cors.clone();
            extra.push(("Allow", "POST, OPTIONS"));
            reply(&mut stream, 405, &extra)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::meeting::{Platform, Readers};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const EXT: &str = "chrome-extension://abcdefghijklmnop";

    /// Sends raw bytes; returns the status code and the lowercased reply.
    fn raw(port: u16, bytes: &[u8]) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // The server may answer and close before a large request is fully sent.
        let _ = s.write_all(bytes);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let status = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        (status, out.to_ascii_lowercase())
    }

    /// One HTTP/1.1 request; returns the status code and the lowercased reply.
    fn send(port: u16, method: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        let mut req = format!(
            "{method} /events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        raw(port, req.as_bytes())
    }

    const SPEAKING: &str =
        r#"{"t_ms":5,"platform":"meet","tab":3,"kind":{"type":"Speaking","name":"Ada"}}"#;

    #[test]
    fn listener_rejects_bad_requests() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let p = l.port();
        assert_eq!(send(p, "POST", &[], SPEAKING).0, 401, "no token");
        assert_eq!(
            send(p, "POST", &[("X-Whisper-Token", "wrong")], SPEAKING).0,
            401,
            "wrong token"
        );
        assert_eq!(
            send(p, "POST", &[("X-Whisper-Token", TOKEN)], "{not json").0,
            400
        );
        assert_eq!(send(p, "GET", &[("X-Whisper-Token", TOKEN)], "").0, 405);
        assert!(rx.try_recv().is_err(), "nothing reached the receiver");
    }

    #[test]
    fn a_good_event_reaches_the_receiver() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let headers = [
            ("X-Whisper-Token", TOKEN),
            ("Content-Type", "application/json"),
        ];
        assert_eq!(send(l.port(), "POST", &headers, SPEAKING).0, 204);
        let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let want = ReaderEvent {
            t_ms: 5,
            platform: Platform::Meet,
            kind: ReaderKind::Speaking { name: "Ada".into() },
            tab: Some(3),
        };
        assert_eq!(e, want);
    }

    #[test]
    fn the_extension_origin_is_accepted_and_echoed() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let (status, head) = send(
            l.port(),
            "POST",
            &[("X-Whisper-Token", TOKEN), ("Origin", EXT)],
            SPEAKING,
        );
        assert_eq!(status, 204);
        assert!(
            head.contains(&format!("access-control-allow-origin: {EXT}")),
            "{head}"
        );
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn the_status_heartbeat_is_accepted() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let body = r#"{"t_ms":5,"platform":"zoom","tab":3,"kind":{"type":"Status","readers":"ok","reason":"participants"}}"#;
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], body).0,
            204
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap().kind,
            ReaderKind::Status {
                readers: Readers::Ok,
                reason: "participants".into()
            }
        );
    }

    #[test]
    fn unknown_kinds_get_2xx_and_are_ignored() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let body = r#"{"t_ms":5,"platform":"meet","kind":{"type":"Reaction","emoji":"x"}}"#;
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], body).0,
            204
        );
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_huge_body_is_refused() {
        let (l, _rx) = Listener::start(0, TOKEN).unwrap();
        let text = "x".repeat(70_000);
        let body = format!(
            r#"{{"t_ms":5,"platform":"meet","kind":{{"type":"Caption","name":"A","text":"{text}"}}}}"#
        );
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], &body).0,
            413
        );
    }

    /// M1: a declared terabyte is refused from the header alone, and the listener keeps serving.
    #[test]
    fn a_huge_declared_length_is_refused_before_any_read() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        for token in [TOKEN, "wrong"] {
            let req = format!(
                "POST /events HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Whisper-Token: {token}\r\nContent-Length: 1000000000000\r\n\r\n"
            );
            let status = raw(l.port(), req.as_bytes()).0;
            assert!(status == 413 || status == 401, "{status}");
        }
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], SPEAKING).0,
            204,
            "still serving"
        );
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn chunked_bodies_and_missing_lengths_are_refused() {
        let (l, _rx) = Listener::start(0, TOKEN).unwrap();
        let chunked = format!("POST /events HTTP/1.1\r\nX-Whisper-Token: {TOKEN}\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n");
        assert_eq!(raw(l.port(), chunked.as_bytes()).0, 411);
        let no_length = format!("POST /events HTTP/1.1\r\nX-Whisper-Token: {TOKEN}\r\n\r\n");
        assert_eq!(raw(l.port(), no_length.as_bytes()).0, 411);
    }

    #[test]
    fn oversized_headers_are_refused() {
        let (l, _rx) = Listener::start(0, TOKEN).unwrap();
        let req = format!(
            "POST /events HTTP/1.1\r\nX-Pad: {}\r\n\r\n",
            "a".repeat(10_000)
        );
        assert_eq!(raw(l.port(), req.as_bytes()).0, 431);
    }

    /// M1: a client that sends half a request and stalls is dropped, and the next one is served.
    #[test]
    fn a_stalled_client_does_not_block_the_listener() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let mut slow = TcpStream::connect(("127.0.0.1", l.port())).unwrap();
        let partial = format!(
            "POST /events HTTP/1.1\r\nX-Whisper-Token: {TOKEN}\r\nContent-Length: 50\r\n\r\n{{"
        );
        slow.write_all(partial.as_bytes()).unwrap();
        let started = Instant::now();
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], SPEAKING).0,
            204
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "served after the stalled one timed out"
        );
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        drop(slow);
    }

    /// L-a: idle connections from another local process don't block the extension's request.
    #[test]
    fn idle_connections_do_not_block_a_real_request() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let idle: Vec<TcpStream> = (0..3)
            .map(|_| TcpStream::connect(("127.0.0.1", l.port())).unwrap())
            .collect();
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], SPEAKING).0,
            204
        );
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "{:?}",
            started.elapsed()
        );
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        drop(idle);
    }

    /// Waits until `l.busy()` is `n`; false if it isn't within 10 s (generous, for a loaded machine).
    fn busy_reaches(l: &Listener, n: usize) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while l.busy() != n {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// The CoS's #12 blocker: a socket read timeout can fire a timer tick before the deadline as
    /// `Instant` measures it (about 15.6 ms on Windows), which cut idle connections off early (the
    /// full-pool test failed 2 of 7, "finished in 3.00s"). The header read gives up only at its
    /// deadline, never before, over many short deadlines.
    #[test]
    fn the_header_read_never_gives_up_before_its_deadline() {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        for _ in 0..40 {
            let _idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (mut stream, _) = socket.accept().unwrap();
            let deadline = Instant::now() + Duration::from_millis(60);
            let r = read_head(&mut stream, deadline);
            let now = Instant::now();
            assert!(matches!(r, Err(ReadError::Gone)), "nothing was sent");
            assert!(
                now >= deadline,
                "gave up {:?} early",
                deadline.duration_since(now)
            );
        }
    }

    /// L-a: a full pool answers 503 at once, and frees itself once the idle ones miss the header deadline.
    /// Under app-check load it flaked on sleeps; now it waits on the pool itself, and the idle ones
    /// hold their slots for a 3 s header deadline, so the probe can't arrive after one of them left.
    #[test]
    fn a_full_pool_answers_503_then_recovers() {
        const HOLD: Duration = Duration::from_secs(3);
        let (l, _rx) = Listener::start_with(0, TOKEN, HOLD).unwrap();
        let connected = Instant::now();
        let idle: Vec<TcpStream> = (0..MAX_CONNS)
            .map(|_| TcpStream::connect(("127.0.0.1", l.port())).unwrap())
            .collect();
        assert!(busy_reaches(&l, MAX_CONNS), "the idle ones fill the pool");
        // 503 comes only from the accept loop while the pool is full, never after a wait for a slot,
        // so getting it is the "at once". The probe sends nothing: the 503 closes without reading,
        // and request bytes left unread would turn the close into a reset that can lose the reply.
        let mut probe = TcpStream::connect(("127.0.0.1", l.port())).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reply = String::new();
        let _ = probe.read_to_string(&mut reply);
        assert!(reply.starts_with("HTTP/1.1 503 "), "{reply:?}");
        assert!(busy_reaches(&l, 0), "the idle ones are dropped");
        assert!(connected.elapsed() >= HOLD, "only by the header deadline");
        assert_eq!(
            send(l.port(), "POST", &[("X-Whisper-Token", TOKEN)], SPEAKING).0,
            204
        );
        drop(idle);
    }

    #[test]
    fn a_stray_line_break_in_a_header_or_an_expect_is_refused() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        // A valid event with the right token: without the CR/LF check this would be accepted (204).
        let injected = format!(
            "POST /events HTTP/1.1\r\nX-Whisper-Token: {TOKEN}\r\nX-Note: a\nSet-Cookie: b\r\nContent-Length: {}\r\n\r\n{SPEAKING}",
            SPEAKING.len()
        );
        assert_eq!(raw(l.port(), injected.as_bytes()).0, 400);
        let expect = format!("POST /events HTTP/1.1\r\nX-Whisper-Token: {TOKEN}\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n");
        assert_eq!(raw(l.port(), expect.as_bytes()).0, 417);
        assert!(rx.try_recv().is_err());
    }

    /// VB L-b: a header trickled in a byte every 50 ms, which no per-read wait would catch, is cut
    /// off at the 0.5 s total deadline, with no reply.
    #[test]
    fn a_trickling_header_is_cut_off_at_the_total_deadline() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        let mut slow = TcpStream::connect(("127.0.0.1", l.port())).unwrap();
        slow.set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let head =
            "POST /events HTTP/1.1\r\nX-Whisper-Token: x\r\nX-Pad: ".to_string() + &"a".repeat(200);
        let started = Instant::now();
        let mut cut_off = None;
        for b in head.bytes() {
            if slow.write_all(&[b]).is_err() {
                cut_off = Some(started.elapsed());
                break;
            }
            let mut buf = [0u8; 64];
            match slow.read(&mut buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Ok(n) => {
                    assert_eq!(n, 0, "no reply, just a close");
                    cut_off = Some(started.elapsed());
                    break;
                }
                Err(_) => {
                    cut_off = Some(started.elapsed());
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let cut_off = cut_off.expect("the trickle was never cut off");
        assert!(
            cut_off >= Duration::from_millis(450) && cut_off < Duration::from_millis(1500),
            "{cut_off:?}"
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn answers_cors_and_private_network_preflight_for_the_extension() {
        let (l, _rx) = Listener::start(0, TOKEN).unwrap();
        let (status, head) = send(
            l.port(),
            "OPTIONS",
            &[
                ("Origin", EXT),
                ("Access-Control-Request-Method", "POST"),
                (
                    "Access-Control-Request-Headers",
                    "content-type,x-whisper-token",
                ),
                ("Access-Control-Request-Private-Network", "true"),
            ],
            "",
        );
        assert_eq!(status, 204);
        assert!(
            head.contains(&format!("access-control-allow-origin: {EXT}")),
            "{head}"
        );
        assert!(
            head.contains("access-control-allow-headers: content-type, x-whisper-token"),
            "{head}"
        );
        assert!(
            head.contains("access-control-allow-private-network: true"),
            "{head}"
        );
    }

    /// M4 (planner decision #6): every other origin is refused, preflight or not, even with the token.
    #[test]
    fn any_other_origin_is_refused() {
        let (l, rx) = Listener::start(0, TOKEN).unwrap();
        for origin in [
            "https://evil.example",
            "moz-extension://abc",
            "null",
            "http://127.0.0.1:1420",
        ] {
            let (status, head) = send(
                l.port(),
                "POST",
                &[("X-Whisper-Token", TOKEN), ("Origin", origin)],
                SPEAKING,
            );
            assert_eq!(status, 403, "{origin}");
            assert!(!head.contains("access-control-allow"), "{head}");
            let pre = [
                ("Origin", origin),
                ("Access-Control-Request-Private-Network", "true"),
            ];
            let (status, head) = send(l.port(), "OPTIONS", &pre, "");
            assert_eq!(status, 403, "preflight from {origin}");
            assert!(
                !head.contains("access-control-allow-private-network"),
                "{head}"
            );
        }
        assert!(
            rx.try_recv().is_err(),
            "nothing from another origin reached the receiver"
        );
    }

    #[test]
    fn bound_to_loopback_only_and_stops_on_drop() {
        let (l, _rx) = Listener::start(0, TOKEN).unwrap();
        let addr = l.addr;
        assert!(addr.ip().is_loopback());
        drop(l);
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_err());
    }

    /// d237: no port is open until the user pairs; unpairing closes it again.
    #[test]
    fn nothing_listens_until_the_user_pairs() {
        let state = ListenerState::default();
        let (tx, rx) = crossbeam_channel::unbounded();
        let sink = move |e: ReaderEvent| tx.send(e).unwrap();
        let off = state.sync(|| Ok(None), sink.clone()).unwrap();
        assert_eq!(off, ExtensionState::Off);
        assert_eq!(state.port(), None, "not paired: nothing listens");

        let pairing = Pairing {
            port: 0,
            token: TOKEN.into(),
        };
        let read = || Ok(Some(pairing.clone()));
        state.pair(&pairing, sink.clone(), || Ok(())).unwrap();
        let port = state.port().expect("paired: it listens");
        let headers = [("X-Whisper-Token", TOKEN), ("Origin", EXT)];
        assert_eq!(send(port, "POST", &headers, SPEAKING).0, 204);
        let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(e.kind, ReaderKind::Speaking { name: "Ada".into() });
        // Synced again while paired, it keeps the port it has.
        let on = state.sync(read, sink.clone()).unwrap();
        assert_eq!(on, ExtensionState::Listening);
        assert_eq!(state.port(), Some(port));

        state.sync(|| Ok(None), sink).unwrap();
        assert_eq!(state.port(), None);
        assert!(
            TcpStream::connect_timeout(
                &SocketAddr::from(([127, 0, 0, 1], port)),
                Duration::from_millis(500)
            )
            .is_err(),
            "unpaired: the port is closed"
        );
    }

    /// d237: only the files listed here can open a socket: the extension's port (this file, open only
    /// once paired, see above), the sidecar's own MCP server, loopback and behind its token, and the
    /// agent's proxy to the AI server the user chose (the orchestrator's exception, checked below).
    /// The chat (d264) adds none. Two test stub servers are listed too, both on 127.0.0.1:
    /// llm/client.rs in app/ai and the model download's tests.rs here, compiled under cfg(test) only.
    /// A source check: a new one has to be added here on purpose.
    #[test]
    fn nothing_new_opens_a_listening_port() {
        fn walk(dir: &std::path::Path, ext: &str, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, ext, out);
                } else if p.extension().is_some_and(|x| x == ext) {
                    out.push(p);
                }
            }
        }
        const RUST: &[&str] = &[
            "TcpListener",
            "UdpSocket",
            "UnixListener",
            "TcpSocket",
            "ServerOptions",
        ];
        // Split so this file never spells the call: the agent icon's owner scan (windows) reads it as a listener.
        const NODE: &[&str] = &["createServer", concat!(".lis", "ten("), "WebSocketServer"];
        let opens = |text: &str, calls: &[&str]| calls.iter().any(|c| text.contains(c));
        // The check itself catches a planted one.
        assert!(opens("let l = std::net::TcpListener::bind(addr)?;", RUST));
        assert!(opens(concat!("server.lis", "ten(0, HOST, r)"), NODE));
        // (source folder from app/core, extension, what opens a socket there, the files that may)
        let roots: [(&str, &str, &[&str], &[&str]); 3] = [
            // The extension's port, and the model download's test stub server.
            (
                "src",
                "rs",
                RUST,
                &["listener.rs", "models_download/tests.rs"],
            ),
            // Picks a free port for llama-server, and a test's stub server.
            ("../ai/src", "rs", RUST, &["llm/client.rs", "llm/server.rs"]),
            (
                "../ai/agent/src",
                "ts",
                NODE,
                &["provider.ts", "whisper-mcp.ts"],
            ),
        ];
        for (root, ext, calls, allowed) in roots {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(root);
            let mut files = Vec::new();
            walk(&dir, ext, &mut files);
            let mut found: Vec<String> = files
                .iter()
                .filter(|f| opens(&std::fs::read_to_string(f).unwrap(), calls))
                .map(|f| {
                    let rel = f.strip_prefix(&dir).unwrap();
                    rel.to_string_lossy().replace('\\', "/")
                })
                .collect();
            found.sort();
            assert_eq!(found, allowed, "files under {root} that can open a socket");
        }
        // The download's stub is test code only, so its place in the list covers nothing shipped.
        let download = include_str!("models_download/mod.rs").replace("\r\n", "\n");
        assert!(download.contains("#[cfg(test)]\nmod tests;"));
        // The exception (provider.ts): it listens on 127.0.0.1, on a port Windows picks, for the
        // agent's model call, and sends only to the chosen address (test/provider.test.ts).
        let only_the_proxy = |text: &str| {
            text.matches("createServer(").count() == 1
                && text.matches(concat!(".lis", "ten(")).count() == 1
                && text.contains(concat!("server.lis", "ten(0, \"127.0.0.1\", "))
                && !text.contains("WebSocketServer")
        };
        let proxy = concat!("createServer(h); server.lis", "ten(0, \"127.0.0.1\", r);");
        assert!(only_the_proxy(proxy));
        assert!(!only_the_proxy(&proxy.replace("127.0.0.1", "0.0.0.0")));
        assert!(!only_the_proxy(&proxy.replace("(0, ", "(8080, ")));
        assert!(!only_the_proxy(&format!("{proxy} {proxy}")));
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = file.join("../ai/agent/src/provider.ts");
        assert!(
            only_the_proxy(&std::fs::read_to_string(file).unwrap()),
            "provider.ts may open one server, on 127.0.0.1, on a port Windows picks"
        );
    }

    /// Trial mode: the saved pairing isn't even read, so no port opens.
    #[test]
    fn a_trial_copy_opens_no_port() {
        let state = ListenerState::default();
        let answer = state.sync(
            || unless_trial(true, || panic!("the saved pairing was read")),
            |_| {},
        );
        assert_eq!(answer.unwrap(), ExtensionState::Off);
        assert_eq!(state.port(), None);
    }

    /// vb-listener-M1: paired with the port taken is told as not listening, and is tried again.
    #[test]
    fn a_taken_port_is_told_as_not_listening() {
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let pairing = Pairing {
            port: taken.local_addr().unwrap().port(),
            token: TOKEN.into(),
        };
        let state = ListenerState::default();
        let read = || Ok(Some(pairing.clone()));
        let busy = state.sync(read, |_| {}).unwrap();
        assert_eq!(busy, ExtensionState::NotListening);
        assert_eq!(state.port(), None);
        drop(taken);
        let free = state.sync(read, |_| {}).unwrap();
        assert_eq!(free, ExtensionState::Listening);
        assert_eq!(state.port(), Some(pairing.port));
    }

    /// vb-listener-L1: a pairing that couldn't be saved leaves no port open.
    #[test]
    fn a_pairing_that_isnt_saved_closes_its_port() {
        let state = ListenerState::default();
        let pairing = Pairing {
            port: 0,
            token: TOKEN.into(),
        };
        let saved = state.pair(&pairing, |_| {}, || anyhow::bail!("disk full"));
        assert!(saved.is_err());
        assert_eq!(state.port(), None);
    }

    /// vb-listener-L2: the saved choice is read and written with the port held, so an unpair can't
    /// land between the read and the port.
    #[test]
    fn the_choice_is_read_and_saved_with_the_port_held() {
        let state = ListenerState::default();
        let held = || assert!(state.0.try_lock().is_err(), "the port isn't held");
        let read = || {
            held();
            Ok(None)
        };
        state.sync(read, |_| {}).unwrap();
        let pairing = Pairing {
            port: 0,
            token: TOKEN.into(),
        };
        let keep = || {
            held();
            Ok(())
        };
        state.pair(&pairing, |_| {}, keep).unwrap();
    }
}
