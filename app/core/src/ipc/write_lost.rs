//! d197: the agent_* and words_* commands that touch whisper.db run off the main thread, and a
//! write that finally fails tells the user what wasn't saved (`notices::write_failed`), never
//! silently. This file holds each write command's words for that notice (`lost`), and the tests
//! that pin all 40 commands: 28 agent_* (ipc/agent.rs) and 12 words_* (ipc/settings.rs), the
//! final tree's list (VB's freeze map plus agent_job_stop, agent_key_present, words_switch_on).

/// What each write command's final failure tells the user: `notices::write_failed`'s `lost`.
pub(crate) const LOST: &[(&str, &str)] = &[
    (
        "agent_request_decide",
        "Your answer to the agent wasn't saved",
    ),
    ("agent_shortcut_save", "Your agent shortcut wasn't saved"),
    (
        "agent_shortcut_delete",
        "Your agent shortcut wasn't removed",
    ),
    (
        "agent_dashboard_apply",
        "Your dashboard change wasn't saved",
    ),
    ("agent_job_send", "Your agent job wasn't sent"),
    ("agent_block_job_send", "Your agent job wasn't sent"),
    ("agent_job_retry", "Your agent job's retry wasn't started"),
    ("agent_wake_set", "Your wake setting wasn't saved"),
    (
        "agent_browser_with_work_mode_set",
        "Your BrowserOS setting wasn't saved",
    ),
    ("agent_missed_run", "The missed agent job wasn't run"),
    (
        "agent_missed_skip",
        "Skipping the missed agent job wasn't saved",
    ),
    ("agent_stop_all", "Stopping all agent jobs didn't finish"),
    (
        "agent_spend_cap_set",
        "Your agent spending limit wasn't saved",
    ),
    ("agent_job_seen", "An agent job's seen mark wasn't saved"),
    (
        "agent_job_continue",
        "Your go-ahead for the agent job wasn't saved",
    ),
    ("agent_job_stop", "Stopping the agent job didn't finish"),
    ("agent_job_delete", "The agent job wasn't deleted"),
    ("agent_chat_send", "Your chat message wasn't sent"),
    ("agent_job_reply", "Your reply wasn't sent"),
    ("lesson_update", "Your change to a lesson wasn't saved"),
    ("lesson_delete", "Your lesson wasn't removed"),
    ("agent_thread_rename", "The chat's new name wasn't saved"),
    ("agent_thread_delete", "The chat wasn't deleted"),
    ("agent_thread_undelete", "The chat wasn't restored"),
    ("agent_save_table", "The table wasn't saved"),
    (
        "agent_history_set",
        "Your agent history setting wasn't saved",
    ),
    ("agent_schedule_cancel", "The schedule wasn't cancelled"),
    ("words_add", "Your new word wasn't saved"),
    ("words_update", "Your word change wasn't saved"),
    ("words_set_state", "Your word list change wasn't saved"),
    ("words_keep", "The word you kept wasn't saved"),
    ("words_keep_all", "The word you kept wasn't saved"),
    ("words_drop_pending", "Dropping a heard form wasn't saved"),
    ("words_undo", "Your word undo wasn't saved"),
    (
        "words_switch_on",
        "Switching a heard form back on wasn't saved",
    ),
    ("words_delete", "The word wasn't deleted"),
    (
        "words_learning_set",
        "Your word learning setting wasn't saved",
    ),
];

/// The words for `command`'s lost change. A write command missing from `LOST` fails the tests.
pub(crate) fn lost(command: &str) -> &'static str {
    LOST.iter()
        .find(|(c, _)| *c == command)
        .map(|(_, w)| *w)
        .unwrap_or("A change wasn't saved")
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT_SRC: &str = include_str!("agent.rs");
    const SETTINGS_SRC: &str = include_str!("settings.rs");

    /// The agent_* commands that only read (agent_key_present reads the key store, not the db).
    const AGENT_READS: [&str; 17] = [
        "agent_requests_list",
        "agent_log",
        "agent_jobs_list",
        "agent_shortcuts_list",
        "agent_dashboard_get",
        "agent_key_present",
        "agent_state",
        "agent_wake_get",
        "agent_browser_with_work_mode_get",
        "agent_browser_installed",
        "agent_spend_cap_get",
        "agent_job_steps",
        "agent_history_get",
        "agent_threads_list",
        "agent_thread_get",
        "agent_quick_read",
        "lessons_list",
    ];

    const AGENT_WRITES: [&str; 27] = [
        "agent_request_decide",
        "agent_shortcut_save",
        "agent_shortcut_delete",
        "agent_dashboard_apply",
        "agent_job_send",
        "agent_block_job_send",
        "agent_job_retry",
        "agent_wake_set",
        "agent_browser_with_work_mode_set",
        "agent_missed_run",
        "agent_missed_skip",
        "agent_stop_all",
        "agent_spend_cap_set",
        "agent_job_seen",
        "agent_job_continue",
        "agent_job_stop",
        "agent_job_delete",
        "agent_history_set",
        "agent_schedule_cancel",
        "agent_chat_send",
        "agent_job_reply",
        "agent_thread_rename",
        "agent_thread_delete",
        "agent_thread_undelete",
        "agent_save_table",
        "lesson_update",
        "lesson_delete",
    ];

    const WORDS_READS: [&str; 2] = ["words_list", "words_learning_get"];

    const WORDS_WRITES: [&str; 10] = [
        "words_add",
        "words_update",
        "words_set_state",
        "words_keep",
        "words_keep_all",
        "words_drop_pending",
        "words_undo",
        "words_switch_on",
        "words_delete",
        "words_learning_set",
    ];

    fn reads() -> Vec<&'static str> {
        AGENT_READS.iter().chain(&WORDS_READS).copied().collect()
    }

    fn writes() -> Vec<&'static str> {
        AGENT_WRITES.iter().chain(&WORDS_WRITES).copied().collect()
    }

    /// One `#[tauri::command]` as written: its attribute line, whether it is an `async fn`, and
    /// its text up to the next command.
    struct Command {
        name: String,
        attr: String,
        is_async_fn: bool,
        body: String,
    }

    fn is_sig(line: &str) -> bool {
        line.starts_with("pub fn ") || line.starts_with("pub async fn ")
    }

    /// The command `block` (its attribute line first) declares, if its name starts with `prefix`.
    fn command_at(block: &[&str], prefix: &str) -> Option<Command> {
        let sig = block.iter().map(|l| l.trim_start()).find(|t| is_sig(t))?;
        let is_async_fn = sig.starts_with("pub async fn ");
        let rest = sig
            .trim_start_matches("pub async fn ")
            .trim_start_matches("pub fn ");
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.starts_with(prefix) {
            return None;
        }
        Some(Command {
            name,
            attr: block[0].trim().to_string(),
            is_async_fn,
            body: block.join("\n"),
        })
    }

    /// Every `#[tauri::command]` in `src` whose name starts with `prefix`.
    fn commands(src: &str, prefix: &str) -> Vec<Command> {
        let lines: Vec<&str> = src.lines().collect();
        let starts: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].trim_start().starts_with("#[tauri::command"))
            .collect();
        let mut out = Vec::new();
        for (k, &i) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(lines.len());
            if let Some(command) = command_at(&lines[i..end], prefix) {
                out.push(command);
            }
        }
        out
    }

    fn all() -> Vec<Command> {
        let mut all = commands(AGENT_SRC, "agent_");
        all.extend(commands(AGENT_SRC, "lesson"));
        all.extend(commands(SETTINGS_SRC, "words_"));
        all
    }

    /// The list the other tests check is the final tree's: a command added later fails here until
    /// it is listed, so it can't stay on the main thread unseen.
    #[test]
    fn the_forty_agent_and_words_commands_are_the_ones_listed() {
        let mut found: Vec<String> = all().into_iter().map(|c| c.name).collect();
        found.sort();
        let mut listed: Vec<String> = reads().into_iter().map(String::from).collect();
        listed.extend(writes().into_iter().map(String::from));
        listed.sort();
        assert_eq!(listed.len(), 56);
        assert_eq!(found, listed);
    }

    /// d197: Tauri runs a plain `fn` command on the main thread, so one waiting on the db's lock
    /// freezes every window. Each of the 40 is `#[tauri::command(async)]` or an `async fn`.
    #[test]
    fn every_agent_and_words_command_runs_off_the_main_thread() {
        let on_main: Vec<String> = all()
            .into_iter()
            .filter(|c| !c.is_async_fn && !c.attr.contains("async"))
            .map(|c| c.name)
            .collect();
        assert!(
            on_main.is_empty(),
            "{} of 40 commands still run on the main thread: {on_main:?}",
            on_main.len()
        );
    }

    /// d197: a write that finally fails raises `write_failed` with its own words: each write
    /// command has an entry in `LOST`, and its body passes `lost("<its name>")`.
    #[test]
    fn every_write_names_what_was_not_saved() {
        let writes = writes();
        let all = all();
        let mut missing = Vec::new();
        for c in all.iter().filter(|c| writes.contains(&c.name.as_str())) {
            let name = &c.name;
            let named = LOST.iter().any(|(n, _)| *n == name.as_str());
            let passed = c.body.contains(&format!("lost(\"{name}\")"));
            if !named || !passed {
                missing.push(format!("{name}: in LOST {named}, passes it {passed}"));
            }
        }
        assert!(
            missing.is_empty(),
            "{} of 27 writes don't name what wasn't saved: {missing:?}",
            missing.len()
        );
    }

    /// The words read as a sentence about the user's change, each named once, only for writes.
    #[test]
    fn the_lost_words_read_as_what_was_not_saved() {
        let writes = writes();
        for (i, (command, words)) in LOST.iter().enumerate() {
            assert!(writes.contains(command), "{command} isn't a write command");
            assert!(
                LOST[..i].iter().all(|(c, _)| c != command),
                "{command} is listed twice"
            );
            assert!(
                words.starts_with(char::is_uppercase),
                "{command}: {words:?}"
            );
            assert!(
                !words.ends_with('.'),
                "{command}: {words:?} ends in a full stop"
            );
            assert!(
                ["wasn't", "weren't", "didn't"]
                    .iter()
                    .any(|w| words.contains(w)),
                "{command}: {words:?} doesn't say what didn't happen"
            );
        }
    }

    /// A read that fails shows its own error where it was asked; it never raises the notice.
    #[test]
    fn reads_never_raise_the_write_failed_notice() {
        let reads = reads();
        let all = all();
        for c in all.iter().filter(|c| reads.contains(&c.name.as_str())) {
            assert!(
                !c.body.contains("write_failed") && !c.body.contains("lost(\""),
                "{} is a read",
                c.name
            );
        }
    }
}
