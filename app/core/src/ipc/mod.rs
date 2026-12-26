//! The IPC contract. One file per feature holds its commands; this file registers every
//! command and event once, so later cards fill command bodies without editing this list.

pub mod agent;
pub mod ai_config;
pub mod dictation;
pub mod download;
pub mod meeting;
pub mod offmain;
pub mod settings;
pub(crate) mod write_lost;

use tauri_specta::{collect_commands, collect_events, Builder};

/// Raw Tauri events (not in `collect_events!`): name, payload and who receives it. Written to
/// `bindings/raw-events.json` for the front ends.
pub const RAW_EVENTS: [(&str, &str, &str); 14] = [
    (
        crate::ai_config::CHANGED,
        "null: a choice, a key or a state changed; read get_ai_config again",
        "all windows",
    ),
    (
        "overlay-rects",
        "{ rects: {x,y,width,height}[] } (physical px)",
        "core, from overlay",
    ),
    ("overlay-exit", "null", "overlay"),
    (
        "agent-icon-wheel",
        "{ open: boolean }: open focuses the icon, close gives focus back (t8-vf-83)",
        "core, from agent-icon",
    ),
    (
        "agent-icon-rects",
        "{ rects: {x,y,width,height}[] } (physical px)",
        "core, from agent-icon",
    ),
    (
        "agent-icon-drag",
        "null: a drag of the character began; the core moves the window until the button is let go",
        "core, from agent-icon",
    ),
    (
        "agent-icon-ready",
        "null: the page listens for agent-icon-anchor now",
        "core, from agent-icon",
    ),
    (
        "agent-icon-anchor",
        "{ right: boolean, bottom: boolean, dropped: boolean, still: boolean }: the window's corner holding the character; still over a full-screen app",
        "agent-icon",
    ),
    (
        "agent-mic",
        "number (RMS 0..1, ~20 Hz) while the voice agent listens; null when it stops",
        "agent-icon",
    ),
    (
        "agent-talk",
        "null: as a press of the agent key; sent only on the user's click",
        "core, from agent-icon",
    ),
    (
        crate::audio::mic::MIC_LEVEL_EVENT,
        "number[] (waveform buckets)",
        "overlay only",
    ),
    (
        crate::audio::mic::MIC_METER_EVENT,
        "number (RMS 0..1, ~20 Hz)",
        "the window that called mic_level_start",
    ),
    (
        "tray-action",
        "\"dictate\" | \"meeting\" | \"meeting_flag\" | \"agent\" | \"agent_requests\"",
        "every window",
    ),
    (
        "work-mode",
        "{ state: \"Off\" | \"Loading\" | \"On\", cause: \"Manual\" | \"Idle\" | \"Startup\", error: string | null (why a start failed; Off only) }",
        "every window",
    ),
];

/// Every command and event the app exposes: Handy's (imported) and Whisper's feature stubs.
pub fn builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            crate::shortcut::change_audio_feedback_setting,
            crate::shortcut::change_audio_feedback_volume_setting,
            crate::shortcut::change_sound_theme_setting,
            crate::shortcut::change_theme_setting,
            crate::shortcut::change_start_hidden_setting,
            crate::shortcut::change_autostart_setting,
            crate::shortcut::change_selected_language_setting,
            crate::shortcut::change_spoken_languages_setting,
            crate::shortcut::change_debug_mode_setting,
            crate::shortcut::change_extra_recording_buffer_setting,
            crate::shortcut::change_paste_delay_ms_setting,
            crate::shortcut::change_paste_delay_after_ms_setting,
            crate::shortcut::change_reliable_paste_setting,
            crate::shortcut::change_paste_method_setting,
            crate::shortcut::get_available_typing_tools,
            crate::shortcut::change_typing_tool_setting,
            crate::shortcut::change_external_script_path_setting,
            crate::shortcut::change_clipboard_handling_setting,
            crate::shortcut::change_auto_submit_setting,
            crate::shortcut::change_auto_submit_key_setting,
            crate::shortcut::change_experimental_enabled_setting,
            crate::shortcut::update_custom_words,
            crate::shortcut::suspend_all_bindings,
            crate::shortcut::resume_all_bindings,
            crate::shortcut::change_mute_while_recording_setting,
            crate::shortcut::change_append_trailing_space_setting,
            crate::shortcut::change_lazy_stream_close_setting,
            crate::shortcut::change_chinese_script_setting,
            crate::shortcut::change_app_language_setting,
            crate::shortcut::change_show_whats_new_on_update_setting,
            crate::shortcut::change_write_numbers_as_digits_setting,
            crate::shortcut::change_whats_new_last_seen_version_setting,
            crate::shortcut::change_keyboard_implementation_setting,
            crate::shortcut::get_keyboard_implementation,
            crate::shortcut::change_show_tray_icon_setting,
            crate::shortcut::whisper_keys::start_whisper_keys_recording,
            crate::shortcut::whisper_keys::stop_whisper_keys_recording,
            crate::secure_input::get_secure_input_status,
            crate::secure_input::run_keyboard_diagnostic,
            crate::show_main_window_command,
            crate::main_window_ready,
            crate::tray::take_main_section,
            crate::commands::cancel_operation,
            crate::commands::is_portable,
            crate::commands::words_after_paste_reader,
            crate::commands::get_app_dir_path,
            crate::commands::get_app_settings,
            crate::commands::get_default_settings,
            crate::commands::get_log_dir_path,
            crate::commands::set_log_level,
            crate::commands::open_log_dir,
            crate::commands::open_app_data_dir,
            crate::commands::initialize_enigo,
            crate::commands::initialize_shortcuts,
            crate::commands::complete_onboarding,
            crate::commands::audio::get_windows_microphone_permission_status,
            crate::commands::audio::open_microphone_privacy_settings,
            crate::commands::audio::get_available_microphones,
            crate::commands::audio::set_selected_microphone,
            crate::commands::audio::get_selected_microphone,
            crate::commands::audio::get_available_output_devices,
            crate::commands::audio::set_selected_output_device,
            crate::commands::audio::get_selected_output_device,
            crate::commands::audio::play_test_sound,
            crate::commands::audio::check_custom_sounds,
            crate::notices::get_active_notices,
            crate::notices::dismiss_notice,
            crate::notices::dismiss_overlay_notice,
            crate::notices::open_portable_host_notes_dir,
            // dictation
            dictation::accept_draft,
            dictation::accept_draft_edited,
            dictation::start_draft_edit,
            dictation::end_draft_edit,
            dictation::agent_overlay_stop_all,
            dictation::accept_plain,
            dictation::use_my_words,
            dictation::overlay_offer_drawn,
            dictation::end_comment,
            dictation::start_comment,
            dictation::submit_comment,
            dictation::cancel,
            dictation::overlay_retry,
            dictation::overlay_esc,
            crate::windows::overlay_gate::overlay_ready,
            dictation::overlay_open_settings,
            dictation::answer_work_prompt,
            // settings
            settings::list_modes,
            settings::get_comments,
            settings::delete_comment,
            settings::get_rulesheet,
            settings::set_rulesheet,
            settings::get_mode_table,
            settings::set_mode_table,
            settings::get_keybinds,
            settings::set_keybinds,
            settings::work_mode_get,
            settings::work_mode_state,
            settings::work_mode_set,
            settings::work_mode_idle_get,
            settings::work_mode_idle_set,
            settings::models_info,
            settings::mic_level_start,
            settings::mic_level_stop,
            settings::docs_dir_get,
            settings::docs_dir_set,
            settings::docs_dir_open,
            settings::words_list,
            settings::words_add,
            settings::words_update,
            settings::words_set_state,
            settings::words_keep,
            settings::words_keep_all,
            settings::words_drop_pending,
            settings::words_undo,
            settings::words_switch_on,
            settings::words_learning_get,
            settings::words_learning_set,
            settings::keep_dictations_get,
            settings::keep_dictations_set,
            settings::words_delete,
            settings::old_history_get,
            settings::old_history_delete,
            // where each AI feature runs
            ai_config::get_ai_config,
            ai_config::set_ai_feature,
            ai_config::set_ai_writing,
            ai_config::set_ai_key,
            ai_config::copy_ai_key,
            ai_config::clear_ai_key,
            ai_config::list_ai_models,
            ai_config::test_ai_feature,
            // model download (1.1) and the extension's folder
            download::models_plan,
            download::models_download_start,
            download::models_download_pause,
            download::meet_extension_dir,
            // meeting
            meeting::meeting_start,
            meeting::meeting_stop,
            meeting::meeting_flag,
            meeting::meeting_list,
            meeting::meeting_get,
            meeting::text_search,
            meeting::meeting_rename,
            meeting::meeting_speaker_rename,
            meeting::meeting_notes_save,
            meeting::meeting_user_name_get,
            meeting::meeting_user_name_set,
            meeting::meeting_keep_audio_get,
            meeting::meeting_keep_audio_set,
            meeting::meeting_pairing_get,
            meeting::meeting_extension_get,
            meeting::meeting_extension_set,
            meeting::meeting_summary_retry,
            meeting::meeting_task_mark,
            meeting::meeting_notes_set,
            meeting::meeting_delete,
            meeting::call_detected_get,
            meeting::call_record,
            meeting::call_not_now,
            meeting::call_always,
            meeting::call_undo,
            meeting::call_card_closed,
            meeting::call_detect_get,
            meeting::call_detect_set,
            meeting::call_apps_list,
            meeting::call_app_mode_get,
            meeting::call_app_mode_set,
            // agent
            agent::agent_requests_list,
            agent::agent_request_decide,
            agent::agent_log,
            agent::agent_jobs_list,
            agent::agent_shortcuts_list,
            agent::agent_shortcut_save,
            agent::agent_shortcut_delete,
            crate::remote_image::block_image_load,
            agent::agent_dashboard_get,
            agent::agent_dashboard_apply,
            agent::agent_state,
            agent::agent_job_send,
            agent::agent_block_job_send,
            agent::agent_job_retry,
            agent::agent_key_present,
            agent::agent_schedule_cancel,
            agent::agent_wake_get,
            agent::agent_wake_set,
            agent::agent_browser_with_work_mode_get,
            agent::agent_browser_with_work_mode_set,
            agent::agent_browser_installed,
            agent::agent_missed_run,
            agent::agent_missed_skip,
            agent::agent_stop_all,
            agent::agent_spend_cap_get,
            agent::agent_spend_cap_set,
            agent::agent_job_steps,
            agent::agent_job_seen,
            agent::agent_job_continue,
            agent::agent_job_stop,
            agent::agent_job_delete,
            agent::agent_chat_send,
            agent::agent_job_reply,
            agent::agent_quick_read,
            agent::agent_threads_list,
            agent::agent_thread_get,
            agent::agent_thread_rename,
            agent::agent_thread_delete,
            agent::agent_thread_undelete,
            agent::agent_save_table,
            agent::agent_history_get,
            agent::agent_history_set,
            agent::lessons_list,
            agent::lesson_update,
            agent::lesson_delete,
        ])
        .events(collect_events![
            crate::notices::NoticesChanged,
            crate::tray::MainSection,
            dictation::OverlayEvent,
            meeting::MeetingEvent,
            agent::AgentEvent,
            agent::QuickRead,
            crate::models_download::ModelsDownload,
        ])
}

#[cfg(test)]
mod tests {
    use specta_typescript::{BigIntExportBehavior, Typescript};

    const FEATURES: [(&str, &str); 5] = [
        ("dictation", include_str!("dictation.rs")),
        ("settings", include_str!("settings.rs")),
        ("meeting", include_str!("meeting.rs")),
        ("agent", include_str!("agent.rs")),
        ("download", include_str!("download.rs")),
    ];

    /// Each event and its variants, by the contracts in docs/room/plans/t6.md, t7.md and t8.md.
    const EVENTS: [(&str, &str, &[&str]); 3] = [
        (
            "overlay",
            "OverlayEvent",
            &[
                "Show",
                "Hide",
                "Mode",
                "Live",
                "ContextStart",
                "Context",
                "ContextConfirmed",
                "ContextCancelled",
                "Loading",
                "DraftChunk",
                "DraftReplace",
                "Inserted",
                "Learned",
                "DraftDone",
                "Commenting",
                "EscPending",
                "CommentText",
                "WorkPrompt",
                "CallPrompt",
                "CallStarted",
                "CallFailed",
                "CallGone",
                "AgentStart",
                "AgentText",
                "AgentSent",
                "AgentStopping",
                "AgentStopped",
                "Error",
            ],
        ),
        (
            "meeting",
            "MeetingEvent",
            &[
                "Started",
                "Flagged",
                "Stopped",
                "SummaryReady",
                "SummaryFailed",
                "Error",
            ],
        ),
        (
            "agent",
            "AgentEvent",
            &["State", "Request", "Log", "TabChanged"],
        ),
    ];

    fn camel(snake: &str) -> String {
        let mut out = String::new();
        let mut upper = false;
        for c in snake.chars() {
            if c == '_' {
                upper = true;
            } else if upper {
                out.extend(c.to_uppercase());
                upper = false;
            } else {
                out.push(c);
            }
        }
        out
    }

    /// Commands that hand data back to the UI, so a stub returning `()` would force a later task to
    /// change the signature (and the shared bindings): every `*_list` and `*_get`, plus these.
    fn returns_data(name: &str) -> bool {
        name.ends_with("_list")
            || name.ends_with("_get")
            || [
                "meeting_start",
                "meeting_stop",
                "agent_log",
                "agent_state",
                "agent_key_present",
            ]
            .contains(&name)
    }

    /// Every `pub fn` in the four feature files reaches the generated bindings, so one list registers
    /// them all, and the `overlay`, `meeting` and `agent` events carry every variant. Also refreshes
    /// the files the front end builds against: `bindings.ts`, and `features.json` (feature -> command
    /// name -> Rust return type, so a changed signature shows up as a diff) for `src/ipc`.
    #[test]
    fn all_feature_commands_registered() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/bindings");
        let path = format!("{dir}/bindings.ts");
        super::builder()
            .export(
                Typescript::default().bigint(BigIntExportBehavior::Number),
                &path,
            )
            .unwrap();
        let ts = std::fs::read_to_string(&path).unwrap();

        let command = regex::Regex::new(
            r"(?s)pub (?:async )?fn (\w+)\(.*?\)\s*->\s*Result<(.*?), String>\s*\{",
        )
        .unwrap();
        let mut features = Vec::new();
        for (feature, src) in FEATURES {
            let commands: Vec<(String, String)> = command
                .captures_iter(src)
                .map(|c| (c[1].to_string(), c[2].to_string()))
                .collect();
            assert!(!commands.is_empty(), "{feature} has no commands");
            assert_eq!(
                commands.len(),
                src.matches("#[tauri::command]").count(),
                "{feature}: every command returns Result<_, String>"
            );
            let mut rows = Vec::new();
            for (name, returns) in &commands {
                // The invoke call itself, not any quoted string with the same text.
                assert!(
                    ts.contains(&format!("TAURI_INVOKE(\"{name}\"")),
                    "{name} is not in the bindings"
                );
                assert!(
                    !(returns_data(name) && returns == "()"),
                    "{name} returns data but is stubbed as ()"
                );
                rows.push(format!("    \"{}\": \"{returns}\"", camel(name)));
            }
            features.push(format!("  \"{feature}\": {{\n{}\n  }}", rows.join(",\n")));
        }
        std::fs::write(
            format!("{dir}/features.json"),
            format!("{{\n{}\n}}\n", features.join(",\n")),
        )
        .unwrap();
        let mut raw: serde_json::Map<String, serde_json::Value> = super::RAW_EVENTS
            .iter()
            .map(|(name, payload, to)| {
                (
                    name.to_string(),
                    serde_json::json!({ "payload": payload, "to": to }),
                )
            })
            .collect();
        // Not a raw event: the `overlay` event's DraftDone meaning check (planner #29/#30).
        raw.insert(
            "overlay:DraftDone".into(),
            serde_json::json!({
                "payload": "{ type: \"DraftDone\", missing: { kind: \"Number\" | \"Name\" | \"Negation\", text: string }[] }",
                "rule": "empty missing: no chip; the chip's Use my words calls use_my_words(), which pastes the tidied transcript; Enter still accepts the draft; no automatic retry or swap. Before DraftDone, DraftReplace { text } replaces the streamed preview when the cleaned final reply differs; the inserted text is always that final reply (R-M6)",
                "to": "overlay",
            }),
        );
        // Not a raw event: the codes the `overlay` event's Error message starts with (t6-vf-20b).
        raw.insert(
            "overlay:Error".into(),
            serde_json::json!({
                "payload": "{ type: \"Error\", message: \"<code>: <detail>\" }",
                "codes": super::dictation::OVERLAY_ERROR_CODES,
                "rule": "an error the user must see is sent as Show { placement: \"centered\" } then Error; the overlay drops an Error that arrives while it is hidden (a cancelled session's late error sends no Show), t6-vf-29",
                "to": "overlay",
            }),
        );
        std::fs::write(
            format!("{dir}/raw-events.json"),
            serde_json::to_string_pretty(&raw).unwrap() + "\n",
        )
        .unwrap();

        // The room downloads only the manifest's models (fetch-models.ps1): no command may download
        // from the upstream catalog (blob.handy.computer, HF handy-computer/*).
        let downloads: Vec<&str> = ts
            .match_indices("TAURI_INVOKE(\"download_")
            .map(|(i, _)| ts[i..].split('"').nth(1).unwrap_or(""))
            .collect();
        assert!(
            downloads.is_empty(),
            "download commands are exposed: {downloads:?}"
        );

        // d149: the old speech engine (transcribe.cpp), its model catalog and its settings are
        // gone, so none of their commands may be exposed.
        let old_engine: Vec<&str> = [
            "get_available_models",
            "get_model_info",
            "delete_model",
            "get_retired_models",
            "delete_retired_model",
            "cancel_download",
            "set_active_model",
            "get_current_model",
            "rescan_local_models",
            "change_vad_backend_setting",
            "change_vad_enabled_setting",
            "change_transcribe_accelerator_setting",
            "change_transcribe_gpu_device",
            "get_available_accelerators",
            "change_long_form_chunking_setting",
            "change_filler_word_removal_enabled_setting",
            "change_translate_to_english_setting",
            "change_word_correction_threshold_setting",
            "change_language_detection_setting",
            "change_language_detection_window_setting",
        ]
        .into_iter()
        .filter(|c| ts.contains(&format!("TAURI_INVOKE(\"{c}\"")))
        .collect();
        assert!(
            old_engine.is_empty(),
            "the old engine's commands are exposed: {old_engine:?}"
        );

        assert!(
            ts.contains("modelsDownload: \"models-download\""),
            "the models-download event is not in the bindings"
        );

        for (event, ty, variants) in EVENTS {
            assert!(
                ts.contains(&format!("{event}: \"{event}\"")),
                "the {event} event is not in the bindings"
            );
            // Only this event's own type, so a variant name another event shares can't pass for it.
            let start = ts
                .find(&format!("export type {ty} ="))
                .unwrap_or_else(|| panic!("{ty} is not in the bindings"));
            let rest = &ts[start + 1..];
            let body = &rest[..rest.find("\nexport ").unwrap_or(rest.len())];
            for variant in variants.iter() {
                assert!(
                    body.contains(&format!("type: \"{variant}\"")),
                    "{event} variant {variant} is not in the bindings"
                );
            }
        }
    }
}
