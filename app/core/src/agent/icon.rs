//! The permanent agent icon (`agent-icon` in tauri.conf.json): shown while work mode is on and
//! hidden when it turns off. The window itself (built from its declaration, sized for the quick
//! select, never focusable, click-through except over the rects its page reports, the focus
//! give-back and the drag) has one owner, `crate::windows` (VA G3). This module only decides where
//! it sits: by default the bottom-right corner of the primary monitor's work area, else where the
//! user last left the character, which is kept in `agent-icon.json` in the data folder.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

use crate::ipc::dictation::Rect;
use crate::windows::{Placement, Win};

/// The window's size in logical pixels: the quick select (356 wide) above or below the character.
/// The same size `crate::windows` builds it with (`windows::tests` checks both).
pub(crate) const WINDOW: (f64, f64) = (420.0, 600.0);

/// The window at rest: just room for the character, so there is next to nothing for it to cover.
/// It takes the size above only while the quick select is open.
pub(crate) const REST: (f64, f64) = (240.0, 220.0);

/// Whether the quick select is open.
static OPEN: AtomicBool = AtomicBool::new(false);

/// The size the window should have now.
fn size() -> (f64, f64) {
    if OPEN.load(Ordering::SeqCst) {
        WINDOW
    } else {
        REST
    }
}

/// The character's size and how far it sits in from its corner of the window, logical pixels
/// (agent.css uses the same two numbers).
pub(crate) const PIP: f64 = 84.0;
pub(crate) const INSET: f64 = 32.0;

/// Which corner of the window holds the character: the one that faces the screen's nearer edges, so
/// the quick select unfolds towards the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct Anchor {
    pub right: bool,
    pub bottom: bool,
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor {
            right: true,
            bottom: true,
        }
    }
}

/// From the window's corner to the character's centre, in physical pixels.
fn reach(scale: f64) -> i32 {
    ((INSET + PIP / 2.0) * scale).round() as i32
}

/// Where the window goes on a monitor's work area, and its anchor, for a character centred at `at`
/// (physical pixels; `None`: the bottom-right corner). The character stays wholly inside the work
/// area; on a short screen the window is cut to the room there is and the quick select scrolls.
#[cfg(test)]
fn placement(
    area_pos: (i32, i32),
    area_size: (u32, u32),
    scale: f64,
    at: Option<(i32, i32)>,
) -> (Rect, Anchor) {
    sized(area_pos, area_size, scale, at, WINDOW)
}

/// As `placement`, for a window of `size` logical pixels. The character lands on the same spot
/// whatever the size.
fn sized(
    area_pos: (i32, i32),
    area_size: (u32, u32),
    scale: f64,
    at: Option<(i32, i32)>,
    size: (f64, f64),
) -> (Rect, Anchor) {
    let c = reach(scale);
    let (left, top) = area_pos;
    let (right, bottom) = (left + area_size.0 as i32, top + area_size.1 as i32);
    let clamp = |v: i32, lo: i32, hi: i32| {
        if lo > hi {
            (lo + hi) / 2
        } else {
            v.clamp(lo, hi)
        }
    };
    let (x, y) = at.unwrap_or((right - c, bottom - c));
    let (x, y) = (clamp(x, left + c, right - c), clamp(y, top + c, bottom - c));
    let anchor = Anchor {
        right: x >= left + area_size.0 as i32 / 2,
        bottom: y >= top + area_size.1 as i32 / 2,
    };
    (
        around(area_pos, area_size, scale, (x, y), anchor, size),
        anchor,
    )
}

/// The window of `size` logical pixels round a character at `(x, y)` held in its `anchor` corner.
fn around(
    area_pos: (i32, i32),
    area_size: (u32, u32),
    scale: f64,
    (x, y): (i32, i32),
    anchor: Anchor,
    size: (f64, f64),
) -> Rect {
    let c = reach(scale);
    let (left, top) = area_pos;
    let (right, bottom) = (left + area_size.0 as i32, top + area_size.1 as i32);
    let width = ((size.0 * scale).round() as i32).min(area_size.0 as i32);
    let room = if anchor.bottom {
        y + c - top
    } else {
        bottom - (y - c)
    };
    let height = ((size.1 * scale).round() as i32).min(room);
    let wx = if anchor.right { x + c - width } else { x - c };
    let wy = if anchor.bottom { y + c - height } else { y - c };
    let x = if left > right - width {
        (left + right - width) / 2
    } else {
        wx.clamp(left, right - width)
    };
    Rect {
        x,
        y: wy,
        width,
        height,
    }
}

/// The character's centre for a window at `win` holding it in the `anchor` corner.
pub(crate) fn centre(win: Rect, anchor: Anchor, scale: f64) -> (i32, i32) {
    let c = reach(scale);
    (
        if anchor.right {
            win.x + win.width - c
        } else {
            win.x + c
        },
        if anchor.bottom {
            win.y + win.height - c
        } else {
            win.y + c
        },
    )
}

#[derive(Serialize, Deserialize)]
struct Kept {
    x: i32,
    y: i32,
}

/// Where the user left the character; `None` if never moved or the file can't be read.
fn read_place(file: &Path) -> Option<(i32, i32)> {
    let kept: Kept = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    Some((kept.x, kept.y))
}

fn write_place(file: &Path, (x, y): (i32, i32)) -> anyhow::Result<()> {
    std::fs::write(file, serde_json::to_vec(&Kept { x, y })?)?;
    Ok(())
}

fn place_file() -> Option<PathBuf> {
    crate::portable::data_dir().map(|d| d.join("agent-icon.json"))
}

/// The anchor of the window as last placed, for the page.
static ANCHOR: Mutex<Anchor> = Mutex::new(Anchor {
    right: true,
    bottom: true,
});

pub(crate) fn anchor() -> Anchor {
    *ANCHOR.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_anchor(a: Anchor) {
    *ANCHOR.lock().unwrap_or_else(|e| e.into_inner()) = a;
}

/// Where the icon was last placed, and whether work mode still wants it shown (vc-win-M1, L1).
#[derive(Debug, Default)]
pub(crate) struct Corner {
    wanted: bool,
    at: Option<Rect>,
}

impl Corner {
    /// Work mode showed the icon at `at`; `None`: centred, as no corner could be read.
    pub(crate) fn shown(&mut self, at: Option<Rect>) {
        self.wanted = true;
        self.at = at;
    }

    /// Work mode hid the icon.
    pub(crate) fn hidden(&mut self) {
        self.wanted = false;
    }

    /// The display now puts the icon's corner at `now`: where to move it, if anywhere.
    /// Never while work mode has it hidden: moving it would show it again (vc-win-L1).
    pub(crate) fn replace(&mut self, now: Rect) -> Option<Rect> {
        // With no `at` yet (shown centred, t6-vf-146), any corner is a move.
        if !self.wanted || self.at == Some(now) {
            return None;
        }
        self.at = Some(now);
        Some(now)
    }
}

/// The icon's corner, shared by work mode's show and hide and the display watch.
static CORNER: Mutex<Corner> = Mutex::new(Corner {
    wanted: false,
    at: None,
});

/// Whether a display watch is running (one at most, only while work mode wants the icon).
static WATCHING: AtomicBool = AtomicBool::new(false);

/// How often the display watch checks the icon's corner (vc-win-M1). Windows tells tauri only of a
/// scale change; a resolution change, a taskbar move and a dock change come to no window event.
pub(crate) const WATCH_EVERY: Duration = Duration::from_secs(2);

fn corner_state() -> MutexGuard<'static, Corner> {
    CORNER.lock().unwrap_or_else(|e| e.into_inner())
}

/// The real app's handle; `None` under the mock runtime of unit tests, which have no windows.
fn wry<R: Runtime>(app: &AppHandle<R>) -> Option<&AppHandle<tauri::Wry>> {
    (app as &dyn std::any::Any).downcast_ref()
}

/// Where the icon belongs now: where the user left it, on the monitor that holds that point, else
/// the corner of the primary monitor's work area. A place on a monitor that is gone is kept for
/// when it comes back.
fn target(app: &AppHandle<tauri::Wry>) -> anyhow::Result<(Rect, Anchor)> {
    let kept = place_file().and_then(|f| read_place(&f));
    let holds = |m: &tauri::Monitor, (x, y): (i32, i32)| {
        let a = m.work_area();
        x >= a.position.x
            && y >= a.position.y
            && x < a.position.x + a.size.width as i32
            && y < a.position.y + a.size.height as i32
    };
    let there = match kept {
        Some(at) => app
            .available_monitors()?
            .into_iter()
            .find(|m| holds(m, at))
            .map(|m| (m, Some(at))),
        None => None,
    };
    let (monitor, at) = match there {
        Some(found) => found,
        None => (
            app.primary_monitor()?
                .ok_or_else(|| anyhow::anyhow!("no monitor for the agent icon"))?,
            None,
        ),
    };
    let area = monitor.work_area();
    Ok(sized(
        (area.position.x, area.position.y),
        (area.size.width, area.size.height),
        monitor.scale_factor(),
        at,
        size(),
    ))
}

/// The quick select opened or closed with the window at `win`: where it goes now, round the
/// character where it stands, on the monitor that holds it. The display watch is told too, so it
/// doesn't undo it.
pub(crate) fn opened(
    app: &AppHandle<tauri::Wry>,
    open: bool,
    win: Rect,
    scale: f64,
) -> Option<Rect> {
    let at = centre(win, anchor(), scale);
    OPEN.store(open, Ordering::SeqCst);
    let holds = |m: &tauri::Monitor| {
        let a = m.work_area();
        at.0 >= a.position.x
            && at.1 >= a.position.y
            && at.0 < a.position.x + a.size.width as i32
            && at.1 < a.position.y + a.size.height as i32
    };
    let monitor = app
        .available_monitors()
        .ok()
        .and_then(|all| all.into_iter().find(|m| holds(m)))
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        log::warn!("agent icon: no monitor to size the window on");
        return None;
    };
    let area = monitor.work_area();
    // The corner stays the one the page draws the character in: only the size changes.
    let rect = around(
        (area.position.x, area.position.y),
        (area.size.width, area.size.height),
        monitor.scale_factor(),
        at,
        anchor(),
        size(),
    );
    corner_state().replace(rect);
    Some(rect)
}

/// The user let go of the character with the window at `win`: keep that place, put the window round
/// it again (the corner facing the edges may have changed) and tell the page.
pub(crate) fn dropped(app: &AppHandle<tauri::Wry>, win: Rect, scale: f64) {
    let at = centre(win, anchor(), scale);
    match place_file() {
        Some(file) => {
            if let Err(e) = write_place(&file, at) {
                log::warn!("agent icon: keeping its place: {e:#}");
            }
        }
        None => log::warn!("agent icon: no data folder to keep its place in"),
    }
    let handle = app.clone();
    let posted = app.run_on_main_thread(move || match target(&handle) {
        Ok((rect, anchor)) => {
            set_anchor(anchor);
            corner_state().shown(Some(rect));
            if let Err(e) = crate::windows::show(&handle, Win::AgentIcon, Placement::Over(rect)) {
                log::warn!("agent icon: placing after a drag: {e:#}");
            }
            crate::windows::icon_anchor(&handle, anchor, true);
        }
        Err(e) => log::warn!("agent icon: reading the display after a drag: {e:#}"),
    });
    if let Err(e) = posted {
        log::warn!("agent icon: placing after a drag: {e}");
    }
}

/// Shows the icon at its place without taking focus (`crate::windows` builds it on first use), and
/// watches the display while it shows (vc-win-M1).
pub fn show<R: Runtime>(app: &AppHandle<R>) -> anyhow::Result<()> {
    let Some(app) = wry(app) else {
        return Ok(());
    };
    // With no primary monitor to read (an RDP or display switch) the icon is still shown, centred;
    // the watch moves it to its corner once there is one (t6-vf-146).
    let found = target(app)
        .map_err(|e| log::warn!("agent icon: no corner to show it in, centred: {e:#}"))
        .ok();
    let at = found.map(|(rect, _)| rect);
    let place = at.map_or(Placement::Centered, Placement::Over);
    crate::windows::show(app, Win::AgentIcon, place)?;
    if let Some((_, anchor)) = found {
        set_anchor(anchor);
        crate::windows::icon_anchor(app, anchor, false);
    }
    let mut shown = corner_state();
    shown.shown(at);
    // Still under the lock: a watch that is ending stores false under it first, so this show
    // either keeps that watch going or starts a new one.
    if !WATCHING.swap(true, Ordering::SeqCst) {
        let handle = app.clone();
        let spawned = std::thread::Builder::new()
            .name("icon-display-watch".into())
            .spawn(move || watch(handle));
        if let Err(e) = spawned {
            WATCHING.store(false, Ordering::SeqCst);
            log::warn!("agent icon: the display watch didn't start: {e}");
        }
    }
    drop(shown);
    Ok(())
}

/// Hides the icon (work mode off). Does nothing if it was never built.
pub fn hide<R: Runtime>(app: &AppHandle<R>) -> anyhow::Result<()> {
    if let Some(app) = wry(app) {
        corner_state().hidden();
        crate::windows::hide(app, Win::AgentIcon);
    }
    Ok(())
}

/// Moves the icon to its corner if the display moved that corner: a scale or resolution change, a
/// taskbar move, a monitor docked or undocked (vc-hunt-M12, vc-win-M1). The move runs on the event
/// loop, in order with work mode's show and hide.
pub(crate) fn follow_display<R: Runtime>(app: &AppHandle<R>) {
    let Some(app) = wry(app) else {
        return;
    };
    let (now, anchor) = match target(app) {
        Ok(now) => now,
        Err(e) => {
            log::warn!("agent icon: reading the display: {e:#}");
            return;
        }
    };
    let handle = app.clone();
    let posted = app.run_on_main_thread(move || {
        let Some(at) = corner_state().replace(now) else {
            return;
        };
        set_anchor(anchor);
        crate::windows::icon_anchor(&handle, anchor, false);
        match crate::windows::show(&handle, Win::AgentIcon, Placement::Over(at)) {
            Ok(()) => log::info!("agent icon: moved to its place after a display change"),
            Err(e) => log::warn!("agent icon: moving after a display change: {e:#}"),
        }
    });
    if let Err(e) = posted {
        log::warn!("agent icon: moving after a display change: {e}");
    }
}

/// The display watch: every `WATCH_EVERY` while work mode wants the icon, then it ends. It also
/// tells the page when a full-screen app comes or goes.
fn watch(app: AppHandle<tauri::Wry>) {
    loop {
        std::thread::sleep(WATCH_EVERY);
        {
            let corner = corner_state();
            if !corner.wanted {
                // Under the lock, so a show that comes next starts a new watch.
                WATCHING.store(false, Ordering::SeqCst);
                return;
            }
        }
        follow_display(&app);
        if crate::windows::icon_stillness_changed() {
            crate::windows::icon_anchor(&app, anchor(), false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// The default corner's window, as the display-change tests use it.
    fn at_corner(pos: (i32, i32), size: (u32, u32), scale: f64) -> Rect {
        placement(pos, size, scale, None).0
    }

    const DOWN_RIGHT: Anchor = Anchor {
        right: true,
        bottom: true,
    };

    #[test]
    fn by_default_the_character_sits_in_the_bottom_right_of_the_work_area() {
        let (win, anchor) = placement((0, 0), (1920, 1040), 1.0, None);
        assert_eq!((win, anchor), (rect(1500, 440, 420, 600), DOWN_RIGHT));
        // At rest the window is small, with the character on the very same spot.
        let (small, same) = sized((0, 0), (1920, 1040), 1.0, None, REST);
        assert_eq!((small, same), (rect(1680, 820, 240, 220), DOWN_RIGHT));
        assert_eq!(centre(small, same, 1.0), centre(win, anchor, 1.0));
        // 32 from each edge, plus half its 84.
        assert_eq!(centre(win, anchor, 1.0), (1846, 966));
    }

    /// vc-hunt-M12: sized for the monitor's scale, also on a second monitor to the left.
    #[test]
    fn placement_scales_the_window_and_keeps_the_corner() {
        let at = at_corner((0, 0), (2560, 1392), 1.5);
        assert_eq!(at, rect(1930, 492, 630, 900));
        let at = at_corner((-1536, 0), (1536, 824), 1.25);
        assert_eq!(at, rect(-525, 74, 525, 750));
    }

    #[test]
    fn the_window_opens_towards_the_middle_of_the_screen() {
        let (win, anchor) = placement((0, 0), (1920, 1040), 1.0, Some((100, 120)));
        assert_eq!(
            anchor,
            Anchor {
                right: false,
                bottom: false
            }
        );
        assert_eq!(win, rect(26, 46, 420, 600));
        assert_eq!(
            centre(win, anchor, 1.0),
            (100, 120),
            "the character stays put"
        );
        // Dragged off the screen: brought back inside.
        let (win, anchor) = placement((0, 0), (1920, 1040), 1.0, Some((5000, -50)));
        assert_eq!(centre(win, anchor, 1.0), (1846, 74));
    }

    /// The quick select's window and the resting one hold the character on the same spot, in
    /// every corner.
    #[test]
    fn growing_and_shrinking_keep_the_character_where_it_stands() {
        for (at, right, bottom) in [
            ((1800, 950), true, true),
            ((100, 950), false, true),
            ((1800, 100), true, false),
            ((100, 100), false, false),
        ] {
            let anchor = Anchor { right, bottom };
            for size in [REST, WINDOW] {
                let win = around((0, 0), (1920, 1040), 1.0, at, anchor, size);
                assert_eq!(centre(win, anchor, 1.0), at, "{anchor:?} {size:?}");
                assert_eq!((win.width, win.height), (size.0 as i32, size.1 as i32));
            }
        }
    }

    #[test]
    fn a_short_screen_cuts_the_window_to_the_room_there_is() {
        let (win, anchor) = placement((0, 0), (1366, 728), 1.5, None);
        assert_eq!((win.y, win.height), (0, 728));
        assert_eq!(centre(win, anchor, 1.5), (1255, 617));
    }

    #[test]
    fn the_place_the_user_left_it_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-icon.json");
        assert_eq!(read_place(&file), None);
        write_place(&file, (-900, 410)).unwrap();
        assert_eq!(read_place(&file), Some((-900, 410)));
        std::fs::write(&file, b"not json").unwrap();
        assert_eq!(read_place(&file), None);
    }

    /// vc-win-M1: a resolution change, a taskbar move or a dock change at the same scale moves the
    /// work area; the icon follows it. An unchanged display leaves it where it is.
    #[test]
    fn a_work_area_change_at_the_same_scale_moves_the_icon() {
        let mut corner = Corner::default();
        corner.shown(Some(at_corner((0, 0), (1920, 1032), 1.0)));
        assert_eq!(corner.replace(at_corner((0, 0), (1920, 1032), 1.0)), None);
        // The taskbar moved to the left: the work area starts at 62.
        let left = at_corner((62, 0), (1858, 1080), 1.0);
        assert_eq!(corner.replace(left), Some(left));
        assert_eq!(corner.replace(left), None, "placed once");
        // A lower resolution, same scale.
        let small = at_corner((0, 0), (1366, 728), 1.0);
        assert_eq!(corner.replace(small), Some(small));
        // Docked: the primary is now a monitor at 2560x1400, same scale.
        let docked = at_corner((0, 0), (2560, 1400), 1.0);
        assert_eq!(corner.replace(docked), Some(docked));
    }

    /// vc-win-L1: once work mode hid the icon, a display change doesn't bring it back; the next
    /// show places it again and the display moves it from there.
    #[test]
    fn a_display_change_after_work_mode_hid_the_icon_leaves_it_hidden() {
        let mut corner = Corner::default();
        corner.shown(Some(at_corner((0, 0), (1920, 1032), 1.0)));
        corner.hidden();
        assert_eq!(corner.replace(at_corner((0, 0), (1920, 1032), 1.5)), None);
        assert_eq!(corner.replace(at_corner((62, 0), (1858, 1080), 1.0)), None);
        let back = at_corner((0, 0), (1366, 728), 1.0);
        corner.shown(Some(back));
        assert_eq!(corner.replace(back), None);
        let left = at_corner((62, 0), (1858, 1080), 1.0);
        assert_eq!(corner.replace(left), Some(left));
    }

    /// t6-vf-146: with no primary monitor to read (an RDP or display switch) the icon is shown
    /// centred, and moves to its corner once the monitor is there.
    #[test]
    fn an_icon_shown_with_no_corner_moves_to_it_later() {
        let mut corner = Corner::default();
        corner.shown(None);
        let back = at_corner((0, 0), (1920, 1032), 1.0);
        assert_eq!(
            corner.replace(back),
            Some(back),
            "it stays centred for good"
        );
        assert_eq!(corner.replace(back), None, "placed once");
    }

    /// Under the mock runtime there is no window to show, and nothing fails.
    #[test]
    fn mock_runtime_shows_nothing() {
        let app = tauri::test::mock_app();
        assert!(show(app.handle()).is_ok());
        assert!(hide(app.handle()).is_ok());
    }
}
