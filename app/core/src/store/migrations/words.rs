//! Words schema (t10 W1, decision 56): the user's private word list. Append-only: never edit or
//! reorder an entry. It lives only in `whisper.db` under the data folder.

pub fn list() -> &'static [&'static str] {
    &[
        // One row per spelling, as the user writes it, and each heard (misrecognised) form of it.
        // A heard form belongs to one spelling only. `corrections` counts the identical corrections
        // that taught it (one suggests the spelling, a second makes it active). A learned heard form
        // is `pending` until a second identical correction or the user's Keep, even on an active
        // word (VB t10-3 M2): only live ones replace.
        "CREATE TABLE lexicon (
            id INTEGER PRIMARY KEY,
            text TEXT NOT NULL UNIQUE COLLATE NOCASE,
            kind TEXT NOT NULL DEFAULT 'both' CHECK (kind IN ('hotword', 'replacement', 'both')),
            source TEXT NOT NULL CHECK (source IN ('manual', 'draft', 'after_paste', 'import')),
            state TEXT NOT NULL CHECK (state IN ('suggested', 'active', 'removed')),
            pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
            hits INTEGER NOT NULL DEFAULT 0,
            created TEXT NOT NULL,
            last_used TEXT
         );
         CREATE TABLE lexicon_heard (
            id INTEGER PRIMARY KEY,
            entry INTEGER NOT NULL REFERENCES lexicon (id) ON DELETE CASCADE,
            heard TEXT NOT NULL UNIQUE COLLATE NOCASE,
            corrections INTEGER NOT NULL DEFAULT 0,
            pending INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
            created TEXT NOT NULL
         );
         CREATE INDEX lexicon_heard_entry ON lexicon_heard (entry);",
        // Decision 168: a heard form learned before the rule, from one real word to another, is
        // switched `off` (still listed); only the user's turn-back-on makes it live again.
        "ALTER TABLE lexicon_heard ADD COLUMN off INTEGER NOT NULL DEFAULT 0 CHECK (off IN (0, 1));",
        // d221: who made a heard form live, 'whisper' (a second identical fix) or 'user' (Keep,
        // Keep all, typed in); NULL while it waits, and for forms made live before this column.
        "ALTER TABLE lexicon_heard ADD COLUMN live_by TEXT CHECK (live_by IN ('whisper', 'user'));",
    ]
}
