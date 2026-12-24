use crate::audio_feedback;
use crate::audio_toolkit::audio::list_output_devices;
use crate::settings::{get_settings, write_settings};
use log::warn;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Emitter, Runtime};

#[cfg(target_os = "windows")]
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    RegKey, HKEY,
};

#[derive(Serialize, Type)]
pub struct CustomSounds {
    start: bool,
    stop: bool,
}

fn custom_sound_exists(app: &AppHandle, sound_type: &str) -> bool {
    crate::portable::resolve_app_data(app, &format!("custom_{}.wav", sound_type))
        .is_ok_and(|path| path.exists())
}

#[tauri::command]
#[specta::specta]
pub fn check_custom_sounds(app: AppHandle) -> CustomSounds {
    CustomSounds {
        start: custom_sound_exists(&app, "start"),
        stop: custom_sound_exists(&app, "stop"),
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct AudioDevice {
    pub index: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAccess {
    Allowed,
    Denied,
    Unknown,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct WindowsMicrophonePermissionStatus {
    pub supported: bool,
    pub overall_access: PermissionAccess,
    pub device_access: PermissionAccess,
    pub app_access: PermissionAccess,
    pub desktop_app_access: PermissionAccess,
}

/// One consent-store switch from its registry "Value" (d150 fix 1): `None` is a missing key or a
/// value that couldn't be read. Only "Allow" and "Deny" (any case) count; anything else, "Prompt"
/// included, is Unknown, so the dictation carries on as before.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn access_from_value(value: Option<&str>) -> PermissionAccess {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("allow") => PermissionAccess::Allowed,
        Some("deny") => PermissionAccess::Denied,
        _ => PermissionAccess::Unknown,
    }
}

#[cfg(target_os = "windows")]
fn read_registry_permission_access(root_hkey: HKEY, path: &str) -> PermissionAccess {
    let root = RegKey::predef(root_hkey);
    let value = root
        .open_subkey(path)
        .and_then(|key| key.get_value::<String, _>("Value"))
        .ok();
    access_from_value(value.as_deref())
}

#[cfg(target_os = "windows")]
fn get_windows_microphone_permission_status_impl() -> WindowsMicrophonePermissionStatus {
    const MICROPHONE_PATH: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
    const DESKTOP_APPS_PATH: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged";

    let device_access = read_registry_permission_access(HKEY_LOCAL_MACHINE, MICROPHONE_PATH);
    let app_access = read_registry_permission_access(HKEY_CURRENT_USER, MICROPHONE_PATH);
    let desktop_app_access = read_registry_permission_access(HKEY_CURRENT_USER, DESKTOP_APPS_PATH);

    // Whisper is a desktop app, so the NonPackaged key (desktop_app_access) is
    // the relevant permission scope. The UWP master key (app_access) can be
    // "deny" on systems with debloaters (e.g. O&O ShutUp10) without actually
    // blocking desktop app microphone access.
    let overall_access = if device_access == PermissionAccess::Denied
        || desktop_app_access == PermissionAccess::Denied
    {
        PermissionAccess::Denied
    } else if desktop_app_access == PermissionAccess::Allowed {
        PermissionAccess::Allowed
    } else if app_access == PermissionAccess::Denied {
        PermissionAccess::Denied
    } else if device_access == PermissionAccess::Allowed && app_access == PermissionAccess::Allowed
    {
        PermissionAccess::Allowed
    } else {
        PermissionAccess::Unknown
    };

    WindowsMicrophonePermissionStatus {
        supported: true,
        overall_access,
        device_access,
        app_access,
        desktop_app_access,
    }
}

#[tauri::command]
#[specta::specta]
pub fn get_windows_microphone_permission_status() -> WindowsMicrophonePermissionStatus {
    #[cfg(target_os = "windows")]
    {
        get_windows_microphone_permission_status_impl()
    }

    #[cfg(not(target_os = "windows"))]
    {
        WindowsMicrophonePermissionStatus {
            supported: false,
            overall_access: PermissionAccess::Unknown,
            device_access: PermissionAccess::Unknown,
            app_access: PermissionAccess::Unknown,
            desktop_app_access: PermissionAccess::Unknown,
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn open_microphone_privacy_settings() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::process::Command;
        Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:privacy-microphone"])
            .spawn()
            .map_err(|e| format!("Failed to open Windows microphone privacy settings: {}", e))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
            .spawn()
            .map_err(|e| format!("Failed to open macOS microphone privacy settings: {}", e))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Err(
            "Opening microphone privacy settings is only supported on Windows and macOS"
                .to_string(),
        )
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_available_microphones() -> Result<Vec<AudioDevice>, String> {
    // cpal device enumeration can stall — run it off the webview/main run loop.
    tokio::task::spawn_blocking(|| {
        let devices = handy_recorder::list_input_devices()
            .map_err(|e| format!("Failed to list audio devices: {}", e))?;

        let mut result = vec![AudioDevice {
            index: "default".to_string(),
            name: "Default".to_string(),
            is_default: true,
        }];

        // PulseAudio monitor sources record a speaker's output, not a microphone.
        result.extend(
            devices
                .into_iter()
                .filter(|d| !d.is_monitor)
                .map(|d| AudioDevice {
                    index: d.id,
                    name: d.name,
                    is_default: false, // The explicit default is handled separately
                }),
        );

        Ok::<_, String>(result)
    })
    .await
    .map_err(|e| format!("audio task join failed: {}", e))?
}

/// vc-hunt-L12: a mic stored outside Settings (picked in the tray, or a stored name turned into its
/// id) is told to an open Settings page, which reads the setting and the device list again.
pub(crate) fn tell_mic_changed<R: Runtime>(app: &AppHandle<R>) {
    let changed = serde_json::json!({ "setting": "selected_microphone" });
    let _ = app.emit("settings-changed", changed);
}

#[tauri::command]
#[specta::specta]
pub async fn set_selected_microphone(app: AppHandle, device_name: String) -> Result<(), String> {
    let mut settings = get_settings(&app);
    // "default" in any case, or empty, is the default device (VB L4).
    settings.selected_microphone = if crate::audio::mic::means_default(&device_name) {
        None
    } else {
        Some(device_name)
    };
    // The next dictation opens it (`crate::audio::mic`); nothing holds a mic open meanwhile.
    write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_selected_microphone(app: AppHandle) -> Result<String, String> {
    let settings = get_settings(&app);
    Ok(settings
        .selected_microphone
        .unwrap_or_else(|| "default".to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn get_available_output_devices() -> Result<Vec<AudioDevice>, String> {
    // cpal device enumeration can stall — run it off the webview/main run loop.
    tokio::task::spawn_blocking(|| {
        let devices =
            list_output_devices().map_err(|e| format!("Failed to list output devices: {}", e))?;

        let mut result = vec![AudioDevice {
            index: "default".to_string(),
            name: "Default".to_string(),
            is_default: true,
        }];

        result.extend(devices.into_iter().map(|d| AudioDevice {
            index: d.index,
            name: d.name,
            is_default: false, // The explicit default is handled separately
        }));

        Ok::<_, String>(result)
    })
    .await
    .map_err(|e| format!("audio task join failed: {}", e))?
}

#[tauri::command]
#[specta::specta]
pub fn set_selected_output_device(app: AppHandle, device_name: String) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.selected_output_device = if device_name == "default" {
        None
    } else {
        Some(device_name)
    };
    write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_selected_output_device(app: AppHandle) -> Result<String, String> {
    let settings = get_settings(&app);
    Ok(settings
        .selected_output_device
        .unwrap_or_else(|| "default".to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn play_test_sound(app: AppHandle, sound_type: String) {
    let sound = match sound_type.as_str() {
        "start" => audio_feedback::SoundType::Start,
        "stop" => audio_feedback::SoundType::Stop,
        _ => {
            warn!("Unknown sound type: {}", sound_type);
            return;
        }
    };
    audio_feedback::play_test_sound(&app, sound);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// d150 fix 1: a missing key or an unreadable value, and any value but Allow or Deny, read as
    /// Unknown, which never blocks the mic.
    #[test]
    fn registry_values_map_to_access() {
        assert_eq!(access_from_value(None), PermissionAccess::Unknown);
        for v in ["", "Prompt", "prompt", "garbage", " Deny"] {
            assert_eq!(
                access_from_value(Some(v)),
                PermissionAccess::Unknown,
                "{v:?}"
            );
        }
        for v in ["Deny", "deny", "DENY"] {
            assert_eq!(
                access_from_value(Some(v)),
                PermissionAccess::Denied,
                "{v:?}"
            );
        }
        for v in ["Allow", "allow"] {
            assert_eq!(
                access_from_value(Some(v)),
                PermissionAccess::Allowed,
                "{v:?}"
            );
        }
    }

    /// vc-hunt-L12: the page's store reads the mic again only for this event and this name.
    #[test]
    fn a_mic_stored_outside_settings_is_told_to_the_page() {
        use tauri::Listener;
        let app = tauri::test::mock_app();
        let (tx, rx) = std::sync::mpsc::channel();
        app.listen_any("settings-changed", move |e| {
            let _ = tx.send(e.payload().to_string());
        });
        super::tell_mic_changed(app.handle());
        assert_eq!(
            rx.try_recv().as_deref(),
            Ok(r#"{"setting":"selected_microphone"}"#),
            "Settings hears about the mic"
        );
    }
}
