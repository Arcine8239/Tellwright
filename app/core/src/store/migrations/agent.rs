//! Agent schema (t8 Task 2, G3-CORE). Append-only: never edit or reorder an entry.
//! One exception: migration 1 lost its built-in shortcut row, which held a personal web
//! address and must not ship. A database that already ran migration 1 never runs it again, so it
//! keeps the row; a fresh one starts with no shortcut. The tables are unchanged.
//! Times are Unix milliseconds (UTC).

pub fn list() -> &'static [&'static str] {
    &[
        // 1: jobs, approvals, log, shortcuts, the dashboard and schedules.
        "CREATE TABLE agent_jobs (
            id TEXT PRIMARY KEY,
            text TEXT NOT NULL,
            status TEXT NOT NULL,
            session_id TEXT,
            created_at INTEGER NOT NULL,
            due_at INTEGER,
            late INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE approvals (
            id TEXT PRIMARY KEY,
            job TEXT NOT NULL,
            tool TEXT NOT NULL,
            input_json TEXT NOT NULL,
            input_hash TEXT NOT NULL,
            summary TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            answered_at INTEGER,
            allow INTEGER,
            used_at INTEGER
        );
        CREATE INDEX approvals_job ON approvals (job, created_at);
        CREATE TABLE agent_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job TEXT NOT NULL,
            at INTEGER NOT NULL,
            text TEXT NOT NULL
        );
        CREATE TABLE shortcuts (name TEXT PRIMARY KEY COLLATE NOCASE, steps TEXT NOT NULL);
        CREATE TABLE tabs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE COLLATE NOCASE,
            position INTEGER NOT NULL
        );
        CREATE TABLE blocks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tab INTEGER NOT NULL REFERENCES tabs (id) ON DELETE CASCADE,
            block_type TEXT NOT NULL,
            fields_json TEXT NOT NULL,
            pinned INTEGER NOT NULL DEFAULT 0,
            origin TEXT NOT NULL CHECK (origin IN ('agent', 'user')),
            user_edited INTEGER NOT NULL DEFAULT 0,
            job TEXT
        );
        CREATE INDEX blocks_tab ON blocks (tab);
        CREATE TABLE schedules (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            text TEXT NOT NULL,
            every TEXT NOT NULL,
            next_run INTEGER NOT NULL
        );",
        // 2: compare-and-swap edits: every change to a block's fields bumps its version.
        "ALTER TABLE blocks ADD COLUMN version INTEGER NOT NULL DEFAULT 0;",
        // 3: an approval keeps the whole action it asks about (t8-vf-90).
        "ALTER TABLE approvals ADD COLUMN detail TEXT;",
        // 4: what each job cost so far, summed over its SDK runs (t6-26 G7).
        "ALTER TABLE agent_jobs ADD COLUMN cost_usd REAL NOT NULL DEFAULT 0;
        ALTER TABLE agent_jobs ADD COLUMN input_tokens INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE agent_jobs ADD COLUMN output_tokens INTEGER NOT NULL DEFAULT 0;",
        // 5: what a browser action acts on, the page, and whether it is risky (t6-26 G12).
        "ALTER TABLE approvals ADD COLUMN element_json TEXT;
        ALTER TABLE approvals ADD COLUMN element_unknown INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE approvals ADD COLUMN page_json TEXT;
        ALTER TABLE approvals ADD COLUMN risky INTEGER NOT NULL DEFAULT 0;",
        // 6: a cancelled schedule is kept with its time (t6-27 G13); a page script's request says so
        // and shows its code (t6-27 G15).
        "ALTER TABLE schedules ADD COLUMN cancelled_at INTEGER;
        ALTER TABLE approvals ADD COLUMN action TEXT;
        ALTER TABLE approvals ADD COLUMN code TEXT;",
        // 7: scheduled jobs with work mode off (t6-30, decision 66): one missed notice per job, and
        // the agent's own settings ("Run scheduled jobs when work mode is off").
        "CREATE TABLE agent_missed (
            schedule_id INTEGER PRIMARY KEY,
            text TEXT NOT NULL,
            due_at INTEGER NOT NULL
        );
        CREATE TABLE agent_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        // 8: agent autonomy (t6-32, decision 71): the rule that made a request ask, and what the agent
        // spent each day (the daily spend cap).
        "ALTER TABLE approvals ADD COLUMN rule TEXT;
        CREATE TABLE agent_spend (day TEXT PRIMARY KEY, usd REAL NOT NULL);",
        // 9: the job timeline (t6-31, decision 70): every step a job took, and the job's headline,
        // source (typed, voice or schedule), times, whether the user has seen it, and its ceiling.
        "CREATE TABLE agent_steps (
            job TEXT NOT NULL,
            seq INTEGER NOT NULL,
            at INTEGER NOT NULL,
            kind TEXT NOT NULL,
            model TEXT,
            title TEXT NOT NULL,
            input_json TEXT,
            result_summary TEXT,
            result_full TEXT,
            thinking TEXT,
            status TEXT NOT NULL,
            duration_ms INTEGER,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cost_usd REAL NOT NULL DEFAULT 0,
            decided_auto INTEGER,
            decided_rule TEXT,
            request_id TEXT,
            answered_by TEXT,
            answered_at INTEGER,
            bytes INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (job, seq)
        );
        CREATE INDEX agent_steps_request ON agent_steps (request_id);
        CREATE TABLE agent_step_bytes (job TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
        ALTER TABLE agent_jobs ADD COLUMN headline TEXT;
        ALTER TABLE agent_jobs ADD COLUMN source TEXT NOT NULL DEFAULT 'typed';
        ALTER TABLE agent_jobs ADD COLUMN started_at INTEGER;
        ALTER TABLE agent_jobs ADD COLUMN ended_at INTEGER;
        ALTER TABLE agent_jobs ADD COLUMN seen_at INTEGER;
        ALTER TABLE agent_jobs ADD COLUMN ceiling_usd REAL NOT NULL DEFAULT 2.0;",
        // 10: the #11 live findings (F5): how long a step waited for the user's yes, apart from its run time.
        "ALTER TABLE agent_steps ADD COLUMN wait_ms INTEGER;",
        // 11: d264 chat: a chat is a thread of jobs. `agent_threads` holds the chat (its title, when it was
        // made and last used, and `deleted_at` while its 30 seconds of undo last); `agent_jobs.thread_id`
        // says which chat a job belongs to (null for every job that is not part of one).
        "CREATE TABLE agent_threads (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            deleted_at INTEGER
        );
        ALTER TABLE agent_jobs ADD COLUMN thread_id TEXT;
        CREATE INDEX agent_jobs_thread ON agent_jobs (thread_id, created_at);",
        // 12: agent-12 CL-6: what a job learned at a wall, given to later jobs. `updated` is when it
        // was last saved, edited or given to a job.
        "CREATE TABLE agent_lessons (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job TEXT NOT NULL,
            site TEXT,
            shortcut TEXT COLLATE NOCASE,
            problem TEXT NOT NULL,
            cause TEXT NOT NULL,
            worked TEXT NOT NULL,
            created INTEGER NOT NULL,
            updated INTEGER NOT NULL
        );
        CREATE INDEX agent_lessons_job ON agent_lessons (job);",
    ]
}
