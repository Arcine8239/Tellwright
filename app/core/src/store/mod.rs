//! Storage (D1-RUNTIME): SQLite database, migrations and the Markdown folder writer.

pub mod db;
pub(crate) mod locks;
pub mod markdown;
pub mod migrations;
pub mod words;

use std::path::{Path, PathBuf};

/// The installed app's folders on this PC, whatever the environment says: its data, its notes and
/// the earlier builds' folder. Trial mode keeps out of them (`trial::prepare`).
pub(crate) fn installed_folders() -> Vec<PathBuf> {
    let mut folders = vec![
        data_dir_from(None, &known::local_app_data()),
        docs_dir_from(None, &known::profile()),
    ];
    folders.extend(crate::legacy_data::earlier_dir_from(
        false,
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
    ));
    folders
}

/// The app's data folder: `$env:WHISPER_DATA_DIR` if set, else `%LOCALAPPDATA%\Whisper`
/// (docs/room/plans/t6.md). The base comes from the Known Folder API, not the environment, so an
/// empty variable can't make it relative. Tests pass folders to `data_dir_from` and never touch AppData.
pub fn data_dir() -> PathBuf {
    data_dir_from(
        std::env::var("WHISPER_DATA_DIR").ok().as_deref(),
        &known::local_app_data(),
    )
}

/// d200: the folder every runtime read and write of Whisper's data goes to (the database, meeting
/// audio, the agent's files, logs): the portable `Data` folder in a portable copy, else Whisper's
/// folder (`data_dir()`). The one resolver: nothing else calls `data_dir()` (a test checks), so no
/// part of a portable copy opens this PC's Whisper folder while the rest uses its own.
pub fn user_data_dir() -> PathBuf {
    user_data_dir_from(crate::portable::data_dir().map(PathBuf::as_path), data_dir)
}

/// The resolver's rule as a pure function: the portable folder if there is one, else `installed`.
pub fn user_data_dir_from(portable: Option<&Path>, installed: impl FnOnce() -> PathBuf) -> PathBuf {
    portable.map_or_else(installed, Path::to_path_buf)
}

/// The rule as a pure function: the override, else `<local_app_data>\Whisper`. An empty override
/// counts as unset.
pub fn data_dir_from(env: Option<&str>, local_app_data: &Path) -> PathBuf {
    match env {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => local_app_data.join("Whisper"),
    }
}

/// The Markdown folder's default: `$env:WHISPER_DOCS_DIR` if set, else `%USERPROFILE%\Whisper`, not
/// Documents, which Windows often redirects into OneDrive (planner #27: notes stay off the cloud
/// unless the user picks a synced folder in settings). The user's own choice, if any, is a setting
/// applied after the database opens (`ipc::settings::docs_dir_set`).
pub fn docs_dir() -> PathBuf {
    docs_dir_from(
        std::env::var("WHISPER_DOCS_DIR").ok().as_deref(),
        &known::profile(),
    )
}

/// d202: the default notes folder: in a portable copy `<exe>\Data\docs` (the notes hold a
/// meeting's whole text, so they stay with the copy, not on the PC it runs on), else `docs_dir()`.
/// A folder the user chose in Settings still wins (`notes_folder_in_use`). The one resolver for it,
/// as `user_data_dir` is for the data: nothing else calls `docs_dir()` (a test checks).
pub fn user_docs_dir() -> PathBuf {
    user_docs_dir_from(
        std::env::var("WHISPER_DOCS_DIR").ok().as_deref(),
        crate::portable::data_dir().map(PathBuf::as_path),
        docs_dir,
    )
}

/// The rule as a pure function: the environment's override (the tests'), else the portable
/// folder's `docs`, else `installed`. An empty override counts as unset.
pub fn user_docs_dir_from(
    env: Option<&str>,
    portable: Option<&Path>,
    installed: impl FnOnce() -> PathBuf,
) -> PathBuf {
    match (env, portable) {
        (Some(dir), _) if !dir.is_empty() => PathBuf::from(dir),
        (_, Some(portable)) => portable.join("docs"),
        _ => installed(),
    }
}

/// d202 condition 1: the notes folder in use: the one the user chose in Settings while it is
/// there, else `default`.
pub fn notes_folder_in_use(chosen: Option<&Path>, default: PathBuf) -> PathBuf {
    match chosen {
        Some(chosen) if chosen.is_dir() => chosen.to_path_buf(),
        _ => default,
    }
}

/// d202 condition 4: whether meeting notes can be written in `dir` (made if missing): a file is
/// written there and removed. The error says why not.
pub fn notes_folder_writable(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("the folder can't be made: {e}"))?;
    let check = dir.join(format!(".whisper-write-check-{}", std::process::id()));
    std::fs::write(&check, b"").map_err(|e| format!("a file can't be written there: {e}"))?;
    std::fs::remove_file(&check).map_err(|e| format!("a file can't be removed there: {e}"))
}

/// The rule as a pure function: the override, else `<profile>\Whisper`. An empty override counts
/// as unset.
pub fn docs_dir_from(env: Option<&str>, profile: &Path) -> PathBuf {
    match env {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => profile.join("Whisper"),
    }
}

/// The file in the data folder that names the current notes folder, for the uninstaller's page
/// (app/core/nsis/hooks.nsh reads it with NSIS's FileReadUTF16LE, and deletes it with the data).
pub const NOTES_FOLDER_FILE: &str = "notes-folder.txt";

/// The bytes of `NOTES_FOLDER_FILE` for `notes`: a UTF-16LE byte order mark, then the full path in
/// UTF-16LE, no newline.
pub fn notes_folder_bytes(notes: &Path) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for unit in notes.to_string_lossy().encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Writes `NOTES_FOLDER_FILE` in `data` for `notes` (making `data` if needed), unless it already
/// says the same.
pub fn write_notes_folder(data: &Path, notes: &Path) -> std::io::Result<()> {
    let path = data.join(NOTES_FOLDER_FILE);
    let bytes = notes_folder_bytes(notes);
    if std::fs::read(&path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(data)?;
    std::fs::write(&path, &bytes)
}

/// `write_notes_folder` for the app: at startup once the notes folder is known, and after every
/// change in settings. A failure is logged by its kind only (never a path) and never stops the caller.
pub fn record_notes_folder(data: &Path, notes: &Path) {
    if let Err(e) = write_notes_folder(data, notes) {
        log::warn!("the notes folder record was not written: {:?}", e.kind());
    }
}

/// Whether a folder is inside a cloud-synced folder (planner #27: OneDrive, Dropbox, Google Drive
/// or iCloud; VC R2-M4): a sync root the machine reports (OneDrive's environment variables,
/// Dropbox's `info.json`), or a folder with one of their known names.
pub fn is_synced(path: &Path) -> bool {
    let mut roots: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    for base in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(b) = std::env::var_os(base) {
            let info = PathBuf::from(b).join("Dropbox").join("info.json");
            if let Ok(text) = std::fs::read_to_string(info) {
                roots.extend(dropbox_roots(&text));
            }
        }
    }
    is_synced_with(path, &roots)
}

/// The sync folders listed in Dropbox's `info.json` (`{"personal": {"path": ...}, ...}`).
pub fn dropbox_roots(info_json: &str) -> Vec<PathBuf> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(info_json) else {
        return Vec::new();
    };
    // Sorted: serde_json's key order depends on whether another crate turned on preserve_order.
    let mut roots: Vec<PathBuf> = v
        .as_object()
        .map(|o| {
            o.values()
                .filter_map(|acct| acct.get("path").and_then(|p| p.as_str()))
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    roots.sort();
    roots.dedup();
    roots
}

/// Folder names that mean a cloud-synced tree: `OneDrive...` and `Dropbox...` (also business
/// variants like `OneDrive - Contoso`, `Dropbox (Team)`), Google Drive's `My Drive` and
/// `Google Drive`, and `iCloudDrive` / `iCloud Drive`.
fn synced_folder_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("onedrive")
        || n.starts_with("dropbox")
        || matches!(
            n.as_str(),
            "my drive" | "google drive" | "googledrive" | "iclouddrive" | "icloud drive"
        )
}

pub fn is_synced_with(path: &Path, roots: &[PathBuf]) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let p = lower(path);
    roots
        .iter()
        .any(|r| !r.as_os_str().is_empty() && p.starts_with(&lower(r)))
        || path
            .components()
            .any(|c| synced_folder_name(&c.as_os_str().to_string_lossy()))
}

/// Base folders from `SHGetKnownFolderPath`, which never returns a relative path.
#[cfg(windows)]
mod known {
    use std::path::PathBuf;
    use windows::core::GUID;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_Profile, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    };

    fn folder(id: &GUID, name: &str) -> PathBuf {
        // SAFETY: SHGetKnownFolderPath returns a CoTaskMemAlloc'd string, read once and freed here.
        let path = unsafe {
            let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
                .unwrap_or_else(|e| panic!("Windows gave no {name} folder: {e}"));
            let text = raw.to_string();
            CoTaskMemFree(Some(raw.0 as *const _));
            text.unwrap_or_else(|e| panic!("the {name} folder path is not valid UTF-16: {e}"))
        };
        PathBuf::from(path)
    }

    pub fn local_app_data() -> PathBuf {
        folder(&FOLDERID_LocalAppData, "FOLDERID_LocalAppData")
    }

    pub fn profile() -> PathBuf {
        folder(&FOLDERID_Profile, "FOLDERID_Profile")
    }
}

/// Off Windows (the app ships for Windows only; this keeps the crate building): folders under `$HOME`.
#[cfg(not(windows))]
mod known {
    use std::path::PathBuf;

    fn home() -> PathBuf {
        match std::env::var_os("HOME").map(PathBuf::from) {
            Some(home) if home.is_absolute() => home,
            _ => panic!("HOME is unset or not absolute"),
        }
    }

    pub fn local_app_data() -> PathBuf {
        home().join(".local").join("share")
    }

    pub fn profile() -> PathBuf {
        home()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of `text` that begin a DEFERRED transaction (`.transaction()`,
    /// `unchecked_transaction()`, a savepoint, an explicit `Deferred`, or SQL that opens with a
    /// plain or DEFERRED `BEGIN`), comments and top-level `#[cfg(test)]` modules (to their closing
    /// `}` at the line's start) left out; a test-only item that is no module is skipped alone.
    /// A trigger's `BEGIN` (no quote before it) is no transaction.
    fn deferred_transactions(text: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let lines: Vec<&str> = text.lines().collect();
        let mut in_tests = false;
        for (n, line) in lines.iter().enumerate() {
            if in_tests {
                in_tests = line.trim_end() != "}";
                continue;
            }
            if line.trim_end() == "#[cfg(test)]" {
                let next = lines.get(n + 1).copied().unwrap_or_default();
                let module = next.split_whitespace().any(|w| w == "mod");
                in_tests = module && next.trim_end().ends_with('{');
                continue;
            }
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            let code = code.split("//").next().unwrap_or_default();
            // VC vc-m2-L1: SQL that opens a transaction without taking the write lock.
            let raw_begin = code.match_indices("\"BEGIN").any(|(at, _)| {
                let rest = &code[at + "\"BEGIN".len()..];
                !rest.starts_with(" IMMEDIATE") && !rest.starts_with(" EXCLUSIVE")
            });
            if code.contains(".transaction()")
                || code.contains(".unchecked_transaction()")
                || code.contains(".savepoint()")
                || code.contains(".savepoint_with_name(")
                || code.contains("TransactionBehavior::Deferred")
                || raw_begin
            {
                found.push(n + 1);
            }
        }
        found
    }

    /// The guard sees a deferred begin in the code, and none in a comment or the tests.
    #[test]
    fn the_transaction_guard_sees_a_deferred_begin() {
        let sample = [
            "let tx = conn.transaction()?;",
            "// conn.transaction() in a comment",
            "let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;",
            "let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;",
            "#[cfg(test)]",
            "use super::KEY;",
            "let tx = conn.unchecked_transaction()?; // after a test-only item",
            "#[cfg(test)]",
            "mod tests {",
            "    let tx = c.transaction().unwrap();",
            "    }",
            "}",
            "let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;",
            "let tx = conn.transaction()?; // after the tests",
            "c.execute_batch(\"BEGIN\")?;",
            "c.execute_batch(\"BEGIN IMMEDIATE\")?;",
            "c.execute_batch(\"BEGIN DEFERRED; DELETE FROM t;\")?;",
            "let sp = conn.savepoint()?;",
            "let sp = conn.savepoint_with_name(\"undo\")?;",
            "c.execute_batch(&format!(\"BEGIN EXCLUSIVE; DROP TABLE {t};\"))?;",
            "AFTER INSERT ON notes BEGIN DELETE FROM t; END;",
        ]
        .join("\n");
        assert_eq!(
            deferred_transactions(&sample),
            vec![1, 4, 7, 14, 15, 17, 18, 19]
        );
    }

    /// d213 (vc-1a2-deferred-tx-H1): every whisper.db transaction in the app begins IMMEDIATE, so
    /// it waits out another write (a meeting delete's clean-up) for the 30 s `BUSY_TIMEOUT`. A
    /// DEFERRED one that reads first fails at once with "database is locked": SQLite never waits on
    /// a read transaction's upgrade to a write.
    #[test]
    fn every_transaction_begins_immediate() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut todo = vec![src.clone()];
        while let Some(dir) = todo.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    todo.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let rel = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = std::fs::read_to_string(&path).unwrap();
                found.extend(
                    deferred_transactions(&text)
                        .into_iter()
                        .map(|n| format!("{rel}:{n}")),
                );
            }
        }
        found.sort();
        assert!(
            found.is_empty(),
            "begin these with TransactionBehavior::Immediate: {found:?}"
        );
    }

    /// d200: a portable copy's data resolves to its portable folder, an installed one's to
    /// Whisper's folder.
    #[test]
    fn a_portable_copys_data_resolves_to_its_portable_folder() {
        let portable = Path::new(r"D:\Whisper\Data");
        let installed = PathBuf::from(r"C:\Users\u\AppData\Local\Whisper");
        assert_eq!(
            user_data_dir_from(Some(portable), || installed.clone()),
            portable
        );
        assert_eq!(user_data_dir_from(None, || installed.clone()), installed);
    }

    /// d202: a portable copy's notes default to `<exe>\Data\docs`; an installed copy's are
    /// unchanged; the environment's override (the tests') wins over both.
    #[test]
    fn a_portable_copys_notes_default_to_its_data_folder() {
        let portable = Path::new(r"D:\Whisper\Data");
        let installed = PathBuf::from(r"C:\Users\u\Whisper");
        let docs = |env, portable| user_docs_dir_from(env, portable, || installed.clone());
        assert_eq!(docs(None, Some(portable)), portable.join("docs"));
        assert_eq!(docs(None, None), installed);
        assert_eq!(
            docs(Some(r"E:\notes"), Some(portable)),
            PathBuf::from(r"E:\notes")
        );
        assert_eq!(docs(Some(""), Some(portable)), portable.join("docs"));
    }

    /// d202 condition 1: a folder the user chose always wins over the default, portable or not,
    /// while it is there; missing now (a removable or network drive), the default is used for now.
    #[test]
    fn a_chosen_notes_folder_wins_over_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let chosen = tmp.path().join("chosen");
        std::fs::create_dir_all(&chosen).unwrap();
        let default = tmp.path().join("Data").join("docs");
        assert_eq!(notes_folder_in_use(Some(&chosen), default.clone()), chosen);
        assert_eq!(notes_folder_in_use(None, default.clone()), default);
        let gone = tmp.path().join("gone");
        assert_eq!(notes_folder_in_use(Some(&gone), default.clone()), default);
    }

    /// d202 condition 4: a notes folder that can't be written to says why (the start then tells
    /// the user; nothing falls back to this PC's user folder). One that can is made, and the
    /// check's file is gone again.
    #[test]
    fn an_unwritable_notes_folder_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = tmp.path().join("Data").join("docs");
        assert_eq!(notes_folder_writable(&ok), Ok(()));
        assert!(ok.is_dir());
        assert_eq!(
            std::fs::read_dir(&ok).unwrap().count(),
            0,
            "the check's file is removed"
        );
        let file = tmp.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        let why = notes_folder_writable(&file.join("docs")).unwrap_err();
        assert!(!why.is_empty());
    }

    /// The lines of `text` (counted from 1) that reach `data_dir` or `docs_dir` around their
    /// resolvers: a path through `store::` or `super::`, or a `use` of either name from `store` or
    /// brings them in (vc-d200-L1). Comments don't count.
    fn resolver_bypasses(text: &str) -> Vec<usize> {
        const PATHS: [&str; 4] = [
            "store::data_dir",
            "store::docs_dir",
            "super::data_dir",
            "super::docs_dir",
        ];
        let is_word = |c: char| c == '_' || c.is_alphanumeric();
        // `name` stands as a word of its own in `code`.
        let has_word = |code: &str, name: &str| {
            code.match_indices(name).any(|(at, _)| {
                !code[..at].chars().next_back().is_some_and(is_word)
                    && !code[at + name.len()..].chars().next().is_some_and(is_word)
            })
        };
        let mut found = Vec::new();
        let mut glob = false;
        // The lines of the `use` statement being read, until its `;`.
        let mut statement: Option<Vec<(usize, &str)>> = None;
        for (n, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            let code = code.split("//").next().unwrap_or_default();
            if PATHS.iter().any(|p| {
                code.match_indices(p)
                    .any(|(at, _)| !code[at + p.len()..].chars().next().is_some_and(is_word))
            }) {
                found.push(n + 1);
            }
            let starts_use = ["use ", "pub use ", "pub(crate) use ", "pub(super) use "]
                .iter()
                .any(|u| code.starts_with(u));
            if statement.is_none() && starts_use {
                statement = Some(Vec::new());
            }
            if let Some(lines) = statement.as_mut() {
                lines.push((n + 1, code));
                if code.contains(';') {
                    let lines = statement.take().unwrap_or_default();
                    let whole: String = lines.iter().map(|(_, l)| *l).collect();
                    if has_word(&whole, "store") || has_word(&whole, "super") {
                        glob |= whole.contains("::*");
                        found.extend(
                            lines
                                .iter()
                                .filter(|(_, l)| has_word(l, "data_dir") || has_word(l, "docs_dir"))
                                .map(|(n, _)| *n),
                        );
                    }
                }
            }
        }
        // A glob import from `store` or `super` brings both names in: a bare call counts too.
        if glob {
            for (n, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                let code = code.split("//").next().unwrap_or_default();
                let bare = |name: &str| {
                    code.match_indices(name).any(|(at, _)| {
                        !code[..at]
                            .chars()
                            .next_back()
                            .is_some_and(|c| is_word(c) || c == ':' || c == '.')
                    })
                };
                if bare("data_dir(") || bare("docs_dir(") {
                    found.push(n + 1);
                }
            }
        }
        found.sort();
        found.dedup();
        found
    }

    /// vc-d200-L1: the guard sees each way a caller can reach `data_dir` or `docs_dir`, imports
    /// included (a glob import's bare call too), and none of the resolvers or portable mode's own
    /// `data_dir`.
    #[test]
    fn the_guard_sees_every_form_of_a_direct_call() {
        let sample = [
            "use crate::store::{data_dir, Db};",
            "use super::{",
            "    docs_dir,",
            "    Db,",
            "};",
            "let a = crate::store::data_dir();",
            "let b = super::docs_dir();",
            "// store::data_dir() in a comment",
            "let c = store::user_data_dir();",
            "let d = crate::portable::data_dir();",
            "use crate::store::user_docs_dir;",
            "use crate::store::docs_dir as notes;",
            "pub(crate) use super::data_dir;",
            "use crate::portable::data_dir;",
            "let e = docs_dir_of(&db);",
            "use super::*;",
            "let f = docs_dir();",
        ]
        .join("\n");
        assert_eq!(resolver_bypasses(&sample), vec![1, 3, 6, 7, 12, 13, 17]);
    }

    /// d200, d202 condition 5: every runtime caller takes its folders from `user_data_dir()` and
    /// `user_docs_dir()`; nothing calls `data_dir()` or `docs_dir()` but the resolvers here,
    /// portable mode's own start-up (`portable.rs`), and the portable check that reads this PC's
    /// Whisper folders (`meeting/host.rs`).
    #[test]
    fn nothing_calls_store_data_dir_directly() {
        const ALLOWED: [&str; 3] = ["store/mod.rs", "portable.rs", "meeting/host.rs"];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut todo = vec![src.clone()];
        while let Some(dir) = todo.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    todo.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let rel = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if ALLOWED.contains(&rel.as_str()) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                found.extend(
                    resolver_bypasses(&text)
                        .into_iter()
                        .map(|n| format!("{rel}:{n}")),
                );
            }
        }
        found.sort();
        assert!(
            found.is_empty(),
            "call store::user_data_dir() or store::user_docs_dir() instead: {found:?}"
        );
    }

    #[test]
    fn folders_follow_the_rule() {
        let base = Path::new(r"C:\base");
        assert_eq!(data_dir_from(Some(r"D:\d"), base), PathBuf::from(r"D:\d"));
        assert_eq!(data_dir_from(None, base), base.join("Whisper"));
        assert_eq!(docs_dir_from(Some(r"D:\n"), base), PathBuf::from(r"D:\n"));
        assert_eq!(docs_dir_from(Some(""), base), base.join("Whisper"));
        assert_eq!(data_dir_from(Some(""), base), base.join("Whisper"));
    }

    /// Planner #27: the default is the user's profile folder, never Documents (often OneDrive).
    #[test]
    fn docs_default_is_profile_whisper() {
        let profile = Path::new(r"C:\Users\me");
        assert_eq!(
            docs_dir_from(None, profile),
            PathBuf::from(r"C:\Users\me\Whisper")
        );
    }

    #[test]
    fn other_sync_services_are_recognised() {
        for p in [
            r"C:\Users\me\Dropbox\Whisper",
            r"D:\Dropbox (Contoso)\notes",
            r"G:\My Drive\Whisper",
            r"C:\Users\me\Google Drive\x",
            r"C:\Users\me\iCloudDrive\Whisper",
        ] {
            assert!(is_synced_with(Path::new(p), &[]), "{p}");
        }
        let roots =
            dropbox_roots(r#"{"personal":{"path":"E:\\Boxed"},"business":{"path":"F:\\Work"}}"#);
        assert_eq!(
            roots,
            [PathBuf::from(r"E:\Boxed"), PathBuf::from(r"F:\Work")]
        );
        assert!(is_synced_with(Path::new(r"E:\Boxed\notes"), &roots));
        assert!(dropbox_roots("not json").is_empty());
        assert!(!is_synced_with(Path::new(r"C:\Users\me\Drive notes"), &[]));
    }

    #[test]
    fn synced_folders_are_recognised() {
        let roots = [PathBuf::from(r"C:\Users\me\OneDrive")];
        assert!(is_synced_with(
            Path::new(r"C:\Users\me\OneDrive\Documents\Whisper"),
            &roots
        ));
        assert!(
            is_synced_with(Path::new(r"C:\Users\me\onedrive\x"), &roots),
            "any case"
        );
        assert!(
            is_synced_with(Path::new(r"D:\OneDrive - Contoso\Notes"), &[]),
            "a business root"
        );
        assert!(!is_synced_with(Path::new(r"C:\Users\me\Whisper"), &roots));
        assert!(!is_synced_with(
            Path::new(r"C:\Users\me\Whisper"),
            &[PathBuf::new()]
        ));
    }

    /// Runs `f` with `var` unset, then puts the old value back.
    fn without_var<T>(var: &str, f: impl FnOnce() -> T) -> T {
        let saved = std::env::var_os(var);
        std::env::remove_var(var);
        let out = f();
        if let Some(v) = saved {
            std::env::set_var(var, v);
        }
        out
    }

    /// The one real-environment test for `data_dir`: with no override, an absolute folder.
    #[test]
    #[serial_test::serial]
    fn data_dir_real_lookup_is_absolute() {
        let dir = without_var("WHISPER_DATA_DIR", data_dir);
        assert!(dir.is_absolute(), "{}", dir.display());
        assert!(dir.ends_with("Whisper"), "{}", dir.display());
    }

    /// The one real-environment test for `docs_dir`: with no override, an absolute folder.
    #[test]
    #[serial_test::serial]
    fn docs_dir_real_lookup_is_absolute() {
        let dir = without_var("WHISPER_DOCS_DIR", docs_dir);
        assert!(dir.is_absolute(), "{}", dir.display());
        assert!(dir.ends_with("Whisper"), "{}", dir.display());
    }

    /// FTS5 is compiled into the bundled SQLite; D1-RUNTIME's notes index needs it.
    #[test]
    fn fts5_is_available() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(path, title, body);")
            .unwrap();
    }

    /// The uninstaller reads the notes folder file with NSIS's FileReadUTF16LE (nsis/hooks.nsh):
    /// a UTF-16LE BOM, then the full path, no newline. A non-ASCII path keeps every character,
    /// including one outside the BMP (a surrogate pair).
    #[test]
    fn notes_folder_file_is_utf16le_with_a_bom() {
        assert_eq!(NOTES_FOLDER_FILE, "notes-folder.txt");
        assert_eq!(
            notes_folder_bytes(Path::new(r"D:\é東😀")),
            [
                0xFFu8, 0xFE, // BOM
                0x44, 0x00, // D
                0x3A, 0x00, // :
                0x5C, 0x00, // \
                0xE9, 0x00, // é U+00E9
                0x71, 0x67, // 東 U+6771
                0x3D, 0xD8, 0x00, 0xDE, // 😀 U+1F600 = D83D DE00
            ]
        );
    }

    /// Written in the data folder (made if missing), and rewritten when the notes folder changes.
    #[test]
    fn notes_folder_file_follows_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let first = tmp.path().join("Notizen ä");
        let second = tmp.path().join("其他");
        write_notes_folder(&data, &first).unwrap();
        let file = data.join(NOTES_FOLDER_FILE);
        assert_eq!(std::fs::read(&file).unwrap(), notes_folder_bytes(&first));
        write_notes_folder(&data, &second).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), notes_folder_bytes(&second));
        // record_notes_folder never fails the caller, even where it can't write.
        let not_a_folder = tmp.path().join("a-file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        record_notes_folder(&not_a_folder, &first);
        assert!(write_notes_folder(&not_a_folder, &first).is_err());
    }
}

/// The database, managed from startup by `crate::manage_feature_state`; set once it opens.
#[derive(Default)]
pub struct StoreState(pub std::sync::OnceLock<db::Db>);
