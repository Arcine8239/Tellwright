//! Desktop suite for D1-FLOW: the dictation session against real `testtarget.exe` windows (never a
//! real app), with the real focus capture, Enter hook and insert where a test says so, and fakes for
//! speech, the text model and the store. Run with `--features desktop-tests` (scripts/app-check.ps1,
//! under locks/desktop).
//!
//! Rule 7: the always-run test only reads testtarget's window (no keys, no hook, no clipboard). The
//! tests that arm the real keyboard hook, send keys or paste are user-present ignores for the morning
//! run, as in input_desktop.rs. No test opens the mic. Every testtarget is stopped by its own PID.
#![cfg(all(windows, feature = "desktop-tests"))]

mod common;

use crossbeam_channel::{unbounded, Receiver, Sender};
use serial_test::serial;
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt};
use whisper_ai::speech::SpeechEvent;
use whisper_ai::store::Comment;
use whisper_core::dictation::session::{self, Env, Input, Session, State};
use whisper_core::input::enter_hook::EnterHook;
use whisper_core::input::focus::{self, Target};
use whisper_core::input::insert::{self, Inserted};
use whisper_core::ipc::dictation::{OverlayEvent, Placement, Rect};
use whisper_core::workmode::WmState;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    SendMessageW, WM_GETTEXT, WM_GETTEXTLENGTH,
};

/// A testtarget process, stopped by its own PID when the test ends.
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

/// A testtarget window, in front or not.
fn launch() -> TestTarget {
    focus::disable_front_fallback();
    let child = Command::new(common::testtarget_exe()).spawn().unwrap();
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

/// The text in testtarget's EDIT control.
fn text_of(t: &TestTarget) -> String {
    unsafe {
        let edit = FindWindowExW(Some(HWND(t.hwnd as *mut _)), None, w!("EDIT"), None).unwrap();
        let len = SendMessageW(edit, WM_GETTEXTLENGTH, None, None).0 as usize;
        let mut buf = vec![0u16; len + 1];
        let n = SendMessageW(
            edit,
            WM_GETTEXT,
            Some(windows::Win32::Foundation::WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
        .0 as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// The real desktop where a test asks for it, fakes elsewhere.
struct DeskEnv {
    target: Target,
    real_hook: bool,
    hook: Option<EnterHook>,
    tx: Sender<Input>,
    events: Arc<Mutex<Vec<OverlayEvent>>>,
    /// A testtarget window standing in for the overlay, for the focus test.
    stand_in: Option<isize>,
}

impl Env for DeskEnv {
    fn emit(&mut self, e: OverlayEvent) {
        self.events.lock().unwrap().push(e);
    }
    fn capture(&mut self) -> Target {
        self.target.clone()
    }
    fn show(&mut self, _p: Placement, _r: Option<Rect>) -> anyhow::Result<()> {
        Ok(())
    }
    fn hide(&mut self) {}
    fn set_focusable(&mut self, _on: bool) {}
    fn focus_overlay(&mut self) -> bool {
        // A second testtarget window stands in for the overlay (rule 7: only the suite's windows).
        self.stand_in.is_some_and(focus::set_foreground_only)
    }
    fn focus_target(&mut self, t: &Target) {
        focus::set_foreground_only(t.hwnd);
    }
    fn speech_ready(&mut self) -> bool {
        true
    }
    fn arm_enter(&mut self) -> bool {
        if !self.real_hook {
            return true;
        }
        let (tx, rx) = unbounded::<()>();
        let fwd = self.tx.clone();
        std::thread::spawn(move || {
            for () in rx.iter() {
                let _ = fwd.send(Input::Enter);
            }
        });
        self.hook = EnterHook::arm(tx).ok();
        self.hook.is_some()
    }
    fn enter_alive(&mut self) -> bool {
        !self.real_hook || self.hook.as_ref().is_some_and(|h| h.alive())
    }
    fn set_esc(&mut self, _on: bool) {}
    fn disarm_enter(&mut self) {
        self.hook = None;
    }
    fn listen(&mut self, _on: bool) -> anyhow::Result<()> {
        Ok(()) // no mic: speech is scripted (rule 7)
    }
    fn insert(&mut self, t: &Target, text: &str) -> anyhow::Result<Inserted> {
        insert::insert(t, text)
    }
    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
        insert::to_clipboard(text)
    }
    fn work(&mut self) -> WmState {
        WmState::On
    }
    fn request_work(&mut self, _feature: &str) {}
    fn hold_work(&mut self, _on: bool) {}
    fn llm_ready(&mut self) -> bool {
        true
    }
    fn llm_failed(&mut self) -> Option<String> {
        None
    }
    fn flush_speech(&mut self) -> Option<u64> {
        None
    }
    fn mode_for(&mut self, _t: &Target) -> String {
        "basic".into()
    }
    fn rules(&mut self, _mode: &str) -> String {
        String::new()
    }
    fn comments(&mut self, _mode: &str) -> Vec<Comment> {
        Vec::new()
    }
    fn add_comment(&mut self, _mode: &str, _c: Comment) {}
    fn known_modes(&mut self) -> Vec<String> {
        vec!["basic".into()]
    }
    fn ensure_mode(&mut self, _mode: &str) {}
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn now_utc(&mut self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
    fn words(&mut self) -> whisper_ai::words::replace::Lexicon {
        Default::default()
    }
    fn words_used(&mut self, _ids: &[i64]) {}
    fn learn_later(&mut self, _job: u64, _fixes: Vec<(String, String)>) {}
    fn send_agent(&mut self, _text: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn agent_stopper(&mut self) -> session::AgentStop {
        Box::new(|| Ok(0))
    }
    fn set_stop(&mut self, _on: bool) {}
}

/// Answers every rewrite with `reply`.
struct FixedLlm(&'static str);

impl Llm for FixedLlm {
    fn submit(&self, _prompt: Prompt, _prio: Priority) -> JobHandle {
        let (tx, tokens) = unbounded();
        let _ = tx.send(self.0.to_string());
        let (otx, outcome) = crossbeam_channel::bounded(1);
        let _ = otx.send(Outcome::Done);
        JobHandle {
            tokens,
            cancel: Arc::new(AtomicBool::new(false)),
            outcome,
        }
    }
    fn prefill(&self, _prefix: &str) {}
}

struct Rig {
    s: Session,
    rx: Receiver<Input>,
    events: Arc<Mutex<Vec<OverlayEvent>>>,
}

fn rig(target: Target, real_hook: bool, reply: &'static str) -> Rig {
    rig_with(target, real_hook, reply, None)
}

fn rig_with(target: Target, real_hook: bool, reply: &'static str, stand_in: Option<isize>) -> Rig {
    let (tx, rx) = unbounded();
    let events = Arc::new(Mutex::new(Vec::new()));
    let env = DeskEnv {
        target,
        real_hook,
        hook: None,
        tx: tx.clone(),
        events: events.clone(),
        stand_in,
    };
    let s = Session::new(Box::new(env), Arc::new(FixedLlm(reply)), tx);
    Rig { s, rx, events }
}

impl Rig {
    fn send(&mut self, i: Input) {
        self.s.handle(i);
        while let Ok(i) = self.rx.recv_timeout(Duration::from_millis(400)) {
            self.s.handle(i);
        }
    }
    fn say(&mut self, text: &str) {
        self.send(Input::Speech(SpeechEvent::Final {
            text: text.into(),
            start_ms: 0,
            end_ms: 1,
        }));
    }
}

/// Read-only: testtarget's real captured target puts the overlay where `place` says (over its text
/// box, or no highlight when it reports no caret), and nothing is typed, hooked or inserted.
#[test]
#[serial]
fn captured_testtarget_places_the_overlay() {
    let t = launch();
    let target = focus::capture_window(t.hwnd);
    assert!(
        target.exe.to_lowercase().ends_with("testtarget.exe"),
        "{target:?}"
    );
    let (placement, rect) = session::place(&target);
    let mut r = rig(target, false, "Hello.");
    r.send(Input::Hotkey);
    assert_eq!(r.s.state(), State::Dictating);
    assert_eq!(
        r.events.lock().unwrap().first(),
        Some(&OverlayEvent::Show { placement, rect })
    );
    r.send(Input::Cancel);
    assert_eq!(text_of(&t), "", "nothing reached testtarget");
}

/// The whole path into a real window: keybind, words, Enter, draft, accept pastes into the saved
/// testtarget even after focus moved away.
#[test]
#[ignore = "user-present: pastes into testtarget (needs the foreground)"]
#[serial]
fn accept_inserts_into_testtarget() {
    let t = launch();
    if !common::bring_to_front(HWND(t.hwnd as *mut _)) {
        eprintln!("skipped: Windows kept another window in front of testtarget");
        return;
    }
    let target = focus::capture_window(t.hwnd);
    let mut r = rig(target, false, "Hello from Whisper.");
    r.send(Input::Hotkey);
    r.say("hello from whisper");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::Accept);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(text_of(&t), "Hello from Whisper.");
}

/// The real hook armed by a session swallows Enter: testtarget never sees it, and the session
/// gets it as its own Enter.
#[test]
#[ignore = "user-present: arms the real keyboard hook and sends Enter to testtarget"]
#[serial]
fn session_hook_keeps_enter_from_testtarget() {
    let t = launch();
    if !common::bring_to_front(HWND(t.hwnd as *mut _)) {
        eprintln!("skipped: Windows kept another window in front of testtarget");
        return;
    }
    let target = focus::capture_window(t.hwnd);
    let mut r = rig(target, true, "Hello.");
    r.send(Input::Hotkey);
    r.say("hello");
    // Rule 7: the key goes out only while testtarget is in front.
    assert_eq!(unsafe { GetForegroundWindow() }.0 as isize, t.hwnd);
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_RETURN,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[key(Default::default()), key(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        );
    }
    let got = r.rx.recv_timeout(Duration::from_secs(2));
    assert_eq!(got, Ok(Input::Enter), "the session did not get Enter");
    r.s.handle(Input::Enter);
    assert!(!text_of(&t).contains('\n'), "Enter reached testtarget");
    r.send(Input::Cancel);
}

/// VB r2-H1: commenting takes keyboard focus from the target (here, to a second testtarget
/// standing in for the overlay) and gives it back when the comment is submitted.
#[test]
#[ignore = "user-present: moves the foreground between two testtarget windows"]
#[serial]
fn commenting_moves_focus_and_gives_it_back() {
    let t = launch();
    let overlay = launch();
    if !common::bring_to_front(HWND(t.hwnd as *mut _)) {
        eprintln!("skipped: Windows kept another window in front of testtarget");
        return;
    }
    let target = focus::capture_window(t.hwnd);
    let mut r = rig_with(target, false, "Hello.", Some(overlay.hwnd));
    r.send(Input::Hotkey);
    r.say("hello");
    r.send(Input::Enter);
    assert_eq!(r.s.state(), State::Draft);
    r.send(Input::StartComment);
    assert_eq!(
        unsafe { GetForegroundWindow() }.0 as isize,
        overlay.hwnd,
        "the comment box has focus"
    );
    r.send(Input::SubmitComment("shorter".into()));
    assert_eq!(
        unsafe { GetForegroundWindow() }.0 as isize,
        t.hwnd,
        "focus went back to the target"
    );
    r.send(Input::Cancel);
}
