//! The live agent test's download step: the app's own engine fetches the agent's program into a temp
//! folder, once, through a tunnel on this PC that pauses it, cuts it off and counts its bytes. Then the
//! engine is given a tampered copy to refuse. Run by scripts/checks/agent-live.ps1 only.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

use whisper_core::models_download::{
    self as engine, fetch, fetch::Rules, manifest, DownloadFail, DownloadState, ModelSet,
    ModelsDownload,
};

const MB: u64 = 1_000_000;
const OFF: u64 = u64::MAX;

struct Tunnel {
    received: AtomicU64,
    opened: AtomicU64,
    pause_at: AtomicU64,
    cut_at: AtomicU64,
    pause: AtomicBool,
}

/// A CONNECT proxy for npm's registry alone; its address.
fn serve(t: Arc<Tunnel>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let t = t.clone();
            std::thread::spawn(move || carry(client, &t));
        }
    });
    url
}

fn carry(mut client: TcpStream, t: &Tunnel) -> Option<()> {
    let mut head = Vec::new();
    let mut byte = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut byte).ok()?;
        head.push(byte[0]);
    }
    if !head.starts_with(b"CONNECT registry.npmjs.org:443 ") {
        client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").ok()?;
        return None;
    }
    let mut server = TcpStream::connect("registry.npmjs.org:443").ok()?;
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .ok()?;
    t.opened.fetch_add(1, SeqCst);
    let (mut up_from, mut up_to) = (client.try_clone().ok()?, server.try_clone().ok()?);
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut up_from, &mut up_to);
    });
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = server.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        let total = t.received.fetch_add(n as u64, SeqCst) + n as u64;
        if total >= t.cut_at.load(SeqCst) {
            t.cut_at.store(OFF, SeqCst);
            break;
        }
        client.write_all(&chunk[..n]).ok()?;
        if total >= t.pause_at.load(SeqCst) {
            t.pause_at.store(OFF, SeqCst);
            t.pause.store(true, SeqCst);
        }
    }
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
    Some(())
}

fn run(t: &Tunnel, dir: &Path, pause_to_unpack: bool) -> ModelsDownload {
    let models = manifest::of(ModelSet::Agent, dir).expect("the program's pin");
    t.pause.store(false, SeqCst);
    let end = tauri::async_runtime::block_on(engine::run(
        &models,
        dir,
        &Rules::for_set(ModelSet::Agent),
        &t.pause,
        &|folder| engine::free_bytes(folder).unwrap_or(u64::MAX),
        &mut |at| {
            let unseen = t.opened.load(SeqCst) == 0 && at.done_bytes > 5 * MB;
            if unseen || (pause_to_unpack && at.state == DownloadState::Unpacking) {
                t.pause.store(true, SeqCst);
            }
        },
    ));
    println!(
        "  -> {:?} {:?}, {} of {} bytes; {} received through the tunnel",
        end.state,
        end.reason,
        end.done_bytes,
        end.total_bytes,
        t.received.load(SeqCst)
    );
    end
}

fn no_mismatch(end: &ModelsDownload) {
    assert_ne!(
        end.reason,
        Some(DownloadFail::BadFile),
        "HASH MISMATCH on the downloaded file: stop and report it"
    );
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

#[test]
#[ignore = "downloads the agent's program; scripts/checks/agent-live.ps1 runs it"]
fn fetch_the_agents_program_once_with_a_pause_a_cut_and_the_hash_check() {
    let dir = PathBuf::from(
        std::env::var_os("TELLWRIGHT_LIVE_MODELS").expect("TELLWRIGHT_LIVE_MODELS is not set"),
    );
    assert!(
        dir.to_string_lossy().contains("tellwright-agent-live-"),
        "only into the live test's own temp folder"
    );
    let t = Arc::new(Tunnel {
        received: AtomicU64::new(0),
        opened: AtomicU64::new(0),
        pause_at: AtomicU64::new(OFF),
        cut_at: AtomicU64::new(OFF),
        pause: AtomicBool::new(false),
    });
    // The app's client takes the system's proxy, and these variables first.
    std::env::set_var("HTTPS_PROXY", serve(t.clone()));
    std::env::remove_var("NO_PROXY");

    let models = manifest::of(ModelSet::Agent, &dir).expect("the program's pin");
    let archive = models[0].files[0].clone();
    let part = fetch::part_of(&archive.path);
    let published: u64 = models.iter().flat_map(|m| &m.files).map(|f| f.bytes).sum();

    if part.exists() || archive.path.exists() || models.iter().any(|m| m.present()) {
        println!("part of it is here already: finishing it; pause and cut not tested");
        let end = run(&t, &dir, false);
        no_mismatch(&end);
        assert_eq!(end.state, DownloadState::Done, "{:?}", end.reason);
        return;
    }

    println!("1. pause at about 40 MB");
    t.pause_at.store(40 * MB, SeqCst);
    let end = run(&t, &dir, false);
    assert!(
        t.opened.load(SeqCst) > 0,
        "the download didn't use the tunnel"
    );
    assert_eq!(end.state, DownloadState::Paused, "{:?}", end.reason);
    let first = size(&part);
    assert!(first > 0 && first < archive.bytes, "kept part: {first}");
    println!("  kept {first} bytes");

    println!("2. resume, and cut the connection about 60 MB later");
    t.cut_at.store(t.received.load(SeqCst) + 60 * MB, SeqCst);
    let end = run(&t, &dir, false);
    assert_eq!(end.state, DownloadState::Failed);
    assert_eq!(end.reason, Some(DownloadFail::Offline));
    let second = size(&part);
    assert!(
        second > first && second < archive.bytes,
        "kept part: {second}"
    );
    println!("  kept {second} bytes");

    println!("3. resume to the end of the archive, pause before unpacking");
    let end = run(&t, &dir, true);
    no_mismatch(&end);
    assert_eq!(end.state, DownloadState::Paused, "{:?}", end.reason);
    assert_eq!(
        size(&archive.path),
        archive.bytes,
        "the whole archive, under its name"
    );
    println!("  the archive, fetched in three pieces, passed its SHA-512");
    let mut tampered = std::fs::read(&archive.path).expect("the archive");
    let middle = tampered.len() / 2;
    tampered[middle] ^= 1;

    println!("4. finish: unpack, then the SDK's archive");
    let end = run(&t, &dir, false);
    no_mismatch(&end);
    assert_eq!(end.state, DownloadState::Done, "{:?}", end.reason);
    let received = t.received.load(SeqCst);
    println!("  published size {published}, received {received} (with TLS and re-asked bytes)");
    assert!(
        received < published + 25 * MB,
        "something was fetched twice"
    );

    println!(
        "5. the same archive with one bit changed, in a second folder: refused, nothing asked"
    );
    let other = dir.with_file_name("hash-check");
    let others = manifest::of(ModelSet::Agent, &other).expect("the program's pin");
    let bad = fetch::part_of(&others[0].files[0].path);
    std::fs::create_dir_all(bad.parent().expect("a folder")).expect("made");
    std::fs::write(&bad, tampered).expect("written");
    let opened = t.opened.load(SeqCst);
    let end = run(&t, &other, false);
    assert_eq!(end.state, DownloadState::Failed);
    assert_eq!(
        end.reason,
        Some(DownloadFail::BadFile),
        "the tampered copy was taken"
    );
    assert!(
        !bad.exists() && !others[0].present(),
        "the tampered copy stayed"
    );
    assert_eq!(
        t.opened.load(SeqCst),
        opened,
        "the check asked the registry again"
    );
}
