//! The Node sidecar's process: the installer's own Node (else PATH's), started with work mode under an environment built
//! here (never inherited), and stopped with it after its jobs are saved.

use crossbeam_channel::Receiver;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::File;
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
/// Shown until the app has fetched the agent's program (claude.exe and sdk.mjs), which the
/// installer leaves out.
pub const PROGRAM_MISSING: &str = "The agent's program isn't downloaded yet";
/// A fetched file isn't the pinned one, or something else sits in their folder.
pub const PROGRAM_CHANGED: &str = "The agent's program didn't pass its check. Download it again";
/// The fetched files, or their folder, couldn't be read.
pub const PROGRAM_UNREADABLE: &str = "The agent's program couldn't be checked. Try again";
/// What may sit in the program's folder: the two files, and what a download cut short leaves.
/// Windows loads a DLL from there first, and Node looks there for what a file imports. The
/// sidecar looks again before every job (app/ai/agent/src/main.ts).
const IN_PROGRAM_FOLDER: [&str; 8] = [
    "claude.exe",
    "sdk.mjs",
    "program.tgz",
    "program.tgz.part",
    "sdk.tgz",
    "sdk.tgz.part",
    "claude.exe.tmp",
    "sdk.mjs.tmp",
];
/// The agent program's pin, shared with the download (app/ai/agent/program.toml).
const PROGRAM_PIN: &str = include_str!("../../../ai/agent/program.toml");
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

/// `node.exe` (or `node`): the one the installer put beside the sidecar, else one in `path`'s folders.
pub fn find_node(agent_dir: &Path, path: &OsStr) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    std::iter::once(agent_dir.to_path_buf())
        .chain(std::env::split_paths(path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

/// Where the app fetches the agent's program: `<models>\agent-program\<version>\claude.exe`.
pub fn program_path(models: &Path) -> PathBuf {
    models
        .join("agent-program")
        .join(pinned("version"))
        .join("claude.exe")
}

/// The value program.toml gives `key`.
fn pinned(key: &str) -> &'static str {
    PROGRAM_PIN
        .lines()
        .find_map(|l| {
            l.strip_prefix(key)?
                .strip_prefix(" = \"")?
                .strip_suffix('"')
        })
        .expect("program.toml pins it")
}

/// The SHA-256 each fetched file must have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pins {
    pub program: String,
    pub sdk: String,
}

impl Pins {
    /// The ones in app/ai/agent/program.toml.
    pub fn built_in() -> Pins {
        Pins {
            program: pinned("sha256").into(),
            sdk: pinned("sdk_sha256").into(),
        }
    }
}

/// The fetched program, checked. Its two files stay open, so nothing can write, move or delete
/// them, or a folder above them, until this is dropped.
#[derive(Debug)]
pub struct Program {
    /// The real path of claude.exe, with no junction left in it.
    pub path: PathBuf,
    _files: [File; 2],
}

/// The program the sidecar in `agent_dir` is to run. The installed bundle holds none, so it needs
/// the `fetched` one, hashed here at every start against hashes built into the app. A dev checkout
/// (and a test's stand-in folder) is left to find its own.
pub fn program_for(
    agent_dir: &Path,
    fetched: &Path,
    pins: &Pins,
) -> Result<Option<Program>, &'static str> {
    let installed = agent_dir.join(BUNDLED_ENTRY).is_file() && agent_dir.join("prompts").is_dir();
    if !installed {
        return Ok(None);
    }
    let sdk = fetched.with_file_name("sdk.mjs");
    if !fetched.is_file() || !sdk.is_file() {
        return Err(PROGRAM_MISSING);
    }
    let folder = fetched.parent().ok_or(PROGRAM_UNREADABLE)?;
    // The real path, so that a junction turned after the check can't swap what runs.
    let real = plain(folder.canonicalize().map_err(|_| PROGRAM_UNREADABLE)?);
    match held(&real, pins) {
        Ok(Some(files)) => Ok(Some(Program {
            path: real.join("claude.exe"),
            _files: files,
        })),
        Ok(None) => {
            set_aside(folder);
            Err(PROGRAM_CHANGED)
        }
        Err(e) => {
            log::warn!("agent: checking the program: {e}");
            Err(PROGRAM_UNREADABLE)
        }
    }
}

/// Without the `\\?\` that canonicalize adds, which Node can't import from.
fn plain(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path,
    }
}

/// The two files of `folder`, held open and hashing to the pins, with nothing else beside them;
/// `None` when that isn't so.
fn held(folder: &Path, pins: &Pins) -> std::io::Result<Option<[File; 2]>> {
    let program = open_held(&folder.join("claude.exe"))?;
    let sdk = open_held(&folder.join("sdk.mjs"))?;
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name();
        if !IN_PROGRAM_FOLDER
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
        {
            return Ok(None);
        }
    }
    let right = sha256_of(&program)? == pins.program && sha256_of(&sdk)? == pins.sdk;
    Ok(right.then_some([program, sdk]))
}

/// Opens `path` so that others may read it and nothing more.
fn open_held(path: &Path) -> std::io::Result<File> {
    let mut how = std::fs::OpenOptions::new();
    how.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut how, 1); // FILE_SHARE_READ
    how.open(path)
}

/// Hashed through the handle that stays open, never by path again.
fn sha256_of(file: &File) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut BufReader::with_capacity(1 << 20, file), &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Moves the folder out of the download's way and takes our two files out of it, so that the app
/// offers the download again. What isn't ours is kept.
fn set_aside(folder: &Path) {
    let mut name = folder.file_name().unwrap_or_default().to_owned();
    name.push(format!(
        ".rejected-{}",
        chrono::Utc::now().timestamp_millis()
    ));
    let aside = folder.with_file_name(name);
    let from = match std::fs::rename(folder, &aside) {
        Ok(()) => aside.as_path(),
        Err(e) => {
            log::warn!("agent: setting {} aside: {e}", folder.display());
            folder
        }
    };
    for name in ["claude.exe", "sdk.mjs"] {
        if let Err(e) = std::fs::remove_file(from.join(name)) {
            log::warn!("agent: removing {name} after it failed its check: {e}");
        }
    }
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
    /// The checked program, held until the process has gone: fields drop after `drop` has run.
    _held: Option<Program>,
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
        let sidecar = Sidecar { child, _held: None };
        Ok((sidecar, StdinLink(stdin), rx))
    }

    /// Keeps the checked program's files as they are for as long as this process lives.
    pub fn hold(&mut self, program: Program) {
        self._held = Some(program);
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

/// Tests only: the pins of two made-up files.
#[cfg(test)]
pub(crate) fn pins_of(program: &[u8], sdk: &[u8]) -> Pins {
    let hex = |b: &[u8]| {
        Sha256::digest(b)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    Pins {
        program: hex(program),
        sdk: hex(sdk),
    }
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
        find_node(Path::new(""), &std::env::var_os("PATH").unwrap())
            .expect("Node is installed on this PC (approved build tool)")
    }

    #[test]
    fn find_node_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "node.exe" } else { "node" };
        std::fs::write(dir.path().join(exe), b"").unwrap();
        let path = std::env::join_paths([empty.path(), dir.path()]).unwrap();
        let none = empty.path();
        assert_eq!(find_node(none, &path), Some(dir.path().join(exe)));
        assert_eq!(
            find_node(none, &std::env::join_paths([empty.path()]).unwrap()),
            None
        );
        assert_eq!(find_node(none, OsStr::new("")), None);
        // A relative agent folder is never searched.
        assert_eq!(find_node(Path::new(""), OsStr::new("")), None);
    }

    #[test]
    fn the_shipped_node_comes_before_path() {
        let shipped = tempfile::tempdir().unwrap();
        let on_path = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "node.exe" } else { "node" };
        std::fs::write(shipped.path().join(exe), b"").unwrap();
        std::fs::write(on_path.path().join(exe), b"").unwrap();
        let path = std::env::join_paths([on_path.path()]).unwrap();
        assert_eq!(
            find_node(shipped.path(), &path),
            Some(shipped.path().join(exe))
        );
    }

    #[test]
    fn the_program_is_fetched_into_the_models_folder() {
        assert_eq!(
            program_path(Path::new(r"D:\models")),
            PathBuf::from(r"D:\models\agent-program\0.3.332\claude.exe")
        );
    }

    /// Only the installed bundle needs the fetched program; a dev checkout finds npm's own.
    #[test]
    fn an_installed_bundle_needs_the_fetched_program() {
        let dir = tempfile::tempdir().unwrap();
        let fetched = in_models(dir.path());
        let dev = dir.path().join("dev");
        std::fs::create_dir_all(dev.join("prompts")).unwrap();
        let pins = pins_of(b"program", b"sdk");
        assert_eq!(run_path(&dev, &fetched, &pins), Ok(None));
        let installed = an_install(dir.path());
        let run = |pins: &Pins| run_path(&installed, &fetched, pins);
        assert_eq!(run(&pins), Err(PROGRAM_MISSING));
        std::fs::write(&fetched, "program").unwrap();
        // The SDK's file beside it is needed too.
        assert_eq!(run(&pins), Err(PROGRAM_MISSING));
        std::fs::write(fetched.with_file_name("sdk.mjs"), "sdk").unwrap();
        assert_eq!(run(&pins), Ok(Some(real(&fetched))));
    }

    /// Where the download puts the program, under `root`.
    fn in_models(root: &Path) -> PathBuf {
        let folder = root.join("models").join("agent-program").join("1.0.0");
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("claude.exe")
    }

    fn real(path: &Path) -> PathBuf {
        path.canonicalize().unwrap()
    }

    /// An installed agent folder under `root`.
    fn an_install(root: &Path) -> PathBuf {
        let installed = root.join("agent");
        std::fs::create_dir_all(installed.join("prompts")).unwrap();
        std::fs::write(installed.join(BUNDLED_ENTRY), "").unwrap();
        installed
    }

    /// An installed agent with both files fetched: (folder of the test, install, program).
    fn fetched_install() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let installed = an_install(dir.path());
        let fetched = in_models(dir.path());
        std::fs::write(&fetched, "program").unwrap();
        std::fs::write(fetched.with_file_name("sdk.mjs"), "sdk").unwrap();
        (dir, installed, fetched)
    }

    /// What `program_for` would run, letting go of the files at once.
    fn run_path(dir: &Path, fetched: &Path, pins: &Pins) -> Result<Option<PathBuf>, &'static str> {
        program_for(dir, fetched, pins).map(|p| p.map(|p| real(&p.path)))
    }

    /// The same size with other bytes is not the pinned file. It goes, so it is offered again.
    #[test]
    fn a_swapped_file_of_the_same_size_is_refused_and_removed() {
        for (name, other) in [("claude.exe", "progran"), ("sdk.mjs", "sdj")] {
            let (_dir, installed, fetched) = fetched_install();
            let pins = pins_of(b"program", b"sdk");
            let swapped = fetched.with_file_name(name);
            std::fs::write(&swapped, other).unwrap();
            assert_eq!(
                run_path(&installed, &fetched, &pins),
                Err(PROGRAM_CHANGED),
                "{name}"
            );
            assert!(!swapped.exists(), "{name} stayed");
            assert_eq!(
                run_path(&installed, &fetched, &pins),
                Err(PROGRAM_MISSING),
                "{name}"
            );
        }
    }

    /// Windows loads a DLL from the program's own folder first: nothing else may sit there.
    #[test]
    fn other_files_beside_the_program_are_refused() {
        let pins = pins_of(b"program", b"sdk");
        for extra in ["version.dll", "claude.exe.local", "node_modules/x.js"] {
            let (_dir, installed, fetched) = fetched_install();
            let added = fetched.parent().unwrap().join(extra);
            std::fs::create_dir_all(added.parent().unwrap()).unwrap();
            std::fs::write(&added, "planted").unwrap();
            assert_eq!(
                run_path(&installed, &fetched, &pins),
                Err(PROGRAM_CHANGED),
                "{extra}"
            );
            // Our two files are no longer where the download looks, so it is offered again...
            assert_eq!(
                run_path(&installed, &fetched, &pins),
                Err(PROGRAM_MISSING),
                "{extra}"
            );
            // ...and what wasn't ours is set aside, not deleted.
            let beside = fetched.parent().unwrap().parent().unwrap();
            let kept = std::fs::read_dir(beside)
                .unwrap()
                .any(|e| e.unwrap().path().join(extra).exists());
            assert!(kept, "{extra} was deleted");
        }
        // What a download cut short can leave is never loaded by anything.
        let (_dir, installed, fetched) = fetched_install();
        let folder = fetched.parent().unwrap();
        for left in ["program.tgz", "program.tgz.part", "sdk.tgz", "sdk.tgz.part"] {
            std::fs::write(folder.join(left), "left").unwrap();
        }
        for left in ["claude.exe.tmp", "sdk.mjs.tmp"] {
            std::fs::create_dir(folder.join(left)).unwrap();
        }
        assert_eq!(
            run_path(&installed, &fetched, &pins),
            Ok(Some(real(&fetched)))
        );
    }

    /// While the checked program is held, its files can be read but not written, moved or deleted.
    #[cfg(windows)]
    #[test]
    fn the_checked_files_cant_be_changed_while_held() {
        let (_dir, installed, fetched) = fetched_install();
        let held = program_for(&installed, &fetched, &pins_of(b"program", b"sdk"))
            .unwrap()
            .unwrap();
        for path in [fetched.clone(), fetched.with_file_name("sdk.mjs")] {
            let other = path.with_extension("old");
            assert!(std::fs::write(&path, "swapped").is_err(), "written");
            assert!(std::fs::rename(&path, &other).is_err(), "moved");
            assert!(std::fs::remove_file(&path).is_err(), "deleted");
            assert!(std::fs::read(&path).is_ok(), "not readable");
        }
        // Nor can a folder above them be moved to put another in its place.
        for above in fetched.ancestors().skip(1).take(3) {
            let other = above.with_extension("old");
            assert!(std::fs::rename(above, &other).is_err(), "{above:?} moved");
        }
        drop(held);
        std::fs::write(&fetched, "after").unwrap();
    }

    /// A junction on the way could be turned to another folder after the check, so what runs is the
    /// real path.
    #[cfg(windows)]
    #[test]
    fn a_junction_turned_after_the_check_changes_nothing() {
        let (dir, installed, fetched) = fetched_install();
        let folder = fetched.parent().unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("claude.exe"), "planted").unwrap();
        let link = dir.path().join("link");
        let turn = |to: &Path| {
            let _ = std::fs::remove_dir(&link);
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&link)
                .arg(to)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        };
        turn(folder);
        let held = program_for(
            &installed,
            &link.join("claude.exe"),
            &pins_of(b"program", b"sdk"),
        )
        .unwrap()
        .unwrap();
        turn(&other);
        assert_eq!(std::fs::read_to_string(&held.path).unwrap(), "program");
        assert!(!held.path.to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn the_pins_are_the_ones_the_download_uses() {
        let pins = Pins::built_in();
        assert_eq!(
            pins.program,
            "e6652f9170a07df45f1db3e0520f1df0f7b385181ff74f70f49398a67b5fd320"
        );
        assert_eq!(
            pins.sdk,
            "85ec12e4c475c08740ec15ab1bb1e9076291a6671aea51fc151019a66f7e17c0"
        );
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
            lessons: vec![],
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
