//! One file over https from its publisher: resumed from its `.part`, checked, then named.

use super::manifest::{size_is, Hash, ModelFile};
use super::{DownloadFail, ModelSet};
use base64::Engine;
use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use reqwest::{StatusCode, Url};
use sha2::{Digest, Sha256, Sha512};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a server may send nothing before the download gives up (the `.part` stays).
const IDLE: Duration = Duration::from_secs(60);
/// How often a waiting download looks for a pause.
const TICK: Duration = Duration::from_millis(500);

/// Which addresses a download may start at and be sent on to (fetch-models.ps1's rules).
pub struct Rules {
    /// npm's registry instead of the model publishers: for the agent's program only.
    npm: bool,
    loopback: bool,
}

impl Rules {
    pub fn for_set(set: ModelSet) -> Self {
        Rules {
            npm: set == ModelSet::Agent,
            loopback: false,
        }
    }

    /// A stub server on 127.0.0.1; only a test can ask for it.
    #[cfg(test)]
    pub fn loopback() -> Self {
        Rules {
            npm: false,
            loopback: true,
        }
    }

    fn stub(&self, url: &Url) -> bool {
        self.loopback && url.scheme() == "http" && url.host_str() == Some("127.0.0.1")
    }

    /// The host of an https address, or of nothing else.
    fn https_host<'a>(&self, url: &'a Url) -> Option<&'a str> {
        (url.scheme() == "https").then(|| url.host_str())?
    }

    pub fn start_allowed(&self, url: &Url) -> bool {
        self.stub(url)
            || self.https_host(url).is_some_and(|h| {
                if self.npm {
                    h == "registry.npmjs.org"
                } else {
                    matches!(h, "huggingface.co" | "github.com")
                }
            })
    }

    pub fn hop_allowed(&self, url: &Url) -> bool {
        self.stub(url)
            || self.https_host(url).is_some_and(|h| {
                if self.npm {
                    h == "registry.npmjs.org"
                } else {
                    matches!(
                        h,
                        "huggingface.co"
                            | "hf.co"
                            | "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    ) || h.ends_with(".hf.co")
                }
            })
    }
}

#[derive(Debug)]
pub struct Failure {
    pub reason: DownloadFail,
    pub detail: String,
}

fn failure(reason: DownloadFail, detail: impl std::fmt::Display) -> Failure {
    Failure {
        reason,
        detail: detail.to_string(),
    }
}

/// Redirects are followed by hand, so each one is checked before anything is asked of it.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        // The bytes as the publisher keeps them: resuming counts them.
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .expect("the download client has no option that can fail")
}

pub fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

fn digest<D: Digest>(path: &Path, pause: &AtomicBool) -> std::io::Result<Option<Vec<u8>>> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = D::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if pause.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(Some(hash.finalize().to_vec()));
        }
        hash.update(&buffer[..n]);
    }
}

/// Whether the file hashes to `want`; `None` when a pause stopped the reading.
pub fn matches(path: &Path, want: &Hash, pause: &AtomicBool) -> std::io::Result<Option<bool>> {
    Ok(match want {
        Hash::Sha256(hex) => digest::<Sha256>(path, pause)?
            .map(|got| got.iter().map(|b| format!("{b:02x}")).collect::<String>() == *hex),
        Hash::Sha512(b64) => digest::<Sha512>(path, pause)?
            .map(|got| base64::engine::general_purpose::STANDARD.encode(got) == *b64),
    })
}

/// The publisher's answer for `url` from byte `from`, after its redirects.
async fn request(
    client: &reqwest::Client,
    rules: &Rules,
    url: &str,
    from: u64,
) -> Result<reqwest::Response, Failure> {
    let mut url = Url::parse(url).map_err(|e| failure(DownloadFail::Refused, e))?;
    if !rules.start_allowed(&url) {
        return Err(failure(
            DownloadFail::Refused,
            format!("not a publisher: {url}"),
        ));
    }
    for _ in 0..10 {
        let mut ask = client.get(url.clone());
        if from > 0 {
            ask = ask.header(RANGE, format!("bytes={from}-"));
        }
        let answer = tokio::time::timeout(IDLE, ask.send())
            .await
            .map_err(|_| failure(DownloadFail::Offline, format!("no answer from {url}")))?
            .map_err(|e| failure(DownloadFail::Offline, e))?;
        if !answer.status().is_redirection() {
            return Ok(answer);
        }
        let to = answer
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| url.join(v).ok())
            .ok_or_else(|| {
                failure(
                    DownloadFail::Refused,
                    format!("a redirect to nowhere from {url}"),
                )
            })?;
        if !rules.hop_allowed(&to) {
            // The host only: a publisher's redirect carries a signed address.
            let host = to.host_str().unwrap_or("an address with no host");
            return Err(failure(
                DownloadFail::Refused,
                format!("redirected to {}://{host}", to.scheme()),
            ));
        }
        url = to;
    }
    Err(failure(DownloadFail::Refused, "too many redirects"))
}

/// Downloads `file` to `<path>.part` and gives it its name only when its size and hash match.
/// `on_bytes` hears how much of it is on disk. `false`: paused, with the `.part` kept.
pub async fn fetch_file(
    client: &reqwest::Client,
    rules: &Rules,
    file: &ModelFile,
    pause: &AtomicBool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<bool, Failure> {
    let disk =
        |e: std::io::Error| failure(DownloadFail::Disk, format!("{}: {e}", file.path.display()));
    let part = part_of(&file.path);
    if let Some(folder) = file.path.parent() {
        std::fs::create_dir_all(folder).map_err(disk)?;
    }
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > file.bytes {
        std::fs::remove_file(&part).map_err(disk)?;
        have = 0;
    }
    if have < file.bytes {
        let mut answer = request(client, rules, &file.url, have).await?;
        let resumed = have > 0
            && answer.status() == StatusCode::PARTIAL_CONTENT
            && answer
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
        if !resumed {
            if answer.status() != StatusCode::OK {
                // A part the server can't continue would be asked for the same way forever. A
                // server that is only busy, or says no for now, costs nothing already here.
                if have > 0
                    && matches!(
                        answer.status(),
                        StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::PARTIAL_CONTENT
                    )
                {
                    std::fs::remove_file(&part).map_err(disk)?;
                }
                return Err(failure(
                    DownloadFail::Refused,
                    format!("{} for {}", answer.status(), file.url),
                ));
            }
            have = 0;
        }
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .append(resumed)
            .write(true)
            .truncate(!resumed)
            .open(&part)
            .map_err(disk)?;
        let mut idle = Duration::ZERO;
        loop {
            if pause.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let chunk = match tokio::time::timeout(TICK, answer.chunk()).await {
                Err(_) => {
                    idle += TICK;
                    if idle >= IDLE {
                        return Err(failure(DownloadFail::Offline, "the download stalled"));
                    }
                    continue;
                }
                Ok(chunk) => chunk.map_err(|e| failure(DownloadFail::Offline, e))?,
            };
            idle = Duration::ZERO;
            let Some(chunk) = chunk else { break };
            have += chunk.len() as u64;
            if have > file.bytes {
                drop(out);
                std::fs::remove_file(&part).map_err(disk)?;
                return Err(failure(
                    DownloadFail::BadFile,
                    format!("{} is longer than expected", file.url),
                ));
            }
            out.write_all(&chunk).map_err(disk)?;
            on_bytes(have);
        }
        out.flush().map_err(disk)?;
        if have < file.bytes {
            return Err(failure(
                DownloadFail::Offline,
                "the connection closed early",
            ));
        }
    }
    let Some(right) = matches(&part, &file.hash, pause).map_err(disk)? else {
        return Ok(false);
    };
    if !size_is(&part, file.bytes) || !right {
        std::fs::remove_file(&part).map_err(disk)?;
        return Err(failure(
            DownloadFail::BadFile,
            format!("{} is not the file this version expects", file.url),
        ));
    }
    std::fs::rename(&part, &file.path).map_err(disk)?;
    Ok(true)
}
