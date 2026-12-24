//! The meeting and flag keybinds (`HotkeyId::Meeting`, `HotkeyId::Flag`) and the tray's meeting and
//! flag items (t7 Task 8: their raw `tray-action` events had no listener). The keys live in
//! dictation's one registry (`dictation::keybind`, t7-meeting-keys), which registers them, changes
//! them live and raises their notices; its presses come here through `on_key`. Every press goes to
//! one worker, in order, so a stop (which joins the recorder) never runs on the hotkey or main
//! thread and two presses can't race each other.

use crate::input::hotkey::HotkeyId;
use crossbeam_channel::Sender;
use tauri::{AppHandle, Listener, Manager};

/// The worker's queue, kept in the app's state for the registry's presses.
struct Presses(Sender<Press>);

/// What a press asks of the meetings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Start a meeting, or stop the live one.
    Meeting,
    /// Flag the live meeting.
    Flag,
}

/// The press a tray item or keybind stands for; `None` for the other features' ones.
pub fn press_for_tray(action: &str) -> Option<Press> {
    match action {
        "meeting" => Some(Press::Meeting),
        "meeting_flag" => Some(Press::Flag),
        _ => None,
    }
}

pub fn press_for_key(id: HotkeyId) -> Option<Press> {
    match id {
        HotkeyId::Meeting => Some(Press::Meeting),
        HotkeyId::Flag => Some(Press::Flag),
        HotkeyId::Dictation | HotkeyId::Agent => None,
    }
}

/// Wires the tray items to the meetings and starts the press worker (called once from setup). The
/// keybinds are the registry's (`dictation::keybind`), which registers nothing in a desktop-suite
/// test instance (rule 7); the tray items work either way.
pub fn wire(app: &AppHandle) {
    let presses = worker(app.clone());
    let tray = presses.clone();
    app.listen("tray-action", move |e| {
        if let Some(p) = press_for_tray(e.payload().trim_matches('"')) {
            let _ = tray.send(p);
        }
    });
    app.manage(Presses(presses));
}

/// A meeting or flag key press from the registry's hotkey thread. Never blocks that thread: the
/// press is queued for the worker. A press before `wire` (setup still running) is dropped.
pub fn on_key(app: &AppHandle, id: HotkeyId) {
    let queued = app.try_state::<Presses>().is_some_and(|q| queue(&q.0, id));
    if !queued {
        log::warn!(
            "meetings: the {} key was pressed before meetings were ready",
            id.action()
        );
    }
}

/// Queues `id`'s press; false for a key that isn't a meeting key, or a worker that has stopped.
fn queue(presses: &Sender<Press>, id: HotkeyId) -> bool {
    press_for_key(id).is_some_and(|p| presses.send(p).is_ok())
}

/// The one thread presses run on, in order.
fn worker(app: AppHandle) -> Sender<Press> {
    let (tx, rx) = crossbeam_channel::unbounded::<Press>();
    let _ = std::thread::Builder::new()
        .name("meeting-keys".into())
        .spawn(move || {
            for p in rx.iter() {
                let m = match super::service(&app) {
                    Ok(m) => m,
                    Err(e) => {
                        log::error!(
                            "meetings: {p:?} pressed, but meetings aren't available: {e:#}"
                        );
                        continue;
                    }
                };
                let pressed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match p {
                    Press::Meeting => m.meeting_keybind(),
                    Press::Flag => m.flag_keybind(),
                }));
                if pressed.is_err() {
                    log::error!("meetings: the {p:?} press panicked");
                }
            }
        });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_items_and_keybinds_press_meetings_and_flags_only() {
        assert_eq!(press_for_tray("meeting"), Some(Press::Meeting));
        assert_eq!(press_for_tray("meeting_flag"), Some(Press::Flag));
        assert_eq!(press_for_tray("dictate"), None);
        assert_eq!(press_for_tray("agent"), None);
        assert_eq!(press_for_key(HotkeyId::Meeting), Some(Press::Meeting));
        assert_eq!(press_for_key(HotkeyId::Flag), Some(Press::Flag));
        assert_eq!(press_for_key(HotkeyId::Dictation), None);
        assert_eq!(press_for_key(HotkeyId::Agent), None);
    }

    /// t7-meeting-keys: the registry's meeting and flag presses reach the one worker, in order;
    /// the other keys' presses are not the meetings'.
    #[test]
    fn registry_presses_queue_for_the_worker_in_order() {
        let (tx, rx) = crossbeam_channel::unbounded();
        assert!(queue(&tx, HotkeyId::Meeting));
        assert!(queue(&tx, HotkeyId::Flag));
        assert!(!queue(&tx, HotkeyId::Dictation));
        assert!(!queue(&tx, HotkeyId::Agent));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [Press::Meeting, Press::Flag]
        );
        drop(rx);
        assert!(
            !queue(&tx, HotkeyId::Meeting),
            "a stopped worker takes nothing"
        );
    }
}
