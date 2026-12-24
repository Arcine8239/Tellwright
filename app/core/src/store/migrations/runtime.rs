//! Runtime schema. Filled by t6 Task 3 (D1-RUNTIME). Append-only: never edit or reorder an entry.

pub fn list() -> &'static [&'static str] {
    &[
        // Modes, the comment banks, the app-to-mode table (title_contains and exe hold `|`-separated
        // alternatives; empty means any), the scheduler's jobs and the notes index.
        "CREATE TABLE modes (name TEXT PRIMARY KEY, created_at TEXT NOT NULL);
         INSERT INTO modes (name, created_at) VALUES
            ('basic', '2026-11-29T00:00:00Z'),
            ('email', '2026-11-29T00:00:00Z'),
            ('chill message', '2026-11-29T00:00:00Z'),
            ('AI prompt', '2026-11-29T00:00:00Z'),
            ('notes', '2026-11-29T00:00:00Z');
         CREATE TABLE comments (
            id INTEGER PRIMARY KEY,
            mode TEXT NOT NULL,
            at TEXT NOT NULL,
            draft TEXT NOT NULL,
            text TEXT NOT NULL
         );
         CREATE INDEX comments_mode_at ON comments (mode, at);
         CREATE TABLE mode_table (
            id INTEGER PRIMARY KEY,
            exe TEXT NOT NULL,
            title_contains TEXT NOT NULL,
            mode TEXT NOT NULL,
            priority INTEGER NOT NULL
         );
         INSERT INTO mode_table (exe, title_contains, mode, priority) VALUES
            ('', 'gmail', 'email', 10),
            ('', 'discord', 'chill message', 10),
            ('', 'chatgpt', 'AI prompt', 10),
            ('', 'notion|obsidian|onenote', 'notes', 10);
         CREATE TABLE jobs (
            kind TEXT PRIMARY KEY,
            next_run TEXT,
            last_run TEXT,
            late INTEGER NOT NULL DEFAULT 0
         );
         CREATE VIRTUAL TABLE notes_fts USING fts5(path, title, body);",
        // The user's keybinds, one row per action (defaults live in code; a row overrides one).
        "CREATE TABLE keybinds (action TEXT PRIMARY KEY, binding TEXT NOT NULL);",
        // Small runtime settings (work mode's idle time-out), one value per key.
        "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    ]
}
