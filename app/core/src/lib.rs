pub mod agent;
pub mod agent_notify;
pub mod ai_config;
pub mod audio;
mod audio_feedback;
pub mod audio_toolkit;
mod autostart;
mod chinese_script;
pub mod cli;
mod clipboard;
pub mod clock;
mod commands;
pub mod dictation;
pub mod input;
pub mod ipc;
mod legacy_data;
pub mod listener;
mod main_ready;
pub mod meeting;
mod memory;
pub mod models_download;
mod notices;
pub mod portable;
mod remote_image;
pub mod sched;
mod secure_input;
mod settings;
mod shortcut;
mod signal_handle;
pub mod store;
pub mod supervisor;
#[cfg(windows)]
pub mod supervisor_spawner;
mod system_languages;
#[cfg(feature = "desktop-tests")]
mod test_audio;
#[cfg(feature = "desktop-tests")]
mod test_control;
mod tray;
// The tray's labels are English for now (docs/design/tray.md); the generated translations stay
// for when they're translated again (VB L10).
#[allow(dead_code)]
mod tray_i18n;
mod tray_menu;
mod trial;
mod utils;
pub mod windows;
pub mod workmode;

pub use cli::CliArgs;
#[cfg(debug_assertions)]
use specta_typescript::{BigIntExportBehavior, Typescript};
#[cfg(target_os = "linux")]
pub use utils::apply_whisper_gdk_backend;
pub use utils::env_flag_enabled;
#[cfg(target_os = "linux")]
pub use utils::{disable_gamescope_wsi_layer, gamescope_wsi_disabled_by_whisper};

use env_filter::Builder as EnvFilterBuilder;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use tauri::image::Image;

use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_log::{Builder as LogBuilder, RotationStrategy, Target, TargetKind};

use crate::settings::get_settings;

// Global atomic to store the file log level filter
// We use u8 to store the log::LevelFilter as a number
pub static FILE_LOG_LEVEL: AtomicU8 = AtomicU8::new(log::LevelFilter::Debug as u8);

/// When `true`, log records are also forwarded to the webview via the
/// `log://log` event for the debug panel's live log viewer. Gated on debug
/// mode — the live log viewer is its only consumer and only exists in debug
/// mode — so normal runs never broadcast log records (which can include file
/// paths or transcribed text) onto the frontend event bus. Synced at startup
/// and whenever debug mode is toggled (see `shortcut::change_debug_mode_setting`).
pub static WEBVIEW_LOG_STREAMING: AtomicBool = AtomicBool::new(false);

fn level_filter_from_u8(value: u8) -> log::LevelFilter {
    match value {
        0 => log::LevelFilter::Off,
        1 => log::LevelFilter::Error,
        2 => log::LevelFilter::Warn,
        3 => log::LevelFilter::Info,
        4 => log::LevelFilter::Debug,
        5 => log::LevelFilter::Trace,
        _ => log::LevelFilter::Trace,
    }
}

fn build_console_filter() -> env_filter::Filter {
    let mut builder = EnvFilterBuilder::new();

    match std::env::var("RUST_LOG") {
        Ok(spec) if !spec.trim().is_empty() => {
            if let Err(err) = builder.try_parse(&spec) {
                log::warn!(
                    "Ignoring invalid RUST_LOG value '{}': {}. Falling back to info-level console logging",
                    spec,
                    err
                );
                builder.filter_level(log::LevelFilter::Info);
            }
        }
        _ => {
            builder.filter_level(log::LevelFilter::Info);
        }
    }

    builder.build()
}

/// The fit the main window has now (vc-win-M2); `None` until it is built.
#[cfg(not(target_os = "macos"))]
static MAIN_FIT: std::sync::Mutex<Option<(f64, f64)>> = std::sync::Mutex::new(None);

/// Whether a refit of the main window is on its way (one at a time through a drag).
#[cfg(not(target_os = "macos"))]
static MAIN_REFIT_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_os = "macos"))]
fn main_fit() -> std::sync::MutexGuard<'static, Option<(f64, f64)>> {
    MAIN_FIT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Fits the main window's minimum to its monitor's work area, frame excluded, in logical pixels,
/// when that fit differs from the one it has (vc-hunt-L14, vc-win-M2), and cuts a size the monitor
/// can't hold, unless it is maximized or minimized (vb-opwin-M1). Centres it if `center` and it
/// was cut.
#[cfg(not(target_os = "macos"))]
fn fit_main_window(window: &tauri::WebviewWindow, center: bool) {
    let (Ok(Some(monitor)), Ok(outer), Ok(inner)) = (
        window.current_monitor(),
        window.outer_size(),
        window.inner_size(),
    ) else {
        return;
    };
    let scale = monitor.scale_factor();
    let work = monitor.work_area().size.to_logical::<f64>(scale);
    let frame = (
        f64::from(outer.width.saturating_sub(inner.width)) / scale,
        f64::from(outer.height.saturating_sub(inner.height)) / scale,
    );
    let fit = utils::fit_min_size(utils::MAIN_WINDOW_SIZE, (work.width, work.height), frame);
    let room = utils::window_room((work.width, work.height), frame);
    let held = window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false);
    let now = inner.to_logical::<f64>(scale);
    let refit = {
        let mut last = main_fit();
        let refit = utils::refit_main_window(*last, fit, room, (now.width, now.height), held);
        if refit.is_some() {
            *last = Some(fit);
        }
        refit
    };
    let Some(refit) = refit else {
        return;
    };
    let _ = window.set_min_size(Some(tauri::LogicalSize::new(refit.min.0, refit.min.1)));
    if let Some(size) = refit.size {
        let _ = window.set_size(tauri::LogicalSize::new(size.0, size.1));
        if center {
            let _ = window.center();
        }
    }
}

/// Builds the main window from its config (D1-WINDOWS: on demand, never at startup).
fn build_main_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    // Create main window programmatically so we can set data_directory
    // (WebView2 data under the app's data folder, never %LOCALAPPDATA%\local.whisper.app).
    let mut win_builder =
        tauri::WebviewWindowBuilder::from_config(app, &window_config(app, "main"))?
            .on_new_window(|url, _| crate::windows::new_window_policy(url))
            // A-a: any frame before the UI paints is the UI's own ground, not black.
            .background_color({
                let (r, g, b) =
                    main_ready::ground(get_settings(app).theme, main_ready::system_light());
                tauri::window::Color(r, g, b, 255)
            })
            .inner_size(utils::MAIN_WINDOW_SIZE.0, utils::MAIN_WINDOW_SIZE.1)
            .min_inner_size(utils::MAIN_WINDOW_SIZE.0, utils::MAIN_WINDOW_SIZE.1);

    if let Some(data_dir) = portable::data_dir() {
        win_builder = win_builder.data_directory(data_dir.join("webview"));
    }

    let main_window = win_builder.build()?;

    // A small screen at 125-150% can't hold the 720x600 minimum: cut it down to the work area of
    // the window's monitor, frame excluded, in logical pixels (vc-hunt-L14), and again whenever
    // the window moves to a monitor with another fit (vc-win-M2).
    #[cfg(not(target_os = "macos"))]
    {
        *main_fit() = None;
        fit_main_window(&main_window, true);
        let handle = app.clone();
        main_window.on_window_event(move |e| {
            if !matches!(
                e,
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::ScaleFactorChanged { .. }
            ) {
                return;
            }
            // Moved comes all through a drag: one refit at a time, off the event loop, once
            // Windows has applied a scale change.
            if MAIN_REFIT_PENDING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let app = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(150));
                MAIN_REFIT_PENDING.store(false, std::sync::atomic::Ordering::SeqCst);
                if let Some(window) = app.get_webview_window("main") {
                    fit_main_window(&window, false);
                }
            });
        });
    }

    // macOS draws the title bar inside the inner size; grow the window to fit it.
    #[cfg(target_os = "macos")]
    {
        let bar = utils::measure_title_bar(&main_window);
        if bar > 0.0 {
            let (width, height) = utils::MAIN_WINDOW_SIZE;
            let size = tauri::LogicalSize::new(width, height + bar);
            let _ = main_window.set_min_size(Some(size));
            let _ = main_window.set_size(size);
            let _ = main_window.center();
        }
    }

    // Disable WebView2 browser accelerators (F5, F6, Ctrl+F, F12, ...).
    // A settings window has no use for them, and pressing F6 while
    // recording a shortcut was reported to turn the whole window white
    // (cjpais/Handy#1940), likely by triggering WebView2 focus cycling.
    // DevTools stays enabled; only the F12 accelerator is lost.
    #[cfg(target_os = "windows")]
    {
        let _ = main_window.with_webview(|webview| unsafe {
            use ::windows::core::Interface;
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;

            let result = webview
                .controller()
                .CoreWebView2()
                .and_then(|core| core.Settings())
                .and_then(|settings| settings.cast::<ICoreWebView2Settings3>())
                .and_then(|settings| settings.SetAreBrowserAcceleratorKeysEnabled(false));

            if let Err(error) = result {
                log::warn!("Failed to disable WebView2 browser accelerators: {error}");
            }
        });
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    shortcut::apply_window_theme(app, get_settings(app).theme);

    Ok(main_window)
}

/// Shows, restores and focuses the main window.
fn reveal_main_window(app: &AppHandle, main_window: &tauri::WebviewWindow) {
    if let Err(e) = main_window.unminimize() {
        log::error!("Failed to unminimize webview window: {}", e);
    }
    if let Err(e) = main_window.show() {
        log::error!("Failed to show webview window: {}", e);
    }
    windows::bring_forward(app, main_window);
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = app.set_activation_policy(tauri::ActivationPolicy::Regular) {
            log::error!("Failed to set activation policy to Regular: {}", e);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// `reveal_main_window` from any thread, if the main window still exists.
fn reveal_on_main_thread(app: &AppHandle) {
    let h = app.clone();
    let queued = app.run_on_main_thread(move || {
        if let Some(w) = h.get_webview_window("main") {
            reveal_main_window(&h, &w);
        }
    });
    if let Err(e) = queued {
        log::error!("main window: showing it failed: {e}");
    }
}

/// cl-e2e-L1: a window shown without the UI's word that stays quiet for `SILENT_LIMIT` is dead (a
/// relaunch seconds after a kill can find WebView2's data folder still in use: "failed to create
/// webview ... The requested resource is in use", then a blank window). Close it and build a new one
/// once; if that stays quiet too, say what happened instead of leaving a blank window. Runs on the
/// show's fallback thread, after the window was shown.
fn watch_for_a_dead_window(app: &AppHandle, round: u64) {
    std::thread::sleep(main_ready::SILENT_LIMIT.saturating_sub(main_ready::FALLBACK));
    let Some(gate) = app.try_state::<main_ready::MainReady>() else {
        return;
    };
    match gate.next_silence(round) {
        None => {}
        Some(main_ready::Silence::Rebuild) => {
            log::warn!("main window: the UI never spoke; closing it and building a new one");
            let h = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(w) = h.get_webview_window("main") {
                    let _ = w.destroy();
                }
            });
            // The old webview's processes need a moment to let go of the data folder.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let h = app.clone();
            let _ = app.run_on_main_thread(move || show_main_window(&h));
        }
        Some(main_ready::Silence::Tell) => {
            log::error!("main window: the UI never spoke after a rebuild; telling the user");
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            app.dialog()
                .message(
                    "Tellwright's window could not open: its web view did not start. Close Tellwright \
                     from the tray icon, wait a few seconds and open it again.",
                )
                .title("Tellwright")
                .kind(MessageDialogKind::Error)
                .show(|_| {});
        }
    }
}

fn show_main_window(app: &AppHandle) {
    let existing = app.get_webview_window("main");
    let main_window = match existing {
        Some(w) => Some(w),
        None => match build_main_window(app) {
            Ok(w) => Some(w),
            Err(e) => {
                log::error!("Failed to build the main window: {e}");
                None
            }
        },
    };
    if let Some(main_window) = main_window {
        // A-a: a window whose UI hasn't painted stays hidden until it has (main_window_ready),
        // or until main_ready::FALLBACK, so the tray never opens a blank dark frame.
        let Some(gate) = app.try_state::<main_ready::MainReady>() else {
            reveal_main_window(app, &main_window);
            return;
        };
        match gate.ask() {
            main_ready::Ask::Now => reveal_main_window(app, &main_window),
            main_ready::Ask::Waiting => {}
            main_ready::Ask::Wait(round) => {
                let h = app.clone();
                let spawned = std::thread::Builder::new()
                    .name("main-window-fallback".into())
                    .spawn(move || {
                        std::thread::sleep(main_ready::FALLBACK);
                        if h.state::<main_ready::MainReady>().timed_out(round) {
                            log::info!("main window: no paint from the UI in time; showing it");
                            reveal_on_main_thread(&h);
                        }
                        watch_for_a_dead_window(&h, round);
                    });
                if let Err(e) = spawned {
                    log::warn!("main window: the show fallback didn't start ({e}); showing now");
                    gate.timed_out(round);
                    reveal_main_window(app, &main_window);
                }
            }
        }
        return;
    }

    let webview_labels = app.webview_windows().keys().cloned().collect::<Vec<_>>();
    log::error!(
        "Main window not found. Webview labels: {:?}",
        webview_labels
    );
}

/// Choose the macOS activation policy the process *launches* with.
///
/// Must run between `build()` and `run()`: that is the only point where
/// `App::set_activation_policy` sets tao's initial policy, which
/// `applicationDidFinishLaunching` then applies directly. Calling the
/// `AppHandle` variant from `setup` (which Tauri runs on `RunEvent::Ready`,
/// i.e. after launch) is instead a runtime Regular → Accessory demotion of an
/// already-activated foreground app — the transition Apple documents as
/// unreliable, and what left a Dock icon behind for start-hidden and
/// login-item launches on macOS 26+ (#1787). Launching as Accessory avoids the
/// transition entirely; showing the window later promotes to Regular, which is
/// the supported direction.
///
/// Mirrors the show-window decision in `setup`: the app launches without a
/// Dock icon only when it will start hidden (setting or `--start-hidden`) AND a
/// tray icon is available (setting and not `--no-tray`). With no tray the Dock
/// icon stays as the only way back into the app (#903).
#[cfg(target_os = "macos")]
fn apply_startup_activation_policy(app: &mut tauri::App) {
    let cli_args = app.state::<CliArgs>().inner().clone();
    let settings = settings::get_settings(app.handle());

    let should_hide = settings.starts_hidden(cli_args.start_hidden);
    let tray_available = settings.show_tray_icon && !cli_args.no_tray;

    if should_hide && tray_available {
        log::info!("Starting hidden with tray available: launching as Accessory (no Dock icon)");
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

fn initialize_core_logic(app_handle: &AppHandle) {
    // Note: Enigo (keyboard/mouse simulation) is NOT initialized here.
    // The frontend is responsible for calling the `initialize_enigo` command
    // after onboarding completes. This avoids triggering permission dialogs
    // on macOS before the user is ready.

    // Handy's audio recorder is gone (t6 legacy-audio): dictation opens the mic itself, only while
    // a dictation is open. The old speech engine and its model manager are gone too (d149).
    app_handle.manage(tray::TrayState::new());
    app_handle.manage(tray::MainSectionState::default());

    // Handy's dictation history (history.db, recordings/*.wav) on an upgraded install is logged
    // (counts and sizes) and left alone: deleting it is the user's call (CoS ruling on VB F1). Off
    // this thread, since a long history is many files.
    if let Ok(data_dir) = crate::portable::app_data_dir(app_handle) {
        let _ = std::thread::Builder::new()
            .name("legacy-data-report".into())
            .spawn(move || {
                legacy_data::report_old_history(&data_dir);
                // d191: and the earlier builds' folder (never in portable mode).
                if let Some(earlier) = legacy_data::earlier_dir() {
                    legacy_data::report_old_history(&earlier);
                }
            });
    }

    // Note: Shortcuts are NOT initialized here.
    // The frontend is responsible for calling the `initialize_shortcuts` command
    // after permissions are confirmed (on macOS) or after onboarding completes.
    // This matches the pattern used for Enigo initialization.

    // Set up signal handlers for toggling transcription. On Linux, SIGUSR1 is
    // deliberately not handled — it belongs to WebKitGTK's garbage collector
    // (#1660) — see signal_handle.rs.
    #[cfg(unix)]
    signal_handle::setup_signal_handler(app_handle.clone());

    // The macOS activation policy for a start-hidden launch is applied before
    // the event loop runs (see `apply_startup_activation_policy`), not here:
    // by the time `setup` runs the app has already launched as a Regular
    // (Dock) app, and demoting it at runtime is unreliable (#1787).

    // Get the current theme to set the appropriate initial icon
    let initial_theme = tray::get_current_theme(app_handle);

    // Choose the appropriate initial icon based on theme
    let initial_icon_path = tray::get_icon_path(initial_theme, "off-none");

    let mut tray_builder = TrayIconBuilder::with_id("whisper")
        .icon(
            Image::from_path(
                app_handle
                    .path()
                    .resolve(initial_icon_path, tauri::path::BaseDirectory::Resource)
                    .unwrap(),
            )
            .unwrap(),
        )
        .tooltip(tray::tray_tooltip())
        .icon_as_template(true);

    // Windows notification-area convention: left click opens the app, right click
    // shows the menu. Elsewhere (macOS menu bar, Linux) the menu stays on left click.
    #[cfg(target_os = "windows")]
    {
        tray_builder = tray_builder
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
                let opens_window = matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if opens_window {
                    show_main_window(tray.app_handle());
                }
            });
    }
    #[cfg(not(target_os = "windows"))]
    {
        tray_builder = tray_builder.show_menu_on_left_click(true);
    }

    let tray = tray_builder
        .on_menu_event(|app, event| match event.id.as_ref() {
            // The tray's ids and labels: docs/design/tray.md.
            id @ ("open" | "settings") => {
                if let Some(section) = tray_menu::main_section(id, None) {
                    tray::open_main_section(app, section);
                }
            }
            "work_mode_on" | "work_mode_off" | "work_mode_cancel" => {
                // Off a thread: the activate hooks start the models and must not block the menu.
                let on = event.id.as_ref() == "work_mode_on";
                workmode::off_thread(&app.state::<workmode::WorkMode>(), move |wm| {
                    if on {
                        wm.activate()
                    } else {
                        wm.deactivate()
                    }
                });
            }
            "notice" => {
                let code = notices::tray_headline(app).map(|n| n.code);
                let target = code.and_then(tray_menu::notice_target);
                // Whisper's own page for the notice: Models for a model, else the dashboard.
                let page = tray_menu::main_section("notice", code).unwrap_or("dashboard");
                match target {
                    Some(url) => {
                        use tauri_plugin_opener::OpenerExt;
                        if let Err(e) = app.opener().open_url(url, None::<&str>) {
                            log::warn!("opening {url}: {e}");
                            tray::open_main_section(app, page);
                        }
                    }
                    None => tray::open_main_section(app, page),
                }
            }
            // vc-hunt-M3: a meeting error's line opens the Meetings tab, where it is; it is seen.
            tray_menu::MEETING_ERROR => {
                tray::meeting_error_seen(app, None);
                if let Some(section) = tray_menu::main_section(tray_menu::MEETING_ERROR, None) {
                    tray::open_main_section(app, section);
                }
            }
            "copy_last" => tray::copy_last_dictation(app),
            // KD-L1: only ever turns keeping dictations off (and deletes them).
            tray_menu::KEEP_DICTATIONS_OFF => crate::ipc::settings::keep_dictations_turn_off(app),
            "dictate_cancel" => {
                app.state::<dictation::DictationState>()
                    .send(dictation::session::Input::Cancel);
            }
            // The agent's items open its page (t6-24: their raw event had no listener).
            // t6-32 (decision 71): Stop all from the tray.
            "agent_stop_all" => agent::stop_all_from(app),
            id @ ("agent" | "agent_requests") => {
                tray::open_main_section(app, agent::tray_page(id).unwrap_or(agent::PAGE));
            }
            // Feature actions go out as one raw event for the features to act on (D1-FLOW owns
            // dictate, t7 meeting and meeting_flag).
            id @ ("dictate" | "meeting" | "meeting_flag") => {
                let _ = app.emit("tray-action", id);
            }
            // vb-hunt-cr-M2: the exit puts the meetings away first (`RunEvent::ExitRequested`).
            "quit" => app.exit(0),
            id if id.starts_with("mic:") => {
                let name = id.strip_prefix("mic:").unwrap_or_default();
                let mut s = settings::get_settings(app);
                s.selected_microphone = (name != "default").then(|| name.to_string());
                settings::write_settings(app, s);
                tray::rebuild_tray_menu(app);
                commands::audio::tell_mic_changed(app);
            }
            _ => {}
        })
        .build(app_handle)
        .unwrap();
    app_handle.manage(tray);

    // Initialize tray menu with idle state
    tray::update_tray_menu(app_handle);

    // Apply show_tray_icon setting
    let settings = settings::get_settings(app_handle);
    if !settings.show_tray_icon {
        tray::set_tray_visibility(app_handle, false);
    }

    // Autostart (vc-hunt-M6): a start reads the OS login entry into the setting, so the switch
    // shows what the OS will do, and never writes the entry: turning Whisper off in Task Manager >
    // Startup apps holds. Only the switch writes it (`change_autostart_setting`).
    let shown = autostart::autostart_at_start(app_handle, settings.autostart_enabled);
    if shown != settings.autostart_enabled {
        let mut current = settings::get_settings(app_handle);
        current.autostart_enabled = shown;
        settings::write_settings(app_handle, current);
    }

    // No window at startup (D1-WINDOWS). Handy's recording overlay is no longer pre-created: its
    // shortcuts are switched off (D1-INPUT Step 0) and D1-FLOW removes that pipeline.
}

#[tauri::command]
#[specta::specta]
fn show_main_window_command(app: AppHandle) -> Result<(), String> {
    show_main_window(&app);
    Ok(())
}

/// A-a: the main window's UI has rendered its first screen (called once, after React's first
/// commit; not from an animation frame, which a hidden WebView2 page never runs: VB A-a M1). A show
/// waiting for it happens now; later calls (a reload in development) do nothing.
#[tauri::command]
#[specta::specta]
fn main_window_ready(window: tauri::WebviewWindow) -> Result<(), String> {
    // Only the main window's own page counts (VB A-a low, as overlay_ready): another page can't
    // show main early.
    if window.label() != "main" {
        log::warn!("main_window_ready from {:?} ignored", window.label());
        return Ok(());
    }
    let app = window.app_handle().clone();
    let waited = app
        .try_state::<main_ready::MainReady>()
        .and_then(|gate| gate.painted());
    if let Some(waited) = waited {
        log::info!(
            "main window: the UI was ready {} ms after the show",
            waited.as_millis()
        );
        reveal_on_main_thread(&app);
    }
    Ok(())
}

/// A window declared in tauri.conf.json (`create: false`), for building it from its declaration.
pub(crate) fn window_config<R: tauri::Runtime, M: Manager<R>>(
    app: &M,
    label: &str,
) -> tauri::utils::config::WindowConfig {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == label)
        .cloned()
        .unwrap_or_else(|| panic!("window {label} is not declared in tauri.conf.json"))
}

/// Registers every feature's managed state once, at startup, so feature cards fill these structs
/// and never edit this file.
fn manage_feature_state<R: tauri::Runtime, M: Manager<R>>(app: &M) {
    let handle = app.app_handle().clone();
    app.manage(workmode::WorkMode::new(
        Arc::new(clock::SystemClock),
        // The work prompt too waits for a new overlay page (t6-21).
        move |e: ipc::dictation::OverlayEvent| crate::windows::overlay_gate::emit(&handle, e),
    ));
    app.manage(sched::SchedulerState::default());
    app.manage(workmode::ModelsStatus::default());
    app.manage(audio::mic::MicTest::default());
    app.manage(store::StoreState::default());
    app.manage(dictation::DictationState::default());
    app.manage(meeting::MeetingState);
    app.manage(listener::ListenerState::default());
    app.manage(agent::AgentState::default());
    app.manage(ipc::download::Downloads::default());
}

/// D1-RUNTIME: opens the database (and the scheduler over it), re-indexes the notes, closes the
/// feature windows when work mode turns off, keeps the tray in step, and runs the minute ticker that
/// turns idle work mode off and ticks the scheduler (only while work mode is on).
fn start_runtime(app: &AppHandle) {
    let data = store::user_data_dir();
    // d202: `<exe>\Data\docs` in a portable copy.
    let docs = store::user_docs_dir();
    match store::db::Db::open(&data, &docs) {
        Ok(db) => {
            let sched = sched::Scheduler::new(Arc::new(clock::SystemClock), db.clone());
            let _ = app.state::<sched::SchedulerState>().0.set(sched);
            let _ = app.state::<store::StoreState>().0.set(db.clone());
            // d237: the meeting extension's port opens at start only if the user had paired it.
            // On its own thread: it reads whisper.db (d197).
            {
                let app = app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = listener::sync(&app) {
                        log::warn!("the meeting extension isn't listening: {e:#}");
                    }
                });
            }
            // Where each AI feature runs: the saved choices and the user's yeses. On its own thread: it
            // reads whisper.db (d197) and may start the text models' setup.
            {
                let (app, db) = (app.clone(), db.clone());
                std::thread::spawn(move || ai_config::start(&app, &db));
            }
            // The word list (t10 W1): the old custom words come in once, and unused words fade
            // back to suggested. Only counts are logged, never a word.
            let custom = settings::get_settings(app).custom_words;
            let now = chrono::Utc::now();
            match db
                .words_import(&custom, now)
                .and_then(|added| Ok((added, db.words_fade(now)?)))
            {
                Ok((0, 0)) => {}
                Ok((added, faded)) => {
                    log::info!("words: {added} imported from custom words, {faded} faded")
                }
                Err(e) => log::warn!("words upkeep: {e:#}"),
            }
            // d168's one-time check with the d217/d221/d222 rules (d225): the English rules
            // Whisper learned by itself before vb-hunt-w-H1 are switched off, with one notice that
            // says how many and opens the Words screen. On its own thread, so nothing at start and
            // no paste waits for it (d197); a failed run (say the database stayed locked) leaves no
            // marker and runs at the next start. Only the count is logged.
            {
                let db = db.clone();
                let app = app.clone();
                std::thread::spawn(move || match db.words_check_real_pairs() {
                    Ok(0) => {}
                    Ok(n) => {
                        log::info!("words: {n} learned corrections switched off (d225)");
                        notices::raise(
                            &app,
                            notices::Notice::new(
                                notices::NoticeCode::LearnedWordsPaused,
                                notices::NoticeSource::Words,
                            )
                            .with_detail(n.to_string()),
                        );
                    }
                    Err(e) => log::warn!("words: learned corrections not checked: {e:#}"),
                });
            }
            match ipc::settings::idle_choice(&db).and_then(|c| ipc::settings::idle_from(&c)) {
                Ok(after) => app.state::<workmode::WorkMode>().set_idle(after),
                Err(e) => log::warn!("work mode idle setting: {e:#}"),
            }
            // The user's own Markdown folder, unless the environment overrides it (tests).
            // A chosen folder that isn't there now (a removable or network drive) is not used:
            // the rules would read as empty (VC L-i). The default stays until it's back.
            if std::env::var_os("WHISPER_DOCS_DIR").is_none() {
                if let Ok(Some(chosen)) = db.setting(ipc::settings::DOCS_KEY) {
                    let chosen = std::path::Path::new(&chosen);
                    // d202 condition 1: a folder the user chose wins, portable or not.
                    if store::notes_folder_in_use(Some(chosen), db.docs()) == chosen {
                        db.set_docs(chosen);
                    } else {
                        log::warn!(
                            "the chosen notes folder {} is missing; using the default for now",
                            chosen.display()
                        );
                    }
                }
            }
            // The notes folder now in use, for the uninstaller's page (nsis/hooks.nsh).
            store::record_notes_folder(&data, &db.docs());
            // d200, d202: in a portable copy, on a thread of its own, not this one. Its notes folder
            // (`<exe>\Data\docs`, unless the user chose one) must take writes, or the user is told:
            // nothing falls back to this PC's user folder (d202 condition 4). And the user is told,
            // once, of meetings in this PC's Whisper folder and its notes folder, which are only
            // read (`meeting::host`).
            if portable::is_portable() {
                let (db, app, here) = (db.clone(), app.clone(), data.clone());
                let spawned = std::thread::Builder::new()
                    .name("portable-checks".into())
                    .spawn(move || {
                        let docs = db.docs();
                        if docs == store::user_docs_dir() {
                            if let Err(why) = store::notes_folder_writable(&docs) {
                                log::error!(
                                    "portable: the notes folder {} can't be written to: {why}",
                                    docs.display()
                                );
                                notices::raise_without_overlay(
                                    &app,
                                    notices::portable_notes_unwritable_notice(&docs, &why),
                                );
                            }
                        }
                        meeting::host::look(
                            trial::is_trial(),
                            &db,
                            &here,
                            &docs,
                            meeting::host::host_folder,
                            meeting::host::host_notes_folder,
                            |host, notes| {
                                notices::raise_without_overlay(
                                    &app,
                                    notices::portable_host_meetings_notice(host, notes),
                                )
                            },
                        );
                    });
                if let Err(e) = spawned {
                    log::warn!("portable: the check of this PC's Whisper folder didn't start: {e}");
                }
            }
        }
        Err(e) => log::error!("the database did not open in {}: {e:#}", data.display()),
    }

    // Nothing of the runtime runs while work mode is off (only the tray and the hotkey thread):
    // the minute ticker starts on activate and stops on deactivate, and the notes are indexed on
    // the first activate, not at startup (VB GC).
    static TICKER_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static INDEXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering as AtomicOrdering;

    let wm = app.state::<workmode::WorkMode>().inner().clone();
    // The UI hears every work-mode change too, as the raw `work-mode` event. A change to Off
    // after a failed start carries `error` (t9-vf-82: "Couldn't turn on work mode").
    // The tray follows every change too (VC R2-H1: syncing from an activate hook left it on
    // "Loading models…"), and the notes are indexed the first time work mode is really On.
    let handle = app.clone();
    let wm_for_ui = wm.clone();
    wm.on_change(move |state, cause| {
        let error = match state {
            workmode::WmState::Off => wm_for_ui.last_error(),
            _ => None,
        };
        let _ = handle.emit(
            "work-mode",
            serde_json::json!({ "state": format!("{state:?}"), "cause": cause, "error": error }),
        );
        tray::update_tray_menu(&handle);
        if state == workmode::WmState::On && !INDEXED.swap(true, AtomicOrdering::AcqRel) {
            if let Some(db) = handle.state::<store::StoreState>().0.get().cloned() {
                let _ = std::thread::Builder::new()
                    .name("notes-index".into())
                    .spawn(move || {
                        if let Err(e) = store::markdown::reindex(&db, &db.docs()) {
                            log::warn!("notes index: {e:#}");
                        }
                    });
            }
        }
    });
    // t7-9: meeting summaries run only with work mode on (an Off queues them, the next On writes
    // them). Loading changes nothing: the On that follows it, or the Off of a failed start, does.
    // d197 (VC's point 3): on the relay's own thread, in order, never on the thread that changed
    // work mode (an async command's worker, the main thread here at the start): the meetings'
    // change writes whisper.db, and the first one opens it.
    let handle = app.clone();
    let relay = std::sync::Arc::new(meeting::WorkModeRelay::new(
        move |on| match meeting::service(&handle) {
            Ok(m) => {
                if let Err(e) = m.work_mode_changed(on) {
                    log::warn!("meeting summaries: work mode on={on} not applied: {e:#}");
                }
            }
            Err(e) => log::warn!("meeting summaries: no meetings service: {e:#}"),
        },
    ));
    let hook = relay.clone();
    wm.on_change(move |state, _| {
        let on = match state {
            workmode::WmState::On => true,
            workmode::WmState::Off => false,
            workmode::WmState::Loading => return,
        };
        hook.changed(on);
    });
    // Already on by the time this is registered: the meetings service hears that too, so summaries
    // queued before a restart are written (VB H1).
    if wm.state() == workmode::WmState::On {
        relay.changed(true);
    }
    let handle = app.clone();
    wm.on_activate(move || {
        let gen = TICKER_GEN.fetch_add(1, AtomicOrdering::AcqRel) + 1;
        let h = handle.clone();
        let _ = std::thread::Builder::new()
            .name("work-mode-ticker".into())
            .spawn(move || 'run: loop {
                for _ in 0..60 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    if TICKER_GEN.load(AtomicOrdering::Acquire) != gen {
                        break 'run;
                    }
                }
                let wm = h.state::<workmode::WorkMode>();
                workmode::ticker_step(&wm, || {
                    if let Some(s) = h.state::<sched::SchedulerState>().0.get() {
                        s.tick();
                    }
                });
                // The tray's "turns off at" time and meeting minutes move on (VC L-l).
                tray::update_tray_menu(&h);
            });
    });
    let handle = app.clone();
    wm.on_deactivate(move || {
        TICKER_GEN.fetch_add(1, AtomicOrdering::AcqRel);
        // Every feature window goes; the app window stays (the user opened it).
        for (label, w) in handle.webview_windows() {
            if label != "main" {
                if let Err(e) = w.destroy() {
                    log::warn!("work mode off: closing {label}: {e}");
                }
            }
        }
    });
}

/// Whether this process is a desktop-suite copy of the app (`WHISPER_TEST_INSTANCE=1`). Only a
/// build with the `desktop-tests` feature (the desktop suite's) honours the switch: in any other
/// build, a release included, it is compiled to `false` and the variable is ignored.
fn test_instance(env: Option<&str>) -> bool {
    cfg!(feature = "desktop-tests") && env == Some("1")
}

/// `test_instance` for this process (`WHISPER_TEST_INSTANCE`).
pub(crate) fn is_test_instance() -> bool {
    test_instance(std::env::var("WHISPER_TEST_INSTANCE").ok().as_deref())
}

/// Whether a desktop-suite copy of the app turns work mode on at startup
/// (`WHISPER_TEST_WORK_MODE=on`, SM-VERIFY's whole-app memory check). Honoured only in a test
/// instance of a `desktop-tests` build; in any other build it is compiled to `false`. It goes
/// through work mode's own activate, as the tray's "Work mode on" does: the speech model and the
/// dictation model load, and the mic stays closed (only a dictation opens it).
#[cfg(any(test, feature = "desktop-tests"))]
fn test_work_mode(instance: bool, env: Option<&str>) -> bool {
    cfg!(feature = "desktop-tests") && instance && env == Some("on")
}

/// Desktop-suite hook: `WHISPER_TEST_WORK_MODE=on` turns work mode on once setup has registered
/// every activate hook, and logs each state ("desktop test: work mode On") for the suite to read.
#[cfg(feature = "desktop-tests")]
fn desktop_test_work_mode(app: &AppHandle) {
    let instance = test_instance(std::env::var("WHISPER_TEST_INSTANCE").ok().as_deref());
    if !test_work_mode(
        instance,
        std::env::var("WHISPER_TEST_WORK_MODE").ok().as_deref(),
    ) {
        return;
    }
    let wm = app.state::<workmode::WorkMode>();
    wm.on_change(|state, _| log::info!("desktop test: work mode {state:?}"));
    workmode::off_thread(&wm, |wm| {
        wm.activate();
        if let Some(e) = wm.last_error() {
            log::info!("desktop test: work mode did not turn on: {e}");
        }
    });
}

/// The app's config, with a trial copy's own identifier and titles.
fn context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    trial::apply_config(context.config_mut());
    if let Some(name) = test_single_instance() {
        context.config_mut().identifier = format!("local.whisper.app.test-{name}");
    }
    context
}

/// `WHISPER_TEST_SINGLE=<name>` gives a desktop-suite copy a single instance of its own, so a
/// second launch can be tested without ever joining the user's Whisper. Read only by a test
/// instance of a `desktop-tests` build.
fn test_single_instance() -> Option<String> {
    if !cfg!(feature = "desktop-tests") || !is_test_instance() {
        return None;
    }
    std::env::var("WHISPER_TEST_SINGLE")
        .ok()
        .filter(|name| !name.is_empty())
}

/// What both programs do (main.rs and trial_main.rs): the few variables that must be set before a
/// graphics backend starts, the command line, then `run`.
pub fn launch() {
    // Let users pick GTK's display backend even inside the AppImage, whose
    // launch hook forces GDK_BACKEND=x11 over the user's own value (#1729,
    // #2034; hook workaround for tauri-apps/tauri#8541). Runs first so GTK
    // never sees the forced value.
    #[cfg(target_os = "linux")]
    apply_whisper_gdk_backend();

    #[cfg(target_os = "windows")]
    {
        // Avoid overlay/capture layer crashes (#2049). Set before backend
        // initialization, preserving user overrides.
        if std::env::var_os("VK_LOADER_LAYERS_DISABLE").is_none()
            && !env_flag_enabled("WHISPER_KEEP_VULKAN_IMPLICIT_LAYERS")
        {
            std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        }
    }

    #[cfg(target_os = "linux")]
    disable_gamescope_wsi_layer();

    run(<CliArgs as clap::Parser>::parse())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run(cli_args: CliArgs) {
    // Pin glibc's dynamic mmap threshold before the first large allocation,
    // so per-dictation transient buffers are returned to the OS on free
    // instead of accumulating in malloc arenas (#1792). No-op off Linux/glibc.
    memory::init_allocator();

    // Trial mode first: it moves every folder and removes the key before anything reads either.
    trial::start();

    // Detect portable mode before anything else
    portable::init();
    // #16: whether settings_store.json is there decides first run. Noted now, before the store
    // plugin or the autostart guard can create it.
    settings::note_settings_file_at_start();

    // t10-5: a one-time pending-words import, then exit; no window, tray or model is started.
    // Only counts are printed, never a word.
    if let Some(file) = cli_args.import_words_pending.as_deref() {
        let data = store::user_data_dir();
        std::process::exit(match store::words::import_pending_file(&data, file) {
            Ok(done) => {
                println!(
                    "imported {} words and {} pending heard forms; skipped {}",
                    done.words, done.heard, done.skipped
                );
                0
            }
            Err(e) => {
                eprintln!("import-words-pending: {e:#}");
                1
            }
        });
    }

    // Parse console logging directives from RUST_LOG, falling back to info-level logging
    // when the variable is unset
    let console_filter = build_console_filter();

    let specta_builder = ipc::builder();

    #[cfg(debug_assertions)] // <- Only export on non-release builds
    specta_builder
        .export(
            Typescript::default().bigint(BigIntExportBehavior::Number),
            concat!(env!("CARGO_MANIFEST_DIR"), "/bindings/bindings.ts"),
        )
        .expect("Failed to export typescript bindings");

    let invoke_handler = specta_builder.invoke_handler();

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .device_event_filter(tauri::DeviceEventFilter::Always)
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            LogBuilder::new()
                .level(log::LevelFilter::Trace) // Set to most verbose level globally
                .max_file_size(500_000)
                .rotation_strategy(RotationStrategy::KeepOne)
                .clear_targets()
                .targets([
                    // Console output respects RUST_LOG environment variable.
                    Target::new(TargetKind::Stdout).filter({
                        let console_filter = console_filter.clone();
                        move |metadata| console_filter.enabled(metadata)
                    }),
                    // File logs respect the user's settings (stored in FILE_LOG_LEVEL atomic)
                    Target::new(if let Some(data_dir) = portable::data_dir() {
                        TargetKind::Folder {
                            path: data_dir.join("logs"),
                            file_name: Some("whisper".into()),
                        }
                    } else {
                        TargetKind::LogDir {
                            file_name: Some("whisper".into()),
                        }
                    })
                    .filter(|metadata| {
                        let file_level = FILE_LOG_LEVEL.load(Ordering::Relaxed);
                        metadata.level() <= level_filter_from_u8(file_level)
                    }),
                    // Stream logs to the webview (via the `log://log` event) so the
                    // debug panel's live log viewer can show them in real time. Only
                    // active while debug mode is on (its sole consumer), and shares the
                    // file log level so the "Log Level" setting controls verbosity.
                    Target::new(TargetKind::Webview).filter(|metadata| {
                        WEBVIEW_LOG_STREAMING.load(Ordering::Relaxed)
                            && metadata.level()
                                <= level_filter_from_u8(FILE_LOG_LEVEL.load(Ordering::Relaxed))
                    }),
                ])
                .build(),
        );

    #[cfg(target_os = "macos")]
    {
        builder = builder.plugin(tauri_nspanel::init());
    }

    // Single-instance forwards CLI args to an already-running Whisper and exits.
    // A desktop-suite copy of the app (WHISPER_TEST_INSTANCE=1) never joins the user's running
    // Whisper: the single-instance plugin would hand it over and raise the user's window.
    let context = context();
    if !is_test_instance() || test_single_instance().is_some() {
        // Before the plugin signals a running copy and exits: the foreground goes with the signal.
        #[cfg(windows)]
        input::focus::hand_foreground_to_running_copy(&context.config().identifier);
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args
                .iter()
                .any(|a| a == "--toggle-transcription" || a == "--toggle-post-process")
            {
                signal_handle::send_transcription_input(app, "transcribe", "CLI");
            } else if args.iter().any(|a| a == "--cancel") {
                app.state::<dictation::DictationState>()
                    .send(dictation::session::Input::Cancel);
            } else {
                // A second process was launched without remote-control flags
                // (e.g. the binary run from a shell). On macOS, relaunching the
                // bundle from Spotlight/Finder/Dock does not start a process —
                // it arrives as RunEvent::Reopen below — but treat this the
                // same way: raise the window and recreate a possibly vanished
                // tray icon (#1948).
                #[cfg(target_os = "macos")]
                tray::recreate_tray_icon(app);
                show_main_window(app);
            }
        }));
    }

    #[allow(unused_mut)]
    let mut app = builder
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_os::init())
        .plugin(system_languages::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![]),
        ))
        .manage(cli_args.clone())
        .manage(notices::NoticeStore::default())
        // A-a: from the start, so no UI's word comes before the gate exists (VB A-a low).
        .manage(main_ready::MainReady::default())
        .setup(move |app| {
            #[cfg(target_os = "windows")]
            log::info!(
                "Vulkan layer policy: VK_LOADER_LAYERS_DISABLE={:?}, WHISPER_KEEP_VULKAN_IMPLICIT_LAYERS={}",
                std::env::var_os("VK_LOADER_LAYERS_DISABLE"),
                utils::env_flag_enabled("WHISPER_KEEP_VULKAN_IMPLICIT_LAYERS"),
            );
            #[cfg(target_os = "linux")]
            log::info!(
                "GTK backend: GDK_BACKEND={:?}, WHISPER_GDK_BACKEND={:?} (applied: {})",
                std::env::var_os("GDK_BACKEND"),
                std::env::var_os("WHISPER_GDK_BACKEND"),
                std::env::var("WHISPER_GDK_BACKEND").is_ok_and(|v| !v.trim().is_empty()),
            );
            #[cfg(target_os = "linux")]
            log::info!(
                "Gamescope WSI layer policy: DISABLE_GAMESCOPE_WSI={:?} (set by Whisper: {})",
                std::env::var_os("DISABLE_GAMESCOPE_WSI"),
                utils::gamescope_wsi_disabled_by_whisper(),
            );
            system_languages::log_system_languages();

            specta_builder.mount_events(app);

            // No main window yet: `show_main_window` builds it when it is first shown (D1-WINDOWS).
            #[cfg(feature = "desktop-tests")]
            crate::windows::desktop_test_hook(app.handle());

            let mut settings = get_settings(app.handle());

            // Apply the persisted appearance theme to the native title bar before
            // the window is shown, so it matches the in-app palette without a flash
            // of the wrong theme. See `apply_window_theme` for what this does per
            // platform.
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            shortcut::apply_window_theme(app.handle(), settings.theme);

            // CLI --debug flag overrides debug_mode and log level (runtime-only, not persisted)
            if cli_args.debug {
                settings.debug_mode = true;
                settings.log_level = settings::LogLevel::Trace;
            }

            let tauri_log_level: tauri_plugin_log::LogLevel = settings.log_level.into();
            let file_log_level: log::Level = tauri_log_level.into();
            // Store the file log level in the atomic for the filter to use
            FILE_LOG_LEVEL.store(file_log_level.to_level_filter() as u8, Ordering::Relaxed);
            // Only forward logs to the webview while debug mode is on (the live log
            // viewer is the sole consumer and only exists in debug mode). This also
            // honors the runtime `--debug` override applied to `settings` above.
            // Build the runtime first: its Trace logs would re-enter spawn() mid-init and deadlock.
            let _ = tauri::async_runtime::handle();
            WEBVIEW_LOG_STREAMING.store(settings.debug_mode, Ordering::Relaxed);
            let app_handle = app.handle().clone();
            manage_feature_state(app);
            start_runtime(app.handle());
            ipc::download::resume(app.handle());
            // An extension folder made before follows this version's; off the main thread.
            let extension = app.handle().clone();
            std::thread::spawn(move || models_download::extension::refresh(&extension));
            // D1-FLOW: the one dictation path (keybind, tray, models, session).
            dictation::start(app.handle());
            // t6-24: the agent starts and stops with work mode. Its keybind is dictation's registry's
            // (t6-31: the voice agent; dictation::keybind).
            // The agent runs on the choice in Settings, AI models (set before anything can start it).
            agent::follow_ai_choice(app.handle());
            agent::wire(app.handle());
            agent::report_lost_to(app.handle());
            // t6-30 (decision 66): scheduled jobs run with work mode off (the agent sidecar alone),
            // with a tray line; misses while Whisper was off become notices. The asks waiting
            // reach the tray from the notices' pass only (agent_notify::wire, one count).
            let tray_app = app.handle().clone();
            agent::set_tray_hook(Box::new(move |note, _waiting| {
                tray::set_agent_note(&tray_app, note)
            }));
            agent::wake_loop(app.handle());
            // t6-31-be §C (decision 70): the agent's Windows notices and the tray's badge.
            agent_notify::wire::start(app.handle());

            initialize_core_logic(&app_handle);
            // t7 Task 8: the meeting and flag keybinds, and the tray's meeting and flag items.
            meeting::keys::wire(app.handle());

            // After every work-mode hook is registered (dictation::start, initialize_core_logic).
            #[cfg(feature = "desktop-tests")]
            desktop_test_work_mode(&app_handle);
            // The end-to-end harness's commands on stdin (decision 111 §1), test instance only.
            #[cfg(feature = "desktop-tests")]
            test_control::start(&app_handle);

            // Secure Input monitor (macOS): detects stuck secure input that
            // silently blocks keyed shortcuts, warns the user, and activates
            // the Carbon fallback. See secure_input.rs and issue #1578.
            secure_input::init(&app_handle);

            // Hide tray icon if --no-tray was passed
            if cli_args.no_tray {
                tray::set_tray_visibility(&app_handle, false);
            }

            // Show main window only if not starting hidden.
            // CLI --start-hidden flag overrides the setting.
            let should_hide = settings.starts_hidden(cli_args.start_hidden);

            // If start_hidden but tray is disabled, we must show the window
            // anyway. Without a tray icon, the dock is the only way back in.
            // Keep in sync with `apply_startup_activation_policy` (macOS).
            let tray_available = settings.show_tray_icon && !cli_args.no_tray;
            if !should_hide || !tray_available {
                show_main_window(&app_handle);
            }

            // Whisper wasn't running, so no single-instance callback handles this flag; do it here (#2554).
            // Must stay at the end of setup(): recording starts immediately and needs the managers, tray and overlay.
            if cli_args.toggle_transcription || cli_args.toggle_post_process {
                signal_handle::send_transcription_input(&app_handle, "transcribe", "CLI");
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                // The main window really closes on Windows, so its WebView2 process goes with it
                // (work mode off with the window closed leaves no webview, D1-WINDOWS); it is
                // rebuilt when next shown. Other windows only hide.
                if cfg!(target_os = "windows") && window.label() == "main" {
                    return;
                }
                api.prevent_close();
                let _res = window.hide();

                #[cfg(target_os = "macos")]
                {
                    let settings = get_settings(window.app_handle());
                    let tray_visible =
                        settings.show_tray_icon && !window.app_handle().state::<CliArgs>().no_tray;
                    if tray_visible {
                        // Tray is available: hide the dock icon, app lives in the tray
                        let res = window
                            .app_handle()
                            .set_activation_policy(tauri::ActivationPolicy::Accessory);
                        if let Err(e) = res {
                            log::error!("Failed to set activation policy: {}", e);
                        }
                    }
                    // No tray: keep the dock icon visible so the user can reopen
                }
            }
            // A-a: the next main window is a new one and waits for its own first paint.
            tauri::WindowEvent::Destroyed if window.label() == "main" => {
                if let Some(gate) = window.app_handle().try_state::<main_ready::MainReady>() {
                    gate.closed();
                }
            }
            tauri::WindowEvent::ThemeChanged(theme) => {
                log::info!("Theme changed to: {:?}", theme);
                // Re-apply the current tray state with the new theme's icon set
                utils::refresh_tray_icon(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(invoke_handler)
        .build(context)
        .expect("error while building tauri application");

    // Must sit between build() and run(): see the doc comment.
    #[cfg(target_os = "macos")]
    apply_startup_activation_policy(&mut app);

    // `app` is only used by the macOS arm.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    app.run(|app, event| match &event {
        // Closing the last window doesn't quit: the app lives in the tray. An explicit exit (the
        // tray's Quit) carries a code and goes through.
        tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            api.prevent_exit();
        }
        // vb-hunt-cr-M2: an explicit exit first stops a live meeting cleanly and puts running
        // summaries back on the queue, on a thread of its own; then it exits again and goes.
        tauri::RunEvent::ExitRequested {
            code: Some(code),
            api,
            ..
        } => match quit_step(&QUIT_STAGE) {
            QuitStep::Exit => {}
            QuitStep::Wait => api.prevent_exit(),
            QuitStep::PutMeetingsAway => {
                api.prevent_exit();
                put_meetings_away_then_exit(app, *code);
            }
        },
        // A backstop for an exit that skipped the request (none is known): the meetings are put
        // away here as the loop ends, without the notepad's wait.
        tauri::RunEvent::Exit => {
            if quit_step(&QUIT_STAGE) == QuitStep::PutMeetingsAway {
                put_meetings_away(false);
            }
            // vc-set-M1: the last settings save is on disk before the process ends (after the
            // meetings are put away, so a save they make is flushed too).
            settings::flush_settings_saves(std::time::Duration::from_secs(2));
            // d279: a clean exit keeps no copy of the database (a failed update's copy stays).
            store::migrations::drop_backups_on_exit();
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            // Fired when the already-running bundle is launched again from
            // Spotlight/Finder or the Dock icon is clicked. If the settings
            // window is hidden, the user is likely looking for a tray icon
            // that vanished (#1948): recreate it. When the window is
            // already visible this is just a focus request and the tray is
            // left alone.
            let window_visible = app
                .get_webview_window("main")
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false);
            if !window_visible {
                tray::recreate_tray_icon(app);
            }
            show_main_window(app);
        }
        _ => {}
    });
}

/// vb-hunt-cr-M2: where an exit with a code stands (`quit_step`).
static QUIT_STAGE: AtomicU8 = AtomicU8::new(QUIT_NOT_ASKED);
const QUIT_NOT_ASKED: u8 = 0;
const QUIT_PUTTING_AWAY: u8 = 1;
const QUIT_READY: u8 = 2;

/// The longest a quit waits for the meetings to be put away before it goes anyway.
const QUIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// After a quit stops a live meeting, the notepad's moment to save its last words: it saves at
/// once on the Stopped event, and the stopped meeting takes it for `meeting::NOTES_GRACE`.
const QUIT_NOTES_FLUSH: std::time::Duration = std::time::Duration::from_secs(1);

/// What an exit with a code does now (vb-hunt-cr-M2).
#[derive(Debug, PartialEq, Eq)]
enum QuitStep {
    /// The first: the meetings are put away, then it exits again.
    PutMeetingsAway,
    /// Asked while they are being put away: that exit follows.
    Wait,
    /// They are away: it goes.
    Exit,
}

fn quit_step(stage: &AtomicU8) -> QuitStep {
    match stage.compare_exchange(
        QUIT_NOT_ASKED,
        QUIT_PUTTING_AWAY,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) => QuitStep::PutMeetingsAway,
        Err(QUIT_READY) => QuitStep::Exit,
        Err(_) => QuitStep::Wait,
    }
}

/// Stops a live meeting as a Stop would and puts running summaries back on the queue
/// (`Meetings::shutdown`), if the meetings service was ever built. With `flush`, a stopped
/// meeting's notepad then gets its moment to save.
fn put_meetings_away(flush: bool) {
    let Some(m) = meeting::built_service() else {
        return;
    };
    match m.shutdown() {
        Ok(Some(id)) => {
            log::info!("quit: meeting {id} stopped; its summary waits for the next start");
            if flush {
                std::thread::sleep(QUIT_NOTES_FLUSH);
            }
        }
        Ok(None) => {}
        Err(e) => log::warn!("quit: the meetings weren't put away cleanly: {e:#}"),
    }
}

/// vb-hunt-cr-M2: puts the meetings away on threads of their own (the stop waits for the
/// recorder thread; the main thread only spawns), then exits with `code`. It waits at most
/// `QUIT_LIMIT`, so a stuck stop never keeps Whisper from quitting.
fn put_meetings_away_then_exit(app: &AppHandle, code: i32) {
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("quit".into())
        .spawn(move || {
            let (done_tx, done) = std::sync::mpsc::channel::<()>();
            let putting_away = std::thread::Builder::new()
                .name("quit-meetings".into())
                .spawn(move || {
                    put_meetings_away(true);
                    let _ = done_tx.send(());
                });
            match putting_away {
                Ok(_) => {
                    if done.recv_timeout(QUIT_LIMIT).is_err() {
                        log::warn!("quit: the meetings weren't put away in time; quitting anyway");
                    }
                }
                Err(e) => log::warn!("quit: the meetings weren't put away: {e}"),
            }
            QUIT_STAGE.store(QUIT_READY, Ordering::Release);
            handle.exit(code);
        });
    if let Err(e) = spawned {
        log::warn!("quit: the meetings weren't put away: {e}");
        QUIT_STAGE.store(QUIT_READY, Ordering::Release);
        app.exit(code);
    }
}

#[cfg(test)]
mod quit_tests {
    use super::{quit_step, QuitStep, QUIT_READY};
    use std::sync::atomic::{AtomicU8, Ordering};

    /// vb-hunt-cr-M2: the meetings are put away once, however many exits are asked meanwhile, and
    /// only then does an exit go through.
    #[test]
    fn a_quit_puts_the_meetings_away_once_before_it_exits() {
        let stage = AtomicU8::new(0);
        assert_eq!(quit_step(&stage), QuitStep::PutMeetingsAway);
        assert_eq!(
            quit_step(&stage),
            QuitStep::Wait,
            "a second exit while they are put away"
        );
        stage.store(QUIT_READY, Ordering::Release);
        assert_eq!(quit_step(&stage), QuitStep::Exit);
        assert_eq!(quit_step(&stage), QuitStep::Exit);
    }
}

#[cfg(test)]
mod test_instance_tests {
    #[test]
    fn only_the_explicit_switch_makes_a_test_instance() {
        // Honoured only in a desktop-suite build; ignored in every other build (release included).
        assert_eq!(
            super::test_instance(Some("1")),
            cfg!(feature = "desktop-tests")
        );
        for v in [None, Some(""), Some("0"), Some("true")] {
            assert!(!super::test_instance(v), "{v:?}");
        }
    }

    #[test]
    fn work_mode_switch_needs_a_test_instance_and_on() {
        // Only a test instance of a desktop-suite build honours it; a release build never does.
        assert_eq!(
            super::test_work_mode(true, Some("on")),
            cfg!(feature = "desktop-tests")
        );
        assert!(
            !super::test_work_mode(false, Some("on")),
            "not a test instance"
        );
        for v in [None, Some(""), Some("1"), Some("ON"), Some("true")] {
            assert!(!super::test_work_mode(true, v), "{v:?}");
        }
    }
}

#[cfg(test)]
mod feature_state_tests {
    use tauri::Manager;

    #[test]
    fn every_feature_state_is_managed() {
        let app = tauri::test::mock_app();
        super::manage_feature_state(&app);
        assert!(
            app.try_state::<crate::workmode::WorkMode>().is_some(),
            "workmode"
        );
        assert!(
            app.try_state::<crate::sched::SchedulerState>().is_some(),
            "sched"
        );
        assert!(
            app.try_state::<crate::store::StoreState>().is_some(),
            "store"
        );
        assert!(
            app.try_state::<crate::dictation::DictationState>()
                .is_some(),
            "dictation"
        );
        assert!(
            app.try_state::<crate::meeting::MeetingState>().is_some(),
            "meeting"
        );
        assert!(
            app.try_state::<crate::listener::ListenerState>().is_some(),
            "listener"
        );
        assert!(
            app.try_state::<crate::agent::AgentState>().is_some(),
            "agent"
        );
    }
}

#[cfg(test)]
mod startup_window_tests {
    /// d160: a denied microphone no longer forces the main window open at start; #16's denied-mic
    /// message during dictation covers it. Start-up reads no microphone permission, so with start
    /// hidden and a tray it opens no window whatever the microphone allows. (The names are split so
    /// this test's own text doesn't match.)
    #[test]
    fn a_denied_mic_no_longer_forces_the_window_open_at_start() {
        let src = include_str!("lib.rs");
        for gone in [
            concat!("should_force_show", "_permissions_window"),
            concat!("get_windows_microphone", "_permission_status"),
        ] {
            assert!(!src.contains(gone), "start-up still checks the mic: {gone}");
        }
    }
}
