//! The end-to-end harness's commands to a test instance, over stdin (decision 111 §1), so only the
//! process that started the app can send them. Compiled only into a `desktop-tests` build and read
//! only by a test instance (`WHISPER_TEST_INSTANCE=1`).
//!
//! One command a line: `open` (the main window, as the tray's "Open Whisper"), `dictate` (the
//! dictation keybind, `Input::Hotkey`) and `quit` (the tray's Quit). Nothing else: every other step
//! goes through the UI, as a user's would. Each line gets one reply line on stdout: `ok <command>`,
//! or `error: ...` for anything else.

use crate::dictation::{session::Input, DictationState};
use std::io::{BufRead, Write};
use tauri::{AppHandle, Manager};

/// A command the harness may send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    Dictate,
    Quit,
}

impl Command {
    /// One line from stdin, surrounding spaces and a CR ignored; anything else is no command.
    pub fn parse(line: &str) -> Option<Command> {
        match line.trim() {
            "open" => Some(Command::Open),
            "dictate" => Some(Command::Dictate),
            "quit" => Some(Command::Quit),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Command::Open => "open",
            Command::Dictate => "dictate",
            Command::Quit => "quit",
        }
    }
}

/// The reply line for `line` once `run` has acted on its command (`run` says whether it could).
pub fn reply(line: &str, run: impl FnOnce(Command) -> bool) -> String {
    match Command::parse(line) {
        Some(c) if run(c) => format!("ok {}", c.name()),
        Some(c) => format!("error: {} could not run", c.name()),
        None => "error: the commands are open, dictate and quit".to_string(),
    }
}

/// Reads the commands on its own thread, in a test instance only; stdin closing ends the thread.
pub fn start(app: &AppHandle) {
    if !crate::is_test_instance() {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("test-control".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let answer = reply(&line, |c| run(&app, c));
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{answer}");
                let _ = out.flush();
                if Command::parse(&line) == Some(Command::Quit) {
                    break;
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("desktop test: the stdin commands didn't start: {e}");
    }
}

fn run(app: &AppHandle, c: Command) -> bool {
    match c {
        Command::Open => {
            let handle = app.clone();
            app.run_on_main_thread(move || crate::show_main_window(&handle))
                .is_ok()
        }
        Command::Dictate => app
            .try_state::<DictationState>()
            .is_some_and(|d| d.send(Input::Hotkey)),
        Command::Quit => {
            // The tray's Quit (lib.rs: "quit" => app.exit(0)).
            app.exit(0);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_open_dictate_and_quit_are_commands() {
        assert_eq!(Command::parse("open"), Some(Command::Open));
        assert_eq!(Command::parse(" dictate\r"), Some(Command::Dictate));
        assert_eq!(Command::parse("quit\n"), Some(Command::Quit));
        for other in [
            "",
            "Open",
            "dictate now",
            "enter",
            "text",
            "accept",
            "insert hello",
        ] {
            assert_eq!(Command::parse(other), None, "{other:?}");
        }
    }

    #[test]
    fn each_line_gets_one_reply() {
        let mut ran = Vec::new();
        assert_eq!(
            reply("dictate", |c| {
                ran.push(c);
                true
            }),
            "ok dictate"
        );
        assert_eq!(ran, [Command::Dictate]);
        assert_eq!(reply("open", |_| false), "error: open could not run");
        let mut called = false;
        assert!(reply("press enter", |_| {
            called = true;
            true
        })
        .starts_with("error:"));
        assert!(!called, "an unknown line runs nothing");
    }
}
