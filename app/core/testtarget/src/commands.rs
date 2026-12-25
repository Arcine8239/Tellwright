//! testtarget's commands on stdin for the end-to-end harness (decision 111 §2), one a line, one
//! reply line each: `front` (bring the window to the front), `text` (the text box's contents),
//! `enter` (press Enter, only while testtarget's own window is in front) and `esc` (press Esc, only
//! while testtarget's own window is the foreground window, checked right before the key is sent;
//! d192). A refused `esc` names only the foreground window's process image (`chrome.exe`), never
//! its title or class: a title can hold the user's private text, and the room reads these replies.
//! `f24` replies how many F24 releases the window has received, so a desktop test knows its own
//! tap has arrived. `tap` presses F24 (only while testtarget's own window is in front), so a desktop
//! test can have the last input come from this process and not from itself.

/// What the commands need from the window; the real one is Win32, the tests' a fake.
pub trait Window {
    /// Asks Windows to bring the window to the front; true when it is in front after.
    fn bring_front(&self) -> bool;
    /// Whether the window is the foreground window now.
    fn in_front(&self) -> bool;
    /// The text box's contents; `None` with `--no-edit`.
    fn text(&self) -> Option<String>;
    /// One Enter press and release.
    fn press_enter(&self);
    /// One Esc press and release, only if [`esc_allowed`] says so for the foreground window right
    /// now; otherwise nothing is sent and the refusal is returned.
    fn press_esc(&self) -> Result<(), String>;
    /// How many F24 releases the window has received.
    fn f24_seen(&self) -> u32;
    /// One F24 press and release, which no app acts on.
    fn press_f24(&self);
}

/// The reply line for one command line.
pub fn handle(line: &str, w: &impl Window) -> String {
    match line.trim() {
        "front" => {
            if w.bring_front() {
                "ok front".into()
            } else {
                "error: Windows refused the foreground".into()
            }
        }
        "text" => match w.text() {
            Some(t) => format!("text {}", escape(&t)),
            None => "error: no text box (--no-edit)".into(),
        },
        // Only into testtarget itself: never a key into whatever else is in front.
        "enter" => {
            if w.in_front() {
                w.press_enter();
                "ok enter".into()
            } else {
                "error: testtarget is not in front".into()
            }
        }
        // The same rule, checked again right before the key is sent (`press_esc`).
        "esc" => match w.press_esc() {
            Ok(()) => "ok esc".into(),
            Err(why) => why,
        },
        "f24" => format!("f24 {}", w.f24_seen()),
        "tap" => {
            if w.in_front() {
                w.press_f24();
                "ok tap".into()
            } else {
                "error: testtarget is not in front".into()
            }
        }
        _ => "error: the commands are front, text, enter, esc, f24 and tap".into(),
    }
}

/// Whether Esc may be sent: only while testtarget's own window (`own`) is the foreground window.
/// Otherwise the refusal names the foreground window's process image from `process_of`, or "unknown
/// process"; never a title or class.
pub fn esc_allowed(
    foreground: isize,
    own: isize,
    process_of: impl FnOnce(isize) -> Option<String>,
) -> Result<(), String> {
    if foreground != 0 && foreground == own {
        return Ok(());
    }
    let whose = if foreground == 0 {
        "no window is in front".to_string()
    } else {
        match process_of(foreground).filter(|name| !name.is_empty()) {
            Some(name) => format!("the window in front belongs to {name}"),
            None => "the window in front belongs to an unknown process".to_string(),
        }
    };
    Err(format!(
        "error: testtarget is not in front ({whose}); no Esc was sent"
    ))
}

/// The file name part of a process image path (`chrome.exe`), if there is one.
pub fn image_file_name(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// The text on one line: a backslash, CR and LF written as `\\`, `\r` and `\n`.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        front: Cell<bool>,
        allowed: bool,
        text: Option<String>,
        enters: Cell<u32>,
        escs: Cell<u32>,
        taps: Cell<u32>,
        f24s: u32,
        /// The process of the window in front when it isn't testtarget.
        other_process: Option<String>,
    }

    const OWN: isize = 42;
    const OTHER: isize = 7;
    /// The title of the other window: private text the reply must never carry.
    const OTHER_TITLE: &str = "Inbox - someone@example.com - Salary review";

    impl Window for Fake {
        fn bring_front(&self) -> bool {
            if self.allowed {
                self.front.set(true);
            }
            self.front.get()
        }
        fn in_front(&self) -> bool {
            self.front.get()
        }
        fn text(&self) -> Option<String> {
            self.text.clone()
        }
        fn press_enter(&self) {
            self.enters.set(self.enters.get() + 1);
        }
        fn press_esc(&self) -> Result<(), String> {
            let foreground = if self.front.get() { OWN } else { OTHER };
            esc_allowed(foreground, OWN, |_| self.other_process.clone())?;
            self.escs.set(self.escs.get() + 1);
            Ok(())
        }
        fn f24_seen(&self) -> u32 {
            self.f24s
        }
        fn press_f24(&self) {
            self.taps.set(self.taps.get() + 1);
        }
    }

    fn fake(front: bool, allowed: bool) -> Fake {
        Fake {
            front: Cell::new(front),
            allowed,
            text: Some("Hello there.\r\nSecond line \\ end".into()),
            enters: Cell::new(0),
            escs: Cell::new(0),
            taps: Cell::new(0),
            f24s: 2,
            other_process: Some("explorer.exe".into()),
        }
    }

    #[test]
    fn enter_is_pressed_only_while_testtarget_is_in_front() {
        let behind = fake(false, false);
        assert_eq!(
            handle("enter", &behind),
            "error: testtarget is not in front"
        );
        assert_eq!(behind.enters.get(), 0, "no key into another window");
        let front = fake(true, true);
        assert_eq!(handle("enter\r", &front), "ok enter");
        assert_eq!(front.enters.get(), 1);
    }

    #[test]
    fn front_says_when_windows_refuses() {
        assert_eq!(handle("front", &fake(false, true)), "ok front");
        assert_eq!(
            handle("front", &fake(false, false)),
            "error: Windows refused the foreground"
        );
    }

    #[test]
    fn text_replies_on_one_line() {
        assert_eq!(
            handle("text", &fake(false, false)),
            "text Hello there.\\r\\nSecond line \\\\ end"
        );
        let mut none = fake(false, false);
        none.text = None;
        assert!(handle("text", &none).starts_with("error:"));
    }

    #[test]
    fn f24_replies_with_how_many_arrived() {
        assert_eq!(handle("f24\r", &fake(false, false)), "f24 2");
    }

    #[test]
    fn tap_is_sent_only_while_testtarget_is_in_front() {
        let behind = fake(false, false);
        assert_eq!(handle("tap", &behind), "error: testtarget is not in front");
        assert_eq!(behind.taps.get(), 0, "no key into another window");
        let front = fake(true, true);
        assert_eq!(handle("tap\r", &front), "ok tap");
        assert_eq!(front.taps.get(), 1);
    }

    #[test]
    fn anything_else_is_refused() {
        let w = fake(true, true);
        for other in ["", "Enter", "Esc", "escape", "type hello", "quit"] {
            assert!(handle(other, &w).starts_with("error:"), "{other:?}");
        }
        assert_eq!(w.enters.get(), 0);
        assert_eq!(w.escs.get(), 0);
    }

    #[test]
    fn esc_is_pressed_only_into_testtarget_in_front() {
        let behind = fake(false, false);
        let reply = handle("esc", &behind);
        assert!(
            reply.starts_with("error: testtarget is not in front"),
            "{reply}"
        );
        assert!(
            reply.contains("explorer.exe") && !reply.contains(OTHER_TITLE),
            "{reply}"
        );
        assert_eq!(behind.escs.get(), 0, "no key into another window");
        let front = fake(true, true);
        assert_eq!(handle("esc\r", &front), "ok esc");
        assert_eq!(front.escs.get(), 1);
    }

    #[test]
    fn esc_is_allowed_only_while_testtarget_is_the_foreground_window() {
        let allowed = esc_allowed(OWN, OWN, |_| panic!("no name is needed"));
        assert_eq!(allowed, Ok(()));
        let refused = esc_allowed(OTHER, OWN, |h| {
            assert_eq!(h, OTHER, "the name asked for is the foreground window's");
            Some("chrome.exe".into())
        })
        .unwrap_err();
        assert!(
            refused.starts_with("error:") && refused.contains("chrome.exe"),
            "{refused}"
        );
        let no_window = esc_allowed(0, OWN, |_| None).unwrap_err();
        assert!(no_window.starts_with("error:"), "{no_window}");
        let none = esc_allowed(0, 0, |_| None);
        assert!(none.is_err(), "no foreground window is never ours");
    }

    #[test]
    fn the_refusal_names_the_process_image_never_a_title() {
        let chrome = image_file_name(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        let refused = esc_allowed(OTHER, OWN, |_| chrome).unwrap_err();
        assert!(refused.contains("chrome.exe"), "{refused}");
        assert!(!refused.contains(OTHER_TITLE), "{refused}");
        assert!(!refused.contains("Program Files"), "{refused}");
        for unreadable in [None, Some(String::new())] {
            let refused = esc_allowed(OTHER, OWN, |_| unreadable).unwrap_err();
            assert!(refused.contains("unknown process"), "{refused}");
        }
    }

    #[test]
    fn image_file_name_is_the_last_part_of_the_path() {
        assert_eq!(
            image_file_name(r"C:\Program Files\Google\Chrome\Application\chrome.exe").as_deref(),
            Some("chrome.exe")
        );
        assert_eq!(
            image_file_name("C:/Windows/explorer.exe").as_deref(),
            Some("explorer.exe")
        );
        assert_eq!(
            image_file_name("notepad.exe").as_deref(),
            Some("notepad.exe")
        );
        assert_eq!(image_file_name(""), None);
        assert_eq!(image_file_name(r"C:\dir\"), None);
    }
}
