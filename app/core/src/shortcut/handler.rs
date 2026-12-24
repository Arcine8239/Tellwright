//! Shared shortcut event handling for the Tauri and whisper-keys backends.
//!
//! Every binding these backends know is Handy's old dictation pipeline, which D1-FLOW removed:
//! none is registered (`super::may_register`), and Whisper's keybinds go through
//! `crate::input::hotkey`. An event that still arrives is logged and dropped, so there is one
//! hotkey path and nothing records dictations.

use log::debug;
use tauri::AppHandle;

/// Drops an event from Handy's old bindings.
pub fn handle_shortcut_event(
    app: &AppHandle,
    binding_id: &str,
    hotkey_string: &str,
    is_pressed: bool,
) {
    let _ = app;
    debug!(
        "ignoring old shortcut binding {binding_id} ({hotkey_string}, pressed {is_pressed}): \
         dictation uses Whisper's own keybind"
    );
}
