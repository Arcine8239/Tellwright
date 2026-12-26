//! The focus target chain and the saved target (D1-INPUT).

use crate::ipc::dictation::Rect;

/// What kind of thing has focus. `Desktop`: the foreground is `Progman`, `WorkerW` or
/// `Shell_TrayWnd`, or nothing has focus. `Unknown`: an app that exposes no caret or element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    TextBox,
    Unknown,
    Desktop,
}

/// Where dictated text will go, captured when the keybind is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub hwnd: isize,
    pub exe: String,
    pub title: String,
    pub caret: Option<Rect>,
    pub element: Option<Rect>,
    pub elevated: bool,
    pub kind: TargetKind,
    /// The window's process and GUI thread when captured, so a closed window whose handle was
    /// reused by another app is never pasted into (`same_window`).
    pub pid: u32,
    pub thread: u32,
}

/// The target under the foreground window.
#[cfg(windows)]
pub fn capture() -> Target {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: no arguments; a null window is handled by `capture_window`.
    capture_window(unsafe { GetForegroundWindow() }.0 as isize)
}

/// The target for one top-level window. The spot to highlight is the caret (from the window's GUI
/// thread), else the focused UI Automation element when it is a text control, else none.
/// shortcut: no UIA `TextPattern2` caret (browsers and Electron report a caret through the GUI
/// thread or a focused edit element); add it if a target shows no highlight.
#[cfg(windows)]
pub fn capture_window(hwnd: isize) -> Target {
    let class = if hwnd == 0 {
        String::new()
    } else {
        class_of(hwnd)
    };
    let (exe, elevated) = if hwnd == 0 {
        (String::new(), false)
    } else {
        super::foreground::process_of(hwnd)
    };
    let shell = kind_for(hwnd, &class, true) == TargetKind::Desktop;
    let caret = if shell { None } else { gui_caret(hwnd) };
    let element = if shell { None } else { uia_text_element(hwnd) };
    let (pid, thread) = owner_of(hwnd);
    Target {
        pid,
        thread,
        hwnd,
        title: if hwnd == 0 {
            String::new()
        } else {
            super::foreground::title_of(hwnd)
        },
        exe,
        kind: kind_for(hwnd, &class, caret.is_some() || element.is_some()),
        caret,
        element,
        elevated,
    }
}

/// The window's process id and GUI thread id, `(0, 0)` for no window or a closed one.
#[cfg(windows)]
fn owner_of(hwnd: isize) -> (u32, u32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if hwnd == 0 {
        return (0, 0);
    }
    let mut pid = 0;
    // SAFETY: a window handle and an out parameter that outlives the call.
    let thread = unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
    if thread == 0 {
        return (0, 0);
    }
    (pid, thread)
}

/// Whether the saved target's window still exists and still belongs to the process and thread it
/// had when captured (a closed window's handle can be reused by another app).
#[cfg(windows)]
pub fn same_window(t: &Target) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    // SAFETY: IsWindow accepts any handle value.
    t.hwnd != 0
        && unsafe { IsWindow(Some(HWND(t.hwnd as *mut _))) }.as_bool()
        && owner_of(t.hwnd) == (t.pid, t.thread)
}

/// On unless a desktop test turns it off (`disable_front_fallback`).
#[cfg(windows)]
static FRONT_FALLBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// How many times `bring_to_front` went past a plain SetForegroundWindow into its fallback chain
/// (the F24 tap, the input attachment, the shell's switch). Read by tests that check a path never
/// gets there.
static FALLBACK_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn fallback_runs() -> usize {
    FALLBACK_RUNS.load(std::sync::atomic::Ordering::Acquire)
}

/// Test seam (rule 7): `bring_to_front` then only asks Windows (SetForegroundWindow) and never
/// taps F24, attaches input or switches windows, so a desktop test can't act on whatever window is
/// in front. Built only with `desktop-tests` (the app can't call it); process-wide and one way: a
/// test binary calls it at start.
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub fn disable_front_fallback() {
    FRONT_FALLBACK.store(false, std::sync::atomic::Ordering::Release);
}

#[cfg(windows)]
pub(crate) fn class_of(hwnd: isize) -> String {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 256];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { GetClassNameW(HWND(hwnd as *mut _), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The caret rectangle, in screen pixels, from the window's GUI thread.
#[cfg(windows)]
fn gui_caret(hwnd: isize) -> Option<Rect> {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };
    // SAFETY: `info` is sized for the call; handles come from the OS.
    unsafe {
        let thread = GetWindowThreadProcessId(HWND(hwnd as *mut _), None);
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &mut info).ok()?;
        let r = info.rcCaret;
        if info.hwndCaret.is_invalid() || (r.right - r.left <= 0 && r.bottom - r.top <= 0) {
            return None;
        }
        let mut origin = POINT {
            x: r.left,
            y: r.top,
        };
        ClientToScreen(info.hwndCaret, &mut origin).ok().ok()?;
        Some(Rect {
            x: origin.x,
            y: origin.y,
            width: (r.right - r.left).max(1),
            height: (r.bottom - r.top).max(1),
        })
    }
}

/// The focused UI Automation element's rectangle, when it belongs to this window's process and is a
/// text control (an edit or a document, or anything with a writable value).
#[cfg(windows)]
fn uia_text_element(hwnd: isize) -> Option<Rect> {
    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationValuePattern, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_ValuePatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    // SAFETY: COM calls on an MTA thread (initialised here if it wasn't); every interface is
    // released on drop.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let el = uia.GetFocusedElement().ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
        if el.CurrentProcessId().ok()? as u32 != pid {
            return None;
        }
        let ty = el.CurrentControlType().ok()?;
        let writable_value = el
            .GetCurrentPattern(UIA_ValuePatternId)
            .ok()
            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
            .and_then(|v| v.CurrentIsReadOnly().ok())
            .is_some_and(|ro| !ro.as_bool());
        if ty != UIA_EditControlTypeId && ty != UIA_DocumentControlTypeId && !writable_value {
            return None;
        }
        let r = el.CurrentBoundingRectangle().ok()?;
        (r.right > r.left && r.bottom > r.top).then(|| Rect {
            x: r.left,
            y: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        })
    }
}

/// Brings the window to the front, attaching to the foreground thread's input if Windows refuses.
/// True when it ends up in front.
///
/// The fallback (an F24 tap, an input attachment, the shell's switch) acts at the user's own
/// keybind, so two rules hold (chief of staff's ruling under rule 7): it is only ever called with
/// the saved target the user was dictating into, never any other window (and `insert` checks
/// `same_window` first); and desktop tests turn the fallback off (`disable_front_fallback`), so in
/// a test this only asks Windows and never acts on a window outside the test.
#[cfg(windows)]
pub fn bring_to_front(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let target = HWND(hwnd as *mut _);
    // SAFETY: window calls on handles from the OS; the input attachment is undone before return.
    unsafe {
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        if GetForegroundWindow() == target || SetForegroundWindow(target).as_bool() {
            return GetForegroundWindow() == target;
        }
        if !FRONT_FALLBACK.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        FALLBACK_RUNS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        // Windows lets a process take the foreground when it sent the last input. A harmless F24
        // press (no app acts on it) gives us that right, as the user's keybind did a moment ago.
        tap_f24();
        if SetForegroundWindow(target).as_bool() && GetForegroundWindow() == target {
            return true;
        }
        // AttachThreadInput needs a message queue on this thread too; a worker or test thread
        // has none until it asks for one.
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
            &mut msg,
            None,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE,
        );
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let ours = GetCurrentThreadId();
        let attached = fg_thread != 0
            && fg_thread != ours
            && windows::Win32::System::Threading::AttachThreadInput(ours, fg_thread, true)
                .as_bool();
        let _ = BringWindowToTop(target);
        let _ = SetForegroundWindow(target);
        // No SetFocus here: activation returns focus to the control the user was in; focusing the
        // frame would take it away from that control.
        if attached {
            let _ = windows::Win32::System::Threading::AttachThreadInput(ours, fg_thread, false);
        }
        if GetForegroundWindow() != target {
            // Last resort: the shell's own switch (what Alt+Tab uses), allowed when the others
            // are refused by the foreground lock.
            windows::Win32::UI::WindowsAndMessaging::SwitchToThisWindow(target, true);
            for _ in 0..10 {
                if GetForegroundWindow() == target {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        GetForegroundWindow() == target
    }
}

/// Asks Windows to bring the window forward with SetForegroundWindow, and nothing more: no F24
/// tap, no input attachment, no shell switch (chief of staff's ruling on VB r3-F1). For the app's
/// own overlay, and for handing focus back outside the user's keybind, where forcing the foreground
/// would act on the user's session without an action of theirs. Windows may refuse (the foreground
/// lock); the caller then asks for the user's click. True when the window ends up in front.
#[cfg(windows)]
pub fn set_foreground_only(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
    if hwnd == 0 {
        return false;
    }
    let target = HWND(hwnd as *mut _);
    // SAFETY: plain window calls on a handle the caller owns or captured.
    unsafe {
        if GetForegroundWindow() == target {
            return true;
        }
        SetForegroundWindow(target).as_bool() && GetForegroundWindow() == target
    }
}

#[cfg(not(windows))]
pub fn set_foreground_only(_hwnd: isize) -> bool {
    false
}

/// A second launch signals the running copy through the single-instance plugin and exits, and the
/// running copy shows its window. Only this copy, just opened, may take the foreground, so it hands
/// that right on first; the plugin (2.4.0) doesn't. `identifier` names the plugin's hidden window;
/// any process can make a window of that name, so the grant goes only to this same program.
/// Nothing happens when no copy runs.
#[cfg(windows)]
pub fn hand_foreground_to_running_copy(identifier: &str) {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let pid = std::env::current_exe()
        .ok()
        .and_then(|own| copy_to_grant(identifier, &own));
    if let Some(pid) = pid {
        // SAFETY: a grant to a process, refused if this one has no right to give.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
    }
}

/// The process to hand the foreground to: the owner of the plugin's window, if it runs `own`.
#[cfg(windows)]
fn copy_to_grant(identifier: &str, own: &std::path::Path) -> Option<u32> {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
    let class = HSTRING::from(format!("{identifier}-sic"));
    let name = HSTRING::from(format!("{identifier}-siw"));
    let mut pid = 0;
    // SAFETY: a window lookup by name, and its owner's process id.
    unsafe {
        let hwnd = FindWindowW(&class, &name).ok()?;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    same_program(&image_of(pid)?, own).then_some(pid)
}

/// The full path of the program running as `pid`.
#[cfg(windows)]
pub(crate) fn image_of(pid: u32) -> Option<std::path::PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: the handle is closed here; the buffer outlives the call that fills it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut name = vec![0u16; 32768];
        let mut len = name.len() as u32;
        let path = PWSTR(name.as_mut_ptr());
        let asked = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path, &mut len);
        let _ = CloseHandle(process);
        asked.ok()?;
        Some(String::from_utf16_lossy(&name[..len as usize]).into())
    }
}

/// Whether two paths name the same program file: links resolved, letter case aside. A path that
/// can't be resolved matches nothing.
#[cfg(windows)]
fn same_program(a: &std::path::Path, b: &std::path::Path) -> bool {
    let real = |path: &std::path::Path| {
        std::fs::canonicalize(path)
            .ok()
            .map(|p| p.to_string_lossy().to_lowercase())
    };
    real(a).is_some_and(|a| real(b) == Some(a))
}

/// The clock `GetLastInputInfo` stamps input with, for `report_own_input`.
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub fn input_tick() -> u32 {
    // SAFETY: no arguments, no state.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
}

/// d313: the unattended desktop run stops on input it can't account for, and an injected key is
/// input. So with `desktop-tests` what this code sends says when: a "<before> <after>" line of tick
/// counts, appended to the file WHISPER_TEST_F24_LOG names (nothing without it; the name is from the
/// first sender, F24). `before` is `input_tick()` read just before the send; call this right after it.
/// A line that can't be written is dropped, and the run then stops on that input. Not in the shipped app.
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub fn report_own_input(before: u32) {
    use std::io::Write;
    let line = format!("{before} {}\n", input_tick());
    let Some(path) = std::env::var_os("WHISPER_TEST_F24_LOG") else {
        return;
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    if let Ok(mut file) = file {
        // One write, so lines from the test and the app under test don't mix.
        let _ = file.write_all(line.as_bytes());
    }
}

/// One F24 key press and release, as our own input (see `bring_to_front`).
#[cfg(windows)]
fn tap_f24() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VK_F24,
    };
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_F24,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    #[cfg(feature = "desktop-tests")]
    let before = input_tick();
    // SAFETY: two fully initialised INPUTs.
    unsafe {
        SendInput(
            &[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        );
    }
    #[cfg(feature = "desktop-tests")]
    report_own_input(before);
}

/// The kind for a top-level window class, and whether a caret or a focused element was found.
pub(crate) fn kind_for(hwnd: isize, class: &str, has_spot: bool) -> TargetKind {
    if hwnd == 0 || matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd") {
        TargetKind::Desktop
    } else if has_spot {
        TargetKind::TextBox
    } else {
        TargetKind::Unknown
    }
}

#[cfg(all(test, windows))]
mod foreground_only_tests {
    use super::*;

    /// VB r3-F1: the overlay's path asks Windows once and never reaches `bring_to_front`'s
    /// fallback chain (no F24, no attachment, no switch), whatever Windows answers.
    #[test]
    fn set_foreground_only_never_runs_the_fallbacks() {
        let before = fallback_runs();
        assert!(!set_foreground_only(0));
        // A handle that names no window: Windows refuses, and nothing more is tried.
        assert!(!set_foreground_only(0x7fff_fff0));
        assert_eq!(fallback_runs(), before);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn the_foreground_right_goes_only_to_the_same_program() {
        use std::path::{Path, PathBuf};
        let own = std::env::current_exe().unwrap();
        let running = super::image_of(std::process::id()).unwrap();
        assert!(
            super::same_program(&running, &own),
            "{running:?} != {own:?}"
        );
        let shouted = PathBuf::from(own.to_string_lossy().to_uppercase());
        assert!(super::same_program(&shouted, &own));
        let other = Path::new(r"C:\Windows\System32\cmd.exe");
        assert!(!super::same_program(other, &own));
        let gone = Path::new(r"C:\no\such\app.exe");
        assert!(!super::same_program(gone, gone), "unresolved is no match");
        assert_eq!(super::image_of(0), None);
    }

    /// A window with the plugin's class and title, owned by a program other than the one asking,
    /// gets no grant. The window here is the test's own; the asking copy is played by cmd.exe.
    #[cfg(windows)]
    #[test]
    fn a_window_another_program_owns_gets_no_grant() {
        use std::path::Path;
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WINDOW_EX_STYLE,
            WNDCLASSW, WS_OVERLAPPED,
        };
        unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        let id = format!("local.whisper.test-grant-{}", std::process::id());
        let class = HSTRING::from(format!("{id}-sic"));
        let title = HSTRING::from(format!("{id}-siw"));
        let own = std::env::current_exe().unwrap();
        assert_eq!(super::copy_to_grant(&id, &own), None, "no copy runs");
        let registered = WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        // SAFETY: the class name and the procedure outlive the window, destroyed below.
        let window = unsafe {
            assert_ne!(RegisterClassW(&registered), 0);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                &class,
                &title,
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let ours = super::copy_to_grant(&id, &own);
        let theirs = super::copy_to_grant(&id, Path::new(r"C:\Windows\System32\cmd.exe"));
        // SAFETY: the window made above.
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!(ours, Some(std::process::id()));
        assert_eq!(theirs, None);
    }

    use super::*;

    #[test]
    fn shell_windows_and_no_window_are_desktop() {
        for class in ["Progman", "WorkerW", "Shell_TrayWnd"] {
            assert_eq!(kind_for(7, class, true), TargetKind::Desktop, "{class}");
        }
        assert_eq!(kind_for(0, "", false), TargetKind::Desktop);
    }

    #[test]
    fn caret_or_element_is_a_text_box_else_unknown() {
        assert_eq!(kind_for(7, "Notepad", true), TargetKind::TextBox);
        assert_eq!(
            kind_for(7, "ConsoleWindowClass", false),
            TargetKind::Unknown
        );
    }
}
