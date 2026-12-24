//! The call watch (d264, zoom-3): the glue between the detector, the overlay card, the call
//! commands and the meeting service. Everything here waits behind `calls::CALL_RECORDING_ENABLED`:
//! while it is off the thread is not started and no command records.
//!
//! The Zoom pid never crosses to the UI: the commands take the app's id, and `record` re-resolves the
//! app by pid AND exe name first (a click can come 20 s after the detection).
//!
//! A call view (the card, the start notice, the failure line) is shown by the core opening and
//! placing the overlay window itself (the monitor holding the Zoom window), then sending ONE call
//! event, never an `OverlayEvent::Show`: the overlay page cannot tell a call's own Show from a
//! dictation's (vc-zoom5-bareshow-H1). While a dictation owns the overlay the core does not move or
//! resize the window: the view waits, then shows (`pending_dead` says which waits run out).

use crate::ipc::dictation::{OverlayEvent, Rect};
use crate::ipc::meeting::{CallAppInfo, CallAppMode, MeetingEvent};
use crate::meeting::calls::{self, AutoStart, CallApp, OnDetect, OVERLAY};
use crate::meeting::proc;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// The call seen right now: its app, the top process (held here, never sent to the UI) and where its
/// window is (the card goes to that monitor).
#[derive(Debug, Clone, Copy)]
struct Seen {
    app: &'static CallApp,
    pid: u32,
    rect: Option<Rect>,
}

/// What a call view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallView {
    /// The card "Record this <app> meeting?".
    Prompt { always_held: bool },
    /// The start notice: Stop (after Record) or Undo (after an automatic start).
    Started { auto: bool },
    /// Nothing is recording: why, in one line.
    Failed { reason: String },
}

impl CallView {
    /// How long the core lets this view stay up with no close from the page.
    fn backstop(&self) -> Duration {
        match self {
            CallView::Prompt { .. } => calls::CARD_BACKSTOP,
            _ => calls::VIEW_BACKSTOP,
        }
    }

    fn event(&self, app: CallAppInfo) -> OverlayEvent {
        match self {
            CallView::Prompt { always_held } => OverlayEvent::CallPrompt {
                app,
                always_held: *always_held,
            },
            CallView::Started { auto } => OverlayEvent::CallStarted { app, auto: *auto },
            CallView::Failed { reason } => OverlayEvent::CallFailed {
                app,
                reason: reason.clone(),
            },
        }
    }
}

/// The overlay as the call views use it (a seam, so the order of what is sent is tested).
pub trait Overlay {
    /// Another view (a dictation) owns the overlay now.
    fn busy(&self) -> bool;
    /// A call view is already up (the window is already placed).
    fn call_view_up(&self) -> bool;
    /// Opens the overlay window on the monitor holding `at` (the primary one's pointer-centred
    /// fallback when its place is unknown).
    fn show_window(&mut self, at: Option<Rect>) -> anyhow::Result<()>;
    /// Sends one overlay event.
    fn emit(&mut self, e: OverlayEvent);
    /// Notes that a call view was sent; the core hides it after `limit` with no close from the page.
    fn mark_shown(&mut self, limit: Duration);
}

/// What became of a call view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presented {
    Shown,
    /// A dictation owns the overlay: nothing was moved or sent; try again later.
    Waiting,
    /// The window couldn't be shown.
    Failed,
}

/// Shows `view`: the window first (unless a call view is already up), then exactly one call event.
/// No `Show` event is ever sent for a call.
pub fn present(
    o: &mut impl Overlay,
    app: &CallApp,
    view: &CallView,
    at: Option<Rect>,
) -> Presented {
    if o.busy() {
        return Presented::Waiting;
    }
    if !o.call_view_up() && o.show_window(at).is_err() {
        return Presented::Failed;
    }
    o.emit(view.event(info_of(app)));
    o.mark_shown(view.backstop());
    Presented::Shown
}

/// The real overlay.
struct AppOverlay<'a>(&'a AppHandle);

impl Overlay for AppOverlay<'_> {
    fn busy(&self) -> bool {
        OVERLAY.busy(Instant::now())
    }
    fn call_view_up(&self) -> bool {
        OVERLAY.card.is_up()
    }
    fn show_window(&mut self, at: Option<Rect>) -> anyhow::Result<()> {
        use crate::windows::{Placement, Win};
        crate::windows::show(
            self.0,
            Win::Overlay,
            at.map_or(Placement::Centered, Placement::Over),
        )
    }
    fn emit(&mut self, e: OverlayEvent) {
        crate::windows::overlay_gate::emit(self.0, e);
    }
    fn mark_shown(&mut self, limit: Duration) {
        OVERLAY.card.shown_for(Instant::now(), limit);
    }
}

/// A view that had to wait for a dictation, with its app, place and when it was asked for.
type Pending = (&'static CallApp, CallView, Option<Rect>, Instant);
/// The question that was shown and has no answer yet, with its app and place.
type Question = (&'static CallApp, CallView, Option<Rect>);

#[derive(Default)]
struct Watch {
    state: Mutex<crate::meeting::detect::DetectState>,
    seen: Mutex<Option<Seen>>,
    auto: Mutex<Option<AutoStart>>,
    /// The card (the question) is out, not a later notice: only it ends with the call, and only it is
    /// brought back after a dictation took it.
    question: Mutex<Option<Question>>,
    pending: Mutex<Option<Pending>>,
}

impl Watch {
    /// The question was answered, or its call or card is over: it is not brought back.
    fn question_over(&self) {
        let mut question = lock(&self.question);
        if question.take().is_some() {
            let mut pending = lock(&self.pending);
            if matches!(&*pending, Some((_, CallView::Prompt { .. }, _, _))) {
                *pending = None;
            }
        }
    }
}

fn watch() -> &'static Watch {
    static WATCH: OnceLock<Watch> = OnceLock::new();
    WATCH.get_or_init(Watch::default)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn info_of(app: &CallApp) -> CallAppInfo {
    CallAppInfo {
        id: app.id.into(),
        display: app.display.into(),
    }
}

/// Shows a call view now, or keeps it waiting for the dictation that owns the overlay.
fn show_view(app: &AppHandle, call: &'static CallApp, view: CallView, at: Option<Rect>) {
    show_on(watch(), &mut AppOverlay(app), call, view, at);
}

fn show_on(
    w: &Watch,
    o: &mut impl Overlay,
    call: &'static CallApp,
    view: CallView,
    at: Option<Rect>,
) {
    let asks = matches!(view, CallView::Prompt { .. });
    match present(o, call, &view, at) {
        Presented::Shown => {
            *lock(&w.pending) = None;
            *lock(&w.question) = asks.then_some((call, view, at));
        }
        Presented::Waiting => {
            let mut pending = lock(&w.pending);
            // A failure that waits is kept until it is shown: a later question doesn't replace it
            // (dictfe-zoom-autofail-silent-M1). A later start notice or failure is newer news and does.
            let keep = asks && matches!(&*pending, Some((_, CallView::Failed { .. }, _, _)));
            if !keep {
                *pending = Some((call, view, at, Instant::now()));
            }
        }
        Presented::Failed => {
            // One try: a question whose window can't be opened is not brought back every poll.
            if asks {
                *lock(&w.question) = None;
            }
            log::warn!("call watch: the {} view wasn't shown", call.display);
        }
    }
}

/// Whether a waiting view is out of date: the question as soon as its call has ended (a stale
/// Record card must not come back, and a dictation longer than 30 s must not mean the call is never
/// offered); the start notice after the card backstop (vc-zoom3b-L1). A start that failed is told
/// however long the dictation was (dictfe-zoom-autofail-silent-M1).
fn pending_dead(view: &CallView, waited: Duration, call_up: bool) -> bool {
    match view {
        CallView::Prompt { .. } => !call_up,
        CallView::Failed { .. } => false,
        CallView::Started { .. } => waited >= calls::CARD_BACKSTOP,
    }
}

/// Tries a waiting view again; one that is out of date is dropped.
fn retry_pending(app: &AppHandle) {
    retry_on(watch(), &mut AppOverlay(app));
}

fn retry_on(w: &Watch, o: &mut impl Overlay) {
    // A question another view took off the screen (a dictation) waits here too: the page draws it
    // again at Hide, but into the window the dictation hid, so the core has to open it again
    // (dictfe-zoom-card-lost-M2).
    if !o.call_view_up() {
        if let Some((call, view, at)) = lock(&w.question).clone() {
            lock(&w.pending).get_or_insert((call, view, at, Instant::now()));
        }
    }
    let waiting = lock(&w.pending).take();
    let Some((call, view, at, since)) = waiting else {
        return;
    };
    if pending_dead(&view, since.elapsed(), lock(&w.seen).is_some()) {
        return;
    }
    // A wait that goes on keeps its first time.
    show_on(w, o, call, view, at);
    if let Some(p) = lock(&w.pending).as_mut() {
        p.3 = since;
    }
}

/// The call the detector sees now (the Start target in Meetings and the tray item), if any.
pub fn detected() -> Option<CallAppInfo> {
    lock(&watch().seen).map(|s| info_of(s.app))
}

/// Starts the watch thread. Nothing runs while recording a call app is off.
pub fn start(app: &AppHandle) {
    if calls::recording_available().is_err() {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("call-watch".into())
        .spawn(move || run(app));
    if let Err(e) = spawned {
        log::warn!("the call watch isn't running: {e}");
    }
}

#[cfg(windows)]
fn run(app: AppHandle) {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    // One COM apartment for this thread's audio-session reads (not one per poll).
    // SAFETY: called once on this thread before any COM use, never balanced: the thread lives for
    // the app's life.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let zoom = calls::call_app_by_id("zoom").expect("zoom is in the call-app table");
    let mut probe = crate::meeting::detect::WindowsProbe::new();
    loop {
        let wait = tick(&app, &mut probe, zoom);
        std::thread::sleep(wait);
    }
}

#[cfg(not(windows))]
fn run(_app: AppHandle) {}

/// What a newly detected call does (d271): asks with the card, starts by itself (Always, with
/// someone there), or nothing. Only `start` records; a card records when the user answers it.
#[cfg(any(windows, test))]
fn on_detected(
    mode: CallAppMode,
    unlocked: bool,
    idle: Option<Duration>,
    ask: impl FnOnce(bool),
    start: impl FnOnce(),
) {
    let decision = calls::on_detect(mode, unlocked, idle);
    match decision {
        OnDetect::Nothing => {}
        OnDetect::Card => ask(calls::always_held(mode, decision)),
        OnDetect::AutoStart => start(),
    }
}

/// One poll and what follows from it; returns how long to wait. While detection is off, the app is
/// Never or a meeting records, nothing is asked of the OS: only the controls are read, and polling
/// resumes by itself when they allow it.
#[cfg(windows)]
fn tick(
    app: &AppHandle,
    probe: &mut crate::meeting::detect::WindowsProbe,
    zoom: &'static CallApp,
) -> Duration {
    use crate::meeting::detect::{self, Control};
    let Ok(svc) = crate::meeting::service(app) else {
        return detect::IDLE_POLL;
    };
    let now = Instant::now();
    if OVERLAY.card.expired(now) {
        card_closed(app);
    }
    let mode = svc.call_mode(zoom.id).unwrap_or(CallAppMode::Ask);
    let ctl = Control {
        detect_on: svc.call_detect().unwrap_or(true),
        app_never: mode == CallAppMode::Never,
        recording: svc.live_id().is_some(),
    };
    let step = {
        let mut st = lock(&watch().state);
        detect::poll_once(probe, zoom, &mut st, ctl, now)
    };
    let seen_now = step.live.map(|pid| Seen {
        app: zoom,
        pid,
        rect: probe.window_rect(),
    });
    let before = std::mem::replace(&mut *lock(&watch().seen), seen_now);
    if before.is_some() != seen_now.is_some() {
        // The Meetings page and the tray refresh their Start target.
        (svc.cfg.emit)(MeetingEvent::CallDetectionChanged {
            app: seen_now.map(|s| info_of(s.app)),
        });
    }
    // The call ended while its card was up: the card goes without an answer.
    if before.is_some() && seen_now.is_none() && lock(&watch().question).take().is_some() {
        crate::windows::overlay_gate::emit(app, OverlayEvent::CallGone { app: info_of(zoom) });
        card_closed(app);
    }
    // After the call state is fresh, so a question whose call just ended is dropped.
    retry_pending(app);
    if step.detected.is_some() {
        on_detected(
            mode,
            session_unlocked(),
            since_last_input(),
            |always_held| {
                show_view(
                    app,
                    zoom,
                    CallView::Prompt { always_held },
                    seen_now.and_then(|s| s.rect),
                )
            },
            || {
                if let Err(e) = record(app, zoom.id, true) {
                    log::warn!("call watch: the automatic start failed: {e:#}");
                }
            },
        );
    }
    detect::wait_of(&step)
}

/// The card's "Not now": no card again for this call, until its window has gone.
pub fn not_now(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(calls::call_app_by_id(id).is_some(), "Unknown call app {id}");
    lock(&watch().state).not_now();
    watch().question_over();
    Ok(())
}

/// Starts a recording of the call app `id` now: re-resolves it by pid AND exe, then starts the
/// meeting. `auto` = it started by itself ("Always"): the Undo may take it back for 10 s.
pub fn record(app: &AppHandle, id: &str, auto: bool) -> anyhow::Result<i64> {
    calls::recording_available().map_err(anyhow::Error::msg)?;
    let call = calls::call_app_by_id(id).ok_or_else(|| anyhow::anyhow!("Unknown call app {id}"))?;
    let seen = *lock(&watch().seen);
    let rect = seen.and_then(|s| s.rect);
    let result = (|| {
        let seen = seen.filter(|s| s.app.id == call.id).ok_or_else(|| {
            anyhow::anyhow!("There's no {} call to record right now.", call.display)
        })?;
        let table = proc::snapshot();
        let resolved = proc::ResolvedCall {
            app: call,
            pid: seen.pid,
        };
        anyhow::ensure!(
            proc::recheck(&resolved, std::process::id(), |p| table.get(&p).cloned()),
            "{} changed since the call was detected, so nothing is recording.",
            call.display
        );
        let svc = crate::meeting::service(app)?;
        svc.start_call(proc::CallBrowser {
            pid: seen.pid,
            name: call.display.into(),
            kind: call.kind,
        })
    })();
    finish_start(
        watch(),
        &mut AppOverlay(app),
        call,
        auto,
        rect,
        result,
        |event| match crate::meeting::service(app) {
            Ok(svc) => (svc.cfg.emit)(event),
            Err(e) => log::warn!("call watch: the failed start wasn't reported: {e:#}"),
        },
    )
}

/// What follows a start of `call`'s recording: the question is over, then the start notice or the
/// failure line. An automatic start that failed is also told through `report` (the tray shows an
/// error): the user didn't ask, so may not be looking (dictfe-zoom-autofail-silent-M1).
fn finish_start(
    w: &Watch,
    o: &mut impl Overlay,
    call: &'static CallApp,
    auto: bool,
    rect: Option<Rect>,
    result: anyhow::Result<i64>,
    report: impl Fn(MeetingEvent),
) -> anyhow::Result<i64> {
    w.question_over();
    match &result {
        Ok(meeting) => {
            if auto {
                *lock(&w.auto) = Some(AutoStart {
                    meeting: *meeting,
                    app: call.id,
                    at: Instant::now(),
                });
            }
            show_on(w, o, call, CallView::Started { auto }, rect);
        }
        Err(e) => {
            let reason = format!("{e:#}");
            if auto {
                report(MeetingEvent::Error {
                    message: format!("The {} call isn't being recorded: {reason}", call.display),
                });
            }
            show_on(w, o, call, CallView::Failed { reason }, rect);
        }
    }
    result
}

/// "Always for <app>": sets the mode to Always and starts the recording (with the notice and Undo).
pub fn always(app: &AppHandle, id: &str) -> anyhow::Result<i64> {
    let svc = crate::meeting::service(app)?;
    svc.set_call_mode(id, CallAppMode::Always)?;
    record(app, id, true)
}

/// What the user is told when the Undo is too late.
pub const TOO_LATE: &str = "Too late to undo. Stop it from Meetings if you want it gone.";

/// The Undo, ONE call: stops the recording that just started by itself, deletes it, and puts the app
/// back to Ask. Refused after 10 s from the start, or for any other meeting.
pub fn undo(app: &AppHandle) -> anyhow::Result<()> {
    let svc = crate::meeting::service(app)?;
    let auto = *lock(&watch().auto);
    let id = calls::undo_target(auto, svc.live_id(), Instant::now())
        .ok_or_else(|| anyhow::anyhow!(TOO_LATE))?;
    let started_by = auto.map_or("zoom", |a| a.app);
    // The setting first: the Undo means "not by itself again". If the discard then fails the
    // recording is still on, which is what the failure card says; if the setting failed nothing was
    // stopped (vc-zoom3-undo-L1).
    svc.set_call_mode(started_by, CallAppMode::Ask)?;
    svc.discard_live(id)?;
    *lock(&watch().auto) = None;
    card_closed(app);
    Ok(())
}

/// The page ended its call view (or the core's backstop did): hide the overlay, but only while it
/// still shows a call view, so a dictation that started meanwhile is never hidden.
pub fn card_closed(app: &AppHandle) {
    watch().question_over();
    if OVERLAY.card.close() {
        crate::windows::hide(app, crate::windows::Win::Overlay);
    }
}

/// Whether the Windows session is unlocked: the input desktop can be opened only when it is.
#[cfg(windows)]
fn session_unlocked() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP,
    };
    // SAFETY: opens the input desktop with the narrowest right and closes it at once.
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) {
            Ok(desktop) => {
                let _ = CloseDesktop(desktop);
                true
            }
            Err(_) => false,
        }
    }
}

/// How long ago the last keyboard or mouse input was, if the OS says.
#[cfg(windows)]
fn since_last_input() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: one correctly sized struct written by the call; a tick count read.
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return None;
        }
        Some(Duration::from_millis(
            GetTickCount().wrapping_sub(info.dwTime) as u64,
        ))
    }
}

#[cfg(not(windows))]
fn session_unlocked() -> bool {
    true
}

#[cfg(not(windows))]
fn since_last_input() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::calls::call_app_by_id;

    /// An overlay that records what the core does to it, in order.
    #[derive(Default)]
    struct Fake {
        busy: bool,
        up: bool,
        window_fails: bool,
        windows: Vec<Option<Rect>>,
        events: Vec<OverlayEvent>,
        shown: u32,
        limits: Vec<Duration>,
    }

    impl Overlay for Fake {
        fn busy(&self) -> bool {
            self.busy
        }
        fn call_view_up(&self) -> bool {
            self.up
        }
        fn show_window(&mut self, at: Option<Rect>) -> anyhow::Result<()> {
            anyhow::ensure!(!self.window_fails, "no monitor");
            self.windows.push(at);
            Ok(())
        }
        fn emit(&mut self, e: OverlayEvent) {
            self.events.push(e);
        }
        fn mark_shown(&mut self, limit: Duration) {
            self.shown += 1;
            self.up = true;
            self.limits.push(limit);
        }
    }

    fn zoom() -> &'static CallApp {
        call_app_by_id("zoom").unwrap()
    }

    const PLACE: Option<Rect> = Some(Rect {
        x: 1920,
        y: 0,
        width: 800,
        height: 600,
    });

    fn no_show(events: &[OverlayEvent]) -> bool {
        !events
            .iter()
            .any(|e| matches!(e, OverlayEvent::Show { .. }))
    }

    /// vc-zoom5-bareshow-H1: the page cannot tell a call's own Show from a dictation's, so a call
    /// sends none: the window is opened by the core, then exactly one call event.
    #[test]
    fn a_call_prompt_opens_the_window_then_sends_exactly_one_call_event_and_no_show() {
        let mut o = Fake::default();
        let r = present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: false },
            PLACE,
        );
        assert_eq!(r, Presented::Shown);
        assert_eq!(
            o.windows,
            vec![PLACE],
            "the window on the Zoom window's monitor"
        );
        assert_eq!(o.events.len(), 1);
        assert!(matches!(
            &o.events[0],
            OverlayEvent::CallPrompt { app, always_held: false } if app.id == "zoom" && app.display == "Zoom"
        ));
        assert!(no_show(&o.events));
        assert_eq!(o.shown, 1);
    }

    #[test]
    fn an_auto_start_notice_is_exactly_callstarted_and_no_show() {
        let mut o = Fake::default();
        present(&mut o, zoom(), &CallView::Started { auto: true }, PLACE);
        assert_eq!(o.events.len(), 1);
        assert!(matches!(
            &o.events[0],
            OverlayEvent::CallStarted { auto: true, .. }
        ));
        assert!(no_show(&o.events));
        assert_eq!(o.windows.len(), 1);
    }

    #[test]
    fn a_view_over_a_card_that_is_up_does_not_move_the_window_again() {
        let mut o = Fake {
            up: true,
            ..Fake::default()
        };
        present(&mut o, zoom(), &CallView::Started { auto: false }, PLACE);
        assert!(o.windows.is_empty(), "the card's window is already placed");
        assert_eq!(o.events.len(), 1);
    }

    /// Planner (c): while a dictation owns the overlay the core neither moves nor resizes the window.
    #[test]
    fn a_call_waits_while_a_dictation_owns_the_overlay() {
        let mut o = Fake {
            busy: true,
            ..Fake::default()
        };
        let r = present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: false },
            PLACE,
        );
        assert_eq!(r, Presented::Waiting);
        assert!(o.windows.is_empty(), "the window was not moved");
        assert!(o.events.is_empty(), "nothing was sent");
        assert_eq!(o.shown, 0);
        // The dictation ended: the call shows.
        o.busy = false;
        let r = present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: false },
            PLACE,
        );
        assert_eq!(r, Presented::Shown);
        assert_eq!(o.windows.len(), 1);
    }

    #[test]
    fn a_window_that_cannot_be_shown_sends_nothing() {
        let mut o = Fake {
            window_fails: true,
            ..Fake::default()
        };
        let r = present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: false },
            None,
        );
        assert_eq!(r, Presented::Failed);
        assert!(o.events.is_empty());
        assert_eq!(o.shown, 0);
    }

    #[test]
    fn the_views_carry_their_flags_and_the_fixed_name() {
        let mut o = Fake::default();
        present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: true },
            None,
        );
        o.up = false;
        present(
            &mut o,
            zoom(),
            &CallView::Failed {
                reason: "Zoom changed".into(),
            },
            None,
        );
        assert!(matches!(
            &o.events[0],
            OverlayEvent::CallPrompt {
                always_held: true,
                ..
            }
        ));
        assert!(matches!(
            &o.events[1],
            OverlayEvent::CallFailed { reason, .. } if reason == "Zoom changed"
        ));
    }

    #[test]
    fn the_undo_refusal_is_one_short_sentence_case_line() {
        assert!(!TOO_LATE.contains('\n'));
        assert!(TOO_LATE.starts_with("Too late to undo."));
        assert!(TOO_LATE.len() < 80);
    }

    /// vc-zoom3-backstop-M1: the question has the short backstop, every later view the long one.
    #[test]
    fn only_the_question_view_gets_the_short_backstop() {
        let mut o = Fake::default();
        present(
            &mut o,
            zoom(),
            &CallView::Prompt { always_held: false },
            None,
        );
        o.up = false;
        present(&mut o, zoom(), &CallView::Started { auto: true }, None);
        o.up = false;
        present(
            &mut o,
            zoom(),
            &CallView::Failed { reason: "x".into() },
            None,
        );
        assert_eq!(
            o.limits,
            vec![
                calls::CARD_BACKSTOP,
                calls::VIEW_BACKSTOP,
                calls::VIEW_BACKSTOP
            ]
        );
    }

    /// vc-zoom3b-L1: a waiting question lives as long as its call, not 30 s; later views age out.
    #[test]
    fn a_waiting_question_lasts_as_long_as_the_call() {
        let q = CallView::Prompt { always_held: false };
        assert!(
            !pending_dead(&q, calls::CARD_BACKSTOP * 10, true),
            "a long dictation"
        );
        assert!(pending_dead(&q, Duration::ZERO, false), "the call ended");
        let n = CallView::Started { auto: true };
        assert!(!pending_dead(&n, Duration::ZERO, false));
        assert!(pending_dead(&n, calls::CARD_BACKSTOP, true));
        let f = CallView::Failed { reason: "x".into() };
        assert!(!pending_dead(&f, calls::CARD_BACKSTOP * 10, false));
    }

    /// A watch that sees a Zoom call.
    fn in_a_call() -> Watch {
        let w = Watch::default();
        *lock(&w.seen) = Some(Seen {
            app: zoom(),
            pid: 4,
            rect: PLACE,
        });
        w
    }

    /// A dictation takes the overlay, as `OverlayState::note` does.
    fn dictate(o: &mut Fake) {
        o.busy = true;
        o.up = false;
    }

    fn ask(w: &Watch, o: &mut Fake) {
        let q = CallView::Prompt { always_held: false };
        show_on(w, o, zoom(), q, PLACE);
    }

    /// dictfe-zoom-card-lost-M2: the page draws the queued card again at Hide into the window the
    /// dictation hid, so the core opens it again.
    #[test]
    fn a_record_card_a_dictation_took_is_opened_again_when_it_ends() {
        let (w, mut o) = (in_a_call(), Fake::default());
        ask(&w, &mut o);
        dictate(&mut o);
        retry_on(&w, &mut o);
        retry_on(&w, &mut o);
        assert_eq!(o.events.len(), 1, "nothing is sent under the dictation");
        o.busy = false;
        retry_on(&w, &mut o);
        assert_eq!(o.windows.len(), 2, "the window is opened again");
        assert!(matches!(&o.events[1], OverlayEvent::CallPrompt { .. }));
        retry_on(&w, &mut o);
        assert_eq!(o.events.len(), 2, "once: the card is up again");
    }

    #[test]
    fn an_answered_card_is_not_opened_again() {
        let (w, mut o) = (in_a_call(), Fake::default());
        ask(&w, &mut o);
        w.question_over();
        o.up = false;
        retry_on(&w, &mut o);
        assert_eq!(o.events.len(), 1, "answered, then its window closed");
        // Answered while it waits under a dictation.
        ask(&w, &mut o);
        dictate(&mut o);
        retry_on(&w, &mut o);
        w.question_over();
        o.busy = false;
        retry_on(&w, &mut o);
        assert_eq!(o.events.len(), 2);
    }

    /// dictfe-zoom-autofail-silent-M1: an "Always" start that failed is an error in the tray, and its
    /// card is not lost behind a long dictation.
    #[test]
    fn a_failed_automatic_start_reaches_the_tray_and_outlasts_a_dictation() {
        let (w, mut o) = (in_a_call(), Fake::default());
        dictate(&mut o);
        let told = std::cell::RefCell::new(Vec::new());
        let failed = Err(anyhow::anyhow!("The microphone is off"));
        let r = finish_start(&w, &mut o, zoom(), true, PLACE, failed, |e| {
            told.borrow_mut().push(e);
        });
        assert!(r.is_err());
        match &told.borrow()[..] {
            [MeetingEvent::Error { message }] => assert_eq!(
                message,
                "The Zoom call isn't being recorded: The microphone is off"
            ),
            other => panic!("expected one tray error, got {} events", other.len()),
        }
        // A dictation longer than the card backstop.
        if let Some(p) = lock(&w.pending).as_mut() {
            p.3 -= calls::CARD_BACKSTOP * 2;
        }
        o.busy = false;
        retry_on(&w, &mut o);
        assert!(matches!(
            &o.events[..],
            [OverlayEvent::CallFailed { reason, .. }] if reason == "The microphone is off"
        ));
    }

    #[test]
    fn a_waiting_failure_is_not_replaced_by_a_later_question() {
        let (w, mut o) = (in_a_call(), Fake::default());
        dictate(&mut o);
        let failed = Err(anyhow::anyhow!("no"));
        let _ = finish_start(&w, &mut o, zoom(), true, PLACE, failed, |_| {});
        ask(&w, &mut o);
        o.busy = false;
        retry_on(&w, &mut o);
        assert!(matches!(&o.events[..], [OverlayEvent::CallFailed { .. }]));
    }

    #[test]
    fn a_failed_start_the_user_asked_for_is_only_on_the_card() {
        let (w, mut o) = (in_a_call(), Fake::default());
        let told = std::cell::Cell::new(0);
        let failed = Err(anyhow::anyhow!("no"));
        let _ = finish_start(&w, &mut o, zoom(), false, PLACE, failed, |_| {
            told.set(told.get() + 1);
        });
        assert_eq!(told.get(), 0);
        assert!(matches!(&o.events[0], OverlayEvent::CallFailed { .. }));
    }

    /// d304: until the user picks something else, a detected call only asks: with them at an
    /// unlocked PC, the most an automatic start could ever get, nothing records before the answer.
    #[test]
    fn d304_a_fresh_database_asks_and_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::meeting::store::MeetingDb::open(&dir.path().join("whisper.db")).unwrap();
        let detected = || {
            let (mut asked, mut started) = (Vec::new(), 0);
            on_detected(
                calls::mode(&db, "zoom").unwrap(),
                true,
                Some(Duration::from_secs(1)),
                |held| asked.push(held),
                || started += 1,
            );
            (asked, started)
        };
        assert_eq!(
            calls::mode(&db, "zoom").unwrap(),
            CallAppMode::Ask,
            "d304: the default is ask each time"
        );
        assert_eq!(
            detected(),
            (vec![false], 0),
            "d304: the card, and nothing records"
        );
        // Only the user's own Always starts by itself, so the count above can see a start.
        calls::set_mode(&db, "zoom", CallAppMode::Always).unwrap();
        assert_eq!(detected(), (vec![], 1), "d304: Always starts");
    }
}
