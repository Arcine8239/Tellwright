//! When the main window shows (the CoS's A-a): a window just built stays hidden until its UI says
//! it has rendered (`main_window_ready`, after React's first commit: a hidden WebView2 page runs no
//! animation frames, VB A-a M1), so the tray never opens a blank dark frame; if that word
//! doesn't come within `FALLBACK`, it shows anyway. A window already painted, only hidden or
//! minimised, shows at once. Pure, so every path is unit-tested without a real window (rule 7).

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The longest a built window waits for its UI before it shows anyway.
pub const FALLBACK: Duration = Duration::from_millis(1500);

/// How long after the show a window may stay without the UI's word before it counts as dead (a
/// WebView2 that failed to start, cl-e2e-L1): long beside a slow but live start.
pub const SILENT_LIMIT: Duration = Duration::from_secs(8);

/// What to do with a window whose UI never spoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// Close it and build a new one (once): the first webview may only have lost a race for its data folder.
    Rebuild,
    /// Rebuilt already: tell the user what happened instead of leaving a blank window.
    Tell,
}

/// The UI's page colour (Daylight's sheet, tokens.css `--w-surface`) in sRGB, light `oklch(0.997 0.005 95)` and
/// dark `oklch(0.2 0.006 92)`: the native window's background, so a frame before the UI paints is
/// the colour the UI will have.
pub const LIGHT_GROUND: (u8, u8, u8) = (255, 254, 250);
pub const DARK_GROUND: (u8, u8, u8) = (23, 22, 19);

/// The ground for the saved theme; `System` follows Windows' app theme (`system_light`).
pub fn ground(theme: crate::settings::Theme, system_light: bool) -> (u8, u8, u8) {
    use crate::settings::Theme;
    match theme {
        Theme::Light => LIGHT_GROUND,
        Theme::Dark => DARK_GROUND,
        Theme::System if system_light => LIGHT_GROUND,
        Theme::System => DARK_GROUND,
    }
}

/// Whether Windows' apps use the light theme (`AppsUseLightTheme`; light when unreadable).
pub fn system_light() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
            .map(|v| v != 0)
            .unwrap_or(true)
    }
    #[cfg(not(windows))]
    true
}

/// What a request to show the main window does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The UI has painted: show and focus it now.
    Now,
    /// Wait for the UI; start the fallback timer for this round.
    Wait(u64),
    /// Already waiting (a second click while it loads): nothing more to do.
    Waiting,
}

#[derive(Debug, Default)]
struct Gate {
    /// The window's UI has painted since the window was built.
    painted: bool,
    /// A show is waiting for the paint.
    pending: bool,
    /// Which round a fallback timer belongs to; a closed window starts a new one.
    round: u64,
    /// When the waiting show was asked for (logged against the UI's word, VB A-a M1).
    asked_at: Option<Instant>,
    /// The UI itself has spoken for this window (`timed_out` doesn't count: it only shows the window).
    heard: bool,
    /// Windows rebuilt since the UI last spoke or the user was told (cl-e2e-L1).
    rebuilds: u8,
}

/// The main window's show gate (managed state).
#[derive(Debug, Default)]
pub struct MainReady(Mutex<Gate>);

impl MainReady {
    fn gate(&self) -> std::sync::MutexGuard<'_, Gate> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The main window should show (it exists, built just now or before).
    pub fn ask(&self) -> Ask {
        let mut g = self.gate();
        if g.painted {
            Ask::Now
        } else if g.pending {
            Ask::Waiting
        } else {
            g.pending = true;
            g.asked_at = Some(Instant::now());
            g.round += 1;
            Ask::Wait(g.round)
        }
    }

    /// The UI has rendered. `Some(how long the show waited)` when a show was waiting for it (show
    /// now); a second word (a reload in development) changes nothing.
    pub fn painted(&self) -> Option<Duration> {
        let mut g = self.gate();
        g.painted = true;
        g.heard = true;
        g.rebuilds = 0;
        let asked = g.asked_at.take();
        std::mem::take(&mut g.pending).then(|| asked.map(|t| t.elapsed()).unwrap_or_default())
    }

    /// The fallback timer of `round` ran out. True when that show still waits (show it now). The
    /// window counts as painted from then on, so a UI that never says so doesn't delay every open.
    pub fn timed_out(&self, round: u64) -> bool {
        let mut g = self.gate();
        if !g.pending || g.round != round {
            return false;
        }
        g.pending = false;
        g.painted = true;
        true
    }

    /// The window of `round` is still without the UI's word after SILENT_LIMIT: what to do, or None
    /// when the UI spoke or the window is gone.
    pub fn next_silence(&self, round: u64) -> Option<Silence> {
        let mut g = self.gate();
        if g.heard || g.round != round {
            return None;
        }
        if g.rebuilds == 0 {
            g.rebuilds += 1;
            Some(Silence::Rebuild)
        } else {
            g.rebuilds = 0;
            Some(Silence::Tell)
        }
    }

    /// The main window closed (on Windows it is destroyed, D1-WINDOWS): the next one is new and
    /// waits for its own paint; an old timer no longer counts.
    pub fn closed(&self) {
        let mut g = self.gate();
        g.painted = false;
        g.pending = false;
        g.heard = false;
        g.round += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window just built waits for its UI, then shows once it has painted.
    #[test]
    fn a_new_window_shows_once_its_ui_has_painted() {
        let gate = MainReady::default();
        assert_eq!(gate.ask(), Ask::Wait(1));
        assert_eq!(gate.ask(), Ask::Waiting, "a second click while it loads");
        assert!(gate.painted().is_some(), "show now");
        assert!(!gate.timed_out(1), "the fallback finds nothing left to do");
        assert!(gate.painted().is_none(), "a second word changes nothing");
    }

    /// A window already painted, only hidden to the tray, shows at once.
    #[test]
    fn a_painted_window_shows_at_once() {
        let gate = MainReady::default();
        gate.ask();
        gate.painted();
        assert_eq!(gate.ask(), Ask::Now);
        assert_eq!(gate.ask(), Ask::Now);
    }

    /// No word from the UI: the fallback shows it, and later opens don't wait again.
    #[test]
    fn the_fallback_shows_it_when_the_ui_stays_quiet() {
        let gate = MainReady::default();
        let Ask::Wait(round) = gate.ask() else {
            panic!("waits")
        };
        assert!(gate.timed_out(round));
        assert!(!gate.timed_out(round), "once");
        assert_eq!(gate.ask(), Ask::Now);
        assert_eq!(FALLBACK, Duration::from_millis(1500));
    }

    /// A closed window's successor waits for its own paint; the old timer doesn't show it early.
    #[test]
    fn a_rebuilt_window_waits_again() {
        let gate = MainReady::default();
        let Ask::Wait(old) = gate.ask() else {
            panic!("waits")
        };
        gate.closed();
        let Ask::Wait(new) = gate.ask() else {
            panic!("a new window waits")
        };
        assert!(!gate.timed_out(old), "the closed window's timer");
        assert!(gate.timed_out(new));
        gate.closed();
        assert!(matches!(gate.ask(), Ask::Wait(_)), "painted is per window");
    }

    /// The window's background is the UI's ground for the saved theme, and the colours follow
    /// tokens.css (a token change must change them too).
    #[test]
    fn the_window_ground_matches_the_ui() {
        use crate::settings::Theme;
        assert_eq!(ground(Theme::Light, false), LIGHT_GROUND);
        assert_eq!(ground(Theme::Dark, true), DARK_GROUND);
        assert_eq!(ground(Theme::System, true), LIGHT_GROUND);
        assert_eq!(ground(Theme::System, false), DARK_GROUND);
        let tokens = include_str!("../../ui/src/design/tokens.css");
        // The window opens on Daylight's sheet, the page's own colour.
        assert!(tokens.contains("--w-surface: oklch(0.997 0.005 95);"));
        assert!(tokens.contains("--w-surface: oklch(0.2 0.006 92);"));
        // The first paint, before any style loads, is the same.
        let page = include_str!("../../ui/index.html");
        assert!(page.contains("background: oklch(0.997 0.005 95);"));
        assert!(page.contains("background: oklch(0.2 0.006 92);"));
    }

    /// cl-e2e-L1: a window whose UI never speaks is rebuilt once, then the user is told; a window
    /// that spoke, or was closed meanwhile, is left alone.
    #[test]
    fn a_window_that_never_painted_is_rebuilt_once_then_reported() {
        let gate = MainReady::default();
        let Ask::Wait(first) = gate.ask() else {
            panic!("waits")
        };
        assert!(gate.timed_out(first), "shown anyway after the fallback");
        assert_eq!(gate.next_silence(first), Some(Silence::Rebuild));
        gate.closed();
        assert_eq!(gate.next_silence(first), None, "the closed window is gone");
        let Ask::Wait(second) = gate.ask() else {
            panic!("the rebuilt window waits for its own paint")
        };
        assert!(gate.timed_out(second));
        assert_eq!(
            gate.next_silence(second),
            Some(Silence::Tell),
            "rebuilt once already"
        );
        // The user's next open starts afresh: one rebuild again.
        gate.closed();
        let Ask::Wait(third) = gate.ask() else {
            panic!("waits")
        };
        assert_eq!(gate.next_silence(third), Some(Silence::Rebuild));
    }

    /// A window whose UI spoke, even late, is never rebuilt, and its next silence starts afresh.
    #[test]
    fn a_window_that_painted_late_is_left_alone() {
        let gate = MainReady::default();
        let Ask::Wait(round) = gate.ask() else {
            panic!("waits")
        };
        gate.timed_out(round);
        gate.painted();
        assert_eq!(gate.next_silence(round), None);
        assert!(SILENT_LIMIT > FALLBACK, "the watch starts after the show");
    }

    /// The UI may paint before anyone asks (a window built for a reason other than a show).
    #[test]
    fn painting_before_a_show_makes_the_show_immediate() {
        let gate = MainReady::default();
        assert!(gate.painted().is_none(), "nothing waited");
        assert_eq!(gate.ask(), Ask::Now);
    }
}
