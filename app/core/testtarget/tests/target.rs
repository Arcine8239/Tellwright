//! Desktop suite: starts the real window. Run with `--features desktop-tests` (scripts/app-check.ps1 does, under locks/desktop).
#![cfg(all(windows, feature = "desktop-tests"))]

use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    ChildWindowFromPoint, FindWindowExW, GetParent, GetWindowRect, GetWindowThreadProcessId,
    SendMessageW, WM_GETTEXT, WM_SETTEXT,
};

struct Target(Child);

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Waits for the text box of the target window this test started. Another WhisperTestTarget (a stale
/// run or another worktree's test) has a different process id and is skipped. The top-level window
/// is findable before its EDIT child exists, so both are waited for.
fn find_edit(pid: u32) -> HWND {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut after = None;
        while let Ok(top) =
            unsafe { FindWindowExW(None, after, PCWSTR::null(), w!("WhisperTestTarget")) }
        {
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(top, Some(&mut owner)) };
            if owner == pid {
                if let Ok(edit) =
                    unsafe { FindWindowExW(Some(top), None, w!("EDIT"), PCWSTR::null()) }
                {
                    return edit;
                }
            }
            after = Some(top);
        }
        assert!(
            Instant::now() < deadline,
            "our WhisperTestTarget window with its text box never appeared"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn target_window_accepts_text() {
    let target = Target(
        Command::new(env!("CARGO_BIN_EXE_testtarget"))
            .spawn()
            .unwrap(),
    );
    let edit = find_edit(target.0.id());

    let text: Vec<u16> = "abc\0".encode_utf16().collect();
    unsafe { SendMessageW(edit, WM_SETTEXT, None, Some(LPARAM(text.as_ptr() as isize))) };

    let mut buf = [0u16; 64];
    let n = unsafe {
        SendMessageW(
            edit,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
    };
    assert_eq!(String::from_utf16_lossy(&buf[..n.0 as usize]), "abc");
}

/// d239: the F2 harness may click testtarget only in a blank part of its own client area, so the
/// text box starts below a strip with no control in it.
#[test]
fn a_blank_strip_above_the_text_box_belongs_to_the_window_itself() {
    let target = Target(
        Command::new(env!("CARGO_BIN_EXE_testtarget"))
            .spawn()
            .unwrap(),
    );
    let edit = find_edit(target.0.id());
    let top = unsafe { GetParent(edit) }.unwrap();
    let mut origin = POINT::default();
    let mut box_at = RECT::default();
    unsafe {
        assert!(ClientToScreen(top, &mut origin).as_bool());
        GetWindowRect(edit, &mut box_at).unwrap();
    }
    let strip = box_at.top - origin.y;
    assert!(strip >= 32, "the strip above the text box is {strip} px");
    let middle = POINT {
        x: (box_at.right - box_at.left) / 2,
        y: strip / 2,
    };
    assert_eq!(unsafe { ChildWindowFromPoint(top, middle) }, top);
}
