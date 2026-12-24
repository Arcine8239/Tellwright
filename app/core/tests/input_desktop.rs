//! Desktop suite for D1-INPUT: the Enter hook, focus capture and insertion, against real windows of
//! `testtarget.exe` (never a real app). Sends real key presses, so it runs only under locks/desktop:
//! `--features desktop-tests` through scripts/app-check.ps1. Tests run one at a time (`serial`).
//!
//! Rule 7: every test calls `setup()`, which turns off bring_to_front's fallback (no F24 tap, input
//! attachment or window switch, only a plain SetForegroundWindow), and every key a test types is
//! sent only after checking testtarget is in front (`send`). The one exception is d311: when Windows
//! refuses to bring testtarget forward, `ask_front` taps a bare F24 and asks once more. Tests that
//! type or arm the real keyboard hook are user-present ignores for the morning run.
#![cfg(all(windows, feature = "desktop-tests"))]

mod common;

use serial_test::serial;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use whisper_core::input::enter_hook::EnterHook;
use whisper_core::input::focus::{self, TargetKind};
use whisper_core::input::insert::{self, Inserted};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_ESCAPE, VK_F24, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetForegroundWindow, GetWindowTextW,
    GetWindowThreadProcessId, SendMessageW, WM_GETTEXT, WM_GETTEXTLENGTH,
};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;

/// Compares without printing either side: what came off the clipboard may be the user's (a copy
/// made mid-run, or a bug), and a failure goes into a log (d241).
#[track_caller]
fn same<A: PartialEq<B>, B>(got: A, want: B, why: &str) {
    assert!(got == want, "{why}");
}

/// vb-d241-M1: a failed clipboard comparison names neither side, since either can be what the user
/// copied, and no assertion here goes round `same` to print one. Touches no window and no clipboard.
#[test]
fn d241_a_failed_clipboard_comparison_prints_neither_side() {
    let failed = std::panic::catch_unwind(|| same("got", "want", "they differ"))
        .expect_err("the two differ");
    let why = failed
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| failed.downcast_ref::<&str>().copied());
    assert_eq!(why, Some("they differ"));

    // Built from halves, so this test's own lines are not found.
    let printing = [concat!("assert_", "eq!("), concat!("assert_", "ne!(")];
    let reading = [concat!("clipboard_", "text("), concat!("text_", "from(")];
    let source = include_str!("input_desktop.rs");
    for call in printing {
        for (at, _) in source.match_indices(call) {
            let statement = source[at..].split(';').next().unwrap_or_default();
            assert!(
                !reading.iter().any(|r| statement.contains(r)),
                "line {} would print the clipboard",
                source[..at].lines().count() + 1
            );
        }
    }
}

/// A running testtarget window, closed on drop.
struct TestTarget {
    child: Child,
    hwnd: isize,
}

impl Drop for TestTarget {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn testtarget_exe() -> PathBuf {
    common::testtarget_exe()
}

/// Rule 7, first thing in every test: the product's bring_to_front only asks Windows, so nothing
/// the test runs can tap F24, attach input or switch windows against whatever is in front.
fn setup() {
    focus::disable_front_fallback();
}

/// Puts the user's whole clipboard back (every format: text, images, files) when the test ends;
/// these tests write the clipboard (F5). Held in memory only (d236); a clipboard that can't be
/// saved stops the test before it writes anything.
struct KeepClipboard(insert::SavedClipboard);

impl KeepClipboard {
    fn new() -> KeepClipboard {
        KeepClipboard(
            insert::SavedClipboard::save()
                .expect("the user's clipboard couldn't be saved, so nothing writes it"),
        )
    }
}

impl Drop for KeepClipboard {
    fn drop(&mut self) {
        // A test that failed can leave its other thread holding the clipboard for seconds.
        let deadline = Instant::now() + Duration::from_secs(15);
        while let Err(e) = self.0.restore() {
            if Instant::now() >= deadline {
                eprintln!("the user's clipboard was NOT put back: {e:#}");
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

struct Find {
    pid: u32,
    hwnd: isize,
}

unsafe extern "system" fn find_top(hwnd: HWND, lp: LPARAM) -> BOOL {
    let f = &mut *(lp.0 as *mut Find);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let mut title = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut title) as usize;
    if pid == f.pid && String::from_utf16_lossy(&title[..n]) == "WhisperTestTarget" {
        f.hwnd = hwnd.0 as isize;
        return false.into();
    }
    true.into()
}

/// d311: asks Windows to bring testtarget `t` to the front. If the plain request is refused, one
/// bare F24 (no app acts on it, d302) makes this process the one that sent the last input, and it
/// asks once more. No click, no input attachment, and no other window is moved or switched. False,
/// with a "not run" line, when another window is still in front: the test then checks nothing.
fn ask_front(t: &TestTarget) -> bool {
    let top = HWND(t.hwnd as *mut _);
    if !common::bring_to_front(top) {
        let f24 = [
            key(VK_F24.0, 0, KEYBD_EVENT_FLAGS(0)),
            key(VK_F24.0, 0, KEYEVENTF_KEYUP),
        ];
        // A blocked tap needs no check of its own: the second request is then refused too.
        // d313: the run's watcher is told when the tap was sent.
        let before = focus::input_tick();
        unsafe { SendInput(&f24, std::mem::size_of::<INPUT>() as i32) };
        focus::report_own_input(before);
        common::bring_to_front(top);
    }
    std::thread::sleep(Duration::from_millis(300));
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    if front != t.hwnd {
        // libtest can't skip a test at run time (it reports ok), so the line says it was not run.
        // It goes to stderr itself, which libtest doesn't capture, and keeps the "skipped: " that
        // app-check.ps1 and user-session.ps1 count.
        let test = std::thread::current();
        let _ = writeln!(
            std::io::stderr(),
            "\nskipped: not run: Windows kept another window in front [{}]",
            test.name().unwrap_or("unnamed test")
        );
    }
    front == t.hwnd
}

/// A testtarget window in front, or `None` (with `ask_front`'s "not run" line).
fn launch_exe(exe: &Path, args: &[&str]) -> Option<TestTarget> {
    let child = Command::new(exe).args(args).spawn().unwrap();
    let mut f = Find {
        pid: child.id(),
        hwnd: 0,
    };
    let t = Instant::now();
    while f.hwnd == 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        unsafe {
            let _ = EnumWindows(Some(find_top), LPARAM(&mut f as *mut Find as isize));
        }
    }
    assert_ne!(f.hwnd, 0, "testtarget showed no window");
    let target = TestTarget {
        child,
        hwnd: f.hwnd,
    };
    ask_front(&target).then_some(target)
}

/// A testtarget window, in front or not (for tests that don't type into it).
fn launch_anywhere(args: &[&str]) -> TestTarget {
    let child = Command::new(testtarget_exe()).args(args).spawn().unwrap();
    let mut f = Find {
        pid: child.id(),
        hwnd: 0,
    };
    let t = Instant::now();
    while f.hwnd == 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        unsafe {
            let _ = EnumWindows(Some(find_top), LPARAM(&mut f as *mut Find as isize));
        }
    }
    assert_ne!(f.hwnd, 0, "testtarget showed no window");
    TestTarget {
        child,
        hwnd: f.hwnd,
    }
}

fn launch(args: &[&str]) -> Option<TestTarget> {
    launch_exe(&testtarget_exe(), args)
}

/// The text in testtarget's EDIT control.
fn text_of(t: &TestTarget) -> String {
    unsafe {
        let edit = FindWindowExW(Some(HWND(t.hwnd as *mut _)), None, w!("EDIT"), None).unwrap();
        let len = SendMessageW(edit, WM_GETTEXTLENGTH, None, None).0 as usize;
        let mut buf = vec![0u16; len + 1];
        let n = SendMessageW(
            edit,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
        .0 as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Sends the keys only while testtarget `t` is in front, checked right before the send; if another
/// window took the front, the test stops there and nothing is sent (rule 7).
fn send(t: &TestTarget, inputs: &[INPUT]) {
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    assert_eq!(
        front, t.hwnd,
        "testtarget lost the front; stopped without sending a key"
    );
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    assert_eq!(n as usize, inputs.len(), "SendInput was blocked");
    std::thread::sleep(Duration::from_millis(200));
}

fn type_char(t: &TestTarget, c: char) {
    send(
        t,
        &[
            key(0, c as u16, KEYEVENTF_UNICODE),
            key(0, c as u16, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ],
    );
}

fn press_enter(t: &TestTarget) {
    send(
        t,
        &[
            key(VK_RETURN.0, 0, KEYBD_EVENT_FLAGS(0)),
            key(VK_RETURN.0, 0, KEYEVENTF_KEYUP),
        ],
    );
}

/// The clipboard, opened by the test (reads only need no owner).
struct Clip;

impl Clip {
    fn open() -> Clip {
        for _ in 0..50 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Clip;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the clipboard stayed busy");
    }

    fn get(&self, format: u32) -> Option<Vec<u8>> {
        unsafe {
            let h = GetClipboardData(format).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u8;
            if p.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
            let _ = GlobalUnlock(g);
            Some(bytes)
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Replaces the clipboard with one format. With no owner window, `SetClipboardData` would fail, so
/// the test borrows testtarget's window as the owner.
fn set_clipboard(owner: isize, format: u32, bytes: &[u8]) {
    unsafe {
        OpenClipboard(Some(HWND(owner as *mut _))).unwrap();
        EmptyClipboard().unwrap();
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
        let p = GlobalLock(g) as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(g);
        SetClipboardData(format, Some(HANDLE(g.0))).unwrap();
        CloseClipboard().unwrap();
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn clipboard_text() -> String {
    text_from(&Clip::open().get(CF_UNICODETEXT).unwrap_or_default())
}

fn text_from(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn enter_swallowed_when_armed() {
    setup();
    let Some(t) = launch(&[]) else {
        return;
    };
    let (tx, rx) = crossbeam_channel::unbounded();
    let hook = EnterHook::arm(tx).unwrap();
    type_char(&t, 'x');
    press_enter(&t);
    type_char(&t, 'y');
    assert_eq!(text_of(&t), "xy", "Enter reached the target");
    assert_eq!(rx.try_recv(), Ok(()), "the hook did not report Enter");
    assert!(hook.alive());
}

/// Esc is caught only while the flow asks for it (the context state), else it reaches the app.
#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn esc_caught_only_when_set() {
    setup();
    let Some(t) = launch(&[]) else {
        return;
    };
    let (tx, _rx) = crossbeam_channel::unbounded();
    let hook = EnterHook::arm(tx).unwrap();
    let (etx, erx) = crossbeam_channel::unbounded();
    let esc = || {
        send(
            &t,
            &[
                key(VK_ESCAPE.0, 0, KEYBD_EVENT_FLAGS(0)),
                key(VK_ESCAPE.0, 0, KEYEVENTF_KEYUP),
            ],
        )
    };
    esc();
    assert!(erx.try_recv().is_err(), "Esc reported before set_esc");
    hook.set_esc(Some(etx));
    esc();
    assert_eq!(erx.try_recv(), Ok(()));
    hook.set_esc(None);
    esc();
    assert!(erx.try_recv().is_err());
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn enter_passes_when_disarmed() {
    setup();
    let Some(t) = launch(&[]) else {
        return;
    };
    let (tx, _rx) = crossbeam_channel::unbounded();
    drop(EnterHook::arm(tx).unwrap());
    type_char(&t, 'x');
    press_enter(&t);
    assert_eq!(text_of(&t), "x\r\n");
}

/// Focus moved to another app after the keybind. Windows' foreground lock refuses a background
/// process that takes the front back from a foreign app, so the dictation goes to the clipboard
/// instead (the overlay says so), and never into the app that now has focus. If Windows does let
/// the saved app come back, the paste lands there, never elsewhere. (Ruling (b); focus moved into
/// our own overlay is D1-FLOW's desktop test.) With the fallback off (`setup`), the product only asks
/// Windows, and the test checks its own second testtarget is the one in front before inserting.
#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn focus_moved_to_another_app_goes_to_the_clipboard() {
    setup();
    let _keep = KeepClipboard::new();
    let Some(t) = launch(&[]) else {
        return;
    };
    let saved = focus::capture_window(t.hwnd);
    let Some(other) = launch(&["--no-edit"]) else {
        return;
    }; // a foreign app takes the front
    if unsafe { GetForegroundWindow() }.0 as isize != other.hwnd {
        eprintln!("skipped: the second testtarget is not the window in front");
        return;
    }
    match insert::insert(&saved, "hello 42").unwrap() {
        Inserted::Clipboard => {
            same(clipboard_text(), "hello 42", "the clipboard differs");
            same(text_of(&t), "", "nothing was typed anywhere");
        }
        Inserted::Pasted => same(text_of(&t), "hello 42", "pasted into the saved app"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn clipboard_restored_and_excluded() {
    setup();
    let _keep = KeepClipboard::new();
    let Some(t) = launch(&[]) else {
        return;
    };
    set_clipboard(t.hwnd, CF_UNICODETEXT, &utf16z("old"));
    let target = focus::capture_window(t.hwnd);
    assert_eq!(
        insert::insert(&target, "dictated").unwrap(),
        Inserted::Pasted
    );
    same(text_of(&t), "dictated", "the target's text differs");
    same(clipboard_text(), "old", "the clipboard differs");

    // The text Whisper puts on the clipboard carries all three exclude formats.
    insert::to_clipboard("secret").unwrap();
    let c = Clip::open();
    for name in [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ] {
        let f = unsafe { RegisterClipboardFormatW(name) };
        assert!(
            unsafe { IsClipboardFormatAvailable(f) }.is_ok(),
            "format {} missing",
            unsafe { PCWSTR(name.0).to_string() }.unwrap()
        );
    }
    drop(c);
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn clipboard_restores_non_text() {
    setup();
    let _keep = KeepClipboard::new();
    let Some(t) = launch(&[]) else {
        return;
    };
    // A 1x1 32-bit DIB: BITMAPINFOHEADER then one pixel.
    let mut dib = Vec::new();
    for v in [40u32, 1, 1] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, 4, 0, 0, 0, 0] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    dib.extend_from_slice(&[0x11, 0x22, 0x33, 0x00]);
    set_clipboard(t.hwnd, CF_DIB, &dib);

    let target = focus::capture_window(t.hwnd);
    assert_eq!(insert::insert(&target, "words").unwrap(), Inserted::Pasted);
    let back = Clip::open().get(CF_DIB).expect("the image is gone");
    same(&back[..dib.len()], &dib[..], "the image differs");
}

/// d300: stops the test unless testtarget `t` is the window in front.
#[track_caller]
fn in_front(t: &TestTarget) {
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    assert_eq!(
        front, t.hwnd,
        "testtarget is not in front; stopped without pasting"
    );
}

/// d240's posted paste, sent only with testtarget in front (d300).
#[track_caller]
fn paste(
    t: &TestTarget,
    target: &focus::Target,
    edit: isize,
    quiet: Duration,
    text: &str,
) -> anyhow::Result<Inserted> {
    in_front(t);
    insert::insert_by_message(target, edit, quiet, text)
}

/// d240: a testtarget that is slow to read a paste (or never does), with "old" copied. The paste
/// goes to its text box as a message, so no key is pressed (d311's F24 apart); testtarget is still
/// brought to the front first, and `None` (not run) when Windows refuses (d300, d311).
fn slow_reader(arg: &str) -> Option<(TestTarget, focus::Target, isize)> {
    let t = launch_anywhere(&[arg]);
    // Before the clipboard is written or a test starts its other reader.
    if !ask_front(&t) {
        return None;
    }
    set_clipboard(t.hwnd, CF_UNICODETEXT, &utf16z("old"));
    let top = HWND(t.hwnd as *mut _);
    let edit = unsafe { FindWindowExW(Some(top), None, w!("EDIT"), None) }.unwrap();
    let target = focus::capture_window(t.hwnd);
    Some((t, target, edit.0 as isize))
}

/// The quiet time before the paste message, as the app's before Ctrl+V.
const QUIET: Duration = Duration::from_millis(50);

/// d240: the target reads the paste 700 ms after it was sent. The user's clipboard goes back only
/// after that read, so the target never gets it in place of the dictation.
#[test]
#[serial]
fn d240_a_slow_target_gets_the_dictation_and_then_the_clipboard_goes_back() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--paste-delay=700") else {
        return;
    };
    let got = paste(&t, &target, edit, QUIET, "dictated").unwrap();
    same(text_of(&t), "dictated", "the target read something else");
    assert_eq!(got, Inserted::Pasted);
    same(clipboard_text(), "old", "the clipboard differs");
}

/// d240: nothing reads the paste. It is never reported as pasted, and the dictation stays on the
/// clipboard to paste by hand.
#[test]
#[serial]
fn d240_a_target_that_never_reads_leaves_the_dictation_to_paste() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--no-paste") else {
        return;
    };
    let got = paste(&t, &target, edit, QUIET, "dictated").unwrap();
    assert_eq!(got, Inserted::Clipboard, "reported without a read");
    same(clipboard_text(), "dictated", "the clipboard differs");
    same(text_of(&t), "", "the target's text differs");
}

/// d240: a target slower than the wait reads what is left for the user: the dictation, never the
/// old clipboard.
#[test]
#[serial]
fn d240_a_target_slower_than_the_wait_still_gets_the_dictation() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--paste-delay=3000") else {
        return;
    };
    let got = paste(&t, &target, edit, QUIET, "dictated").unwrap();
    assert_eq!(got, Inserted::Clipboard, "reported without a read");
    same(text_of(&t), "dictated", "the late read");
    same(clipboard_text(), "dictated", "the clipboard differs");
}

/// Another app's thread: runs `then` as soon as the clipboard next changes (the paste's offer).
fn after_the_offer<T: Send + 'static>(
    then: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    let before = unsafe { GetClipboardSequenceNumber() };
    std::thread::spawn(move || {
        let start = Instant::now();
        while unsafe { GetClipboardSequenceNumber() } == before
            && start.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        then()
    })
}

/// The clipboard's text, if it has any.
fn text_now() -> Option<String> {
    Clip::open().get(CF_UNICODETEXT).map(|b| text_from(&b))
}

/// Whether the clipboard's text becomes `want` within 5 s: a restore that found the clipboard held
/// lands from its own thread, after the paste has returned.
fn comes_back(want: &str) -> bool {
    let start = Instant::now();
    loop {
        if text_now().as_deref() == Some(want) {
            return true;
        }
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A reader that asks for the text as soon as the clipboard next changes.
fn early_reader() -> std::thread::JoinHandle<Option<String>> {
    after_the_offer(text_now)
}

/// An app that opens the clipboard 1.5 s after the offer and keeps it open for `held`, across the
/// end of the wait for a read; with `read_after`, it asks for the text that far into the hold.
fn holder(held: Duration, read_after: Option<Duration>) -> std::thread::JoinHandle<Option<String>> {
    after_the_offer(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let clip = Clip::open();
        let opened = Instant::now();
        let text = read_after.and_then(|at| {
            std::thread::sleep(at);
            clip.get(CF_UNICODETEXT).map(|b| text_from(&b))
        });
        std::thread::sleep(held.saturating_sub(opened.elapsed()));
        text
    })
}

/// d240: another app has the clipboard open when the wait for a read ends. Nothing newer was
/// copied, so the dictation is still left to paste once it lets go (vc-d240-held-M1).
#[test]
#[serial]
fn d240_a_clipboard_held_when_the_wait_ends_still_gets_the_dictation() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--no-paste") else {
        return;
    };
    let other = holder(Duration::from_millis(1500), None);
    let got = paste(&t, &target, edit, QUIET, "dictated").ok();
    // The other app lets go before anything can fail, so the teardown finds the clipboard free.
    other.join().unwrap();
    assert_eq!(
        got,
        Some(Inserted::Clipboard),
        "a held clipboard when the wait ended"
    );
    same(clipboard_text(), "dictated", "the clipboard differs");
}

/// d240: the app holding the clipboard is itself asking for the text as the wait ends. It is given
/// it, and that counts as the read (vc-d240-held-M1).
#[test]
#[serial]
fn d240_a_read_waiting_when_the_wait_ends_counts_as_the_read() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--no-paste") else {
        return;
    };
    let other = holder(Duration::from_millis(1500), Some(Duration::from_secs(1)));
    let got = paste(&t, &target, edit, QUIET, "dictated").ok();
    let read = other.join().unwrap();
    assert_eq!(got, Some(Inserted::Pasted), "the waiting read");
    same(
        read.as_deref(),
        Some("dictated"),
        "what the reader got differs",
    );
    assert!(comes_back("old"), "the clipboard differs");
}

/// d240: an app keeps the clipboard open past every wait, so the dictation can't be left there.
/// The user's copy goes back once it lets go, and is never lost on the way (vc-d240-held-M1).
#[test]
#[serial]
fn d240_a_clipboard_held_past_every_wait_gets_the_users_copy_back() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--no-paste") else {
        return;
    };
    let other = holder(Duration::from_millis(7500), None);
    let got = paste(&t, &target, edit, QUIET, "dictated");
    other.join().unwrap();
    assert!(got.is_err(), "reported as inserted: {got:?}");
    assert!(comes_back("old"), "the user's copy was lost");
}

/// d240: a clipboard reader that asks before the paste is sent (a monitor that ignores the
/// exclusion formats) is given nothing, and doesn't count as the target's read.
#[test]
#[serial]
fn d240_a_reader_before_the_paste_is_given_nothing_and_does_not_count() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--no-paste") else {
        return;
    };
    let monitor = early_reader();
    let quiet = Duration::from_secs(1);
    let got = paste(&t, &target, edit, quiet, "dictated").unwrap();
    let early = monitor.join().unwrap();
    assert!(early.is_none(), "an early reader was given the dictation");
    assert_eq!(got, Inserted::Clipboard);
}

/// d240: a reader that was given nothing doesn't use up the offer: Windows asks again for the
/// target's read.
#[test]
#[serial]
fn d240_the_target_still_reads_after_an_early_reader_got_nothing() {
    setup();
    let _keep = KeepClipboard::new();
    let Some((t, target, edit)) = slow_reader("--paste-delay=200") else {
        return;
    };
    let monitor = early_reader();
    let quiet = Duration::from_secs(1);
    let got = paste(&t, &target, edit, quiet, "dictated").unwrap();
    assert!(
        monitor.join().unwrap().is_none(),
        "an early reader was given text"
    );
    same(
        text_of(&t),
        "dictated",
        "the target's read after a refused one",
    );
    assert_eq!(got, Inserted::Pasted);
    same(clipboard_text(), "old", "the clipboard differs");
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn terminal_typing_flattens_newlines() {
    setup();
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("WindowsTerminal.exe");
    std::fs::copy(testtarget_exe(), &exe).unwrap();
    let Some(t) = launch_exe(&exe, &[]) else {
        return;
    };
    let target = focus::capture_window(t.hwnd);
    assert_eq!(target.exe, "WindowsTerminal.exe");
    assert_eq!(insert::insert(&target, "a\nb").unwrap(), Inserted::Typed);
    assert_eq!(text_of(&t), "a b");
}

#[test]
#[ignore = "user-present: needs the foreground"]
#[serial]
fn target_kind_detected() {
    setup();
    let Some(t) = launch(&[]) else {
        return;
    };
    assert_eq!(focus::capture_window(t.hwnd).kind, TargetKind::TextBox);
    let Some(plain) = launch(&["--no-edit"]) else {
        return;
    };
    assert_eq!(focus::capture_window(plain.hwnd).kind, TargetKind::Unknown);
    let desktop = unsafe { FindWindowW(w!("Progman"), None) }.unwrap();
    assert_eq!(
        focus::capture_window(desktop.0 as isize).kind,
        TargetKind::Desktop
    );
    assert_eq!(focus::capture_window(0).kind, TargetKind::Desktop);
}

/// Arms the real system-wide hook and stalls it past LowLevelHooksTimeout, so every key on the PC
/// waits and the probe's F24 can reach the window in front: user-present only (rule 7). The probe
/// logic runs every night without either in enter_hook's unit tests
/// (`an_unseen_probe_marks_the_hook_dead_and_stops_probing`).
#[test]
#[ignore = "user-present: stalls the real keyboard hook"]
#[serial]
fn hook_probe_detects_dead_hook() {
    setup();
    let _t = launch_anywhere(&[]);
    let (tx, _rx) = crossbeam_channel::unbounded();
    let hook = EnterHook::arm(tx).unwrap();
    assert!(hook.alive());
    // Longer than LowLevelHooksTimeout, so Windows skips (and may remove) the hook.
    hook.stall(Duration::from_secs(8));
    let t = Instant::now();
    while hook.alive() && t.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !hook.alive(),
        "a stalled hook still reads as alive after 6 s"
    );
}
