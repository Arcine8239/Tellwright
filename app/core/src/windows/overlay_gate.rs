//! Overlay events wait for the overlay's page (t6-21). The overlay window is built on demand, and
//! work mode turning off destroys it, so the keybind with work mode off builds a new page; the work
//! prompt sent right after was lost before that page listened, and the user saw nothing (no prompt,
//! no overlay). While a new page loads (a new window, or a reload of its page), its events are held,
//! then sent in order once the page says it listens (`overlay_ready`, from the overlay window only),
//! or after `READY_WAIT` if it never does.

use crate::ipc::dictation::OverlayEvent;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// How long events wait for a page that never says it listens.
pub const READY_WAIT: Duration = Duration::from_secs(3);

struct Inner {
    /// The page loading now (its number), if any.
    loading: Option<u64>,
    held: Vec<OverlayEvent>,
    pages: u64,
}

/// Holds overlay events while a new page loads. Events go out under its lock, so a held event never
/// lands after a newer one.
pub(crate) struct Gate(Mutex<Inner>);

impl Gate {
    pub(crate) const fn new() -> Gate {
        Gate(Mutex::new(Inner {
            loading: None,
            held: Vec::new(),
            pages: 0,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A new page started loading: events wait for it. Returns its number, for `ready`.
    pub(crate) fn loading(&self) -> u64 {
        let mut g = self.lock();
        g.pages += 1;
        g.loading = Some(g.pages);
        g.pages
    }

    /// Sends `e` now, or holds it while a page loads.
    pub(crate) fn admit(&self, e: OverlayEvent, send: impl FnOnce(OverlayEvent)) {
        let mut g = self.lock();
        if g.loading.is_some() {
            g.held.push(e);
        } else {
            send(e);
        }
    }

    /// The page listens (`None`: whichever page is loading), or page `n` waited `READY_WAIT`:
    /// the held events go out in order, and later ones go straight through. A page that was
    /// replaced by a newer one changes nothing.
    pub(crate) fn ready(&self, page: Option<u64>, mut send: impl FnMut(OverlayEvent)) {
        let mut g = self.lock();
        if page.is_some() && g.loading != page {
            return;
        }
        g.loading = None;
        for e in std::mem::take(&mut g.held) {
            send(e);
        }
    }
}

static GATE: Gate = Gate::new();

fn send<R: tauri::Runtime>(app: &AppHandle<R>, e: OverlayEvent) {
    use tauri_specta::Event;
    if let Err(err) = e.emit(app) {
        log::warn!("overlay event not sent: {err}");
    }
}

/// Sends an overlay event, held while a new overlay page loads.
pub fn emit<R: tauri::Runtime>(app: &AppHandle<R>, e: OverlayEvent) {
    // Any view but a call view takes the overlay: the call card's close must not hide it, and a call
    // must not move the window under it (zoom-3).
    crate::meeting::calls::OVERLAY.note(&e, std::time::Instant::now());
    GATE.admit(e, |e| send(app, e));
}

/// Whether a ready call came from the overlay's own page: no other window may let its events go.
pub(crate) fn from_overlay(label: &str) -> bool {
    label == super::label(super::Win::Overlay)
}

/// The overlay page's `overlay` listener is registered: its held events go out, in order. Only the
/// overlay window's own page counts (the caller's label).
#[tauri::command]
#[specta::specta]
pub fn overlay_ready(window: tauri::WebviewWindow) {
    if !from_overlay(window.label()) {
        return log::warn!("overlay_ready from {:?} ignored", window.label());
    }
    GATE.ready(None, |e| send(window.app_handle(), e));
}

/// Called just before the overlay window is built, and when its page starts loading again (a
/// reload): its events wait for the page.
pub(super) fn page_loading(app: &AppHandle) {
    let page = GATE.loading();
    let h = app.clone();
    let _ = std::thread::Builder::new()
        .name("overlay-ready-wait".into())
        .spawn(move || {
            std::thread::sleep(READY_WAIT);
            let mut held = 0;
            GATE.ready(Some(page), |e| {
                held += 1;
                send(&h, e);
            });
            // A count only: held events can carry dictated words (VB M1).
            if held > 0 {
                log::warn!(
                    "the overlay page did not say it listens; sent {held} held events anyway"
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> OverlayEvent {
        OverlayEvent::WorkPrompt {
            feature: "dictation".into(),
        }
    }

    /// t6-21: the keybind with work mode off builds the overlay page, then asks for work mode. The
    /// work prompt reaches the page once it listens, not before (when it was lost).
    #[test]
    fn the_work_prompt_waits_for_a_new_page() {
        let gate = Gate::new();
        let mut sent = Vec::new();
        gate.loading(); // `show` builds the window
        gate.admit(prompt(), |e| sent.push(e)); // `WorkMode::request`
        assert!(sent.is_empty(), "sent before the page listens: {sent:?}");
        gate.ready(None, |e| sent.push(e));
        assert_eq!(sent, [prompt()]);
    }

    /// Held events go out in order, and once the page listens, events go straight through.
    #[test]
    fn held_events_keep_their_order() {
        let gate = Gate::new();
        let mut sent = Vec::new();
        gate.loading();
        let show = OverlayEvent::Show {
            placement: crate::ipc::dictation::Placement::Centered,
            rect: None,
        };
        gate.admit(show.clone(), |e| sent.push(e));
        gate.admit(OverlayEvent::Hide, |e| sent.push(e));
        gate.ready(None, |e| sent.push(e));
        gate.admit(prompt(), |e| sent.push(e));
        assert_eq!(sent, [show, OverlayEvent::Hide, prompt()]);
    }

    /// Only the overlay's own page may let its events go (chief of staff's check).
    #[test]
    fn only_the_overlay_page_is_ready() {
        use super::super::{label, Win};
        assert!(from_overlay(label(Win::Overlay)));
        assert!(
            from_overlay(label(Win::WorkPrompt)),
            "drawn by the overlay page"
        );
        for other in [Win::Main, Win::AgentIcon, Win::Notepad, Win::Hud] {
            assert!(!from_overlay(label(other)), "{other:?}");
        }
        assert!(!from_overlay(""));
    }

    /// A reload arms the gate again: events wait for the reloaded page.
    #[test]
    fn a_reload_holds_events_again() {
        let gate = Gate::new();
        let mut sent = Vec::new();
        gate.loading();
        gate.ready(None, |e| sent.push(e));
        gate.loading(); // the page reloads (`on_page_load` Started)
        gate.admit(prompt(), |e| sent.push(e));
        assert!(sent.is_empty(), "{sent:?}");
        gate.ready(None, |e| sent.push(e));
        assert_eq!(sent, [prompt()]);
    }

    /// With the page up (no page loading), nothing waits.
    #[test]
    fn a_loaded_page_gets_events_at_once() {
        let gate = Gate::new();
        let mut sent = Vec::new();
        gate.admit(prompt(), |e| sent.push(e));
        assert_eq!(sent, [prompt()]);
    }

    /// A page that never says it listens gets its events after `READY_WAIT`; the wait of a page
    /// already replaced by a newer one sends nothing early.
    #[test]
    fn a_silent_page_gets_its_events_after_the_wait() {
        let gate = Gate::new();
        let mut sent = Vec::new();
        let first = gate.loading();
        let second = gate.loading();
        gate.admit(prompt(), |e| sent.push(e));
        gate.ready(Some(first), |e| sent.push(e));
        assert!(sent.is_empty(), "the old page's wait sent {sent:?}");
        gate.ready(Some(second), |e| sent.push(e));
        assert_eq!(sent, [prompt()]);
    }
}
