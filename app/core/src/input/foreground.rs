//! The foreground window's exe, title and elevation, and the app-to-mode guess (D1-INPUT).

use crate::ipc::settings::ModeRow;

/// The mode for a window: the highest-priority row of the app-to-mode table that matches, ties
/// going to the earlier row; `"basic"` when none does. A row matches when its `exe` is empty or
/// equals one of its `|`-separated alternatives, and its `title_contains` is empty or one of its
/// `|`-separated alternatives is in the title. Both compare case-insensitively.
pub fn guess_mode(table: &[ModeRow], exe: &str, title: &str) -> String {
    let (exe, title) = (exe.to_lowercase(), title.to_lowercase());
    let alts = |field: &str| {
        field
            .split('|')
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty())
            .collect::<Vec<_>>()
    };
    let matches = |r: &ModeRow| {
        let (exes, titles) = (alts(&r.exe), alts(&r.title_contains));
        (exes.is_empty() || exes.contains(&exe))
            && (titles.is_empty() || titles.iter().any(|t| title.contains(t.as_str())))
    };
    let mut best: Option<&ModeRow> = None;
    for r in table.iter().filter(|r| matches(r)) {
        if best.is_none_or(|b| r.priority > b.priority) {
            best = Some(r);
        }
    }
    best.map_or_else(|| "basic".to_string(), |r| r.mode.clone())
}

/// The process behind a window: its exe file name, and whether it runs at a higher integrity level
/// than Whisper (then our input can't reach it).
#[cfg(windows)]
pub fn process_of(hwnd: isize) -> (String, bool) {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
    use windows::Win32::Security::{
        GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    /// The process's mandatory integrity level (its RID), or `None` if it can't be read.
    unsafe fn integrity(process: HANDLE) -> Option<u32> {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut buf = [0u8; 64];
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            buf.len() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *windows::Win32::Security::GetSidSubAuthorityCount(sid);
        Some(*windows::Win32::Security::GetSidSubAuthority(
            sid,
            u32::from(count) - 1,
        ))
    }

    // SAFETY: handles are checked and closed; buffers outlive the calls that fill them.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // A process we can't even query is protected or elevated: treat it as elevated.
            return (String::new(), pid != 0);
        };
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let exe = if QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(name.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
        {
            let full = String::from_utf16_lossy(&name[..len as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or("").to_string()
        } else {
            String::new()
        };
        let theirs = integrity(process);
        let _ = CloseHandle(process);
        let ours = integrity(GetCurrentProcess());
        let elevated = match (theirs, ours) {
            (Some(t), Some(o)) => t > o,
            (None, _) => true,
            _ => false,
        };
        (exe, elevated)
    }
}

/// The window's title.
#[cfg(windows)]
pub fn title_of(hwnd: isize) -> String {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 512];
    // SAFETY: the buffer outlives the call.
    let n = unsafe { GetWindowTextW(HWND(hwnd as *mut _), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(exe: &str, title_contains: &str, mode: &str, priority: i32) -> ModeRow {
        ModeRow {
            exe: exe.into(),
            title_contains: title_contains.into(),
            mode: mode.into(),
            priority,
        }
    }

    /// Task 3's seed rows.
    fn seeds() -> Vec<ModeRow> {
        vec![
            row("", "gmail", "email", 10),
            row("", "discord", "chill message", 10),
            row("", "chatgpt", "AI prompt", 10),
            row("", "notion|obsidian|onenote", "notes", 10),
        ]
    }

    #[test]
    fn guess_mode_matches_title() {
        assert_eq!(guess_mode(&seeds(), "chrome.exe", "Inbox - Gmail"), "email");
        assert_eq!(
            guess_mode(&seeds(), "notepad.exe", "Untitled - Notepad"),
            "basic"
        );
        assert_eq!(guess_mode(&[], "chrome.exe", "Inbox - Gmail"), "basic");
    }

    #[test]
    fn guess_mode_takes_pipe_alternatives() {
        assert_eq!(
            guess_mode(&seeds(), "Obsidian.exe", "vault - Obsidian"),
            "notes"
        );
        assert_eq!(
            guess_mode(&seeds(), "ONENOTE.EXE", "Meeting notes - OneNote"),
            "notes"
        );
        let table = [row("code.exe|cursor.exe", "", "code", 5)];
        assert_eq!(guess_mode(&table, "Cursor.exe", "main.rs"), "code");
        assert_eq!(guess_mode(&table, "codex.exe", "main.rs"), "basic");
    }

    #[test]
    fn guess_mode_needs_both_exe_and_title() {
        let table = [row("chrome.exe", "gmail", "email", 1)];
        assert_eq!(guess_mode(&table, "chrome.exe", "Gmail"), "email");
        assert_eq!(guess_mode(&table, "firefox.exe", "Gmail"), "basic");
        assert_eq!(guess_mode(&table, "chrome.exe", "Docs"), "basic");
    }

    #[test]
    fn guess_mode_highest_priority_then_earlier_row() {
        let table = [
            row("", "gmail", "email", 10),
            row("chrome.exe", "gmail", "work email", 20),
            row("", "inbox", "inbox", 20),
        ];
        assert_eq!(
            guess_mode(&table, "chrome.exe", "Inbox - Gmail"),
            "work email"
        );
        assert_eq!(guess_mode(&table, "edge.exe", "Inbox - Gmail"), "inbox");
    }
}
