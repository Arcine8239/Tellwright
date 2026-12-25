//! Desktop suite for D1-WINDOWS: the real app shows its overlay (through the desktop-tests hook
//! `WHISPER_TEST_SHOW_OVERLAY`) over a `testtarget.exe` window. Run with `--features desktop-tests`
//! (scripts/app-check.ps1 does, under locks/desktop). One test at a time (`serial`).
#![cfg(all(windows, feature = "desktop-tests"))]

mod common;

use serial_test::serial;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetForegroundWindow, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint, GA_ROOT,
};

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The built app in portable mode in `dir` (as tests/startup.rs), so it keeps its data there.
fn portable_app(dir: &Path) -> PathBuf {
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"),
        &dir.join("resources"),
    );
    let exe = Path::new(env!("CARGO_BIN_EXE_whisper-core"));
    for entry in std::fs::read_dir(exe.parent().unwrap()).unwrap().flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
            std::fs::copy(&p, dir.join(p.file_name().unwrap())).unwrap();
        }
    }
    let copy = dir.join(exe.file_name().unwrap());
    std::fs::copy(exe, &copy).unwrap();
    std::fs::write(dir.join("portable"), "Whisper Portable Mode").unwrap();
    common::seed_past_first_run(dir);
    copy
}

struct Find {
    pid: u32,
    title: &'static str,
    hwnd: isize,
}

unsafe extern "system" fn find(hwnd: HWND, lp: LPARAM) -> BOOL {
    let f = &mut *(lp.0 as *mut Find);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let mut t = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut t) as usize;
    if pid == f.pid && String::from_utf16_lossy(&t[..n]) == f.title {
        f.hwnd = hwnd.0 as isize;
        return false.into();
    }
    true.into()
}

/// The process's top-level window with this title, waiting up to `within`.
fn window(pid: u32, title: &'static str, within: Duration) -> Option<HWND> {
    let mut f = Find {
        pid,
        title,
        hwnd: 0,
    };
    let t = Instant::now();
    while f.hwnd == 0 && t.elapsed() < within {
        unsafe {
            let _ = EnumWindows(Some(find), LPARAM(&mut f as *mut Find as isize));
        }
        if f.hwnd == 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    (f.hwnd != 0).then_some(HWND(f.hwnd as *mut _))
}

/// Physical pixels in this test process, as the app uses (t6-vf-166/171). Process-wide, so every
/// test sets it through the launch helpers, whichever test runs first. Already set is fine. False
/// (with a skip note) when the awareness in force isn't per-monitor v2 afterwards: Windows refused
/// it, so pointer and window reads here would be logical pixels and every check would mislead
/// (t6-vf-172).
fn dpi_aware() -> bool {
    use windows::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    // SAFETY: process and thread DPI settings, no pointers.
    let aware = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    }
    .as_bool();
    if !aware {
        eprintln!(
            "skipped: Windows refused per-monitor DPI awareness for this test process, so its \
             pointer and window reads would be logical pixels; this run checked nothing"
        );
    }
    aware
}

/// A testtarget window, in front or not: for tests that only need its place on screen. `None`
/// (with a note) when a Whisper is already running or Windows refused this process DPI awareness.
fn testtarget_anywhere() -> Option<(Proc, HWND)> {
    if !dpi_aware() || common::another_whisper_running() {
        return None;
    }
    let p = Proc(Command::new(common::testtarget_exe()).spawn().unwrap());
    let hwnd =
        window(p.0.id(), "WhisperTestTarget", Duration::from_secs(10)).expect("no testtarget");
    std::thread::sleep(Duration::from_millis(300));
    Some((p, hwnd))
}

/// libtest can't skip a test at run time (it reports ok), so this line says it checked nothing. It
/// goes to stderr itself, which libtest doesn't capture, and keeps the "skipped: " that
/// app-check.ps1 and user-session.ps1 count.
fn not_run(reason: &str) {
    use std::io::Write;
    let test = std::thread::current();
    let _ = writeln!(
        std::io::stderr(),
        "\nskipped: not run: {reason} [{}]",
        test.name().unwrap_or("unnamed test")
    );
}

/// One bare F24 (no app acts on it, d302), said to the run's watcher (d313).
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
    let before = whisper_core::input::focus::input_tick();
    // SAFETY: two fully initialised INPUTs. A blocked tap needs no check of its own: what follows
    // it then fails or says it did not run.
    unsafe {
        SendInput(
            &[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    whisper_core::input::focus::report_own_input(before);
}

/// Asks Windows to bring the test's own window forward; refused, one F24 makes this process the one
/// that sent the last input and it asks once more (d311, as input_desktop's `ask_front`). No click,
/// no input attachment, and no other window is moved or closed.
fn ask_front(hwnd: HWND) -> bool {
    if !common::bring_to_front(hwnd) {
        tap_f24();
        common::bring_to_front(hwnd);
    }
    pump(300);
    // SAFETY: a plain read.
    unsafe { GetForegroundWindow() == hwnd }
}

/// A testtarget window in front, or `None` (with a note) when the test must skip: a Whisper is
/// already running, Windows refused this process DPI awareness, or Windows won't bring testtarget
/// forward (rule 7: no injection to force it).
fn testtarget() -> Option<(Proc, HWND)> {
    if !dpi_aware() || common::another_whisper_running() {
        return None;
    }
    let exe = common::testtarget_exe();
    let p = Proc(Command::new(exe).spawn().unwrap());
    let hwnd =
        window(p.0.id(), "WhisperTestTarget", Duration::from_secs(10)).expect("no testtarget");
    if !common::bring_to_front(hwnd) {
        not_run("Windows kept another window in front of testtarget");
        return None;
    }
    std::thread::sleep(Duration::from_millis(300));
    Some((p, hwnd))
}

fn rect_of(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r).unwrap() };
    r
}

/// Starts the app showing its overlay at `spec`; returns the app and the overlay's window.
fn app_with_overlay(dir: &Path, spec: &str, times: u32) -> (Proc, HWND) {
    app_with_overlay_then(dir, spec, times, "")
}

/// As `app_with_overlay`, then `then` (`hide` or `focusable`) after the last show.
fn app_with_overlay_then(dir: &Path, spec: &str, times: u32, then: &str) -> (Proc, HWND) {
    app_with_overlay_env(dir, spec, times, then, &[])
}

/// As `app_with_overlay_then`, with more environment for the hook.
fn app_with_overlay_env(
    dir: &Path,
    spec: &str,
    times: u32,
    then: &str,
    env: &[(&str, &str)],
) -> (Proc, HWND) {
    let exe = portable_app(dir);
    let mut cmd = Command::new(exe);
    cmd.env("WHISPER_TEST_INSTANCE", "1")
        .env("WHISPER_TEST_SHOW_OVERLAY", spec)
        .env("WHISPER_TEST_SHOW_TIMES", times.to_string())
        .env("WHISPER_TEST_THEN", then)
        .envs(env.iter().copied());
    let app = Proc(cmd.spawn().unwrap());
    let overlay = window(app.0.id(), "Tellwright overlay", Duration::from_secs(15))
        .expect("no overlay window");
    std::thread::sleep(Duration::from_millis(500 * u64::from(times) + 1500));
    (app, overlay)
}

/// Reads `hwnd`'s extended style until `done` holds or `within` runs out; returns the last style
/// read and whether `done` held. One read after a fixed sleep flaked under start-up load in 16k
/// (VB, #17 Low): the style change can land after the sleep.
fn ex_style_until(hwnd: HWND, within: Duration, done: impl Fn(u32) -> bool) -> (u32, bool) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE};
    let until = Instant::now() + within;
    loop {
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if done(style) {
            return (style, true);
        }
        if Instant::now() >= until {
            return (style, false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The overlay over testtarget's client area, in physical pixels.
fn spec_over(target: HWND) -> (String, RECT) {
    let r = rect_of(target);
    let inner = RECT {
        left: r.left + 40,
        top: r.top + 60,
        right: r.left + 40 + 300,
        bottom: r.top + 60 + 120,
    };
    (
        format!("{},{},{},{}", inner.left, inner.top, 300, 120),
        inner,
    )
}

/// Whether the window's own client pixels hold more than one colour: `Some(true)` when they do,
/// `Some(false)` when every pixel is the same, `None` when Windows won't render the window. The
/// sample is PrintWindow (client area, PW_RENDERFULLCONTENT so WebView2's composed content is
/// included) into a zeroed 32-bit DIB: the window's own content only, so nothing on the desktop
/// behind it or in front of it can change the answer.
fn draws_something(hwnd: HWND) -> Option<bool> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    #[link(name = "user32")]
    extern "system" {
        // user32's PrintWindow: the windows crate has it only under Win32_Storage_Xps, a feature
        // the app doesn't build.
        fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> BOOL;
    }
    // PW_CLIENTONLY | PW_RENDERFULLCONTENT.
    const FLAGS: u32 = 0x1 | 0x2;
    let mut c = RECT::default();
    unsafe { GetClientRect(hwnd, &mut c) }.ok()?;
    let (w, h) = (c.right - c.left, c.bottom - c.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a DC and a DIB made, used and freed here; while the DIB lives, `bits` points at its
    // w * h 32-bit pixels.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let made = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let Ok(dib) = made else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, dib.into());
        let printed = PrintWindow(hwnd, dc, FLAGS).as_bool() && !bits.is_null();
        let answer = printed.then(|| {
            let px = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
            px.iter().any(|&p| p != px[0])
        });
        let _ = SelectObject(dc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(dc);
        answer
    }
}

/// The overlay is shown and draws (t6-vf-108). Its own pixels are sampled (`draws_something`):
/// first with nothing to show, where they must all be one colour (the control: a sample that sees
/// something in a blank page can't tell a drawn overlay from a blank one, so the run skips), then
/// with the page given a session's first events (`WHISPER_TEST_OVERLAY_CONTENT`), where they must
/// hold more than one. A blank, transparent page samples as one colour whatever is behind it, so
/// it can't pass.
#[test]
#[serial]
fn overlay_is_visible() {
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, _) = spec_over(target);
    let (app, overlay) = app_with_overlay(dir.path(), &spec, 1);
    assert!(unsafe { IsWindowVisible(overlay) }.as_bool());
    match draws_something(overlay) {
        None => {
            eprintln!(
                "skipped: Windows won't render the overlay for a pixel sample; this run checked \
                 nothing"
            );
            return;
        }
        Some(true) => {
            eprintln!(
                "skipped: the pixel sample sees something in an overlay with nothing to show, so \
                 it can't tell a drawn overlay from a blank one; this run checked nothing"
            );
            return;
        }
        Some(false) => {}
    }
    drop(app);

    let dir = tempfile::tempdir().unwrap();
    let content = [("WHISPER_TEST_OVERLAY_CONTENT", "1")];
    let (_app, overlay) = app_with_overlay_env(dir.path(), &spec, 1, "", &content);
    assert!(unsafe { IsWindowVisible(overlay) }.as_bool());
    // The page's events wait until it listens (overlay_gate, at most 3 s), then it animates in.
    let since = Instant::now();
    let mut drawn = draws_something(overlay);
    while drawn != Some(true) && since.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(200));
        drawn = draws_something(overlay);
    }
    assert_eq!(
        drawn,
        Some(true),
        "the overlay drew nothing after a Show (None: Windows wouldn't render it)"
    );
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn show_does_not_steal_focus() {
    let Some((_t, target)) = testtarget() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, _) = spec_over(target);
    let (_app, _overlay) = app_with_overlay(dir.path(), &spec, 1);
    assert_eq!(
        unsafe { GetForegroundWindow() },
        target,
        "the overlay took focus"
    );
}

/// The overlay covers the work area of the monitor holding the target rect (lead's ruling: its
/// 560 px stack sits above or below the box), in that monitor's own physical pixels.
#[test]
#[serial]
fn placement_matches_rect() {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, r) = spec_over(target);
    let (_app, overlay) = app_with_overlay(dir.path(), &spec, 1);
    let want = unsafe {
        let m = MonitorFromPoint(
            POINT {
                x: (r.left + r.right) / 2,
                y: (r.top + r.bottom) / 2,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(m, &mut info).ok().unwrap();
        info.rcWork
    };
    let got = rect_of(overlay);
    assert_eq!(
        (got.left, got.top, got.right, got.bottom),
        (want.left, want.top, want.right, want.bottom)
    );
}

/// Second monitor and mixed DPI (t6-vf-108): a rect in the middle of each monitor's work area puts
/// the overlay over exactly that work area (the monitor holding the rect's centre, as the app's
/// `work_area` picks it), in that monitor's physical pixels and at its DPI, so a move between
/// monitors of different scale doesn't leave it sized or scaled for the first. Skips with fewer
/// than two monitors attached.
#[test]
#[serial]
fn overlay_places_on_each_monitor() {
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        (*(lp.0 as *mut Vec<HMONITOR>)).push(m);
        true.into()
    }
    if !dpi_aware() || common::another_whisper_running() {
        return;
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    unsafe {
        let all = LPARAM(&mut monitors as *mut Vec<HMONITOR> as isize);
        let _ = EnumDisplayMonitors(None, None, Some(add), all);
    }
    if monitors.len() < 2 {
        eprintln!(
            "skipped: fewer than two monitors attached, and the second-monitor and mixed-DPI \
             placement check needs two; this run checked nothing"
        );
        return;
    }
    for m in monitors {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetMonitorInfoW(m, &mut info) }.ok().unwrap();
        let work = info.rcWork;
        let (mut dpi, mut _dpi_y) = (0, 0);
        unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi, &mut _dpi_y) }.unwrap();
        let (cx, cy) = ((work.left + work.right) / 2, (work.top + work.bottom) / 2);
        let dir = tempfile::tempdir().unwrap();
        let spec = format!("{},{},300,120", cx - 150, cy - 60);
        let (_app, overlay) = app_with_overlay(dir.path(), &spec, 1);
        let want = (work.left, work.top, work.right, work.bottom);
        let got = || {
            let r = rect_of(overlay);
            (r.left, r.top, r.right, r.bottom)
        };
        // A move to a monitor of another scale may be followed by Windows' DPI change: wait for
        // the final place (5 s backstop), then check it.
        let since = Instant::now();
        while got() != want && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            got(),
            want,
            "not over the work area of the monitor at {work:?}"
        );
        assert_eq!(
            unsafe { GetDpiForWindow(overlay) },
            dpi,
            "the overlay's DPI isn't its monitor's ({work:?})"
        );
    }
}

#[test]
#[serial]
fn clicks_pass_through_outside_buttons() {
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, r) = spec_over(target);
    let (_app, overlay) = app_with_overlay(dir.path(), &spec, 1);
    // No buttons reported: a point in the middle of the overlay hits testtarget underneath.
    let hit = unsafe {
        WindowFromPoint(POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        })
    };
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    assert_ne!(root, overlay, "the overlay caught the click");
}

/// A rect the overlay reports is clickable, the rest lets clicks through (VA vf-108). The pointer
/// is never moved (lead's ruling): the rect is put around wherever the pointer already is, in screen
/// pixels that the hook turns into the overlay's own (t6-vf-144: no guess at where the overlay's
/// client area starts or at its scale), and the overlay's click-through style (WS_EX_TRANSPARENT) is
/// read with the rect there and away.
#[test]
#[serial]
fn reported_rects_catch_clicks() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TRANSPARENT,
    };
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let (spec, _) = spec_over(target);
    // `None` when Windows won't say (a locked workstation, a secure desktop; t6-vf-174).
    let pointer = || {
        let mut c = POINT::default();
        unsafe { GetCursorPos(&mut c) }.ok().map(|_| (c.x, c.y))
    };
    let Some((cx, cy)) = pointer() else {
        eprintln!(
            "skipped: the pointer can't be read (a locked workstation?); this run checked nothing"
        );
        return;
    };
    // The style read with the rect in place, or `None` when the pointer moved meanwhile or can no
    // longer be read (either way the rect may not sit under it, so the read means nothing;
    // t6-vf-145, t6-vf-182). The pointer is read again right before the style.
    // `wait_clear`: the rect is under the pointer, so the style must clear; it is polled for up to
    // 10 s (VB style-L1: one read after a fixed sleep can flake under load), with the pointer read
    // on every pass. The window starts click-through, so the poll can't pass before the rect lands.
    // Away from the rect the bit must stay set, which polling can't prove: one read after the wait.
    let transparent_with = |rect: String, wait_clear: bool| -> Option<bool> {
        let dir = tempfile::tempdir().unwrap();
        let exe = portable_app(dir.path());
        let app = Proc(
            Command::new(exe)
                .env("WHISPER_TEST_INSTANCE", "1")
                .env("WHISPER_TEST_SHOW_OVERLAY", &spec)
                .env("WHISPER_TEST_RECTS", rect)
                .spawn()
                .unwrap(),
        );
        let overlay = window(app.0.id(), "Tellwright overlay", Duration::from_secs(15))
            .expect("no overlay window");
        let (style, moved) = if wait_clear {
            let moved = std::cell::Cell::new(false);
            let (style, _) = ex_style_until(overlay, Duration::from_secs(10), |s| {
                moved.set(moved.get() || pointer() != Some((cx, cy)));
                moved.get() || s & WS_EX_TRANSPARENT.0 == 0
            });
            (style, moved.get())
        } else {
            std::thread::sleep(Duration::from_millis(2500));
            let moved = pointer() != Some((cx, cy));
            let style = unsafe { GetWindowLongPtrW(overlay, GWL_EXSTYLE) } as u32;
            (style, moved)
        };
        drop(app);
        (!moved).then_some(style & WS_EX_TRANSPARENT.0 != 0)
    };
    // A 2x2 rect around the pointer. Residual, accepted (VA vf-127, t6-vf-173): from the pin to the
    // kill of this launch (as soon as the style clears, 10 s at most), a click the user makes without moving the pointer
    // always lands on the app under test, not on the window beneath. Once the pointer leaves the
    // 2x2 rect, clicks pass through again (and the run skips). The second launch's rect is away
    // from the pointer, so it catches no click.
    let Some(under) = transparent_with(format!("screen:{},{},2,2", cx - 1, cy - 1), true) else {
        eprintln!("skipped: the pointer moved or can't be read during the test");
        return;
    };
    assert!(
        !under,
        "with a reported rect under the pointer, the overlay still lets the click through"
    );
    let Some(away) = transparent_with(format!("screen:{},{},2,2", cx + 199, cy - 1), false) else {
        eprintln!("skipped: the pointer moved or can't be read during the test");
        return;
    };
    assert!(
        away,
        "away from the reported rect, the overlay caught the pointer"
    );
}

/// A call card brought back after a dictation is clickable again (cl-zoomui-card-rects-M1, d317).
/// No click and no call app: the probe reports a Zoom call (`WHISPER_TEST_CALL`), the dictation is
/// the keybind over stdin twice (start, then cancel, so nothing is typed), and what the core holds is
/// read from `WHISPER_TEST_RECTS_LOG`.
#[test]
#[serial]
fn a_call_card_back_after_a_dictation_has_its_rects() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("rects.log");
    let mut app = Proc(
        Command::new(portable_app(dir.path()))
            .env("WHISPER_TEST_INSTANCE", "1")
            .env("WHISPER_TEST_CALL", "zoom")
            .env("WHISPER_TEST_RECTS_LOG", &log)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    // The overlay's lines: "cleared" at each show, "page [..]" at each report.
    let lines = || -> Vec<String> {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("overlay "))
            .map(str::to_owned)
            .collect()
    };
    // The rects in force once at least `shows` shows have happened and they have stayed the same,
    // and not empty, for 2 s.
    let settled = |shows: usize, within: Duration| -> Option<String> {
        let until = Instant::now() + within;
        let mut held: Option<(String, Instant)> = None;
        while Instant::now() < until {
            let now = lines();
            let shown = now.iter().filter(|l| *l == "cleared").count() >= shows;
            let last = now
                .last()
                .filter(|l| shown && l.starts_with("page [") && *l != "page []");
            held = match (last, held) {
                (Some(l), Some((was, since))) if *l == was => {
                    if since.elapsed() >= Duration::from_secs(2) {
                        return Some(was);
                    }
                    Some((was, since))
                }
                (Some(l), _) => Some((l.clone(), Instant::now())),
                (None, _) => None,
            };
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    };
    let card = settled(1, Duration::from_secs(40))
        .unwrap_or_else(|| panic!("the card reported no buttons: {:#?}", lines()));
    let mut dictate = || writeln!(app.0.stdin.as_mut().unwrap(), "dictate").unwrap();
    dictate();
    std::thread::sleep(Duration::from_secs(2));
    dictate();
    // Three shows: the card, the dictation (or the work mode prompt), the card again.
    let back = settled(3, Duration::from_secs(30));
    assert_eq!(back.as_ref(), Some(&card), "{:#?}", lines());
}

/// `hide` hides the overlay (after its 160 ms exit), and the window stays alive for the next show.
#[test]
#[serial]
fn hide_hides_but_keeps_the_window() {
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, _) = spec_over(target);
    let (app, overlay) = app_with_overlay_then(dir.path(), &spec, 1, "hide");
    assert!(
        !unsafe { IsWindowVisible(overlay) }.as_bool(),
        "still visible"
    );
    assert!(
        window(app.0.id(), "Tellwright overlay", Duration::from_secs(1)).is_some(),
        "the window was destroyed, not hidden"
    );
}

/// `set_focusable(true)` (the elevated-target and dead-hook fallback) lets the overlay take focus:
/// it loses WS_EX_NOACTIVATE.
#[test]
#[serial]
fn set_focusable_lets_the_overlay_take_focus() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
    };
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, _) = spec_over(target);
    let (_app, plain) = app_with_overlay(dir.path(), &spec, 1);
    let style = unsafe { GetWindowLongPtrW(plain, GWL_EXSTYLE) } as u32;
    assert_ne!(
        style & WS_EX_NOACTIVATE.0,
        0,
        "a shown overlay must not take focus"
    );
    drop(_app);

    let dir = tempfile::tempdir().unwrap();
    let (_app, overlay) = app_with_overlay_then(dir.path(), &spec, 1, "focusable");
    // Polled, not read once: under load `focusable` can land after app_with_overlay_then's sleep.
    let (style, cleared) = ex_style_until(overlay, Duration::from_secs(10), |s| {
        s & WS_EX_NOACTIVATE.0 == 0
    });
    assert!(
        cleared,
        "still WS_EX_NOACTIVATE after 10 s; last GWL_EXSTYLE {style:#010x}"
    );
}

/// The agent icon (t8) lets clicks through everywhere its page reports no rect (VA t8-vf-61): with
/// no rects reported, a click on it lands on the window underneath.
#[test]
#[serial]
fn agent_icon_clicks_pass_through_outside_rects() {
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let r = rect_of(target);
    let (x, y) = (r.left + 40, r.top + 60);
    let exe = portable_app(dir.path());
    let app = Proc(
        Command::new(exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            // A caret-sized rect: the icon must keep its own size (VA vf-103).
            .env("WHISPER_TEST_SHOW_AGENT_ICON", format!("{x},{y},4,20"))
            // No rects, pinned: the page's own button report can't make the icon clickable when
            // the pointer happens to rest on it (t6-vf-144).
            .env("WHISPER_TEST_AGENT_ICON_RECTS", "none")
            .spawn()
            .unwrap(),
    );
    let icon =
        window(app.0.id(), "Tellwright agent", Duration::from_secs(15)).expect("no agent icon");
    std::thread::sleep(Duration::from_millis(1500));
    let got = rect_of(icon);
    let scale = f64::from(unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(icon) }) / 96.0;
    assert_eq!(
        (got.right - got.left, got.bottom - got.top),
        (
            (240.0 * scale).round() as i32,
            (220.0 * scale).round() as i32
        ),
        "small at rest, not sized from the rect"
    );
    // The middle of the window itself, so the point is inside it wherever it was placed: the empty
    // part of the 420x600 window must pass the click to whatever is under it.
    let hit = unsafe {
        WindowFromPoint(POINT {
            x: (got.left + got.right) / 2,
            y: (got.top + got.bottom) / 2,
        })
    };
    assert_ne!(
        unsafe { GetAncestor(hit, GA_ROOT) },
        icon,
        "the icon caught the click"
    );
}

/// The process's CPU time so far (kernel and user).
fn cpu_time(child: &Child) -> Duration {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{FILETIME, HANDLE};
    use windows::Win32::System::Threading::GetProcessTimes;
    let mut made = FILETIME::default();
    let (mut ended, mut kernel, mut user) = (made, made, made);
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    unsafe {
        GetProcessTimes(
            HANDLE(child.as_raw_handle() as *mut _),
            &mut made,
            &mut ended,
            &mut kernel,
            &mut user,
        )
        .unwrap();
    }
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

/// The icon window is 240x220 at rest and 420x600 while the quick select is open, and at neither
/// size may its empty part catch a click meant for the app under it. The window is moved so that the
/// resting pointer is at a point that is empty at rest and covered by the open quick select; the
/// pointer itself is never moved. What a click there would hit is read with `WindowFromPoint`: at
/// rest, on an empty part of the open window, as the quick select closes, after, and while the app's
/// main thread is held for 2 s. Also the app's idle CPU with the pointer watch on.
#[test]
#[ignore = "user-present: needs the foreground and a pointer left alone"]
#[serial]
fn agent_icon_never_catches_clicks_and_idles_cheaply() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SendMessageTimeoutW, SetWindowPos, SMTO_BLOCK, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER, WM_NULL,
    };
    let Some((_t, target)) = testtarget() else {
        return;
    };
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        eprintln!("skipped: the pointer can't be read; this run checked nothing");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let exe = portable_app(dir.path());
    let app = Proc(
        Command::new(exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            .env(
                "WHISPER_TEST_SHOW_AGENT_ICON",
                format!("{},{},4,20", at.x - 60, at.y - 60),
            )
            .env("WHISPER_TEST_AGENT_QUICK", "cycle")
            .env_remove("WHISPER_ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .spawn()
            .unwrap(),
    );
    let icon =
        window(app.0.id(), "Tellwright agent", Duration::from_secs(15)).expect("no agent icon");
    std::thread::sleep(Duration::from_secs(7));
    let got = rect_of(icon);
    let scale = f64::from(unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(icon) }) / 96.0;
    unsafe {
        SetWindowPos(
            icon,
            None,
            at.x - (60.0 * scale) as i32,
            at.y - (60.0 * scale) as i32,
            got.right - got.left,
            got.bottom - got.top,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
        // testtarget under the pointer, behind the topmost icon.
        SetWindowPos(
            target,
            None,
            at.x - 200,
            at.y - 150,
            400,
            300,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
    }
    if !common::bring_to_front(target) {
        not_run("Windows kept another window in front of testtarget");
        return;
    }
    std::thread::sleep(Duration::from_millis(500));
    let hits = || unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    let still_there = || {
        let mut c = POINT::default();
        unsafe { GetCursorPos(&mut c) }.is_ok() && (c.x, c.y) == (at.x, at.y)
    };
    macro_rules! left_alone {
        () => {
            if !still_there() {
                eprintln!("skipped: the pointer was moved during the run; not a full result");
                return;
            }
        };
    }

    // At rest.
    left_alone!();
    assert_eq!(hits(), target, "at rest the icon window caught the click");

    // Idle CPU, pointer watch running.
    let (before, since) = (cpu_time(&app.0), Instant::now());
    std::thread::sleep(Duration::from_secs(10));
    let share = (cpu_time(&app.0) - before).as_secs_f64() / since.elapsed().as_secs_f64();
    eprintln!(
        "idle CPU of the app process: {:.2}% of one core",
        share * 100.0
    );
    assert!(share < 0.01, "idle CPU {:.2}% of one core", share * 100.0);

    // Open: the quick select covers the point, so it must catch here (or the rest proves nothing).
    let becomes = |want: HWND, within: Duration| {
        let t = Instant::now();
        while hits() != want {
            if t.elapsed() > within {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    };
    assert!(
        becomes(icon, Duration::from_secs(10)),
        "the open quick select never covered the point under the pointer: nothing to judge"
    );

    // An empty part of the open window: its right-hand margin, beside the quick select.
    let open = rect_of(icon);
    let px = |logical: f64| (logical * scale).round() as i32;
    if (open.right - at.x - px(180.0)).abs() > 2 {
        eprintln!(
            "skipped: the pointer is too near the screen's left edge; this run checked nothing"
        );
        return;
    }
    assert_eq!(
        open.right - open.left,
        px(420.0),
        "the window didn't grow for the quick select"
    );
    let put = |x: i32, y: i32| unsafe {
        SetWindowPos(
            icon,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
    };
    let height = open.bottom - open.top;
    put(
        at.x - (open.right - open.left - px(10.0)),
        at.y - (height - px(300.0).min(height / 2)),
    );
    let passed = becomes(target, Duration::from_millis(500));
    left_alone!();
    assert!(passed, "the open window caught a click on its empty part");
    put(open.left, open.top);
    assert!(
        becomes(icon, Duration::from_secs(1)),
        "the quick select closed before it could be watched closing"
    );

    // Closing, and right after: the first time it passes through, then for a second after.
    let deadline = Instant::now() + Duration::from_secs(8);
    while hits() != target {
        assert!(
            Instant::now() < deadline,
            "still catching the click after the quick select closed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let closed = Instant::now();
    let mut last_caught = Duration::ZERO;
    while closed.elapsed() < Duration::from_secs(1) {
        if hits() != target {
            last_caught = closed.elapsed();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    left_alone!();
    let rest = rect_of(icon);
    assert_eq!(
        (rest.right - rest.left, rest.bottom - rest.top),
        (px(240.0), px(220.0)),
        "the window didn't go back to its resting size"
    );
    eprintln!("after the close: last caught at {last_caught:?}");
    assert!(
        last_caught < Duration::from_millis(150),
        "caught a click {last_caught:?} after the quick select closed"
    );

    // Busy: the main thread is held for 2 s.
    let busy = || unsafe {
        SendMessageTimeoutW(icon, WM_NULL, WPARAM(0), LPARAM(0), SMTO_BLOCK, 200, None).0 == 0
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !busy() {
        assert!(
            Instant::now() < deadline,
            "the app never stalled: not checked busy"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    for _ in 0..5 {
        left_alone!();
        assert_eq!(
            hits(),
            target,
            "while busy the icon window caught the click"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        busy(),
        "the hold ended before the last look: not checked busy"
    );
}

/// With the pointer on the agent icon a click must activate it as it does any window, so the icon
/// can take focus from then; hovering alone takes none. Away from it, it can't take focus at all.
/// The pointer is never moved: the icon's rect is pinned around it, then away from it (as in
/// `reported_rects_catch_clicks`).
#[test]
#[serial]
fn agent_icon_can_take_focus_under_the_pointer_and_hovering_takes_none() {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WS_EX_NOACTIVATE};
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let r = rect_of(target);
    let pointer = || {
        let mut c = POINT::default();
        unsafe { GetCursorPos(&mut c) }.ok().map(|_| (c.x, c.y))
    };
    let Some((cx, cy)) = pointer() else {
        eprintln!("skipped: the pointer can't be read; this run checked nothing");
        return;
    };
    // Whether the icon can't take focus, and whether it never had it, with `rect` pinned; `None`
    // when the pointer moved (the rect may not be where it was).
    let icon_with = |rect: String, wait_clear: bool| -> Option<(bool, bool)> {
        let dir = tempfile::tempdir().unwrap();
        let exe = portable_app(dir.path());
        let app = Proc(
            Command::new(exe)
                .env("WHISPER_TEST_INSTANCE", "1")
                .env(
                    "WHISPER_TEST_SHOW_AGENT_ICON",
                    format!("{},{},240,220", r.left + 40, r.top + 60),
                )
                .env("WHISPER_TEST_AGENT_ICON_RECTS", rect)
                .spawn()
                .unwrap(),
        );
        let icon =
            window(app.0.id(), "Tellwright agent", Duration::from_secs(15)).expect("no agent icon");
        let had_focus = std::cell::Cell::new(false);
        let moved = std::cell::Cell::new(false);
        let look = || {
            moved.set(moved.get() || pointer() != Some((cx, cy)));
            had_focus.set(had_focus.get() || unsafe { GetForegroundWindow() } == icon);
        };
        let (style, _) = ex_style_until(icon, Duration::from_secs(10), |s| {
            look();
            moved.get() || (wait_clear && s & WS_EX_NOACTIVATE.0 == 0)
        });
        // Still under the pointer a while later: nothing took focus for it.
        std::thread::sleep(Duration::from_millis(500));
        look();
        drop(app);
        (!moved.get()).then_some((style & WS_EX_NOACTIVATE.0 != 0, had_focus.get()))
    };
    let Some((cannot, had_focus)) = icon_with(format!("screen:{},{},2,2", cx - 1, cy - 1), true)
    else {
        eprintln!("skipped: the pointer moved during the test");
        return;
    };
    assert!(!had_focus, "hovering took keyboard focus");
    assert!(
        !cannot,
        "with the pointer on the icon, a click still can't activate it"
    );
    let Some((cannot, had_focus)) = icon_with(format!("screen:{},{},2,2", cx + 399, cy - 1), false)
    else {
        eprintln!("skipped: the pointer moved during the test");
        return;
    };
    assert!(!had_focus, "the icon took focus on its own");
    assert!(cannot, "away from the pointer the icon can take focus");
}

/// t8-vf-83: opening the wheel gives the icon keyboard focus; closing it gives focus back.
#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn agent_wheel_takes_focus_and_gives_it_back() {
    let Some((_t, target)) = testtarget() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let r = rect_of(target);
    let exe = portable_app(dir.path());
    let app = Proc(
        Command::new(exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            .env(
                "WHISPER_TEST_SHOW_AGENT_ICON",
                format!("{},{},240,220", r.left + 40, r.top + 60),
            )
            .env("WHISPER_TEST_AGENT_WHEEL", "cycle")
            .spawn()
            .unwrap(),
    );
    let icon =
        window(app.0.id(), "Tellwright agent", Duration::from_secs(15)).expect("no agent icon");
    // The hook opens the wheel 1.5 s after showing the icon and closes it 3 s later: wait for
    // each state instead of guessing the clock (VA vf-112).
    let wait_for = |want: HWND, within: Duration| {
        let t = Instant::now();
        while t.elapsed() < within {
            if unsafe { GetForegroundWindow() } == want {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    };
    assert!(
        wait_for(icon, Duration::from_secs(5)),
        "the open wheel never got focus"
    );
    assert!(
        wait_for(target, Duration::from_secs(6)),
        "focus never went back"
    );
    drop(app);
}

#[test]
#[serial]
fn overlay_reused_while_on() {
    let Some((_t, target)) = testtarget_anywhere() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (spec, _) = spec_over(target);
    // Only the app's own WebView2 processes count, never the user's Edge or Teams (VA vf-107).
    let (app, _overlay) = app_with_overlay(dir.path(), &spec, 1);
    let one_show = common::descendants_named(app.0.id(), "msedgewebview2.exe");
    assert!(one_show > 0, "no WebView2 found under the app (VA vf-129)");
    drop(app);
    std::thread::sleep(Duration::from_secs(2));

    let dir = tempfile::tempdir().unwrap();
    let (app, _overlay) = app_with_overlay(dir.path(), &spec, 3);
    let three_shows = common::descendants_named(app.0.id(), "msedgewebview2.exe");
    assert_eq!(
        three_shows, one_show,
        "a second show started another WebView2"
    );
    let mut f = Find {
        pid: app.0.id(),
        title: "Tellwright overlay",
        hwnd: 0,
    };
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(&mut f as *mut Find as isize));
    }
    assert_ne!(f.hwnd, 0);
}

/// The last keyboard or mouse input Windows saw, injected input included.
fn last_input() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut i = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a plain read into a struct that says its own size.
    assert!(unsafe { GetLastInputInfo(&mut i) }.as_bool());
    i.dwTime
}

/// A testtarget started with pipes, so the test can ask it what it has received.
struct Asked {
    proc: Proc,
    to: std::process::ChildStdin,
    from: std::io::BufReader<std::process::ChildStdout>,
}

impl Asked {
    fn start() -> Asked {
        let mut child = Command::new(common::testtarget_exe())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let to = child.stdin.take().unwrap();
        let from = std::io::BufReader::new(child.stdout.take().unwrap());
        Asked {
            proc: Proc(child),
            to,
            from,
        }
    }

    /// How many F24 releases the window has received.
    fn ask(&mut self, command: &str) -> String {
        use std::io::{BufRead, Write};
        writeln!(self.to, "{command}").unwrap();
        self.to.flush().unwrap();
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        line.trim().to_string()
    }

    /// Has testtarget press F24 itself, so the last input is its own and not this process's.
    /// False when it was not in front, and so sent nothing. Said to the run's watcher by
    /// testtarget (d313).
    fn tap(&mut self) -> bool {
        self.ask("tap") == "ok tap"
    }

    fn f24_seen(&mut self) -> u32 {
        let line = self.ask("f24");
        line.strip_prefix("f24 ")
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("testtarget answered f24 with {line:?}"))
    }
}

/// Opened behind another app's window, the main window is shown with no key from us: the crate's
/// focus call taps Alt when Windows refuses, and the tap lands in the app in front. The refusal is
/// forced: testtarget is in front and has just sent and received the last input. The test must not
/// send it itself: Windows lets a process that did so, and the app it starts, take the front. Leave
/// the PC alone for this one.
#[test]
#[serial]
fn opening_the_main_window_behind_another_sends_no_key() {
    if !dpi_aware() || common::another_whisper_running() {
        return;
    }
    let mut testtarget = Asked::start();
    let target = window(
        testtarget.proc.0.id(),
        "WhisperTestTarget",
        Duration::from_secs(10),
    )
    .expect("no testtarget");
    if !ask_front(target) {
        not_run("Windows kept another window in front of testtarget");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let exe = portable_app(dir.path());
    // The app starts in the tray by default; this one opens its window at launch.
    std::fs::write(
        dir.path().join("Data").join("settings_store.json"),
        r#"{"settings":{"onboarding_completed":true,"start_hidden":false}}"#,
    )
    .unwrap();
    // testtarget's tap is over, and it has it, before the watch for keys starts.
    let seen = testtarget.f24_seen();
    // d300: the tap goes to testtarget or nowhere, and the copy above took a while.
    if !testtarget.tap() {
        not_run("testtarget lost the front before its F24");
        return;
    }
    let t = Instant::now();
    while testtarget.f24_seen() == seen {
        if t.elapsed() > Duration::from_secs(5) {
            not_run("testtarget never received its own F24");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(100)); // past the tick the tap is stamped with
    let before = last_input();
    std::thread::sleep(Duration::from_secs(3));
    if last_input() != before {
        not_run("someone is using the PC");
        return;
    }
    let app = Proc(
        Command::new(exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            .spawn()
            .unwrap(),
    );
    let main = window(app.0.id(), "Tellwright", Duration::from_secs(30)).expect("no main window");
    let t = Instant::now();
    // SAFETY: reads on the app's own window.
    while !unsafe { IsWindowVisible(main) }.as_bool() {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "the main window never showed"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(3)); // the focus call follows the show
    let after = last_input();
    // SAFETY: a plain read.
    let front = unsafe { GetForegroundWindow() };
    // The app's SetForegroundWindow answer shows in what ends up in front.
    eprintln!(
        "app window in front: {}; testtarget in front: {}; last input before: {before}, after: {after}",
        front == main,
        front == target
    );
    assert_eq!(
        after, before,
        "input arrived while the app showed its window (a key of its own)"
    );
    if front == main {
        not_run("Windows gave the new window the foreground, so nothing was refused");
    }
}

/// An app this test did not spawn itself, ended on drop through the handle taken when it was
/// found, so only that process is ever ended.
struct Running {
    pid: u32,
    handle: windows::Win32::Foundation::HANDLE,
}

impl Drop for Running {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
        // SAFETY: the handle opened in `child_of`, closed here once.
        unsafe {
            let _ = TerminateProcess(self.handle, 1);
            let _ = WaitForSingleObject(self.handle, 5000);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// The first child of `parent` running a program named `name`, waiting up to `within`.
fn child_of(parent: u32, name: &std::ffi::OsStr, within: Duration) -> Option<Running> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let name = name.to_string_lossy().to_lowercase();
    let t = Instant::now();
    while t.elapsed() < within {
        let mut found = None;
        // SAFETY: a process snapshot read and closed here.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut e = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok && found.is_none() {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
                if e.th32ParentProcessID == parent && exe == name {
                    found = Some(e.th32ProcessID);
                }
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        if let Some(pid) = found {
            // SAFETY: a handle to the process just found, owned by the returned value.
            let access = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
            let handle = unsafe { OpenProcess(access, false, pid) }.expect("the app's process");
            return Some(Running { pid, handle });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Reads this thread's messages for `ms`, so a window of the test's own answers while it waits.
fn pump(ms: u64) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };
    let t = Instant::now();
    loop {
        let mut msg = MSG::default();
        // SAFETY: this thread's own message queue.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if t.elapsed() >= Duration::from_millis(ms) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Opened again while its window is behind another's, the app comes to the front, and no input is
/// sent: the second copy hands its right to the foreground to the running one. The window in front
/// is the test's own, so the copy it launches has that right, as one the person just opened does.
/// Leave the PC alone for this one.
#[test]
#[serial]
fn a_second_launch_brings_the_window_to_the_front() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    if !dpi_aware() || common::another_whisper_running() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let exe = portable_app(dir.path());
    std::fs::write(
        dir.path().join("Data").join("settings_store.json"),
        r#"{"settings":{"onboarding_completed":true,"start_hidden":false}}"#,
    )
    .unwrap();
    let name = std::process::id().to_string();
    let launch = || {
        Proc(
            Command::new(&exe)
                .env("WHISPER_TEST_INSTANCE", "1")
                .env("WHISPER_TEST_SINGLE", &name)
                .spawn()
                .unwrap(),
        )
    };
    // Started through cmd. Windows lets a child of the process in front take the foreground, and
    // this test owns the window in front below: started by the test itself, the running copy needs
    // no right handed to it, and the test passed without the app handing one over.
    let shell = Proc(
        Command::new("cmd")
            .arg("/c")
            .arg(&exe)
            .env("WHISPER_TEST_INSTANCE", "1")
            .env("WHISPER_TEST_SINGLE", &name)
            .spawn()
            .unwrap(),
    );
    let name_of_exe = exe.file_name().unwrap();
    let app = child_of(shell.0.id(), name_of_exe, Duration::from_secs(10))
        .expect("the app did not start");
    let main = window(app.pid, "Tellwright", Duration::from_secs(30)).expect("no main window");
    let t = Instant::now();
    // SAFETY: reads on the app's own window.
    while !unsafe { IsWindowVisible(main) }.as_bool() {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "the main window never showed"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(3));
    // SAFETY: a plain window of this test's, destroyed below.
    let front = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("no-key test"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            300,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    if !ask_front(front) {
        not_run("Windows kept another window in front of the test's own");
        // SAFETY: the window made above.
        let _ = unsafe { DestroyWindow(front) };
        return;
    }
    // The last input is this test's, and new: the running copy cannot take the foreground on its
    // own, however long the PC has been idle.
    tap_f24();
    pump(1000);
    let before = last_input();
    let _second = launch();
    let t = Instant::now();
    // SAFETY: plain reads.
    while unsafe { GetForegroundWindow() } != main && t.elapsed() < Duration::from_secs(15) {
        pump(100);
    }
    let after = last_input();
    // SAFETY: a plain read.
    let now = unsafe { GetForegroundWindow() };
    // SAFETY: the window made above.
    let _ = unsafe { DestroyWindow(front) };
    eprintln!(
        "app window in front: {}; last input before: {before}, after: {after}",
        now == main
    );
    assert_eq!(after, before, "input arrived during the second launch");
    assert_eq!(now, main, "the second launch left the app's window behind");
}
