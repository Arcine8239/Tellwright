//! BrowserOS on this PC: found through Windows' own registration and started by its full path, so
//! a job that needs the browser can have it. Nothing here lists or reads a browser's folders, and
//! nothing closes or kills it. "BrowserOS neo" is another product and is never taken for it.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Mutex;

/// A product as Windows registers it: its key under `Uninstall` and its name there.
struct Product {
    key: &'static str,
    name: &'static str,
}

const BROWSEROS: Product = Product {
    key: "BrowserOS",
    name: "BrowserOS",
};
const NEO: Product = Product {
    key: "BrowserClaw",
    name: "BrowserOS neo",
};
/// Both products' program. Only the full path tells them apart.
const PROGRAM: &str = "chrome.exe";

/// One `Uninstall` entry's name and where it was installed.
pub struct Registered {
    pub name: String,
    pub folder: String,
}

/// What this module asks of Windows.
pub trait Pc: Send + Sync {
    fn registered(&self, key: &str) -> Option<Registered>;
    /// The full paths of the running programs named `file`.
    fn running(&self, file: &str) -> Vec<PathBuf>;
    /// Starts `exe` without bringing it in front, to run on after this app has closed.
    fn start(&self, exe: &Path) -> std::io::Result<()>;
}

/// The browser can be used now or in a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    Running,
    Started,
}

impl Opened {
    /// The word the sidecar is told.
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Started => "started",
        }
    }
}

/// Why it can't be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotOpened {
    NotInstalled,
    OnlyNeo,
    StartFailed,
}

impl NotOpened {
    /// The word the sidecar is told.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::OnlyNeo => "only_neo",
            Self::StartFailed => "start_failed",
        }
    }
}

pub struct BrowserApp {
    pc: Box<dyn Pc>,
    /// False when `BROWSEROS_MCP_URL` points the agent somewhere else: then nothing is started.
    may_start: bool,
    /// One look-and-start at a time, so two callers never start it twice.
    opening: Mutex<()>,
}

/// What `browser_status` tells the sidecar; it adds whether the browser answers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    pub installed: bool,
    pub running: bool,
    pub neo_open: bool,
    pub can_start: bool,
}

impl BrowserApp {
    pub fn new(pc: Box<dyn Pc>, override_url: Option<&str>) -> Self {
        Self {
            pc,
            may_start: override_url.is_none_or(str::is_empty),
            opening: Mutex::new(()),
        }
    }

    /// This PC, unless `BROWSEROS_MCP_URL` points elsewhere. A test (unit or desktop suite) and a
    /// trial copy see a PC without BrowserOS, so none of them ever starts the real one.
    pub fn system() -> Self {
        let url = std::env::var("BROWSEROS_MCP_URL").ok();
        let test = cfg!(test) || crate::is_test_instance() || crate::trial::is_trial();
        #[cfg(windows)]
        let pc: Box<dyn Pc> = if test {
            Box::new(Nothing)
        } else {
            Box::new(ThisPc)
        };
        #[cfg(not(windows))]
        let pc: Box<dyn Pc> = {
            let _ = test;
            Box::new(Nothing)
        };
        Self::new(pc, url.as_deref())
    }

    pub fn installed(&self) -> bool {
        self.program(&BROWSEROS).is_some()
    }

    pub fn status(&self) -> Status {
        let exe = self.program(&BROWSEROS);
        let running = exe.as_deref().is_some_and(|exe| self.is_running(exe));
        Status {
            installed: exe.is_some(),
            running,
            neo_open: self.neo_open(),
            can_start: self.may_start && exe.is_some() && !running,
        }
    }

    fn neo_open(&self) -> bool {
        self.program(&NEO).is_some_and(|neo| self.is_running(&neo))
    }

    /// Starts BrowserOS unless it is running already.
    pub fn open(&self) -> Result<Opened, NotOpened> {
        if !self.may_start {
            return Ok(Opened::Running);
        }
        let _one = self.opening.lock().unwrap_or_else(|e| e.into_inner());
        let Some(exe) = self.program(&BROWSEROS) else {
            return Err(if self.neo_open() {
                NotOpened::OnlyNeo
            } else {
                NotOpened::NotInstalled
            });
        };
        if self.is_running(&exe) {
            return Ok(Opened::Running);
        }
        self.pc.start(&exe).map_err(|e| {
            log::warn!("starting BrowserOS: {e}");
            NotOpened::StartFailed
        })?;
        Ok(Opened::Started)
    }

    /// The product's program, when Windows has it registered under its own name in a full folder.
    /// Only the registration is read: nothing looks into that folder.
    fn program(&self, product: &Product) -> Option<PathBuf> {
        let entry = self.pc.registered(product.key)?;
        let folder = Path::new(entry.folder.trim().trim_matches('"'));
        // On a drive of this PC: `is_absolute` alone would take a network share.
        let local = matches!(
            folder.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
        );
        (entry.name == product.name && local && folder.is_absolute()).then(|| folder.join(PROGRAM))
    }

    fn is_running(&self, exe: &Path) -> bool {
        let text = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        let wanted = text(exe);
        self.pc.running(PROGRAM).iter().any(|p| text(p) == wanted)
    }
}

/// A PC without the browser.
struct Nothing;

impl Pc for Nothing {
    fn registered(&self, _key: &str) -> Option<Registered> {
        None
    }

    fn running(&self, _file: &str) -> Vec<PathBuf> {
        Vec::new()
    }

    fn start(&self, _exe: &Path) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

/// The real places: the registry, the process table and `CreateProcessW`.
#[cfg(windows)]
struct ThisPc;

#[cfg(windows)]
impl Pc for ThisPc {
    fn registered(&self, key: &str) -> Option<Registered> {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
        const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
        const UNINSTALL_32: &str =
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
        [
            (HKEY_CURRENT_USER, UNINSTALL),
            (HKEY_LOCAL_MACHINE, UNINSTALL),
            (HKEY_LOCAL_MACHINE, UNINSTALL_32),
        ]
        .into_iter()
        .find_map(|(hive, path)| {
            let entry = winreg::RegKey::predef(hive)
                .open_subkey_with_flags(format!(r"{path}\{key}"), KEY_READ)
                .ok()?;
            Some(Registered {
                name: entry.get_value("DisplayName").ok()?,
                folder: entry.get_value("InstallLocation").ok()?,
            })
        })
    }

    fn running(&self, file: &str) -> Vec<PathBuf> {
        crate::meeting::proc::snapshot()
            .into_iter()
            .filter(|(_, p)| p.exe.eq_ignore_ascii_case(file))
            .filter_map(|(pid, _)| crate::input::focus::image_of(pid))
            .collect()
    }

    fn start(&self, exe: &Path) -> std::io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            CreateProcessW, CREATE_NEW_PROCESS_GROUP, CREATE_UNICODE_ENVIRONMENT,
            PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
        };
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;

        let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let program = wide(exe.as_os_str());
        let folder = wide(exe.parent().unwrap_or(exe).as_os_str());
        // The program's own name and nothing else: no argument comes from the user or a job.
        let quote = u16::from(b'"');
        let mut line: Vec<u16> = std::iter::once(quote)
            .chain(exe.as_os_str().encode_wide())
            .chain([quote, 0])
            .collect();
        let env = env_block(std::env::vars_os());
        // Minimised and not activated: it must not come in front of what the user is doing.
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: SW_SHOWMINNOACTIVE.0 as u16,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the strings and the block are NUL-terminated and outlive the call, no handle is
        // inherited, and the two handles it returns are closed here.
        unsafe {
            CreateProcessW(
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_PROCESS_GROUP,
                Some(env.as_ptr().cast()),
                PCWSTR(folder.as_ptr()),
                &startup,
                &mut process,
            )
            .map_err(std::io::Error::other)?;
            let _ = CloseHandle(process.hThread);
            let _ = CloseHandle(process.hProcess);
        }
        Ok(())
    }
}

/// The environment the browser is started with: this app's, without anything of Whisper's or
/// Anthropic's (keys among them), as the block `CreateProcessW` takes.
fn env_block(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in vars {
        let name = name.to_string_lossy();
        let upper = name.to_uppercase();
        if upper.starts_with("ANTHROPIC_") || upper.starts_with("WHISPER_") {
            continue;
        }
        let pair = format!("{name}={}", value.to_string_lossy());
        block.extend(pair.encode_utf16().chain([0]));
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// The PC the tests give this module.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Arc;

    #[derive(Default)]
    pub(crate) struct Seen {
        pub registered: Vec<(&'static str, &'static str, &'static str)>,
        pub running: Vec<PathBuf>,
        pub started: Vec<PathBuf>,
        pub broken: bool,
    }

    #[derive(Clone, Default)]
    pub(crate) struct FakePc(pub Arc<Mutex<Seen>>);

    impl Pc for FakePc {
        fn registered(&self, key: &str) -> Option<Registered> {
            let seen = self.0.lock().unwrap();
            let (_, name, folder) = seen.registered.iter().find(|r| r.0 == key)?;
            Some(Registered {
                name: name.to_string(),
                folder: folder.to_string(),
            })
        }

        fn running(&self, file: &str) -> Vec<PathBuf> {
            let seen = self.0.lock().unwrap();
            let named = |p: &&PathBuf| p.file_name().is_some_and(|n| n == file);
            seen.running.iter().filter(named).cloned().collect()
        }

        fn start(&self, exe: &Path) -> std::io::Result<()> {
            let mut seen = self.0.lock().unwrap();
            if seen.broken {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
            }
            seen.started.push(exe.to_path_buf());
            seen.running.push(exe.to_path_buf());
            Ok(())
        }
    }

    pub(crate) fn pc(registered: &[(&'static str, &'static str, &'static str)]) -> FakePc {
        let pc = FakePc::default();
        pc.0.lock().unwrap().registered = registered.to_vec();
        pc
    }

    pub(crate) fn run(pc: &FakePc, exe: &str) {
        pc.0.lock().unwrap().running.push(exe.into());
    }

    pub(crate) fn started(pc: &FakePc) -> Vec<PathBuf> {
        pc.0.lock().unwrap().started.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{pc, run, started, FakePc};
    use super::*;

    const OS: &str = r"C:\Apps\BrowserOS\Application";
    const CLAW: &str = r"C:\Apps\BrowserClaw\Application";

    fn app(pc: &FakePc) -> BrowserApp {
        BrowserApp::new(Box::new(pc.clone()), None)
    }

    #[test]
    fn the_registered_browser_is_started_once_by_its_full_path() {
        let pc = pc(&[("BrowserOS", "BrowserOS", OS)]);
        let app = app(&pc);
        assert!(app.installed());
        assert_eq!(app.open(), Ok(Opened::Started));
        assert_eq!(app.open(), Ok(Opened::Running));
        assert_eq!(started(&pc), [Path::new(OS).join("chrome.exe")]);
    }

    #[test]
    fn a_running_browser_is_left_alone_whatever_the_letter_case() {
        let pc = pc(&[("BrowserOS", "BrowserOS", OS)]);
        run(&pc, r"c:\apps\browseros\application\chrome.exe");
        assert_eq!(app(&pc).open(), Ok(Opened::Running));
        assert!(started(&pc).is_empty());
    }

    #[test]
    fn neo_is_never_taken_for_the_browser() {
        // Neo running beside an installed BrowserOS that isn't: BrowserOS is started.
        let both = pc(&[
            ("BrowserOS", "BrowserOS", OS),
            ("BrowserClaw", "BrowserOS neo", CLAW),
        ]);
        run(&both, r"C:\Apps\BrowserClaw\Application\chrome.exe");
        assert_eq!(app(&both).open(), Ok(Opened::Started));
        assert_eq!(started(&both), [Path::new(OS).join("chrome.exe")]);

        // Neo alone: said when it is open, else simply not installed. Never started.
        let neo = pc(&[("BrowserClaw", "BrowserOS neo", CLAW)]);
        assert_eq!(app(&neo).open(), Err(NotOpened::NotInstalled));
        run(&neo, r"C:\Apps\BrowserClaw\Application\chrome.exe");
        assert_eq!(app(&neo).open(), Err(NotOpened::OnlyNeo));
        assert!(!app(&neo).installed() && started(&neo).is_empty());

        // An entry that calls itself neo under BrowserOS's key isn't BrowserOS either.
        let odd = pc(&[("BrowserOS", "BrowserOS neo", CLAW)]);
        assert_eq!(app(&odd).open(), Err(NotOpened::NotInstalled));
        assert!(started(&odd).is_empty());
    }

    #[test]
    fn a_registration_without_a_full_folder_starts_nothing() {
        // A network share is a full path too, but nothing is started from one.
        for folder in [
            "",
            "  ",
            "Application",
            r"..\Application",
            r"\Apps",
            r"\\server\share\Application",
        ] {
            let pc = pc(&[("BrowserOS", "BrowserOS", folder)]);
            assert_eq!(app(&pc).open(), Err(NotOpened::NotInstalled), "{folder:?}");
            assert!(started(&pc).is_empty(), "{folder:?}");
        }
        let quoted = pc(&[(
            "BrowserOS",
            "BrowserOS",
            r#""C:\Apps\BrowserOS\Application""#,
        )]);
        assert_eq!(app(&quoted).open(), Ok(Opened::Started));
        assert_eq!(started(&quoted), [Path::new(OS).join("chrome.exe")]);
    }

    #[test]
    fn a_start_that_fails_says_so() {
        let pc = pc(&[("BrowserOS", "BrowserOS", OS)]);
        pc.0.lock().unwrap().broken = true;
        assert_eq!(app(&pc).open(), Err(NotOpened::StartFailed));
    }

    /// The user's own address for the browser: it is theirs to run.
    #[test]
    fn nothing_is_started_when_the_agent_is_pointed_elsewhere() {
        let pc = pc(&[("BrowserOS", "BrowserOS", OS)]);
        let pointed = BrowserApp::new(Box::new(pc.clone()), Some("http://127.0.0.1:9/mcp"));
        assert_eq!(pointed.open(), Ok(Opened::Running));
        assert!(started(&pc).is_empty());
        let empty = BrowserApp::new(Box::new(pc.clone()), Some(""));
        assert_eq!(empty.open(), Ok(Opened::Started));
    }

    #[test]
    fn the_browser_gets_none_of_the_apps_keys() {
        let vars = [
            ("PATH", r"C:\Windows"),
            ("ANTHROPIC_API_KEY", "made-up"),
            ("Whisper_Anthropic_Api_Key", "made-up"),
            ("WHISPER_MCP_TOKEN", "made-up"),
            ("TEMP", r"C:\t"),
        ];
        let block = env_block(vars.iter().map(|(k, v)| (k.into(), v.into())));
        let text = String::from_utf16(&block).unwrap();
        assert_eq!(text, "PATH=C:\\Windows\0TEMP=C:\\t\0\0");
        assert_eq!(env_block(std::iter::empty()), [0, 0]);
    }

    #[test]
    fn each_reason_has_the_sidecars_word() {
        for (why, word) in [
            (NotOpened::NotInstalled, "not_installed"),
            (NotOpened::OnlyNeo, "only_neo"),
            (NotOpened::StartFailed, "start_failed"),
        ] {
            assert_eq!(why.code(), word);
        }
    }

    #[test]
    fn status_says_what_is_there_and_whether_it_can_be_started() {
        let pc = pc(&[
            ("BrowserOS", "BrowserOS", OS),
            ("BrowserClaw", "BrowserOS neo", CLAW),
        ]);
        let status = |installed, running, neo_open, can_start| Status {
            installed,
            running,
            neo_open,
            can_start,
        };
        assert_eq!(app(&pc).status(), status(true, false, false, true));
        run(&pc, r"C:\Apps\BrowserClaw\Application\chrome.exe");
        assert_eq!(app(&pc).status(), status(true, false, true, true));
        let pointed = BrowserApp::new(Box::new(pc.clone()), Some("http://127.0.0.1:9/mcp"));
        assert_eq!(pointed.status(), status(true, false, true, false));
        run(&pc, r"C:\Apps\BrowserOS\Application\chrome.exe");
        assert_eq!(app(&pc).status(), status(true, true, true, false));
        assert!(started(&pc).is_empty(), "looking starts nothing");
        assert_eq!(
            app(&FakePc::default()).status(),
            status(false, false, false, false)
        );
    }
}
