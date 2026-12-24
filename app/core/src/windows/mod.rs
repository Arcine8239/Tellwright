//! The app's windows, created on demand from their `tauri.conf.json` declarations (every one is
//! `"create": false`), never at startup (t6 D1-WINDOWS). The overlay never takes focus, stays on
//! top, and lets clicks through except over the buttons it reports in the raw `overlay-rects`
//! event; a ~30 Hz cursor poll turns its cursor events on only while the pointer is over one.

mod icon_drag;
pub mod overlay_gate;

use crate::ipc::dictation::Rect;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, WebviewWindow};

/// Every window the app shows. Later tasks add no variant (interface pack 2, docs/room/plans/t6.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Win {
    Main,
    Overlay,
    WorkPrompt,
    Notepad,
    Hud,
    AgentIcon,
}

/// Where a window goes: over a rectangle (the caret or element, physical pixels), or centred on
/// the monitor under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Over(Rect),
    Centered,
}

/// The window's label in `tauri.conf.json`. The work prompt is drawn by the overlay page.
pub fn label(w: Win) -> &'static str {
    match w {
        Win::Main => "main",
        Win::Overlay | Win::WorkPrompt => "overlay",
        Win::Notepad => "notepad",
        Win::Hud => "hud",
        Win::AgentIcon => "agent-icon",
    }
}

fn is_overlay(w: Win) -> bool {
    matches!(w, Win::Overlay | Win::WorkPrompt)
}

/// Converts a physical-pixel rect to logical pixels at `scale`: `(x, y, width, height)`.
pub fn to_logical(r: Rect, scale: f64) -> (f64, f64, f64, f64) {
    (
        f64::from(r.x) / scale,
        f64::from(r.y) / scale,
        f64::from(r.width) / scale,
        f64::from(r.height) / scale,
    )
}

/// Converts logical pixels at `scale` back to a physical rect (rounded to whole pixels).
pub fn to_physical(x: f64, y: f64, width: f64, height: f64, scale: f64) -> Rect {
    Rect {
        x: (x * scale).round() as i32,
        y: (y * scale).round() as i32,
        width: (width * scale).round() as i32,
        height: (height * scale).round() as i32,
    }
}

/// A window that lets clicks through except over the rects its page reports in a raw event
/// (physical pixels relative to its client area; an empty list means nothing is clickable).
struct ClickThrough {
    label: &'static str,
    event: &'static str,
    rects: Mutex<Rects>,
    polling: AtomicBool,
    listened: AtomicBool,
    /// Bumped whenever cursor events were set from outside the poll (show, set_focusable, wheel
    /// close), so the poll re-applies its state instead of trusting a stale cache (VA vf-105).
    epoch: std::sync::atomic::AtomicU64,
    /// Each poll thread's generation; an older thread exits when a newer one starts.
    poll_gen: std::sync::atomic::AtomicU64,
    /// The window the running poll reads (raw HWND), so a window rebuilt under the same label gets
    /// a fresh poll instead of the old one stuck on a dead handle (VA vf-124).
    poll_hwnd: std::sync::atomic::AtomicIsize,
}

impl ClickThrough {
    const fn new(label: &'static str, event: &'static str) -> Self {
        ClickThrough {
            label,
            event,
            rects: Mutex::new(Rects {
                list: Vec::new(),
                pinned: false,
            }),
            polling: AtomicBool::new(false),
            listened: AtomicBool::new(false),
            epoch: std::sync::atomic::AtomicU64::new(0),
            poll_gen: std::sync::atomic::AtomicU64::new(0),
            poll_hwnd: std::sync::atomic::AtomicIsize::new(0),
        }
    }

    fn rects(&self) -> std::sync::MutexGuard<'_, Rects> {
        self.rects.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn listen(&'static self, app: &AppHandle) {
        if self.listened.swap(true, Ordering::AcqRel) {
            return;
        }
        app.listen(self.event, move |event| {
            match serde_json::from_str::<RectsPayload>(event.payload()) {
                Ok(p) => {
                    self.page_report(p.rects);
                }
                Err(e) => log::warn!("{}: bad payload: {e}", self.event),
            }
        });
    }

    /// The page's own report: its rects replace the window's, unless a test pinned this window's
    /// own. The pin is read and the rects written under one lock, so a report can't land between
    /// a pin's check and its write (t6-vf-169). Returns whether they were taken.
    fn page_report(&self, rects: Vec<Rect>) -> bool {
        let mut held = self.rects();
        if held.pinned {
            return false;
        }
        held.list = rects;
        #[cfg(feature = "desktop-tests")]
        self.record(format_args!("page {:?}", held.list));
        true
    }

    /// Desktop suite only: with `WHISPER_TEST_RECTS_LOG` set in a test instance, each change to this
    /// window's rects is appended to that file, so a check can read what the core holds without a
    /// click.
    #[cfg(feature = "desktop-tests")]
    fn record(&self, what: std::fmt::Arguments) {
        use std::io::Write;
        let Ok(path) = std::env::var("WHISPER_TEST_RECTS_LOG") else {
            return;
        };
        if !crate::is_test_instance() {
            return;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{} {what}", self.label);
        }
    }

    /// A test's rects (`WHISPER_TEST_RECTS`, `WHISPER_TEST_AGENT_ICON_RECTS`), pinned for this
    /// window only, so its page's later reports, which arrive once it mounts, don't overwrite them
    /// (VA vf-126) while the other window's page still reports (t6-vf-168).
    #[cfg(any(test, feature = "desktop-tests"))]
    fn pin(&self, rects: Vec<Rect>) {
        {
            let mut held = self.rects();
            held.pinned = true;
            held.list = rects;
        }
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// The rects in force now.
    #[cfg(test)]
    fn clickable(&self) -> Vec<Rect> {
        self.rects().list.clone()
    }
}

/// A window's clickable rects, and whether a test pinned them: one lock for both (t6-vf-169).
struct Rects {
    list: Vec<Rect>,
    /// Only the desktop suite's hook and unit tests set it.
    pinned: bool,
}

/// The overlay (t6 D1-OVERLAY contract) and the agent icon (t8), each with its own rects event.
static OVERLAY_CT: ClickThrough = ClickThrough::new("overlay", "overlay-rects");
static AGENT_ICON_CT: ClickThrough = ClickThrough::new("agent-icon", "agent-icon-rects");

/// The overlay starts each show with nothing clickable (its page re-reports its buttons for the
/// new content). The agent icon keeps its last rects across hide and show, since its page reports
/// only on layout changes (t8-vf-80, lead's preference).
fn clears_rects_on_show(w: Win) -> bool {
    is_overlay(w)
}

fn click_through(w: Win) -> Option<&'static ClickThrough> {
    match w {
        Win::Overlay | Win::WorkPrompt => Some(&OVERLAY_CT),
        Win::AgentIcon => Some(&AGENT_ICON_CT),
        _ => None,
    }
}

#[derive(Deserialize)]
struct RectsPayload {
    rects: Vec<Rect>,
}

/// The window, built from its config the first time it's needed (its WebView2 data under
/// `data_dir()/webview`).
pub fn ensure(app: &AppHandle, w: Win) -> anyhow::Result<WebviewWindow> {
    let label = label(w);
    if let Some(win) = app.get_webview_window(label) {
        return Ok(win);
    }
    let config = crate::window_config(app, label);
    let mut builder = tauri::WebviewWindowBuilder::from_config(app, &config)?
        .on_new_window(|url, _| new_window_policy(url));
    if let Some(data) = crate::portable::data_dir() {
        builder = builder.data_directory(data.join("webview"));
    }
    if is_overlay(w) {
        // A new page: its events wait until it listens (t6-21). A reload of its page (a crash,
        // dev HMR) starts loading again, and the events wait again.
        overlay_gate::page_loading(app);
        builder = builder.on_page_load(|win, load| {
            if load.event() == tauri::webview::PageLoadEvent::Started {
                overlay_gate::page_loading(win.app_handle());
            }
        });
    }
    if w == Win::AgentIcon {
        // The icon's look is set here, not in tauri.conf.json (lead's ruling): a borderless,
        // see-through, always-on-top window sized for the quick select, that never takes focus.
        builder = builder
            .inner_size(crate::agent::icon::REST.0, crate::agent::icon::REST.1)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focusable(false)
            .focused(false);
    }
    let win = builder.build()?;
    if w == Win::AgentIcon {
        forget_icon_focus();
        // A scale change leaves the icon sized and placed for the old scale. Off the event loop,
        // once Windows has applied it, the icon follows its corner at once (vc-hunt-M12); the
        // display watch in agent::icon catches the changes no window event reports (vc-win-M1).
        // The overlay needs none: each show re-reads the work area.
        let handle = app.clone();
        win.on_window_event(move |e| {
            if !matches!(e, tauri::WindowEvent::ScaleFactorChanged { .. }) {
                return;
            }
            let app = handle.clone();
            std::thread::spawn(move || crate::agent::icon::follow_display(&app));
        });
    }
    if let Some(ct) = click_through(w) {
        win.set_ignore_cursor_events(true)?;
        ct.listen(app);
    }
    if w == Win::AgentIcon && !WHEEL_LISTENED.swap(true, Ordering::AcqRel) {
        let handle = app.clone();
        app.listen(
            "agent-icon-wheel",
            move |event| match serde_json::from_str::<WheelPayload>(event.payload()) {
                Ok(p) => agent_wheel(&handle, p.open),
                Err(e) => log::warn!("agent-icon-wheel: bad payload: {e}"),
            },
        );
    }
    if w == Win::AgentIcon && !ICON_PAGE_LISTENED.swap(true, Ordering::AcqRel) {
        // The character: dragged by its page, and asking which corner of the window it is in.
        let handle = app.clone();
        app.listen("agent-icon-drag", move |_| icon_drag::start(&handle));
        let handle = app.clone();
        app.listen("agent-icon-ready", move |_| {
            icon_anchor(&handle, crate::agent::icon::anchor(), false)
        });
    }
    Ok(win)
}

#[derive(Clone, serde::Serialize)]
struct AnchorPayload {
    right: bool,
    bottom: bool,
    dropped: bool,
    still: bool,
}

/// What the page was last told about a full-screen app in front.
static TOLD_STILL: AtomicBool = AtomicBool::new(false);

/// A full-screen app (a game, a film, a presentation) is in front.
#[cfg(windows)]
fn fullscreen_in_front() -> bool {
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    // SAFETY: reads the shell's state only.
    matches!(unsafe { SHQueryUserNotificationState() }, Ok(s)
        if s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE)
}

#[cfg(not(windows))]
fn fullscreen_in_front() -> bool {
    false
}

/// A full-screen app came or went since the page was last told.
pub(crate) fn icon_stillness_changed() -> bool {
    fullscreen_in_front() != TOLD_STILL.load(Ordering::Acquire)
}

/// The voice agent's mic level for the icon's page, which moves its mouth with it; None when it
/// stops listening.
pub(crate) fn icon_mic(app: &AppHandle, level: Option<f32>) {
    let to = label(Win::AgentIcon);
    if let Err(e) = tauri::Emitter::emit_to(app, to, "agent-mic", level) {
        log::warn!("agent icon: telling its page the mic level: {e}");
    }
}

/// Tells the icon's page which corner of its window holds the character, and whether to hold still
/// (no animation over a full-screen app, such as a game).
pub(crate) fn icon_anchor(app: &AppHandle, at: crate::agent::icon::Anchor, dropped: bool) {
    let payload = AnchorPayload {
        right: at.right,
        bottom: at.bottom,
        dropped,
        still: fullscreen_in_front(),
    };
    TOLD_STILL.store(payload.still, Ordering::Release);
    let to = label(Win::AgentIcon);
    if let Err(e) = tauri::Emitter::emit_to(app, to, "agent-icon-anchor", payload) {
        log::warn!("agent icon: telling its page its corner: {e}");
    }
}

static ICON_PAGE_LISTENED: AtomicBool = AtomicBool::new(false);

/// Page content (agent and web content included) never opens a window: `window.open` and
/// `target=_blank` are refused. External links go through the opener plugin only.
pub(crate) fn new_window_policy<R: tauri::Runtime>(
    url: tauri::Url,
) -> tauri::webview::NewWindowResponse<R> {
    log::warn!("refused a new window for {url}");
    tauri::webview::NewWindowResponse::Deny
}

static WHEEL_LISTENED: AtomicBool = AtomicBool::new(false);
/// The window that had focus before the agent wheel opened, as a raw HWND (0: none).
static BEFORE_WHEEL: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// The agent wheel is open: its keys work, so the icon stays focusable wherever the pointer is.
static WHEEL_OPEN: AtomicBool = AtomicBool::new(false);
/// What the icon window was last told: whether it can take keyboard focus.
static ICON_FOCUSABLE: AtomicBool = AtomicBool::new(false);

/// Whether the agent icon can take keyboard focus. While the pointer is on it (or a button that
/// went down there is still held) a click activates it as it does any window; while the wheel is
/// open its keys work; otherwise never. Changing this moves no focus, so hovering takes none.
fn icon_focusable(over: bool, was: bool, button_down: bool, wheel_open: bool) -> bool {
    over || wheel_open || (was && button_down)
}

/// One look by the icon's cursor poll: tells the window when the answer changes, remembers the
/// user's app while a click could take focus from it, and on the way out gives focus back if a
/// click without a wheel (a drag) left it on the icon.
fn icon_hover(app: &AppHandle, icon: isize, over: bool) {
    let was = ICON_FOCUSABLE.load(Ordering::Acquire);
    let wheel = WHEEL_OPEN.load(Ordering::Acquire);
    let can = icon_focusable(over, was, icon_drag::primary_button_down(), wheel);
    if can {
        let fg = foreground();
        if fg != icon && fg != 0 {
            BEFORE_WHEEL.store(fg, Ordering::Release);
        }
    }
    if can == was {
        return;
    }
    ICON_FOCUSABLE.store(can, Ordering::Release);
    set_focusable(app, Win::AgentIcon, can);
    if !can {
        give_back_focus(icon);
    }
}

/// Focus returns to the app the user was in, if the icon has it.
fn give_back_focus(icon: isize) {
    let before = BEFORE_WHEEL.swap(0, Ordering::AcqRel);
    if should_restore_focus(foreground(), icon) {
        restore_focus(before);
    }
}

/// The icon is gone or new: it starts over as unfocusable.
fn forget_icon_focus() {
    BEFORE_WHEEL.store(0, Ordering::Release);
    WHEEL_OPEN.store(false, Ordering::Release);
    ICON_FOCUSABLE.store(false, Ordering::Release);
}

#[derive(Deserialize)]
struct WheelPayload {
    open: bool,
}

/// The agent wheel opened or closed (raw `agent-icon-wheel {open}`, t8-vf-83). Open: the icon
/// takes focus, so the wheel's keys work. Close: focus goes back to the app the user was in, and
/// the cursor poll decides whether the icon can still take it (`icon_focusable`).
pub fn agent_wheel(app: &AppHandle, open: bool) {
    let Some(win) = app.get_webview_window(label(Win::AgentIcon)) else {
        return;
    };
    let icon = win.hwnd().map(|h| h.0 as isize).unwrap_or(0);
    // Big only while the quick select is open. The character doesn't move on the screen.
    let now = win
        .outer_position()
        .and_then(|p| Ok((p, win.outer_size()?, win.scale_factor()?)));
    let grown = match now {
        Ok((p, s, scale)) => {
            let at = Rect {
                x: p.x,
                y: p.y,
                width: s.width as i32,
                height: s.height as i32,
            };
            crate::agent::icon::opened(app, open, at, scale)
        }
        Err(e) => {
            log::warn!("agent wheel: reading the window: {e}");
            None
        }
    };
    if let Some(r) = grown {
        let size = tauri::PhysicalSize::new(r.width.max(1) as u32, r.height.max(1) as u32);
        let moved = win
            .set_position(tauri::PhysicalPosition::new(r.x, r.y))
            .and_then(|()| win.set_size(size));
        if let Err(e) = moved {
            log::warn!("agent wheel: size: {e}");
        }
    }
    if open {
        // Remember the user's app, never the icon itself (VA vf-104). A second open while the
        // icon has focus finds the icon in front and keeps the first app (vf-109); a plain store,
        // so a lost close never pins an old app or a reused handle for good (vf-125).
        let fg = foreground();
        if fg != icon && fg != 0 {
            BEFORE_WHEEL.store(fg, Ordering::Release);
        }
        WHEEL_OPEN.store(true, Ordering::Release);
        ICON_FOCUSABLE.store(true, Ordering::Release);
        set_focusable(app, Win::AgentIcon, true);
        focus_clicked(app, &win);
    } else {
        WHEEL_OPEN.store(false, Ordering::Release);
        let _ = win.set_ignore_cursor_events(true); // the rect poll turns it back on over the icon
        AGENT_ICON_CT.epoch.fetch_add(1, Ordering::AcqRel);
        give_back_focus(icon);
    }
}

/// Focus goes back to the earlier app only while the icon still has it: if the user already clicked
/// into another window, that choice stands (t8-vf-104b).
fn should_restore_focus(foreground: isize, icon: isize) -> bool {
    icon != 0 && foreground == icon
}

#[cfg(windows)]
fn foreground() -> isize {
    // SAFETY: no arguments.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

#[cfg(windows)]
fn restore_focus(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut _);
    // SAFETY: a window handle from the OS, checked before use.
    unsafe {
        if IsWindow(Some(h)).as_bool() {
            let _ = SetForegroundWindow(h);
        }
    }
}

#[cfg(not(windows))]
fn foreground() -> isize {
    0
}

#[cfg(not(windows))]
fn restore_focus(_hwnd: isize) {}

/// Shows the window at the placement without taking focus from the app underneath (the overlay is
/// non-focusable). A second `show` while the window lives reuses it.
///
/// Ordering (t6-vf-110): for the overlay, the clickable rects are cleared here, before the window
/// shows, and its page re-reports its buttons when the `Show` event reaches it. So the session emits
/// `Show` only after this returns (`Env::show`'s note; `flow_fake.rs` every_show_event_goes_out_after_its_windows_show):
/// a report that arrived before the clear would be wiped and the overlay would be click-through.
/// The agent icon keeps its rects across a show (`clears_rects_on_show`).
pub fn show(app: &AppHandle, w: Win, at: Placement) -> anyhow::Result<()> {
    let win = ensure(app, w)?;
    if is_overlay(w) {
        // The overlay covers the work area of the target's monitor (or the pointer's, centred):
        // its 560 px stack sits above or below the box and draws the highlight at `Show.rect`
        // itself. Clicks still pass through outside the reported buttons.
        let area = work_area(app, at).ok_or_else(|| anyhow::anyhow!("no monitor to show on"))?;
        win.set_position(tauri::PhysicalPosition::new(area.x, area.y))?;
        win.set_size(tauri::PhysicalSize::new(
            area.width.max(1) as u32,
            area.height.max(1) as u32,
        ))?;
    } else {
        match at {
            Placement::Over(r) => {
                win.set_position(tauri::PhysicalPosition::new(r.x, r.y))?;
                win.set_size(tauri::PhysicalSize::new(
                    r.width.max(1) as u32,
                    r.height.max(1) as u32,
                ))?;
            }
            Placement::Centered => centre_under_cursor(app, &win)?,
        }
    }
    if is_overlay(w) {
        HIDE_GEN.fetch_add(1, Ordering::AcqRel); // cancels a pending delayed hide
    }
    if let Some(ct) = click_through(w) {
        if clears_rects_on_show(w) {
            ct.rects().list.clear();
            #[cfg(feature = "desktop-tests")]
            ct.record(format_args!("cleared"));
        }
        win.set_ignore_cursor_events(true)?;
        start_cursor_poll(app.clone(), ct);
    }
    win.show()?;
    Ok(())
}

/// Hides the window; it stays alive (so the next show is instant) until work mode turns off. The
/// overlay first gets the raw `overlay-exit` event and hides `OVERLAY_EXIT` later, so its page can
/// play its exit; a `show` in between cancels the hide.
pub fn hide(app: &AppHandle, w: Win) {
    let Some(win) = app.get_webview_window(label(w)) else {
        return;
    };
    if !is_overlay(w) {
        if let Some(ct) = click_through(w) {
            ct.polling.store(false, Ordering::Release);
        }
        if w == Win::AgentIcon {
            // The wheel can't still be open on a hidden icon (VA vf-125).
            if ICON_FOCUSABLE.load(Ordering::Acquire) {
                set_focusable(app, w, false);
            }
            forget_icon_focus();
        }
        if let Err(e) = win.hide() {
            log::warn!("hiding {}: {e}", label(w));
        }
        return;
    }
    let gen = HIDE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    if let Err(e) = tauri::Emitter::emit_to(app, label(w), "overlay-exit", ()) {
        log::warn!("overlay-exit not sent: {e}");
    }
    std::thread::spawn(move || {
        std::thread::sleep(OVERLAY_EXIT);
        if HIDE_GEN.load(Ordering::Acquire) == gen {
            OVERLAY_CT.polling.store(false, Ordering::Release);
            if let Err(e) = win.hide() {
                log::warn!("hiding the overlay: {e}");
            }
        }
    });
}

/// How long the overlay's exit animation gets before the window hides.
/// 440 ms: the page's drop after a confirmed insert is 420 ms. The hidden stack reports no clickable
/// rects, so the wait never takes a click.
pub const OVERLAY_EXIT: Duration = Duration::from_millis(440);

/// Bumped by every overlay show and hide, so a delayed hide only runs if nothing came after it.
static HIDE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The work area (screen minus taskbar) of the monitor holding the target rect's centre, or the
/// pointer's monitor when centred; the primary monitor if neither is found.
fn work_area(app: &AppHandle, at: Placement) -> Option<Rect> {
    let point = match at {
        Placement::Over(r) => Some((
            f64::from(r.x) + f64::from(r.width) / 2.0,
            f64::from(r.y) + f64::from(r.height) / 2.0,
        )),
        Placement::Centered => app.cursor_position().ok().map(|p| (p.x, p.y)),
    };
    let m = point
        .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let a = m.work_area();
    Some(Rect {
        x: a.position.x,
        y: a.position.y,
        width: a.size.width as i32,
        height: a.size.height as i32,
    })
}

/// Lets the window take keyboard focus (on) or never (off). On is the fallback when keys can't be
/// caught by the Enter hook: an elevated target, or a hook Windows removed. It changes keys only:
/// clicks still pass through everywhere but the reported rects, which the cursor poll keeps
/// deciding (VA vf-128).
pub fn set_focusable(app: &AppHandle, w: Win, on: bool) {
    if let Some(win) = app.get_webview_window(label(w)) {
        if let Err(e) = win.set_focusable(on) {
            log::warn!("set_focusable({}, {on}): {e}", label(w));
        }
        if let Some(ct) = click_through(w) {
            ct.epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Centres the window on the monitor under the pointer (else the primary monitor).
fn centre_under_cursor(app: &AppHandle, win: &WebviewWindow) -> anyhow::Result<()> {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(m) = monitor else {
        win.center()?;
        return Ok(());
    };
    let size = win.outer_size()?;
    let (mp, ms) = (m.position(), m.size());
    let x = mp.x + (ms.width as i32 - size.width as i32) / 2;
    let y = mp.y + (ms.height as i32 - size.height as i32) / 2;
    win.set_position(tauri::PhysicalPosition::new(x, y))?;
    Ok(())
}

/// Whether a point (physical, relative to the overlay's client area) is over a clickable rect.
pub(crate) fn over_button(rects: &[Rect], x: i32, y: i32) -> bool {
    rects
        .iter()
        .any(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height)
}

/// While the window is shown, ~30 times a second: cursor events on only over a reported rect.
fn start_cursor_poll(app: AppHandle, ct: &'static ClickThrough) {
    ct.epoch.fetch_add(1, Ordering::AcqRel);
    let Some(win) = app.get_webview_window(ct.label) else {
        return;
    };
    let hwnd = win.hwnd().map(|h| h.0 as isize).unwrap_or(0);
    // A poll already reading this same window carries on; a window rebuilt under the label (a new
    // handle) gets a new poll (VA vf-124).
    if ct.polling.swap(true, Ordering::AcqRel) && ct.poll_hwnd.load(Ordering::Acquire) == hwnd {
        return;
    }
    ct.poll_hwnd.store(hwnd, Ordering::Release);
    // A newer poll replaces any older one still finishing its sleep (VA vf-105).
    let gen = ct.poll_gen.fetch_add(1, Ordering::AcqRel) + 1;
    let spawned = std::thread::Builder::new()
        .name(format!("{}-cursor", ct.label))
        .spawn(move || {
            let mut clickable = false;
            let mut seen_epoch = u64::MAX;
            while ct.polling.load(Ordering::Acquire) && ct.poll_gen.load(Ordering::Acquire) == gen {
                std::thread::sleep(Duration::from_millis(33));
                // Hidden during the sleep: nothing more is decided for it.
                if !ct.polling.load(Ordering::Acquire) {
                    break;
                }
                // The window was destroyed (maybe rebuilt under the same label): stop, so the
                // next show starts a poll on the new window (VA vf-124).
                if !is_window(hwnd) {
                    break;
                }
                // Cursor and window position straight from Win32, not through Tauri's main
                // thread, ~30 times a second (VA vf-111).
                let Some((x, y)) = cursor_in_client(hwnd) else {
                    if app.get_webview_window(ct.label).is_none() {
                        break;
                    }
                    continue;
                };
                let now = over_button(&ct.rects().list, x, y);
                if ct.label == label(Win::AgentIcon) {
                    icon_hover(&app, hwnd, now);
                }
                let epoch = ct.epoch.load(Ordering::Acquire);
                if (now != clickable || epoch != seen_epoch)
                    && win.set_ignore_cursor_events(!now).is_ok()
                {
                    clickable = now;
                    seen_epoch = epoch;
                }
            }
            if ct.poll_gen.load(Ordering::Acquire) == gen {
                ct.polling.store(false, Ordering::Release);
            }
        });
    if spawned.is_err() {
        ct.polling.store(false, Ordering::Release);
    }
}

/// Whether the handle still names a live window.
#[cfg(windows)]
fn is_window(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    // SAFETY: IsWindow accepts any handle value.
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut _))) }.as_bool()
}

#[cfg(not(windows))]
fn is_window(hwnd: isize) -> bool {
    hwnd != 0
}

/// The cursor's position relative to the window's client area, in physical pixels.
#[cfg(windows)]
fn cursor_in_client(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    if hwnd == 0 {
        return None;
    }
    let mut p = POINT::default();
    // SAFETY: plain reads into a local POINT.
    unsafe {
        GetCursorPos(&mut p).ok()?;
        ScreenToClient(HWND(hwnd as *mut _), &mut p).ok().ok()?;
    }
    Some((p.x, p.y))
}

#[cfg(not(windows))]
fn cursor_in_client(_hwnd: isize) -> Option<(i32, i32)> {
    None
}

/// Desktop-suite hook (built only with `desktop-tests`): `WHISPER_TEST_SHOW_OVERLAY` set to
/// `x,y,width,height` (physical) or `centered` shows the overlay at startup, `WHISPER_TEST_SHOW_TIMES`
/// times (default 1), so `tests/windows_desktop.rs` can inspect the real window. Then
/// `WHISPER_TEST_THEN` = `hide` hides it, or `focusable` makes it focusable.
#[cfg(feature = "desktop-tests")]
pub(crate) fn desktop_test_hook(app: &AppHandle) {
    // `WHISPER_TEST_SHOW_AGENT_ICON` = `x,y,width,height` shows the agent icon there instead.
    if let Ok(spec) = std::env::var("WHISPER_TEST_SHOW_AGENT_ICON") {
        let n: Vec<i32> = spec
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if let [x, y, width, height] = n[..] {
            let app = app.clone();
            std::thread::spawn(move || {
                let at = Placement::Over(Rect {
                    x,
                    y,
                    width,
                    height,
                });
                if let Err(e) = show(&app, Win::AgentIcon, at) {
                    log::error!("test agent icon: {e:#}");
                }
                // The hook's rect says where, not how big: the window takes the size work mode
                // gives it (agent::icon), which a test then reads.
                if let Some(win) = app.get_webview_window(label(Win::AgentIcon)) {
                    let (w, h) = crate::agent::icon::REST;
                    if let Err(e) = win.set_size(tauri::LogicalSize::new(w, h)) {
                        log::error!("test agent icon size: {e}");
                    }
                }
                // `WHISPER_TEST_AGENT_ICON_RECTS` = `none` or `[screen:]x,y,width,height`: pinned,
                // so the page's own button report never makes the icon clickable under a pointer
                // that happens to rest there (t6-vf-144).
                if let Ok(r) = std::env::var("WHISPER_TEST_AGENT_ICON_RECTS") {
                    // `show` only queues the move to the main thread: wait until the icon is at
                    // its place (2 s backstop), so a `screen:` rect is turned into client pixels
                    // there, not where the icon was before (t6-vf-169).
                    if let Some(win) = app.get_webview_window(label(Win::AgentIcon)) {
                        let placed = tauri::PhysicalPosition::new(x, y);
                        let since = std::time::Instant::now();
                        while win.outer_position().ok() != Some(placed)
                            && since.elapsed() < Duration::from_secs(2)
                        {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                    pin_test_rects(&app, &AGENT_ICON_CT, &r);
                }
                // `WHISPER_TEST_AGENT_QUICK=cycle`: tell the page the agent is idle (a test copy has
                // work mode off, so its page would draw nothing), open its quick select by a click
                // inside the page, close it the same way, then stall the main thread for 2 s.
                if std::env::var("WHISPER_TEST_AGENT_QUICK").as_deref() == Ok("cycle") {
                    std::thread::sleep(Duration::from_secs(5));
                    let idle = serde_json::json!({
                        "type": "State", "state": "idle", "badge": 0, "detail": null
                    });
                    if let Err(e) =
                        tauri::Emitter::emit_to(&app, label(Win::AgentIcon), "agent", idle)
                    {
                        log::error!("test agent quick: {e}");
                    }
                    std::thread::sleep(Duration::from_secs(15));
                    if let Some(win) = app.get_webview_window(label(Win::AgentIcon)) {
                        let click = "document.querySelector('button.agent-icon')?.click()";
                        let _ = win.eval(click);
                        std::thread::sleep(Duration::from_secs(5));
                        let _ = win.eval(click);
                    }
                    std::thread::sleep(Duration::from_secs(3));
                    let _ = app.run_on_main_thread(|| std::thread::sleep(Duration::from_secs(2)));
                }
                // `WHISPER_TEST_AGENT_WHEEL=cycle`: open the wheel, then close it 3 s later.
                if std::env::var("WHISPER_TEST_AGENT_WHEEL").as_deref() == Ok("cycle") {
                    std::thread::sleep(Duration::from_millis(1500));
                    agent_wheel(&app, true);
                    std::thread::sleep(Duration::from_secs(3));
                    agent_wheel(&app, false);
                }
            });
        }
        return;
    }
    let Ok(spec) = std::env::var("WHISPER_TEST_SHOW_OVERLAY") else {
        return;
    };
    let at = if spec == "centered" {
        Placement::Centered
    } else {
        let n: Vec<i32> = spec
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let [x, y, width, height] = n[..] else {
            log::error!("WHISPER_TEST_SHOW_OVERLAY: want x,y,width,height, got {spec:?}");
            return;
        };
        Placement::Over(Rect {
            x,
            y,
            width,
            height,
        })
    };
    let times: u32 = std::env::var("WHISPER_TEST_SHOW_TIMES")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(1);
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..times {
            if let Err(e) = show(&app, Win::Overlay, at) {
                log::error!("test overlay: {e:#}");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        // `WHISPER_TEST_OVERLAY_CONTENT=1`: the page gets what a session sends first (Show over
        // the rect, then its mode), through the same gate, so it draws its card and a pixel sample
        // has something to see (t6-vf-108).
        if std::env::var("WHISPER_TEST_OVERLAY_CONTENT").as_deref() == Ok("1") {
            use crate::ipc::dictation::{OverlayEvent, Placement as Highlight};
            let (placement, rect) = match at {
                Placement::Over(r) => (Highlight::Over, Some(r)),
                Placement::Centered => (Highlight::Centered, None),
            };
            overlay_gate::emit(&app, OverlayEvent::Show { placement, rect });
            overlay_gate::emit(
                &app,
                OverlayEvent::Mode {
                    label: "Test".into(),
                },
            );
        }
        // `WHISPER_TEST_RECTS` = `[screen:]x,y,width,height`: the rect the overlay page would
        // report, pinned so the page's own report on mount can't overwrite it (VA vf-126).
        if let Ok(r) = std::env::var("WHISPER_TEST_RECTS") {
            pin_test_rects(&app, &OVERLAY_CT, &r);
        }
        match std::env::var("WHISPER_TEST_THEN").as_deref() {
            Ok("hide") => hide(&app, Win::Overlay),
            Ok("focusable") => set_focusable(&app, Win::Overlay, true),
            _ => {}
        }
    });
}

/// Pins a test's rects for a window (desktop suite only): `none` pins none; `x,y,width,height` is
/// in the window's client pixels; `screen:x,y,width,height` is in screen pixels, turned into the
/// window's client pixels here, so a test can put a rect under the pointer wherever the window is
/// placed and whatever its scale (t6-vf-144).
#[cfg(feature = "desktop-tests")]
fn pin_test_rects(app: &AppHandle, ct: &'static ClickThrough, spec: &str) {
    let spec = spec.trim();
    let rects = if spec == "none" {
        Vec::new()
    } else {
        let (screen, nums) = match spec.strip_prefix("screen:") {
            Some(rest) => (true, rest),
            None => (false, spec),
        };
        let n: Vec<i32> = nums
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let [mut x, mut y, width, height] = n[..] else {
            return log::error!("test rects: want [screen:]x,y,width,height or none, got {spec:?}");
        };
        if screen {
            let hwnd = app
                .get_webview_window(ct.label)
                .and_then(|w| w.hwnd().ok())
                .map(|h| h.0 as isize)
                .unwrap_or(0);
            match screen_to_client(hwnd, x, y) {
                Some((cx, cy)) => (x, y) = (cx, cy),
                None => return log::error!("test rects: no {} window to place them in", ct.label),
            }
        }
        vec![Rect {
            x,
            y,
            width,
            height,
        }]
    };
    ct.pin(rects);
}

/// A screen point in the window's client pixels.
#[cfg(all(windows, feature = "desktop-tests"))]
fn screen_to_client(hwnd: isize, x: i32, y: i32) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    if hwnd == 0 {
        return None;
    }
    let mut p = POINT { x, y };
    // SAFETY: converts a local POINT for a window handle the app owns.
    unsafe { ScreenToClient(HWND(hwnd as *mut _), &mut p) }
        .ok()
        .ok()?;
    Some((p.x, p.y))
}

#[cfg(all(not(windows), feature = "desktop-tests"))]
fn screen_to_client(_hwnd: isize, _x: i32, _y: i32) -> Option<(i32, i32)> {
    None
}

/// Brings one of the app's own windows forward without sending a key: the window library's focus
/// call taps left Alt when Windows refuses, and that tap lands in the app the person is working in.
/// Refused, the window stays shown and its taskbar button flashes. On the main thread, so it
/// follows the show queued before it.
pub fn bring_forward(app: &AppHandle, win: &tauri::WebviewWindow) {
    let w = win.clone();
    let queued = app.run_on_main_thread(move || {
        #[cfg(not(windows))]
        if let Err(e) = w.set_focus() {
            log::warn!("{}: focus: {e}", w.label());
        }
        #[cfg(windows)]
        if !w
            .hwnd()
            .is_ok_and(|h| crate::input::focus::set_foreground_only(h.0 as isize))
        {
            log::info!("{}: Windows kept another window in front", w.label());
            let flash = tauri::UserAttentionType::Informational;
            if let Err(e) = w.request_user_attention(Some(flash)) {
                log::warn!("{}: flash: {e}", w.label());
            }
        }
    });
    if let Err(e) = queued {
        log::warn!("bring forward: {e}");
    }
}

/// Gives the window the user just clicked the keyboard, with no key sent (`bring_forward`'s reason).
fn focus_clicked(app: &AppHandle, win: &tauri::WebviewWindow) {
    let w = win.clone();
    let queued = app.run_on_main_thread(move || {
        #[cfg(not(windows))]
        if let Err(e) = w.set_focus() {
            log::warn!("{}: focus: {e}", w.label());
        }
        #[cfg(windows)]
        if !w
            .hwnd()
            .is_ok_and(|h| crate::input::focus::set_foreground_only(h.0 as isize))
        {
            log::warn!(
                "{}: Windows refused the keyboard after the click",
                w.label()
            );
        }
    });
    if let Err(e) = queued {
        log::warn!("focus after a click: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::dictation::OverlayEvent;

    #[test]
    fn overlay_event_serialises() {
        let e = OverlayEvent::Live {
            done: "a".into(),
            partial: "b".into(),
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"Live","done":"a","partial":"b"}"#
        );
    }

    #[test]
    fn physical_to_logical_conversion() {
        let r = Rect {
            x: 150,
            y: 300,
            width: 600,
            height: 90,
        };
        let (x, y, w, h) = to_logical(r, 1.5);
        assert_eq!((x, y, w, h), (100.0, 200.0, 400.0, 60.0));
        assert_eq!(to_physical(x, y, w, h, 1.5), r);
    }

    #[test]
    fn clicks_land_only_on_reported_buttons() {
        let rects = [Rect {
            x: 10,
            y: 10,
            width: 20,
            height: 10,
        }];
        assert!(over_button(&rects, 10, 10));
        assert!(over_button(&rects, 29, 19));
        assert!(!over_button(&rects, 30, 15), "right edge is outside");
        assert!(!over_button(&rects, 5, 5));
        assert!(!over_button(&[], 15, 15), "no rects: nothing clickable");
    }

    #[test]
    fn overlay_and_agent_icon_click_through_their_own_rects() {
        assert_eq!(click_through(Win::Overlay).unwrap().event, "overlay-rects");
        assert_eq!(click_through(Win::WorkPrompt).unwrap().label, "overlay");
        let icon = click_through(Win::AgentIcon).unwrap();
        assert_eq!((icon.label, icon.event), ("agent-icon", "agent-icon-rects"));
        assert!(click_through(Win::Hud).is_none() && click_through(Win::Main).is_none());
    }

    /// t6-vf-168: a test's pin holds for its own window only. Pinning the agent icon's rects (even
    /// pinning none) must leave the overlay taking its page's reports, and the other way round.
    #[test]
    fn a_pin_holds_only_for_its_own_window() {
        let r = Rect {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        };
        let icon = ClickThrough::new("agent-icon", "agent-icon-rects");
        let overlay = ClickThrough::new("overlay", "overlay-rects");
        icon.pin(Vec::new());
        assert!(
            overlay.page_report(vec![r]),
            "the agent icon's pin blocked the overlay's page"
        );
        assert_eq!(overlay.clickable(), vec![r]);
        assert!(
            !icon.page_report(vec![r]),
            "the pinned icon took its page's report"
        );
        assert!(icon.clickable().is_empty());

        let icon = ClickThrough::new("agent-icon", "agent-icon-rects");
        let overlay = ClickThrough::new("overlay", "overlay-rects");
        overlay.pin(vec![r]);
        assert!(
            icon.page_report(vec![r]),
            "the overlay's pin blocked the agent icon's page"
        );
        assert!(!overlay.page_report(Vec::new()));
        assert_eq!(overlay.clickable(), vec![r], "a page report undid the pin");
    }

    #[test]
    fn page_content_opens_no_window() {
        let url: tauri::Url = "https://example.com/".parse().unwrap();
        assert!(matches!(
            new_window_policy::<tauri::Wry>(url),
            tauri::webview::NewWindowResponse::Deny
        ));
    }

    /// The content security policy: no frames, plugins or remote images (d237: the core fetches a
    /// remote picture after the user's click and hands the webview a data: URL); scripts only from
    /// the app itself (decision #16, Verification B's block-library review).
    #[test]
    fn csp_locks_down_remote_content() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        for key in ["csp", "devCsp"] {
            let csp = &conf["app"]["security"][key];
            assert_eq!(csp["frame-src"], "'none'", "{key}");
            assert_eq!(csp["object-src"], "'none'", "{key}");
            assert_eq!(
                csp["img-src"], "'self' data: asset: http://asset.localhost",
                "{key}"
            );
        }
        assert_eq!(conf["app"]["security"]["csp"]["script-src"], "'self'");
    }

    /// t9-blocks-vb-g3: nothing in the app loads files over asset: (History playback, its last user,
    /// went in t6 D1-FLOW; block images are data: URLs), so its scope allows no path at all, and a
    /// webview script can't read the user's files through it.
    #[test]
    fn the_asset_protocol_reads_no_files() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let scope = &conf["app"]["security"]["assetProtocol"]["scope"];
        assert_eq!(scope["allow"], serde_json::json!([]), "{scope}");
    }

    /// Drag and drop stays Tauri's (the default): on Windows `false` hands drops to WebView2's own
    /// handling, which navigates the window to a dropped file or URL, and breaks the main window's
    /// FileDropOverlay (lead decision, Verification B's block-library review).
    #[test]
    fn drag_drop_stays_with_tauri() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        for w in conf["app"]["windows"].as_array().unwrap() {
            let dd = &w["dragDropEnabled"];
            assert!(
                dd.is_null() || *dd == serde_json::json!(true),
                "{} sets dragDropEnabled to {dd}",
                w["label"]
            );
        }
    }

    #[test]
    fn wheel_close_restores_focus_only_from_the_icon() {
        assert!(
            should_restore_focus(42, 42),
            "the icon still has focus: give it back"
        );
        assert!(
            !should_restore_focus(7, 42),
            "the user clicked elsewhere: leave it"
        );
        assert!(!should_restore_focus(0, 0), "no icon window");
    }

    #[test]
    fn the_icon_can_take_focus_only_under_the_pointer_or_with_the_wheel_open() {
        assert!(icon_focusable(true, false, false, false), "pointer on it");
        assert!(icon_focusable(false, false, false, true), "wheel open");
        assert!(
            icon_focusable(false, true, true, false),
            "a press that slid off"
        );
        assert!(!icon_focusable(false, true, false, false), "pointer left");
        assert!(
            !icon_focusable(false, false, true, false),
            "a press elsewhere"
        );
    }

    #[test]
    fn agent_icon_keeps_its_rects_across_shows() {
        assert!(!clears_rects_on_show(Win::AgentIcon));
        assert!(clears_rects_on_show(Win::Overlay) && clears_rects_on_show(Win::WorkPrompt));
    }

    #[test]
    fn work_prompt_uses_the_overlay_page() {
        assert_eq!(label(Win::WorkPrompt), label(Win::Overlay));
        assert_eq!(label(Win::AgentIcon), "agent-icon");
    }

    /// Every window is declared `"create": false`: none exists until something shows it.
    #[test]
    fn no_window_exists_at_startup() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let windows = conf["app"]["windows"].as_array().unwrap();
        for w in windows {
            assert_eq!(w["create"], serde_json::json!(false), "{}", w["label"]);
        }
        for want in ["main", "overlay", "notepad", "hud", "agent-icon"] {
            assert!(
                windows.iter().any(|w| w["label"] == want),
                "{want} not declared"
            );
        }
        let overlay = windows.iter().find(|w| w["label"] == "overlay").unwrap();
        assert_eq!(overlay["url"], "overlay.html");
        for flag in ["alwaysOnTop", "skipTaskbar", "transparent"] {
            assert_eq!(overlay[flag], true, "{flag}");
        }
        for flag in ["focusable", "focus", "decorations"] {
            assert_eq!(overlay[flag], false, "{flag}");
        }
        for (label, w, h) in [("hud", 320, 480), ("agent-icon", 420, 600)] {
            let win = windows.iter().find(|w| w["label"] == label).unwrap();
            assert_eq!(win["width"], serde_json::json!(w), "{label}");
            assert_eq!(win["height"], serde_json::json!(h), "{label}");
        }
        let hud = windows.iter().find(|w| w["label"] == "hud").unwrap();
        for flag in ["alwaysOnTop", "transparent", "skipTaskbar", "resizable"] {
            assert_eq!(hud[flag], true, "hud {flag}");
        }
        for flag in ["focus", "decorations", "shadow", "visible"] {
            assert_eq!(hud[flag], false, "hud {flag}");
        }
        let icon = windows.iter().find(|w| w["label"] == "agent-icon").unwrap();
        assert_eq!(
            icon["url"], "agent-icon.html",
            "the icon has its own page (VA vf-102)"
        );
        let notepad = windows.iter().find(|w| w["label"] == "notepad").unwrap();
        assert_eq!(notepad["url"], "src/notepad/index.html");
        assert_eq!(notepad["alwaysOnTop"], true);
        assert_eq!(notepad["focus"], false);
    }

    /// VA G3: `crate::windows` is the one owner of the agent icon window. No other source file
    /// builds it, listens for its rects or polls it; agent/icon.rs only asks `windows` to show it.
    /// Besides the icon's own names, the window calls themselves are kept to `windows/` and lib.rs
    /// (the main window, the tray), with each other file that uses one listed with its reason
    /// (t6-vf-143).
    #[test]
    fn only_windows_owns_the_agent_icon() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        // The icon's names: only the owner, and the IPC contract, which lists every raw event's
        // name for the front ends (naming isn't owning).
        const NAMES: [&str; 6] = [
            "\"agent-icon\"",
            "\"agent-icon-anchor\"",
            "\"agent-icon-drag\"",
            "\"agent-icon-ready\"",
            "\"agent-icon-rects\"",
            "\"agent-icon-wheel\"",
        ];
        // Window calls that could build, listen for, click-through or poll the icon elsewhere.
        const CALLS: [&str; 5] = [
            "Win::AgentIcon",
            "WebviewWindowBuilder",
            "set_ignore_cursor_events",
            ".listen(",
            "cursor_position",
        ];
        // (file under src/, call): the uses on main that aren't the icon's.
        const ALLOWED: [(&str, &str); 7] = [
            // Asks `windows` to show the icon at its corner and to hide it; no window call.
            ("agent/icon.rs", "Win::AgentIcon"),
            // A test listens for the quick select's event, to count how often it is sent.
            ("agent/mod.rs", ".listen("),
            // Listens for the agent's own event, to raise its notices.
            ("agent_notify.rs", ".listen("),
            // Listens for the tray's "dictate" item.
            ("dictation/app.rs", ".listen("),
            // `self.env.listen(on)` turns the mic on or off; it is no Tauri listener.
            ("dictation/session.rs", ".listen("),
            // Listens for the tray's meeting items.
            ("meeting/keys.rs", ".listen("),
            // `get_cursor_position`: Enigo's pointer read (from upstream); it reads no window.
            ("input/mod.rs", "cursor_position"),
        ];
        let scan = |rel: &str, text: &str| -> Vec<String> {
            let mut found = Vec::new();
            if rel != "windows/mod.rs" && rel != "ipc/mod.rs" {
                for name in NAMES.into_iter().filter(|n| text.contains(n)) {
                    found.push(format!("{rel} uses {name}"));
                }
            }
            if !rel.starts_with("windows/") && rel != "lib.rs" {
                for call in CALLS.into_iter().filter(|c| text.contains(c)) {
                    if !ALLOWED.contains(&(rel, call)) {
                        found.push(format!("{rel} uses {call}"));
                    }
                }
            }
            found
        };
        // The scan itself: a planted use is caught, wherever the allow-list doesn't name it.
        for (rel, text) in [
            ("agent/planted.rs", "w.set_ignore_cursor_events(true)"),
            ("agent/planted.rs", "app.listen(\"agent-icon-rects\", f)"),
            ("agent/icon.rs", "app.cursor_position()"),
            ("ui.rs", "tauri::WebviewWindowBuilder::new(app, l, u)"),
        ] {
            assert!(!scan(rel, text).is_empty(), "missed {text} in {rel}");
        }
        let gate = scan("windows/overlay_gate.rs", "set_ignore_cursor_events");
        assert!(gate.is_empty(), "{gate:?}");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        let mut owners = Vec::new();
        for f in files {
            let rel = f.strip_prefix(&src).unwrap();
            let rel: Vec<_> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect();
            let text = std::fs::read_to_string(&f).unwrap();
            owners.extend(scan(rel.join("/").as_str(), text.as_str()));
        }
        assert!(
            owners.is_empty(),
            "the agent icon has another owner: {owners:?}"
        );
        assert_eq!(crate::agent::icon::WINDOW, (420.0, 600.0));
        assert_eq!(crate::agent::icon::REST, (240.0, 220.0));
    }
}
