//! Finding the call's browser process: the target for per-process loopback (t7 Task 1). Browsers run
//! a tree of processes; capture on the top one includes the whole tree (Review Focus 3).

use crate::meeting::calls::{CallApp, CallKind, CALL_APPS};

/// One process: its parent and executable name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub parent: u32,
    pub exe: String,
}

/// Whether two executables are the same program for the climb: the same name, or both names of one
/// call app in `table` (a Zoom helper and Zoom itself).
fn same_family(table: &[CallApp], a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || table.iter().any(|app| app.has_exe(a) && app.has_exe(b))
}

/// The top process of `pid`'s call app: climbs parents while they run the same program, over `table`.
fn root_in(table: &[CallApp], pid: u32, lookup: impl Fn(u32) -> Option<ProcInfo>) -> u32 {
    let Some(me) = lookup(pid) else { return pid };
    let mut top = pid;
    let mut parent = me.parent;
    // Bounded, in case the process table has a cycle (pids are reused).
    for _ in 0..64 {
        match lookup(parent) {
            Some(p) if parent != top && same_family(table, &me.exe, &p.exe) => {
                top = parent;
                parent = p.parent;
            }
            _ => break,
        }
    }
    top
}

/// The top process of `pid`'s call app: climbs parents while they run the same program.
pub fn browser_root(pid: u32, lookup: impl Fn(u32) -> Option<ProcInfo>) -> u32 {
    root_in(CALL_APPS, pid, lookup)
}

/// The browser a meeting records: its top process, and its name for the user. Process loopback
/// records every tab in it, so the meeting names it (Verification B pre-read Q1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBrowser {
    pub pid: u32,
    pub name: String,
    /// A browser (the extension covers its meetings) or a call app such as Zoom (kept as the `App`
    /// capture source).
    pub kind: CallKind,
}

/// The call's browser for `pid` (a window's process): its top process, if that is a browser and
/// not Whisper itself. Otherwise why not, so the meeting records everything but Whisper and says
/// so (Verification B H1).
pub fn call_browser(
    pid: u32,
    own_pid: u32,
    lookup: impl Fn(u32) -> Option<ProcInfo>,
) -> Result<CallBrowser, String> {
    let (top, info) = resolve_in(CALL_APPS, pid, own_pid, &lookup)?;
    match CALL_APPS
        .iter()
        .find(|a| a.kind == CallKind::Browser && a.has_exe(&info.exe))
    {
        Some(app) => Ok(CallBrowser {
            pid: top,
            name: app.display.into(),
            kind: app.kind,
        }),
        None => Err(format!("{} isn't a browser", info.exe)),
    }
}

/// The top process of `pid`'s call app and its entry, refusing Whisper's own windows and processes
/// that are gone.
fn resolve_in(
    table: &[CallApp],
    pid: u32,
    own_pid: u32,
    lookup: &impl Fn(u32) -> Option<ProcInfo>,
) -> Result<(u32, ProcInfo), String> {
    if pid == own_pid {
        return Err("the window in front is Whisper's".into());
    }
    let top = root_in(table, pid, lookup);
    if top == own_pid {
        return Err("the window belongs to Whisper".into());
    }
    match lookup(top) {
        Some(info) => Ok((top, info)),
        None => Err(format!("process {top} is gone")),
    }
}

/// A call app resolved from a window's process: the table entry and its top process (zoom-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedCall {
    pub app: &'static CallApp,
    pub pid: u32,
}

/// The call app (a browser or Zoom) for `pid` (a window's process): its top process and table entry.
/// A program that is not in the table says why. Display names come from the table only.
pub fn call_app(
    pid: u32,
    own_pid: u32,
    lookup: impl Fn(u32) -> Option<ProcInfo>,
) -> Result<ResolvedCall, String> {
    call_app_in(CALL_APPS, pid, own_pid, lookup)
}

/// `call_app` over another table (the table is the one place a name is added: tested with a copy).
pub fn call_app_in(
    table: &'static [CallApp],
    pid: u32,
    own_pid: u32,
    lookup: impl Fn(u32) -> Option<ProcInfo>,
) -> Result<ResolvedCall, String> {
    let (top, info) = resolve_in(table, pid, own_pid, &lookup)?;
    match table.iter().find(|a| a.has_exe(&info.exe)) {
        Some(app) => Ok(ResolvedCall { app, pid: top }),
        None => Err(format!("{} isn't a call app", info.exe)),
    }
}

/// Whether `call` is still what it was: its pid is alive, is not Whisper, and still runs one of the
/// app's executables (pid reuse between the detection and the click).
pub fn recheck(
    call: &ResolvedCall,
    own_pid: u32,
    lookup: impl Fn(u32) -> Option<ProcInfo>,
) -> bool {
    call.pid != own_pid && lookup(call.pid).is_some_and(|i| call.app.has_exe(&i.exe))
}

/// One top-level window, as the call-window guess sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowInfo {
    pub pid: u32,
    pub visible: bool,
    pub titled: bool,
    /// Hidden by the desktop window manager (another virtual desktop, a suspended UWP app): it
    /// says it's visible, but the user can't see it (Verification B L-2).
    pub cloaked: bool,
    /// A tool window (floating palettes, always-on-top widgets): never the call (F5).
    pub tool: bool,
}

/// The first window, from the foreground down the z-order, the user can see and that isn't
/// Whisper's: the window the call is probably in. Bounded, since windows come and go while the
/// z-order is walked.
pub fn pick_call_window(
    windows: impl IntoIterator<Item = WindowInfo>,
    own_pid: u32,
) -> Option<u32> {
    windows
        .into_iter()
        .take(256)
        .find(|w| w.pid != 0 && w.pid != own_pid && w.visible && w.titled && !w.cloaked && !w.tool)
        .map(|w| w.pid)
}

/// The process of the window the call is probably in: the foreground window, or, when that is
/// Whisper's own (the meeting was started from the Meetings tab), the next window under it that
/// the user can see.
#[cfg(windows)]
pub fn call_window() -> Option<u32> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_HWNDNEXT, WS_EX_TOOLWINDOW,
    };
    // SAFETY: plain window queries on handles the system just returned; nothing is kept. The cloak
    // query writes one u32 into a local of that size.
    let info = |window: HWND| unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let mut cloaked = 0u32;
        let cloak = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        WindowInfo {
            pid,
            visible: IsWindowVisible(window).as_bool(),
            titled: GetWindowTextLengthW(window) > 0,
            cloaked: cloak.is_ok() && cloaked != 0,
            tool: (GetWindowLongW(window, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0,
        }
    };
    let mut next = Some(unsafe { GetForegroundWindow() });
    let windows = std::iter::from_fn(|| {
        let window = next.take().filter(|w| !w.is_invalid())?;
        // SAFETY: as above.
        next = unsafe { GetWindow(window, GW_HWNDNEXT) }.ok();
        Some(info(window))
    });
    pick_call_window(windows, std::process::id())
}

#[cfg(not(windows))]
pub fn call_window() -> Option<u32> {
    None
}

/// The process table, from a ToolHelp snapshot.
#[cfg(windows)]
pub fn snapshot() -> std::collections::HashMap<u32, ProcInfo> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut table = std::collections::HashMap::new();
    // SAFETY: a process snapshot walked with a correctly sized entry, then closed.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return table;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            table.insert(
                entry.th32ProcessID,
                ProcInfo {
                    parent: entry.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
                },
            );
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    table
}

#[cfg(not(windows))]
pub fn snapshot() -> std::collections::HashMap<u32, ProcInfo> {
    Default::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn table(rows: &[(u32, u32, &str)]) -> HashMap<u32, ProcInfo> {
        rows.iter()
            .map(|&(pid, parent, exe)| {
                (
                    pid,
                    ProcInfo {
                        parent,
                        exe: exe.into(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn target_pid_is_the_call_browser() {
        // explorer -> chrome (browser) -> chrome (renderer with the Meet tab) -> chrome (audio service)
        let t = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "chrome.exe"),
            (30, 20, "chrome.exe"),
            (40, 30, "chrome.exe"),
        ]);
        assert_eq!(browser_root(40, |p| t.get(&p).cloned()), 20);
        assert_eq!(browser_root(20, |p| t.get(&p).cloned()), 20);
    }

    #[test]
    fn an_unknown_pid_or_a_cycle_stops_safely() {
        let t = table(&[(5, 6, "msedge.exe"), (6, 5, "msedge.exe")]);
        assert_eq!(browser_root(99, |p| t.get(&p).cloned()), 99);
        let top = browser_root(5, |p| t.get(&p).cloned());
        assert!(top == 5 || top == 6);
    }

    /// VB H1: only a browser that isn't Whisper is the call; anything else says why.
    #[test]
    fn only_a_browser_that_is_not_whisper_is_the_call() {
        let t = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "msedge.exe"),
            (30, 20, "msedge.exe"),
            (50, 10, "Spotify.exe"),
            (60, 10, "whisper.exe"),
        ]);
        let lookup = |p| t.get(&p).cloned();
        assert_eq!(
            call_browser(30, 60, lookup),
            Ok(CallBrowser {
                pid: 20,
                name: "Edge".into(),
                kind: CallKind::Browser,
            })
        );
        assert!(call_browser(50, 60, lookup)
            .unwrap_err()
            .contains("isn't a browser"));
        assert!(call_browser(60, 60, lookup)
            .unwrap_err()
            .contains("Whisper"));
        assert!(call_browser(99, 60, lookup).unwrap_err().contains("gone"));
    }

    #[test]
    fn zoom_resolves_from_the_main_process_and_from_a_helper_to_the_tree_root() {
        // explorer -> Zoom.exe -> CptHost.exe -> Zoom.exe
        let t = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "Zoom.exe"),
            (30, 20, "CptHost.exe"),
            (40, 30, "Zoom.exe"),
            (60, 10, "whisper.exe"),
        ]);
        for pid in [20, 30, 40] {
            let r = call_app(pid, 60, |p| t.get(&p).cloned()).unwrap();
            assert_eq!((r.app.id, r.pid), ("zoom", 20), "from {pid}");
        }
    }

    #[test]
    fn the_browsers_resolve_as_before_and_call_browser_still_refuses_zoom() {
        let t = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "chrome.exe"),
            (30, 20, "chrome.exe"),
            (50, 10, "Zoom.exe"),
            (60, 10, "whisper.exe"),
        ]);
        let lookup = |p| t.get(&p).cloned();
        let r = call_app(30, 60, lookup).unwrap();
        assert_eq!((r.app.id, r.pid), ("chrome", 20));
        assert_eq!(call_browser(30, 60, lookup).unwrap().name, "Chrome");
        assert!(call_browser(50, 60, lookup)
            .unwrap_err()
            .contains("isn't a browser"));
    }

    #[test]
    fn whisper_itself_and_unknown_programs_are_never_a_call_app() {
        let t = table(&[
            (10, 1, "explorer.exe"),
            (50, 10, "Spotify.exe"),
            (60, 10, "whisper.exe"),
            (61, 60, "whisper.exe"),
        ]);
        let lookup = |p| t.get(&p).cloned();
        assert!(call_app(60, 60, lookup).unwrap_err().contains("Whisper"));
        assert!(call_app(61, 60, lookup).unwrap_err().contains("Whisper"));
        assert!(call_app(50, 60, lookup)
            .unwrap_err()
            .contains("isn't a call app"));
        assert!(call_app(99, 60, lookup).unwrap_err().contains("gone"));
    }

    #[test]
    fn record_refuses_a_pid_that_changed_hands() {
        let before = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "Zoom.exe"),
            (60, 10, "whisper.exe"),
        ]);
        let call = call_app(20, 60, |p| before.get(&p).cloned()).unwrap();
        assert!(recheck(&call, 60, |p| before.get(&p).cloned()), "unchanged");
        let reused = table(&[(10, 1, "explorer.exe"), (20, 10, "notepad.exe")]);
        assert!(
            !recheck(&call, 60, |p| reused.get(&p).cloned()),
            "another program"
        );
        let gone = table(&[(10, 1, "explorer.exe")]);
        assert!(!recheck(&call, 60, |p| gone.get(&p).cloned()), "gone");
        let whisper = table(&[(20, 10, "Zoom.exe")]);
        assert!(
            !recheck(&call, 20, |p| whisper.get(&p).cloned()),
            "Whisper's own pid"
        );
    }

    /// Planner (zoom-1): an unknown helper of Zoom is not a call app until its name is in the table, and
    /// adding the name there is the only change it needs.
    #[test]
    fn adding_a_helper_name_to_the_table_is_the_only_change_needed() {
        use crate::meeting::calls::{CallApp, CallKind};
        let t = table(&[
            (10, 1, "explorer.exe"),
            (20, 10, "Zoom.exe"),
            (30, 20, "ZoomNewHelper.exe"),
            (60, 10, "whisper.exe"),
        ]);
        let lookup = |p| t.get(&p).cloned();
        // From the helper's own window: not a call app, today's table.
        assert!(call_app(30, 60, lookup)
            .unwrap_err()
            .contains("isn't a call app"));
        // The detector works from the root: Zoom.exe itself still resolves.
        assert_eq!(call_app(20, 60, lookup).unwrap().pid, 20);
        // The same code over a table with the helper's name added resolves it to the root.
        static WITH_HELPER: &[CallApp] = &[CallApp {
            id: "zoom",
            display: "Zoom",
            kind: CallKind::App,
            exes: &["zoom.exe", "zoomnewhelper.exe"],
        }];
        let r = call_app_in(WITH_HELPER, 30, 60, lookup).unwrap();
        assert_eq!((r.app.id, r.pid), ("zoom", 20));
    }

    fn window(pid: u32) -> WindowInfo {
        WindowInfo {
            pid,
            visible: true,
            titled: true,
            cloaked: false,
            tool: false,
        }
    }

    /// VB L-2: the guess skips Whisper, hidden, untitled and cloaked windows (a browser on another
    /// virtual desktop says it's visible but is cloaked). Fake windows only: no real desktop.
    #[test]
    fn the_call_window_is_the_first_one_the_user_can_see_that_isnt_whisper() {
        let own = 60;
        let z_order = [
            window(own),
            WindowInfo {
                cloaked: true,
                ..window(20)
            },
            WindowInfo {
                visible: false,
                ..window(21)
            },
            WindowInfo {
                titled: false,
                ..window(22)
            },
            WindowInfo {
                tool: true,
                ..window(23)
            },
            window(0),
            window(30),
            window(40),
        ];
        assert_eq!(pick_call_window(z_order, own), Some(30));
        assert_eq!(pick_call_window([window(own)], own), None);
        assert_eq!(pick_call_window(Vec::<WindowInfo>::new(), own), None);
    }
}
