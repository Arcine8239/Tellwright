use crate::ai_config::{AiFeature, AiSettings};
use log::{debug, warn};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

// Custom deserializer to handle both old numeric format (1-5) and new string format ("trace", "debug", etc.)
impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LogLevelVisitor;

        impl<'de> Visitor<'de> for LogLevelVisitor {
            type Value = LogLevel;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a string or integer representing log level")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<LogLevel, E> {
                match value.to_lowercase().as_str() {
                    "trace" => Ok(LogLevel::Trace),
                    "debug" => Ok(LogLevel::Debug),
                    "info" => Ok(LogLevel::Info),
                    "warn" => Ok(LogLevel::Warn),
                    "error" => Ok(LogLevel::Error),
                    _ => Err(E::unknown_variant(
                        value,
                        &["trace", "debug", "info", "warn", "error"],
                    )),
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<LogLevel, E> {
                match value {
                    1 => Ok(LogLevel::Trace),
                    2 => Ok(LogLevel::Debug),
                    3 => Ok(LogLevel::Info),
                    4 => Ok(LogLevel::Warn),
                    5 => Ok(LogLevel::Error),
                    _ => Err(E::invalid_value(de::Unexpected::Unsigned(value), &"1-5")),
                }
            }
        }

        deserializer.deserialize_any(LogLevelVisitor)
    }
}

impl From<LogLevel> for tauri_plugin_log::LogLevel {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Trace => tauri_plugin_log::LogLevel::Trace,
            LogLevel::Debug => tauri_plugin_log::LogLevel::Debug,
            LogLevel::Info => tauri_plugin_log::LogLevel::Info,
            LogLevel::Warn => tauri_plugin_log::LogLevel::Warn,
            LogLevel::Error => tauri_plugin_log::LogLevel::Error,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct ShortcutBinding {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_binding: String,
    pub current_binding: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum OverlayPosition {
    Top,
    // `none` is retired: overlay visibility is owned by `OverlayStyle` now. The
    // alias keeps legacy stores (`"overlay_position": "none"`) deserializing
    // instead of failing the whole load; the one-time overlay migration reads the
    // raw stored string to recover the old "hidden" intent as `OverlayStyle::None`.
    #[serde(alias = "none")]
    Bottom,
}

/// Which recording overlay to display. `Minimal` and `Live` share one base
/// (the pill); `Live` grows into the panel that shows live transcription text.
/// `None` hides the overlay entirely. Decoupled from whether the model runs in
/// streaming mode (that is driven purely by model capability).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum OverlayStyle {
    None,
    Minimal,
    Live,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum PasteMethod {
    CtrlV,
    Direct,
    None,
    ShiftInsert,
    CtrlShiftV,
    ExternalScript,
}

/// How the transcribe shortcut's key events drive a recording.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutActivation {
    /// Press to start, press again to stop.
    Toggle,
    /// Hold to record, release to stop.
    PushToTalk,
    /// Hold to record and release to stop, or tap to keep recording until the
    /// next press. Which one it was is decided by how long the key was held
    /// (`hold_threshold_ms`).
    #[default]
    HoldOrToggle,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardHandling {
    #[default]
    DontModify,
    CopyToClipboard,
}

/// Script applied to Mandarin and Cantonese output. Traditional carries its region
/// (Taiwan vs Hong Kong forms, e.g. 裡/裏) rather than guessing it.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChineseScript {
    /// Keep whatever script the model produced.
    #[default]
    AsTranscribed,
    Simplified,
    /// Traditional, Taiwan forms. Also reads legacy `traditional` (migrated on load).
    #[serde(alias = "traditional")]
    TraditionalTw,
    /// Traditional, in Hong Kong's standard forms.
    TraditionalHk,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoSubmitKey {
    #[default]
    Enter,
    CtrlEnter,
    CmdEnter,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardImplementation {
    Tauri,
    WhisperKeys,
    /// No built-in global shortcuts; trigger Whisper via CLI flags or signals
    /// (e.g. from a Wayland compositor keybinding).
    None,
}

impl Default for KeyboardImplementation {
    fn default() -> Self {
        #[cfg(target_os = "linux")]
        return KeyboardImplementation::Tauri;
        #[cfg(not(target_os = "linux"))]
        return KeyboardImplementation::WhisperKeys;
    }
}

impl Default for PasteMethod {
    fn default() -> Self {
        // Default to CtrlV for macOS and Windows. On Linux, Shift+Insert pastes in
        // terminals and GUI apps alike (Whisper also puts the text on the primary
        // selection, which terminals read), and unlike Direct typing it doesn't
        // depend on the keyboard layout.
        #[cfg(target_os = "linux")]
        return PasteMethod::ShiftInsert;
        #[cfg(not(target_os = "linux"))]
        return PasteMethod::CtrlV;
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SoundTheme {
    Marimba,
    Pop,
    Custom,
}

impl SoundTheme {
    fn as_str(&self) -> &'static str {
        match self {
            SoundTheme::Marimba => "marimba",
            SoundTheme::Pop => "pop",
            SoundTheme::Custom => "custom",
        }
    }

    pub fn to_start_path(self) -> String {
        format!("resources/{}_start.wav", self.as_str())
    }

    pub fn to_stop_path(self) -> String {
        format!("resources/{}_stop.wav", self.as_str())
    }
}

/// UI appearance mode. `System` follows the OS `prefers-color-scheme`; `Light`
/// and `Dark` force one of the two palettes Whisper already ships.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum TypingTool {
    #[default]
    Auto,
    Wtype,
    Kwtype,
    Dotool,
    Ydotool,
    Xdotool,
}

/* still useful for composing the initial JSON in the store ------------- */
/// The container-level `serde(default)` (backed by the `Default` impl below)
/// guarantees every field — including ones added in the future — falls back to
/// its `get_default_settings()` value when missing from a stored settings
/// object, so a partial store can never fail the whole load (#1619).
/// Field-level defaults below take precedence where present.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
#[serde(default)]
pub struct AppSettings {
    /// Internal settings schema marker for one-time migrations. Fresh installs
    /// start at the current version; existing stores missing this key are
    /// treated as version 0 and migrated forward.
    #[serde(default = "default_settings_schema_version")]
    pub settings_schema_version: u32,
    /// Defaults to empty on partial stores; the load path merges in the
    /// default bindings for any missing keys before the settings are used.
    #[serde(default)]
    pub bindings: HashMap<String, ShortcutBinding>,
    /// Replaces the pre-0.10 `push_to_talk` bool; stores missing this key are
    /// migrated from it in `apply_settings_migrations`.
    #[serde(default)]
    pub shortcut_activation: ShortcutActivation,
    /// Hold-or-toggle only: a press held at least this long is push-to-talk,
    /// anything shorter is a tap that locks recording on.
    #[serde(default = "default_hold_threshold_ms")]
    pub hold_threshold_ms: u64,
    #[serde(default)]
    pub audio_feedback: bool,
    #[serde(default = "default_audio_feedback_volume")]
    pub audio_feedback_volume: f32,
    #[serde(default = "default_sound_theme")]
    pub sound_theme: SoundTheme,
    #[serde(default = "default_start_hidden")]
    pub start_hidden: bool,
    #[serde(default = "default_autostart_enabled")]
    pub autostart_enabled: bool,
    #[serde(default = "default_update_checks_enabled")]
    pub update_checks_enabled: bool,
    #[serde(default = "default_show_whats_new_on_update")]
    pub show_whats_new_on_update: bool,
    // d258: spoken numbers are written as digits (the rule is whisper-ai's numbers::to_digits). On by
    // default; a file written before this setting existed has no key and reads on. (A plain comment, so
    // the generated bindings carry no doc block between this field and the next.)
    #[serde(default = "default_write_numbers_as_digits")]
    pub write_numbers_as_digits: bool,
    /// The app version whose What's New the user has already seen. Fresh installs
    /// default to the current version (nothing is "new" to them). Existing users
    /// upgrading from before this key existed are blanked by the migration so they
    /// see the current release's notes — see `apply_settings_migrations`.
    #[serde(default = "default_whats_new_last_seen_version")]
    pub whats_new_last_seen_version: String,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default = "default_always_on_microphone")]
    pub always_on_microphone: bool,
    #[serde(default)]
    pub selected_microphone: Option<String>,
    /// Which input channel to use on the selected microphone device.
    /// None means "average all channels" (original behavior).
    #[serde(default)]
    pub selected_channel: Option<u16>,
    #[serde(default)]
    pub clamshell_microphone: Option<String>,
    #[serde(default)]
    pub selected_output_device: Option<String>,
    #[serde(default = "default_selected_language")]
    pub selected_language: String,
    /// Every language the person dictates in (codes, e.g. ["en", "zh"]),
    /// picked during onboarding. Empty until then.
    #[serde(default)]
    pub spoken_languages: Vec<String>,
    #[serde(default = "default_overlay_position")]
    pub overlay_position: OverlayPosition,
    #[serde(default = "default_debug_mode")]
    pub debug_mode: bool,
    #[serde(default = "default_log_level")]
    pub log_level: LogLevel,
    #[serde(default)]
    pub custom_words: Vec<String>,
    #[serde(default)]
    pub paste_method: PasteMethod,
    #[serde(default)]
    pub clipboard_handling: ClipboardHandling,
    #[serde(default = "default_auto_submit")]
    pub auto_submit: bool,
    #[serde(default)]
    pub auto_submit_key: AutoSubmitKey,
    #[serde(default)]
    pub mute_while_recording: bool,
    #[serde(default)]
    pub append_trailing_space: bool,
    #[serde(default = "default_app_language")]
    pub app_language: String,
    #[serde(default = "default_theme")]
    pub theme: Theme,
    #[serde(default)]
    pub experimental_enabled: bool,
    #[serde(default)]
    pub lazy_stream_close: bool,
    /// Experimental, macOS only: move a Bluetooth headset (AirPods) to this
    /// Mac while recording, so its microphone does not return silence while
    /// another Apple device is playing through it.
    #[serde(default)]
    pub airpods_mode: bool,
    #[serde(default)]
    pub keyboard_implementation: KeyboardImplementation,
    #[serde(default = "default_show_tray_icon")]
    pub show_tray_icon: bool,
    #[serde(default = "default_paste_delay_ms")]
    pub paste_delay_ms: u64,
    #[serde(default = "default_paste_delay_after_ms")]
    pub paste_delay_after_ms: u64,
    /// Debug-gated ("beta") receipt-sequenced paste: restore the clipboard only
    /// after the target app actually reads the transcript, instead of after a
    /// fixed delay. See `paste_tx`. macOS and Windows only.
    #[serde(default)]
    pub reliable_paste: bool,
    #[serde(default = "default_typing_tool")]
    pub typing_tool: TypingTool,
    #[serde(default)]
    pub external_script_path: Option<String>,
    /// Fresh installs default from the OS locale; existing stores are migrated
    /// in `apply_settings_migrations`.
    #[serde(default)]
    pub chinese_script: ChineseScript,
    #[serde(default)]
    pub extra_recording_buffer_ms: u64,
    /// Which recording overlay to show: None / Minimal / Live. Streaming mode is
    /// not gated on this — that follows model capability. Migrated from the old
    /// `overlay_position` (position `none` → style `None`).
    #[serde(default = "default_overlay_style")]
    pub overlay_style: OverlayStyle,
    // Where each AI feature runs. No key is ever in here (see `ai_config`).
    #[serde(default)]
    pub ai: crate::ai_config::AiSettings,
}

const CURRENT_SETTINGS_SCHEMA_VERSION: u32 = 3;

fn default_settings_schema_version() -> u32 {
    CURRENT_SETTINGS_SCHEMA_VERSION
}

fn default_hold_threshold_ms() -> u64 {
    300
}

fn default_always_on_microphone() -> bool {
    false
}

fn default_start_hidden() -> bool {
    // The app starts to the tray (outcomes: it opens without work mode).
    true
}

fn default_autostart_enabled() -> bool {
    false
}

fn default_update_checks_enabled() -> bool {
    false
}

fn default_show_whats_new_on_update() -> bool {
    true
}

fn default_write_numbers_as_digits() -> bool {
    true
}

fn default_whats_new_last_seen_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn default_selected_language() -> String {
    "auto".to_string()
}

fn default_overlay_position() -> OverlayPosition {
    // Position only matters when the overlay is shown; whether it shows at all is
    // `overlay_style` (Linux defaults that to None). So a single default suffices.
    OverlayPosition::Bottom
}

fn default_overlay_style() -> OverlayStyle {
    // Linux hides the overlay by default; other platforms show the live overlay.
    // Position is independent and only selects top vs. bottom placement.
    #[cfg(target_os = "linux")]
    return OverlayStyle::None;
    #[cfg(not(target_os = "linux"))]
    return OverlayStyle::Live;
}

fn default_chinese_script() -> ChineseScript {
    crate::system_languages::suggested_chinese_script(
        crate::system_languages::system_languages()
            .iter()
            .map(String::as_str),
    )
    .unwrap_or_default()
}

fn default_debug_mode() -> bool {
    false
}

fn default_log_level() -> LogLevel {
    LogLevel::Debug
}

fn default_paste_delay_ms() -> u64 {
    60
}

fn default_paste_delay_after_ms() -> u64 {
    // Linux apps fetch the pasted text from Whisper only when they handle the
    // key, so restoring the old clipboard too soon pastes the old content
    // (#502). Only new installs get this; existing settings keep their value.
    #[cfg(target_os = "linux")]
    return 500;
    #[cfg(not(target_os = "linux"))]
    return 60;
}

fn default_auto_submit() -> bool {
    false
}

fn default_audio_feedback_volume() -> f32 {
    1.0
}

fn default_sound_theme() -> SoundTheme {
    SoundTheme::Marimba
}

fn default_theme() -> Theme {
    Theme::System
}

fn default_app_language() -> String {
    tauri_plugin_os::locale()
        .map(|l| l.replace('_', "-"))
        .unwrap_or_else(|| "en".to_string())
}

fn default_show_tray_icon() -> bool {
    true
}

fn default_typing_tool() -> TypingTool {
    TypingTool::Auto
}

pub const SETTINGS_STORE_PATH: &str = "settings_store.json";

/// The old post-processing page's settings, which held API keys in plain text, and its shortcut.
const OLD_POST_PROCESS: &str = "post_process_";
const OLD_POST_PROCESS_BINDING: &str = "transcribe_with_post_process";

/// `bytes`, a settings file's (whole, cut off or broken), without the API keys the old
/// post-processing page saved: no copy of the file keeps them. The rest stays as it was.
fn without_old_keys(bytes: &[u8]) -> Vec<u8> {
    // A value the file was cut off in, or broke in, goes to the file's end.
    let end = |text: &[u8], at| Some(json_value_end(text, at).unwrap_or(text.len()));
    empty_old_keys(bytes, end).unwrap_or_default()
}

/// `bytes` with each value of the old page's API keys replaced by `{}`. `end` says where the value
/// at a place ends; `None` from it, for one it can't tell, is `None` for the whole.
fn empty_old_keys(bytes: &[u8], end: impl Fn(&[u8], usize) -> Option<usize>) -> Option<Vec<u8>> {
    const NAME: &[u8] = b"\"post_process_api_keys\"";
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(NAME.len()).position(|w| w == NAME) {
        let after_name = at + NAME.len();
        let colon = skip_whitespace(rest, after_name);
        if rest.get(colon) != Some(&b':') {
            out.extend_from_slice(&rest[..after_name]);
            rest = &rest[after_name..];
            continue;
        }
        let value = skip_whitespace(rest, colon + 1);
        out.extend_from_slice(&rest[..value]);
        if value < rest.len() {
            out.extend_from_slice(b"{}");
        }
        rest = &rest[end(rest, value)?..];
    }
    out.extend_from_slice(rest);
    Some(out)
}

/// Where the old page's API keys at `at` end: they are one flat list of names and keys. In a file
/// cut off inside them that is the file's end. `None` when they are broken in any other way, so
/// where the next setting starts can't be told.
fn old_keys_end(text: &[u8], at: usize) -> Option<usize> {
    if let Some(end) = json_value_end(text, at) {
        let keys = serde_json::from_slice::<HashMap<String, String>>(&text[at..end]);
        return keys.is_ok().then_some(end);
    }
    // `{`, then a name, `:`, a key and `,` over and over.
    let (mut i, mut part) = (at, 0);
    loop {
        i = skip_whitespace(text, i);
        let Some(&byte) = text.get(i) else {
            return Some(text.len());
        };
        match (part, byte) {
            (0, b'{') | (2, b':') | (4, b',') => i += 1,
            (1 | 3, b'"') => {
                let end = json_value_end(text, i).unwrap_or(text.len());
                // A line break inside quotes: the closing one is missing.
                if text[i..end].iter().any(|b| *b < b' ') {
                    return None;
                }
                i = end;
            }
            _ => return None,
        }
        part = if part == 4 { 1 } else { part + 1 };
    }
}

/// The keys this version no longer keeps: the old speech engine's settings (d149). A stored file
/// that still holds one is from before #17, so it is copied once before they are dropped (d174).
const DROPPED_KEYS: [&str; 13] = [
    "selected_model",
    "translate_to_english",
    "model_unload_timeout",
    "word_correction_threshold",
    "filler_word_removal_enabled",
    "custom_filler_words",
    "transcribe_accelerator",
    "transcribe_gpu_device",
    "vad_enabled",
    "vad_backend",
    "long_form_chunking",
    "language_detection",
    "language_detection_window_secs",
];

pub fn get_default_settings() -> AppSettings {
    #[cfg(target_os = "windows")]
    let default_shortcut = "ctrl+space";
    #[cfg(target_os = "macos")]
    let default_shortcut = "option+space";
    #[cfg(target_os = "linux")]
    let default_shortcut = "ctrl+alt+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_shortcut = "alt+space";

    let mut bindings = HashMap::new();
    bindings.insert(
        "transcribe".to_string(),
        ShortcutBinding {
            id: "transcribe".to_string(),
            name: "Transcribe".to_string(),
            description: "Converts your speech into text.".to_string(),
            default_binding: default_shortcut.to_string(),
            current_binding: default_shortcut.to_string(),
        },
    );
    bindings.insert(
        "cancel".to_string(),
        ShortcutBinding {
            id: "cancel".to_string(),
            name: "Cancel".to_string(),
            description: "Cancels the current recording.".to_string(),
            default_binding: "escape".to_string(),
            current_binding: "escape".to_string(),
        },
    );

    AppSettings {
        settings_schema_version: default_settings_schema_version(),
        bindings,
        shortcut_activation: ShortcutActivation::default(),
        hold_threshold_ms: default_hold_threshold_ms(),
        audio_feedback: false,
        audio_feedback_volume: default_audio_feedback_volume(),
        sound_theme: default_sound_theme(),
        start_hidden: default_start_hidden(),
        autostart_enabled: default_autostart_enabled(),
        update_checks_enabled: default_update_checks_enabled(),
        show_whats_new_on_update: default_show_whats_new_on_update(),
        write_numbers_as_digits: default_write_numbers_as_digits(),
        whats_new_last_seen_version: default_whats_new_last_seen_version(),
        // Whisper skips the upstream first-run flow (it downloads a model from the upstream catalog).
        onboarding_completed: true,
        always_on_microphone: false,
        spoken_languages: Vec::new(),
        selected_microphone: None,
        selected_channel: None,
        clamshell_microphone: None,
        selected_output_device: None,
        selected_language: "auto".to_string(),
        overlay_position: default_overlay_position(),
        debug_mode: false,
        log_level: default_log_level(),
        custom_words: Vec::new(),
        paste_method: PasteMethod::default(),
        clipboard_handling: ClipboardHandling::default(),
        auto_submit: default_auto_submit(),
        auto_submit_key: AutoSubmitKey::default(),
        mute_while_recording: false,
        append_trailing_space: false,
        app_language: default_app_language(),
        theme: default_theme(),
        experimental_enabled: false,
        lazy_stream_close: false,
        airpods_mode: false,
        keyboard_implementation: KeyboardImplementation::default(),
        show_tray_icon: default_show_tray_icon(),
        paste_delay_ms: default_paste_delay_ms(),
        paste_delay_after_ms: default_paste_delay_after_ms(),
        reliable_paste: false,
        typing_tool: default_typing_tool(),
        external_script_path: None,
        chinese_script: default_chinese_script(),
        extra_recording_buffer_ms: 0,
        overlay_style: default_overlay_style(),
        ai: Default::default(),
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        get_default_settings()
    }
}

impl AppSettings {
    /// Whether this launch starts with no window: the start-hidden setting, or `--start-hidden`
    /// (`cli_start_hidden`). setup and the macOS activation policy both ask this one place.
    /// vc-hunt-M27: never before first run is done (a fresh install, or setup left halfway), so
    /// the window shows and first run appears; a saved choice counts once setup is done.
    pub fn starts_hidden(&self, cli_start_hidden: bool) -> bool {
        self.onboarding_completed && (self.start_hidden || cli_start_hidden)
    }
}

/// Startup entry point. Same load-or-create/salvage/migrate behavior as
/// `get_settings`; kept as a named alias for call-site clarity, plus a
/// one-time debug dump of the loaded settings.
pub fn load_or_create_app_settings(app: &AppHandle) -> AppSettings {
    let settings = get_settings(app);
    debug!("Loaded settings: {:?}", settings);
    settings
}

/// The settings now; the defaults while the file can't be read (`read_settings`).
pub fn get_settings(app: &AppHandle) -> AppSettings {
    read_settings(app).unwrap_or_else(get_default_settings)
}

/// A read brought speech back to this PC; the notice waits until the app can show it.
static SPEECH_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether that happened since the last ask.
pub fn take_speech_back() -> bool {
    SPEECH_BACK.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// `get_settings`, but `None` while the settings file is there and can't be read, for a caller that
/// must not take the defaults for the user's settings.
pub fn read_settings(app: &AppHandle) -> Option<AppSettings> {
    let path = crate::portable::store_path(SETTINGS_STORE_PATH);
    let mut file = settings_file();
    let Some(entries) = cached_entries(&mut file, &path) else {
        // vc-set-M2: the file is held by another program. This read gets the defaults (an existing
        // user's: setup counts as done), and nothing is saved or copied over the file.
        return None;
    };

    // Settings reads also persist one-time migrations. Migration helpers are
    // idempotent, so this converges after the first read of an older store.
    // d174: before anything below can write the old keys away.
    pre17_copy_before_write(&path, entries.get("settings"));
    // d205: a damaged file is repaired here, key by key, once: the read that found the damage
    // noted it, and this read takes it.
    let mut found = damage().take();
    let StoreRead {
        settings,
        write_back,
        unusable_file,
        reset,
        speech_back,
    } = repair_read(
        entries.get("settings"),
        found.as_ref().is_some_and(|d| d.cut),
        found.is_some(),
        settings_file_existed_at_start(),
    );
    if found.is_none() && (unusable_file || !reset.is_empty()) {
        // A whole file with settings that couldn't be read is damaged too.
        found = Some(Damage {
            cut: false,
            bytes: None,
            handed_over: false,
        });
    }
    let mut notice = None;
    if let Some(found) = &mut found {
        // Handed over before the repaired settings are: the writer keeps the copy first, and a
        // copy that fails stops every save over the damaged file.
        keep_copy_once(&path, found, entries);
        warn!("{}", repair_log_line(&reset));
        notice = repair_notice(&reset);
    }
    if write_back {
        entries.insert("settings".into(), serde_json::to_value(&settings).unwrap());
        save_settings_file_later(&path, entries);
    }
    drop(file);
    if speech_back {
        SPEECH_BACK.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    if let Some(notice) = notice {
        raise_repair_notice(app, notice);
    }

    Some(settings)
}

/// What one read of the settings store gives.
#[derive(Debug)]
struct StoreRead {
    settings: AppSettings,
    /// The settings must be written back to the store.
    write_back: bool,
    /// The file was there but held nothing usable, and defaults are about to replace it.
    unusable_file: bool,
    /// d205: the AppSettings fields that went back to their defaults because the file was damaged,
    /// in field order.
    reset: Vec<String>,
    /// The file had a speech feature at an address, which now runs on this PC.
    speech_back: bool,
}

/// The settings a read of the store gives.
/// `stored` is the store's `settings` value, or `None` when it has none: no file yet, a file
/// that couldn't be read (the store plugin ignores load errors and starts empty), or a file
/// without that key. `file_existed` says whether settings_store.json was there when this
/// start began, before anything could create it.
fn settings_from_store(stored: Option<&serde_json::Value>, file_existed: bool) -> StoreRead {
    let Some(settings_value) = stored else {
        let mut settings = get_default_settings();
        // No file means first run. A file that is there but gives no settings is an existing
        // user's: setup counts as done (the defaults' value) and the file is copied aside.
        if !file_existed {
            settings.onboarding_completed = false;
        }
        // d205: an existing user's settings all went back to their defaults.
        let reset = if file_existed {
            settings_field_order().to_vec()
        } else {
            Vec::new()
        };
        return StoreRead {
            settings,
            write_back: true,
            unusable_file: file_existed,
            reset,
            speech_back: false,
        };
    };
    if !settings_value.is_object() {
        // Nothing to salvage: the defaults, so setup counts as done. get_settings logs the one
        // line about the copy.
        return StoreRead {
            settings: get_default_settings(),
            write_back: true,
            unusable_file: true,
            reset: settings_field_order().to_vec(),
            speech_back: false,
        };
    }
    let (mut settings, mut updated, dropped) =
        match serde_json::from_value::<AppSettings>(settings_value.clone()) {
            Ok(settings) => (settings, false, Vec::new()),
            Err(e) => {
                warn!(
                    "Failed to parse stored settings ({}); salvaging valid fields",
                    serde_error_log_text(&e)
                );
                let (settings, dropped) = salvage_settings_dropping(settings_value);
                (settings, true, dropped)
            }
        };

    if apply_settings_migrations(&mut settings, settings_value) {
        updated = true;
    }

    // Merge in any bindings added since this store was written.
    for (key, value) in get_default_settings().bindings {
        if let std::collections::hash_map::Entry::Vacant(entry) = settings.bindings.entry(key) {
            debug!("Adding missing binding: {}", entry.key());
            entry.insert(value);
            updated = true;
        }
    }

    StoreRead {
        settings,
        write_back: updated,
        unusable_file: false,
        reset: in_field_order(&dropped),
        speech_back: false,
    }
}

/// d205: a settings file's bytes, read as far as they go.
#[derive(Debug, Default)]
struct ParsedFile {
    entries: SettingsEntries,
    /// The file parsed whole, as written: no byte-order mark, nothing cut off or broken.
    whole: bool,
    /// The file was cut off or broken, so settings after that point were lost (a byte-order mark
    /// alone loses nothing).
    cut: bool,
}

/// d205: reads a settings file's bytes as far as they go: whole if it parses; past a byte-order
/// mark; else entry by entry up to where it was cut off or broke (`read_object_partly`).
fn parse_settings_file(bytes: &[u8]) -> ParsedFile {
    if let Ok(entries) = serde_json::from_slice(bytes) {
        return ParsedFile {
            entries,
            whole: true,
            cut: false,
        };
    }
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if let Ok(entries) = serde_json::from_slice(body) {
        return ParsedFile {
            entries,
            whole: false,
            cut: false,
        };
    }
    ParsedFile {
        entries: read_object_partly(body, 0).0.into_iter().collect(),
        whole: false,
        cut: true,
    }
}

/// d205: the settings a read file gives, repaired key by key, and the fields that went back to
/// their defaults: those that couldn't be read and, past a cut, those the file no longer has.
/// (The app reads through `cached_entries` and `repair_read`; the tests from bytes.)
#[cfg(test)]
fn settings_from_file(parsed: &ParsedFile, file_existed: bool) -> StoreRead {
    repair_read(
        parsed.entries.get("settings"),
        parsed.cut,
        !parsed.whole,
        file_existed,
    )
}

/// `settings_from_file` for the settings value a read found, `cut` when the file was cut off,
/// `damaged` when it wasn't whole. A damaged file is always saved back repaired, so the next start
/// finds it whole.
fn repair_read(
    stored: Option<&serde_json::Value>,
    cut: bool,
    damaged: bool,
    file_existed: bool,
) -> StoreRead {
    let mut read = settings_from_store(stored, file_existed);
    read.write_back |= damaged;
    // A cut inside the AI choices can take the agent's and leave the block: they count as one.
    let ai = stored.and_then(|settings| settings.get("ai"));
    let ai_lost = cut && !ai.is_some_and(AiSettings::whole_in);
    if let (true, Some(serde_json::Value::Object(kept))) = (cut, stored) {
        let lost: Vec<String> = settings_field_order()
            .iter()
            .filter(|f| {
                !kept.contains_key(f.as_str())
                    || read.reset.contains(f)
                    || (ai_lost && f.as_str() == "ai")
            })
            .cloned()
            .collect();
        read.reset = lost;
    }
    // Speech saved at an address reads as built in (`AiSettings`); written back, so it is told once.
    read.speech_back = ai.is_some_and(crate::ai_config::speech_was_elsewhere);
    read.write_back |= read.speech_back;
    // Choices that were lost aren't known to be today's: nothing goes online by a repair.
    if ai_lost || read.reset.iter().any(|field| field == "ai") {
        read.settings.ai = AiSettings::from_fn(AiFeature::safe_choice);
    }
    read
}

fn skip_whitespace(bytes: &[u8], mut at: usize) -> usize {
    while matches!(bytes.get(at).copied(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
}

/// Where the JSON value starting at `at` ends (one past its last byte), by its brackets and quotes
/// only; `None` when the bytes run out first.
fn json_value_end(bytes: &[u8], at: usize) -> Option<usize> {
    let string_end = |from: usize| -> Option<usize> {
        let mut i = from + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return Some(i + 1),
                _ => i += 1,
            }
        }
        None
    };
    match *bytes.get(at)? {
        b'"' => string_end(at),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut i = at;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i = string_end(i)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            None
        }
        _ => {
            let end = bytes[at..]
                .iter()
                .position(|&b| matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'))
                .map_or(bytes.len(), |n| at + n);
            (end > at).then_some(end)
        }
    }
}

/// d205: reads the JSON object at `at` entry by entry, in file order, as far as it goes. An entry
/// whose value is complete but can't be read is skipped (an object keeps the entries of its own
/// that can be); the bytes running out, or anything else out of place, ends the read there, and an
/// object cut midway keeps its own complete entries. Returns the entries and whether the object
/// was read to its closing brace.
fn read_object_partly(bytes: &[u8], at: usize) -> (Vec<(String, serde_json::Value)>, bool) {
    let mut entries = Vec::new();
    let mut i = skip_whitespace(bytes, at);
    if bytes.get(i) != Some(&b'{') {
        return (entries, false);
    }
    i = skip_whitespace(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return (entries, true);
    }
    loop {
        let Some(key_end) = (bytes.get(i) == Some(&b'"'))
            .then(|| json_value_end(bytes, i))
            .flatten()
        else {
            return (entries, false);
        };
        let Ok(key) = serde_json::from_slice::<String>(&bytes[i..key_end]) else {
            return (entries, false);
        };
        i = skip_whitespace(bytes, key_end);
        if bytes.get(i) != Some(&b':') {
            return (entries, false);
        }
        i = skip_whitespace(bytes, i + 1);
        let end = json_value_end(bytes, i);
        match end.and_then(|end| serde_json::from_slice(&bytes[i..end]).ok()) {
            Some(value) => entries.push((key, value)),
            None if bytes.get(i) == Some(&b'{') => {
                let inner = read_object_partly(bytes, i).0;
                entries.push((key, serde_json::Value::Object(inner.into_iter().collect())));
            }
            None => {}
        }
        let Some(end) = end else {
            return (entries, false);
        };
        i = skip_whitespace(bytes, end);
        match bytes.get(i) {
            Some(b',') => i = skip_whitespace(bytes, i + 1),
            Some(b'}') => return (entries, true),
            _ => return (entries, false),
        }
    }
}

/// The name of the copy kept of a settings file that couldn't be used, beside the original.
const DAMAGED_SETTINGS_COPY: &str = "settings_store.damaged.json";

/// d205: keeps `bytes`, a damaged settings file's, as a copy beside `original`.
/// Never over an earlier copy: settings_store.damaged.json if it is free, else the first free
/// settings_store.damaged-N.json (N from 2). Flushed to disk before it returns.
fn keep_damaged_bytes(original: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    const MOST_COPIES: u32 = 1_000;
    for n in 1..=MOST_COPIES {
        let name = if n == 1 {
            DAMAGED_SETTINGS_COPY.to_string()
        } else {
            DAMAGED_SETTINGS_COPY.replace(".json", &format!("-{n}.json"))
        };
        let copy = original.with_file_name(name);
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        if let Err(e) = written {
            drop(file);
            let _ = std::fs::remove_file(&copy);
            return Err(e);
        }
        return Ok(copy);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "every damaged-copy name is taken",
    ))
}

/// The log line about the damaged copy. It names the copy or the failure, never anything read
/// from the file: on failure only the error's kind, never its message. (A kept copy is in the
/// repair's own line; the writer logs a failed one.)
fn damaged_copy_log_line(result: &std::io::Result<std::path::PathBuf>) -> String {
    match result {
        Ok(copy) => format!(
            "settings: the settings file was damaged; kept a copy at {} before saving the \
             repaired settings",
            copy.display()
        ),
        Err(e) => format!(
            "settings: the settings file was damaged; copying it to {} failed ({:?}); the \
             damaged file is not saved over, and changes stay unsaved until Whisper restarts",
            DAMAGED_SETTINGS_COPY,
            e.kind()
        ),
    }
}

/// d174: the one copy kept of a settings file from before #17, beside the original.
const PRE17_SETTINGS_COPY: &str = "settings_store.pre17.json";

/// Copies the settings file to settings_store.pre17.json beside it, once (d174): only when the
/// stored settings still hold a key this version drops, and only when no copy is there yet. A
/// copy that is there is never overwritten. Gives the copy's path when this call made it.
fn keep_pre17_copy(
    original: &std::path::Path,
    stored: Option<&serde_json::Value>,
) -> std::io::Result<Option<std::path::PathBuf>> {
    use std::io::Write;
    let holds_dropped = stored
        .and_then(|s| s.as_object())
        .is_some_and(|map| DROPPED_KEYS.iter().any(|key| map.contains_key(*key)));
    if !holds_dropped || !original.is_file() {
        return Ok(None);
    }
    let copy = original.with_file_name(PRE17_SETTINGS_COPY);
    let bytes = without_old_keys(&std::fs::read(original)?);
    // create_new: never replace a copy, even one that appears meanwhile.
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
        Err(e) => return Err(e),
    };
    if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        // A half-written copy would stand for good as if it were whole: take it away so the next
        // start tries again.
        let _ = std::fs::remove_file(&copy);
        return Err(e);
    }
    Ok(Some(copy))
}

/// Makes the pre17 copy of `original`, the file about to be replaced, when its stored settings
/// still hold the old keys, and logs one line when it does or fails (the copy's path or the
/// error's kind, never the file's content). A failed copy doesn't stop the write. The copy goes
/// beside `original` as settings_store.pre17.json.
fn pre17_copy_before_write(original: &std::path::Path, stored: Option<&serde_json::Value>) {
    match keep_pre17_copy(original, stored) {
        Ok(Some(copy)) => log::info!(
            "settings: kept a copy of the settings from before this version at {}",
            copy.display()
        ),
        Ok(None) => {}
        Err(e) => warn!(
            "settings: copying the settings from before this version to {} failed ({:?})",
            PRE17_SETTINGS_COPY,
            e.kind()
        ),
    }
}

/// whisper.db's note that `clean_kept_copies` is done.
const KEPT_COPIES_CLEANED: &str = "settings.kept_copies_cleaned";

/// Whether `name` is one of the copies this file sets aside: settings_store.pre17.json,
/// settings_store.damaged.json or settings_store.damaged-N.json (`keep_damaged_bytes`).
fn is_kept_copy(name: &str) -> bool {
    let number = name
        .strip_prefix("settings_store.damaged-")
        .and_then(|rest| rest.strip_suffix(".json"));
    name == PRE17_SETTINGS_COPY
        || name == DAMAGED_SETTINGS_COPY
        || number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Takes the old post-processing page's settings, its plain-text API keys among them, out of the
/// copies earlier versions set aside beside the settings file. Once: whisper.db notes it, unless a
/// copy couldn't be read or saved, which the next start tries again.
pub fn clean_kept_copies_once(db: &crate::store::db::Db) {
    clean_copies_once_beside(&crate::portable::store_path(SETTINGS_STORE_PATH), db);
}

fn clean_copies_once_beside(original: &Path, db: &crate::store::db::Db) {
    match db.read_setting(KEPT_COPIES_CLEANED) {
        Ok(None) => {}
        Ok(Some(_)) => return,
        Err(e) => return warn!("settings: the kept copies wait for the next start: {e:#}"),
    }
    if clean_kept_copies(original) {
        if let Err(e) = db.set_setting(KEPT_COPIES_CLEANED, "1") {
            warn!("settings: the cleaned copies couldn't be noted: {e:#}");
        }
    }
}

/// `clean_copy` on each copy beside `original`; false when one is to be tried again. The log names
/// files and kinds of failure, never anything read from a file.
fn clean_kept_copies(original: &Path) -> bool {
    let Some(dir) = original.parent() else {
        return true;
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
        Err(e) => {
            warn!("settings: looking for kept copies failed ({:?})", e.kind());
            return false;
        }
    };
    let mut done = true;
    // Listed first: cleaning one adds and removes a temp file in this folder.
    let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
    for name in names.iter().filter_map(|n| n.to_str()) {
        if !is_kept_copy(name) {
            continue;
        }
        match clean_copy(&dir.join(name)) {
            Ok(CopyCleaned::Yes) => log::info!("settings: old settings removed from {name}"),
            Ok(CopyCleaned::NothingThere) => {}
            Ok(CopyCleaned::CannotTell) => {
                warn!("settings: {name} is too damaged to clean; it is left as it is")
            }
            Err(e) => {
                warn!("settings: cleaning {name} failed ({:?})", e.kind());
                done = false;
            }
        }
    }
    done
}

#[derive(Debug, PartialEq, Eq)]
enum CopyCleaned {
    Yes,
    NothingThere,
    /// The old keys are in it, but not where they end.
    CannotTell,
}

/// Removes the `post_process_*` entries of the settings in `copy` and keeps every other one. In a
/// copy that isn't whole JSON only the API keys' value is emptied; every other byte stays.
fn clean_copy(copy: &Path) -> std::io::Result<CopyCleaned> {
    let bytes = std::fs::read(copy)?;
    let Ok(mut file) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        // A crash can leave a file's tail as zeros: they are where its text was cut off.
        let text = bytes
            .iter()
            .rposition(|b| *b != 0)
            .map_or(0, |last| last + 1);
        let (text, zeros) = bytes.split_at(text);
        let Some(mut cleaned) = empty_old_keys(text, old_keys_end) else {
            return Ok(CopyCleaned::CannotTell);
        };
        cleaned.extend_from_slice(zeros);
        if cleaned == bytes {
            return Ok(CopyCleaned::NothingThere);
        }
        write_file_atomic(copy, &cleaned)?;
        return Ok(CopyCleaned::Yes);
    };
    let Some(settings) = file.get_mut("settings").and_then(|s| s.as_object_mut()) else {
        return Ok(CopyCleaned::NothingThere);
    };
    let before = settings.len();
    settings.retain(|key, _| !key.starts_with(OLD_POST_PROCESS));
    if settings.len() == before {
        return Ok(CopyCleaned::NothingThere);
    }
    write_file_atomic(copy, &serde_json::to_vec_pretty(&file)?)?;
    Ok(CopyCleaned::Yes)
}

/// d205: the notice for a repair at load: none when every setting was recovered; else one warning
/// in the Settings slot naming the settings that went back to their defaults (field names, one per
/// line, in field order; never a value). The app shows it until the user dismisses it.
fn repair_notice(reset: &[String]) -> Option<crate::notices::Notice> {
    use crate::notices::{Notice, NoticeCode, NoticeSource};
    if reset.is_empty() {
        return None;
    }
    Some(
        Notice::new(NoticeCode::SettingsRepaired, NoticeSource::Settings)
            .with_detail(reset.join("\n")),
    )
}

/// d205: shows the repair's notice, off the caller's thread: the tray's refresh reads settings, so
/// it never runs under this read's locks.
fn raise_repair_notice(app: &AppHandle, notice: crate::notices::Notice) {
    use tauri::Manager;
    if app.try_state::<crate::notices::NoticeStore>().is_none() {
        warn!("settings: the repair's notice can't be shown yet (no notice store)");
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("settings-repair-notice".into())
        .spawn(move || crate::notices::raise_without_overlay(&app, notice));
    if let Err(e) = spawned {
        warn!(
            "settings: the repair's notice wasn't shown ({:?})",
            e.kind()
        );
    }
}

/// d205: the one log line about a repair at load: which settings went back to their defaults, by
/// field name only (never a value), or that every setting was recovered; and the copy.
fn repair_log_line(reset: &[String]) -> String {
    let kept = if reset.is_empty() {
        "every setting was recovered".to_string()
    } else if reset.len() == settings_field_order().len() {
        "every setting went back to its default".to_string()
    } else {
        format!(
            "{} went back to their defaults: {}",
            reset.len(),
            reset.join(", ")
        )
    };
    format!(
        "settings: the settings file was damaged and is repaired; {kept}; a copy of it is kept \
         beside it ({DAMAGED_SETTINGS_COPY} or the next free name) before the repair is saved"
    )
}

/// A serde_json error for the log: its kind and position only. Its message can quote a stored
/// value (e.g. an API key in an unknown variant), so it is never logged (vc-t16on-L1).
fn serde_error_log_text(e: &serde_json::Error) -> String {
    format!(
        "{:?} error at line {}, column {}",
        e.classify(),
        e.line(),
        e.column()
    )
}

/// The settings file's top-level entries (`settings` is the one in use).
type SettingsEntries = serde_json::Map<String, serde_json::Value>;

/// settings_store.json in memory, as last read or written: read once, on first use, and written
/// only through `save_settings_file`. The store plugin used to hold it, but it wrote the file with
/// a plain overwrite (after each change, and again at exit) with no way to change how, so a crash
/// midway could leave half a file.
static SETTINGS_FILE: std::sync::Mutex<Option<SettingsEntries>> = std::sync::Mutex::new(None);

fn settings_file() -> std::sync::MutexGuard<'static, Option<SettingsEntries>> {
    SETTINGS_FILE.lock().unwrap_or_else(|e| e.into_inner())
}

/// vc-set-M2: how many times a settings file that can't be opened is tried, [`READ_RETRY_WAIT`]
/// apart, before this read gives up (another program, such as an antivirus scan, may hold it).
const READ_TRIES: u32 = 10;
const READ_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// The settings file, read as far as it goes (`parse_settings_file`, d205). A missing file gives no
/// entries and is whole: `settings_from_store` decides what that means. vc-set-M2: a file that is
/// there but can't be read (held by another program) is tried again for about a second, then is
/// an error: it is never taken for an empty or damaged file.
fn read_settings_file(path: &Path) -> std::io::Result<(ParsedFile, Vec<u8>)> {
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(path) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let none = ParsedFile {
                    whole: true,
                    ..ParsedFile::default()
                };
                return Ok((none, Vec::new()));
            }
            Err(e) => {
                tries += 1;
                if tries >= READ_TRIES {
                    return Err(e);
                }
                std::thread::sleep(READ_RETRY_WAIT);
            }
        }
    };
    // A damaged file is logged once, when the next settings read repairs it (d205).
    Ok((parse_settings_file(&bytes), bytes))
}

/// d205: what the last read of the settings file found wrong with it, until the next settings read
/// repairs it; and whether its copy was handed to the writer. Changed only under the settings lock.
#[derive(Debug)]
struct Damage {
    /// Settings after a cut were lost (`ParsedFile::cut`).
    cut: bool,
    /// The damaged file as read; `None` for a whole file with a setting that can't be read, whose
    /// entries are copied instead.
    bytes: Option<Vec<u8>>,
    /// Its copy was handed to the writer, to be kept before any save.
    handed_over: bool,
}

static DAMAGE: std::sync::Mutex<Option<Damage>> = std::sync::Mutex::new(None);

fn damage() -> std::sync::MutexGuard<'static, Option<Damage>> {
    DAMAGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// d205: hands the damaged file's copy to the writer, once, before anything is saved over it
/// (the writer keeps it first, off this thread). `entries` stand in for a file read whole.
fn keep_copy_once(path: &Path, damage: &mut Damage, entries: &SettingsEntries) {
    if damage.handed_over {
        return;
    }
    let bytes = match damage.bytes.take() {
        Some(bytes) => bytes,
        None => serde_json::to_vec_pretty(entries).unwrap_or_default(),
    };
    settings_writer().keep(path, without_old_keys(&bytes));
    damage.handed_over = true;
}

/// vc-set-M2: the settings file's entries, read on first use into `file`. None while the file is
/// there but can't be read (another program holds it): nothing may be saved over it then, and the
/// next call reads it again. d205: a file that isn't whole is noted as damage, for the next
/// settings read to repair.
fn cached_entries<'a>(
    file: &'a mut Option<SettingsEntries>,
    path: &Path,
) -> Option<&'a mut SettingsEntries> {
    if file.is_none() {
        match read_settings_file(path) {
            Ok((parsed, bytes)) => {
                if !parsed.whole {
                    *damage() = Some(Damage {
                        cut: parsed.cut,
                        bytes: Some(bytes),
                        handed_over: false,
                    });
                }
                *file = Some(parsed.entries);
            }
            Err(e) => {
                warn!(
                    "settings: the settings file is there but couldn't be read ({:?}); it is left as it is and read again next time",
                    e.kind()
                );
                return None;
            }
        }
    }
    file.as_mut()
}

/// Writes a file's bytes (`SettingsWriter::write`).
type WriteFile = Box<dyn Fn(&Path, &[u8]) -> std::io::Result<()> + Send + Sync>;
/// Keeps a copy of a file's bytes and says where (`SettingsWriter::keep`).
type KeepCopy = Box<dyn Fn(&Path, &[u8]) -> std::io::Result<PathBuf> + Send + Sync>;

/// vc-set-M1 (d197): what writes the settings file. A save hands over the file's bytes and returns:
/// the caller (often the main thread, holding the settings lock) never waits for the disk. One
/// thread writes, the newest save first: a save that is still waiting when a newer one comes is
/// replaced by it. `flush` waits for what is handed over to be written (at exit).
pub(crate) struct SettingsWriter {
    write: WriteFile,
    /// d205: keeps a damaged file's copy beside it (`keep_damaged_bytes`).
    keep: KeepCopy,
    slot: std::sync::Mutex<WriterSlot>,
    changed: std::sync::Condvar,
}

/// The writer's state, under its own lock (never the settings lock).
#[derive(Default)]
struct WriterSlot {
    /// d205: damaged files' copies to keep (the file, its bytes), always before any save.
    copies: Vec<(PathBuf, Vec<u8>)>,
    /// The newest save not yet taken by the thread, with its ticket.
    next: Option<(PathBuf, Vec<u8>, u64)>,
    /// vc-hunt-L35: the last ticket handed out (tickets count up from 1).
    handed: u64,
    /// vc-hunt-L35: the last save finished: its ticket, and whether it reached the disk.
    last: Option<(u64, bool)>,
    /// The thread is writing one now.
    writing: bool,
    started: bool,
    /// d205: files whose damaged copy couldn't be kept: never saved over.
    blocked: Vec<PathBuf>,
}

/// What the writer takes from its slot: every copy waiting, else the newest save.
enum WriterJob {
    Copies(Vec<(PathBuf, Vec<u8>)>),
    Save(PathBuf, Vec<u8>, u64),
}

impl WriterSlot {
    fn take_job(&mut self) -> Option<WriterJob> {
        if !self.copies.is_empty() {
            return Some(WriterJob::Copies(std::mem::take(&mut self.copies)));
        }
        let (path, bytes, ticket) = self.next.take()?;
        Some(WriterJob::Save(path, bytes, ticket))
    }
}

impl SettingsWriter {
    pub(crate) fn new(
        write: impl Fn(&Path, &[u8]) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> std::sync::Arc<SettingsWriter> {
        Self::with_keep(write, keep_damaged_bytes)
    }

    /// `new`, with what keeps a damaged file's copy.
    pub(crate) fn with_keep(
        write: impl Fn(&Path, &[u8]) -> std::io::Result<()> + Send + Sync + 'static,
        keep: impl Fn(&Path, &[u8]) -> std::io::Result<PathBuf> + Send + Sync + 'static,
    ) -> std::sync::Arc<SettingsWriter> {
        std::sync::Arc::new(SettingsWriter {
            write: Box::new(write),
            keep: Box::new(keep),
            slot: std::sync::Mutex::new(WriterSlot::default()),
            changed: std::sync::Condvar::new(),
        })
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, WriterSlot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hands `bytes` over to be written to `path`, replacing a save that still waits. Returns the
    /// save's ticket, for `wait_saved`.
    pub(crate) fn save(self: &std::sync::Arc<Self>, path: &Path, bytes: Vec<u8>) -> u64 {
        let mut slot = self.slot();
        slot.handed += 1;
        let ticket = slot.handed;
        slot.next = Some((path.to_path_buf(), bytes, ticket));
        self.go(slot);
        ticket
    }

    /// d205: hands over a copy of the damaged file at `original` (its `bytes`), to be kept beside
    /// it before any save to it is written. If it can't be kept, no save goes over that file.
    pub(crate) fn keep(self: &std::sync::Arc<Self>, original: &Path, bytes: Vec<u8>) {
        let mut slot = self.slot();
        slot.copies.push((original.to_path_buf(), bytes));
        self.go(slot);
    }

    /// Starts the thread on first use and wakes it. With no thread, what is handed over is done
    /// here, copies first, as before (logged, kind only).
    fn go<'a>(self: &'a std::sync::Arc<Self>, mut slot: std::sync::MutexGuard<'a, WriterSlot>) {
        if !slot.started {
            let me = std::sync::Arc::clone(self);
            match std::thread::Builder::new()
                .name("settings-writer".into())
                .spawn(move || me.run())
            {
                Ok(_) => slot.started = true,
                Err(e) => {
                    warn!(
                        "settings: the settings writer didn't start ({:?})",
                        e.kind()
                    );
                    while let Some(job) = slot.take_job() {
                        drop(slot);
                        self.do_job(job);
                        slot = self.slot();
                    }
                    return;
                }
            }
        }
        drop(slot);
        self.changed.notify_all();
    }

    fn run(&self) {
        loop {
            let job = {
                let mut slot = self.slot();
                loop {
                    if let Some(job) = slot.take_job() {
                        slot.writing = true;
                        break job;
                    }
                    slot = self.changed.wait(slot).unwrap_or_else(|e| e.into_inner());
                }
            };
            self.do_job(job);
            self.slot().writing = false;
            self.changed.notify_all();
        }
    }

    fn do_job(&self, job: WriterJob) {
        match job {
            WriterJob::Copies(copies) => {
                for (original, bytes) in copies {
                    if let Err(e) = (self.keep)(&original, &bytes) {
                        warn!("{}", damaged_copy_log_line(&Err(e)));
                        self.slot().blocked.push(original);
                    }
                }
            }
            WriterJob::Save(path, bytes, ticket) => {
                let saved = if self.slot().blocked.contains(&path) {
                    warn!(
                        "settings: a change wasn't saved: the damaged settings file couldn't be \
                         copied, so it isn't saved over"
                    );
                    false
                } else {
                    self.write_logged(&path, &bytes)
                };
                // vc-hunt-L35: what `wait_saved` answers with.
                self.slot().last = Some((ticket, saved));
            }
        }
    }

    /// Writes the file; whether it was written (a failure is logged, kind only).
    fn write_logged(&self, path: &Path, bytes: &[u8]) -> bool {
        match (self.write)(path, bytes) {
            Ok(()) => true,
            Err(e) => {
                warn!(
                    "settings: saving the settings file failed ({:?}); the previous file is kept",
                    e.kind()
                );
                false
            }
        }
    }

    /// vc-hunt-L35: waits up to `within` for the save with this `ticket` to finish, and says
    /// whether it reached the disk. A newer save that replaced it, or finished after it, answers
    /// for it: it holds the same change. A save blocked over a damaged file counts as failed.
    pub(crate) fn wait_saved(
        &self,
        ticket: u64,
        within: std::time::Duration,
    ) -> Result<(), String> {
        let deadline = std::time::Instant::now() + within;
        let mut slot = self.slot();
        loop {
            if let Some((done, saved)) = slot.last {
                if done >= ticket {
                    return if saved {
                        Ok(())
                    } else {
                        Err("the settings file couldn't be written".into())
                    };
                }
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err("the settings file wasn't written in time".into());
            }
            slot = self
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Waits up to `within` for every save handed over to be written; whether they were.
    pub(crate) fn flush(&self, within: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + within;
        let mut slot = self.slot();
        while !slot.copies.is_empty() || slot.next.is_some() || slot.writing {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            slot = self
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }
}

/// The app's settings writer (vc-set-M1): `write_file_atomic`, on its own thread.
fn settings_writer() -> &'static std::sync::Arc<SettingsWriter> {
    static WRITER: std::sync::OnceLock<std::sync::Arc<SettingsWriter>> = std::sync::OnceLock::new();
    WRITER.get_or_init(|| SettingsWriter::new(write_file_atomic))
}

/// vc-set-M1: waits up to `within` for the settings saves handed over to be on disk. Called as the
/// app exits; a save still waiting after it is logged.
pub fn flush_settings_saves(within: std::time::Duration) {
    if !settings_writer().flush(within) {
        warn!("settings: a settings save was still being written as the app exited");
    }
}

/// vc-set-M1: hands the settings file's entries to the writer; the caller never waits for the
/// disk. Returns the save's ticket (vc-hunt-L35). A value that can't be serialized is logged and
/// not saved.
fn save_settings_file_later(path: &Path, entries: &SettingsEntries) -> Option<u64> {
    match serde_json::to_vec_pretty(entries) {
        Ok(bytes) => Some(settings_writer().save(path, bytes)),
        Err(e) => {
            warn!(
                "settings: the settings couldn't be prepared for saving ({})",
                serde_error_log_text(&e)
            );
            None
        }
    }
}

/// Writes the settings file as the store plugin did (pretty JSON), but never half of it. The app
/// saves through `save_settings_file_later`; the tests save directly.
#[cfg(test)]
fn save_settings_file(path: &Path, entries: &SettingsEntries) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(entries)?;
    write_file_atomic(path, &bytes)
}

/// The temp file a settings save writes first, in the same folder.
fn temp_file_for(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

/// Writes `bytes` to `path` so it is never left half-written: a temp file in the same folder,
/// flushed to disk, then renamed over the original (`std::fs::rename` replaces an existing file on
/// Windows too). On failure the original is untouched and the temp file is removed.
fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = temp_file_for(path);
    let result = write_and_flush(&tmp, bytes).and_then(|()| rename_retrying(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// vc-set-L1: renames `from` over `to`, tried [`READ_TRIES`] times [`READ_RETRY_WAIT`] apart (as
/// the read is): another program, such as an antivirus scan, may hold the settings file a moment.
fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                tries += 1;
                if tries >= READ_TRIES {
                    return Err(e);
                }
                std::thread::sleep(READ_RETRY_WAIT);
            }
        }
    }
}

/// Writes `bytes` to a new file at `path` and flushes it to disk before closing it.
fn write_and_flush(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Whether settings_store.json was there when this start began; set once by
/// `note_settings_file_at_start`.
static SETTINGS_FILE_AT_START: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Records whether the settings file is there. Called at startup right after the data folder is
/// known (`portable::init`) and before anything can create the file: the first save writes it.
pub fn note_settings_file_at_start() {
    let existed = crate::portable::store_path(SETTINGS_STORE_PATH).exists();
    let _ = SETTINGS_FILE_AT_START.set(existed);
    debug!("settings file at start: {existed}");
}

/// Whether the settings file was there at start. Unrecorded counts as there, so nothing is
/// ever treated as a first run by mistake.
fn settings_file_existed_at_start() -> bool {
    SETTINGS_FILE_AT_START.get().copied().unwrap_or(true)
}

/// Rebuilds settings from a store value that failed to deserialize as a whole.
/// Every stored field that is individually valid is kept; only broken values
/// (e.g. an enum variant written by a newer or older version) fall back to
/// their default. This means one bad field can never reset the rest of the
/// user's configuration (#1619).
#[cfg(test)]
fn salvage_settings(stored: &serde_json::Value) -> AppSettings {
    salvage_settings_dropping(stored).0
}

/// `salvage_settings`, with the fields it dropped (d205): each stored field that couldn't be read
/// and went back to its default, or every field when nothing could be reassembled.
fn salvage_settings_dropping(stored: &serde_json::Value) -> (AppSettings, Vec<String>) {
    let Some(stored_map) = stored.as_object() else {
        warn!("Stored settings are not a JSON object; falling back to defaults");
        return (get_default_settings(), settings_field_order().to_vec());
    };

    let mut merged = serde_json::to_value(get_default_settings())
        .expect("default settings serialize to a JSON object");
    let mut dropped = Vec::new();

    for (key, value) in stored_map {
        let previous = merged
            .as_object_mut()
            .expect("merged settings stay an object")
            .insert(key.clone(), value.clone());
        if serde_json::from_value::<AppSettings>(merged.clone()).is_err() {
            // Log only the key: values may hold secrets (e.g. API keys).
            warn!("Dropping invalid settings field '{key}', keeping its default");
            let map = merged
                .as_object_mut()
                .expect("merged settings stay an object");
            match previous {
                Some(previous) => map.insert(key.clone(), previous),
                None => map.remove(key),
            };
            dropped.push(key.clone());
        }
    }

    match serde_json::from_value(merged) {
        Ok(settings) => (settings, dropped),
        Err(e) => {
            warn!(
                "Failed to reassemble salvaged settings ({}); falling back to defaults",
                serde_error_log_text(&e)
            );
            (get_default_settings(), settings_field_order().to_vec())
        }
    }
}

/// d205: every AppSettings field name, in the order the struct declares them (the order its
/// serialization writes them).
fn settings_field_order() -> &'static [String] {
    static ORDER: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ORDER.get_or_init(|| {
        let bytes = serde_json::to_vec(&get_default_settings())
            .expect("default settings serialize to a JSON object");
        read_object_partly(&bytes, 0)
            .0
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    })
}

/// d205: `fields` in AppSettings field order, names that aren't fields left out, each once.
fn in_field_order(fields: &[String]) -> Vec<String> {
    settings_field_order()
        .iter()
        .filter(|f| fields.contains(f))
        .cloned()
        .collect()
}

fn apply_settings_migrations(
    settings: &mut AppSettings,
    settings_value: &serde_json::Value,
) -> bool {
    let mut updated = false;

    // An existing store without an onboarding value is an existing user's: setup counts as done
    // (#16, Q2 a). Whisper's first run never sets a model, so the selected model can't tell.
    if settings_value.get("onboarding_completed").is_none() {
        settings.onboarding_completed = true;
        updated = true;
    }

    // One-time What's New migration: migrations only run on an existing store
    // (fresh installs stamp the current version via get_default_settings). A
    // missing key here means a user upgrading from before it existed — blank it
    // so they see the current release's What's New, mirroring the onboarding
    // migration's explicit first-run-vs-upgrade decision.
    if settings_value.get("whats_new_last_seen_version").is_none() {
        settings.whats_new_last_seen_version = String::new();
        updated = true;
    }

    // One-time shortcut activation migration (only while the new key is
    // absent): the retired `push_to_talk` bool maps onto the two legacy modes so
    // upgrading users keep exactly the behavior they had. Only fresh installs
    // get the hold-or-toggle default.
    if settings_value.get("shortcut_activation").is_none() {
        if let Some(push_to_talk) = settings_value.get("push_to_talk").and_then(|v| v.as_bool()) {
            settings.shortcut_activation = if push_to_talk {
                ShortcutActivation::PushToTalk
            } else {
                ShortcutActivation::Toggle
            };
            updated = true;
        }
    }

    // The old post-processing page is gone: its settings, any saved API keys and its shortcut leave
    // the file with this read's save. (The keys are ones `AppSettings` no longer has.)
    let old_page = |key: &str| key.starts_with(OLD_POST_PROCESS);
    if settings_value
        .as_object()
        .is_some_and(|s| s.keys().any(|k| old_page(k)))
    {
        updated = true;
    }
    if settings.bindings.remove(OLD_POST_PROCESS_BINDING).is_some() {
        updated = true;
    }

    // One-time spoken languages backfill for users onboarded before it was asked.
    // The guess always includes English, so it never decides a transcription
    // (`effective_language` only uses a lone language). Must run before the
    // Chinese script migrations: it reads `zh-Hans`/`zh-Hant`, and they read it.
    if settings.onboarding_completed && settings.spoken_languages.is_empty() {
        settings.spoken_languages = guessed_spoken_languages(settings, settings_value);
        updated = true;
    }

    // One-time Chinese script migration: the script used to be chosen through
    // `zh-Hans`/`zh-Hant` language intents. Split those into the recognition
    // language and the script setting; every other upgrading user keeps the
    // unconverted output they had. Only fresh installs get the locale default.
    if settings_value.get("chinese_script").is_none() {
        settings.chinese_script = match settings.selected_language.as_str() {
            "zh-Hans" => ChineseScript::Simplified,
            "zh-Hant" => ChineseScript::TraditionalTw,
            _ => ChineseScript::AsTranscribed,
        };
        if settings.chinese_script != ChineseScript::AsTranscribed {
            settings.selected_language = "zh".to_string();
        }
        updated = true;
    }

    // One-time Traditional split: `traditional` took its regional forms from
    // what was spoken (Hong Kong's for Cantonese, Taiwan's for Mandarin).
    // Keep Hong Kong's for people who speak Cantonese or whose OS's first
    // Traditional Chinese language is Hong Kong's or Macau's. People who
    // dictated both now get one region's forms for both.
    if settings_value
        .get("chinese_script")
        .and_then(|v| v.as_str())
        == Some("traditional")
    {
        let hong_kong = settings.spoken_languages.iter().any(|l| l == "yue")
            || os_languages().iter().find_map(|tag| {
                match crate::chinese_script::chinese_script_for_locale(tag) {
                    Some(s @ (ChineseScript::TraditionalTw | ChineseScript::TraditionalHk)) => {
                        Some(s)
                    }
                    _ => None,
                }
            }) == Some(ChineseScript::TraditionalHk);
        settings.chinese_script = if hong_kong {
            ChineseScript::TraditionalHk
        } else {
            ChineseScript::TraditionalTw
        };
        updated = true;
    }

    let stored_schema_version = settings_value
        .get("settings_schema_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if stored_schema_version < 2 {
        // Schema 2 reset the old speech engine's GPU device (d149 removed the engine and the
        // setting); only the version stamp is left.
        settings.settings_schema_version = CURRENT_SETTINGS_SCHEMA_VERSION;
        updated = true;
    }
    if stored_schema_version < 3 {
        // Linux's default clipboard restore delay went from 60ms to 500ms.
        // Someone not pasting through the clipboard has never used the delay,
        // so give them the new default for when they switch to Shift+Insert.
        // People already pasting through the clipboard keep their value.
        #[cfg(target_os = "linux")]
        if settings.paste_delay_after_ms == 60
            && !matches!(
                settings.paste_method,
                PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert
            )
        {
            settings.paste_delay_after_ms = default_paste_delay_after_ms();
        }
        settings.settings_schema_version = CURRENT_SETTINGS_SCHEMA_VERSION;
        updated = true;
    }

    // One-time overlay migration (only while the new key is absent): the retired
    // overlay_position `none` meant "hide the overlay" → OverlayStyle::None; any
    // other position had it visible → Live. The position enum no longer has a
    // `none` variant (legacy "none" deserializes to Bottom via a serde alias), so
    // read the raw stored string to recover the old intent.
    if settings_value.get("overlay_style").is_none() {
        let was_hidden = settings_value
            .get("overlay_position")
            .and_then(|v| v.as_str())
            == Some("none");
        settings.overlay_style = if was_hidden {
            OverlayStyle::None
        } else {
            OverlayStyle::Live
        };
        updated = true;
    }

    updated
}

/// Likely spoken languages from existing settings and the OS; always includes English.
fn guessed_spoken_languages(
    settings: &AppSettings,
    settings_value: &serde_json::Value,
) -> Vec<String> {
    // Read the stored value: a missing key may hold the locale default, not a choice.
    let picked_script = settings_value
        .get("chinese_script")
        .and_then(|v| v.as_str())
        .is_some_and(|script| script != "as_transcribed");
    let intent = settings.selected_language.as_str();
    // A script says Chinese, unless the language they picked already does.
    let picked_chinese = crate::chinese_script::chinese_script_for_locale(intent).is_some();
    let tags = [
        (intent != "auto").then_some(intent),
        (picked_script && !picked_chinese).then_some("zh"),
        Some(settings.app_language.as_str()),
    ]
    .into_iter()
    .flatten()
    .chain(os_languages().iter().map(String::as_str));
    crate::system_languages::suggested_languages(tags)
}

/// The OS's languages; empty under test so migrations are deterministic.
fn os_languages() -> &'static [String] {
    if cfg!(test) {
        &[]
    } else {
        crate::system_languages::system_languages()
    }
}

pub fn write_settings(_app: &AppHandle, settings: AppSettings) {
    let _ = hand_settings_over(settings);
}

/// vc-hunt-L35: `write_settings`, then waits up to `within` for the save to reach the disk, and
/// says why it didn't. Never on the main thread: the caller waits for the disk.
pub fn write_settings_and_wait(
    _app: &AppHandle,
    settings: AppSettings,
    within: std::time::Duration,
) -> Result<(), String> {
    let ticket = hand_settings_over(settings)?;
    settings_writer().wait_saved(ticket, within)
}

/// Puts `settings` in the file's entries and hands them to the writer; the save's ticket, or why
/// nothing was handed over (logged). The settings file's lock is let go before any wait.
fn hand_settings_over(settings: AppSettings) -> Result<u64, String> {
    let path = crate::portable::store_path(SETTINGS_STORE_PATH);
    let mut file = settings_file();
    let Some(entries) = cached_entries(&mut file, &path) else {
        // vc-set-M2: never saved over a file that couldn't be read.
        warn!("settings: a change wasn't saved: the settings file couldn't be read");
        return Err("the settings file couldn't be read".into());
    };
    // d174: a write never drops the old keys before their one copy is made.
    pre17_copy_before_write(&path, entries.get("settings"));
    // d205: a damaged file is copied before this save goes over it (the next settings read still
    // repairs and tells).
    if let Some(found) = damage().as_mut() {
        keep_copy_once(&path, found, entries);
    }
    entries.insert("settings".into(), serde_json::to_value(&settings).unwrap());
    save_settings_file_later(&path, entries)
        .ok_or_else(|| "the settings couldn't be prepared for saving".to_string())
}

pub fn get_bindings(app: &AppHandle) -> HashMap<String, ShortcutBinding> {
    let settings = get_settings(app);

    settings.bindings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_settings_json() -> serde_json::Value {
        serde_json::to_value(get_default_settings()).unwrap()
    }

    /// Every field must survive a partial store: a missing key must never fail
    /// the whole-settings parse (#1619). `json!({})` is the extreme case.
    #[test]
    fn empty_store_parses_with_defaults() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({}))
            .expect("all AppSettings fields need serde defaults");
        assert_eq!(
            settings.shortcut_activation,
            ShortcutActivation::HoldOrToggle
        );
        assert_eq!(settings.hold_threshold_ms, default_hold_threshold_ms());
        assert!(!settings.audio_feedback);
        // Bindings default to empty; the load path merges the real defaults in.
        assert!(settings.bindings.is_empty());
    }

    /// Frozen snapshot of a real v0.9.0-era settings store, as written to
    /// disk. This pins backwards compatibility: it must always parse strictly
    /// (no salvage). Schema migrations may then rewrite fields whose native
    /// meaning changed.
    ///
    /// If a schema change breaks this test, do NOT just update the fixture —
    /// it stands in for the stores on users' machines. Add a
    /// `#[serde(alias)]`/`#[serde(other)]` or a one-time migration in
    /// `apply_settings_migrations` so old values keep loading, and only extend
    /// the fixture alongside that.
    #[test]
    fn frozen_v0_9_store_parses_strictly_then_migrates() {
        // Note "log_level": 2 — the legacy numeric format, kept deliberately.
        let stored: serde_json::Value = serde_json::from_str(
            r##"{
            "settings_schema_version": 1,
            "bindings": {
                "transcribe": {
                    "id": "transcribe",
                    "name": "Transcribe",
                    "description": "Converts your speech into text.",
                    "default_binding": "option+space",
                    "current_binding": "f13"
                },
                "transcribe_with_post_process": {
                    "id": "transcribe_with_post_process",
                    "name": "Transcribe with Post-Processing",
                    "description": "Converts your speech into text and applies AI post-processing.",
                    "default_binding": "option+shift+space",
                    "current_binding": "option+shift+space"
                },
                "cancel": {
                    "id": "cancel",
                    "name": "Cancel",
                    "description": "Cancels the current recording.",
                    "default_binding": "escape",
                    "current_binding": "escape"
                }
            },
            "push_to_talk": false,
            "audio_feedback": true,
            "audio_feedback_volume": 0.8,
            "sound_theme": "pop",
            "start_hidden": false,
            "autostart_enabled": true,
            "update_checks_enabled": true,
            "show_whats_new_on_update": true,
            "whats_new_last_seen_version": "0.9.0",
            "selected_model": "whisper-large-v3-turbo",
            "onboarding_completed": true,
            "always_on_microphone": false,
            "selected_microphone": "MacBook Pro Microphone",
            "clamshell_microphone": null,
            "selected_output_device": null,
            "translate_to_english": false,
            "selected_language": "en",
            "overlay_position": "bottom",
            "debug_mode": false,
            "log_level": 2,
            "custom_words": ["Whisper", "cjpais"],
            "model_unload_timeout": "min5",
            "word_correction_threshold": 0.18,
            "history_limit": 5,
            "recording_retention_period": "preserve_limit",
            "paste_method": "ctrl_v",
            "clipboard_handling": "dont_modify",
            "auto_submit": false,
            "auto_submit_key": "enter",
            "post_process_enabled": false,
            "post_process_provider_id": "openai",
            "post_process_providers": [
                {
                    "id": "openai",
                    "label": "OpenAI",
                    "base_url": "https://api.openai.com/v1",
                    "allow_base_url_edit": false,
                    "models_endpoint": null,
                    "supports_structured_output": true
                }
            ],
            "post_process_api_keys": { "openai": "" },
            "post_process_models": { "openai": "gpt-4o-mini" },
            "post_process_prompts": [
                { "id": "default", "name": "Default", "prompt": "Clean up the transcript." }
            ],
            "post_process_selected_prompt_id": null,
            "mute_while_recording": false,
            "append_trailing_space": false,
            "app_language": "en",
            "experimental_enabled": false,
            "lazy_stream_close": false,
            "keyboard_implementation": "whisper_keys",
            "show_tray_icon": true,
            "paste_delay_ms": 60,
            "typing_tool": "auto",
            "external_script_path": null,
            "custom_filler_words": null,
            "transcribe_accelerator": "gpu",
            "ort_accelerator": "auto",
            "transcribe_gpu_device": 0,
            "extra_recording_buffer_ms": 0,
            "vad_enabled": true,
            "overlay_style": "live"
        }"##,
        )
        .expect("fixture is valid JSON");

        let mut settings: AppSettings = serde_json::from_value(stored.clone())
            .expect("a stored v0.9.0 settings object must keep parsing strictly");

        // The old speech engine's keys in it (selected_model, the accelerator, the VAD, ...) are
        // no longer fields (d149): they are ignored, and the parse stays strict.
        assert_eq!(settings.bindings["transcribe"].current_binding, "f13");
        assert_eq!(settings.log_level, LogLevel::Debug);
        assert_eq!(settings.sound_theme, SoundTheme::Pop);
        assert_eq!(settings.selected_language, "en");
        assert_eq!(
            settings.custom_words,
            vec!["Whisper".to_string(), "cjpais".to_string()]
        );

        assert!(apply_settings_migrations(&mut settings, &stored));
        assert_eq!(
            settings.settings_schema_version,
            CURRENT_SETTINGS_SCHEMA_VERSION
        );
        // The retired push_to_talk bool (false in this fixture) becomes the
        // matching legacy mode rather than the new hold-or-toggle default.
        assert_eq!(settings.shortcut_activation, ShortcutActivation::Toggle);
    }

    #[test]
    fn salvage_preserves_valid_fields_when_one_value_is_invalid() {
        let mut stored = default_settings_json();
        let map = stored.as_object_mut().unwrap();
        map.insert("app_language".into(), serde_json::json!("de"));
        map.insert("onboarding_completed".into(), serde_json::json!(true));
        // An enum variant this build doesn't know, e.g. written by a newer
        // version before a downgrade.
        map.insert("sound_theme".into(), serde_json::json!("theremin"));
        stored["bindings"]["transcribe"]["current_binding"] = serde_json::json!("f13");

        // Precondition: this is exactly the whole-store parse failure from
        // #1619 that used to reset everything to defaults.
        assert!(serde_json::from_value::<AppSettings>(stored.clone()).is_err());

        let salvaged = salvage_settings(&stored);
        assert_eq!(salvaged.app_language, "de");
        assert!(salvaged.onboarding_completed);
        assert_eq!(salvaged.bindings["transcribe"].current_binding, "f13");
        assert_eq!(salvaged.sound_theme, default_sound_theme());
    }

    #[test]
    fn salvage_drops_only_wrong_typed_fields() {
        let mut stored = default_settings_json();
        let map = stored.as_object_mut().unwrap();
        map.insert("paste_delay_ms".into(), serde_json::json!("sixty"));
        map.insert("sound_theme".into(), serde_json::json!(42));
        map.insert("custom_words".into(), serde_json::json!(["whisper"]));

        assert!(serde_json::from_value::<AppSettings>(stored.clone()).is_err());

        let salvaged = salvage_settings(&stored);
        assert_eq!(salvaged.paste_delay_ms, default_paste_delay_ms());
        assert_eq!(salvaged.sound_theme, default_sound_theme());
        assert_eq!(salvaged.custom_words, vec!["whisper".to_string()]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_shortcuts_do_not_conflict_with_ibus_input_method_switch() {
        let defaults = get_default_settings();
        assert_eq!(
            defaults.bindings["transcribe"].current_binding,
            "ctrl+alt+space"
        );
    }

    #[test]
    fn salvage_of_poisoned_bindings_keeps_other_fields() {
        let mut stored = default_settings_json();
        let map = stored.as_object_mut().unwrap();
        // One malformed entry poisons the whole bindings map, but must not
        // take the rest of the settings down with it.
        map.insert(
            "bindings".into(),
            serde_json::json!({ "transcribe": { "id": 42 } }),
        );
        map.insert("app_language".into(), serde_json::json!("ja"));

        assert!(serde_json::from_value::<AppSettings>(stored.clone()).is_err());

        let salvaged = salvage_settings(&stored);
        assert_eq!(salvaged.app_language, "ja");
        let defaults = get_default_settings();
        assert_eq!(
            salvaged.bindings["transcribe"].current_binding,
            defaults.bindings["transcribe"].current_binding
        );
    }

    #[test]
    fn salvage_tolerates_unknown_keys() {
        let mut stored = default_settings_json();
        let map = stored.as_object_mut().unwrap();
        map.insert(
            "field_from_the_future".into(),
            serde_json::json!({ "nested": true }),
        );
        map.insert("app_language".into(), serde_json::json!("kept"));
        map.insert("sound_theme".into(), serde_json::json!("theremin"));

        let salvaged = salvage_settings(&stored);
        assert_eq!(salvaged.app_language, "kept");
        assert_eq!(salvaged.sound_theme, default_sound_theme());
    }

    #[test]
    fn salvage_of_non_object_store_falls_back_to_defaults() {
        for stored in [
            serde_json::json!("corrupt"),
            serde_json::json!(null),
            serde_json::json!([1, 2, 3]),
        ] {
            let salvaged = salvage_settings(&stored);
            assert_eq!(
                serde_json::to_value(&salvaged).unwrap(),
                default_settings_json()
            );
        }
    }

    #[test]
    fn default_settings_disable_auto_submit() {
        let settings = get_default_settings();
        assert!(!settings.auto_submit);
        assert_eq!(settings.auto_submit_key, AutoSubmitKey::Enter);
        assert_eq!(
            settings.settings_schema_version,
            CURRENT_SETTINGS_SCHEMA_VERSION
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn default_overlay_style_is_live_when_overlay_defaults_on() {
        let settings = get_default_settings();
        assert_eq!(settings.overlay_style, OverlayStyle::Live);
    }

    #[test]
    fn overlay_migration_keeps_disabled_overlay_off() {
        let mut settings = get_default_settings();

        // Legacy store: overlay was hidden via the retired position "none".
        let raw = serde_json::json!({
            "selected_model": "",
            "overlay_position": "none"
        });

        assert!(apply_settings_migrations(&mut settings, &raw));
        assert_eq!(settings.overlay_style, OverlayStyle::None);
    }

    #[test]
    fn legacy_none_overlay_position_deserializes_to_bottom() {
        // A persisted "none" must not fail the whole settings load; the serde
        // alias folds it onto Bottom (visibility is owned by overlay_style).
        let raw = serde_json::json!({ "overlay_position": "none" });
        let position: OverlayPosition =
            serde_json::from_value(raw.get("overlay_position").unwrap().clone())
                .expect("legacy \"none\" should deserialize, not error");
        assert_eq!(position, OverlayPosition::Bottom);
    }

    #[test]
    fn overlay_migration_promotes_enabled_overlay_to_live() {
        let mut settings = get_default_settings();
        settings.overlay_position = OverlayPosition::Top;
        settings.overlay_style = OverlayStyle::Minimal;

        let raw = serde_json::json!({
            "selected_model": "",
            "overlay_position": "top"
        });

        assert!(apply_settings_migrations(&mut settings, &raw));
        assert_eq!(settings.overlay_style, OverlayStyle::Live);
        assert_eq!(settings.overlay_position, OverlayPosition::Top);
    }

    #[test]
    fn chinese_script_migration_only_carries_over_legacy_intents() {
        for (intent, language, script) in [
            ("zh-Hans", "zh", ChineseScript::Simplified),
            ("zh-Hant", "zh", ChineseScript::TraditionalTw),
            ("auto", "auto", ChineseScript::AsTranscribed),
        ] {
            let mut settings = get_default_settings();
            settings.selected_language = intent.to_string();
            settings.chinese_script = ChineseScript::TraditionalTw;
            let raw = serde_json::json!({ "selected_language": intent });

            assert!(apply_settings_migrations(&mut settings, &raw));
            assert_eq!(settings.selected_language, language);
            assert_eq!(settings.chinese_script, script);
        }
    }

    /// Spoken languages backfilled for an onboarded upgrader with these stored
    /// settings (merged over the defaults, as a stored file deserializes).
    fn backfilled(stored: serde_json::Value) -> AppSettings {
        let mut raw = serde_json::json!({
            "onboarding_completed": true,
            "selected_language": "auto",
            "app_language": "en"
        });
        raw.as_object_mut()
            .unwrap()
            .extend(stored.as_object().unwrap().clone());
        let mut settings: AppSettings = serde_json::from_value(raw.clone()).unwrap();
        apply_settings_migrations(&mut settings, &raw);
        settings
    }

    #[test]
    fn spoken_languages_backfill_guesses_with_english_included() {
        for (stored, spoken) in [
            (
                serde_json::json!({ "selected_language": "de" }),
                vec!["de", "en"],
            ),
            (serde_json::json!({ "selected_language": "en" }), vec!["en"]),
            (
                serde_json::json!({ "selected_language": "zh-Hant" }),
                vec!["zh", "en"],
            ),
            (
                serde_json::json!({ "chinese_script": "traditional" }),
                vec!["zh", "en"],
            ),
            (
                serde_json::json!({ "chinese_script": "as_transcribed" }),
                vec!["en"],
            ),
            // A picked language leads, the app's follows.
            (
                serde_json::json!({ "selected_language": "fr", "app_language": "de" }),
                vec!["fr", "de", "en"],
            ),
        ] {
            assert_eq!(
                backfilled(stored.clone()).spoken_languages,
                spoken,
                "{stored}"
            );
        }
    }

    #[test]
    fn spoken_languages_backfill_keeps_cantonese_on_hong_kong_forms() {
        let settings = backfilled(serde_json::json!({
            "selected_language": "yue",
            "chinese_script": "traditional"
        }));

        assert_eq!(settings.spoken_languages, vec!["yue", "en"]);
        assert_eq!(settings.chinese_script, ChineseScript::TraditionalHk);
    }

    #[test]
    fn spoken_languages_backfill_leaves_chosen_and_unasked_alone() {
        let chosen = backfilled(serde_json::json!({
            "selected_language": "de",
            "spoken_languages": ["ja"]
        }));
        assert_eq!(chosen.spoken_languages, vec!["ja"]);

        let unasked = backfilled(serde_json::json!({
            "onboarding_completed": false,
            "selected_language": "de"
        }));
        assert!(unasked.spoken_languages.is_empty());
    }

    #[test]
    fn shortcut_activation_migration_maps_push_to_talk_true() {
        let mut settings = get_default_settings();
        let raw = serde_json::json!({
            "selected_model": "",
            "push_to_talk": true
        });

        assert!(apply_settings_migrations(&mut settings, &raw));
        assert_eq!(settings.shortcut_activation, ShortcutActivation::PushToTalk);
    }

    #[test]
    fn shortcut_activation_migration_maps_push_to_talk_false() {
        let mut settings = get_default_settings();
        let raw = serde_json::json!({
            "selected_model": "",
            "push_to_talk": false
        });

        assert!(apply_settings_migrations(&mut settings, &raw));
        assert_eq!(settings.shortcut_activation, ShortcutActivation::Toggle);
    }

    #[test]
    fn shortcut_activation_migration_respects_explicit_new_key() {
        let mut settings = get_default_settings();
        settings.shortcut_activation = ShortcutActivation::HoldOrToggle;
        let raw = serde_json::json!({
            "selected_model": "",
            "push_to_talk": true,
            "shortcut_activation": "hold_or_toggle"
        });

        apply_settings_migrations(&mut settings, &raw);
        assert_eq!(
            settings.shortcut_activation,
            ShortcutActivation::HoldOrToggle
        );
    }

    #[test]
    fn shortcut_activation_defaults_to_hold_or_toggle_without_legacy_key() {
        let mut settings = get_default_settings();
        let raw = serde_json::json!({ "selected_model": "" });

        apply_settings_migrations(&mut settings, &raw);
        assert_eq!(
            settings.shortcut_activation,
            ShortcutActivation::HoldOrToggle
        );
    }

    /// A made-up store from before the page was removed, with its two keys.
    fn store_with_old_keys() -> serde_json::Value {
        let mut stored = default_settings_json();
        let map = stored.as_object_mut().unwrap();
        for (key, value) in [
            ("post_process_enabled", serde_json::json!(true)),
            ("post_process_provider_id", serde_json::json!("openai")),
            (
                "post_process_api_keys",
                serde_json::json!({"openai": "sk-OLD-1", "custom": "a\\\"}sk-OLD-2"}),
            ),
            (
                "post_process_prompts",
                serde_json::json!([{"id": "x", "name": "x", "prompt": "x"}]),
            ),
        ] {
            map.insert(key.into(), value);
        }
        let old = serde_json::json!({"id": "transcribe_with_post_process", "name": "", "description": "",
            "default_binding": "ctrl+shift+space", "current_binding": "ctrl+shift+space"});
        map["bindings"][OLD_POST_PROCESS_BINDING] = old;
        map.insert("custom_words".into(), serde_json::json!(["Kept"]));
        stored
    }

    #[test]
    fn the_old_pages_settings_and_keys_leave_the_file_at_the_first_read() {
        let read = settings_from_store(Some(&store_with_old_keys()), true);
        assert!(read.write_back, "the file is saved without them at once");
        assert!(read.reset.is_empty());
        assert_eq!(read.settings.custom_words, ["Kept"]);
        let written = serde_json::to_string(&read.settings).unwrap();
        assert!(!written.contains("post_process") && !written.contains("sk-OLD"));
        assert!(!format!("{:?}", read.settings).contains("sk-OLD"));
        // Once gone, reading saves nothing.
        let again = serde_json::from_str(&written).unwrap();
        assert!(!settings_from_store(Some(&again), true).write_back);
    }

    #[test]
    fn no_copy_of_a_settings_file_keeps_the_old_pages_keys() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let mut stored = store_with_old_keys();
        stored["selected_model"] = serde_json::json!("small");
        let file = serde_json::to_vec_pretty(&serde_json::json!({ "settings": stored })).unwrap();
        std::fs::write(&original, &file).unwrap();
        let copy = keep_pre17_copy(&original, Some(&stored)).unwrap().unwrap();
        let copied = std::fs::read_to_string(copy).unwrap();
        assert!(!copied.contains("sk-OLD"));
        let copied: serde_json::Value = serde_json::from_str(&copied).unwrap();
        stored["post_process_api_keys"] = serde_json::json!({});
        assert_eq!(copied["settings"], stored, "only the keys are gone");
        // A file cut off anywhere, inside the keys too.
        for end in 0..file.len() {
            let kept = String::from_utf8_lossy(&without_old_keys(&file[..end])).into_owned();
            assert!(!kept.contains("sk-OLD"), "cut at {end}");
        }
    }

    #[test]
    fn copies_set_aside_earlier_lose_only_the_old_pages_settings_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let write = |name: &str, bytes: &[u8]| {
            std::fs::write(dir.path().join(name), bytes).unwrap();
        };
        let text = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        // A made-up copy with something of its own beside the settings.
        let stored = serde_json::json!({ "settings": store_with_old_keys(), "other": [1, "two"] });
        let old = serde_json::to_vec_pretty(&stored).unwrap();
        let copies = [
            "settings_store.pre17.json",
            "settings_store.damaged.json",
            "settings_store.damaged-2.json",
        ];
        for name in copies {
            write(name, &old);
        }
        // Not a copy of ours, or nothing to remove: byte for byte as they were.
        let others: [(&str, &[u8]); 4] = [
            ("settings_store.json", old.as_slice()),
            ("settings_store.damaged-x.json", &old),
            ("settings_store.mine.json", &old),
            ("settings_store.damaged-4.json", br#"{"settings":{"a":1}}"#),
        ];
        for (name, bytes) in others {
            write(name, bytes);
        }

        let db = crate::store::db::Db::open(dir.path(), dir.path()).unwrap();
        clean_copies_once_beside(&original, &db);

        let mut want = stored.clone();
        want["settings"]
            .as_object_mut()
            .unwrap()
            .retain(|key, _| !key.starts_with("post_process_"));
        for name in copies {
            assert!(!text(name).contains("sk-OLD"), "{name}");
            let got: serde_json::Value = serde_json::from_str(&text(name)).unwrap();
            assert_eq!(got, want, "{name}");
        }
        for (name, bytes) in others {
            assert_eq!(text(name).as_bytes(), bytes, "{name}");
        }
        let temp = |e: std::fs::DirEntry| e.path().extension().is_some_and(|x| x == "tmp");
        assert!(!std::fs::read_dir(dir.path()).unwrap().flatten().any(temp));

        // Once: a later start leaves the copies alone.
        write(copies[0], &old);
        clean_copies_once_beside(&original, &db);
        assert_eq!(text(copies[0]).as_bytes(), old);
    }

    /// A copy that isn't whole JSON: the keys' value is emptied and every other byte stays.
    #[test]
    fn a_damaged_copy_loses_only_the_old_keys() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(DAMAGED_SETTINGS_COPY);
        let clean = |bytes: &[u8]| {
            std::fs::write(&copy, bytes).unwrap();
            let result = clean_copy(&copy).unwrap();
            (result, std::fs::read(&copy).unwrap())
        };
        let before = "{\r\n \"settings\": {\"theme\": \"dark\", \"post_process_api_keys\": ";
        let keys = r#"{"openai": "sk-OLD-1", "custom": "a\"}sk-OLD-2"}"#;
        let after = ",\n  \"custom_words\": [\"Caf\u{e9}\", \"b";

        // Cut off anywhere inside the keys, in the middle of one too, with or without a zeroed tail.
        for end in 1..keys.len() {
            for tail in ["", "\0\0\0"] {
                let cut = format!("{before}{}{tail}", &keys[..end]);
                let want = format!("{before}{{}}{tail}");
                let got = clean(cut.as_bytes());
                assert_eq!(got, (CopyCleaned::Yes, want.into_bytes()), "cut at {end}");
            }
        }
        // Cut off just after them, and later on.
        for rest in ["", ",", after] {
            let want = format!("{before}{{}}{rest}");
            let got = clean(format!("{before}{keys}{rest}").as_bytes());
            assert_eq!(got, (CopyCleaned::Yes, want.clone().into_bytes()));
            // A second time there is nothing left to do.
            let got = clean(want.as_bytes());
            assert_eq!(got, (CopyCleaned::NothingThere, want.into_bytes()));
        }
    }

    #[test]
    fn a_damaged_copy_with_no_old_keys_stays_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(DAMAGED_SETTINGS_COPY);
        for bytes in [
            &b""[..],
            b"\0\0\0\0",
            b"not settings at all \xff\xfe",
            b"{\r\n \"settings\": {\"theme\": \"dark\", \"custom_words\": [\"a",
            // The name is there, but no value yet.
            b"{\"settings\": {\"post_process_api_keys\"",
            b"{\"settings\": {\"post_process_api_keys\": ",
        ] {
            std::fs::write(&copy, bytes).unwrap();
            assert_eq!(clean_copy(&copy).unwrap(), CopyCleaned::NothingThere);
            assert_eq!(std::fs::read(&copy).unwrap(), bytes);
        }
    }

    /// Broken inside the keys and going on after them: taking a guess could take other settings.
    #[test]
    fn a_copy_broken_inside_the_old_keys_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(DAMAGED_SETTINGS_COPY);
        for keys in [
            // No closing quote; no closing brace; a key that isn't text.
            "{\"openai\": \"sk-OLD-1,\n \"custom\": \"x\"}",
            "{\"openai\": \"sk-OLD-1\"",
            "{\"openai\": \0\0OLD-1\"}",
        ] {
            let broken = format!(
                "{{\"settings\": {{\"post_process_api_keys\": {keys},\n \"post_process_models\": {{}},\n \"theme\": \"dark\""
            );
            std::fs::write(&copy, &broken).unwrap();
            assert_eq!(clean_copy(&copy).unwrap(), CopyCleaned::CannotTell);
            assert_eq!(std::fs::read(&copy).unwrap(), broken.as_bytes());
        }
    }

    #[test]
    fn a_copy_that_could_not_be_opened_is_tried_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        // A folder with a copy's name can't be read as a file.
        let copy = dir.path().join(PRE17_SETTINGS_COPY);
        std::fs::create_dir(&copy).unwrap();
        let db = crate::store::db::Db::open(dir.path(), dir.path()).unwrap();
        clean_copies_once_beside(&original, &db);
        assert_eq!(db.read_setting(KEPT_COPIES_CLEANED).unwrap(), None);
        std::fs::remove_dir(&copy).unwrap();
        let old = serde_json::json!({ "settings": store_with_old_keys() }).to_string();
        std::fs::write(&copy, old).unwrap();
        clean_copies_once_beside(&original, &db);
        assert!(!std::fs::read_to_string(&copy).unwrap().contains("sk-OLD"));
        assert!(db.read_setting(KEPT_COPIES_CLEANED).unwrap().is_some());
    }

    #[test]
    fn a_broken_ai_block_costs_no_other_setting_and_never_goes_online() {
        use crate::ai_config::AiSource;
        let mut stored = default_settings_json();
        stored["custom_words"] = serde_json::json!(["Kept"]);
        stored.as_object_mut().unwrap().remove("ai");
        let read = settings_from_store(Some(&stored), true);
        assert_eq!(
            read.settings.ai,
            AiSettings::default(),
            "missing is today's"
        );
        for ai in [
            serde_json::json!(7),
            serde_json::json!({"writing": {"source": "cloud"}, "agent": 1}),
        ] {
            stored["ai"] = ai;
            let read = settings_from_store(Some(&stored), true);
            assert!(read.reset.is_empty());
            assert_eq!(read.settings.custom_words, ["Kept"]);
            assert_eq!(
                read.settings.ai.get(AiFeature::Writing).source,
                AiSource::Builtin
            );
            assert_eq!(read.settings.ai.get(AiFeature::Agent).source, AiSource::Off);
        }
    }

    /// A store as this app writes it: every field, with onboarding_completed as given.
    fn stored_with_onboarding(done: bool) -> serde_json::Value {
        let mut settings = get_default_settings();
        settings.onboarding_completed = done;
        serde_json::to_value(&settings).unwrap()
    }

    // #16 (High), the orchestrator's rule: no settings_store.json means first run. If the file
    // exists, use its value, and count setup as done when the value is missing or can't be read.

    #[test]
    fn a_fresh_store_has_not_finished_onboarding_so_first_run_shows() {
        // A fresh install skipped first run, because the defaults said it was done.
        let read = settings_from_store(None, false);
        assert!(
            !read.settings.onboarding_completed,
            "no settings file means first run (App.tsx then shows FirstRun)"
        );
        assert!(
            read.write_back,
            "the fresh store is written, so the next start reads it"
        );
        assert!(!read.unusable_file, "there was no file to keep a copy of");
    }

    #[test]
    fn an_existing_store_keeps_its_own_onboarding_value() {
        for done in [true, false] {
            let stored = stored_with_onboarding(done);
            let read = settings_from_store(Some(&stored), true);
            assert_eq!(
                read.settings.onboarding_completed, done,
                "stored value {done} must be kept"
            );
            assert!(!read.unusable_file, "a usable file is never copied aside");
        }
    }

    #[test]
    fn quitting_halfway_through_setup_brings_setup_back_next_time() {
        // First start: no file. The fresh settings are written while setup runs.
        let first = settings_from_store(None, false);
        let mut halfway = first.settings;
        halfway.theme = Theme::Dark; // a setting changed during setup; setup not finished
        let written = serde_json::to_value(&halfway).unwrap();

        // The user quits. Next start: the file is there now, setup still not done.
        let next = settings_from_store(Some(&written), true);
        assert!(
            !next.settings.onboarding_completed,
            "setup that was never finished must show again on the next start"
        );
        assert_eq!(
            next.settings.theme,
            Theme::Dark,
            "what was set during setup is kept"
        );

        // Once setup finishes (complete_onboarding), it stays done.
        let mut finished = next.settings;
        finished.onboarding_completed = true;
        let written = serde_json::to_value(&finished).unwrap();
        assert!(
            settings_from_store(Some(&written), true)
                .settings
                .onboarding_completed
        );
    }

    #[test]
    fn an_existing_file_with_no_usable_settings_counts_setup_done_and_is_copied_aside() {
        // The file was there at start, but the store has no settings: it couldn't be read (the
        // store plugin starts empty on a load error) or it has no settings key.
        let read = settings_from_store(None, true);
        assert!(
            read.settings.onboarding_completed,
            "an existing user is never sent back through setup by a damaged file"
        );
        assert!(
            read.unusable_file,
            "the file is copied aside before defaults replace it"
        );
        assert!(read.write_back);
    }

    // vc-hunt-M27 (High, d212): start_hidden defaults to true, so a fresh install's first launch
    // showed no window and first run never appeared.

    #[test]
    fn vc_hunt_m27_a_fresh_install_s_first_launch_shows_the_window() {
        // No settings file: the defaults, start_hidden true among them, and setup not done.
        let fresh = settings_from_store(None, false).settings;
        assert!(fresh.start_hidden, "the default this finding is about");
        assert!(
            !fresh.starts_hidden(false),
            "a fresh install's first launch shows the window (first run)"
        );
        // Setup started but never finished: the window shows on the next launch too.
        let mut halfway = serde_json::to_value(&fresh).unwrap();
        halfway["start_hidden"] = serde_json::json!(true);
        let next = settings_from_store(Some(&halfway), true).settings;
        assert!(
            !next.starts_hidden(false),
            "setup not finished shows the window, whatever start_hidden says"
        );
    }

    #[test]
    fn vc_hunt_m27_a_saved_start_hidden_choice_is_kept_once_setup_is_done() {
        // An existing PC: setup done and start_hidden true stays hidden, as before.
        let mut stored = stored_with_onboarding(true);
        stored["start_hidden"] = serde_json::json!(true);
        let saved = settings_from_store(Some(&stored), true).settings;
        assert!(saved.onboarding_completed && saved.start_hidden);
        assert!(
            saved.starts_hidden(false),
            "a saved start-hidden choice is kept"
        );
        // Setup done and start_hidden false shows, and --start-hidden still hides.
        stored["start_hidden"] = serde_json::json!(false);
        let shown = settings_from_store(Some(&stored), true).settings;
        assert!(!shown.starts_hidden(false));
        assert!(
            shown.starts_hidden(true),
            "--start-hidden is kept once setup is done"
        );
        // A damaged file is an existing user's (setup done): the default start_hidden is kept.
        assert!(settings_from_store(None, true)
            .settings
            .starts_hidden(false));
    }

    #[test]
    fn stored_settings_that_are_not_an_object_count_setup_done_and_are_copied_aside() {
        for stored in [
            serde_json::json!(null),
            serde_json::json!("settings"),
            serde_json::json!([1, 2]),
            serde_json::json!(3),
        ] {
            let read = settings_from_store(Some(&stored), true);
            assert!(
                read.settings.onboarding_completed,
                "{stored}: setup counts as done"
            );
            assert!(
                read.unusable_file,
                "{stored}: copied aside before defaults replace it"
            );
            assert!(read.write_back, "{stored}");
        }
    }

    #[test]
    fn an_existing_store_without_the_onboarding_key_counts_setup_done() {
        // Q2 (a): a missing value counts as done, with or without a selected model (FirstRun
        // never sets one, so the old selected-model test sent such users back through setup).
        for model in ["", "parakeet-tdt-0.6b-v3"] {
            let mut stored = stored_with_onboarding(false);
            let map = stored.as_object_mut().unwrap();
            map.remove("onboarding_completed");
            map.insert("selected_model".into(), serde_json::json!(model));
            let read = settings_from_store(Some(&stored), true);
            assert!(
                read.settings.onboarding_completed,
                "missing onboarding value with selected_model '{model}' counts as done"
            );
            assert!(!read.unusable_file, "the rest of the file is usable");
        }
    }

    #[test]
    fn an_onboarding_value_that_cannot_be_read_counts_setup_done() {
        let mut stored = stored_with_onboarding(false);
        stored
            .as_object_mut()
            .unwrap()
            .insert("onboarding_completed".into(), serde_json::json!("not yet"));
        let read = settings_from_store(Some(&stored), true);
        assert!(read.settings.onboarding_completed);
        assert!(
            !read.unusable_file,
            "only that field is unreadable; the file is kept"
        );
    }

    #[test]
    fn a_partly_invalid_store_keeps_its_onboarding_value() {
        for done in [true, false] {
            let mut stored = stored_with_onboarding(done);
            stored.as_object_mut().unwrap().insert(
                "shortcut_activation".into(),
                serde_json::json!("not-a-mode"),
            );
            let read = settings_from_store(Some(&stored), true);
            assert_eq!(read.settings.onboarding_completed, done);
            assert!(!read.unusable_file);
        }
    }

    /// A marker no log line may contain: it stands for anything read from the file.
    const FILE_SECRET: &str = "sk-file-content-marker-7c1e";

    fn damaged_copies_in(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings_store.damaged"))
            .collect()
    }

    #[test]
    fn a_damaged_file_is_copied_beside_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let bytes = format!("{{ \"settings\": {FILE_SECRET}");
        std::fs::write(&original, &bytes).unwrap();

        let copy = keep_damaged_bytes(&original, bytes.as_bytes()).expect("the copy is made");
        assert_eq!(copy, dir.path().join(DAMAGED_SETTINGS_COPY));
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            bytes,
            "the copy is byte for byte"
        );
        assert_eq!(
            std::fs::read_to_string(&original).unwrap(),
            bytes,
            "the original is untouched"
        );
    }

    /// Holds `path` open with no sharing (as an antivirus scan or a sync tool can) until `until`
    /// elapses: every other open of it fails with a sharing violation meanwhile.
    #[cfg(windows)]
    fn hold_file(path: &Path, until: std::time::Duration) -> std::thread::JoinHandle<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(until);
            drop(held);
        })
    }

    /// vc-set-L1: a save that meets the settings file held by another program for a moment (an
    /// antivirus scan, a sync tool) lands once it lets go, instead of being lost.
    #[cfg(windows)]
    #[test]
    fn vc_set_l1_a_save_over_a_file_held_for_a_moment_lands_once_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        std::fs::write(&path, "before").unwrap();
        let holder = hold_file(&path, std::time::Duration::from_millis(300));
        let saved = write_file_atomic(&path, b"after");
        holder.join().unwrap();
        saved.expect("saved once the file was let go");
        assert_eq!(std::fs::read(&path).unwrap(), b"after");
        assert!(!temp_file_for(&path).exists(), "no temp file left");
    }

    /// vc-set-M2: a good settings file another program holds for a moment is read once it lets go,
    /// never taken for a damaged one.
    #[cfg(windows)]
    #[test]
    fn vc_set_m2_a_settings_file_held_for_a_moment_is_read_once_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        std::fs::write(&path, r#"{ "settings": { "always_on_microphone": true } }"#).unwrap();
        let holder = hold_file(&path, std::time::Duration::from_millis(300));
        let mut file = None;
        let entries = cached_entries(&mut file, &path).map(|e| e.clone());
        holder.join().unwrap();
        let entries = entries.expect("the file was read once it was let go");
        assert!(entries.contains_key("settings"), "{entries:?}");
        assert!(damaged_copies_in(dir.path()).is_empty());
    }

    /// vc-set-M2: a good settings file that stays held is not read, so nothing is saved over it, no
    /// damaged copy is made, and a later call reads it again.
    #[cfg(windows)]
    #[test]
    fn vc_set_m2_a_settings_file_that_stays_held_is_never_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        let good = r#"{ "settings": { "always_on_microphone": true } }"#;
        std::fs::write(&path, good).unwrap();
        let holder = hold_file(&path, std::time::Duration::from_secs(5));
        let mut file = None;
        assert!(
            cached_entries(&mut file, &path).is_none(),
            "a file that can't be read gives no entries to save over it"
        );
        assert!(
            file.is_none(),
            "nothing is kept: the next call reads it again"
        );
        holder.join().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good);
        assert!(damaged_copies_in(dir.path()).is_empty());
        let entries = cached_entries(&mut file, &path).expect("read once let go");
        assert!(entries.contains_key("settings"));
    }

    /// vc-set-M1 (d197): a settings save returns while the disk is slow (the caller is often the
    /// main thread, holding the settings lock), the newest of the saves waiting is the one
    /// written, and `flush` waits for it.
    #[test]
    fn vc_set_m1_a_settings_save_never_waits_for_the_disk() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = writes.clone();
        let writer = SettingsWriter::new(move |p: &Path, b: &[u8]| {
            // The disk: each write waits for the test to let it go.
            let _ = go_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
            seen.lock()
                .unwrap()
                .push(String::from_utf8_lossy(b).into_owned());
            std::fs::write(p, b)
        });
        let (done_tx, done_rx) = mpsc::channel();
        let caller = writer.clone();
        let save_path = path.clone();
        std::thread::spawn(move || {
            caller.save(&save_path, b"first".to_vec());
            caller.save(&save_path, b"second".to_vec());
            caller.save(&save_path, b"third".to_vec());
            let _ = done_tx.send(());
        });
        let returned = done_rx.recv_timeout(std::time::Duration::from_secs(2));
        // Let every write go, whatever happened.
        for _ in 0..3 {
            let _ = go_tx.send(());
        }
        assert!(returned.is_ok(), "a save waited for the disk");
        assert!(
            writer.flush(std::time::Duration::from_secs(10)),
            "flush timed out"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "third");
        let writes = writes.lock().unwrap().clone();
        assert_eq!(writes.last().map(String::as_str), Some("third"));
        assert!(
            !writes.iter().any(|w| w == "second"),
            "a save replaced by a newer one before it was written is never written: {writes:?}"
        );
    }

    /// vc-hunt-L35: a save whose caller must know it reached the disk (finishing first run) can
    /// wait for it, and a write that failed, or a save blocked over a damaged file that couldn't
    /// be copied, is reported, not only logged. A newer save that replaced it answers for it.
    #[test]
    fn vc_hunt_l35_a_settings_save_that_failed_is_reported() {
        let wait = std::time::Duration::from_secs(10);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);

        let failing = SettingsWriter::new(|_: &Path, _: &[u8]| {
            Err(std::io::Error::other("the disk is full"))
        });
        let ticket = failing.save(&path, b"onboarding done".to_vec());
        assert!(
            failing.wait_saved(ticket, wait).is_err(),
            "a failed save is reported"
        );

        let writer = SettingsWriter::new(|p: &Path, b: &[u8]| std::fs::write(p, b));
        let first = writer.save(&path, b"first".to_vec());
        let second = writer.save(&path, b"second".to_vec());
        assert_eq!(writer.wait_saved(second, wait), Ok(()));
        assert_eq!(
            writer.wait_saved(first, wait),
            Ok(()),
            "the newer save answers"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"second");

        let blocked = SettingsWriter::with_keep(
            |p: &Path, b: &[u8]| std::fs::write(p, b),
            |_: &Path, _: &[u8]| Err(std::io::Error::other("the disk is full")),
        );
        blocked.keep(&path, b"damaged".to_vec());
        let ticket = blocked.save(&path, b"onboarding done".to_vec());
        assert!(
            blocked.wait_saved(ticket, wait).is_err(),
            "a save blocked over an uncopied damaged file is reported"
        );
    }

    /// vc-hunt-L35: finishing first run saves through the waiting save, so FirstRun's "couldn't
    /// save your setup" can show; never the save that only logs.
    #[test]
    fn vc_hunt_l35_complete_onboarding_waits_for_its_save() {
        let src = include_str!("commands/mod.rs").replace("\r\n", "\n");
        let start = src
            .find("pub async fn complete_onboarding(")
            .expect("complete_onboarding, async so it waits off the main thread");
        let end = start + src[start..].find("\n}\n").expect("its end");
        let body = &src[start..end];
        assert!(body.contains("write_settings_and_wait("), "{body}");
        assert!(!body.contains("write_settings(&"), "{body}");
    }

    /// d205: a later damaged file never overwrites the copy of an earlier one: each is kept, the
    /// first as settings_store.damaged.json, the next beside it under a new name.
    #[test]
    fn d205_a_later_damage_never_overwrites_the_first_copy() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let first = keep_damaged_bytes(&original, b"first damaged file").unwrap();
        let second = keep_damaged_bytes(&original, b"second damaged file").unwrap();
        assert_eq!(first, dir.path().join(DAMAGED_SETTINGS_COPY));
        assert_ne!(first, second, "a new name");
        assert_eq!(std::fs::read(&first).unwrap(), b"first damaged file");
        assert_eq!(std::fs::read(&second).unwrap(), b"second damaged file");
        assert_eq!(damaged_copies_in(dir.path()).len(), 2);
    }

    /// d205 (with vc-set-M1): the damaged file's copy goes through the settings writer, off the
    /// caller's thread, and is kept before the save that goes over the damaged file. A copy that
    /// fails stops every save to that file: the damaged file is never written over uncopied.
    #[test]
    fn d205_the_copy_is_kept_before_the_save_and_a_failed_copy_blocks_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::<&str>::new()));
        let (saves, copies) = (order.clone(), order.clone());
        let writer = SettingsWriter::with_keep(
            move |p: &Path, b: &[u8]| {
                saves.lock().unwrap().push("save");
                std::fs::write(p, b)
            },
            move |original: &Path, bytes: &[u8]| {
                copies.lock().unwrap().push("copy");
                keep_damaged_bytes(original, bytes)
            },
        );
        writer.keep(&path, b"damaged".to_vec());
        writer.save(&path, b"repaired".to_vec());
        assert!(writer.flush(std::time::Duration::from_secs(10)));
        assert_eq!(*order.lock().unwrap(), ["copy", "save"]);
        assert_eq!(std::fs::read(&path).unwrap(), b"repaired");

        let failed = dir.path().join("failed").join(SETTINGS_STORE_PATH);
        std::fs::create_dir(failed.parent().unwrap()).unwrap();
        std::fs::write(&failed, "damaged").unwrap();
        let saved = std::sync::Arc::new(std::sync::Mutex::new(0));
        let count = saved.clone();
        let writer = SettingsWriter::with_keep(
            move |p: &Path, b: &[u8]| {
                *count.lock().unwrap() += 1;
                std::fs::write(p, b)
            },
            |_: &Path, _: &[u8]| Err(std::io::Error::other("the disk is full")),
        );
        writer.keep(&failed, b"damaged".to_vec());
        writer.save(&failed, b"repaired".to_vec());
        assert!(writer.flush(std::time::Duration::from_secs(10)));
        writer.save(&failed, b"a later change".to_vec());
        assert!(writer.flush(std::time::Duration::from_secs(10)));
        assert_eq!(*saved.lock().unwrap(), 0, "no save went over it");
        assert_eq!(std::fs::read_to_string(&failed).unwrap(), "damaged");
    }

    #[test]
    fn a_failed_copy_is_an_error_and_says_the_file_is_not_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        // A folder that isn't there: the copy can't be written.
        let original = dir.path().join("gone").join(SETTINGS_STORE_PATH);

        let result = keep_damaged_bytes(&original, FILE_SECRET.as_bytes());
        assert!(result.is_err(), "the failure is returned, not a panic");
        let line = damaged_copy_log_line(&result);
        assert!(
            line.contains("failed"),
            "the line says the copy failed: {line}"
        );
        assert!(
            line.contains("not saved over"),
            "the line says the damaged file is left as it is: {line}"
        );
        assert!(!line.contains(FILE_SECRET), "nothing from the file: {line}");
    }

    #[test]
    fn the_damaged_copy_log_line_has_nothing_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let bytes = format!("{{\"settings\": \"{FILE_SECRET}\"");

        let result = keep_damaged_bytes(&original, bytes.as_bytes());
        let line = damaged_copy_log_line(&result);
        assert!(
            line.contains(DAMAGED_SETTINGS_COPY),
            "the line names the copy: {line}"
        );
        assert!(!line.contains(FILE_SECRET), "nothing from the file: {line}");
        assert_eq!(line.lines().count(), 1, "one log line: {line}");
    }
    // d149: the old speech engine (transcribe.cpp) is gone, and so are its settings. A store the
    // old app wrote still holds them: it loads with nothing reset, the kept settings keep their
    // values, and the next write leaves the old keys out.
    const OLD_ENGINE_KEYS: [&str; 13] = [
        "selected_model",
        "translate_to_english",
        "model_unload_timeout",
        "word_correction_threshold",
        "filler_word_removal_enabled",
        "custom_filler_words",
        "transcribe_accelerator",
        "transcribe_gpu_device",
        "vad_enabled",
        "vad_backend",
        "long_form_chunking",
        "language_detection",
        "language_detection_window_secs",
    ];

    /// A store as the old app wrote it: every kept setting, the old engine's keys with values a
    /// user could have chosen, and some kept settings changed from their defaults.
    fn old_engine_store() -> serde_json::Value {
        let mut stored = serde_json::to_value(get_default_settings()).unwrap();
        let map = stored.as_object_mut().unwrap();
        for (key, value) in [
            ("selected_model", serde_json::json!("whisper-small")),
            ("translate_to_english", serde_json::json!(true)),
            ("model_unload_timeout", serde_json::json!("min15")),
            ("word_correction_threshold", serde_json::json!(0.25)),
            ("filler_word_removal_enabled", serde_json::json!(false)),
            ("custom_filler_words", serde_json::json!(["um", "erm"])),
            ("transcribe_accelerator", serde_json::json!("gpu")),
            ("transcribe_gpu_device", serde_json::json!("vulkan:0")),
            ("vad_enabled", serde_json::json!(false)),
            ("vad_backend", serde_json::json!("earshot")),
            ("long_form_chunking", serde_json::json!(false)),
            ("language_detection", serde_json::json!("always")),
            ("language_detection_window_secs", serde_json::json!(12)),
            // Kept settings, away from their defaults.
            ("onboarding_completed", serde_json::json!(true)),
            ("app_language", serde_json::json!("fr")),
            ("custom_words", serde_json::json!(["Oriven", "Whisper"])),
            ("spoken_languages", serde_json::json!(["en", "fr"])),
            ("selected_language", serde_json::json!("fr")),
        ] {
            map.insert(key.into(), value);
        }
        stored
    }

    #[test]
    fn a_store_with_the_old_engines_settings_loads_with_nothing_reset() {
        let stored = old_engine_store();
        let read = settings_from_store(Some(&stored), true);
        assert!(
            !read.unusable_file,
            "the file is usable: no damaged copy, no defaults"
        );
        let s = &read.settings;
        assert!(s.onboarding_completed);
        assert_eq!(s.app_language, "fr");
        assert_eq!(
            s.custom_words,
            vec!["Oriven".to_string(), "Whisper".to_string()]
        );
        assert_eq!(s.spoken_languages, vec!["en".to_string(), "fr".to_string()]);
        assert_eq!(s.selected_language, "fr");
    }

    /// d174: before the first write that drops the old keys, the user's whole old file is copied
    /// once to settings_store.pre17.json beside it; that write then leaves the old keys out. A
    /// later write, or a later start that finds old keys again, never overwrites the copy.
    #[test]
    fn the_old_engines_settings_are_no_longer_written() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let stored = old_engine_store();
        let old_file =
            serde_json::to_vec_pretty(&serde_json::json!({ "settings": stored })).unwrap();
        std::fs::write(&original, &old_file).unwrap();

        // The copy comes first, and holds the whole old file.
        let copy = keep_pre17_copy(&original, Some(&stored))
            .unwrap()
            .expect("a copy is made before the old keys are dropped");
        assert_eq!(copy, dir.path().join(PRE17_SETTINGS_COPY));
        assert_eq!(
            std::fs::read(&copy).unwrap(),
            old_file,
            "the whole old file"
        );

        // Then the write leaves the old keys out.
        let read = settings_from_store(Some(&stored), true);
        let written = serde_json::to_value(&read.settings).unwrap();
        let still_there: Vec<&str> = OLD_ENGINE_KEYS
            .iter()
            .copied()
            .filter(|key| written.get(key).is_some())
            .collect();
        assert!(
            still_there.is_empty(),
            "the old engine's settings are still written: {still_there:?}"
        );
        std::fs::write(
            &original,
            serde_json::to_vec_pretty(&serde_json::json!({ "settings": written })).unwrap(),
        )
        .unwrap();

        // Made once: a later write, and a later start that finds the old keys again, leave it.
        assert_eq!(keep_pre17_copy(&original, Some(&written)).unwrap(), None);
        assert_eq!(keep_pre17_copy(&original, Some(&stored)).unwrap(), None);
        assert_eq!(std::fs::read(&copy).unwrap(), old_file, "never overwritten");
    }

    /// d174: a settings file without the old keys (a new user's) gets no pre17 copy.
    #[test]
    fn a_store_without_the_old_keys_gets_no_pre17_copy() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(SETTINGS_STORE_PATH);
        let stored = serde_json::to_value(get_default_settings()).unwrap();
        std::fs::write(
            &original,
            serde_json::to_vec(&serde_json::json!({ "settings": stored })).unwrap(),
        )
        .unwrap();
        assert_eq!(keep_pre17_copy(&original, Some(&stored)).unwrap(), None);
        assert_eq!(keep_pre17_copy(&original, None).unwrap(), None);
        assert!(!dir.path().join(PRE17_SETTINGS_COPY).exists());
    }

    /// d174's trigger is exactly the old engine's keys.
    #[test]
    fn the_pre17_trigger_is_the_old_engines_keys() {
        assert_eq!(DROPPED_KEYS, OLD_ENGINE_KEYS);
    }

    // Safe settings writes and the parse-error log text
    // (next-settings-safe, vc-t16on-L1).

    fn settings_file_with(
        settings: serde_json::Value,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut entries = serde_json::Map::new();
        entries.insert("settings".into(), settings);
        entries
    }

    #[test]
    fn a_settings_save_replaces_the_file_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        save_settings_file(&path, &settings_file_with(serde_json::json!({"n": 1}))).unwrap();
        save_settings_file(&path, &settings_file_with(serde_json::json!({"n": 2}))).unwrap();

        let saved: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, settings_file_with(serde_json::json!({"n": 2})));
        assert!(!temp_file_for(&path).exists(), "no temp file is left");
    }

    #[test]
    fn a_settings_save_that_fails_midway_leaves_the_previous_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        save_settings_file(&path, &settings_file_with(default_settings_json())).unwrap();
        let before = std::fs::read(&path).unwrap();
        // A folder where the temp file must go: the new file can't be written.
        std::fs::create_dir(temp_file_for(&path)).unwrap();

        let result = save_settings_file(&path, &settings_file_with(serde_json::json!({})));
        assert!(result.is_err(), "the failure is returned");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "the previous file is untouched"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_settings_save_whose_rename_fails_leaves_the_previous_file_and_no_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        save_settings_file(&path, &settings_file_with(default_settings_json())).unwrap();
        let before = std::fs::read(&path).unwrap();
        // Held open without delete sharing, as another program might hold it: the rename over
        // it fails after the temp file was written.
        const FILE_SHARE_READ: u32 = 1;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let result = save_settings_file(&path, &settings_file_with(serde_json::json!({})));
        drop(held);
        assert!(result.is_err(), "the failure is returned");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "the previous file is untouched"
        );
        assert!(!temp_file_for(&path).exists(), "the temp file is removed");
    }

    /// d205: an existing settings file, read and repaired as at load.
    fn repaired(bytes: &[u8]) -> StoreRead {
        settings_from_file(&parse_settings_file(bytes), true)
    }

    /// Every AppSettings field, in the order the struct declares them.
    fn every_field() -> Vec<String> {
        let text = serde_json::to_string(&get_default_settings()).unwrap();
        let fields: Vec<String> = serde_json::to_value(get_default_settings())
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let mut ordered = fields.clone();
        ordered.sort_by_key(|f| text.find(&format!("\"{f}\":")).unwrap());
        ordered
    }

    /// d205: a file cut off midway keeps every setting before the cut; the one it cut and the ones
    /// after it go back to their defaults, and are the ones named.
    #[test]
    fn d205_a_cut_off_file_keeps_every_setting_before_the_cut() {
        let text = r#"{
  "settings": {
    "theme": "dark",
    "custom_words": ["hiveroom", "standup"],
    "always_on_microphone": true,
    "selected_language": "fr"#;
        let read = repaired(text.as_bytes());
        assert_eq!(read.settings.theme, Theme::Dark);
        assert_eq!(read.settings.custom_words, ["hiveroom", "standup"]);
        assert!(read.settings.always_on_microphone);
        assert_eq!(
            read.settings.selected_language,
            get_default_settings().selected_language
        );
        assert!(read.settings.onboarding_completed, "an existing user's");
        assert!(read.reset.contains(&"selected_language".to_string()));
        for kept in ["theme", "custom_words", "always_on_microphone"] {
            assert!(!read.reset.contains(&kept.to_string()), "{kept} was kept");
        }
        // The AI choices were lost with the rest: built in, and the agent off, not today's default.
        assert_eq!(
            read.settings.ai,
            AiSettings::from_fn(AiFeature::safe_choice)
        );
        // Cut inside a list: the list goes back, what came before stays.
        let read = repaired(br#"{"settings": {"theme": "dark", "custom_words": ["a", "b"#);
        assert_eq!(read.settings.theme, Theme::Dark);
        assert!(read.settings.custom_words.is_empty());
        assert!(read.reset.contains(&"custom_words".to_string()));
    }

    /// A file cut off inside the AI choices: all built in and the agent off, never today's online
    /// default. One from before there were any, whole, still gives today's.
    #[test]
    fn ai_choices_cut_off_come_back_built_in_and_the_agent_off() {
        let safe = AiSettings::from_fn(AiFeature::safe_choice);
        let mut saved = AiSettings::default();
        saved.set(AiFeature::Agent, AiFeature::Agent.safe_choice());
        saved.live_speech.source = crate::ai_config::AiSource::Off;
        let block = serde_json::to_string(&saved).unwrap();
        let before = r#"{"settings": {"theme": "dark", "ai": "#;

        // Every cut from just before the block to inside its last entry.
        for end in 0..block.len() - 2 {
            let read = repaired(format!("{before}{}", &block[..end]).as_bytes());
            assert_eq!(read.settings.ai, safe, "cut at {end}: {}", &block[..end]);
            assert!(read.reset.contains(&"ai".to_string()), "told, cut at {end}");
            assert_eq!(read.settings.theme, Theme::Dark);
            assert!(read.write_back);
        }
        // Cut after the last choice, or after the block: nothing of it is lost.
        for end in [block.len() - 1, block.len()] {
            let read = repaired(format!("{before}{}", &block[..end]).as_bytes());
            assert_eq!(read.settings.ai, saved, "cut at {end}");
            assert!(!read.reset.contains(&"ai".to_string()));
        }
        // Cut before the block was reached.
        let read = repaired(br#"{"settings": {"theme": "dark", "#);
        assert_eq!(read.settings.ai, safe);

        // A healthy file from before 0.4.0, with a byte-order mark or not.
        let mut old = default_settings_json();
        old.as_object_mut().unwrap().remove("ai");
        let whole = serde_json::to_vec_pretty(&settings_file_with(old)).unwrap();
        for bytes in [whole.clone(), [&b"\xEF\xBB\xBF"[..], &whole].concat()] {
            let read = repaired(&bytes);
            assert_eq!(read.settings.ai, AiSettings::default());
            assert!(read.reset.is_empty());
        }
    }

    /// d205: a byte-order mark (some editors add one) costs nothing: every setting is read, none is
    /// named, but the file wasn't whole as written.
    #[test]
    fn d205_a_file_with_a_byte_order_mark_keeps_every_setting() {
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend_from_slice(br#"{"settings": {"theme": "dark", "custom_words": ["a"]}}"#);
        assert!(!parse_settings_file(&bytes).whole);
        let read = repaired(&bytes);
        assert_eq!(read.settings.theme, Theme::Dark);
        assert_eq!(read.settings.custom_words, ["a"]);
        assert!(read.reset.is_empty(), "{:?}", read.reset);
    }

    /// d205: one setting that can't be read among good ones: only it goes back to its default, and
    /// it alone is named.
    #[test]
    fn d205_one_bad_setting_among_good_ones_is_the_only_one_reset() {
        let text = br#"{"settings": {"theme": "dark", "shortcut_activation": "not-a-mode", "custom_words": ["a"]}}"#;
        assert!(parse_settings_file(text).whole, "the file itself is whole");
        let read = repaired(text);
        assert_eq!(read.settings.theme, Theme::Dark);
        assert_eq!(read.settings.custom_words, ["a"]);
        assert_eq!(
            read.settings.shortcut_activation,
            ShortcutActivation::default()
        );
        assert_eq!(read.reset, ["shortcut_activation"]);
    }

    /// d205: an empty settings file (or only spaces) is an existing user's whose every setting went
    /// back to its default: all are named, in field order.
    #[test]
    fn d205_an_empty_file_names_every_setting_in_field_order() {
        let fields = every_field();
        assert_eq!(
            fields[..3],
            ["settings_schema_version", "bindings", "shortcut_activation"]
        );
        for bytes in [&b""[..], b"  \r\n"] {
            let read = repaired(bytes);
            assert!(read.settings.onboarding_completed, "an existing user's");
            assert!(read.unusable_file);
            assert_eq!(read.reset, fields);
        }
    }

    /// d205: a whole, good file is no repair: nothing is named, the file is whole.
    #[test]
    fn d205_a_good_file_names_nothing() {
        let bytes =
            serde_json::to_vec_pretty(&settings_file_with(default_settings_json())).unwrap();
        assert!(parse_settings_file(&bytes).whole);
        let read = repaired(&bytes);
        assert!(read.reset.is_empty(), "{:?}", read.reset);
        assert!(!read.unusable_file);
    }

    /// d205: a repaired file is saved back, so the next start finds it whole and doesn't copy,
    /// log or tell it again. Here nothing else asks for a save: every setting is there and current.
    #[test]
    fn d205_a_damaged_file_is_saved_back_repaired() {
        // A file that needs no migration, so only the damage can make it saved back (the
        // SAVEBACK mutant survived the defaults: setup done with no spoken languages migrates).
        let mut settled = default_settings_json();
        settled["spoken_languages"] = serde_json::json!(["en"]);
        let whole = serde_json::to_vec_pretty(&settings_file_with(settled)).unwrap();
        assert!(
            !repaired(&whole).write_back,
            "control: a whole file that needs no change isn't saved back"
        );
        let mut with_bom = b"\xEF\xBB\xBF".to_vec();
        with_bom.extend_from_slice(&whole);
        let cut_off = &whole[..whole.len() - 1];
        for bytes in [&with_bom[..], cut_off] {
            assert!(!parse_settings_file(bytes).whole);
            let read = repaired(bytes);
            assert!(read.reset.is_empty(), "{:?}", read.reset);
            assert!(read.write_back, "the repaired file is saved");
        }
    }

    /// d205 condition 3: every setting recovered is no notice (the log line only); any setting
    /// reset is one warning in its own Settings slot, naming the reset settings by field name, one
    /// per line, in field order, never a value; and the tray's item for it opens Settings.
    #[test]
    fn d205_a_repair_that_reset_settings_raises_one_notice_naming_them() {
        use crate::notices::{NoticeCode, NoticeLevel, NoticeSource};
        assert_eq!(
            repair_notice(&[]),
            None,
            "every setting recovered: no notice"
        );

        let reset = vec!["bindings".to_string(), "shortcut_activation".to_string()];
        let notice = repair_notice(&reset).expect("a reset setting is told");
        assert_eq!(notice.code, NoticeCode::SettingsRepaired);
        assert_eq!(notice.source, NoticeSource::Settings);
        assert_eq!(notice.level, NoticeLevel::Warning);
        assert_eq!(
            notice.detail.as_deref(),
            Some("bindings\nshortcut_activation")
        );
        assert_eq!(
            crate::tray_menu::main_section("notice", Some(NoticeCode::SettingsRepaired)),
            Some("general"),
            "the notice links to Settings"
        );
    }

    #[test]
    fn the_parse_error_log_text_has_kind_and_position_but_no_stored_value() {
        let mut stored = default_settings_json();
        stored["theme"] = serde_json::json!(FILE_SECRET);
        let text = serde_json::to_string_pretty(&stored).unwrap();
        let e = serde_json::from_str::<AppSettings>(&text).unwrap_err();
        assert!(
            e.to_string().contains(FILE_SECRET),
            "precondition: serde's own message quotes the stored value"
        );
        assert!(e.line() > 0, "precondition: the error has a position");

        let line = serde_error_log_text(&e);
        assert!(!line.contains(FILE_SECRET), "nothing from the file: {line}");
        assert!(line.contains("Data"), "the kind: {line}");
        assert!(
            line.contains(&format!("line {}", e.line())),
            "the line: {line}"
        );
        assert!(
            line.contains(&format!("column {}", e.column())),
            "the column: {line}"
        );
    }

    /// vc-hunt-M7, vb-hunt-cr-L1: the store plugin rewrites every store it holds with a plain
    /// overwrite, after each set and again at exit and shutdown. So no code may open the settings
    /// file through it: every write must go through `save_settings_file`. (The needles are built
    /// so this test's own text doesn't match.)
    #[test]
    fn no_code_opens_the_settings_file_through_the_store_plugin() {
        fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let needles = [
            ["Store", "Ext"].concat(),
            ["Store", "Builder"].concat(),
            [".store", "("].concat(),
            ["get_", "store("].concat(),
        ];
        let opened_from_a_path = ["store", "_path"].concat();
        let mut files = Vec::new();
        rust_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 20, "the source tree was found");
        let mut uses = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for (n, line) in text.lines().enumerate() {
                // `.store(` is also the atomics' method; only a store opened from a path counts.
                let hit = needles.iter().enumerate().any(|(i, needle)| {
                    line.contains(needle.as_str()) && (i != 2 || line.contains(&opened_from_a_path))
                });
                if hit {
                    uses.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(uses.is_empty(), "the store plugin opens a store: {uses:#?}");
    }

    /// d258: the numbers switch is on by default, and an existing install's file (written before the
    /// setting existed, so without its key) reads as on, with nothing named as reset.
    #[test]
    fn d258_write_numbers_as_digits_is_on_by_default_and_for_a_file_without_the_key() {
        assert!(get_default_settings().write_numbers_as_digits);
        for file in [
            br#"{"settings": {"theme": "dark"}}"#.as_slice(),
            br#"{"settings": {}}"#.as_slice(),
        ] {
            let read = repaired(file);
            assert!(read.settings.write_numbers_as_digits, "no key reads on");
            assert!(
                !read.reset.contains(&"write_numbers_as_digits".to_string()),
                "a missing key is not a damaged one: {:?}",
                read.reset
            );
        }
        assert!(every_field().contains(&"write_numbers_as_digits".to_string()));
    }

    /// d258: a key written false stays off through the d205 repair, the save that follows it, and the
    /// next start: load, repair, save, load again, still false; and a further save changes no byte.
    #[test]
    fn d258_a_false_stays_off_through_the_repair_and_a_restart_byte_for_byte() {
        let text = br#"{"settings": {"write_numbers_as_digits": false, "shortcut_activation": "not-a-mode", "theme": "dark"}}"#;
        let first = repaired(text);
        assert!(
            !first.settings.write_numbers_as_digits,
            "false is kept by the repair"
        );
        assert_eq!(first.reset, ["shortcut_activation"], "the repair did run");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_PATH);
        let save = |s: &AppSettings| {
            save_settings_file(&path, &settings_file_with(serde_json::to_value(s).unwrap()))
                .unwrap();
            std::fs::read(&path).unwrap()
        };
        let once = save(&first.settings);
        assert!(
            String::from_utf8(once.clone())
                .unwrap()
                .contains("\"write_numbers_as_digits\": false"),
            "the saved file says false"
        );

        // The next start reads that file: still false, nothing left to repair.
        let second = repaired(&once);
        assert!(
            !second.settings.write_numbers_as_digits,
            "false after a restart"
        );
        assert!(second.reset.is_empty(), "{:?}", second.reset);
        assert_eq!(
            save(&second.settings),
            once,
            "a second save changes no byte"
        );
    }

    /// d258: a false before a cut in the file is kept, like every setting before the cut.
    #[test]
    fn d258_a_false_before_a_cut_in_the_file_is_kept() {
        let read = repaired(
            br#"{"settings": {"write_numbers_as_digits": false, "theme": "dark", "custom_words": ["a", "b"#,
        );
        assert!(!read.settings.write_numbers_as_digits);
        assert!(!read.reset.contains(&"write_numbers_as_digits".to_string()));
    }

    /// d258: a value that is not a true or false goes back to the default (on) and is the one named.
    #[test]
    fn d258_an_unreadable_value_goes_back_to_on_and_is_named() {
        let read =
            repaired(br#"{"settings": {"write_numbers_as_digits": "maybe", "theme": "dark"}}"#);
        assert!(read.settings.write_numbers_as_digits);
        assert_eq!(read.settings.theme, Theme::Dark);
        assert_eq!(read.reset, ["write_numbers_as_digits"]);
    }

    #[test]
    fn a_saved_speech_address_comes_back_to_this_pc_and_is_written() {
        use crate::ai_config::{AiChoice, AiFeature, AiSource};
        let online = AiChoice {
            source: AiSource::Online,
            provider: "openai".into(),
            model: "m1".into(),
            ..AiFeature::Writing.default_choice()
        };
        // A file with nothing else to fix: only the speech address may have it written back.
        let whole = serde_json::to_value(get_default_settings()).unwrap();
        let whole = repair_read(Some(&whole), false, false, true).settings;
        let mut stored = serde_json::to_value(whole).unwrap();
        assert!(!repair_read(Some(&stored), false, false, true).write_back);
        stored["ai"]["final_speech"] = serde_json::to_value(&online).unwrap();
        let read = repair_read(Some(&stored), false, false, true);
        assert!(read.speech_back && read.write_back);
        let on_this_pc = AiFeature::FinalSpeech.safe_choice();
        assert_eq!(read.settings.ai.final_speech, on_this_pc);
        assert!(read.reset.is_empty(), "nothing is told as damaged");
        let written = serde_json::to_value(&read.settings).unwrap();
        assert!(!repair_read(Some(&written), false, false, true).speech_back);
    }
}
