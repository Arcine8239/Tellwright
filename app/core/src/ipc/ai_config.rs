//! The AI choice commands (contract v1.4). Each runs on a blocking thread: they read the key store,
//! write the settings file or wait for a server. A key comes in and never goes out.

use crate::ai_config::{
    self, ai, AiChoice, AiConfig, AiError, AiErrorCode, AiFeature, AiFeatureInfo, AiModel, AiTest,
};
use crate::settings;
use crate::store::StoreState;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const SAVE_WAIT: Duration = Duration::from_secs(5);

async fn off_main<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AiError> + Send + 'static,
) -> Result<T, AiError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| {
            Err(AiError::new(
                AiErrorCode::BadReply,
                "it stopped unexpectedly",
            ))
        })
}

#[tauri::command]
#[specta::specta]
pub async fn get_ai_config() -> Result<AiConfig, AiError> {
    off_main(|| Ok(ai_config::config())).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_ai_feature(
    app: AppHandle,
    feature: AiFeature,
    choice: AiChoice,
    confirmed: bool,
) -> Result<AiFeatureInfo, AiError> {
    off_main(move || {
        let store = app.state::<StoreState>();
        let keep_yes = |key: &str, list: &str| match store.0.get() {
            Some(db) => db.set_setting(key, list),
            None => anyhow::bail!("whisper.db isn't open"),
        };
        ai().choose(feature, &choice, confirmed, keep_yes, |ai| {
            save_ai(&app, ai)
        })?;
        log::info!("ai: {} now runs as {:?}", feature.id(), choice.source);
        ai_config::changed(&app);
        Ok(ai_config::info(feature))
    })
    .await
}

/// First run's save: Writing, the rulesheet and meeting summaries together, with one yes.
/// `key_from` is a feature whose saved key for the address all three are to use.
#[tauri::command]
#[specta::specta]
pub async fn set_ai_writing(
    app: AppHandle,
    choice: AiChoice,
    confirmed: bool,
    key_from: Option<AiFeature>,
) -> Result<AiConfig, AiError> {
    off_main(move || {
        let store = app.state::<StoreState>();
        let keep_yes = |key: &str, list: &str| match store.0.get() {
            Some(db) => db.set_setting(key, list),
            None => anyhow::bail!("whisper.db isn't open"),
        };
        ai().choose_writing(&choice, confirmed, key_from, keep_yes, |ai| {
            save_ai(&app, ai)
        })?;
        log::info!("ai: writing now runs as {:?}", choice.source);
        ai_config::changed(&app);
        Ok(ai_config::config())
    })
    .await
}

fn save_ai(app: &AppHandle, ai: ai_config::AiSettings) -> Result<(), String> {
    let all = settings::read_settings(app);
    let mut all = all.ok_or_else(|| "the settings file couldn't be read".to_string())?;
    all.ai = ai;
    settings::write_settings_and_wait(app, all, SAVE_WAIT)
}

#[tauri::command]
#[specta::specta]
pub async fn set_ai_key(
    app: AppHandle,
    feature: AiFeature,
    choice: AiChoice,
    key: String,
    typed_for: String,
) -> Result<AiFeatureInfo, AiError> {
    off_main(move || {
        ai().set_key(feature, &choice, &key, &typed_for)?;
        ai_config::changed(&app);
        Ok(ai_config::info(feature))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn copy_ai_key(
    app: AppHandle,
    from: AiFeature,
    to: AiFeature,
) -> Result<AiFeatureInfo, AiError> {
    off_main(move || {
        ai().copy_key(from, to)?;
        ai_config::changed(&app);
        Ok(ai_config::info(to))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn clear_ai_key(app: AppHandle, feature: AiFeature) -> Result<AiFeatureInfo, AiError> {
    off_main(move || {
        ai().clear_key(feature)?;
        ai_config::changed(&app);
        Ok(ai_config::info(feature))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_ai_models(feature: AiFeature, choice: AiChoice) -> Result<Vec<AiModel>, AiError> {
    off_main(move || ai().models(feature, &choice)).await
}

#[tauri::command]
#[specta::specta]
pub async fn test_ai_feature(feature: AiFeature, choice: AiChoice) -> Result<AiTest, AiError> {
    off_main(move || {
        #[cfg(windows)]
        let llm = crate::meeting::models::app_text()
            .ok()
            .map(|t| t.llm.clone() as std::sync::Arc<dyn whisper_ai::llm::Llm>);
        #[cfg(not(windows))]
        let llm = None;
        ai().test(feature, &choice, llm)
    })
    .await
}
