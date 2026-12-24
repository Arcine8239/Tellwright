//! Trial mode: a build of the app that runs beside the installed one and never touches its data,
//! credentials, API key, login entry or keys. It is the `trial` cargo feature and nothing else: no
//! file, folder name or variable turns it on or off. It builds only as `whisper-core-trial.exe`
//! (`trial_main.rs`); the installed app's program refuses the feature, so no installer carries it.
//!
//! What keeps the two apart, each asking `is_trial`: the identifier names the single instance
//! (`apply_config`), `trial-data` beside the exe stands in for portable mode's data folder
//! (`portable::init`: every path, and no login entry or old data), `ai_config::keys` builds its own
//! credential names, `agent::key::read` reads no key. Keybinds need nothing: they are
//! `RegisterHotKey`, which refuses a combo another app holds, and that raises its notice.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The one folder a trial copy writes in, beside the exe.
const FOLDER: &str = "trial-data";
/// Its own identifier: single instance, and anything Tauri names after the app.
const IDENTIFIER: &str = "local.whisper.app.trial";

/// Whether this build is the trial copy: the `trial` cargo feature, and nothing at run time.
pub const fn is_trial() -> bool {
    cfg!(feature = "trial")
}

/// Set once, by `start`, in a trial copy only.
static DATA: OnceLock<PathBuf> = OnceLock::new();

/// Whether a trial copy drops the variable `name`: anything of Whisper's but where the models are
/// (they are only read), and anything that may carry a key. The desktop suite's switches stay; only
/// its builds read them.
fn dropped(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name != "WHISPER_MODELS"
        && !name.starts_with("WHISPER_TEST_")
        && (name.starts_with("WHISPER_")
            || ["ANTHROPIC", "API_KEY", "TOKEN", "SECRET"]
                .iter()
                .any(|word| name.contains(word)))
}

/// The process environment of a trial copy, from the names it has: each variable's new value, `None`
/// for removed, removals first. Set before anything starts, so no thread and no child process sees
/// the old ones.
pub fn environment(
    data: &Path,
    present: impl IntoIterator<Item = String>,
) -> Vec<(String, Option<PathBuf>)> {
    let temp = data.join("temp");
    let moved = [
        ("WHISPER_DATA_DIR", data.to_path_buf()),
        ("WHISPER_DOCS_DIR", data.join("docs")),
        ("TEMP", temp.clone()),
        ("TMP", temp),
        ("WEBVIEW2_USER_DATA_FOLDER", data.join("webview")),
        ("APPDATA", data.join("appdata")),
        ("LOCALAPPDATA", data.join("localappdata")),
    ];
    present
        .into_iter()
        .filter(|name| dropped(name))
        .map(|name| (name, None))
        .chain(moved.map(|(name, to)| (name.to_string(), Some(to))))
        .collect()
}

/// `path` with its existing part resolved (links and junctions followed), lowercased to compare.
fn resolved(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    let mut whole = loop {
        if let Ok(found) = std::fs::canonicalize(at) {
            break found;
        }
        let (Some(parent), Some(name)) = (at.parent(), at.file_name()) else {
            break at.to_path_buf();
        };
        rest.push(name.to_owned());
        at = parent;
    };
    whole.extend(rest.into_iter().rev());
    PathBuf::from(whole.to_string_lossy().to_lowercase())
}

/// Makes the trial folder and checks it takes writes. Refused, before anything is made, if it is
/// inside one of the installed app's folders or holds one.
pub fn prepare(data: &Path, installed: &[PathBuf]) -> Result<(), String> {
    let own = resolved(data);
    for folder in installed {
        let theirs = resolved(folder);
        if own.starts_with(&theirs) || theirs.starts_with(&own) {
            return Err(format!(
                "The trial folder {} overlaps the installed app's folder {}.",
                data.display(),
                folder.display()
            ));
        }
    }
    let probe = data.join("write-check");
    std::fs::create_dir_all(data.join("temp"))
        .and_then(|()| std::fs::write(&probe, b"ok"))
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|e| format!("The trial folder {} can't be written: {e}", data.display()))
}

/// Run first, before anything opens. In a trial copy the environment is fenced; a copy that can't
/// be set up as one says why and quits.
pub fn start() {
    if !is_trial() {
        return;
    }
    let data = match std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
    {
        Some(dir) => dir.join(FOLDER),
        None => quit("The program's own folder can't be found."),
    };
    if let Err(why) = prepare(&data, &crate::store::installed_folders()) {
        quit(&why);
    }
    let present = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok());
    for (name, value) in environment(&data, present.collect::<Vec<_>>()) {
        match value {
            Some(v) => std::env::set_var(name, v),
            None => std::env::remove_var(name),
        }
    }
    eprintln!("[trial] data dir: {}", data.display());
    let _ = DATA.set(data);
}

fn quit(why: &str) -> ! {
    eprintln!("[trial] not starting: {why}");
    #[cfg(windows)]
    {
        use windows::core::{w, HSTRING};
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = HSTRING::from(format!("{why}\n\nNothing was opened."));
        // SAFETY: both strings are nul-terminated and outlive the call; there is no owner window.
        unsafe { MessageBoxW(None, &text, w!("Tellwright trial"), MB_OK | MB_ICONERROR) };
    }
    std::process::exit(1)
}

/// The trial copy's one folder.
pub fn data() -> Option<&'static Path> {
    DATA.get().map(PathBuf::as_path)
}

/// Before the app is built: a trial copy's identifier and window titles.
pub fn apply_config(config: &mut tauri::Config) {
    if is_trial() {
        fence_config(config);
    }
}

fn fence_config(config: &mut tauri::Config) {
    config.identifier = IDENTIFIER.to_string();
    for window in &mut config.app.windows {
        window.title = labelled(&window.title, true);
    }
}

/// `text` as shown: a trial copy says so.
pub fn label(text: String) -> String {
    labelled(&text, is_trial())
}

fn labelled(text: &str, trial: bool) -> String {
    if trial {
        format!("{text} (Trial)")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// An exe folder in a new temp folder.
    fn exe_dir() -> (tempfile::TempDir, PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("app");
        std::fs::create_dir_all(&dir).unwrap();
        (base, dir)
    }

    /// The installed app's program and the trial's are two, and only the second takes the feature.
    #[test]
    fn only_the_trial_program_can_be_built_as_a_trial() {
        let main = include_str!("main.rs").replace("\r\n", "\n");
        assert!(main.contains("#[cfg(feature = \"trial\")]\ncompile_error!"));
        let manifest = include_str!("../Cargo.toml").replace("\r\n", "\n");
        assert!(manifest.contains(
            "name = \"whisper-core-trial\"\npath = \"src/trial_main.rs\"\nrequired-features = [\"trial\"]"
        ));
        assert!(
            manifest.contains("default = [\"speech\"]\n"),
            "off by default"
        );
        assert_eq!(is_trial(), cfg!(feature = "trial"));
    }

    /// The installed app's folders as planted files, which no other handle may open while this holds
    /// them, so a read of one would fail.
    struct Planted {
        _base: tempfile::TempDir,
        folders: Vec<PathBuf>,
        files: Vec<(PathBuf, &'static str)>,
    }

    impl Planted {
        fn new() -> Planted {
            let base = tempfile::tempdir().unwrap();
            let folders: Vec<PathBuf> =
                ["local/Whisper", "home/Whisper", "roaming/local.whisper.app"]
                    .iter()
                    .map(|f| base.path().join(f))
                    .collect();
            let files = vec![
                (folders[0].join("whisper.db"), "real database"),
                (folders[0].join("settings_store.json"), "real settings"),
                (folders[1].join("note.md"), "real note"),
                (folders[2].join("history.db"), "real history"),
            ];
            for (path, text) in &files {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Planted {
                _base: base,
                folders,
                files,
            }
        }

        fn unchanged(&self) {
            for (path, text) in &self.files {
                assert_eq!(&std::fs::read_to_string(path).unwrap(), text, "{path:?}");
            }
            for folder in &self.folders {
                for entry in std::fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    assert!(
                        self.files.iter().any(|(f, _)| *f == path),
                        "{path:?} was made in an installed folder"
                    );
                }
            }
        }
    }

    #[test]
    fn every_path_is_under_the_trial_folder_and_the_installed_files_are_left_alone() {
        let real = Planted::new();
        #[cfg(windows)]
        let locks: Vec<std::fs::File> = {
            use std::os::windows::fs::OpenOptionsExt;
            real.files
                .iter()
                .map(|(p, _)| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .share_mode(0)
                        .open(p)
                        .unwrap()
                })
                .collect()
        };
        let (_a, dir) = exe_dir();
        let data = dir.join(FOLDER);
        prepare(&data, &real.folders).unwrap();

        // The environment as the user's PC may have it.
        let mut env: BTreeMap<String, PathBuf> = [
            ("WHISPER_DATA_DIR", real.folders[0].clone()),
            ("WHISPER_DOCS_DIR", real.folders[1].clone()),
            ("WHISPER_AGENT_DIR", real.folders[1].clone()),
            ("WEBVIEW2_USER_DATA_FOLDER", real.folders[0].clone()),
            ("TEMP", real.folders[1].clone()),
            ("APPDATA", real.folders[2].clone()),
            (crate::agent::KEY_VAR, PathBuf::from("planted-key")),
            ("Anthropic_Api_Key", PathBuf::from("planted-key")),
            ("OPENAI_API_KEY", PathBuf::from("planted-key")),
            ("SOME_TOKEN", PathBuf::from("planted-key")),
            ("WHISPER_MODELS", PathBuf::from("models")),
            ("PATH", PathBuf::from("path")),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
        for (name, value) in environment(&data, env.keys().cloned().collect::<Vec<_>>()) {
            match value {
                Some(v) => env.insert(name, v),
                None => env.remove(&name),
            };
        }
        assert_eq!(env.remove("WHISPER_MODELS"), Some(PathBuf::from("models")));
        assert_eq!(env.remove("PATH"), Some(PathBuf::from("path")));
        for (name, value) in &env {
            assert!(value.starts_with(&data), "{name} = {value:?}");
        }
        assert!(!env.contains_key("WHISPER_AGENT_DIR"));

        let chosen = crate::portable::chosen(Some(&data), || panic!("another marker was read"));
        assert_eq!(chosen.as_deref(), Some(data.as_path()));
        let installed = || real.folders[0].clone();
        assert_eq!(
            crate::store::user_data_dir_from(chosen.as_deref(), installed),
            data
        );
        let docs = env["WHISPER_DOCS_DIR"].to_str();
        assert!(
            crate::store::user_docs_dir_from(docs, chosen.as_deref(), installed).starts_with(&data)
        );
        #[cfg(windows)]
        drop(locks);
        real.unchanged();
    }

    #[test]
    fn a_trial_folder_that_overlaps_an_installed_one_is_refused_and_nothing_is_made() {
        let real = Planted::new();
        for data in [
            real.folders[0].join("trial-data"),
            real.folders[0].clone(),
            real.folders[0].parent().unwrap().to_path_buf(),
        ] {
            assert!(prepare(&data, &real.folders).is_err(), "{data:?}");
        }
        real.unchanged();
        // And a folder that can't be made.
        let (_a, dir) = exe_dir();
        std::fs::write(dir.join("trial-data"), "a file in the way").unwrap();
        assert!(prepare(&dir.join("trial-data"), &real.folders).is_err());
    }

    #[test]
    fn a_trial_copy_has_its_own_single_instance_name_and_says_trial() {
        let shipped: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let mut config: tauri::Config = serde_json::from_value(shipped).unwrap();
        let installed = config.identifier.clone();
        fence_config(&mut config);
        // tauri-plugin-single-instance names its mutex and window after the identifier.
        assert_ne!(config.identifier, installed);
        assert!(!config.app.windows.is_empty());
        for window in &config.app.windows {
            assert!(window.title.ends_with("(Trial)"), "{}", window.title);
        }
        assert_eq!(labelled("Tellwright", true), "Tellwright (Trial)");
        assert_eq!(labelled("Tellwright", false), "Tellwright");
    }

    /// Counts every read, and holds a key in both places.
    #[cfg(feature = "trial")]
    #[derive(Default)]
    struct PlantedKey(std::sync::atomic::AtomicUsize);

    #[cfg(feature = "trial")]
    impl crate::agent::key::KeySource for PlantedKey {
        fn user_env(&self, _: &str) -> Option<String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some("planted-user-key".into())
        }
        fn process_env(&self, _: &str) -> Option<String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some("planted-process-key".into())
        }
    }

    /// In a trial build no source is even asked, whichever one a caller holds.
    #[cfg(feature = "trial")]
    #[test]
    fn a_trial_build_asks_no_source_for_the_key() {
        use crate::agent::key;
        let planted = PlantedKey::default();
        assert_eq!(key::read(&planted, crate::agent::KEY_VAR), None);
        assert_eq!(planted.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs" || e == "ts") {
                out.push(path);
            }
        }
    }

    /// The key variable is named in one file and the credential calls are made in one, so every
    /// read and every entry goes past the trial check there. The sidecar's code is included; it
    /// gets the key from the app, under Anthropic's own name.
    #[test]
    fn one_file_reads_the_key_and_one_touches_credentials() {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut files = Vec::new();
        for root in ["core/src", "ai/src", "ai/agent/src"] {
            sources(&app.join(root), &mut files);
        }
        assert!(files.len() > 50, "only {} files read", files.len());
        // Written in halves so this list isn't a use of its own.
        let rules = [
            (
                "agent/key.rs",
                vec![concat!("_ANTHROPIC", "_API_KEY").to_string()],
            ),
            (
                "ai_config/keys.rs",
                ["Read", "Write", "Delete", "Enumerate"]
                    .iter()
                    .map(|call| format!("Cred{call}W"))
                    .chain([concat!("key", "ring").to_string()])
                    .collect(),
            ),
        ];
        let mut elsewhere = Vec::new();
        for file in files {
            let name = file.to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(&file).unwrap();
            for (at, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") || code.starts_with('*') {
                    continue;
                }
                for (home, needles) in &rules {
                    if !name.ends_with(&format!("core/src/{home}"))
                        && needles.iter().any(|needle| code.contains(needle.as_str()))
                    {
                        elsewhere.push(format!("{name}:{}: belongs in {home}", at + 1));
                    }
                }
            }
        }
        assert!(elsewhere.is_empty(), "{elsewhere:#?}");
    }

    #[test]
    fn a_trial_copy_has_no_login_entry_and_no_old_data() {
        use crate::autostart::{access, Access};
        assert!(access(false, Some("anything"), true) == Access::None);
        let roaming = Some(PathBuf::from("roaming"));
        assert_eq!(crate::legacy_data::earlier_dir_from(true, roaming), None);
    }
}
