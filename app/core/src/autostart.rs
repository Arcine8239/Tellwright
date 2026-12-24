//! Launch-at-login (autostart) handling.
//!
//! All platforms apply the setting through tauri-plugin-autostart, except
//! macOS 13+ where the app registers itself as a login item via
//! `SMAppService`. The plugin's launch agent plist carries no app
//! association, so the System Settings Login Items pane attributes it to the
//! code-signing certificate's developer name instead of the app (#337).
//! `SMAppService` login items are attributed to the app bundle itself and
//! appear under "Open at Login" with the app's name and icon.

use std::path::Path;

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

/// The OS login entry, behind a seam so unit tests use a fake one (never the real registry).
trait LoginEntry {
    /// Whether the OS starts the app at login. On Windows (auto-launch 0.5): the Run value
    /// "Whisper" is there and Task Manager's StartupApproved value doesn't mark it off.
    fn is_enabled(&self) -> Result<bool, String>;
    /// On adds the Run value (and marks it approved), off removes it.
    fn set(&self, enabled: bool) -> Result<(), String>;
    /// The Run value's data (the command line it starts), or `None` when there is none.
    fn run_value(&self) -> Result<Option<String>, String>;
    /// Writes only the Run value's data, never Task Manager's StartupApproved value: the entry's
    /// on/off state stays as it was.
    fn write_run_value(&self, data: &str) -> Result<(), String>;
}

/// The real entry: on/off through tauri-plugin-autostart, the Run value's data directly (winreg),
/// as auto-launch has no call for it. It owns its handle, so the start's repoint can take one to
/// its own thread. The Run value's name is the app's, as the plugin names it ("Whisper").
struct PluginEntry(AppHandle);

impl LoginEntry for PluginEntry {
    fn is_enabled(&self) -> Result<bool, String> {
        self.0.autolaunch().is_enabled().map_err(|e| e.to_string())
    }

    fn set(&self, enabled: bool) -> Result<(), String> {
        let manager = self.0.autolaunch();
        let result = if enabled {
            manager.enable()
        } else {
            manager.disable()
        };
        result.map_err(|e| e.to_string())
    }

    fn run_value(&self) -> Result<Option<String>, String> {
        read_run_value(&self.0.package_info().name)
    }

    fn write_run_value(&self, data: &str) -> Result<(), String> {
        write_run_value_data(&self.0.package_info().name, data)
    }
}

/// The key auto-launch writes the Run value under, in HKCU.
#[cfg(windows)]
const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";

/// The Run value's data, or `None` when there is no such value (or key). Read only.
#[cfg(windows)]
fn read_run_value(name: &str) -> Result<Option<String>, String> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    let data = winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|run| run.get_value::<String, _>(name));
    match data {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(windows))]
fn read_run_value(_name: &str) -> Result<Option<String>, String> {
    Ok(None)
}

/// Sets the Run value's data (REG_SZ, as auto-launch writes it). Only the Run key is opened: Task
/// Manager's StartupApproved key never is, so the user's on/off choice can't change.
#[cfg(windows)]
fn write_run_value_data(name: &str, data: &str) -> Result<(), String> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
        .and_then(|run| run.set_value(name, &data))
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn write_run_value_data(_name: &str, _data: &str) -> Result<(), String> {
    Err("no Run value outside Windows".to_string())
}

/// What this copy of the app may do with the login entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// The user's own copy: a start reads the entry, the settings switch writes it.
    ReadWrite,
    /// A desktop-suite test instance, or a copy pointed at its own data folder (decision 112): it
    /// reads the entry, so its switch shows the OS state, but never writes it. Its settings are a
    /// fresh profile, so writing would delete or repoint the user's Run entry "Whisper".
    ReadOnly,
    /// A portable copy (vc-hunt-L8): the entry is the installed copy's, so it neither reads nor
    /// writes it, and its switch shows off and can't be turned.
    None,
}

/// Which `Access` a copy has. A portable copy has none, whatever else is set.
pub(crate) fn access(test_instance: bool, data_dir: Option<&str>, portable: bool) -> Access {
    if portable {
        Access::None
    } else if may_touch_autostart(test_instance, data_dir) {
        Access::ReadWrite
    } else {
        Access::ReadOnly
    }
}

/// `access` for this process.
fn this_copy() -> Access {
    access(
        crate::is_test_instance(),
        std::env::var("WHISPER_DATA_DIR").ok().as_deref(),
        crate::portable::is_portable(),
    )
}

/// At startup (vc-hunt-M6): what the autostart switch shows, for the caller to save as the
/// setting. The login entry is read, never written, so turning Whisper off in Task Manager >
/// Startup apps holds: the OS state wins over the saved setting. Only the switch writes the entry
/// (`apply_autostart`).
///
/// The one write at a start (d175): an entry that is on but whose program is gone is pointed at
/// this exe (`repoint_moved_entry`), in the user's own copy only; on/off is never touched.
///
/// macOS 13+ keeps applying the saved setting through `SMAppService`, which can't override the
/// user's choice in System Settings, and moves off the plugin's old launch agent.
pub fn autostart_at_start(app: &AppHandle, saved: bool) -> bool {
    let access = this_copy();

    #[cfg(target_os = "macos")]
    if access == Access::ReadWrite && macos::login_item_api_available() {
        macos::remove_plugin_launch_agent(app);
        macos::set_login_item(saved);
        return saved;
    }

    if let Ok(exe) = std::env::current_exe() {
        let entry = PluginEntry(app.clone());
        repoint_in_background(access, entry, exe.display().to_string(), |p: &Path| {
            p.exists()
        });
    }
    shown_at_start(access, &PluginEntry(app.clone()), saved)
}

/// The settings switch (`change_autostart_setting`; first run's "start at login" choice goes
/// through it too): the only write of the login entry, and only in the user's own copy.
///
/// Errors are logged rather than returned, as before: the setting is saved either way.
pub fn apply_autostart(app: &AppHandle, enabled: bool) {
    let access = this_copy();

    #[cfg(target_os = "macos")]
    if access == Access::ReadWrite && macos::login_item_api_available() {
        macos::remove_plugin_launch_agent(app);
        macos::set_login_item(enabled);
        return;
    }

    write_on_change(access, &PluginEntry(app.clone()), enabled);
}

/// A start: the value the switch shows. The entry is read, never written; the saved setting
/// stands when it can't be read; a portable copy shows off without reading it.
fn shown_at_start(access: Access, entry: &dyn LoginEntry, saved: bool) -> bool {
    if access == Access::None {
        return false;
    }
    match entry.is_enabled() {
        Ok(on) => on,
        Err(e) => {
            log::warn!("autostart entry unreadable, keeping the saved setting: {e}");
            saved
        }
    }
}

/// d175: in the user's own copy, an entry that is on but whose program is gone (the install moved)
/// is pointed at this exe. Only the Run value's data is written: the entry is never turned on or
/// off, and `set` (auto-launch's enable, which re-approves the value in Task Manager's
/// StartupApproved) is never called. `exists` is the file check, a fake in tests. Returns whether
/// it wrote.
fn repoint_moved_entry(
    access: Access,
    entry: &dyn LoginEntry,
    this_exe: &str,
    exists: &dyn Fn(&Path) -> bool,
) -> bool {
    if access != Access::ReadWrite || entry.is_enabled() != Ok(true) {
        return false;
    }
    let data = match entry.run_value() {
        Ok(Some(data)) => data,
        Ok(None) => return false,
        Err(e) => {
            log::warn!("autostart entry unreadable, not repointed: {e}");
            return false;
        }
    };
    let Some(target) = whisper_target(&data, this_exe) else {
        log::info!("autostart entry not repointed: its Run value is not one Whisper wrote");
        return false;
    };
    if exists(Path::new(target)) {
        return false;
    }
    // vc-auto-L4: that check can take long, beside the UI. Write only over the value just checked:
    // one the switch removed meanwhile (autostart turned off) stays gone.
    if entry.run_value() != Ok(Some(data)) {
        log::info!("autostart entry not repointed: it changed during the check");
        return false;
    }
    match entry.write_run_value(&run_command(this_exe)) {
        Ok(()) => {
            log::info!("autostart entry pointed at this exe: its program was gone");
            true
        }
        Err(e) => {
            log::warn!("Failed to repoint the autostart entry: {e}");
            false
        }
    }
}

/// d175's repoint, as a start runs it: on its own thread (vc-auto-L1), because checking whether the
/// entry's program is there can block for tens of seconds on an offline network drive. The switch's
/// value doesn't depend on it. The thread's result is whether it wrote.
fn repoint_in_background(
    access: Access,
    entry: impl LoginEntry + Send + 'static,
    this_exe: String,
    exists: impl Fn(&Path) -> bool + Send + 'static,
) -> std::thread::JoinHandle<bool> {
    std::thread::spawn(move || repoint_moved_entry(access, &entry, &this_exe, &exists))
}

/// The program a Run value starts: a quoted path up to its closing quote, else the whole value
/// (auto-launch writes the path unquoted, then a space and Whisper's args, which are none).
fn run_target(data: &str) -> &str {
    let data = data.trim();
    match data.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => data,
    }
}

/// vc-auto-M1: the program of a Run value Whisper wrote, else `None`. Whisper's value is an
/// absolute path to an exe named as this one, with no args: auto-launch's `path ` (unquoted, so a
/// path with spaces is the whole value), or the path in quotes with nothing after it. Anything else
/// (args, an environment variable, a bare name, a relative path, another exe) is another
/// program's, and the repoint leaves it alone.
fn whisper_target<'a>(data: &'a str, this_exe: &str) -> Option<&'a str> {
    let data = data.trim();
    let target = run_target(data);
    let quoted = data
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'));
    let no_args = data == target || quoted == Some(target);
    let path = Path::new(target);
    let own_name = Path::new(this_exe).file_name()?;
    let named_as_this = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(own_name));
    (no_args && path.is_absolute() && !target.contains('%') && named_as_this).then_some(target)
}

/// The Run value's data for `exe` in auto-launch 0.5's format, `format!("{} {}", path,
/// args.join(" "))`. Whisper registers the plugin with no args (`lib.rs`): the path and a space.
fn run_command(exe: &str) -> String {
    format!("{exe} ")
}

/// The switch: writes the entry in the user's own copy, and nothing in any other.
fn write_on_change(access: Access, entry: &dyn LoginEntry, enabled: bool) {
    if access != Access::ReadWrite {
        log::info!("autostart left alone: not the user's own installed copy");
        return;
    }
    if let Err(e) = entry.set(enabled) {
        log::warn!("Failed to apply autostart setting (enabled={enabled}): {e}");
    }
}

/// The rule as a pure function: only the user's own copy (not a test instance, no
/// `WHISPER_DATA_DIR` override) may write the login entry. An empty override counts as unset, as
/// in `store::data_dir_from`. A portable copy is ruled out before this (`access`).
fn may_touch_autostart(test_instance: bool, data_dir: Option<&str>) -> bool {
    !test_instance && data_dir.is_none_or(str::is_empty)
}

#[cfg(test)]
mod tests {
    use super::{access, may_touch_autostart, shown_at_start, write_on_change, Access, LoginEntry};
    use super::{repoint_in_background, repoint_moved_entry, run_command, run_target};
    use std::cell::{Cell, RefCell};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// vc-auto-L1: the file check can block for tens of seconds on an offline network drive. The
    /// start doesn't wait for it, and the entry is still repointed once the check answers.
    #[test]
    fn a_start_does_not_wait_for_a_slow_file_check() {
        let (answer, asked) = std::sync::mpsc::channel::<()>();
        // The offline share: "the program is gone" only once the test says so. After 10 s it
        // answers "there", so a start that waits fails instead of hanging.
        let exists = move |_: &Path| asked.recv_timeout(Duration::from_secs(10)).is_err();
        let entry = FakeEntry::new(Ok(true)).with_run(MOVED);
        let began = Instant::now();
        let repoint = repoint_in_background(Access::ReadWrite, entry, THIS_EXE.to_string(), exists);
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "the start waited for the file check"
        );
        let _ = answer.send(());
        assert!(repoint.join().unwrap(), "the moved entry wasn't repointed");
    }

    /// vc-auto-L2: the switch writes the settings and the registry, so it runs off the main thread
    /// (d197).
    #[test]
    fn the_autostart_switch_runs_off_the_main_thread() {
        let src = include_str!("shortcut/mod.rs").replace("\r\n", "\n");
        let command = src
            .split("pub async fn change_autostart_setting(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("change_autostart_setting is a sync command");
        assert!(
            command.contains("spawn_blocking("),
            "the writes don't go to a blocking thread"
        );
    }

    /// A fake login entry (never the real registry): what the OS says, and every write to it.
    struct FakeEntry {
        os: Result<bool, String>,
        reads: Cell<u32>,
        writes: RefCell<Vec<bool>>,
        /// The Run value's data, and every path-only write of it.
        run: RefCell<Option<String>>,
        run_writes: RefCell<Vec<String>>,
    }

    impl FakeEntry {
        fn new(os: Result<bool, String>) -> Self {
            Self {
                os,
                reads: Cell::new(0),
                writes: RefCell::new(Vec::new()),
                run: RefCell::new(None),
                run_writes: RefCell::new(Vec::new()),
            }
        }

        fn with_run(mut self, data: &str) -> Self {
            self.run = RefCell::new(Some(data.to_string()));
            self
        }
    }

    impl LoginEntry for FakeEntry {
        fn is_enabled(&self) -> Result<bool, String> {
            self.reads.set(self.reads.get() + 1);
            self.os.clone()
        }

        fn set(&self, enabled: bool) -> Result<(), String> {
            self.writes.borrow_mut().push(enabled);
            Ok(())
        }

        fn run_value(&self) -> Result<Option<String>, String> {
            Ok(self.run.borrow().clone())
        }

        fn write_run_value(&self, data: &str) -> Result<(), String> {
            self.run_writes.borrow_mut().push(data.to_string());
            Ok(())
        }
    }

    /// vc-hunt-M6: a start only reads the login entry, so turning Whisper off in Task Manager >
    /// Startup apps holds, and the switch shows what the OS will do.
    #[test]
    fn a_start_reads_the_entry_into_the_switch_and_never_writes_it() {
        let off_in_task_manager = FakeEntry::new(Ok(false));
        assert!(
            !shown_at_start(Access::ReadWrite, &off_in_task_manager, true),
            "saved on, off in Task Manager: the switch shows off"
        );
        assert!(
            off_in_task_manager.writes.borrow().is_empty(),
            "a start turned the entry back on"
        );

        let on = FakeEntry::new(Ok(true));
        assert!(shown_at_start(Access::ReadWrite, &on, false));
        assert!(on.writes.borrow().is_empty(), "a start wrote the entry");

        let unreadable = FakeEntry::new(Err("access denied".to_string()));
        assert!(
            shown_at_start(Access::ReadWrite, &unreadable, true),
            "an entry that can't be read keeps the saved setting"
        );
        assert!(unreadable.writes.borrow().is_empty());

        let test_copy = FakeEntry::new(Ok(false));
        assert!(
            !shown_at_start(Access::ReadOnly, &test_copy, true),
            "a test copy's switch shows the OS state too"
        );
        assert_eq!(test_copy.reads.get(), 1);
        assert!(test_copy.writes.borrow().is_empty());
    }

    /// The switch is the only write, and first run's "start at login" choice goes through it
    /// (`change_autostart_setting`), as before.
    #[test]
    fn only_the_switch_writes_the_entry_and_only_in_the_users_own_copy() {
        let own = FakeEntry::new(Ok(false));
        write_on_change(Access::ReadWrite, &own, true);
        write_on_change(Access::ReadWrite, &own, false);
        assert_eq!(*own.writes.borrow(), vec![true, false]);

        for copy in [Access::ReadOnly, Access::None] {
            let entry = FakeEntry::new(Ok(true));
            write_on_change(copy, &entry, false);
            assert!(entry.writes.borrow().is_empty(), "{copy:?} wrote");
        }
    }

    /// vc-hunt-L8: the entry belongs to the installed copy, so a portable copy neither reads nor
    /// writes it, and its switch shows off.
    #[test]
    fn a_portable_copy_never_touches_the_entry() {
        assert_eq!(access(false, None, true), Access::None);
        assert_eq!(
            access(true, Some(r"C:\temp\whisper-e2e"), true),
            Access::None
        );
        assert_eq!(access(false, None, false), Access::ReadWrite);
        assert_eq!(access(true, None, false), Access::ReadOnly);
        assert_eq!(
            access(false, Some(r"C:\temp\whisper-e2e"), false),
            Access::ReadOnly
        );

        let installed = FakeEntry::new(Ok(true));
        assert!(
            !shown_at_start(Access::None, &installed, true),
            "a portable copy's switch shows off"
        );
        write_on_change(Access::None, &installed, false);
        assert_eq!(installed.reads.get(), 0, "a portable copy read it");
        assert!(installed.writes.borrow().is_empty());
    }

    const THIS_EXE: &str = r"C:\Program Files\Whisper\whisper-core.exe";
    /// What auto-launch wrote for a copy that has since moved: the exe and a space (no args).
    const MOVED: &str = r"C:\Old\Whisper\whisper-core.exe ";

    /// d175: an entry that is on but whose program is gone is pointed at this exe. Only the Run
    /// value's data is written: never on/off, so Task Manager's StartupApproved is never touched
    /// (`set(true)`, auto-launch's enable, would re-approve it).
    #[test]
    fn a_start_repoints_an_on_entry_whose_program_is_gone() {
        let moved = FakeEntry::new(Ok(true)).with_run(MOVED);
        assert!(repoint_moved_entry(
            Access::ReadWrite,
            &moved,
            THIS_EXE,
            &|_| false,
        ));
        assert_eq!(*moved.run_writes.borrow(), vec![format!("{THIS_EXE} ")]);
        assert!(
            moved.writes.borrow().is_empty(),
            "the repoint turned the entry on or off"
        );
    }

    #[test]
    fn a_start_leaves_an_entry_whose_program_is_there() {
        let checked = RefCell::new(Vec::new());
        let exists = |p: &Path| {
            checked.borrow_mut().push(p.to_path_buf());
            true
        };
        let entry = FakeEntry::new(Ok(true)).with_run(MOVED);
        assert!(!repoint_moved_entry(
            Access::ReadWrite,
            &entry,
            THIS_EXE,
            &exists,
        ));
        assert_eq!(
            *checked.borrow(),
            vec![PathBuf::from(r"C:\Old\Whisper\whisper-core.exe")]
        );
        assert!(entry.run_writes.borrow().is_empty());
        assert!(entry.writes.borrow().is_empty());
    }

    /// Off is the user's choice: no Run value, Task Manager's "off" (the Run value is still there),
    /// or an entry that can't be read. None is written.
    #[test]
    fn a_start_never_repoints_an_entry_that_is_off() {
        let entries = [
            FakeEntry::new(Ok(false)),
            FakeEntry::new(Ok(false)).with_run(MOVED),
            FakeEntry::new(Err("access denied".to_string())).with_run(MOVED),
        ];
        for entry in &entries {
            assert!(!repoint_moved_entry(
                Access::ReadWrite,
                entry,
                THIS_EXE,
                &|_| false,
            ));
            assert!(entry.run_writes.borrow().is_empty());
            assert!(entry.writes.borrow().is_empty());
        }
    }

    /// vc-auto-M1: the repoint only takes back a Run value Whisper wrote, an absolute path to an
    /// exe named as this one, with no args. Another program's "Whisper" value (with args, an
    /// environment variable, a bare name, a relative path, or another exe named Whisper) is
    /// never written, even when its program is gone.
    #[test]
    fn a_start_never_takes_over_another_programs_run_value() {
        let foreign = [
            r"C:\Old\Whisper\whisper-core.exe --tray",
            r#""C:\Old\Whisper\whisper-core.exe" --tray"#,
            r"%LOCALAPPDATA%\Whisper\whisper-core.exe ",
            "whisper-core.exe ",
            r"Old\Whisper\whisper-core.exe ",
            r"C:\Apps\OpenAI Whisper\Whisper.exe ",
            r"C:\Apps\whisper\whisper.exe",
        ];
        for data in foreign {
            let entry = FakeEntry::new(Ok(true)).with_run(data);
            assert!(
                !repoint_moved_entry(Access::ReadWrite, &entry, THIS_EXE, &|_| false),
                "took over {data}"
            );
            assert!(entry.run_writes.borrow().is_empty(), "wrote over {data}");
            assert!(entry.writes.borrow().is_empty(), "turned {data} on or off");
        }
    }

    /// vc-auto-L4: the file check runs beside the UI and can take a long time. An entry the switch
    /// removed (or anything rewrote) meanwhile is left as it now is.
    #[test]
    fn a_repoint_leaves_an_entry_that_changed_during_the_file_check() {
        for now in [None, Some(r"D:\Elsewhere\whisper-core.exe ")] {
            let entry = FakeEntry::new(Ok(true)).with_run(MOVED);
            let changed_meanwhile = |_: &Path| {
                *entry.run.borrow_mut() = now.map(String::from);
                false
            };
            assert!(
                !repoint_moved_entry(Access::ReadWrite, &entry, THIS_EXE, &changed_meanwhile),
                "said it repointed {now:?}"
            );
            assert!(entry.run_writes.borrow().is_empty(), "wrote over {now:?}");
        }
    }

    /// vc-auto-M1: Whisper's own value is still taken back after a move, quoted or not, whatever
    /// the case of its name (Windows file names ignore case).
    #[test]
    fn a_start_still_repoints_whispers_own_moved_value() {
        for data in [
            MOVED,
            r#""C:\Old\Whisper\whisper-core.exe""#,
            r#""C:\Old\Whisper\whisper-core.exe" "#,
            r"C:\Old\Whisper\WHISPER-CORE.EXE ",
        ] {
            let entry = FakeEntry::new(Ok(true)).with_run(data);
            assert!(
                repoint_moved_entry(Access::ReadWrite, &entry, THIS_EXE, &|_| false),
                "left {data}"
            );
            assert_eq!(*entry.run_writes.borrow(), vec![format!("{THIS_EXE} ")]);
            assert!(entry.writes.borrow().is_empty());
        }
    }

    #[test]
    fn only_the_users_own_copy_repoints_the_entry() {
        for copy in [Access::ReadOnly, Access::None] {
            for os in [Ok(true), Ok(false)] {
                let entry = FakeEntry::new(os).with_run(MOVED);
                assert!(!repoint_moved_entry(copy, &entry, THIS_EXE, &|_| false));
                assert!(entry.run_writes.borrow().is_empty(), "{copy:?} wrote");
                assert!(entry.writes.borrow().is_empty(), "{copy:?} wrote");
            }
        }
    }

    /// The Run value's format is auto-launch 0.5's: `format!("{} {}", path, args.join(" "))`,
    /// unquoted, and Whisper passes no args. A quoted path (another writer's) is read too.
    #[test]
    fn the_run_value_is_read_and_written_as_auto_launch_writes_it() {
        assert_eq!(run_target(MOVED), r"C:\Old\Whisper\whisper-core.exe");
        assert_eq!(
            run_target(r#""C:\Program Files\Whisper\whisper-core.exe" --hidden"#),
            THIS_EXE
        );
        assert_eq!(run_command(THIS_EXE), format!("{THIS_EXE} "));
    }

    #[test]
    fn only_the_users_own_copy_touches_the_login_entry() {
        assert!(
            may_touch_autostart(false, None),
            "the user's app applies it"
        );
        assert!(
            may_touch_autostart(false, Some("")),
            "an empty WHISPER_DATA_DIR counts as unset"
        );
        assert!(
            !may_touch_autostart(true, None),
            "a test instance leaves the Run entry alone"
        );
        assert!(
            !may_touch_autostart(false, Some(r"C:\temp\whisper-e2e")),
            "a copy with its own data folder leaves it alone"
        );
        assert!(!may_touch_autostart(true, Some(r"C:\temp\whisper-e2e")));
    }

    /// `apply_autostart` is the only write of the login entry (VC vc-b1-L1): no window's
    /// capabilities grant the autostart plugin's own commands, which would let a page enable or
    /// disable it past the guard. The settings switch goes through `change_autostart_setting`.
    /// Every file in the folder is read, so a new window's capabilities are covered too, and no
    /// window label is named here (`windows` owns those).
    #[test]
    fn no_window_can_call_the_autostart_plugin_itself() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut read = 0;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|x| x == "json") {
                let json = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !json.contains("\"autostart:"),
                    "{} grants an autostart permission",
                    path.display()
                );
                read += 1;
            }
        }
        assert!(
            read >= 5,
            "only {read} capability files in {}",
            dir.display()
        );
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use objc2::runtime::AnyClass;
    use objc2_service_management::{SMAppService, SMAppServiceStatus};
    use tauri::{AppHandle, Manager};

    /// `SMAppService` requires macOS 13. The ServiceManagement framework is
    /// linked unconditionally (it has existed since 10.6), so looking up the
    /// class doubles as the OS version check: present exactly when the API is
    /// usable.
    pub fn login_item_api_available() -> bool {
        AnyClass::get(c"SMAppService").is_some()
    }

    /// Register or unregister the app as a login item, skipping the call when
    /// the service is already in the requested state (unregistering a
    /// never-registered service returns an error on every launch otherwise).
    pub fn set_login_item(enabled: bool) {
        let service = unsafe { SMAppService::mainAppService() };
        let status = unsafe { service.status() };

        if enabled {
            if status == SMAppServiceStatus::Enabled {
                return;
            }
            match unsafe { service.registerAndReturnError() } {
                Ok(()) => log::info!("Registered login item via SMAppService"),
                // Fails in dev (no signed app bundle) and when the user has
                // switched the item off in System Settings, which apps are
                // not allowed to override.
                Err(e) => log::warn!("Failed to register login item: {}", e),
            }
        } else {
            if status == SMAppServiceStatus::NotRegistered || status == SMAppServiceStatus::NotFound
            {
                return;
            }
            match unsafe { service.unregisterAndReturnError() } {
                Ok(()) => log::info!("Unregistered login item via SMAppService"),
                Err(e) => log::warn!("Failed to unregister login item: {}", e),
            }
        }
    }

    /// Remove the launch agent plist that tauri-plugin-autostart (via the
    /// auto-launch crate) wrote on older versions, so login doesn't start the
    /// app twice after migrating to `SMAppService`. Runs on every launch;
    /// missing file is the normal case.
    pub fn remove_plugin_launch_agent(app: &AppHandle) {
        let Ok(home) = app.path().home_dir() else {
            return;
        };
        remove_launch_agent_file(&plugin_launch_agent_path(&home, &app.package_info().name));
    }

    /// Path of the plist the auto-launch crate writes:
    /// `~/Library/LaunchAgents/{app name}.plist`.
    fn plugin_launch_agent_path(home: &Path, app_name: &str) -> PathBuf {
        home.join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", app_name))
    }

    fn remove_launch_agent_file(path: &Path) {
        match std::fs::remove_file(path) {
            Ok(()) => log::info!("Removed legacy autostart launch agent {:?}", path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Failed to remove legacy launch agent {:?}: {}", path, e),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Validates the assumption `login_item_api_available` rests on: the
        /// ServiceManagement framework is linked into the binary, so the
        /// class lookup finds `SMAppService` whenever the host is macOS 13+
        /// (which anything able to build this crate is).
        #[test]
        fn sm_app_service_class_resolves() {
            assert!(login_item_api_available());
        }

        #[test]
        fn launch_agent_path_matches_auto_launch_crate() {
            let path = plugin_launch_agent_path(Path::new("/Users/someone"), "Whisper");
            assert_eq!(
                path,
                Path::new("/Users/someone/Library/LaunchAgents/Whisper.plist")
            );
        }

        #[test]
        fn removes_existing_launch_agent() {
            let dir = tempfile::tempdir().unwrap();
            let plist = dir.path().join("Whisper.plist");
            std::fs::write(&plist, "<plist/>").unwrap();

            remove_launch_agent_file(&plist);
            assert!(!plist.exists());
        }

        #[test]
        fn missing_launch_agent_is_a_no_op() {
            let dir = tempfile::tempdir().unwrap();
            remove_launch_agent_file(&dir.path().join("Whisper.plist"));
        }
    }
}
