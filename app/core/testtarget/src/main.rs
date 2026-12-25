//! A top-level window titled `WhisperTestTarget` holding one multiline EDIT control below a blank
//! strip of the window's own client area (d239: where the F2 harness may click it). Desktop tests
//! type or paste into it, find it with `FindWindowW` and read it back with `WM_GETTEXT`. The window
//! hands keyboard focus to the text box. With `--no-edit` it has no text box: a plain window that
//! exposes no caret or text element.
//!
//! For the end-to-end harness it also reads commands on stdin (`commands`): `front`, `text`,
//! `enter` and `esc`, one reply line each on stdout. `esc` checks the foreground window right
//! before the key is sent, and a refusal names only that window's process image (d192).
//!
//! A slow reader for the paste tests (d240): `--paste-delay=<ms>` makes the text box wait that
//! long before it reads the clipboard for a paste, and `--no-paste` makes it never read it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))]
mod commands;

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// The blank strip above the text box, in pixels: no control is in it.
    const STRIP: i32 = 48;

    /// F24 releases the window has received (the `f24` command).
    static F24_SEEN: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_SIZE => {
                // Keep the text box filling the window below the blank strip.
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, w!("EDIT"), None) {
                    let (w, h) = ((lp.0 & 0xFFFF) as i32, ((lp.0 >> 16) & 0xFFFF) as i32);
                    let _ = MoveWindow(edit, 0, STRIP, w, (h - STRIP).max(0), true);
                }
                LRESULT(0)
            }
            // Typing goes to the text box whenever the window gets focus or is activated. The
            // window first gets focus while it is created, before the text box exists, and a
            // later activation alone sends no WM_SETFOCUS, so WM_ACTIVATE does it too.
            WM_SETFOCUS => {
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, w!("EDIT"), None) {
                    let _ = SetFocus(Some(edit));
                }
                LRESULT(0)
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 != WA_INACTIVE => {
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, w!("EDIT"), None) {
                    let _ = SetFocus(Some(edit));
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    /// The text box's own window procedure, and how long it waits before a paste (`u64::MAX`:
    /// it never pastes). Set only for a slow reader.
    static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);
    static PASTE_DELAY: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn slow_edit(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // A paste: WM_PASTE, or the Ctrl+V character the text box turns into one.
        if msg == WM_PASTE || (msg == WM_CHAR && wp.0 == 0x16) {
            match PASTE_DELAY.load(Ordering::Acquire) {
                u64::MAX => return LRESULT(0),
                ms => std::thread::sleep(std::time::Duration::from_millis(ms)),
            }
        }
        // SAFETY: the value SetWindowLongPtrW returned for this window: its own procedure.
        let own: WNDPROC = std::mem::transmute(EDIT_PROC.load(Ordering::Acquire));
        CallWindowProcW(own, hwnd, msg, wp, lp)
    }

    /// The delay `--no-paste` or `--paste-delay=<ms>` asks for.
    fn paste_delay() -> Option<u64> {
        std::env::args().find_map(|a| match a.as_str() {
            "--no-paste" => Some(u64::MAX),
            other => other.strip_prefix("--paste-delay=")?.parse().ok(),
        })
    }

    /// The window as the stdin commands see it (handles kept as numbers, so they cross threads).
    struct Win {
        top: isize,
        edit: Option<isize>,
    }

    fn hwnd(v: isize) -> HWND {
        HWND(v as *mut core::ffi::c_void)
    }

    /// One press and release of `vk`, into whatever window is in front: callers check that first.
    fn send_key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
            KEYEVENTF_KEYUP,
        };
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let before = tick();
        // SAFETY: two fully initialised INPUTs.
        unsafe {
            SendInput(
                &[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)],
                std::mem::size_of::<INPUT>() as i32,
            );
        }
        report_own_input(before);
    }

    /// The clock `GetLastInputInfo` stamps input with.
    fn tick() -> u32 {
        // SAFETY: no arguments, no state.
        unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
    }

    /// d313: the unattended run stops on input it can't account for, so each key says when it was
    /// sent: a "<before> <after>" line of tick counts in the file WHISPER_TEST_F24_LOG names (nothing
    /// without it). This program only exists for tests, so no feature gates it.
    fn report_own_input(before: u32) {
        use std::io::Write;
        let line = format!("{before} {}\n", tick());
        let Some(path) = std::env::var_os("WHISPER_TEST_F24_LOG") else {
            return;
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(mut file) = file {
            // One write, so lines from the tests, the app and this program don't mix.
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// The file name of the process image that owns `window` (`chrome.exe`), if Windows tells us.
    /// Only the image: never the window's title or class, which can hold the user's private text.
    fn process_name(window: isize) -> Option<String> {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let mut pid = 0u32;
        // SAFETY: `pid` outlives the call; the process handle is closed before returning.
        unsafe {
            GetWindowThreadProcessId(hwnd(window), Some(&mut pid));
            if pid == 0 {
                return None;
            }
            let access = PROCESS_QUERY_LIMITED_INFORMATION;
            let process = OpenProcess(access, false, pid).ok()?;
            let mut buf = vec![0u16; 32_768];
            let mut len = buf.len() as u32;
            let read = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            read.ok()?;
            let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
            commands::image_file_name(&path)
        }
    }

    impl commands::Window for Win {
        fn bring_front(&self) -> bool {
            // SAFETY: plain Win32 calls on our own window handle.
            unsafe {
                let _ = SetForegroundWindow(hwnd(self.top));
            }
            self.in_front()
        }
        fn in_front(&self) -> bool {
            // SAFETY: no arguments.
            unsafe { GetForegroundWindow() }.0 as isize == self.top
        }
        fn text(&self) -> Option<String> {
            let edit = hwnd(self.edit?);
            // SAFETY: the buffer is as long as the length asked for plus the terminator.
            unsafe {
                let len = SendMessageW(edit, WM_GETTEXTLENGTH, None, None).0.max(0) as usize;
                let mut buf = vec![0u16; len + 1];
                let n = SendMessageW(
                    edit,
                    WM_GETTEXT,
                    Some(WPARAM(buf.len())),
                    Some(LPARAM(buf.as_mut_ptr() as isize)),
                );
                Some(String::from_utf16_lossy(
                    &buf[..(n.0.max(0) as usize).min(len)],
                ))
            }
        }
        fn press_enter(&self) {
            send_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN);
        }
        fn press_esc(&self) -> Result<(), String> {
            // Checked right before the key goes out: never a global Esc while another window
            // could have focus (d192).
            // SAFETY: no arguments.
            let foreground = unsafe { GetForegroundWindow() }.0 as isize;
            commands::esc_allowed(foreground, self.top, process_name)?;
            send_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE);
            Ok(())
        }
        fn f24_seen(&self) -> u32 {
            F24_SEEN.load(Ordering::Acquire)
        }
        fn press_f24(&self) {
            send_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_F24);
        }
    }

    let with_edit = !std::env::args().any(|a| a == "--no-edit");

    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = w!("WhisperTestTargetClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: windows::Win32::Graphics::Gdi::GetSysColorBrush(
                windows::Win32::Graphics::Gdi::COLOR_BTNFACE,
            ),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let top = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("WhisperTestTarget"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            480,
            320,
            None,
            None,
            Some(instance),
            None,
        )?;
        if with_edit {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                None,
                WS_CHILD
                    | WS_VISIBLE
                    | WS_VSCROLL
                    | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
                0,
                STRIP,
                480,
                320 - STRIP,
                Some(top),
                None,
                Some(instance),
                None,
            )?;
            if let Ok(edit) = FindWindowExW(Some(top), None, w!("EDIT"), None) {
                let _ = SetFocus(Some(edit));
                if let Some(ms) = paste_delay() {
                    PASTE_DELAY.store(ms, Ordering::Release);
                    let slow: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                        slow_edit;
                    let own = SetWindowLongPtrW(edit, GWLP_WNDPROC, slow as usize as isize);
                    EDIT_PROC.store(own, Ordering::Release);
                }
            }
        }

        // The harness's commands (decision 111 §2): read on their own thread; stdin closing (or
        // none at all) ends it, and the window works as before.
        let edit = FindWindowExW(Some(top), None, w!("EDIT"), None).ok();
        let win = Win {
            top: top.0 as isize,
            edit: edit.map(|e| e.0 as isize),
        };
        let _ = std::thread::Builder::new()
            .name("commands".into())
            .spawn(move || {
                use std::io::{BufRead, Write};
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{}", commands::handle(&line, &win));
                    let _ = out.flush();
                }
            });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Counted here: the keystroke is addressed to whichever control has the focus.
            if msg.message == WM_KEYUP
                && msg.wParam.0
                    == usize::from(windows::Win32::UI::Input::KeyboardAndMouse::VK_F24.0)
            {
                F24_SEEN.fetch_add(1, Ordering::AcqRel);
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
