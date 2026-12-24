//! Meeting schema (t7 Task 3, M2-AUDIO part 2). Append-only: never edit or reorder an entry.
//!
//! - `meetings`: one row per meeting. `dir` is its folder under `docs_dir()/meetings/`. `status` is
//!   `recording` (live), `processing` (stopped, transcript and summary being written), `ready`,
//!   `failed` (the summary failed; retry) or `unfinished` (Whisper closed mid-meeting).
//! - `speakers`: each speaker label's name and where it came from. `embedding` is the speaker's mean
//!   voice embedding, kept so a rename after the audio is deleted can still be remembered.
//! - `voices`: remembered voices, one per name (`VoiceStore`).
//! - `flags`: flagged moments, meeting milliseconds.
//! - `segments`: the named transcript, for click-to-rename in the Meetings tab.
//! - `meeting_prefs`: your name, keep audio, the listener's port and pairing token.
//! - `meeting_queue`: stopped meetings whose summary waits for work mode.
//! - `meetings.dropped_frames`: 20 ms audio frames the transcriber dropped; above 0, the meeting
//!   says its timings may drift.
//! - `meetings.capture_source`, `meetings.capture_app`, `meetings.echo_cancelled`: where the call
//!   audio came from (`browser`, `all_but_whisper`, `none`), the browser's name when it was one (all
//!   its tabs are recorded), and whether the mic had echo cancellation.
//! - `meetings.mic_recorded`, `meetings.call_silent`: whether the user's mic was recorded (without
//!   one, only the call is), and whether the call went silent while the mic heard speech.
//! - `mic_gaps`: stretches of a meeting with no mic recorded (it was unplugged, or a headset
//!   dropped), meeting ms; `back_ms` is NULL while it hasn't come back.
//! - `meetings.mic_blocked`, `meetings.mic_silent`: Windows' privacy switches kept the mic closed,
//!   and the mic sent only exact zeros.
//! - `meetings.capture_source` also takes `app` (d264, #10): a call app's own audio (Zoom) was
//!   recorded. SQLite cannot widen a CHECK, so #10 rebuilds `meetings` with every row and column
//!   kept; the runner turns foreign keys off around it (a DROP of the old table would cascade to
//!   its children) and checks them before it commits.
//! - `meetings.transcript_ran_on`, `meetings.summary_ran_on` (#11): where each was made, NULL for
//!   this PC.

pub fn list() -> &'static [&'static str] {
    &[
        "CREATE TABLE meetings (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            started_at TEXT NOT NULL,
            ended_at TEXT,
            platform TEXT CHECK (platform IN ('meet', 'zoom')),
            title TEXT NOT NULL DEFAULT '',
            dir TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'recording'
                CHECK (status IN ('recording', 'processing', 'ready', 'failed', 'unfinished')),
            error TEXT
        );
        CREATE TABLE speakers (
            meeting_id INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
            label TEXT NOT NULL,
            name TEXT NOT NULL,
            source TEXT NOT NULL CHECK (source IN ('page', 'voice', 'rename', 'user', 'unknown')),
            embedding BLOB,
            PRIMARY KEY (meeting_id, label)
        );
        CREATE TABLE voices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            embedding BLOB NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE flags (
            meeting_id INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
            at_ms INTEGER NOT NULL
        );
        CREATE INDEX flags_meeting ON flags (meeting_id);
        CREATE TABLE segments (
            meeting_id INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
            label TEXT NOT NULL,
            start_ms INTEGER NOT NULL,
            end_ms INTEGER NOT NULL,
            text TEXT NOT NULL
        );
        CREATE INDEX segments_meeting ON segments (meeting_id, start_ms);
        CREATE TABLE meeting_prefs (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        // 2: stopped meetings whose summary waits for work mode to be on again (t7 Task 8 ruling 1).
        "CREATE TABLE meeting_queue (
            meeting_id INTEGER PRIMARY KEY REFERENCES meetings(id) ON DELETE CASCADE
        );",
        // 3: audio frames the transcriber dropped (VB asr L2: each shifts later audio ~20 ms).
        "ALTER TABLE meetings ADD COLUMN dropped_frames INTEGER NOT NULL DEFAULT 0;",
        // 4: what the meeting's capture recorded, shown to the user (Verification B H1).
        "ALTER TABLE meetings ADD COLUMN capture_source TEXT NOT NULL DEFAULT 'none'
            CHECK (capture_source IN ('browser', 'all_but_whisper', 'none'));
        ALTER TABLE meetings ADD COLUMN capture_app TEXT;
        ALTER TABLE meetings ADD COLUMN echo_cancelled INTEGER NOT NULL DEFAULT 0;",
        // 5: a meeting without a mic records the call only (M3); a silent call is kept (VB M-2).
        "ALTER TABLE meetings ADD COLUMN mic_recorded INTEGER NOT NULL DEFAULT 1;
        ALTER TABLE meetings ADD COLUMN call_silent INTEGER NOT NULL DEFAULT 0;",
        // 6: the mic recorded, and whether it stood in for the one picked in Settings (decision 78 (d)).
        "ALTER TABLE meetings ADD COLUMN mic_name TEXT;
        ALTER TABLE meetings ADD COLUMN mic_fallback INTEGER NOT NULL DEFAULT 0;",
        // 7: a meeting a crash cut off is queued to finish on the next start, once (t7 Task 8).
        "ALTER TABLE meetings ADD COLUMN crash_queued INTEGER NOT NULL DEFAULT 0;",
        // 8: when the mic was lost mid-meeting, and when it came back (vc-hunt-H1).
        "CREATE TABLE mic_gaps (
            meeting_id INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
            lost_ms INTEGER NOT NULL,
            back_ms INTEGER
        );
        CREATE INDEX mic_gaps_meeting ON mic_gaps (meeting_id, lost_ms);",
        // 9: the mic was blocked by Windows' privacy switches, or sent only zeros (vc-hunt-M8).
        "ALTER TABLE meetings ADD COLUMN mic_blocked INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE meetings ADD COLUMN mic_silent INTEGER NOT NULL DEFAULT 0;",
        // 10: capture_source takes 'app' (d264 Zoom): the table is rebuilt with the wider CHECK. Every
        // row and column is copied as it is, in the same order; the id counter is carried so a deleted
        // id is never reused; speakers, segments, flags, meeting_queue and mic_gaps keep pointing at
        // `meetings` by name. No trigger, view or index is on this table.
        "CREATE TABLE meetings_new (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            started_at TEXT NOT NULL,
            ended_at TEXT,
            platform TEXT CHECK (platform IN ('meet', 'zoom')),
            title TEXT NOT NULL DEFAULT '',
            dir TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'recording'
                CHECK (status IN ('recording', 'processing', 'ready', 'failed', 'unfinished')),
            error TEXT,
            dropped_frames INTEGER NOT NULL DEFAULT 0,
            capture_source TEXT NOT NULL DEFAULT 'none'
                CHECK (capture_source IN ('browser', 'all_but_whisper', 'app', 'none')),
            capture_app TEXT,
            echo_cancelled INTEGER NOT NULL DEFAULT 0,
            mic_recorded INTEGER NOT NULL DEFAULT 1,
            call_silent INTEGER NOT NULL DEFAULT 0,
            mic_name TEXT,
            mic_fallback INTEGER NOT NULL DEFAULT 0,
            crash_queued INTEGER NOT NULL DEFAULT 0,
            mic_blocked INTEGER NOT NULL DEFAULT 0,
            mic_silent INTEGER NOT NULL DEFAULT 0
        );
        INSERT INTO meetings_new (id, started_at, ended_at, platform, title, dir, status, error, dropped_frames, capture_source, capture_app, echo_cancelled, mic_recorded, call_silent, mic_name, mic_fallback, crash_queued, mic_blocked, mic_silent)
            SELECT id, started_at, ended_at, platform, title, dir, status, error, dropped_frames, capture_source, capture_app, echo_cancelled, mic_recorded, call_silent, mic_name, mic_fallback, crash_queued, mic_blocked, mic_silent FROM meetings;
        INSERT INTO sqlite_sequence (name, seq)
            SELECT 'meetings_new', seq FROM sqlite_sequence
            WHERE name = 'meetings'
              AND NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'meetings_new');
        UPDATE sqlite_sequence
            SET seq = max(seq, COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'meetings'), 0))
            WHERE name = 'meetings_new';
        DROP TABLE meetings;
        ALTER TABLE meetings_new RENAME TO meetings;",
        // 11: where the transcript and the summary were made (overhaul contract): a provider's
        // name, NULL for this PC, which is true of every meeting from before.
        "ALTER TABLE meetings ADD COLUMN transcript_ran_on TEXT;
        ALTER TABLE meetings ADD COLUMN summary_ran_on TEXT;",
    ]
}
