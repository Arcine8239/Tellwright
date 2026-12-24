use crate::shortcut;
use log::info;
use tauri::{AppHandle, Manager};

// Re-export all utility modules for easy access
// pub use crate::audio_feedback::*;
pub use crate::tray::*;

/// Main window's opening and minimum page size, in logical pixels.
pub const MAIN_WINDOW_SIZE: (f64, f64) = (720.0, 600.0);

/// The biggest inner size a window with a frame of `frame` can have on a work area of `work` (all
/// logical pixels).
pub fn window_room(work: (f64, f64), frame: (f64, f64)) -> (f64, f64) {
    ((work.0 - frame.0).max(1.0), (work.1 - frame.1).max(1.0))
}

/// The main window's minimum inner size on a monitor whose work area is `work` with a window frame
/// of `frame` (both logical pixels): `min`, cut down to what fits (vc-hunt-L14).
pub fn fit_min_size(min: (f64, f64), work: (f64, f64), frame: (f64, f64)) -> (f64, f64) {
    let room = window_room(work, frame);
    (min.0.min(room.0), min.1.min(room.1))
}

/// What the main window takes when its monitor's fit (`fit_min_size`) is `fit`, logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Refit {
    /// The new minimum inner size.
    pub min: (f64, f64),
    /// A smaller inner size, when the window is bigger than its monitor holds.
    pub size: Option<(f64, f64)>,
}

/// The main window's refit on its monitor (vc-win-M2): `last` is the fit it has, `None` when it
/// was just built; `room` the biggest inner size its monitor holds (`window_room`); `inner` its
/// inner size; `held` whether it is maximized or minimized. `None` when the fit hasn't changed.
pub fn refit_main_window(
    last: Option<(f64, f64)>,
    fit: (f64, f64),
    room: (f64, f64),
    inner: (f64, f64),
    held: bool,
) -> Option<Refit> {
    if last == Some(fit) {
        return None;
    }
    // vb-opwin-M1: cut only what the monitor can't hold (never down to the minimum), and leave a
    // maximized or minimized window's size to Windows.
    let size = (!held && (inner.0 > room.0 || inner.1 > room.1))
        .then(|| (inner.0.min(room.0), inner.1.min(room.1)));
    Some(Refit { min: fit, size })
}

/// Title bar height in logical pixels (macOS draws it inside the inner size).
/// Call on the main thread.
#[cfg(target_os = "macos")]
pub fn measure_title_bar(window: &tauri::WebviewWindow) -> f64 {
    let Ok(ptr) = window.ns_window() else {
        return 0.0;
    };
    // SAFETY: `ns_window` is the live NSWindow behind `window`, and this runs
    // on the main thread.
    let ns_window = unsafe { &*(ptr as *const objc2_app_kit::NSWindow) };
    (ns_window.frame().size.height - ns_window.contentLayoutRect().size.height).max(0.0)
}

/// Centralized cancellation function that can be called from anywhere in the app.
/// Cancels the dictation session and updates UI state.
pub fn cancel_current_operation(app: &AppHandle) {
    info!("Initiating operation cancellation...");

    // Unregister the cancel shortcut asynchronously
    shortcut::unregister_cancel_shortcut(app);

    // Update tray icon
    set_tray_state(app, crate::tray::TrayIconState::Idle);

    // The dictation session cancels too (it inserts nothing).
    if let Some(d) = app.try_state::<crate::dictation::DictationState>() {
        d.send(crate::dictation::session::Input::Cancel);
    }

    info!("Operation cancellation completed - returned to idle state");
}

/// Check if using the Wayland display server protocol
#[cfg(target_os = "linux")]
pub fn is_wayland() -> bool {
    std::env::var("WAYLAND_DISPLAY").is_ok()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.to_lowercase() == "wayland")
            .unwrap_or(false)
}

/// Check if running on KDE Plasma desktop environment
#[cfg(target_os = "linux")]
pub fn is_kde_plasma() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|v| v.to_uppercase().contains("KDE"))
        .unwrap_or(false)
        || std::env::var("KDE_SESSION_VERSION").is_ok()
}

/// Check if running on KDE Plasma with Wayland
#[cfg(target_os = "linux")]
pub fn is_kde_wayland() -> bool {
    is_wayland() && is_kde_plasma()
}

/// Check if running on GNOME desktop environment
#[cfg(target_os = "linux")]
pub fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|v| v.to_uppercase().contains("GNOME"))
        .unwrap_or(false)
}

/// Check if running on GNOME with Wayland
#[cfg(target_os = "linux")]
pub fn is_gnome_wayland() -> bool {
    is_wayland() && is_gnome()
}

/// Returns true when the environment variable is set to a truthy value
/// (e.g. "1", "true", "yes", "on").
/// "0", "false", "no", "off" and empty string are treated as falsy (case-insensitive).
/// Returns false when the variable is not set.
pub fn env_flag_enabled(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        ),
        Err(_) => false,
    }
}

#[cfg(target_os = "linux")]
static GAMESCOPE_WSI_DISABLED_BY_WHISPER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Only set `DISABLE_GAMESCOPE_WSI` when the user hasn't set it (even to empty).
#[cfg(target_os = "linux")]
fn should_disable_gamescope_wsi(existing: Option<&std::ffi::OsStr>) -> bool {
    existing.is_none()
}

/// Disable the Gamescope WSI layer, which aborts during Vulkan device creation
/// on SteamOS (#2264). Whisper only uses Vulkan for compute, so it isn't needed.
#[cfg(target_os = "linux")]
pub fn disable_gamescope_wsi_layer() {
    let existing = std::env::var_os("DISABLE_GAMESCOPE_WSI");
    if should_disable_gamescope_wsi(existing.as_deref()) {
        std::env::set_var("DISABLE_GAMESCOPE_WSI", "1");
        GAMESCOPE_WSI_DISABLED_BY_WHISPER.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// True when [`disable_gamescope_wsi_layer`] set the variable itself.
#[cfg(target_os = "linux")]
pub fn gamescope_wsi_disabled_by_whisper() -> bool {
    GAMESCOPE_WSI_DISABLED_BY_WHISPER.load(std::sync::atomic::Ordering::Relaxed)
}

/// The `GDK_BACKEND` value requested through `WHISPER_GDK_BACKEND`, if any.
/// Empty or whitespace-only values count as unset.
#[cfg(target_os = "linux")]
fn requested_gdk_backend(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// Copy `WHISPER_GDK_BACKEND` into `GDK_BACKEND` when it is set.
///
/// The AppImage's `apprun-hooks/linuxdeploy-plugin-gtk.sh` unconditionally
/// runs `export GDK_BACKEND=x11` (a workaround for tauri-apps/tauri#8541) after
/// the user's environment, so `GDK_BACKEND=wayland ./Whisper.AppImage` never
/// reaches Whisper. The hook cannot overwrite a variable it does not know about,
/// so `WHISPER_GDK_BACKEND=wayland ./Whisper.AppImage` is the opt-in to native
/// Wayland (cjpais/Handy#1729, #2034). Must run before GTK initializes.
#[cfg(target_os = "linux")]
pub fn apply_whisper_gdk_backend() {
    let requested = std::env::var("WHISPER_GDK_BACKEND").ok();
    if let Some(backend) = requested_gdk_backend(requested.as_deref()) {
        std::env::set_var("GDK_BACKEND", backend);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// vc-hunt-L14: 720x600 can't fit a small screen at 125-150%, so the minimum is cut down to
    /// the work area (frame excluded), never below 1 px, and stands where there is room.
    #[test]
    fn main_window_minimum_fits_a_small_screen() {
        let frame = (16.0, 39.0);
        // 1366x768 at 150%: 911x491 logical, a 480 px tall work area above the taskbar.
        assert_eq!(
            fit_min_size(MAIN_WINDOW_SIZE, (911.0, 480.0), frame),
            (720.0, 441.0)
        );
        // 1024x768 at 150%: 683x480 logical.
        assert_eq!(
            fit_min_size(MAIN_WINDOW_SIZE, (683.0, 480.0), frame),
            (667.0, 441.0)
        );
        // 1920x1080 at 125%: room enough, the minimum stands.
        assert_eq!(
            fit_min_size(MAIN_WINDOW_SIZE, (1536.0, 824.0), frame),
            MAIN_WINDOW_SIZE
        );
        assert_eq!(
            fit_min_size(MAIN_WINDOW_SIZE, (10.0, 20.0), frame),
            (1.0, 1.0)
        );
    }

    /// vc-win-M2: the fit follows the main window to another monitor, not only where it was
    /// built: a smaller one cuts the minimum (and the window, if bigger), a bigger one gives the
    /// minimum back, and the same fit changes nothing.
    #[test]
    fn the_main_window_refits_on_a_smaller_monitor() {
        let small = (667.0, 441.0);
        let big = (2544.0, 1361.0);
        // Built on a big monitor: the minimum stands.
        assert_eq!(
            refit_main_window(None, MAIN_WINDOW_SIZE, big, MAIN_WINDOW_SIZE, false),
            Some(Refit {
                min: MAIN_WINDOW_SIZE,
                size: None
            })
        );
        // Moved to a 1024x768 monitor at 150%: the minimum and the window shrink to fit.
        assert_eq!(
            refit_main_window(Some(MAIN_WINDOW_SIZE), small, small, (900.0, 700.0), false),
            Some(Refit {
                min: small,
                size: Some(small)
            })
        );
        // Only the side that doesn't fit shrinks.
        assert_eq!(
            refit_main_window(Some(MAIN_WINDOW_SIZE), small, small, (600.0, 500.0), false),
            Some(Refit {
                min: small,
                size: Some((600.0, 441.0))
            })
        );
        // A move within the same monitor (Moved fires all through a drag): nothing.
        assert_eq!(
            refit_main_window(Some(small), small, small, (600.0, 441.0), false),
            None
        );
        // Back on the big monitor: the minimum comes back; the window isn't cut.
        assert_eq!(
            refit_main_window(Some(small), MAIN_WINDOW_SIZE, big, (667.0, 441.0), false),
            Some(Refit {
                min: MAIN_WINDOW_SIZE,
                size: None
            })
        );
    }

    /// vb-opwin-M1: a window the user enlarged or maximized is cut only to what its new monitor
    /// holds, never to the minimum, and a maximized or minimized one is never resized.
    #[test]
    fn vb_opwin_m1_a_refit_never_shrinks_a_window_below_what_fits() {
        // A 1366x768 laptop panel at 150%: too small for 720x600, but 895 wide fits.
        let panel = window_room((910.0, 472.0), (15.0, 31.0));
        assert_eq!(panel, (895.0, 441.0));
        let fit = fit_min_size(MAIN_WINDOW_SIZE, (910.0, 472.0), (15.0, 31.0));
        assert_eq!(fit, (720.0, 441.0));
        // Enlarged on the big monitor, dragged onto the panel: as wide as the panel holds.
        assert_eq!(
            refit_main_window(Some(MAIN_WINDOW_SIZE), fit, panel, (1200.0, 900.0), false),
            Some(Refit {
                min: fit,
                size: Some(panel)
            }),
            "cut to the work area, not to the minimum"
        );
        // 895 wide on the panel, moved to the big monitor: it keeps its width.
        let big = (2544.0, 1361.0);
        assert_eq!(
            refit_main_window(Some(fit), MAIN_WINDOW_SIZE, big, panel, false),
            Some(Refit {
                min: MAIN_WINDOW_SIZE,
                size: None
            }),
            "a bigger monitor never shrinks the window"
        );
        // Maximized or minimized: the minimum follows, the size is left to Windows.
        assert_eq!(
            refit_main_window(Some(MAIN_WINDOW_SIZE), fit, panel, (1200.0, 900.0), true),
            Some(Refit {
                min: fit,
                size: None
            }),
            "a maximized or minimized window is not resized"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gamescope_wsi_is_disabled_only_when_the_user_set_nothing() {
        use std::ffi::OsStr;
        assert!(should_disable_gamescope_wsi(None));
        assert!(!should_disable_gamescope_wsi(Some(OsStr::new("1"))));
        assert!(!should_disable_gamescope_wsi(Some(OsStr::new("0"))));
        assert!(!should_disable_gamescope_wsi(Some(OsStr::new(""))));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn requested_gdk_backend_ignores_unset_and_blank() {
        assert_eq!(requested_gdk_backend(None), None);
        assert_eq!(requested_gdk_backend(Some("")), None);
        assert_eq!(requested_gdk_backend(Some("  ")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn requested_gdk_backend_keeps_the_value() {
        assert_eq!(requested_gdk_backend(Some("wayland")), Some("wayland"));
        assert_eq!(requested_gdk_backend(Some(" x11 ")), Some("x11"));
        assert_eq!(
            requested_gdk_backend(Some("wayland,x11")),
            Some("wayland,x11")
        );
    }

    #[test]
    #[serial_test::serial]
    fn env_flag_enabled_true_for_truthy_values() {
        for value in ["1", "true", "TRUE", "yes", "on", " 1 "] {
            std::env::set_var("WHISPER_TEST_FLAG_TRUTHY", value);
            assert!(env_flag_enabled("WHISPER_TEST_FLAG_TRUTHY"), "{value:?}");
        }
        std::env::remove_var("WHISPER_TEST_FLAG_TRUTHY");
    }

    #[test]
    #[serial_test::serial]
    fn env_flag_enabled_false_for_falsy_or_unset() {
        assert!(!env_flag_enabled("WHISPER_TEST_FLAG_UNSET"));

        for value in ["0", "false", "FALSE", "no", "off", ""] {
            std::env::set_var("WHISPER_TEST_FLAG_FALSY", value);
            assert!(!env_flag_enabled("WHISPER_TEST_FLAG_FALSY"), "{value:?}");
        }
        std::env::remove_var("WHISPER_TEST_FLAG_FALSY");
    }
}
