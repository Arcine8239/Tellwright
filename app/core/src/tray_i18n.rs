//! The tray's notice titles in the user's language.
//!
//! Generated at compile time by build.rs from the frontend locale files
//! (src/i18n/locales/*/translation.json): one TrayStrings field per English `errors.*Title`,
//! and every language found in the locales directory. The tray menu's own labels are literals
//! in `tray_menu.rs` (design pass O2), so the locales carry no "tray" block.

use crate::chinese_script::chinese_script_for_locale;
use crate::settings::ChineseScript;
use once_cell::sync::Lazy;
use std::collections::HashMap;

// Include the auto-generated TrayStrings struct and TRANSLATIONS static
include!(concat!(env!("OUT_DIR"), "/tray_translations.rs"));

/// Get localized tray menu strings based on the system locale.
///
/// Lookup order: exact locale → Chinese script/region fallback → language code → English.
pub fn get_tray_translations(locale: Option<String>) -> TrayStrings {
    let normalized = locale
        .as_deref()
        .unwrap_or("en")
        .to_lowercase()
        .replace('_', "-");
    let language = normalized.split('-').next().unwrap_or("en");

    let exact_match = TRANSLATIONS
        .iter()
        .find_map(|(code, strings)| code.eq_ignore_ascii_case(&normalized).then_some(strings));
    let fallback = match chinese_script_for_locale(&normalized) {
        Some(ChineseScript::TraditionalTw | ChineseScript::TraditionalHk) => "zh-TW",
        Some(_) => "zh",
        None => language,
    };

    exact_match
        .or_else(|| TRANSLATIONS.get(fallback))
        .or_else(|| TRANSLATIONS.get("en"))
        .cloned()
        .expect("English translations must exist")
}

#[cfg(test)]
mod tests {
    use super::{get_tray_translations, TRANSLATIONS};

    /// Design pass O2 (tray audit gap 7): the menu's labels are literals in `tray_menu.rs`, so no
    /// locale keeps a "tray" block. Handy's labels there ("Settings...", "Check for Updates...",
    /// "Unload model" and the rest) were never shown. The generated strings are the notice titles.
    #[test]
    fn no_locale_keeps_unused_tray_labels() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/i18n/locales");
        let mut read = 0;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let file = entry.path().join("translation.json");
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert!(
                json.get("tray").is_none(),
                "{} has a tray block",
                file.display()
            );
            read += 1;
        }
        assert!(read >= 2, "only {read} locales in {}", dir.display());
        assert!(!TRANSLATIONS["en"].no_input_device_title.is_empty());
    }

    #[test]
    fn resolves_locale_fallbacks() {
        for (locale, expected) in [
            ("zh-Hant-TW", "zh-TW"),
            ("zh-Hant-HK", "zh-TW"),
            ("zh-HK", "zh-TW"),
            ("zh-MO", "zh-TW"),
            ("ZH-TW", "zh-TW"),
            ("zh_Hant_TW", "zh-TW"),
            ("zh-Hans-CN", "zh"),
            ("yue-Hant-HK", "zh-TW"),
            ("yue-Hans-CN", "zh"),
            ("fr-FR", "fr"),
            ("xx-YY", "en"),
        ] {
            assert_eq!(
                format!("{:?}", get_tray_translations(Some(locale.into()))),
                format!("{:?}", TRANSLATIONS[expected]),
                "{locale} should resolve to {expected}"
            );
        }
    }
}
