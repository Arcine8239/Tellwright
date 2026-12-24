//! Dragging the character: its page says a drag began; from then the window follows the pointer
//! until the button is let go, and `agent::icon` keeps the place. Done here and not with the
//! system's window drag, which needs a window that can take focus.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow};

use super::{label, Win};
use crate::ipc::dictation::Rect;

static DRAGGING: AtomicBool = AtomicBool::new(false);

/// A drag that sees no release ends here: a lost button must not leave the icon on the pointer.
const LONGEST: Duration = Duration::from_secs(60);

/// Where the window goes for the pointer at `cursor`, keeping the grip it had at the start.
fn follow(cursor: (f64, f64), grip: (f64, f64)) -> (i32, i32) {
    (
        (cursor.0 - grip.0).round() as i32,
        (cursor.1 - grip.1).round() as i32,
    )
}

pub(super) fn start(app: &AppHandle) {
    let Some(win) = app.get_webview_window(label(Win::AgentIcon)) else {
        return;
    };
    if DRAGGING.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("icon-drag".into())
        .spawn(move || {
            if let Err(e) = carry(&app, &win) {
                log::warn!("agent icon: dragging: {e:#}");
            }
            // The press that began the drag activated the icon: the user's app gets focus back.
            if let Ok(h) = win.hwnd() {
                super::give_back_focus(h.0 as isize);
            }
            DRAGGING.store(false, Ordering::Release);
        });
    if let Err(e) = spawned {
        DRAGGING.store(false, Ordering::Release);
        log::warn!("agent icon: the drag didn't start: {e}");
    }
}

fn carry(app: &AppHandle, win: &WebviewWindow) -> anyhow::Result<()> {
    let cursor = app.cursor_position()?;
    let at = win.outer_position()?;
    let grip = (cursor.x - f64::from(at.x), cursor.y - f64::from(at.y));
    let began = Instant::now();
    while primary_button_down() && began.elapsed() < LONGEST {
        let cursor = app.cursor_position()?;
        let (x, y) = follow((cursor.x, cursor.y), grip);
        win.set_position(PhysicalPosition::new(x, y))?;
        std::thread::sleep(Duration::from_millis(8));
    }
    let at = win.outer_position()?;
    let size = win.outer_size()?;
    let rect = Rect {
        x: at.x,
        y: at.y,
        width: size.width as i32,
        height: size.height as i32,
    };
    crate::agent::icon::dropped(app, rect, win.scale_factor()?);
    Ok(())
}

/// The button a person presses to drag: the right one when the buttons are swapped.
#[cfg(windows)]
pub(super) fn primary_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: both only read input state.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(button.0)) < 0
    }
}

#[cfg(not(windows))]
pub(super) fn primary_button_down() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_keeps_its_grip_on_the_pointer() {
        assert_eq!(follow((500.0, 300.0), (380.0, 540.0)), (120, -240));
    }
}
