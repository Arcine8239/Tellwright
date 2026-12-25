//! What a download set holds, read from the manifest built into the app.

use super::ModelSet;
use anyhow::{ensure, Context};
use base64::Engine;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The same file fetch-models.ps1 reads, so the two download the same bytes.
pub const BUILT_IN: &str = include_str!("../../../ai/models/manifest.toml");

/// Manifest entries the installer ships as programs and libraries; the app never downloads code.
pub const SHIPPED: [&str; 2] = ["llama-cpp-vulkan", "sherpa-onnx-lib-"];

/// The agent's program: Anthropic's npm package at the version the agent is built for, pinned by
/// the agent's own file.
pub const PIN: &str = include_str!("../../../ai/agent/program.toml");

/// What a downloaded file must hash to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hash {
    /// 64 lower-case hex characters.
    Sha256(String),
    /// npm's `integrity` without its `sha512-`: base64.
    Sha512(String),
}

/// One file to download.
#[derive(Debug, Clone)]
pub struct ModelFile {
    pub url: String,
    /// Where it ends up.
    pub path: PathBuf,
    pub bytes: u64,
    pub hash: Hash,
}

/// The one file an archive is downloaded for; the rest of it is never unpacked.
#[derive(Debug, Clone)]
pub struct Member {
    /// Its path inside the archive, with `/`.
    pub inside: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub hash: Hash,
}

/// One manifest entry, placed in a models folder.
#[derive(Debug, Clone)]
pub struct Model {
    pub name: String,
    pub licence: String,
    pub source_page: String,
    pub files: Vec<ModelFile>,
    /// For an archive: the folder it is unpacked into.
    pub unpack_to: Option<PathBuf>,
    pub member: Option<Member>,
    /// Dictation and meetings need it to hear; fetched before the writing models.
    pub speech: bool,
}

impl Model {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    /// Whether it is there, without reading it: a file takes its name only after its check, and an
    /// archive's folder only once it is unpacked whole.
    pub fn present(&self) -> bool {
        match (&self.member, &self.unpack_to) {
            (Some(member), _) => size_is(&member.path, member.bytes),
            (None, Some(folder)) => folder.is_dir(),
            (None, None) => self.files.iter().all(|f| size_is(&f.path, f.bytes)),
        }
    }
}

pub fn size_is(path: &Path, bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == bytes)
}

#[derive(Deserialize)]
struct Manifest {
    model: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    group: String,
    set: Option<String>,
    url: String,
    file: String,
    bytes: Option<u64>,
    sha256: Option<String>,
    licence: String,
    source_page: String,
    #[serde(default)]
    part: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    file: String,
    bytes: u64,
    sha256: String,
}

/// A name that stays one folder or file inside the models folder.
fn safe(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

fn sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn model_file(url: String, path: PathBuf, bytes: u64, hash: &str) -> anyhow::Result<ModelFile> {
    ensure!(sha256(hash), "no full SHA-256 for {url}");
    ensure!(bytes > 0, "no size for {url}");
    Ok(ModelFile {
        url,
        path,
        bytes,
        hash: Hash::Sha256(hash.into()),
    })
}

/// What `set` downloads, placed in the models folder `dir`.
pub fn of(set: ModelSet, dir: &Path) -> anyhow::Result<Vec<Model>> {
    match set {
        ModelSet::Agent => agent(PIN, dir),
        _ => models(BUILT_IN, set, dir),
    }
}

#[derive(Deserialize)]
struct Pin {
    version: String,
    url: String,
    integrity: String,
    download_bytes: u64,
    file: String,
    bytes: u64,
    sha256: String,
    sdk_url: String,
    sdk_integrity: String,
    sdk_download_bytes: u64,
    sdk_file: String,
    sdk_bytes: u64,
    sdk_sha256: String,
    source_page: String,
    terms: String,
}

/// One npm package of the pin and the file taken from it.
struct Package {
    name: &'static str,
    archive: &'static str,
    url: String,
    integrity: String,
    download_bytes: u64,
    file: String,
    bytes: u64,
    sha256: String,
}

/// The agent's program and the SDK it is driven by, at `<dir>/agent-program/<version>/`, where the
/// agent looks: neither is in the installer.
pub fn agent(text: &str, dir: &Path) -> anyhow::Result<Vec<Model>> {
    let pin: Pin = toml::from_str(text).context("reading the agent program's pin")?;
    ensure!(
        safe(&pin.version),
        "the agent program's pin has an unsafe version"
    );
    let folder = dir.join("agent-program").join(&pin.version);
    let packages = [
        Package {
            name: "claude-agent-program",
            archive: "program.tgz",
            url: pin.url,
            integrity: pin.integrity,
            download_bytes: pin.download_bytes,
            file: pin.file,
            bytes: pin.bytes,
            sha256: pin.sha256,
        },
        Package {
            name: "claude-agent-sdk",
            archive: "sdk.tgz",
            url: pin.sdk_url,
            integrity: pin.sdk_integrity,
            download_bytes: pin.sdk_download_bytes,
            file: pin.sdk_file,
            bytes: pin.sdk_bytes,
            sha256: pin.sdk_sha256,
        },
    ];
    packages
        .into_iter()
        .map(|p| {
            ensure!(
                p.file.split('/').all(safe),
                "the agent program's pin has an unsafe file"
            );
            let integrity = p
                .integrity
                .strip_prefix("sha512-")
                .filter(|b64| {
                    base64::engine::general_purpose::STANDARD
                        .decode(b64)
                        .is_ok_and(|digest| digest.len() == 64)
                })
                .context("the agent program's pin has no SHA-512 integrity")?;
            ensure!(
                sha256(&p.sha256) && p.bytes > 0 && p.download_bytes > 0,
                "the agent program's pin lacks a size or a SHA-256"
            );
            let name = p.file.rsplit('/').next().unwrap_or_default();
            Ok(Model {
                name: p.name.into(),
                licence: pin.terms.clone(),
                source_page: pin.source_page.clone(),
                files: vec![ModelFile {
                    url: p.url,
                    path: folder.join(p.archive),
                    bytes: p.download_bytes,
                    hash: Hash::Sha512(integrity.into()),
                }],
                unpack_to: None,
                speech: false,
                member: Some(Member {
                    path: folder.join(name),
                    bytes: p.bytes,
                    hash: Hash::Sha256(p.sha256),
                    inside: p.file,
                }),
            })
        })
        .collect()
}

/// The chosen entries of `set`, without what the installer ships, placed in `dir` as
/// fetch-models.ps1 places them.
pub fn models(text: &str, set: ModelSet, dir: &Path) -> anyhow::Result<Vec<Model>> {
    let manifest: Manifest = toml::from_str(text).context("reading the model manifest")?;
    let mut wanted: Vec<Entry> = manifest
        .model
        .into_iter()
        .filter(|e| {
            e.group == "chosen"
                && !SHIPPED.iter().any(|s| e.name.starts_with(s))
                && (set == ModelSet::Full || e.set.as_deref() == Some("speech"))
        })
        .collect();
    // Speech first (a stable sort keeps the manifest's order within each).
    wanted.sort_by_key(|e| e.set.as_deref() != Some("speech"));
    wanted
        .into_iter()
        .map(|e| {
            let names = std::iter::once(&e.file).chain(e.part.iter().map(|p| &p.file));
            ensure!(
                safe(&e.name) && names.into_iter().all(|n| safe(n)),
                "manifest entry {:?} has an unsafe name or file",
                e.name
            );
            let archive = [".zip", ".tar.bz2", ".tar.gz"]
                .iter()
                .any(|end| e.file.ends_with(end));
            let files = if e.part.is_empty() {
                vec![model_file(
                    e.url.clone(),
                    dir.join(&e.file),
                    e.bytes.unwrap_or(0),
                    e.sha256.as_deref().unwrap_or(""),
                )?]
            } else {
                let folder = dir.join(&e.name).join(&e.file);
                e.part
                    .iter()
                    .map(|p| {
                        let url = format!("{}/{}", e.url, p.file);
                        model_file(url, folder.join(&p.file), p.bytes, &p.sha256)
                    })
                    .collect::<anyhow::Result<_>>()?
            };
            Ok(Model {
                unpack_to: (archive && e.part.is_empty()).then(|| dir.join(&e.name)),
                member: None,
                speech: e.set.as_deref() == Some("speech"),
                name: e.name,
                licence: e.licence,
                source_page: e.source_page,
                files,
            })
        })
        .collect()
}
