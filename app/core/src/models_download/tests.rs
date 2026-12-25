//! The download engine against a stub server on 127.0.0.1 and temp folders: no publisher is
//! contacted and no real models folder is touched.

use super::fetch::{client, fetch_file, Rules};
use super::manifest::{self, Hash, Model, ModelFile, BUILT_IN};
use super::*;
use base64::Engine;
use sha2::{Digest, Sha256, Sha512};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the stub answers for one path.
#[derive(Clone)]
enum Answer {
    /// The bytes, honouring Range.
    File(Vec<u8>),
    /// The whole body with 200, whatever was asked.
    NoRange(Vec<u8>),
    /// Says the whole length, sends only this many and closes.
    Short(Vec<u8>, usize),
    Redirect(String),
    Status(u16),
}

/// (path, Range header) of each request, in order.
type Seen = Vec<(String, Option<String>)>;

struct Stub {
    base: String,
    seen: Arc<Mutex<Seen>>,
}

impl Stub {
    fn requests(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
}

fn stub(routes: Vec<(&'static str, Answer)>) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (routes, log) = (routes.clone(), log.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range:") {
                        range = Some(v.trim().to_string());
                    }
                }
                log.lock().unwrap().push((path.clone(), range.clone()));
                let answer = routes
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map(|(_, a)| a.clone())
                    .unwrap_or(Answer::Status(404));
                let from: Option<usize> = range
                    .as_deref()
                    .and_then(|r| r.strip_prefix("bytes="))
                    .and_then(|r| r.strip_suffix('-'))
                    .and_then(|r| r.parse().ok());
                let head = |status: &str, length: usize, extra: &str| {
                    format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n{extra}\r\n")
                };
                // A client that stops reading (a pause, too long a body) is not the stub's fault.
                let _ = match answer {
                    Answer::File(body) => match from {
                        Some(n) if n < body.len() => {
                            let extra = format!(
                                "Content-Range: bytes {n}-{}/{}\r\n",
                                body.len() - 1,
                                body.len()
                            );
                            stream
                                .write_all(
                                    head("206 Partial Content", body.len() - n, &extra).as_bytes(),
                                )
                                .and_then(|()| stream.write_all(&body[n..]))
                        }
                        Some(_) => {
                            stream.write_all(head("416 Range Not Satisfiable", 0, "").as_bytes())
                        }
                        None => stream
                            .write_all(head("200 OK", body.len(), "").as_bytes())
                            .and_then(|()| stream.write_all(&body)),
                    },
                    Answer::NoRange(body) => stream
                        .write_all(head("200 OK", body.len(), "").as_bytes())
                        .and_then(|()| stream.write_all(&body)),
                    Answer::Short(body, n) => stream
                        .write_all(head("200 OK", body.len(), "").as_bytes())
                        .and_then(|()| stream.write_all(&body[..n])),
                    Answer::Redirect(to) => stream
                        .write_all(head("302 Found", 0, &format!("Location: {to}\r\n")).as_bytes()),
                    Answer::Status(code) => {
                        stream.write_all(head(&format!("{code} Stub"), 0, "").as_bytes())
                    }
                };
            });
        }
    });
    Stub { base, seen }
}

fn hex(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
}

fn file(server: &Stub, dir: &Path, name: &str, content: &[u8]) -> ModelFile {
    ModelFile {
        url: format!("{}/{name}", server.base),
        path: dir.join(name),
        bytes: content.len() as u64,
        hash: Hash::Sha256(hex(content)),
    }
}

fn model(name: &str, files: Vec<ModelFile>, unpack_to: Option<PathBuf>) -> Model {
    Model {
        name: name.into(),
        licence: "MIT".into(),
        source_page: "https://huggingface.co/x/y".into(),
        files,
        unpack_to,
        member: None,
        speech: false,
    }
}

fn part(path: &Path) -> PathBuf {
    super::fetch::part_of(path)
}

async fn get(file: &ModelFile) -> Result<bool, super::fetch::Failure> {
    let pause = AtomicBool::new(false);
    fetch_file(&client(), &Rules::loopback(), file, &pause, &mut |_| {}).await
}

async fn go(models: &[Model], dir: &Path, free: u64) -> (ModelsDownload, Vec<ModelsDownload>) {
    let pause = AtomicBool::new(false);
    let mut seen = Vec::new();
    let end = run(
        models,
        dir,
        &Rules::loopback(),
        &pause,
        &move |_| free,
        &mut |p| seen.push(p),
    )
    .await;
    (end, seen)
}

// ---- what is downloaded -----------------------------------------------------------------------

fn names(models: &[Model]) -> Vec<&str> {
    models.iter().map(|m| m.name.as_str()).collect()
}

fn built_in(set: ModelSet, dir: &Path) -> Vec<Model> {
    manifest::of(set, dir).unwrap()
}

const SPEECH: [&str; 5] = [
    "nemotron-speech-streaming-en-560ms-int8",
    "parakeet-tdt-0.6b-v3-int8",
    "parakeet-tdt-0.6b-v2-int8",
    "silero-vad",
    "pyannote-segmentation-3-0",
];

#[test]
fn the_sets_hold_models_only_never_what_the_installer_ships() {
    let dir = Path::new(r"C:\m");
    let speech = built_in(ModelSet::Speech, dir);
    let full = built_in(ModelSet::Full, dir);
    let mut expected: Vec<&str> = SPEECH.to_vec();
    expected.push("speaker-embedding-campplus-en");
    assert_eq!(names(&speech), expected);
    // Full gets the speech files first, so dictation works while the rest is still coming.
    assert_eq!(names(&full)[..speech.len()], names(&speech)[..]);
    assert!(speech.iter().all(|m| m.speech));
    assert_eq!(full.iter().filter(|m| m.speech).count(), speech.len());
    let extra: Vec<&str> = names(&full)
        .into_iter()
        .filter(|n| !expected.contains(n))
        .collect();
    assert_eq!(
        extra,
        [
            "gemma-4-e4b-q4",
            "gemma-4-e4b-mtp-draft",
            "gemma-4-e2b-qat-q4_0"
        ]
    );
    // The shipped names are still the manifest's, so a renamed entry can't slip into a download.
    for shipped in manifest::SHIPPED {
        assert!(
            BUILT_IN.contains(&format!("name = \"{shipped}")),
            "{shipped}"
        );
    }
}

#[test]
fn every_built_in_file_has_a_size_a_full_hash_and_a_publisher_address() {
    let rules = Rules::for_set(ModelSet::Full);
    for m in built_in(ModelSet::Full, Path::new(r"C:\m")) {
        assert!(
            !m.licence.is_empty() && m.source_page.starts_with("https://"),
            "{}",
            m.name
        );
        for f in m.files {
            assert!(f.bytes > 0, "{}", f.url);
            assert!(
                matches!(&f.hash, Hash::Sha256(h) if h.len() == 64),
                "{}",
                f.url
            );
            assert!(rules.start_allowed(&f.url.parse().unwrap()), "{}", f.url);
        }
    }
}

#[test]
fn the_sizes_are_the_ones_the_app_tells_the_user() {
    let total = |set| {
        built_in(set, Path::new(r"C:\m"))
            .iter()
            .flat_map(|m| &m.files)
            .map(|f| f.bytes)
            .sum::<u64>()
    };
    assert!((1_700_000_000..2_000_000_000).contains(&total(ModelSet::Speech)));
    assert!((10_000_000_000..11_000_000_000).contains(&total(ModelSet::Full)));
}

/// What the download writes is where the app looks.
#[test]
fn every_model_file_the_app_loads_is_in_its_set() {
    let dir = Path::new(r"C:\m");
    let covered = |path: &Path, set: &[Model]| {
        set.iter().any(|m| {
            m.unpack_to.as_ref().is_some_and(|u| path.starts_with(u))
                || m.files.iter().any(|f| f.path == path)
        })
    };
    let speech = built_in(ModelSet::Speech, dir);
    let mut loaded = whisper_ai::speech::model_files(dir);
    loaded.extend(whisper_ai::meeting::asr::model_paths(dir));
    loaded.extend(whisper_ai::speech::final_pass::model_files(dir, "v2"));
    loaded.push(dir.join(whisper_ai::meeting::diarize::SEGMENTATION));
    loaded.push(dir.join(whisper_ai::meeting::diarize::EMBEDDING));
    for path in &loaded {
        assert!(covered(path, &speech), "speech lacks {}", path.display());
    }
    let full = built_in(ModelSet::Full, dir);
    let roles = whisper_ai::llm::Roles::load().unwrap();
    for role in [
        whisper_ai::llm::Role::Dictation,
        whisper_ai::llm::Role::Meeting,
    ] {
        let files = whisper_ai::llm::ModelFiles::recorded(roles.get(role), dir).unwrap();
        for path in std::iter::once(files.model).chain(files.draft) {
            assert!(covered(&path, &full), "full lacks {}", path.display());
        }
    }
}

#[test]
fn a_manifest_that_could_write_elsewhere_or_skip_the_check_is_refused() {
    let entry = |name: &str, file: &str, sha: &str| {
        format!(
            "[[model]]\nname = \"{name}\"\ngroup = \"chosen\"\nurl = \"https://huggingface.co/a/b\"\n\
             file = \"{file}\"\nbytes = 3\nsha256 = \"{sha}\"\nlicence = \"MIT\"\n\
             source_page = \"https://huggingface.co/a/b\"\n"
        )
    };
    let sha = "a".repeat(64);
    let read = |text: String| manifest::models(&text, ModelSet::Full, Path::new(r"C:\m"));
    assert!(read(entry("ok", "ok.gguf", &sha)).is_ok());
    for (name, file, sha) in [
        ("../up", "ok.gguf", sha.as_str()),
        ("ok", r"..\up.gguf", sha.as_str()),
        ("ok", "a/b.gguf", sha.as_str()),
        ("ok", "a..b", sha.as_str()),
        ("ok", "ok.gguf", "pin-after-first-download"),
        ("ok", "ok.gguf", ""),
    ] {
        assert!(read(entry(name, file, sha)).is_err(), "{name} {file} {sha}");
    }
}

// ---- where it may come from -------------------------------------------------------------------

#[test]
fn only_the_publishers_over_https_and_their_own_file_hosts() {
    let rules = Rules::for_set(ModelSet::Speech);
    let url = |s: &str| -> reqwest::Url { s.parse().unwrap() };
    for ok in ["https://huggingface.co/a", "https://github.com/a"] {
        assert!(rules.start_allowed(&url(ok)), "{ok}");
    }
    for no in [
        "http://huggingface.co/a",
        "https://example.com/a",
        "https://huggingface.co.example.com/a",
        "http://127.0.0.1/a",
        "https://cdn-lfs.hf.co/a",
    ] {
        assert!(!rules.start_allowed(&url(no)), "{no}");
    }
    for ok in [
        "https://cdn-lfs.hf.co/a",
        "https://us.aws.cdn.hf.co/a",
        "https://release-assets.githubusercontent.com/a",
        "https://objects.githubusercontent.com/a",
        "https://huggingface.co/a",
    ] {
        assert!(rules.hop_allowed(&url(ok)), "{ok}");
    }
    for no in [
        "http://cdn-lfs.hf.co/a",
        "https://hf.co.example.com/a",
        "https://evilhf.co/a",
        "https://raw.githubusercontent.com/a",
        "https://127.0.0.1/a",
    ] {
        assert!(!rules.hop_allowed(&url(no)), "{no}");
    }
}

#[tokio::test]
async fn a_redirect_elsewhere_is_refused_before_anything_is_fetched_from_it() {
    let server = stub(vec![(
        "/a",
        Answer::Redirect("http://example.invalid/a".into()),
    )]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", b"abc");
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::Refused);
    assert!(!f.path.exists() && !part(&f.path).exists());
}

#[tokio::test]
async fn an_allowed_redirect_is_followed() {
    let content = body(5_000, 1);
    let server = stub(vec![
        ("/a", Answer::Redirect("/b".into())),
        ("/b", Answer::File(content.clone())),
    ]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    assert!(get(&f).await.unwrap());
    assert_eq!(std::fs::read(&f.path).unwrap(), content);
}

// ---- one file ---------------------------------------------------------------------------------

#[tokio::test]
async fn a_file_gets_its_name_only_after_its_check() {
    let content = body(100_000, 2);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    assert!(get(&f).await.unwrap());
    assert_eq!(std::fs::read(&f.path).unwrap(), content);
    assert!(!part(&f.path).exists());
}

#[tokio::test]
async fn a_part_left_behind_is_resumed_from_where_it_stopped() {
    let content = body(100_000, 3);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    std::fs::write(part(&f.path), &content[..40_000]).unwrap();
    assert!(get(&f).await.unwrap());
    assert_eq!(std::fs::read(&f.path).unwrap(), content);
    assert_eq!(
        server.requests(),
        [("/a".to_string(), Some("bytes=40000-".to_string()))]
    );
}

#[tokio::test]
async fn a_server_that_sends_it_all_again_starts_the_file_over() {
    let content = body(50_000, 4);
    let server = stub(vec![("/a", Answer::NoRange(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    std::fs::write(part(&f.path), &content[..10_000]).unwrap();
    assert!(get(&f).await.unwrap());
    assert_eq!(std::fs::read(&f.path).unwrap(), content);
}

#[tokio::test]
async fn a_wrong_file_is_deleted_and_never_takes_the_name() {
    let content = body(20_000, 5);
    let server = stub(vec![("/a", Answer::File(body(20_000, 6)))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::BadFile);
    assert!(!f.path.exists() && !part(&f.path).exists());
}

#[tokio::test]
async fn more_bytes_than_the_file_has_are_not_written_out() {
    let content = body(10_000, 7);
    let server = stub(vec![("/a", Answer::File(body(3_000_000, 7)))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::BadFile);
    assert!(!f.path.exists() && !part(&f.path).exists());
}

#[tokio::test]
async fn a_connection_that_closes_early_keeps_the_part_for_next_time() {
    let content = body(100_000, 8);
    let server = stub(vec![("/a", Answer::Short(content.clone(), 30_000))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::Offline);
    assert!(!f.path.exists());
    let kept = std::fs::read(part(&f.path)).unwrap();
    assert!(kept.len() <= 30_000 && content.starts_with(&kept));
}

#[tokio::test]
async fn a_server_that_says_no_is_reported_as_such() {
    let server = stub(vec![("/a", Answer::Status(503))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", b"abc");
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::Refused);
}

#[tokio::test]
async fn a_server_that_is_busy_does_not_cost_what_already_came() {
    let content = body(100_000, 23);
    for code in [403, 429, 503] {
        let server = stub(vec![("/a", Answer::Status(code))]);
        let dir = tempfile::TempDir::new().unwrap();
        let f = file(&server, dir.path(), "a", &content);
        std::fs::write(part(&f.path), &content[..40_000]).unwrap();
        assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::Refused);
        assert_eq!(std::fs::read(part(&f.path)).unwrap(), content[..40_000]);
    }
}

/// Asked the same way again it would fail the same way for ever.
#[tokio::test]
async fn a_part_the_server_cannot_continue_is_dropped() {
    let content = body(100_000, 24);
    let server = stub(vec![("/a", Answer::File(content[..10_000].to_vec()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    std::fs::write(part(&f.path), &content[..40_000]).unwrap();
    assert_eq!(get(&f).await.unwrap_err().reason, DownloadFail::Refused);
    assert!(!part(&f.path).exists());
}

#[tokio::test]
async fn a_pause_stops_the_file_and_keeps_what_came() {
    let content = body(3_000_000, 9);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let f = file(&server, dir.path(), "a", &content);
    let pause = AtomicBool::new(false);
    let done = fetch_file(&client(), &Rules::loopback(), &f, &pause, &mut |_| {
        pause.store(true, Ordering::SeqCst)
    })
    .await
    .unwrap();
    assert!(!done);
    assert!(!f.path.exists());
    let kept = std::fs::read(part(&f.path)).unwrap();
    assert!(!kept.is_empty() && kept.len() < content.len() && content.starts_with(&kept));
}

// ---- a whole set ------------------------------------------------------------------------------

#[tokio::test]
async fn a_set_is_downloaded_once_and_a_second_run_asks_for_nothing() {
    let (one, two) = (body(70_000, 10), body(30_000, 11));
    let server = stub(vec![
        ("/one", Answer::File(one.clone())),
        ("/two", Answer::File(two.clone())),
    ]);
    let dir = tempfile::TempDir::new().unwrap();
    let parts = dir.path().join("m2").join("folder");
    let models = [
        model("m1", vec![file(&server, dir.path(), "one", &one)], None),
        model("m2", vec![file(&server, &parts, "two", &two)], None),
    ];
    let (end, seen) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!((end.state, end.reason), (DownloadState::Done, None));
    assert_eq!((end.done_bytes, end.total_bytes), (100_000, 100_000));
    assert_eq!(seen.last(), Some(&end));
    assert!(seen.iter().any(|p| p.state == DownloadState::Checking));
    let done: Vec<u64> = seen.iter().map(|p| p.done_bytes).collect();
    assert!(done.windows(2).all(|w| w[0] <= w[1]), "{done:?}");
    assert_eq!(std::fs::read(parts.join("two")).unwrap(), two);
    let asked = server.requests().len();
    assert_eq!(
        go(&models, dir.path(), u64::MAX).await.0.state,
        DownloadState::Done
    );
    assert_eq!(server.requests().len(), asked);
}

#[tokio::test]
async fn a_file_already_there_but_wrong_is_fetched_again() {
    let content = body(10_000, 12);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let models = [model(
        "m",
        vec![file(&server, dir.path(), "a", &content)],
        None,
    )];
    std::fs::write(dir.path().join("a"), body(10_000, 13)).unwrap();
    assert_eq!(
        go(&models, dir.path(), u64::MAX).await.0.state,
        DownloadState::Done
    );
    assert_eq!(std::fs::read(dir.path().join("a")).unwrap(), content);
}

#[tokio::test]
async fn too_little_room_is_said_before_anything_is_fetched() {
    let content = body(10_000, 14);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let models = [model(
        "m",
        vec![file(&server, dir.path(), "a", &content)],
        None,
    )];
    let (end, _) = go(&models, dir.path(), 1_000).await;
    assert_eq!(
        (end.state, end.reason),
        (DownloadState::Failed, Some(DownloadFail::NoSpace))
    );
    assert!(server.requests().is_empty());
}

/// fetch-models.ps1 holds the same lock, so the two never write one folder at once.
#[cfg(windows)]
#[tokio::test]
async fn a_folder_the_script_is_filling_is_left_alone() {
    use std::os::windows::fs::OpenOptionsExt;
    let content = body(10_000, 15);
    let server = stub(vec![("/a", Answer::File(content.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let models = [model(
        "m",
        vec![file(&server, dir.path(), "a", &content)],
        None,
    )];
    let _held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.path().join(".fetch-models.lock"))
        .unwrap();
    let (end, _) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!(
        (end.state, end.reason),
        (DownloadState::Failed, Some(DownloadFail::Busy))
    );
    assert!(server.requests().is_empty());
}

#[cfg(windows)]
#[tokio::test]
async fn an_archive_is_checked_then_unpacked_whole() {
    let source = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(source.path().join("top")).unwrap();
    std::fs::write(source.path().join("top").join("inner.txt"), b"inside").unwrap();
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\tar.exe");
    let made = std::process::Command::new(tar)
        .args(["-cjf", "a.tar.bz2", "top"])
        .current_dir(source.path())
        .status()
        .unwrap();
    assert!(made.success());
    let archive = std::fs::read(source.path().join("a.tar.bz2")).unwrap();
    let server = stub(vec![("/a.tar.bz2", Answer::File(archive.clone()))]);
    let dir = tempfile::TempDir::new().unwrap();
    let out = dir.path().join("m");
    let models = [model(
        "m",
        vec![file(&server, dir.path(), "a.tar.bz2", &archive)],
        Some(out.clone()),
    )];
    let (end, seen) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!((end.state, end.reason), (DownloadState::Done, None));
    assert!(seen.iter().any(|p| p.state == DownloadState::Unpacking));
    assert_eq!(
        std::fs::read(out.join("top").join("inner.txt")).unwrap(),
        b"inside"
    );
    assert!(!dir.path().join("m.tmp").exists());
    // Unpacked already: nothing is asked for again.
    let asked = server.requests().len();
    assert_eq!(
        go(&models, dir.path(), u64::MAX).await.0.state,
        DownloadState::Done
    );
    assert_eq!(server.requests().len(), asked);
}

#[test]
fn the_plan_counts_what_is_there_and_what_is_left() {
    let dir = tempfile::TempDir::new().unwrap();
    let server = stub(vec![]);
    let (have, half) = (body(4_000, 16), body(6_000, 17));
    let models = [
        model("have", vec![file(&server, dir.path(), "have", &have)], None),
        model("half", vec![file(&server, dir.path(), "half", &half)], None),
    ];
    std::fs::write(dir.path().join("have"), &have).unwrap();
    std::fs::write(part(&dir.path().join("half")), &half[..1_000]).unwrap();
    let p = plan(ModelSet::Speech, &models, dir.path(), Some(10));
    assert_eq!((p.total_bytes, p.left_bytes), (10_000, 5_000));
    assert_eq!(
        p.models.iter().map(|m| m.present).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(p.need_bytes >= 5_000 && p.free_bytes == Some(10));
    assert!(!p.space_enough);
    assert_eq!(p.download.state, DownloadState::Idle);
    let unknown = plan(ModelSet::Speech, &models, dir.path(), None);
    assert_eq!(unknown.free_bytes, None);
    assert!(unknown.space_enough, "not known is not too little");
    let roomy = plan(ModelSet::Speech, &models, dir.path(), Some(u64::MAX));
    assert!(roomy.space_enough);
}

/// The writing models need their own memory, the 1.5 GB they leave free and room for Windows.
#[test]
fn an_8_gb_pc_is_not_offered_the_writing_models_and_a_16_gb_one_is() {
    let need = 6_400_000_000;
    assert!(memory_enough(Some(17_000_000_000), need));
    assert!(memory_enough(Some(12_700_000_000), need));
    assert!(!memory_enough(Some(8_500_000_000), need));
    assert!(!memory_enough(None, need));
}

// ---- speech first -----------------------------------------------------------------------------

#[tokio::test]
async fn dictation_is_ready_before_the_writing_model_is_asked_for() {
    let (speech, writing) = (body(50_000, 27), body(60_000, 28));
    let server = stub(vec![
        ("/s", Answer::File(speech.clone())),
        ("/w", Answer::File(writing.clone())),
    ]);
    let dir = tempfile::TempDir::new().unwrap();
    let mut models = [
        model("s", vec![file(&server, dir.path(), "s", &speech)], None),
        model("w", vec![file(&server, dir.path(), "w", &writing)], None),
    ];
    models[0].speech = true;
    let pause = AtomicBool::new(false);
    let mut first_ready = None;
    let end = run(
        &models,
        dir.path(),
        &Rules::loopback(),
        &pause,
        &|_| u64::MAX,
        &mut |p| {
            if p.speech_ready && first_ready.is_none() {
                first_ready = Some((p.done_bytes, server.requests().len()));
            }
        },
    )
    .await;
    assert_eq!(first_ready, Some((50_000, 1)));
    assert!(end.speech_ready && end.state == DownloadState::Done);
}

#[tokio::test]
async fn speech_stays_ready_when_the_writing_model_fails() {
    let speech = body(50_000, 29);
    let server = stub(vec![
        ("/s", Answer::File(speech.clone())),
        ("/w", Answer::Status(503)),
    ]);
    let dir = tempfile::TempDir::new().unwrap();
    let mut models = [
        model("s", vec![file(&server, dir.path(), "s", &speech)], None),
        model("w", vec![file(&server, dir.path(), "w", b"abc")], None),
    ];
    models[0].speech = true;
    let (end, _) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!(end.state, DownloadState::Failed);
    assert!(end.speech_ready);
    // With nothing of speech in the set, it is never said to be ready.
    let (end, seen) = go(&models[1..], dir.path(), u64::MAX).await;
    assert!(!end.speech_ready && seen.iter().all(|p| !p.speech_ready));
}

// ---- the agent's program ----------------------------------------------------------------------

fn integrity(body: &[u8]) -> String {
    let digest = Sha512::digest(body);
    format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}

/// One package of the pin: where it is, what it must hash to, and the file taken from it.
struct Package<'a> {
    url: &'a str,
    integrity: &'a str,
    file: &'a str,
    tgz: usize,
    content: &'a [u8],
}

fn pin(version: &str, program: &Package, sdk: &Package) -> String {
    let keys = |prefix: &str, p: &Package| {
        format!(
            "{prefix}url = \"{}\"\n{prefix}integrity = \"{}\"\n{prefix}download_bytes = {}\n\
             {prefix}file = \"{}\"\n{prefix}bytes = {}\n{prefix}sha256 = \"{}\"\n",
            p.url,
            p.integrity,
            p.tgz,
            p.file,
            p.content.len(),
            hex(p.content)
        )
    };
    format!(
        "version = \"{version}\"\n{}{}source_page = \"https://www.npmjs.com/package/x\"\n\
         terms = \"https://example.invalid/terms\"\n",
        keys("", program),
        keys("sdk_", sdk)
    )
}

#[test]
fn the_agent_set_is_the_pinned_program_from_npm_only() {
    let dir = Path::new(r"C:\m");
    let set = built_in(ModelSet::Agent, dir);
    assert_eq!(set.len(), 2);
    let mut folders = Vec::new();
    for (model, name) in set.iter().zip(["claude.exe", "sdk.mjs"]) {
        let (file, member) = (&model.files[0], model.member.as_ref().unwrap());
        assert!(
            file.url.starts_with("https://registry.npmjs.org/"),
            "{}",
            file.url
        );
        assert!(matches!(file.hash, Hash::Sha512(_)));
        assert_eq!(member.path.file_name().unwrap(), name);
        assert_eq!(member.path.parent(), file.path.parent());
        assert!(member.path.starts_with(dir.join("agent-program")));
        folders.push(member.path.parent().unwrap());
    }
    assert_eq!(folders[0], folders[1], "one folder for this version");
    assert_ne!(set[0].files[0].path, set[1].files[0].path);

    let npm: reqwest::Url = set[0].files[0].url.parse().unwrap();
    let hugging: reqwest::Url = "https://huggingface.co/a".parse().unwrap();
    let agent = Rules::for_set(ModelSet::Agent);
    assert!(agent.start_allowed(&npm) && agent.hop_allowed(&npm));
    assert!(!agent.start_allowed(&hugging) && !agent.hop_allowed(&hugging));
    let full = Rules::for_set(ModelSet::Full);
    assert!(!full.start_allowed(&npm) && !full.hop_allowed(&npm));
}

#[test]
fn a_pin_that_could_write_elsewhere_or_skip_the_check_is_refused() {
    let good = integrity(b"tgz");
    let read = |version: &str, file: &str, integrity: &str| {
        let package = |file, integrity| Package {
            url: "https://registry.npmjs.org/x/-/x-1.tgz",
            integrity,
            file,
            tgz: 3,
            content: b"abc",
        };
        // Each of the two packages is checked: the bad value in one, then in the other.
        let fine = package("package/sdk.mjs", good.as_str());
        let dir = Path::new(r"C:\m");
        let first = manifest::agent(&pin(version, &package(file, integrity), &fine), dir);
        let second = manifest::agent(&pin(version, &fine, &package(file, integrity)), dir);
        assert_eq!(
            first.is_ok(),
            second.is_ok(),
            "{version} {file} {integrity}"
        );
        first
    };
    assert!(read("0.3.1", "package/claude.exe", &good).is_ok());
    for (version, file, integrity) in [
        ("../up", "package/claude.exe", good.as_str()),
        ("0.3.1", "package/../claude.exe", good.as_str()),
        ("0.3.1", "/claude.exe", good.as_str()),
        ("0.3.1", "package/claude.exe", "sha1-abcd"),
        ("0.3.1", "package/claude.exe", "sha512-short"),
    ] {
        assert!(
            read(version, file, integrity).is_err(),
            "{version} {file} {integrity}"
        );
    }
}

/// A package as npm serves it: `package/<name>` beside a file nobody asked for.
#[cfg(windows)]
fn packed(name: &str, content: &[u8]) -> Vec<u8> {
    let source = tempfile::TempDir::new().unwrap();
    let top = source.path().join("package");
    std::fs::create_dir(&top).unwrap();
    std::fs::write(top.join(name), content).unwrap();
    std::fs::write(top.join("other.txt"), b"not wanted").unwrap();
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\tar.exe");
    let made = std::process::Command::new(tar)
        .args(["-czf", "p.tgz", "package"])
        .current_dir(source.path())
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read(source.path().join("p.tgz")).unwrap()
}

/// The stub serving both packages, and the set of a pin that expects `program` and `sdk`.
#[cfg(windows)]
fn served(program: (&[u8], &[u8]), sdk: &[u8], dir: &Path) -> (Stub, Vec<Model>) {
    let (sent, expected) = program;
    let (first, second) = (packed("claude.exe", sent), packed("sdk.mjs", sdk));
    let server = stub(vec![
        ("/p.tgz", Answer::File(first.clone())),
        ("/s.tgz", Answer::File(second.clone())),
    ]);
    let urls = (
        format!("{}/p.tgz", server.base),
        format!("{}/s.tgz", server.base),
    );
    let (one, two) = (integrity(&first), integrity(&second));
    let text = pin(
        "0.3.1",
        &Package {
            url: &urls.0,
            integrity: &one,
            file: "package/claude.exe",
            tgz: first.len(),
            content: expected,
        },
        &Package {
            url: &urls.1,
            integrity: &two,
            file: "package/sdk.mjs",
            tgz: second.len(),
            content: sdk,
        },
    );
    let models = manifest::agent(&text, dir).unwrap();
    (server, models)
}

#[cfg(windows)]
fn left_in(folder: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[cfg(windows)]
#[tokio::test]
async fn only_the_pinned_files_are_taken_out_of_the_packages_once_they_are_checked() {
    let (program, sdk) = (body(40_000, 18), body(9_000, 21));
    let dir = tempfile::TempDir::new().unwrap();
    let (server, models) = served((&program, &program), &sdk, dir.path());
    let (end, seen) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!((end.state, end.reason), (DownloadState::Done, None));
    assert!(seen.iter().any(|p| p.state == DownloadState::Unpacking));
    let folder = dir.path().join("agent-program").join("0.3.1");
    assert_eq!(std::fs::read(folder.join("claude.exe")).unwrap(), program);
    assert_eq!(std::fs::read(folder.join("sdk.mjs")).unwrap(), sdk);
    assert_eq!(
        left_in(&folder),
        ["claude.exe", "sdk.mjs"],
        "the packages and the .tmp folders are gone"
    );
    let asked = server.requests().len();
    assert_eq!(
        go(&models, dir.path(), u64::MAX).await.0.state,
        DownloadState::Done
    );
    assert_eq!(server.requests().len(), asked);
    let p = plan(ModelSet::Agent, &models, dir.path(), Some(0));
    assert_eq!((p.left_bytes, p.need_bytes), (0, 0));
}

#[cfg(windows)]
#[tokio::test]
async fn a_program_that_is_not_the_pinned_one_never_takes_its_name() {
    let dir = tempfile::TempDir::new().unwrap();
    let sent = body(40_000, 19);
    let (server, models) = served((&sent, &body(40_000, 20)), &body(9_000, 22), dir.path());
    let (end, _) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!(
        (end.state, end.reason),
        (DownloadState::Failed, Some(DownloadFail::BadFile))
    );
    let folder = dir.path().join("agent-program").join("0.3.1");
    assert!(!folder.join("claude.exe").exists());
    // The wrong package is gone, and nothing after it was fetched.
    assert!(left_in(&folder).is_empty(), "{:?}", left_in(&folder));
    assert_eq!(server.requests().len(), 1);
}

/// The package passed its check, so it is the unpacking that failed (a full disk, a virus scanner):
/// downloading it again would not help.
#[cfg(windows)]
#[tokio::test]
async fn a_package_that_would_not_unpack_is_not_downloaded_again() {
    let program = body(40_000, 25);
    let dir = tempfile::TempDir::new().unwrap();
    let (server, mut models) = served((&program, &program), &body(9_000, 26), dir.path());
    models[0].member.as_mut().unwrap().inside = "package/missing.exe".into();
    let (end, _) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!(
        (end.state, end.reason),
        (DownloadState::Failed, Some(DownloadFail::BadFile))
    );
    let folder = dir.path().join("agent-program").join("0.3.1");
    assert_eq!(left_in(&folder), ["program.tgz"]);
    let asked = server.requests().len();
    let (again, _) = go(&models, dir.path(), u64::MAX).await;
    assert_eq!(again.state, DownloadState::Failed);
    assert_eq!(server.requests().len(), asked);
}

// ---- the Meet extension -----------------------------------------------------------------------

#[test]
fn the_extension_is_copied_whole_and_brought_up_to_date() {
    let from = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(from.path().join("sub")).unwrap();
    std::fs::write(from.path().join("manifest.json"), b"new").unwrap();
    std::fs::write(from.path().join("sub").join("a.js"), b"a").unwrap();
    let to = tempfile::TempDir::new().unwrap();
    let to = to.path().join("Tellwright-meet-extension");
    super::extension::copy_to(from.path(), &to).unwrap();
    std::fs::write(to.join("manifest.json"), b"old").unwrap();
    super::extension::copy_to(from.path(), &to).unwrap();
    assert_eq!(std::fs::read(to.join("manifest.json")).unwrap(), b"new");
    assert_eq!(std::fs::read(to.join("sub").join("a.js")).unwrap(), b"a");
}
