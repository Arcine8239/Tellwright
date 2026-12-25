//! `llama-server` launched from the recorded setting. Before launching, memory is checked twice: the
//! model needs `need_bytes` plus the 1.5 GB the user keeps free, both in available physical RAM (on
//! this PC's integrated GPU the model lives in system RAM, and this is the figure the user's own
//! programs use up) and in the Vulkan budget from `llama-server --list-devices` (static on this
//! driver, so it only catches a GPU that is plainly too small).

use super::{ChildHandle, Recorded, Spawner};
use anyhow::{bail, Context};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// GPU memory left unused for the user's own programs.
const HEADROOM_BYTES: u64 = 1536 * 1024 * 1024;
const HEALTH_POLL: Duration = Duration::from_millis(250);
/// A server not answering /health by then has failed to load (the spike loads E4B in under 10 s).
const HEALTH_TIMEOUT: Duration = Duration::from_secs(180);
/// How often a loaded server's process is checked for an exit (vc-hunt-L4).
const EXIT_POLL: Duration = Duration::from_secs(1);
/// llama.cpp's Vulkan build as unpacked by fetch-models.ps1 (manifest `llama-cpp-vulkan`).
pub const LLAMA_DIR: &str = "llama-cpp-vulkan";
/// The folder beside the exe that the installer puts llama.cpp in.
const LLAMA_SHIPPED: &str = "llama";
/// The server program in `LLAMA_DIR` that `Server::start_files` runs.
pub const LLAMA_SERVER: &str = "llama-server.exe";

/// Where `Server::start_files` runs llama-server from: the copy the installer ships in `llama`
/// beside the exe, else the one in `LLAMA_DIR` under the models folder (fetch-models.ps1). The
/// models page checks this path, so the check and the launch can't drift apart (vc-hunt-L11).
pub fn server_exe(models: &Path) -> PathBuf {
    let exe = std::env::current_exe().ok();
    server_exe_from(exe.as_deref().and_then(Path::parent), models)
}

/// The rule as a pure function, for tests.
fn server_exe_from(beside: Option<&Path>, models: &Path) -> PathBuf {
    beside
        .map(|folder| folder.join(LLAMA_SHIPPED).join(LLAMA_SERVER))
        .filter(|exe| exe.is_file())
        .unwrap_or_else(|| models.join(LLAMA_DIR).join(LLAMA_SERVER))
}

type SharedChild = Arc<Mutex<Box<dyn ChildHandle>>>;

pub struct Server {
    url: String,
    ready: Arc<AtomicBool>,
    failed: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    /// The process exited after it had loaded (vc-hunt-L4).
    stopped: Arc<AtomicBool>,
    child: Option<SharedChild>,
}

/// The files llama-server loads: the model and, for speculative decoding, its draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFiles {
    pub model: PathBuf,
    pub draft: Option<PathBuf>,
}

impl ModelFiles {
    /// The recorded setting's manifest files in the models folder.
    /// A file the user picked is used where it is.
    pub fn recorded(r: &Recorded, models: &Path) -> anyhow::Result<ModelFiles> {
        if super::gguf::is_file_model(&r.model) {
            // Before anything asks whether the file is there.
            let model = PathBuf::from(&r.model);
            anyhow::ensure!(super::on_this_pc(&model), super::NOT_ON_THIS_PC);
            return Ok(ModelFiles { model, draft: None });
        }
        Ok(ModelFiles {
            model: models.join(Recorded::file(&r.model)?),
            draft: match &r.draft {
                Some(d) => Some(models.join(Recorded::file(d)?)),
                None => None,
            },
        })
    }

    /// Where a server for these files writes its log: `whisper-llama-server-<model file>.log` in
    /// the temp folder. Two roles on different models get two logs; one model is one server
    /// (decision 41, rule 9), so it never shares its log with another.
    pub fn log_path(&self) -> PathBuf {
        let stem = self
            .model
            .file_stem()
            .map_or_else(|| "model".into(), |s| s.to_string_lossy());
        std::env::temp_dir().join(format!("whisper-llama-server-{stem}.log"))
    }
}

/// A process's memory as Windows counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    pub peak_working_set: u64,
    pub working_set: u64,
    /// Private bytes (the commit charge).
    pub private: u64,
}

impl Server {
    pub fn start(r: &Recorded, models: &Path, spawn: &dyn Spawner) -> anyhow::Result<Server> {
        Server::start_files(r, &ModelFiles::recorded(r, models)?, models, spawn)
    }

    /// Starts llama-server on `files` with every other flag from `r` (the evals' candidate models).
    /// `r.model` and `r.draft` are not used; `r.need_bytes` is what the memory check asks for.
    pub fn start_files(
        r: &Recorded,
        files: &ModelFiles,
        models: &Path,
        spawn: &dyn Spawner,
    ) -> anyhow::Result<Server> {
        anyhow::ensure!(
            files.model.is_file(),
            "the model file is missing: {}",
            files.model.display()
        );
        if let Some(d) = files.draft.as_ref().filter(|d| !d.is_file()) {
            bail!("the draft model file is missing: {}", d.display());
        }
        let exe = server_exe(models);
        anyhow::ensure!(exe.is_file(), "llama-server is missing: {}", exe.display());
        let listing = Command::new(&exe)
            .arg("--list-devices")
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("running {} --list-devices", exe.display()))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&listing.stdout),
            String::from_utf8_lossy(&listing.stderr)
        );
        let free =
            free_bytes(&text).context("llama-server listed no Vulkan device with free memory")?;
        check_memory(r.need_bytes, available_ram()?, free)?;

        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        // The server's own log, so a failed load can be read (VB M1). One per model file, so the
        // dictation and meeting servers don't truncate each other's (VC-M-L1).
        // shortcut: in the temp folder; move it under data_dir() when the core passes one in.
        let log_path = files.log_path();
        let log = std::fs::File::create(&log_path)
            .with_context(|| format!("creating {}", log_path.display()))?;
        let mut cmd = command_for(&exe, r, files, port);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        let child: SharedChild = Arc::new(Mutex::new(
            spawn.spawn(cmd).context("starting llama-server")?,
        ));
        let url = format!("http://127.0.0.1:{port}");
        Ok(Server::watch_within(url, HEALTH_TIMEOUT, Some(child)))
    }

    /// Watches a server already running at `url` (started elsewhere, or a test's fake).
    pub fn watch(url: String) -> Server {
        Server::watch_within(url, HEALTH_TIMEOUT, None)
    }

    /// Polls `/health` until it answers (ready), the child exits, or `timeout` passes (failed).
    /// Once ready, it watches the child it started until the `Server` is dropped: a child that
    /// exits then makes it stopped (not ready, and failed with the exit code).
    fn watch_within(url: String, timeout: Duration, child: Option<SharedChild>) -> Server {
        let ready = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let (r, f, s, c) = (ready.clone(), failed.clone(), stop.clone(), child.clone());
        let gone = stopped.clone();
        let health = format!("{url}/health");
        std::thread::spawn(move || {
            let fail = |why: String| *f.lock().unwrap() = Some(why);
            let http = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(2))
                .build();
            let Ok(http) = http else {
                return fail("could not make an HTTP client".into());
            };
            let started = Instant::now();
            while !s.load(Ordering::SeqCst) {
                if http
                    .get(&health)
                    .send()
                    .is_ok_and(|resp| resp.status().is_success())
                {
                    r.store(true, Ordering::SeqCst);
                    // vc-hunt-L4: keep watching the process, so a stop after loading is seen.
                    let Some(c) = &c else { return };
                    while !s.load(Ordering::SeqCst) {
                        if let Some(code) = c.lock().unwrap().exited() {
                            fail(format!("llama-server stopped (code {code})"));
                            gone.store(true, Ordering::SeqCst);
                            r.store(false, Ordering::SeqCst);
                            return;
                        }
                        std::thread::sleep(EXIT_POLL);
                    }
                    return;
                }
                if let Some(code) = c.as_ref().and_then(|c| c.lock().unwrap().exited()) {
                    return fail(format!("llama-server exited while loading (code {code})"));
                }
                if started.elapsed() >= timeout {
                    // A hung load must not linger: a restart would run two model processes (VB).
                    if let Some(c) = &c {
                        let _ = c.lock().unwrap().kill();
                    }
                    return fail(format!(
                        "llama-server did not answer within {} s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(HEALTH_POLL);
            }
        });
        Server {
            url,
            ready,
            failed,
            stop,
            stopped,
            child,
        }
    }

    /// True once `/health` answers, until the process stops.
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// Why the server will never be ready (it exited or timed out while loading, or stopped after
    /// it loaded); `None` while it is ready or still loading.
    pub fn failed(&self) -> Option<String> {
        self.failed.lock().unwrap().clone()
    }

    /// The process exited after it had loaded (vc-hunt-L4).
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// The server process's id, when this `Server` started it.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.lock().unwrap().pid())
    }

    /// The memory of the server process this `Server` started (the evals' RAM figure); `None` for
    /// a watched server or when Windows won't say.
    pub fn memory(&self) -> Option<ProcessMemory> {
        process_memory(self.pid()?)
    }
}

#[cfg(windows)]
fn process_memory(pid: u32) -> Option<ProcessMemory> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb,
        ..Default::default()
    };
    // SAFETY: a query-only handle to a process we started, a correctly sized struct, and the
    // handle closed before returning.
    let ok = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = K32GetProcessMemoryInfo(handle, &mut counters, cb).as_bool();
        let _ = CloseHandle(handle);
        ok
    };
    ok.then_some(ProcessMemory {
        peak_working_set: counters.PeakWorkingSetSize as u64,
        working_set: counters.WorkingSetSize as u64,
        private: counters.PagefileUsage as u64,
    })
}

#[cfg(not(windows))]
fn process_memory(_pid: u32) -> Option<ProcessMemory> {
    None
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(child) = &self.child {
            // The supervisor's job object also kills it with the app; this stops it with work mode.
            let _ = child.lock().unwrap().kill();
        }
    }
}

/// The llama-server command line for the recorded setting (`start` builds it through
/// `ModelFiles::recorded` and `args_for`; the tests check the recorded flags with it).
#[cfg(test)]
pub(crate) fn launch_args(r: &Recorded, models: &Path, port: u16) -> anyhow::Result<Vec<String>> {
    Ok(args_for(r, &ModelFiles::recorded(r, models)?, port))
}

/// This run's key for llama-server (t6-llm-vb-m4): without it no other local process or browser page
/// can use the server. Random per run, held only in memory, sent only by our own client.
pub(crate) fn api_key() -> &'static str {
    use std::hash::{BuildHasher, Hasher};
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        // shortcut: std's OS-seeded SipHash keys as the random source (no rand crate); 128 bits.
        let part = |salt: u64| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(salt);
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos()),
            );
            h.finish()
        };
        format!("{:016x}{:016x}", part(1), part(2))
    })
}

/// The llama-server command: the arguments, and the key through its environment (LLAMA_API_KEY),
/// so it is never on the command line other processes can list.
fn command_for(exe: &Path, r: &Recorded, files: &ModelFiles, port: u16) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args_for(r, files, port))
        .env("LLAMA_API_KEY", api_key());
    cmd
}

/// The llama-server command line for these files with the recorded setting's other flags.
fn args_for(r: &Recorded, files: &ModelFiles, port: u16) -> Vec<String> {
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let on_off = |b: bool| if b { "on" } else { "off" }.to_string();
    let mut args = vec!["-m".to_string(), path(&files.model)];
    if let Some(draft) = &files.draft {
        args.extend(["-md".to_string(), path(draft)]);
        if let Some(spec) = &r.spec_type {
            args.extend(["--spec-type".to_string(), spec.clone()]);
        }
        if let Some(n) = r.spec_draft_n_max {
            args.extend(["--spec-draft-n-max".to_string(), n.to_string()]);
        }
    } else if let Some(spec) = r.spec_type.as_ref().filter(|s| !s.starts_with("draft")) {
        // Speculation without a draft file (planner decision 52: E2B with ngram).
        args.extend(["--spec-type".to_string(), spec.clone()]);
        if let Some(n) = r.spec_ngram_size_n {
            args.extend(["--spec-ngram-simple-size-n".to_string(), n.to_string()]);
        }
        if let Some(m) = r.spec_ngram_size_m {
            args.extend(["--spec-ngram-simple-size-m".to_string(), m.to_string()]);
        }
    }
    args.extend([
        "-ngl".to_string(),
        r.n_gpu_layers.to_string(),
        "-fa".to_string(),
        on_off(r.flash_attn),
        "--ctx-size".to_string(),
        r.ctx_size.to_string(),
        "--parallel".to_string(),
        r.parallel.to_string(),
        "--fit".to_string(),
        on_off(r.fit),
        "--cache-type-k".to_string(),
        r.kv_type.clone(),
        "--cache-type-v".to_string(),
        r.kv_type.clone(),
    ]);
    if r.swa_full {
        args.push("--swa-full".into());
    }
    // Privacy (VB): warnings and errors only, so prompts and dictated text never reach the log file.
    args.extend([
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "-lv".to_string(),
        "2".to_string(),
        // t6-llm-vb-m4: no built-in chat page and no slots endpoint; only our client's API is served.
        "--no-webui".to_string(),
        "--no-slots".to_string(),
    ]);
    args
}

/// Free memory of the first Vulkan device in `llama-server --list-devices` output, whose lines read
/// like `  Vulkan0: AMD Radeon RX 7800 XT (16384 MiB, 16189 MiB free)`.
pub(crate) fn free_bytes(listing: &str) -> Option<u64> {
    listing
        .lines()
        .filter(|l| l.trim_start().starts_with("Vulkan"))
        .find_map(|l| {
            let inside = l.rsplit_once('(')?.1;
            let free = inside
                .split(',')
                .nth(1)?
                .trim()
                .strip_suffix("MiB free)")?
                .trim();
            free.parse::<u64>().ok().map(|mib| mib * 1024 * 1024)
        })
}

/// Available physical RAM now.
#[cfg(windows)]
pub fn available_ram() -> anyhow::Result<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a plain query into a correctly sized struct.
    unsafe { GlobalMemoryStatusEx(&mut status) }.context("reading available RAM")?;
    Ok(status.ullAvailPhys)
}

/// Off Windows (the app ships for Windows only) there is no RAM check.
#[cfg(not(windows))]
pub fn available_ram() -> anyhow::Result<u64> {
    Ok(u64::MAX)
}

/// Refuses a start that would push the user's PC into swapping, or that the GPU plainly can't hold.
pub(crate) fn check_memory(need_bytes: u64, ram_bytes: u64, gpu_bytes: u64) -> anyhow::Result<()> {
    let want = need_bytes + HEADROOM_BYTES;
    if want > ram_bytes {
        bail!(
            "not enough free RAM for the text model: it needs {need_bytes} bytes plus {HEADROOM_BYTES} kept free, \
             but only {ram_bytes} bytes are available. Close some programs and try again"
        );
    }
    if want > gpu_bytes {
        bail!(
            "not enough GPU memory for the text model: it needs {need_bytes} bytes plus {HEADROOM_BYTES} kept free, \
             but only {gpu_bytes} bytes are free"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_from_recorded() {
        let models = Path::new(r"C:\m");
        // E4B with its MTP draft: the meeting model (planner decision 52).
        let r = super::super::Roles::load().unwrap().meeting;
        let args = launch_args(&r, models, 8123).unwrap().join(" ");
        let want = format!(
            "-m {} -md {} --spec-type draft-mtp --spec-draft-n-max 4 -ngl 99 -fa on --ctx-size 8192 --parallel 1 \
             --fit off --cache-type-k f16 --cache-type-v f16 --host 127.0.0.1 --port 8123 -lv 2 \
             --no-webui --no-slots",
            models.join("gemma-4-E4B-it-UD-Q4_K_XL.gguf").display(),
            models.join("mtp-gemma-4-E4B-it.gguf").display()
        );
        assert_eq!(args, want);
        let swa = Recorded {
            swa_full: true,
            ..r.clone()
        };
        assert!(launch_args(&swa, models, 1)
            .unwrap()
            .contains(&"--swa-full".to_string()));
        let no_draft = Recorded {
            draft: None,
            ..r.clone()
        };
        let args = launch_args(&no_draft, models, 1).unwrap();
        assert!(!args.contains(&"-md".to_string()) && !args.contains(&"--spec-type".to_string()));
        // Every flag comes from the recorded setting, none is fixed here.
        let other = Recorded {
            n_gpu_layers: 20,
            flash_attn: false,
            fit: true,
            spec_draft_n_max: Some(2),
            ..r
        };
        let args = launch_args(&other, models, 1).unwrap().join(" ");
        assert!(
            args.contains("-ngl 20") && args.contains("-fa off") && args.contains("--fit on"),
            "{args}"
        );
        assert!(args.contains("--spec-draft-n-max 2"), "{args}");
    }

    /// Planner decision 52: the dictation model, E2B with ngram speculation and no draft file, as
    /// the Operator's window-3 bench ran it.
    #[test]
    fn launch_args_for_the_ngram_dictation_model() {
        let models = Path::new(r"C:\m");
        let r = Recorded::load().unwrap();
        let args = launch_args(&r, models, 8123).unwrap().join(" ");
        let want = format!(
            "-m {} --spec-type ngram-simple --spec-ngram-simple-size-n 3 --spec-ngram-simple-size-m 8 \
             -ngl 99 -fa on --ctx-size 8192 --parallel 1 --fit off --cache-type-k f16 --cache-type-v f16 \
             --host 127.0.0.1 --port 8123 -lv 2 --no-webui --no-slots",
            models.join("gemma-4-E2B_q4_0-it.gguf").display()
        );
        assert_eq!(args, want);
    }

    // The evals' candidate models: any file, the recorded setting's other flags.
    #[test]
    fn launch_args_for_other_files() {
        let r = super::super::Roles::load().unwrap().meeting;
        let files = ModelFiles {
            model: PathBuf::from(r"D:\c\qwen.gguf"),
            draft: None,
        };
        let args = args_for(&r, &files, 9).join(" ");
        assert!(
            args.starts_with(r"-m D:\c\qwen.gguf -ngl 99 -fa on --ctx-size 8192"),
            "{args}"
        );
        assert!(
            !args.contains("-md") && !args.contains("--spec-type"),
            "{args}"
        );
        assert!(
            args.ends_with("--port 9 -lv 2 --no-webui --no-slots"),
            "{args}"
        );
        assert_eq!(
            launch_args(&r, Path::new(r"C:\m"), 9).unwrap(),
            args_for(
                &r,
                &ModelFiles::recorded(&r, Path::new(r"C:\m")).unwrap(),
                9
            )
        );
    }

    // VC-M-L1: the dictation and meeting servers each keep their own log.
    #[test]
    fn each_model_has_its_own_log() {
        let a = ModelFiles {
            model: PathBuf::from(r"C:\m\gemma-4-E2B_q4_0-it.gguf"),
            draft: None,
        };
        let b = ModelFiles {
            model: PathBuf::from(r"C:\m\gemma-4-E4B-it-UD-Q4_K_XL.gguf"),
            draft: None,
        };
        assert_ne!(a.log_path(), b.log_path());
        assert_eq!(
            a.log_path(),
            std::env::temp_dir().join("whisper-llama-server-gemma-4-E2B_q4_0-it.log")
        );
    }

    #[test]
    fn start_files_refuses_a_missing_model() {
        struct Never;
        impl Spawner for Never {
            fn spawn(&self, _: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
                panic!("must not start");
            }
        }
        let r = Recorded::load().unwrap();
        let files = ModelFiles {
            model: PathBuf::from(r"C:\no\such\model.gguf"),
            draft: None,
        };
        let err = Server::start_files(&r, &files, Path::new(r"C:\no"), &Never)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("model file is missing"), "{err}");
    }

    // t6-llm-vb-m4: the server gets this run's key through its environment, never its command line.
    #[test]
    fn the_server_gets_the_runs_key_only_through_its_environment() {
        let r = Recorded::load().unwrap();
        let files = ModelFiles::recorded(&r, Path::new(r"C:\m")).unwrap();
        let cmd = command_for(Path::new(r"C:\m\llama-server.exe"), &r, &files, 7);
        let key = api_key();
        assert!(key.len() >= 32 && key == api_key(), "one key per run");
        let env: Vec<_> = cmd.get_envs().collect();
        assert_eq!(
            env,
            vec![(
                std::ffi::OsStr::new("LLAMA_API_KEY"),
                Some(std::ffi::OsStr::new(key))
            )]
        );
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.iter().any(|a| a.contains(key)), "{args:?}");
        assert!(!args.iter().any(|a| a.as_str() == "--api-key"), "{args:?}");
        assert!(args.contains(&"--no-webui".into()) && args.contains(&"--no-slots".into()));
    }

    // Batch 16 (the key in no log): llama-server writes the key's last 4 characters ("api_keys: ****abcd",
    // tools/server/server-http.cpp at b12774) only at trace level, 4. Every server we start logs at
    // -lv 2 (warnings and errors) and sets no other verbosity flag, so that line is never written.
    #[test]
    fn no_server_logs_at_the_level_that_names_the_key() {
        let roles = super::super::Roles::load().unwrap();
        for r in [roles.dictation, roles.meeting] {
            let files = ModelFiles::recorded(&r, Path::new(r"C:\m")).unwrap();
            let args: Vec<String> = command_for(Path::new(r"C:\m\llama-server.exe"), &r, &files, 7)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let levels: Vec<_> = args
                .iter()
                .enumerate()
                .filter(|(_, a)| ["-lv", "--verbosity", "--log-verbosity"].contains(&a.as_str()))
                .map(|(i, _)| args[i + 1].parse::<u32>().unwrap())
                .collect();
            assert_eq!(levels, vec![2], "{args:?}");
            assert!(
                !args
                    .iter()
                    .any(|a| ["-v", "--verbose", "--log-verbose"].contains(&a.as_str())),
                "{args:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn reads_a_process_memory() {
        let m = process_memory(std::process::id()).unwrap();
        assert!(
            m.working_set > 0 && m.peak_working_set >= m.working_set,
            "{m:?}"
        );
        assert!(m.private > 0, "{m:?}");
    }

    #[test]
    fn reads_free_memory_from_the_device_list() {
        let listing = "ggml_vulkan: Found 1 Vulkan devices:\nAvailable devices:\n  Vulkan0: AMD Radeon RX 7800 XT (16384 MiB, 16189 MiB free)\n";
        assert_eq!(free_bytes(listing), Some(16189 * 1024 * 1024));
        assert_eq!(free_bytes("Available devices:\n"), None);
    }

    /// A child that has already exited.
    struct Dead;
    impl ChildHandle for Dead {
        fn pid(&self) -> u32 {
            1
        }
        fn kill(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        fn exited(&mut self) -> Option<i32> {
            Some(3)
        }
    }

    /// A child that exits (code 7) once the test says so.
    struct ExitsLater(Arc<AtomicBool>);
    impl ChildHandle for ExitsLater {
        fn pid(&self) -> u32 {
            2
        }
        fn kill(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        fn exited(&mut self) -> Option<i32> {
            self.0.load(Ordering::SeqCst).then_some(7)
        }
    }

    /// A stand-in `/health` that answers 200 to every request.
    fn healthy() -> String {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { return };
                let mut buf = [0u8; 2048];
                let _ = conn.read(&mut buf);
                let _ = conn.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            }
        });
        url
    }

    #[test]
    fn llama_server_beside_the_exe_comes_before_the_models_folder() {
        let dir = std::env::temp_dir().join(format!("whisper-llama-beside-{}", std::process::id()));
        let models = Path::new(r"C:\m");
        let in_models = models.join(LLAMA_DIR).join(LLAMA_SERVER);
        let beside = dir.join("llama");
        std::fs::create_dir_all(&beside).unwrap();
        assert_eq!(
            server_exe_from(Some(&dir), models),
            in_models,
            "an empty folder"
        );
        std::fs::write(beside.join(LLAMA_SERVER), b"x").unwrap();
        assert_eq!(
            server_exe_from(Some(&dir), models),
            beside.join(LLAMA_SERVER)
        );
        assert_eq!(server_exe_from(None, models), in_models);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // vc-hunt-L4: a llama-server that stops after it loaded is no longer ready, and says why, so
    // the models see it gone instead of sending work to a dead port until work mode goes off.
    #[test]
    fn vc_hunt_l4_a_server_that_stops_after_loading_is_no_longer_ready() {
        let until = |done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let gone = Arc::new(AtomicBool::new(false));
        let child: SharedChild = Arc::new(Mutex::new(Box::new(ExitsLater(gone.clone()))));
        let s = Server::watch_within(healthy(), HEALTH_TIMEOUT, Some(child));
        until(&|| s.ready());
        // Control: it loaded, so what follows is a stop after loading, not a failed load.
        assert!(
            s.ready() && s.failed().is_none(),
            "control: the server answered /health"
        );
        gone.store(true, Ordering::SeqCst);
        until(&|| !s.ready());
        assert_eq!(
            (s.ready(), s.failed()),
            (false, Some("llama-server stopped (code 7)".to_string())),
            "a stop after loading is seen"
        );
    }

    // VB M1: a server that never answers, or exits while loading, is a failure, not "loading" forever.
    #[test]
    fn health_times_out_or_sees_the_exit() {
        let wait = |s: &Server| {
            let start = Instant::now();
            while s.failed().is_none() && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            s.failed()
        };
        let silent = Server::watch_within(
            "http://127.0.0.1:9".into(),
            Duration::from_millis(300),
            None,
        );
        assert!(wait(&silent).is_some_and(|w| w.contains("did not answer")));
        assert!(!silent.ready());
        let dead: SharedChild = Arc::new(Mutex::new(Box::new(Dead)));
        let exited = Server::watch_within("http://127.0.0.1:9".into(), HEALTH_TIMEOUT, Some(dead));
        assert!(wait(&exited).is_some_and(|w| w.contains("exited") && w.contains("3")));
    }

    #[test]
    fn refuses_when_memory_short() {
        let plenty = 64_000_000_000;
        // The GPU budget alone.
        let err = check_memory(14_000_000_000, plenty, 15_000_000_000)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("GPU") && err.contains("14000000000") && err.contains("15000000000"),
            "{err}"
        );
        // Available RAM: on this PC the model lives in system RAM, and this is what the user's programs use up.
        let err = check_memory(6_000_000_000, 7_000_000_000, plenty)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("RAM") && err.contains("6000000000") && err.contains("7000000000"),
            "{err}"
        );
        assert!(check_memory(1_000_000_000, plenty, 15_000_000_000).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn reads_available_ram() {
        let ram = available_ram().unwrap();
        assert!(ram > 0 && ram < 1 << 42, "{ram}");
    }
}
