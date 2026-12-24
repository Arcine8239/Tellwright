//! The Node sidecar's process: found on PATH, started with work mode under an environment built
//! here (never inherited), and stopped with it after its jobs are saved.

use crossbeam_channel::Receiver;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use super::host::Link;
use super::protocol::{encode, parse_line, FromSidecar, ToSidecar};

/// How long the sidecar gets to save its jobs after its stdin closes, before it is killed. The
/// sidecar itself waits up to 15 s for running jobs to pause.
pub const STOP_GRACE: Duration = Duration::from_secs(20);

/// What the icon says when there is no Node.
pub const NODE_MISSING: &str = "Node not found";
/// Shown when this install has no sidecar files (neither the bundle nor a dev checkout).
pub const AGENT_MISSING: &str =
    "The agent's files are missing from this install. Reinstall Tellwright.";
/// The sidecar bundled into one file (app/ai/agent: `npm run bundle` writes dist/main.mjs).
pub const BUNDLED_ENTRY: &str = "main.mjs";

/// How to start the sidecar.
#[derive(Debug, Clone)]
pub struct Launch {
    pub node: PathBuf,
    pub script: PathBuf,
    pub data: PathBuf,
    pub env: Vec<(String, String)>,
}

/// `node.exe` (or `node`) in one of `path`'s folders.
pub fn find_node(path: &OsStr) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

/// The sidecar's whole environment. `ANTHROPIC_API_KEY` only when the user set the key, and
/// `BROWSEROS_MCP_URL` only when they pointed it somewhere.
pub fn env_for(
    path: &OsStr,
    system_root: &OsStr,
    temp: &OsStr,
    key: Option<&str>,
    token: &str,
    browseros: Option<&str>,
) -> Vec<(String, String)> {
    let s = |v: &OsStr| v.to_string_lossy().into_owned();
    let mut env = vec![
        ("PATH".to_string(), s(path)),
        ("SYSTEMROOT".to_string(), s(system_root)),
        ("TEMP".to_string(), s(temp)),
        ("TMP".to_string(), s(temp)),
        ("WHISPER_MCP_TOKEN".to_string(), token.to_string()),
    ];
    if let Some(k) = key.filter(|k| !k.is_empty()) {
        env.push(("ANTHROPIC_API_KEY".to_string(), k.to_string()));
    }
    if let Some(u) = browseros.filter(|u| !u.is_empty()) {
        env.push(("BROWSEROS_MCP_URL".to_string(), u.to_string()));
    }
    env
}

/// A fresh per-run token for the whisper MCP server: 256 random bits, as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The running sidecar process.
// shortcut: not yet in t6's job-object supervisor (D1-RUNTIME, t6 Task 3), so a hard crash of the
// app can leave it running until its stdin closes; move `start` onto `Supervisor::spawn` when it lands.
pub struct Sidecar {
    child: Child,
}

/// Writes to the sidecar's stdin. Dropping it closes stdin, which tells the sidecar to stop.
pub struct StdinLink(ChildStdin);

impl Link for StdinLink {
    fn send(&mut self, msg: &ToSidecar) -> anyhow::Result<()> {
        self.0.write_all(encode(msg).as_bytes())?;
        self.0.flush()?;
        Ok(())
    }
}

impl Sidecar {
    /// Starts it. `secret` (the API key) is scrubbed from anything it prints to stderr.
    pub fn start(
        l: &Launch,
        secret: Option<String>,
    ) -> anyhow::Result<(Sidecar, StdinLink, Receiver<FromSidecar>)> {
        let mut cmd = Command::new(&l.node);
        // Only the script and the data folder go on argv; the key and token travel in the environment.
        cmd.arg(&l.script)
            .arg("--data")
            .arg(&l.data)
            .current_dir(&l.data)
            .env_clear()
            .envs(l.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        std::fs::create_dir_all(&l.data)?;
        let mut child = cmd.spawn().map_err(|e| {
            anyhow::anyhow!("starting the agent sidecar with {}: {e}", l.node.display())
        })?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::Builder::new()
            .name("agent-sidecar-out".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if let Some(msg) = parse_line(&line) {
                        if tx.send(msg).is_err() {
                            break;
                        }
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("agent-sidecar-err".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(mut line) = line else { break };
                    if let Some(k) = secret.as_deref().filter(|k| !k.is_empty()) {
                        line = line.replace(k, "[key]");
                    }
                    log::warn!(
                        "agent sidecar: {}",
                        line.chars().take(500).collect::<String>()
                    );
                }
            })?;
        Ok((Sidecar { child }, StdinLink(stdin), rx))
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Waits up to `grace` for the process to exit (its stdin must already be closed), then kills it.
    /// True if it exited by itself.
    pub fn stop(mut self, grace: Duration) -> bool {
        let until = Instant::now() + grace;
        while Instant::now() < until {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // Never leave the process behind: `stop` already reaped it, else kill it now.
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The sidecar's folder: `$env:WHISPER_AGENT_DIR`, else `agent` next to the app (the installer bundles
/// it there, t6-22), else (debug builds only) the repo's `app/ai/agent`. A debug build run from
/// cargo's target folder takes the repo's source first: `agent` there is only tauri-build's copy.
pub fn agent_dir(env: Option<&OsStr>, exe_dir: &Path) -> PathBuf {
    agent_dir_in(env, exe_dir, dev_agent_dir())
}

/// The rule, with the dev checkout passed in. Without one (release builds) a missing `agent` folder
/// stays the install's own path, so the start fails as AGENT_MISSING instead of reaching the build PC.
fn agent_dir_in(env: Option<&OsStr>, exe_dir: &Path, dev: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = env.filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    // The bundle's own file, not just the folder: a dev build's target folder gets an empty `agent`
    // (tauri copies the resource folder even before `npm run bundle` has filled it).
    let bundled = exe_dir.join("agent");
    // In cargo's target folder (it has `.fingerprint`), `agent` is a copy of the last `npm run bundle`
    // and can be older than the source (vc-t6-22-L2).
    let in_target = exe_dir.join(".fingerprint").is_dir();
    let source = |d: &PathBuf| d.join("src").join("main.ts").is_file();
    if let Some(dir) = dev.as_ref().filter(|d| in_target && source(d)) {
        return dir.clone();
    }
    if bundled.join(BUNDLED_ENTRY).is_file() {
        return bundled;
    }
    dev.unwrap_or(bundled)
}

/// The repo's sidecar folder, compiled into debug builds only: a release binary carries no build-PC path.
fn dev_agent_dir() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/agent"))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The script to run in `dir`: the bundled `main.mjs` (an install), else `src/main.ts` (a dev checkout;
/// Node runs TypeScript directly). `None` when neither is there.
pub fn agent_entry(dir: &Path) -> Option<PathBuf> {
    [dir.join(BUNDLED_ENTRY), dir.join("src").join("main.ts")]
        .into_iter()
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::ffi::OsString;

    fn fake_script() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_sidecar.mjs")
    }

    fn node() -> PathBuf {
        find_node(&std::env::var_os("PATH").unwrap())
            .expect("Node is installed on this PC (approved build tool)")
    }

    #[test]
    fn find_node_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "node.exe" } else { "node" };
        std::fs::write(dir.path().join(exe), b"").unwrap();
        let path = std::env::join_paths([empty.path(), dir.path()]).unwrap();
        assert_eq!(find_node(&path), Some(dir.path().join(exe)));
        assert_eq!(
            find_node(&std::env::join_paths([empty.path()]).unwrap()),
            None
        );
        assert_eq!(find_node(OsStr::new("")), None);
    }

    #[test]
    fn env_is_minimal() {
        let env = env_for(
            OsStr::new("C:\\p"),
            OsStr::new("C:\\Windows"),
            OsStr::new("C:\\t"),
            None,
            "ab12",
            None,
        );
        let keys: BTreeSet<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            BTreeSet::from(["PATH", "SYSTEMROOT", "TEMP", "TMP", "WHISPER_MCP_TOKEN"])
        );
        let env = env_for(
            OsStr::new("C:\\p"),
            OsStr::new("C:\\Windows"),
            OsStr::new("C:\\t"),
            Some("sk-test-123"),
            "ab12",
            Some("http://127.0.0.1:9100/mcp"),
        );
        let keys: BTreeSet<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains("ANTHROPIC_API_KEY") && keys.contains("BROWSEROS_MCP_URL"));
        assert_eq!(keys.len(), 7);
        // An empty key counts as unset.
        let env = env_for(
            OsStr::new("p"),
            OsStr::new("r"),
            OsStr::new("t"),
            Some(""),
            "ab",
            None,
        );
        assert!(!env.iter().any(|(k, _)| k == "ANTHROPIC_API_KEY"));
    }

    #[test]
    fn token_is_256_bits_of_hex() {
        let a = new_token();
        assert_eq!(a.len(), 64);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, new_token());
    }

    #[test]
    fn agent_dir_rule() {
        let exe = Path::new(r"C:\Program Files\Whisper");
        assert_eq!(
            agent_dir(Some(OsStr::new(r"D:\agent")), exe),
            PathBuf::from(r"D:\agent")
        );
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("agent")).unwrap();
        std::fs::write(tmp.path().join("agent").join(BUNDLED_ENTRY), "").unwrap();
        assert_eq!(agent_dir(None, tmp.path()), tmp.path().join("agent"));
        assert_eq!(
            agent_dir(Some(OsStr::new("")), tmp.path()),
            tmp.path().join("agent")
        );
        if cfg!(debug_assertions) {
            assert!(agent_dir(None, Path::new(r"C:\nowhere")).ends_with("ai/agent"));
        }
    }

    /// t6-22: an installed copy finds the sidecar bundled beside the exe (tauri.windows.conf.json maps
    /// app/ai/agent/dist to <install>\agent) and runs its one bundled file, even when a dev folder exists.
    #[test]
    fn a_release_layout_finds_the_bundled_agent() {
        let install = tempfile::tempdir().unwrap();
        let agent = install.path().join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(agent.join(BUNDLED_ENTRY), "").unwrap();
        let dev = Some(PathBuf::from(r"C:\repo\app\ai\agent"));
        assert_eq!(agent_dir_in(None, install.path(), dev.clone()), agent);
        assert_eq!(agent_entry(&agent), Some(agent.join(BUNDLED_ENTRY)));
        // WHISPER_AGENT_DIR still wins.
        assert_eq!(
            agent_dir_in(Some(OsStr::new(r"D:\agent")), install.path(), dev),
            PathBuf::from(r"D:\agent")
        );
    }

    /// t6-22: outside debug builds there is no repo fallback. A missing agent folder stays the install's
    /// own path (start then fails as AGENT_MISSING), never CARGO_MANIFEST_DIR on the build machine.
    #[test]
    fn no_build_machine_path_outside_debug() {
        let install = tempfile::tempdir().unwrap();
        assert_eq!(
            agent_dir_in(None, install.path(), None),
            install.path().join("agent")
        );
        assert_eq!(agent_entry(&install.path().join("agent")), None);
        assert_eq!(dev_agent_dir().is_some(), cfg!(debug_assertions));
    }

    /// An empty `agent` folder (a dev build's target, before `npm run bundle`) doesn't shadow the repo.
    #[test]
    fn an_empty_agent_folder_is_not_the_bundle() {
        let exe = tempfile::tempdir().unwrap();
        std::fs::create_dir(exe.path().join("agent")).unwrap();
        let dev = PathBuf::from(r"C:\repo\app\ai\agent");
        assert_eq!(agent_dir_in(None, exe.path(), Some(dev.clone())), dev);
    }

    /// vc-t6-22-L2: after `npm run bundle`, tauri-build copies dist into cargo's target folder. A debug
    /// build there runs the repo's source, not that copy; a staged or installed folder runs its own.
    #[test]
    fn a_build_in_cargos_target_folder_runs_the_source_not_the_copied_bundle() {
        let target = tempfile::tempdir().unwrap();
        let copied = target.path().join("agent");
        std::fs::create_dir(&copied).unwrap();
        std::fs::write(copied.join(BUNDLED_ENTRY), "").unwrap();
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src").join("main.ts"), "").unwrap();
        let dev = Some(repo.path().to_path_buf());
        // A staged build (scripts/e2e/build-e2e.ps1) has none of cargo's folders: its own bundle.
        assert_eq!(agent_dir_in(None, target.path(), dev.clone()), copied);
        std::fs::create_dir(target.path().join(".fingerprint")).unwrap();
        assert_eq!(
            agent_dir_in(None, target.path(), dev.clone()),
            repo.path(),
            "the copied bundle shadows the source"
        );
        // WHISPER_AGENT_DIR still wins, and a release build (no dev checkout) keeps the bundle.
        assert_eq!(
            agent_dir_in(Some(OsStr::new(r"D:\agent")), target.path(), dev),
            PathBuf::from(r"D:\agent")
        );
        assert_eq!(agent_dir_in(None, target.path(), None), copied);
    }

    /// A dev checkout (app/ai/agent) runs its source entry; a bundled file beside it wins.
    #[test]
    fn a_dev_checkout_runs_the_source_entry() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src").join("main.ts"), "").unwrap();
        assert_eq!(
            agent_entry(repo.path()),
            Some(repo.path().join("src").join("main.ts"))
        );
        std::fs::write(repo.path().join(BUNDLED_ENTRY), "").unwrap();
        assert_eq!(
            agent_entry(repo.path()),
            Some(repo.path().join(BUNDLED_ENTRY))
        );
    }

    fn launch(dir: &Path, key: Option<&str>, token: &str) -> Launch {
        Launch {
            node: node(),
            script: fake_script(),
            data: dir.to_path_buf(),
            env: env_for(
                &std::env::var_os("PATH").unwrap(),
                &std::env::var_os("SYSTEMROOT").unwrap_or_else(|| OsString::from(r"C:\Windows")),
                &std::env::temp_dir().into_os_string(),
                key,
                token,
                None,
            ),
        }
    }

    fn next(rx: &Receiver<FromSidecar>) -> FromSidecar {
        rx.recv_timeout(Duration::from_secs(20))
            .expect("the sidecar answered")
    }

    /// The real process path, with the fake sidecar on real Node: the environment it sees, the key
    /// and token kept off argv and out of output, a job and an approval, then a clean stop.
    #[test]
    fn real_process_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let token = new_token();
        let (proc_, mut link, rx) = Sidecar::start(
            &launch(dir.path(), Some("sk-test-123"), &token),
            Some("sk-test-123".into()),
        )
        .unwrap();
        let first = match next(&rx) {
            FromSidecar::Log { text, .. } => text,
            other => panic!("{other:?}"),
        };
        let seen: serde_json::Value = serde_json::from_str(&first).unwrap();
        let env: BTreeSet<String> = serde_json::from_value(seen["env"].clone()).unwrap();
        let expected: BTreeSet<String> = [
            "ANTHROPIC_API_KEY",
            "PATH",
            "SYSTEMROOT",
            "TEMP",
            "TMP",
            "WHISPER_MCP_TOKEN",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        // Windows may add its own per-process variables (=C: and the like); none of the parent's leak in.
        let extra: Vec<&String> = env
            .difference(&expected)
            .filter(|k| !k.starts_with('='))
            .collect();
        assert!(extra.is_empty(), "inherited: {extra:?}");
        assert!(expected.is_subset(&env), "{env:?}");
        assert_eq!(seen["key_set"], true);
        assert_eq!(seen["token_hex_chars"], 64);
        let argv = seen["argv"].to_string();
        assert!(
            !argv.contains(&token) && !argv.contains("sk-test-123"),
            "{argv}"
        );
        // The leak line comes through, but the host scrubs logs; the raw stdout line is the sidecar's.
        assert!(matches!(next(&rx), FromSidecar::Log { .. }));

        link.send(&ToSidecar::Job {
            id: "j1".into(),
            text: "x".into(),
            shortcuts: vec![],
            resume_session: None,
            budget_usd: None,
            history: vec![],
            history_cut: false,
        })
        .unwrap();
        assert_eq!(
            next(&rx),
            FromSidecar::Session {
                job: "j1".into(),
                session_id: "s-j1".into()
            }
        );
        assert!(
            matches!(next(&rx), FromSidecar::ApprovalRequest { request_id, .. } if request_id == "toolu_j1")
        );
        link.send(&ToSidecar::Approval {
            request_id: "toolu_j1".into(),
            allow: true,
        })
        .unwrap();
        assert_eq!(
            next(&rx),
            FromSidecar::Done {
                job: "j1".into(),
                result: "Clicked.".into()
            }
        );

        drop(link);
        assert!(
            proc_.stop(Duration::from_secs(10)),
            "exits by itself when stdin closes"
        );
        // The reader ends when the process does.
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_err());
    }

    #[test]
    fn a_missing_node_fails_to_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = launch(dir.path(), None, "ab");
        l.node = dir.path().join("no-node.exe");
        assert!(Sidecar::start(&l, None).is_err());
    }

    #[test]
    fn a_stuck_sidecar_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("stuck.mjs");
        std::fs::write(&script, "setInterval(() => {}, 1000);").unwrap();
        let mut l = launch(dir.path(), None, "ab");
        l.script = script;
        let (proc_, link, _rx) = Sidecar::start(&l, None).unwrap();
        drop(link);
        let t = std::time::Instant::now();
        assert!(
            !proc_.stop(Duration::from_millis(500)),
            "killed, not exited"
        );
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
