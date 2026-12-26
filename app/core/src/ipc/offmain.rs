//! d197: no command waits on whisper.db, or on a lock a database write holds, on the main thread.
//! Tauri runs a plain `fn` command on the main thread, so a command that touches the database is
//! an `async fn` whose work runs here, on a blocking thread: the window, the tray and dictation
//! keep responding while a write waits for the database. Every command that reads or writes
//! whisper.db goes through one of the two:
//!
//! - [`blocking`]: the value, or the error's text, goes back to the caller, which shows it. For a
//!   read, and for an action whose failure the screen that asked already shows (a meeting's start,
//!   a delete).
//! - [`saving`]: a change the user made. If its write finally fails (the database or the disk
//!   failed, or the work stopped unexpectedly), the user is also told what wasn't saved
//!   ([`crate::notices::write_failed`]), even when the screen that asked is gone: never a silent
//!   drop. A refusal ("A meeting needs a title.") is only returned.
//!
//! "Finally": the database's own busy wait (`BUSY_TIMEOUT`) is the retry, spent on this thread,
//! not the main one. A seat converting a file of commands adds it to `CONVERTED` in the tests.
//!
//! VB: every rusqlite error but "no such row" counts as not saved ([`is_storage`]), a constraint
//! violation included. A work closure that uses one as a refusal (a duplicate name) maps it to a
//! plain `anyhow` error before returning, so it is only returned, and no Storage notice is raised.
//! The cause is logged (`write_failed` logs it with its chain): no `.context()` on an error that
//! reaches it may quote the user's words (a dictated word, a note's text); `lost` is the place for
//! what the user should see, and it is never logged.

use anyhow::Error;
use std::any::Any;
use tauri::AppHandle;

/// Why a command's work didn't happen.
#[derive(Debug)]
pub enum Failed {
    /// Refused, not found, or a failure the caller shows: returned as its text, nothing more.
    Refused(Error),
    /// The user's change wasn't saved: the database or the disk failed, or the work stopped
    /// unexpectedly. The user was told, naming `lost` ([`crate::notices::write_failed`]).
    NotSaved { lost: String, cause: Error },
}

impl From<Failed> for String {
    fn from(failed: Failed) -> String {
        match failed {
            Failed::Refused(e) => e.to_string(),
            Failed::NotSaved { lost, cause } => format!("{lost}: {cause}"),
        }
    }
}

/// Whether `e` is the database or the disk failing (not a refusal, and not "no such row"): a
/// write that failed this way lost the user's change.
pub fn is_storage(e: &Error) -> bool {
    e.chain().any(|cause| {
        cause.is::<std::io::Error>()
            || cause
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|e| !matches!(e, rusqlite::Error::QueryReturnedNoRows))
    })
}

/// What became of a command's work: its value, or why it failed. `done`'s error is a panic's
/// text. `lost` names a change the user made ([`saving`]); a storage failure or a panic of one is
/// `NotSaved`, and `tell` is called with it, once. A read ([`blocking`]) is never `NotSaved`.
pub(crate) fn settle<T>(
    lost: Option<&str>,
    done: Result<anyhow::Result<T>, String>,
    tell: impl FnOnce(&str, &Error),
) -> Result<T, Failed> {
    let (cause, not_saved) = match done {
        Ok(Ok(value)) => return Ok(value),
        Ok(Err(e)) => {
            let storage = is_storage(&e);
            (e, storage)
        }
        Err(panic) => (anyhow::anyhow!("it stopped unexpectedly ({panic})"), true),
    };
    match lost {
        Some(lost) if not_saved => {
            tell(lost, &cause);
            Err(Failed::NotSaved {
                lost: lost.to_string(),
                cause,
            })
        }
        _ => Err(Failed::Refused(cause)),
    }
}

/// Runs `work` on a blocking thread; its value or its error's text goes back to the caller.
pub async fn blocking<T, W>(app: &AppHandle, work: W) -> Result<T, String>
where
    T: Send + 'static,
    W: FnOnce(AppHandle) -> anyhow::Result<T> + Send + 'static,
{
    off_main(app, None, work).await
}

/// Runs `work`, a change the user made, on a blocking thread. If it finally fails, the user is
/// told `lost` ("The meeting name wasn't saved") as well as the caller.
pub async fn saving<T, W>(app: &AppHandle, lost: &str, work: W) -> Result<T, String>
where
    T: Send + 'static,
    W: FnOnce(AppHandle) -> anyhow::Result<T> + Send + 'static,
{
    off_main(app, Some(lost.to_string()), work).await
}

/// The work and its outcome on one blocking thread: the notice too, so nothing it waits for (the
/// tray's refresh) holds the async runtime's threads.
async fn off_main<T, W>(app: &AppHandle, lost: Option<String>, work: W) -> Result<T, String>
where
    T: Send + 'static,
    W: FnOnce(AppHandle) -> anyhow::Result<T> + Send + 'static,
{
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let worker = app.clone();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || work(worker)))
            .map_err(panic_text);
        settle(lost.as_deref(), done, |lost, cause| {
            crate::notices::write_failed(&app, lost, cause)
        })
        .map_err(String::from)
    })
    .await
    .unwrap_or_else(|e| Err(format!("Tellwright stopped this unexpectedly: {e}")))
}

/// A panic's message, for the error the caller gets.
fn panic_text(panic: Box<dyn Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// `settle` with a recording `tell`: the result and what the user was told.
    fn settled<T>(
        lost: Option<&str>,
        done: Result<anyhow::Result<T>, String>,
    ) -> (Result<T, Failed>, Vec<String>) {
        let told = RefCell::new(Vec::new());
        let r = settle(lost, done, |lost, cause| {
            told.borrow_mut().push(format!("{lost}: {cause}"))
        });
        (r, told.into_inner())
    }

    fn disk_full() -> Error {
        Error::new(std::io::Error::other("disk full")).context("writing the notes")
    }

    #[test]
    fn a_change_whose_write_failed_tells_the_user_once() {
        let (r, told) = settled::<()>(Some("Your notes weren't saved"), Ok(Err(disk_full())));
        assert!(matches!(r, Err(Failed::NotSaved { .. })), "{r:?}");
        assert_eq!(told, vec!["Your notes weren't saved: writing the notes"]);
        assert_eq!(
            String::from(r.unwrap_err()),
            "Your notes weren't saved: writing the notes"
        );
    }

    #[test]
    fn a_refusal_is_only_returned() {
        let refused = anyhow::anyhow!("A meeting needs a title.");
        let (r, told) = settled::<()>(Some("The meeting name wasn't saved"), Ok(Err(refused)));
        assert!(told.is_empty());
        assert_eq!(String::from(r.unwrap_err()), "A meeting needs a title.");
        let missing = Error::new(rusqlite::Error::QueryReturnedNoRows);
        let (r, told) = settled::<()>(Some("The meeting name wasn't saved"), Ok(Err(missing)));
        assert!(told.is_empty(), "no such row is not a lost write");
        assert!(matches!(r, Err(Failed::Refused(_))));
    }

    #[test]
    fn a_change_whose_work_stopped_unexpectedly_tells_the_user() {
        let (r, told) = settled::<()>(Some("Your notes weren't saved"), Err("boom".into()));
        assert!(matches!(r, Err(Failed::NotSaved { .. })));
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("boom"), "{told:?}");
    }

    #[test]
    fn a_read_never_tells_the_user_and_a_value_is_returned() {
        let (r, told) = settled::<()>(None, Ok(Err(disk_full())));
        assert!(told.is_empty());
        assert!(matches!(r, Err(Failed::Refused(_))));
        let (r, told) = settled(Some("x"), Ok(Ok(7)));
        assert_eq!((r.unwrap(), told.len()), (7, 0));
    }

    /// d197: the command files converted so far, with how many commands each has. A seat that
    /// converts a file adds it here.
    const CONVERTED: &[(&str, &str, usize)] = &[
        ("ipc/meeting.rs", include_str!("meeting.rs"), 31),
        ("ipc/agent.rs", include_str!("agent.rs"), 44),
    ];

    /// d197: every command in a converted file is an `async fn` whose work goes through
    /// `blocking` or `saving`, so none runs on the main thread.
    #[test]
    fn every_converted_command_runs_off_the_main_thread() {
        for (file, src, expected) in CONVERTED {
            let src = src.replace("\r\n", "\n");
            let commands: Vec<&str> = src
                .split("#[tauri::command]")
                .skip(1)
                .map(|rest| rest.split("\n}\n").next().unwrap_or(rest))
                .collect();
            assert_eq!(commands.len(), *expected, "{file}: commands found");
            for command in commands {
                let name = command
                    .split("pub ")
                    .nth(1)
                    .and_then(|s| s.split('(').next())
                    .unwrap_or(command);
                assert!(
                    name.starts_with("async fn "),
                    "{file}: `{name}` runs on the main thread"
                );
                assert!(
                    command.contains("offmain::blocking(") || command.contains("offmain::saving("),
                    "{file}: `{name}` doesn't go through offmain"
                );
            }
        }
    }
}
