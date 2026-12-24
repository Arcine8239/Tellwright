//! Detecting a call in a call app (d264, zoom-2): a pure state machine fed by a thin probe.
//!
//! No screen reading, no capture, no window titles: the probe offers three questions only (is a
//! call-app process running; is a call window of its class up; is its audio session active). The
//! poll is cheap by construction (d268 (6)): a process-name check every 10 s while no call-app exe
//! runs, the window class and the audio session every 3 s only while one does, nothing while a
//! meeting records. The card is raised after two consecutive polls that both show the call, once
//! per call; the re-arm rule has a quiet-stretch guard (Planner): a muted minute inside a call must
//! not bring the card back.

use crate::meeting::calls::CallApp;
use std::time::{Duration, Instant};

/// The poll interval while no call-app process runs.
pub const IDLE_POLL: Duration = Duration::from_secs(10);
/// The poll interval while a call-app process runs.
pub const ACTIVE_POLL: Duration = Duration::from_secs(3);
/// Consecutive polls that must show the call before the card is raised.
pub const CONFIRM_POLLS: u8 = 2;
/// Consecutive polls without the call window that end the call (re-arm, and release "Not now").
pub const WINDOW_GONE_POLLS: u8 = 2;
/// How long the audio session must stay idle, continuously, to re-arm with the window still up.
pub const REARM_IDLE: Duration = Duration::from_secs(60);

/// What the user and the app state allow, per poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    /// The `call_detect` pref.
    pub detect_on: bool,
    /// The app's mode is Never.
    pub app_never: bool,
    /// A meeting is being recorded.
    pub recording: bool,
}

/// What one poll saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// The call app's top process, if one runs.
    pub running: Option<u32>,
    /// A visible window of a call class (the in-meeting window, not the home screen) exists.
    pub window_class_ok: bool,
    /// The app's process has an active render audio session.
    pub audio_active: bool,
}

/// A call to offer: raised once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detected {
    pub pid: u32,
}

/// The outcome of one poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Raise the card now.
    pub detected: Option<Detected>,
    /// The call is up (the Start target and the tray item), whether or not a card was raised.
    pub live: Option<u32>,
    /// When to poll next; `None` = stop polling until the pref, the mode or the recording changes.
    pub next: Option<Duration>,
}

/// What the detector remembers between polls.
#[derive(Debug, Clone, Default)]
pub struct DetectState {
    seen: u8,
    raised: bool,
    not_now: bool,
    window_gone: u8,
    idle_since: Option<Instant>,
}

impl DetectState {
    /// The user said "Not now": no card until the call's window has gone.
    pub fn not_now(&mut self) {
        self.not_now = true;
    }
}

/// One poll's decision.
///
/// Rules: nothing while detection is off, the app is Never, or a meeting records (a call being
/// recorded counts as offered: no card for it when the recording ends). With the app not running the
/// state is dropped and the process check repeats every `IDLE_POLL`. With it running, the card needs
/// the call window's class AND an active audio session on `CONFIRM_POLLS` consecutive polls, and is
/// raised once per call. The call has ended (re-arm) when its window class has been gone for
/// `WINDOW_GONE_POLLS` polls, or when its audio session has been idle for `REARM_IDLE` without a break
/// (a muted minute or a silent screen share is shorter than that in the wild; Planner). "Not now"
/// holds until the window has gone, not until audio idles.
pub fn step(st: &mut DetectState, snap: Snapshot, ctl: Control, now: Instant) -> Step {
    if !ctl.detect_on || ctl.app_never {
        *st = DetectState::default();
        return Step {
            detected: None,
            live: None,
            next: None,
        };
    }
    if ctl.recording {
        // A call recorded (or any meeting recording while Zoom runs) counts as answered: stopping it
        // mid-call must not bring the card back after a quiet minute, so it is held like "Not now",
        // until the call's window has gone (vc-zoom12-detect-L1 (d)).
        st.raised = true;
        st.not_now = true;
        st.seen = 0;
        return Step {
            detected: None,
            live: None,
            next: None,
        };
    }
    let Some(pid) = snap.running else {
        *st = DetectState::default();
        return Step {
            detected: None,
            live: None,
            next: Some(IDLE_POLL),
        };
    };
    let window_up = snap.window_class_ok;
    if window_up {
        st.window_gone = 0;
    } else {
        st.window_gone = st.window_gone.saturating_add(1);
    }
    if snap.audio_active {
        st.idle_since = None;
    } else if st.idle_since.is_none() {
        st.idle_since = Some(now);
    }
    let gone = st.window_gone >= WINDOW_GONE_POLLS;
    let idle_long = st
        .idle_since
        .is_some_and(|t| now.saturating_duration_since(t) >= REARM_IDLE);
    if gone {
        st.raised = false;
        st.not_now = false;
        st.seen = 0;
        st.idle_since = None;
    } else if st.raised && idle_long {
        st.raised = false;
        st.seen = 0;
        st.idle_since = None;
    }
    let signals = window_up && snap.audio_active;
    let mut detected = None;
    if !signals {
        st.seen = 0;
    } else if !st.raised && !st.not_now {
        st.seen = st.seen.saturating_add(1);
        if st.seen >= CONFIRM_POLLS {
            st.raised = true;
            st.seen = 0;
            detected = Some(Detected { pid });
        }
    }
    let live = (window_up && (st.raised || st.seen > 0)).then_some(pid);
    Step {
        detected,
        live,
        next: Some(ACTIVE_POLL),
    }
}

/// How long to wait before the next poll: the step's own delay; while polling is stopped (detection
/// off, the app Never, a meeting recording) the controls are looked at again every `IDLE_POLL`, so
/// polling resumes by itself when they allow it (vc-zoom12-detect-L1 (e)). No OS question is asked
/// in that wait.
pub fn wait_of(step: &Step) -> Duration {
    step.next.unwrap_or(IDLE_POLL)
}

/// The three questions the detector may ask the OS. Nothing here reads a window title.
pub trait Probe {
    /// The top process of `app` if one runs (a process-name check).
    fn app_pid(&mut self, app: &CallApp) -> Option<u32>;
    /// Whether a visible window of one of the app's call classes belongs to its process tree.
    fn window_class_ok(&mut self, app: &CallApp, pid: u32) -> bool;
    /// Whether the process (tree) has an active render audio session.
    fn audio_active(&mut self, pid: u32) -> bool;
}

/// One poll: asks the probe only what the state needs, then decides. Nothing is asked while
/// detection is off, the app is Never or a meeting records; no window or audio question while the app
/// does not run; the audio question only once the call window's class is up.
pub fn poll_once(
    probe: &mut impl Probe,
    app: &CallApp,
    st: &mut DetectState,
    ctl: Control,
    now: Instant,
) -> Step {
    let none = Snapshot {
        running: None,
        window_class_ok: false,
        audio_active: false,
    };
    if !ctl.detect_on || ctl.app_never || ctl.recording {
        return step(st, none, ctl, now);
    }
    let Some(pid) = probe.app_pid(app) else {
        return step(st, none, ctl, now);
    };
    let class = probe.window_class_ok(app, pid);
    let audio = class && probe.audio_active(pid);
    let snap = Snapshot {
        running: Some(pid),
        window_class_ok: class,
        audio_active: audio,
    };
    step(st, snap, ctl, now)
}

/// The Windows probe: a process snapshot, one window walk reading class names only, one audio session
/// enumeration. No title is read; no capture; nothing is kept between polls but the process table.
#[cfg(windows)]
pub struct WindowsProbe {
    table: std::collections::HashMap<u32, crate::meeting::proc::ProcInfo>,
    /// Where the call window was last seen (physical pixels): the card goes to its monitor.
    rect: Option<crate::ipc::dictation::Rect>,
}

#[cfg(windows)]
impl WindowsProbe {
    pub fn new() -> Self {
        WindowsProbe {
            table: Default::default(),
            rect: None,
        }
    }

    /// The call window's rectangle from the last `window_class_ok`, if it found one.
    pub fn window_rect(&self) -> Option<crate::ipc::dictation::Rect> {
        self.rect
    }

    /// Whether `pid` belongs to the call app's tree rooted at `root`.
    fn in_tree(&self, pid: u32, root: u32) -> bool {
        crate::meeting::proc::browser_root(pid, |p| self.table.get(&p).cloned()) == root
    }
}

#[cfg(windows)]
impl Default for WindowsProbe {
    fn default() -> Self {
        Self::new()
    }
}

/// Desktop suite only: `WHISPER_TEST_CALL=zoom` in a test instance makes the probe report a Zoom
/// call, so the card can be raised with no call app running (tests/windows_desktop.rs).
#[cfg(all(windows, feature = "desktop-tests"))]
fn test_call() -> bool {
    crate::is_test_instance() && std::env::var("WHISPER_TEST_CALL").as_deref() == Ok("zoom")
}

#[cfg(windows)]
impl Probe for WindowsProbe {
    fn app_pid(&mut self, app: &CallApp) -> Option<u32> {
        #[cfg(feature = "desktop-tests")]
        if test_call() {
            return Some(std::process::id());
        }
        self.table = crate::meeting::proc::snapshot();
        let own = std::process::id();
        let found = self
            .table
            .iter()
            .filter(|(_, i)| app.has_exe(&i.exe))
            .map(|(pid, _)| *pid)
            .min()?;
        let table = &self.table;
        crate::meeting::proc::call_app(found, own, |p| table.get(&p).cloned())
            .ok()
            .map(|r| r.pid)
    }

    fn window_class_ok(&mut self, app: &CallApp, pid: u32) -> bool {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{HWND, LPARAM, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        };
        #[cfg(feature = "desktop-tests")]
        if test_call() {
            return true;
        }
        struct Walk<'a> {
            probe: &'a WindowsProbe,
            root: u32,
            classes: &'static [&'static str],
            found: bool,
            rect: Option<crate::ipc::dictation::Rect>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: `lparam` is the address of the `Walk` below, alive for the whole EnumWindows call.
            let walk = unsafe { &mut *(lparam.0 as *mut Walk) };
            let mut wpid = 0u32;
            // SAFETY: plain window queries on the handle the system just passed; a class name is
            // read into a local buffer; nothing is kept.
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut wpid));
                if wpid == 0
                    || !IsWindowVisible(hwnd).as_bool()
                    || !walk.probe.in_tree(wpid, walk.root)
                {
                    return BOOL(1);
                }
                let mut buf = [0u16; 128];
                let n = GetClassNameW(hwnd, &mut buf);
                if n > 0 {
                    let class = String::from_utf16_lossy(&buf[..n as usize]);
                    if walk.classes.iter().any(|c| c.eq_ignore_ascii_case(&class)) {
                        walk.found = true;
                        let mut r = RECT::default();
                        if GetWindowRect(hwnd, &mut r).is_ok() {
                            walk.rect = Some(crate::ipc::dictation::Rect {
                                x: r.left,
                                y: r.top,
                                width: r.right - r.left,
                                height: r.bottom - r.top,
                            });
                        }
                        return BOOL(0);
                    }
                }
            }
            BOOL(1)
        }
        let mut walk = Walk {
            probe: self,
            root: pid,
            classes: crate::meeting::calls::call_window_classes(app.id),
            found: false,
            rect: None,
        };
        // SAFETY: the callback only touches `walk`, which outlives the call.
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut walk as *mut Walk as isize));
        }
        let (found, rect) = (walk.found, walk.rect);
        self.rect = rect;
        found
    }

    fn audio_active(&mut self, pid: u32) -> bool {
        use windows::core::Interface;
        use windows::Win32::Media::Audio::{
            eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2,
            IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
        #[cfg(feature = "desktop-tests")]
        if test_call() {
            return true;
        }
        // SAFETY: COM calls on interfaces created here and dropped at the end; a session's process
        // id and state are read, nothing else.
        unsafe {
            // Only the default render endpoint is read: Zoom playing on another speaker is not seen
            // (the detector fails closed: no card). Written down for zoom-6, the attended check.
            let Ok(devices) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return false;
            };
            let Ok(device) = devices.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
                return false;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                return false;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                return false;
            };
            let count = sessions.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(control) = sessions.GetSession(i) else {
                    continue;
                };
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(spid) = control2.GetProcessId() else {
                    continue;
                };
                if spid != 0
                    && self.in_tree(spid, pid)
                    && control2
                        .GetState()
                        .is_ok_and(|s| s == AudioSessionStateActive)
                {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::calls::call_app_by_id;

    const ON: Control = Control {
        detect_on: true,
        app_never: false,
        recording: false,
    };

    fn snap(class: bool, audio: bool) -> Snapshot {
        Snapshot {
            running: Some(20),
            window_class_ok: class,
            audio_active: audio,
        }
    }

    const CALL: Snapshot = Snapshot {
        running: Some(20),
        window_class_ok: true,
        audio_active: true,
    };
    const QUIET: Snapshot = Snapshot {
        running: Some(20),
        window_class_ok: true,
        audio_active: false,
    };
    const NO_WINDOW: Snapshot = Snapshot {
        running: Some(20),
        window_class_ok: false,
        audio_active: false,
    };

    /// A clock and a state: each `poll` is one ACTIVE_POLL later.
    struct Rig {
        st: DetectState,
        now: Instant,
        ctl: Control,
        cards: u32,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                st: DetectState::default(),
                now: Instant::now(),
                ctl: ON,
                cards: 0,
            }
        }
        fn poll(&mut self, s: Snapshot) -> bool {
            self.now += ACTIVE_POLL;
            let r = step(&mut self.st, s, self.ctl, self.now);
            if r.detected.is_some() {
                self.cards += 1;
            }
            r.detected.is_some()
        }
        fn polls(&mut self, n: u32, s: Snapshot) {
            for _ in 0..n {
                self.poll(s);
            }
        }
        /// Polls `s` for `secs` seconds.
        fn secs(&mut self, secs: u64, s: Snapshot) {
            self.polls((secs / ACTIVE_POLL.as_secs()) as u32, s);
        }
        /// A call up for the first time: two polls raise the card.
        fn raise(&mut self) {
            self.polls(2, CALL);
            assert_eq!(self.cards, 1, "the first call raised one card");
        }
    }

    #[test]
    fn a_call_needs_the_window_class_and_an_active_audio_session() {
        let mut r = Rig::new();
        r.polls(6, snap(true, false));
        r.polls(6, snap(false, true));
        assert_eq!(r.cards, 0, "either signal alone is not a call");
        r.polls(2, CALL);
        assert_eq!(r.cards, 1);
        // One poll of a call, then the window is gone while audio still plays: no card.
        let mut r = Rig::new();
        r.poll(CALL);
        assert!(
            !r.poll(snap(false, true)),
            "audio alone never completes a call"
        );
    }

    #[test]
    fn two_polls_in_a_row_raise_the_card_not_one() {
        let mut r = Rig::new();
        assert!(!r.poll(CALL), "the first poll waits");
        assert!(!r.poll(QUIET), "a gap resets the count");
        assert!(!r.poll(CALL));
        assert!(r.poll(CALL), "the second consecutive poll raises it");
    }

    #[test]
    fn the_card_is_raised_once_per_meeting_and_rearms_after_the_call_ends() {
        let mut r = Rig::new();
        r.raise();
        r.polls(20, CALL);
        assert_eq!(r.cards, 1, "once per call");
        r.poll(NO_WINDOW);
        r.polls(2, CALL);
        assert_eq!(
            r.cards, 1,
            "one poll without the window is not the end of the call"
        );
        r.polls(WINDOW_GONE_POLLS as u32, NO_WINDOW);
        r.polls(2, CALL);
        assert_eq!(r.cards, 2, "a new call raises a new card");
    }

    #[test]
    fn not_now_holds_until_the_window_has_gone() {
        let mut r = Rig::new();
        r.raise();
        r.st.not_now();
        r.secs(90, QUIET);
        r.polls(4, CALL);
        assert_eq!(
            r.cards, 1,
            "audio idling and coming back does not release Not now"
        );
        r.polls(WINDOW_GONE_POLLS as u32, NO_WINDOW);
        r.polls(2, CALL);
        assert_eq!(r.cards, 2, "the window went: the next call asks again");
    }

    /// Planner: a muted stretch or a screen share without sound inside a call must not bring the
    /// card back.
    #[test]
    fn a_quiet_stretch_inside_a_call_does_not_re_arm() {
        let mut r = Rig::new();
        r.raise();
        r.secs(30, QUIET);
        r.polls(4, CALL);
        assert_eq!(
            r.cards, 1,
            "30 s of silence with the window up: no second card"
        );

        let mut r = Rig::new();
        r.raise();
        r.secs(65, QUIET);
        r.polls(2, CALL);
        assert_eq!(
            r.cards, 2,
            "65 s idle: the call is treated as over and re-armed"
        );

        let mut r = Rig::new();
        r.raise();
        r.poll(QUIET);
        r.polls(2, CALL);
        assert_eq!(r.cards, 1, "a single idle poll never re-arms");
    }

    /// vc-zoom12-detect-L1 (d): stopping the recording of a call must not bring the card back after
    /// a quiet minute; it is held until the call's window has gone.
    #[test]
    fn stopping_a_recording_mid_call_does_not_ask_again_after_a_quiet_minute() {
        let mut r = Rig::new();
        r.raise();
        r.ctl.recording = true;
        r.polls(2, CALL);
        r.ctl.recording = false;
        r.secs(90, QUIET);
        r.polls(4, CALL);
        assert_eq!(r.cards, 1, "no second card for the same call");
        r.polls(WINDOW_GONE_POLLS as u32, NO_WINDOW);
        r.polls(2, CALL);
        assert_eq!(r.cards, 2, "the next call asks");
    }

    /// vc-zoom12-detect-L1 (e): while polling is stopped the controls are looked at again every
    /// 10 s, so it resumes by itself when the recording stops.
    #[test]
    fn polling_resumes_by_itself_when_the_recording_stops() {
        let mut st = DetectState::default();
        let now = Instant::now();
        let recording = Control {
            recording: true,
            ..ON
        };
        assert_eq!(wait_of(&step(&mut st, CALL, recording, now)), IDLE_POLL);
        assert_eq!(wait_of(&step(&mut st, CALL, ON, now)), ACTIVE_POLL);
        let none = Snapshot {
            running: None,
            ..CALL
        };
        assert_eq!(wait_of(&step(&mut st, none, ON, now)), IDLE_POLL);
    }

    #[test]
    fn nothing_is_polled_or_raised_while_a_meeting_records() {
        let mut r = Rig::new();
        r.ctl.recording = true;
        r.polls(6, CALL);
        assert_eq!(r.cards, 0);
        let s = step(&mut r.st, CALL, r.ctl, r.now);
        assert_eq!(s.next, None, "no polling while recording");
        // The call that was being recorded does not raise a card when the recording ends.
        r.ctl.recording = false;
        r.polls(6, CALL);
        assert_eq!(r.cards, 0, "once per meeting: it was recorded");
        r.polls(WINDOW_GONE_POLLS as u32, NO_WINDOW);
        r.polls(2, CALL);
        assert_eq!(r.cards, 1, "the next call asks");
    }

    #[test]
    fn detection_off_or_app_never_raises_nothing() {
        for ctl in [
            Control {
                detect_on: false,
                ..ON
            },
            Control {
                app_never: true,
                ..ON
            },
        ] {
            let mut r = Rig::new();
            r.ctl = ctl;
            r.polls(10, CALL);
            assert_eq!(r.cards, 0);
            assert_eq!(step(&mut r.st, CALL, ctl, r.now).next, None);
        }
    }

    #[test]
    fn the_live_call_is_the_start_target_while_it_is_up() {
        let mut r = Rig::new();
        assert_eq!(step(&mut r.st, snap(true, false), ON, r.now).live, None);
        r.raise();
        r.now += ACTIVE_POLL;
        assert_eq!(step(&mut r.st, QUIET, ON, r.now).live, Some(20));
        r.polls(WINDOW_GONE_POLLS as u32, NO_WINDOW);
        r.now += ACTIVE_POLL;
        assert_eq!(step(&mut r.st, NO_WINDOW, ON, r.now).live, None);
    }

    /// A fake probe that counts what the detector asks.
    #[derive(Default)]
    struct Fake {
        pid: Option<u32>,
        class: bool,
        audio: bool,
        app_pid_calls: u32,
        class_calls: u32,
        audio_calls: u32,
    }

    impl Probe for Fake {
        fn app_pid(&mut self, _app: &CallApp) -> Option<u32> {
            self.app_pid_calls += 1;
            self.pid
        }
        fn window_class_ok(&mut self, _app: &CallApp, _pid: u32) -> bool {
            self.class_calls += 1;
            self.class
        }
        fn audio_active(&mut self, _pid: u32) -> bool {
            self.audio_calls += 1;
            self.audio
        }
    }

    /// Runs the poller for `minutes` of simulated time, honouring each step's `next`.
    fn run(probe: &mut Fake, ctl: Control, minutes: u64) -> (DetectState, u32) {
        let zoom = call_app_by_id("zoom").unwrap();
        let mut st = DetectState::default();
        let mut now = Instant::now();
        let end = now + Duration::from_secs(60 * minutes);
        let mut polls = 0;
        while now < end {
            let s = poll_once(probe, zoom, &mut st, ctl, now);
            polls += 1;
            match s.next {
                Some(d) => now += d,
                None => break,
            }
        }
        (st, polls)
    }

    #[test]
    fn the_idle_poll_does_no_window_or_audio_work() {
        let mut p = Fake::default(); // no Zoom process
        let (_, polls) = run(&mut p, ON, 1);
        assert_eq!(polls, 6, "one process check every 10 s");
        assert_eq!(p.app_pid_calls, 6);
        assert_eq!(
            (p.class_calls, p.audio_calls),
            (0, 0),
            "no window walk, no audio call"
        );
    }

    #[test]
    fn the_poll_work_per_minute_is_bounded_while_zoom_runs() {
        let mut p = Fake {
            pid: Some(20),
            class: true,
            audio: true,
            ..Fake::default()
        };
        let (_, polls) = run(&mut p, ON, 1);
        assert_eq!(polls, 20, "every 3 s");
        assert!(p.class_calls <= 20 && p.audio_calls <= 20);
    }

    #[test]
    fn nothing_at_all_is_asked_while_recording_or_off() {
        for ctl in [
            Control {
                recording: true,
                ..ON
            },
            Control {
                detect_on: false,
                ..ON
            },
        ] {
            let mut p = Fake {
                pid: Some(20),
                class: true,
                audio: true,
                ..Fake::default()
            };
            run(&mut p, ctl, 1);
            assert_eq!(
                (p.app_pid_calls, p.class_calls, p.audio_calls),
                (0, 0, 0),
                "{ctl:?}"
            );
        }
    }

    #[test]
    fn a_speaker_test_or_a_played_recording_is_not_a_call() {
        // Audio playing, no call window class (a speaker test, a played recording).
        let mut p = Fake {
            pid: Some(20),
            class: false,
            audio: true,
            ..Fake::default()
        };
        let zoom = call_app_by_id("zoom").unwrap();
        let mut st = DetectState::default();
        let mut now = Instant::now();
        for _ in 0..10 {
            now += ACTIVE_POLL;
            assert_eq!(poll_once(&mut p, zoom, &mut st, ON, now).detected, None);
        }
        // The class present but the audio session idle (the lobby, a window left open).
        let mut p = Fake {
            pid: Some(20),
            class: true,
            audio: false,
            ..Fake::default()
        };
        for _ in 0..10 {
            now += ACTIVE_POLL;
            assert_eq!(poll_once(&mut p, zoom, &mut st, ON, now).detected, None);
        }
        // Both: a call.
        p.audio = true;
        now += ACTIVE_POLL;
        poll_once(&mut p, zoom, &mut st, ON, now);
        now += ACTIVE_POLL;
        assert!(poll_once(&mut p, zoom, &mut st, ON, now).detected.is_some());
    }

    /// Privacy by construction: the probe has no title question and nothing in this file reads one.
    #[test]
    fn no_window_title_is_read_anywhere_in_the_detector() {
        let src = include_str!("detect.rs");
        for needle in [
            concat!("GetWindow", "Text"),
            concat!("InternalGetWindow", "Text"),
            concat!("SendMessage", "W"),
            concat!("SendMessage", "Timeout"),
            concat!("WM_GET", "TEXT"),
            concat!("UIAutom", "ation"),
        ] {
            assert!(!src.contains(needle), "detect.rs mentions {needle}");
        }
    }
}
