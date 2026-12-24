//! Base schema: Whisper's transcription history (moved from `managers/history.rs`). Append-only.

pub fn list() -> &'static [&'static str] {
    &[
        "CREATE TABLE IF NOT EXISTS transcription_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_name TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            saved BOOLEAN NOT NULL DEFAULT 0,
            title TEXT NOT NULL,
            transcription_text TEXT NOT NULL
        );",
        "ALTER TABLE transcription_history ADD COLUMN post_processed_text TEXT;",
        "ALTER TABLE transcription_history ADD COLUMN post_process_prompt TEXT;",
        "ALTER TABLE transcription_history ADD COLUMN post_process_requested BOOLEAN NOT NULL DEFAULT 0;",
    ]
}
