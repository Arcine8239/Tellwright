//! vb-bl-imgexfil-H1 (d237): a picture a block points at is fetched only when the user clicks it. The
//! webview's CSP allows no remote source at all, so the core fetches that one address and hands the
//! picture back as a `data:` URL: no cookies, no referrer, a public https host, the same one at every
//! hop. Errors are
//! short codes and nothing is logged: an address can carry the user's words. A name is looked up first and
//! loaded only if every address it has is a public one, and the connection uses those very addresses
//! (vc-d237-lan-L1): a name pointing into the user's own network is no more loadable than an IP literal.

use crate::agent::blocks::public_host;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const TIMEOUT: Duration = Duration::from_secs(20);
/// The picture types a block shows. No SVG: it is a document, not just a picture.
const KINDS: [&str; 6] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
];

/// Name endings that mean the user's own network, as the agent gate's list (policy.ts LOCAL_ENDINGS).
const LOCAL_ENDINGS: [&str; 6] = [
    "localhost",
    "local",
    "internal",
    "lan",
    "home.arpa",
    "localdomain",
];

/// A host name that is the user's own network by its ending, whatever it resolves to.
fn local_name(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    LOCAL_ENDINGS
        .iter()
        .any(|e| h == *e || h.ends_with(&format!(".{e}")))
}

/// An address that may be loaded: https, a public host, no user name or password.
fn allowed(url: &reqwest::Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && public_host(url.as_str())
        && !local_name(url.host_str().unwrap_or(""))
}

/// Whether an IPv4 address is on the public internet.
fn public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || o[0] == 0 // 0.0.0.0/8
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 shared (carrier-grade NAT)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 benchmarking
        || o[0] >= 240) // 240.0.0.0/4 reserved
}

/// Whether an address is on the public internet: not the user's machine or network, not shared, reserved or
/// documentation space. An IPv4 address written inside an IPv6 one (mapped, compatible, NAT64, 6to4) counts
/// as that IPv4 address.
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => public_v4(v),
        IpAddr::V6(v) => {
            if let Some(inner) = v.to_ipv4() {
                return public_v4(inner);
            }
            let s = v.segments();
            let v4 = |hi: u16, lo: u16| {
                Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
            };
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6].iter().all(|x| *x == 0) {
                return public_v4(v4(s[6], s[7]));
            }
            if s[0] == 0x2002 {
                return public_v4(v4(s[1], s[2]));
            }
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x2001 && s[1] == 0)) // Teredo, which hides an IPv4 address
        }
    }
}

/// Whether a connection may go to these addresses: there are some, and every one is public.
fn reachable(addrs: &[SocketAddr]) -> bool {
    !addrs.is_empty() && addrs.iter().all(|a| public_ip(a.ip()))
}

/// The parsed address, when it may be loaded.
fn address(url: &str) -> Result<reqwest::Url, String> {
    reqwest::Url::parse(url)
        .ok()
        .filter(allowed)
        .ok_or_else(|| "bad_url".to_string())
}

/// Whether a redirect to `next` is taken (`hops` counts the addresses asked so far). The placeholder named
/// one host, so a redirect stays on it: an open redirect there must not carry the address, and what
/// was written into it, to a host the user never saw (vc-d237-redirect-M1).
fn follows(clicked: &reqwest::Url, next: &reqwest::Url, hops: usize) -> bool {
    hops <= MAX_REDIRECTS
        && allowed(next)
        && next.host_str() == clicked.host_str()
        && next.port_or_known_default() == clicked.port_or_known_default()
}

/// The content type, when it names a picture this app shows.
fn kind(content_type: &str) -> Result<&'static str, String> {
    let named = content_type.split(';').next().unwrap_or("").trim();
    KINDS
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(named))
        .ok_or_else(|| "not_a_picture".to_string())
}

/// Adds a chunk of the picture, refusing one that grows past the limit.
fn add(bytes: &mut Vec<u8>, chunk: &[u8]) -> Result<(), String> {
    if bytes.len() + chunk.len() > MAX_BYTES {
        return Err("too_large".into());
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

/// vb-bl-imgexfil-H1 (d237): the picture at `url`, as a `data:` URL. The UI calls this only from the
/// user's click on that picture's placeholder; nothing remote loads by itself.
// Here, not in ipc/agent.rs: every command there reads or writes the database off the main thread.
#[tauri::command]
#[specta::specta]
pub async fn block_image_load(url: String) -> Result<String, String> {
    fetch(&url).await
}

/// The addresses the address's host name has now.
async fn resolve(url: &reqwest::Url) -> Result<Vec<SocketAddr>, String> {
    let host = url.host_str().ok_or("bad_url")?.to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    tauri::async_runtime::spawn_blocking(move || {
        (host.as_str(), port)
            .to_socket_addrs()
            .map(|found| found.collect::<Vec<_>>())
    })
    .await
    .map_err(|_| "unreachable".to_string())?
    .map_err(|_| "unreachable".to_string())
}

/// The picture at `url`, as a `data:` URL.
async fn fetch(url: &str) -> Result<String, String> {
    let url = address(url)?;
    let addrs = resolve(&url).await?;
    fetch_from(url, addrs).await
}

/// The picture at `url`, connecting only to `addrs` (what the name resolved to), which must all be public.
/// A redirect stays on the same host, so the same addresses serve every hop.
async fn fetch_from(url: reqwest::Url, addrs: Vec<SocketAddr>) -> Result<String, String> {
    if !reachable(&addrs) {
        return Err("bad_url".into());
    }
    let clicked = url.clone();
    let client = reqwest::Client::builder()
        .resolve_to_addrs(url.host_str().unwrap_or(""), &addrs)
        .redirect(reqwest::redirect::Policy::custom(move |hop| {
            if follows(&clicked, hop.url(), hop.previous().len()) {
                hop.follow()
            } else {
                hop.error("redirect refused")
            }
        }))
        .referer(false)
        .timeout(TIMEOUT)
        .build()
        .map_err(|_| "unreachable".to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "unreachable".to_string())?;
    if !response.status().is_success() {
        return Err("unreachable".into());
    }
    let kind = kind(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
    )?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "unreachable".to_string())?
    {
        add(&mut bytes, &chunk)?;
    }
    Ok(format!("data:{kind};base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_public_https_address_without_a_password_is_loaded() {
        assert!(address("https://images.example.com/a.png?x=1").is_ok());
        for bad in [
            "http://images.example.com/a.png",
            "https://localhost/a.png",
            "https://127.0.0.1/a.png",
            // The parser writes these as 127.0.0.1 before the check.
            "https://0x7f.0.0.1/a.png",
            "https://2130706433/a.png",
            "https://[::1]/a.png",
            "https://intranet/a.png",
            // vc-d237-lan-L1: the user's own network by its name's ending.
            "https://printer.local/a.png",
            "https://nas.home.arpa/a.png",
            "https://files.internal./a.png",
            "https://box.LAN/a.png",
            "https://pc.localdomain/a.png",
            "https://me:secret@images.example.com/a.png",
            "file:///C:/x.png",
            "not a url",
        ] {
            assert_eq!(address(bad), Err("bad_url".into()), "{bad}");
        }
    }

    #[test]
    fn only_a_picture_within_the_limit_comes_back() {
        assert_eq!(kind("image/PNG; q=1"), Ok("image/png"));
        for bad in ["text/html", "image/svg+xml", "application/octet-stream", ""] {
            assert_eq!(kind(bad), Err("not_a_picture".into()), "{bad}");
        }
        let mut bytes = vec![0; MAX_BYTES - 1];
        assert_eq!(add(&mut bytes, &[1]), Ok(()));
        assert_eq!(add(&mut bytes, &[1]), Err("too_large".into()));
        assert_eq!(bytes.len(), MAX_BYTES);
    }

    /// vc-d237-redirect-M1: only the host the user saw is ever asked.
    #[test]
    fn a_redirect_stays_on_the_host_the_placeholder_named() {
        let url = |s: &str| reqwest::Url::parse(s).unwrap();
        let clicked = url("https://images.example.com/open?to=elsewhere");
        assert!(follows(
            &clicked,
            &url("https://images.example.com/a.png"),
            1
        ));
        assert!(follows(
            &clicked,
            &url("https://IMAGES.example.com:443/a.png"),
            3
        ));
        for other in [
            "https://collect.example.net/a.png",
            "https://cdn.images.example.com/a.png",
            "https://example.com/a.png",
            "https://images.example.com:8443/a.png",
            "http://images.example.com/a.png",
            "https://me@images.example.com/a.png",
        ] {
            assert!(!follows(&clicked, &url(other), 1), "{other}");
        }
        assert!(!follows(
            &clicked,
            &url("https://images.example.com/a.png"),
            4
        ));
    }

    /// vc-d237-lan-L1: a name that resolves into the user's own network is refused, however it got there.
    #[test]
    fn only_a_public_address_is_connected_to() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(public_ip(ip(public)), "{public}");
        }
        for private in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.5",
            "100.64.0.1",
            "100.127.255.255",
            "192.0.0.8",
            "198.18.0.1",
            "198.19.255.255",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "::192.168.1.1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
        ] {
            assert!(!public_ip(ip(private)), "{private}");
        }
    }

    /// vc-d237-lan-L1: every address the name has must be public, and some must exist.
    #[test]
    fn a_name_with_any_private_address_is_not_connected_to() {
        let at = |s: &str| SocketAddr::new(s.parse().unwrap(), 443);
        assert!(reachable(&[at("8.8.8.8"), at("2606:4700:4700::1111")]));
        assert!(!reachable(&[]));
        assert!(!reachable(&[at("8.8.8.8"), at("192.168.1.5")]));
        assert!(!reachable(&[at("127.0.0.1")]));
        // Nothing is asked when the name resolved into the user's network: the refusal comes before any client.
        let url = address("https://images.example.com/a.png").unwrap();
        let got = tauri::async_runtime::block_on(fetch_from(url, vec![at("10.0.0.7")]));
        assert_eq!(got, Err("bad_url".into()));
    }

    /// A refused address is refused before anything is sent.
    #[test]
    fn a_refused_address_is_never_fetched() {
        let got = tauri::async_runtime::block_on(fetch("http://images.example.com/a.png"));
        assert_eq!(got, Err("bad_url".into()));
    }
}
