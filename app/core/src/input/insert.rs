//! Text insertion into the saved target (D1-INPUT). Pastes through the clipboard and puts the
//! user's clipboard back once the target has read the text (d240); types into terminals; leaves the
//! text on the clipboard where neither can work (an elevated target, the desktop, a paste nothing
//! read).

use super::focus::{Target, TargetKind};

/// How the text reached the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// Pasted with Ctrl+V and read from the clipboard; the user's clipboard was restored.
    Pasted,
    /// Typed key by key (terminals), newlines flattened to spaces.
    Typed,
    /// The terminal lost the front part way through typing: the start was typed there, nothing was
    /// typed anywhere else, and the full draft waits on the clipboard (with its exclusions; the
    /// user's old clipboard isn't restored); the overlay says so (planner #36).
    PartlyTyped,
    /// Left on the clipboard for the user to paste (elevated target, no target, or nothing read
    /// the paste).
    Clipboard,
}

/// The desktop calls `insert` makes; a fake in unit tests.
pub(crate) trait Desk {
    /// Whether the window's process runs at a higher integrity level than ours, so our input
    /// can't reach it (UIPI).
    fn elevated(&self, hwnd: isize) -> bool;
    /// Whether the saved window still exists and belongs to the same process and thread.
    fn same_window(&self, t: &Target) -> bool;
    /// Puts `text` on the clipboard, excluded from history, cloud and monitors.
    fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()>;
    /// Pastes `text` into the window and, once it has been read, restores the user's clipboard.
    /// `NotRead` if nothing read it.
    fn paste(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()>;
    /// Brings the window forward and types `text` with Unicode key events, in short chunks with the
    /// foreground checked before each. `NotInFront` if nothing was typed; `LostFront` with the
    /// number of characters typed if the window lost the front part way.
    fn type_text(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()>;
}

/// vb-hunt-d-M5: told why the user's clipboard wasn't put back after a paste, maybe seconds
/// later and from another thread.
pub type ClipboardLost = std::sync::Arc<dyn Fn(String) + Send + Sync>;

/// Inserts `text` into the target captured when the keybind was pressed, even after focus moved.
/// `lost` is told when the user's clipboard can't be put back after a paste.
#[cfg(windows)]
pub fn insert_reporting(t: &Target, text: &str, lost: ClipboardLost) -> anyhow::Result<Inserted> {
    insert_with(&mut win::WinDesk::new(lost), t, text)
}

/// d240's desktop tests: `insert` with the paste sent to the text box `edit` as a window message
/// instead of Ctrl+V, so no key is pressed. The target still has to be in front (d303), and it is
/// not brought there. `quiet` is how long clipboard readers are refused before that message.
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub fn insert_by_message(
    t: &Target,
    edit: isize,
    quiet: std::time::Duration,
    text: &str,
) -> anyhow::Result<Inserted> {
    let mut desk = win::WinDesk::new(std::sync::Arc::new(|why| {
        eprintln!("clipboard not put back: {why}")
    }));
    desk.posted = Some((edit, quiet));
    insert_with(&mut desk, t, text)
}

/// `insert_reporting` for the desktop tests, a clipboard not put back printed. The app never
/// calls it: it reports a lost clipboard to the user (vb-hunt-d-M5).
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub fn insert(t: &Target, text: &str) -> anyhow::Result<Inserted> {
    insert_reporting(
        t,
        text,
        std::sync::Arc::new(|why| eprintln!("clipboard not put back: {why}")),
    )
}

/// Puts `text` on the clipboard, excluded from clipboard history, the cloud clipboard and
/// clipboard monitors.
#[cfg(windows)]
pub fn to_clipboard(text: &str) -> anyhow::Result<()> {
    win::to_clipboard(text)
}

/// The one line that says how an insert ended: where the text went and why it went there. It takes no
/// text, so the log can't hold any (op-paste-L1).
pub(crate) fn outcome_line(via: Inserted, why: &str) -> String {
    format!("dictation: insert: {via:?} ({why})")
}

/// One insert, and the one log line that says how it ended (never the text).
pub(crate) fn insert_with(desk: &mut dyn Desk, t: &Target, text: &str) -> anyhow::Result<Inserted> {
    let (via, why) = deliver(desk, t, text)?;
    log::info!("{}", outcome_line(via, why));
    Ok(via)
}

/// Where the text ended up, and why there.
fn deliver(
    desk: &mut dyn Desk,
    t: &Target,
    text: &str,
) -> anyhow::Result<(Inserted, &'static str)> {
    // A closed window (its handle maybe reused by another app) is never brought forward or typed
    // into: the text waits on the clipboard.
    let unreachable = if t.elevated || desk.elevated(t.hwnd) {
        Some("elevated target")
    } else if t.kind == TargetKind::Desktop {
        Some("no text target")
    } else if !desk.same_window(t) {
        Some("target window gone")
    } else {
        None
    };
    if let Some(why) = unreachable {
        desk.to_clipboard(text)?;
        return Ok((Inserted::Clipboard, why));
    }
    let result = if is_terminal(&t.exe) {
        let flat = flatten_newlines(text);
        match desk.type_text(t.hwnd, &flat) {
            // Part was typed before another window took the front; nothing went anywhere else.
            // The full draft, as dictated, goes on the clipboard once, here, with the
            // exclusions; the old clipboard isn't restored (planner #36).
            Err(e) if e.is::<LostFront>() => {
                desk.to_clipboard(text)?;
                return Ok((Inserted::PartlyTyped, "lost the front while typing"));
            }
            other => other.map(|()| (Inserted::Typed, "terminal")),
        }
    } else {
        desk.paste(t.hwnd, text)
            .map(|()| (Inserted::Pasted, "read by the target"))
    };
    match result {
        // Windows refused to bring the saved app back (its foreground lock), or it lost the front
        // part way through typing: never type into whatever has focus instead; leave the whole
        // text on the clipboard for the user.
        Err(e) if e.is::<NotInFront>() => {
            desk.to_clipboard(text)?;
            Ok((Inserted::Clipboard, "not brought to the front"))
        }
        // d240: nothing read the paste, and the paste left the text on the clipboard.
        Err(e) if e.downcast_ref::<NotRead>().is_some_and(|n| n.left) => {
            Ok((Inserted::Clipboard, "nothing read the paste"))
        }
        other => other,
    }
}

/// The saved target couldn't be brought to the front, so nothing was pasted.
#[derive(Debug)]
pub(crate) struct NotInFront;

impl std::fmt::Display for NotInFront {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the target window could not be brought to the front")
    }
}

impl std::error::Error for NotInFront {}

/// A paste's steps around its key: the target brought forward, `quiet` waited, then `keys`.
/// d303: Ctrl+V goes to whatever is in front, so right before it the target must still be the
/// window in front. Taken meanwhile, the target is brought forward once more; still not in front,
/// no key is sent (`NotInFront`).
pub(crate) fn keys_to_target(
    bring: impl Fn() -> anyhow::Result<()>,
    quiet: impl FnOnce(),
    in_front: impl Fn() -> bool,
    keys: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    bring()?;
    quiet();
    if !in_front() {
        bring()?;
        if !in_front() {
            return Err(NotInFront.into());
        }
    }
    keys()
}

/// d240: Ctrl+V was sent but nothing read the dictation within the wait, so nothing is known to
/// have been pasted. `left`: the dictation is on the clipboard for the user to paste; not when
/// something else was copied meanwhile, or another app kept the clipboard open.
#[derive(Debug)]
pub struct NotRead {
    pub left: bool,
}

impl std::fmt::Display for NotRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("nothing read the paste")
    }
}

impl std::error::Error for NotRead {}

/// The terminal lost the front after `typed_chars` characters were typed.
#[derive(Debug)]
pub(crate) struct LostFront {
    pub typed_chars: usize,
}

impl std::fmt::Display for LostFront {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the target lost the front after {} characters",
            self.typed_chars
        )
    }
}

impl std::error::Error for LostFront {}

/// vb-hunt-d-M5: one try at putting the user's clipboard back after a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RestoreTry {
    /// Put back; names the parts Windows refused to take back.
    Back(Vec<String>),
    /// The user copied something since the paste: theirs stays, nothing is put back.
    Kept,
    /// Another app had the clipboard open.
    Held,
    /// Failed for another reason, given.
    Failed(String),
}

/// How long a restore that found the clipboard held waits before it tries again, off the paste's
/// thread, and how many times: about five seconds in all.
pub(crate) const RESTORE_RETRY: std::time::Duration = std::time::Duration::from_millis(250);
pub(crate) const RESTORE_TRIES: usize = 20;

/// vb-hunt-d-M5: what the user is told after the paste's restore: `None` when their clipboard is
/// back whole (or they copied something since), else why it isn't. A held clipboard is tried
/// `again` up to `RESTORE_TRIES` times, `wait`ing `RESTORE_RETRY` before each; `unsaved` names
/// the parts that couldn't be saved before the paste.
pub(crate) fn finish_restore(
    first: RestoreTry,
    again: impl FnMut() -> RestoreTry,
    wait: impl FnMut(std::time::Duration),
    unsaved: &[String],
) -> Option<String> {
    let (mut again, mut wait) = (again, wait);
    let mut now = first;
    let mut tries = 0;
    while now == RestoreTry::Held && tries < RESTORE_TRIES {
        wait(RESTORE_RETRY);
        now = again();
        tries += 1;
    }
    let refused = match now {
        // Their own copy since replaced what they had: nothing of theirs is lost.
        RestoreTry::Kept => return None,
        RestoreTry::Held => {
            return Some(format!(
                "another app kept the clipboard open for {} seconds",
                (RESTORE_RETRY * RESTORE_TRIES as u32).as_secs()
            ))
        }
        RestoreTry::Failed(why) => return Some(why),
        RestoreTry::Back(refused) => refused,
    };
    let lost: Vec<&str> = refused.iter().chain(unsaved).map(String::as_str).collect();
    (!lost.is_empty()).then(|| format!("not put back: {}", lost.join(", ")))
}

/// vb-d-M5-L2: the user's clipboard while its restore still waits for another app to let go.
/// Until it lands the clipboard holds Whisper's last dictation, so the next paste takes this over
/// rather than saving that text as theirs. Only the newest is kept.
pub(crate) struct Waiting<T> {
    /// The last ticket given out, and the clipboard parked under it, with the sequence number the
    /// clipboard had when it was parked.
    slot: std::sync::Mutex<(u64, Option<(u32, T)>)>,
}

impl<T> Waiting<T> {
    pub(crate) const fn new() -> Self {
        Waiting {
            slot: std::sync::Mutex::new((0, None)),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, (u64, Option<(u32, T)>)> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `saved`, still to be put back over the clipboard numbered `seq`; returns its ticket.
    pub(crate) fn park(&self, seq: u32, saved: T) -> u64 {
        let mut slot = self.slot();
        slot.0 += 1;
        slot.1 = Some((seq, saved));
        slot.0
    }

    /// One try at putting back what `ticket` parked, with the slot held, so no paste takes it over
    /// half way. `Kept` once a newer paste has it: it is that paste's to put back. `put` is told to
    /// write only over the clipboard as it was parked (`restore`'s `only_if`): a copy made since is
    /// the user's (vc-dm5-failwrite-thread-L1).
    pub(crate) fn try_with(
        &self,
        ticket: u64,
        put: impl FnOnce(&T, Option<u32>) -> RestoreTry,
    ) -> RestoreTry {
        let mut slot = self.slot();
        let now = match &slot.1 {
            Some((at, saved)) if slot.0 == ticket => put(saved, Some(*at)),
            _ => return RestoreTry::Kept,
        };
        if now != RestoreTry::Held {
            slot.1 = None;
        }
        now
    }

    /// Drops what `ticket` parked, if it is still the one waiting.
    pub(crate) fn give_up(&self, ticket: u64) {
        let mut slot = self.slot();
        if slot.0 == ticket {
            slot.1 = None;
        }
    }

    /// The parked clipboard, if the clipboard (now numbered `seq`) hasn't been written since:
    /// anything copied since is the user's, and is what gets saved.
    fn take_over(&self, seq: u32) -> Option<T> {
        let mut slot = self.slot();
        if slot.1.as_ref().is_some_and(|(at, _)| *at == seq) {
            slot.1.take().map(|(_, saved)| saved)
        } else {
            None
        }
    }
}

/// What a paste puts back afterwards: the clipboard an earlier paste still owes (`true`), else the
/// one on the desktop now, read by `save`.
pub(crate) fn saved_for_paste<T>(
    waiting: &Waiting<T>,
    seq: u32,
    save: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<(T, bool)> {
    match waiting.take_over(seq) {
        Some(saved) => Ok((saved, true)),
        None => save().map(|saved| (saved, false)),
    }
}

/// How a saved clipboard format is copied out and put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// An `HGLOBAL`'s bytes.
    Bytes,
    /// An enhanced metafile (`CF_ENHMETAFILE`), through its bits.
    Emf,
}

/// Formats whose data is not an `HGLOBAL` (GDI objects, owner display, private handles).
pub(crate) fn is_hglobal_format(f: u32) -> bool {
    !matches!(f, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E) && !(0x200..=0x3FF).contains(&f)
}

/// vb-hunt-d-M5: which of the clipboard's `formats` are saved before a paste, and how; and the
/// ones that can't be, to be named to the user.
pub(crate) fn plan(formats: &[u32]) -> (Vec<(u32, Keep)>, Vec<u32>) {
    let has = |f: u32| formats.contains(&f);
    let (mut kept, mut unsaved) = (Vec::new(), Vec::new());
    for &f in formats {
        match f {
            14 => kept.push((f, Keep::Emf)),
            // Windows makes the bitmap and its palette from a DIB put back (CF_DIB, CF_DIBV5),
            2 | 9 if has(8) || has(17) => {}
            // and the metafile picture from the enhanced metafile.
            3 if has(14) => {}
            f if is_hglobal_format(f) => kept.push((f, Keep::Bytes)),
            f => unsaved.push(f),
        }
    }
    (kept, unsaved)
}

/// The user's whole clipboard (every format), saved by a desktop test and put back when it ends,
/// so running the user-present tests never loses an image or anything else they had copied (F5).
#[cfg(all(windows, feature = "desktop-tests"))]
#[doc(hidden)]
pub struct SavedClipboard(Vec<(u32, Vec<u8>)>);

#[cfg(all(windows, feature = "desktop-tests"))]
impl SavedClipboard {
    /// Copies out every format on the clipboard now.
    pub fn save() -> anyhow::Result<SavedClipboard> {
        let (saved, unsaved) = win::save(&win::Owner::new()?)?;
        // vb-d240-keep-L1: a test never writes over what it couldn't put back.
        anyhow::ensure!(
            unsaved.is_empty(),
            "can't be copied: {}",
            unsaved.join(", ")
        );
        Ok(SavedClipboard(saved))
    }

    /// Puts every saved format back.
    pub fn restore(&self) -> anyhow::Result<()> {
        win::restore(&win::Owner::new()?, &self.0, None).map(|_| ())
    }
}

/// Whether the exe is a terminal, where a pasted newline would run a command.
pub(crate) fn is_terminal(exe: &str) -> bool {
    ["windowsterminal.exe", "conhost.exe", "wezterm-gui.exe"].contains(&exe.to_lowercase().as_str())
}

/// Replaces every line break (`\r\n`, `\n`, `\r`, U+0085, U+2028, U+2029) and tab with one space,
/// and drops other control characters (Ctrl+C, Esc and the like would act in a terminal).
pub(crate) fn flatten_newlines(text: &str) -> String {
    text.replace("\r\n", " ")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Whether a top-level window class belongs to an app that reads a paste asynchronously: Chromium
/// and Electron (`Chrome_WidgetWin_*`), Firefox and Thunderbird (`MozillaWindowClass`), UWP and
/// WinUI (`ApplicationFrameWindow`, `Windows.UI.Core.CoreWindow`, `WinUIDesktopWin32WindowClass`),
/// Java (`SunAwtFrame`) and Qt (`Qt...QWindow...`).
pub(crate) fn reads_clipboard_late(class: &str) -> bool {
    class.starts_with("Chrome_WidgetWin_")
        || matches!(
            class,
            "MozillaWindowClass"
                | "ApplicationFrameWindow"
                | "Windows.UI.Core.CoreWindow"
                | "WinUIDesktopWin32WindowClass"
                | "SunAwtFrame"
        )
        || (class.starts_with("Qt") && class.contains("QWindow"))
}

/// How many characters the terminal typing sends between foreground checks.
pub(crate) const TYPE_CHUNK: usize = 32;

/// `text` in pieces of at most `TYPE_CHUNK` characters (never splitting a character).
pub(crate) fn chunks(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(TYPE_CHUNK)
        .map(|c| c.iter().collect())
        .collect()
}

/// The real desktop: the clipboard, `SendInput` and the integrity check. Modelled on Handy's
/// `clipboard.rs` and `paste_tx/windows.rs` (MIT), which need an `AppHandle` and keep their
/// save/restore private, so this is a standalone copy of the same steps.
#[cfg(windows)]
mod win {
    use super::{ClipboardLost, Desk, Keep, NotRead, RestoreTry};
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        DeleteEnhMetaFile, GetEnhMetaFileBits, SetEnhMetaFileBits, HENHMETAFILE,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
        MsgWaitForMultipleObjectsEx, PeekMessageW, RegisterClassW, HWND_MESSAGE, MSG,
        MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_RENDERFORMAT, WNDCLASSW,
    };

    const CF_UNICODETEXT: u32 = 13;
    const CF_ENHMETAFILE: u32 = 14;
    /// d240: how long a paste waits for something to read the text before giving up on it.
    const READ_WAIT: Duration = Duration::from_secs(2);
    /// d240: how long a held clipboard is then waited for, so that the unread text can be left on it
    /// (as long as a restore waits for one, vb-hunt-d-M5), and how often it is tried.
    const KEEP_WAIT: Duration = Duration::from_secs(5);
    const HELD_RETRY: Duration = Duration::from_millis(15);
    /// d240: how long clipboard readers are given nothing before Ctrl+V: a monitor that reads every
    /// change asks then, and mustn't be taken for the target.
    const QUIET: Duration = Duration::from_millis(50);
    /// The least the clipboard keeps the text after Ctrl+V, and after the read, before the user's is
    /// put back: another reader may have asked first, and apps may read twice.
    const PASTE_SETTLE: Duration = Duration::from_millis(150);
    /// Browsers, Electron, UWP/WinUI, Java and Qt apps read the clipboard asynchronously, later
    /// under load, so they keep it longer (M1, F3).
    const PASTE_SETTLE_ASYNC: Duration = Duration::from_millis(600);
    /// How long typed chunks get to arrive before the next foreground check.
    const CHUNK_SETTLE: Duration = Duration::from_millis(10);

    fn paste_settle(hwnd: isize) -> Duration {
        if super::reads_clipboard_late(&crate::input::focus::class_of(hwnd)) {
            PASTE_SETTLE_ASYNC
        } else {
            PASTE_SETTLE
        }
    }

    pub(super) struct WinDesk {
        /// Told why the user's clipboard wasn't put back after a paste (vb-hunt-d-M5).
        lost: ClipboardLost,
        /// d240's desktop tests: the text box sent the paste, and the quiet time before it.
        #[cfg(feature = "desktop-tests")]
        pub(super) posted: Option<(isize, Duration)>,
    }

    impl WinDesk {
        pub(super) fn new(lost: ClipboardLost) -> WinDesk {
            WinDesk {
                lost,
                #[cfg(feature = "desktop-tests")]
                posted: None,
            }
        }

        /// How long readers are refused before the paste keys.
        fn quiet(&self) -> Duration {
            #[cfg(feature = "desktop-tests")]
            if let Some((_, quiet)) = self.posted {
                return quiet;
            }
            QUIET
        }

        /// The target brought forward, ready for the paste keys.
        fn bring(&self, hwnd: isize) -> anyhow::Result<()> {
            #[cfg(feature = "desktop-tests")]
            if self.posted.is_some() {
                return Ok(());
            }
            front(hwnd)
        }

        /// Ctrl+V.
        fn paste_keys(&self) -> anyhow::Result<()> {
            #[cfg(feature = "desktop-tests")]
            if let Some((edit, _)) = self.posted {
                use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_PASTE};
                let edit = HWND(edit as *mut _);
                // SAFETY: a posted message with no pointers, to the test's own window.
                unsafe { PostMessageW(Some(edit), WM_PASTE, WPARAM(0), LPARAM(0))? };
                return Ok(());
            }
            let v = u16::from(b'V');
            send(&[
                key(VK_CONTROL.0, 0, KEYBD_EVENT_FLAGS(0)),
                key(v, 0, KEYBD_EVENT_FLAGS(0)),
                key(v, 0, KEYEVENTF_KEYUP),
                key(VK_CONTROL.0, 0, KEYEVENTF_KEYUP),
            ])
        }
    }

    pub(super) fn to_clipboard(text: &str) -> anyhow::Result<()> {
        put_text_open(&Owner::new()?, text)
    }

    /// A message-only window to own the clipboard while we write it (`SetClipboardData` fails with
    /// no owner). Destroyed on drop.
    pub(super) struct Owner(HWND);

    /// d240: the text a paste has promised to the clipboard (delayed rendering): given out only
    /// when something asks for it, from `armed` on, which `read` records.
    struct Offer {
        text: Vec<u8>,
        armed: bool,
        read: bool,
    }

    thread_local! {
        /// The paste thread's offer: Windows asks the owner window, on the thread that made it.
        static OFFER: RefCell<Option<Offer>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn owner_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // Something reads the offered text: sent while the reader has the clipboard open.
        if msg == WM_RENDERFORMAT && wp.0 as u32 == CF_UNICODETEXT {
            OFFER.with_borrow_mut(|offer| {
                // Not armed: the reader gets nothing, and the format stays promised.
                if let Some(offer) = offer.as_mut().filter(|o| o.armed) {
                    match set(CF_UNICODETEXT, &offer.text) {
                        Ok(()) => offer.read = true,
                        Err(e) => {
                            log::warn!("paste: the text couldn't be given to a reader: {e:#}")
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    const OWNER_CLASS: windows::core::PCWSTR = w!("WhisperClipboardOwner");

    impl Owner {
        pub(super) fn new() -> anyhow::Result<Owner> {
            static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            // SAFETY: this process's module handle.
            let instance = unsafe { GetModuleHandleW(None)? }.into();
            let registered = *REGISTERED.get_or_init(|| {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(owner_proc),
                    hInstance: instance,
                    lpszClassName: OWNER_CLASS,
                    ..Default::default()
                };
                // SAFETY: a fully initialised class with a static name and procedure.
                unsafe { RegisterClassW(&class) != 0 }
            });
            anyhow::ensure!(registered, "the clipboard window class was refused");
            // SAFETY: a message-only window, destroyed in Drop on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    OWNER_CLASS,
                    w!("WhisperClipboard"),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    Some(instance),
                    None,
                )?
            };
            Ok(Owner(hwnd))
        }
    }

    /// Delivers this thread's window messages, a reader's request among them, until `done` says
    /// so (true) or `deadline` passes (false).
    fn pump_until(deadline: Instant, done: impl Fn() -> bool) -> bool {
        loop {
            let mut msg = MSG::default();
            // SAFETY: this thread's own queue; PeekMessageW also delivers sent messages.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            if done() {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            // SAFETY: no handles: waits for a message or the time.
            unsafe {
                MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            // SAFETY: created by `Owner::new` on this thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    /// Another app had the clipboard open through all of `Open`'s tries.
    #[derive(Debug)]
    struct Held;

    impl std::fmt::Display for Held {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("another app is holding the clipboard")
        }
    }

    impl std::error::Error for Held {}

    /// The clipboard, open; closed on drop. Retries while another app holds it.
    struct Open;

    impl Open {
        /// One try.
        fn once(owner: &Owner) -> Option<Open> {
            // SAFETY: closed by Drop.
            if unsafe { OpenClipboard(Some(owner.0)) }.is_ok() {
                Some(Open)
            } else {
                None
            }
        }

        fn new(owner: &Owner) -> anyhow::Result<Open> {
            for _ in 0..20 {
                if let Some(open) = Open::once(owner) {
                    return Ok(open);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(Held.into())
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: we opened it.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    /// A clipboard format as the user's notice names it.
    fn format_name(f: u32) -> String {
        match f {
            1 | 7 | 13 => "text".into(),
            2 | 8 | 17 => "a picture".into(),
            3 | 14 => "a drawing".into(),
            9 => "a palette".into(),
            15 => "copied files".into(),
            0x80..=0x8E => "an app's own display data".into(),
            0x200..=0x2FF => "an app's private data".into(),
            0x300..=0x3FF => "an app's drawing object".into(),
            _ => {
                let mut name = [0u16; 128];
                // SAFETY: a buffer of its own length.
                let n = unsafe { GetClipboardFormatNameW(f, &mut name) };
                match usize::try_from(n) {
                    Ok(n) if n > 0 => String::from_utf16_lossy(&name[..n]),
                    _ => format!("clipboard format {f}"),
                }
            }
        }
    }

    /// Copies `bytes` into a new moveable global block.
    fn global(bytes: &[u8]) -> anyhow::Result<HGLOBAL> {
        // SAFETY: the block is at least `bytes.len()` long and unlocked before return.
        unsafe {
            let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
            let p = GlobalLock(g) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(g));
                anyhow::bail!("could not lock clipboard memory");
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(g);
            Ok(g)
        }
    }

    /// Hands a block to the clipboard, which owns it from then on (freed here if refused).
    fn set(format: u32, bytes: &[u8]) -> anyhow::Result<()> {
        let g = global(bytes)?;
        // SAFETY: the clipboard is open; on success the system owns `g`.
        unsafe {
            if let Err(e) = SetClipboardData(format, Some(HANDLE(g.0))) {
                let _ = GlobalFree(Some(g));
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// What `save` copied out: each kept format with its bytes, and the names of the parts that
    /// couldn't be saved.
    pub(super) type Saved = (Vec<(u32, Vec<u8>)>, Vec<String>);

    /// Every format on the clipboard that `super::plan` keeps, copied out (an enhanced metafile
    /// through its bits), and the names of the parts that couldn't be (vb-hunt-d-M5).
    pub(super) fn save(owner: &Owner) -> anyhow::Result<Saved> {
        let _open = Open::new(owner)?;
        let mut formats = Vec::new();
        let mut f = 0;
        // SAFETY: the clipboard is open.
        unsafe {
            loop {
                f = EnumClipboardFormats(f);
                if f == 0 {
                    break;
                }
                formats.push(f);
            }
        }
        let (plan, unsaved) = super::plan(&formats);
        let mut unsaved: Vec<String> = unsaved.into_iter().map(format_name).collect();
        let mut saved = Vec::new();
        for (f, keep) in plan {
            match copy_out(f, keep) {
                Some(bytes) => saved.push((f, bytes)),
                None => unsaved.push(format_name(f)),
            }
        }
        unsaved.dedup();
        Ok((saved, unsaved))
    }

    /// One format's data, copied out. The clipboard is open.
    fn copy_out(f: u32, keep: Keep) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open; the data stays the clipboard's, a block locked only
        // while it is copied.
        unsafe {
            let h = GetClipboardData(f).ok()?;
            match keep {
                Keep::Emf => {
                    let emf = HENHMETAFILE(h.0);
                    let size = GetEnhMetaFileBits(emf, None);
                    if size == 0 {
                        return None;
                    }
                    let mut bits = vec![0u8; size as usize];
                    (GetEnhMetaFileBits(emf, Some(&mut bits)) == size).then_some(bits)
                }
                Keep::Bytes => {
                    let g = HGLOBAL(h.0);
                    let size = GlobalSize(g);
                    let p = GlobalLock(g) as *const u8;
                    if p.is_null() {
                        return None;
                    }
                    let bytes = std::slice::from_raw_parts(p, size).to_vec();
                    let _ = GlobalUnlock(g);
                    Some(bytes)
                }
            }
        }
    }

    /// Hands an enhanced metafile rebuilt from its bits to the clipboard, which owns it from then
    /// on (deleted here if refused).
    fn set_emf(bits: &[u8]) -> anyhow::Result<()> {
        // SAFETY: the clipboard is open; on success the system owns the metafile.
        unsafe {
            let emf = SetEnhMetaFileBits(bits);
            anyhow::ensure!(!emf.is_invalid(), "Windows couldn't rebuild the drawing");
            if let Err(e) = SetClipboardData(CF_ENHMETAFILE, Some(HANDLE(emf.0))) {
                let _ = DeleteEnhMetaFile(Some(emf));
                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Replaces the clipboard with `text` plus the three formats that keep it out of clipboard
    /// history, the cloud clipboard and clipboard monitors. Fails closed: if any format can't be
    /// written (the text or an exclusion), the clipboard is left empty, never holding the text
    /// without those exclusions.
    fn put_text_open(owner: &Owner, text: &str) -> anyhow::Result<()> {
        put_open(owner, || {
            exclude()?;
            set(CF_UNICODETEXT, &utf16z(text))
        })
    }

    /// d240: the clipboard offering text it doesn't hold yet: the exclusions now, the text when a
    /// reader asks `owner` for it. Fails closed as `put_text_open` does.
    fn offer_open(owner: &Owner) -> anyhow::Result<()> {
        put_open(owner, || {
            exclude()?;
            // SAFETY: the clipboard is open. A promise returns no handle, so the result says
            // nothing; the format's presence does.
            unsafe {
                let _ = SetClipboardData(CF_UNICODETEXT, None);
                IsClipboardFormatAvailable(CF_UNICODETEXT)?;
            }
            Ok(())
        })
    }

    /// Empties the clipboard and lets `fill` write it, emptying it again if that fails.
    fn put_open(owner: &Owner, fill: impl FnOnce() -> anyhow::Result<()>) -> anyhow::Result<()> {
        let _open = Open::new(owner)?;
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard()? };
        let written = fill();
        if written.is_err() {
            // SAFETY: still open (`_open` lives to the end of this function).
            unsafe {
                let _ = EmptyClipboard();
            }
        }
        written
    }

    /// The three exclusions, written before any text. The clipboard is open and empty.
    fn exclude() -> anyhow::Result<()> {
        let zero = 0u32.to_le_bytes();
        for name in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
        ] {
            // SAFETY: a static wide string.
            let f = unsafe { RegisterClipboardFormatW(name) };
            anyhow::ensure!(f != 0, "Windows refused a clipboard exclusion format");
            set(f, &zero)?;
        }
        Ok(())
    }

    /// `text` as `CF_UNICODETEXT` holds it.
    fn utf16z(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// d240: what became of the text a paste offered.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Offered {
        /// Something read it.
        Read,
        /// Nothing did: it is on the clipboard for the user to paste.
        Left,
        /// Nothing did, and something else has been copied since: that stays.
        Replaced,
        /// Nothing did, and it couldn't be written: another app kept the clipboard open.
        Held,
    }

    /// Whether anything has been given the offered text.
    fn has_read() -> bool {
        OFFER.with_borrow(|o| o.as_ref().is_some_and(|o| o.read))
    }

    /// d240: writes the promised text into the clipboard while it is still ours, for a paste nothing
    /// has read. A held clipboard is waited for with messages delivered, since the app holding it
    /// may be asking for this very text (vc-d240-held-M1).
    fn keep_offer(owner: &Owner) -> Offered {
        let deadline = Instant::now() + KEEP_WAIT;
        loop {
            let open = Open::once(owner);
            // Another app opening it leaves the owner as it was; only a copy changes that.
            // SAFETY: no arguments.
            if unsafe { GetClipboardOwner() }.ok() != Some(owner.0) {
                return Offered::Replaced;
            }
            if open.is_some() {
                let written = OFFER.with_borrow(|offer| {
                    offer
                        .as_ref()
                        .is_some_and(|o| set(CF_UNICODETEXT, &o.text).is_ok())
                });
                return if written {
                    Offered::Left
                } else {
                    Offered::Held
                };
            }
            if Instant::now() >= deadline {
                return Offered::Held;
            }
            if pump_until(Instant::now() + HELD_RETRY, has_read) {
                return Offered::Read;
            }
        }
    }

    /// The user's clipboard put back after a paste that couldn't write to it. The window goes first
    /// and takes its unmet promise with it: dropped later, that change would pass for the user's own
    /// copy to a restore still waiting, and theirs would be lost (vc-d240-held-M1).
    fn put_back_after_held(
        owner: Owner,
        saved: Vec<(u32, Vec<u8>)>,
        unsaved: Vec<String>,
        lost: &ClipboardLost,
    ) {
        drop(owner);
        // SAFETY: no arguments.
        let seq = unsafe { GetClipboardSequenceNumber() };
        match Owner::new() {
            Ok(owner) => put_back(&owner, saved, unsaved, Some(seq), lost),
            Err(e) => lost(format!("{e:#}")),
        }
    }

    /// Puts the user's clipboard back over the paste's own, never over something copied since.
    fn put_back_over_ours(
        owner: &Owner,
        saved: Vec<(u32, Vec<u8>)>,
        unsaved: Vec<String>,
        lost: &ClipboardLost,
    ) {
        // The number is read before the owner is checked: a copy made between the two shows in one
        // of them.
        // SAFETY: no arguments.
        let seq = unsafe { GetClipboardSequenceNumber() };
        // SAFETY: no arguments.
        if unsafe { GetClipboardOwner() }.ok() == Some(owner.0) {
            put_back(owner, saved, unsaved, Some(seq), lost);
        }
    }

    /// Puts the user's clipboard back. With `only_if`, only when the clipboard's sequence number
    /// still equals it, checked while the clipboard is open so no copy can land in between (a copy
    /// the user made since is kept). `None` when that copy was kept, else the names of the parts
    /// Windows refused to take back.
    pub(super) fn restore(
        owner: &Owner,
        saved: &[(u32, Vec<u8>)],
        only_if: Option<u32>,
    ) -> anyhow::Result<Option<Vec<String>>> {
        let _open = Open::new(owner)?;
        // SAFETY: no arguments; the clipboard is open, so no other app can change it now.
        if only_if.is_some_and(|seq| unsafe { GetClipboardSequenceNumber() } != seq) {
            return Ok(None);
        }
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard()? };
        let mut refused = Vec::new();
        for (f, bytes) in saved {
            let put = if *f == CF_ENHMETAFILE {
                set_emf(bytes)
            } else {
                set(*f, bytes)
            };
            if let Err(e) = put {
                log::warn!("clipboard restore: format {f} not put back: {e:#}");
                refused.push(format_name(*f));
            }
        }
        refused.dedup();
        Ok(Some(refused))
    }

    /// The clipboard a restore thread still owes the user (vb-d-M5-L2).
    static WAITING: super::Waiting<Saved> = super::Waiting::new();

    /// One try at `restore`, as `super::finish_restore` reads it.
    fn restore_try(owner: &Owner, saved: &[(u32, Vec<u8>)], only_if: Option<u32>) -> RestoreTry {
        match restore(owner, saved, only_if) {
            Ok(None) => RestoreTry::Kept,
            Ok(Some(refused)) => RestoreTry::Back(refused),
            Err(e) if e.is::<Held>() => RestoreTry::Held,
            Err(e) => RestoreTry::Failed(format!("{e:#}")),
        }
    }

    /// vb-hunt-d-M5: puts the user's clipboard back, tried once here; a clipboard another app
    /// still holds is waited out for seconds on a thread of its own, so the paste never waits.
    /// A restore that never lands, or leaves parts out, is told to `lost`, never only logged.
    fn put_back(
        owner: &Owner,
        saved: Vec<(u32, Vec<u8>)>,
        unsaved: Vec<String>,
        only_if: Option<u32>,
        lost: &ClipboardLost,
    ) {
        let first = restore_try(owner, &saved, only_if);
        if first != RestoreTry::Held {
            // Only a held clipboard is tried again: `again` is never called here.
            if let Some(why) = super::finish_restore(first, || RestoreTry::Held, |_| {}, &unsaved) {
                lost(why);
            }
            return;
        }
        // SAFETY: no arguments.
        let at = only_if.unwrap_or_else(|| unsafe { GetClipboardSequenceNumber() });
        let ticket = WAITING.park(at, (saved, unsaved.clone()));
        let later = lost.clone();
        let spawned = std::thread::Builder::new()
            .name("clipboard-restore".into())
            .spawn(move || {
                // Its own owner window: a window belongs to the thread that made it.
                let mut owner = None;
                let why = super::finish_restore(
                    RestoreTry::Held,
                    || {
                        if owner.is_none() {
                            match Owner::new() {
                                Ok(o) => owner = Some(o),
                                Err(e) => return RestoreTry::Failed(format!("{e:#}")),
                            }
                        }
                        match owner.as_ref() {
                            Some(o) => WAITING.try_with(ticket, |(saved, _), only_if| {
                                restore_try(o, saved, only_if)
                            }),
                            None => RestoreTry::Failed("no clipboard owner window".into()),
                        }
                    },
                    std::thread::sleep,
                    &unsaved,
                );
                WAITING.give_up(ticket);
                if let Some(why) = why {
                    later(why);
                }
            });
        if let Err(e) = spawned {
            WAITING.give_up(ticket);
            lost(format!(
                "another app was holding the clipboard, and Tellwright couldn't wait for it: {e}"
            ));
        }
    }

    fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send(inputs: &[INPUT]) -> anyhow::Result<()> {
        // d313: the desktop run is told of the keys this code sends.
        #[cfg(feature = "desktop-tests")]
        let before = crate::input::focus::input_tick();
        // SAFETY: a slice of fully initialised INPUTs.
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        #[cfg(feature = "desktop-tests")]
        crate::input::focus::report_own_input(before);
        anyhow::ensure!(
            sent as usize == inputs.len(),
            "Windows blocked the key presses ({sent} of {} sent)",
            inputs.len()
        );
        Ok(())
    }

    fn front(hwnd: isize) -> anyhow::Result<()> {
        if !crate::input::focus::bring_to_front(hwnd) {
            return Err(super::NotInFront.into());
        }
        Ok(())
    }

    impl Desk for WinDesk {
        fn elevated(&self, hwnd: isize) -> bool {
            crate::input::foreground::process_of(hwnd).1
        }

        fn same_window(&self, t: &super::Target) -> bool {
            crate::input::focus::same_window(t)
        }

        fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
            to_clipboard(text)
        }

        fn paste(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()> {
            let owner = Owner::new()?;
            // SAFETY: no arguments.
            let now = unsafe { GetClipboardSequenceNumber() };
            let ((saved, unsaved), owed) = super::saved_for_paste(&WAITING, now, || save(&owner))?;
            // SAFETY: no arguments.
            let before = unsafe { GetClipboardSequenceNumber() };
            if let Err(e) = offer_open(&owner) {
                // The write failed part way (and emptied the clipboard): put the user's back,
                // unless the write never got as far as changing it. One taken over from an
                // earlier paste is still owed either way (vb-d-M5-L2).
                // SAFETY: no arguments.
                let changed = unsafe { GetClipboardSequenceNumber() } != before;
                if changed || owed {
                    let only_if = (!changed).then_some(before);
                    put_back(&owner, saved, unsaved, only_if, &self.lost);
                }
                return Err(e);
            }
            OFFER.set(Some(Offer {
                text: utf16z(text),
                armed: false,
                read: false,
            }));
            let keys = super::keys_to_target(
                || self.bring(hwnd),
                || {
                    pump_until(Instant::now() + self.quiet(), || false);
                },
                // SAFETY: no arguments.
                || unsafe { GetForegroundWindow() }.0 as isize == hwnd,
                || {
                    OFFER.with_borrow_mut(|offer| {
                        if let Some(offer) = offer {
                            offer.armed = true;
                        }
                    });
                    self.paste_keys()
                },
            );
            let sent = Instant::now();
            let offered = if keys.is_ok() && pump_until(sent + READ_WAIT, has_read) {
                Offered::Read
            } else {
                keep_offer(&owner)
            };
            if keys.is_ok() && offered == Offered::Read {
                let until = (sent + paste_settle(hwnd)).max(Instant::now() + PASTE_SETTLE);
                pump_until(until, || false);
            }
            // d240: the user's clipboard goes back only after something has had the text, or when
            // the paste never went. A paste nothing read leaves the text for the user, and their
            // older copy is not put back over it; if it can't be left there, theirs goes back.
            let had_or_never_sent = offered == Offered::Read || keys.is_err();
            match offered {
                Offered::Held => put_back_after_held(owner, saved, unsaved, &self.lost),
                _ if had_or_never_sent => put_back_over_ours(&owner, saved, unsaved, &self.lost),
                _ => {}
            }
            OFFER.set(None);
            keys?;
            match offered {
                Offered::Read => Ok(()),
                Offered::Left => Err(NotRead { left: true }.into()),
                Offered::Replaced | Offered::Held => Err(NotRead { left: false }.into()),
            }
        }

        fn type_text(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()> {
            front(hwnd)?;
            let mut typed = 0;
            for chunk in super::chunks(text) {
                // A window that took the front part way never gets the rest.
                // SAFETY: no arguments.
                if unsafe { GetForegroundWindow() }.0 as isize != hwnd {
                    return Err(if typed == 0 {
                        super::NotInFront.into()
                    } else {
                        super::LostFront { typed_chars: typed }.into()
                    });
                }
                typed += chunk.chars().count();
                let inputs: Vec<INPUT> = chunk
                    .encode_utf16()
                    .flat_map(|u| {
                        [
                            key(0, u, KEYEVENTF_UNICODE),
                            key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                        ]
                    })
                    .collect();
                send(&inputs)?;
                std::thread::sleep(CHUNK_SETTLE);
            }
            // Typed input is delivered asynchronously; give the target time to take it in, as
            // a paste does, before anything else touches the input queue.
            std::thread::sleep(PASTE_SETTLE);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// d303: another window takes the front in the quiet time before Ctrl+V and keeps it: no key
    /// is sent, and the dictation is left on the clipboard with its notice (`Clipboard`).
    #[test]
    fn d303_a_front_taken_in_the_quiet_time_gets_no_paste() {
        for thief in [Thief::Stays, Thief::TakesItAgain] {
            let mut desk = FakeDesk {
                thief: Some(thief),
                ..FakeDesk::default()
            };
            let got = insert_with(&mut desk, &target("notepad.exe", TargetKind::TextBox), "hi");
            assert_eq!(
                desk.calls,
                ["clipboard hi"],
                "d303: a key went to the thief"
            );
            assert_eq!(got.unwrap(), Inserted::Clipboard);
            assert_eq!(desk.brought.get(), 2, "d303: brought forward once more");
        }
    }

    /// d303: a front that can be taken back once gets the paste.
    #[test]
    fn d303_a_front_taken_once_is_taken_back_and_pasted() {
        let mut desk = FakeDesk {
            thief: Some(Thief::LetsGo),
            ..FakeDesk::default()
        };
        let got = insert_with(&mut desk, &target("notepad.exe", TargetKind::TextBox), "hi");
        assert_eq!(
            desk.calls,
            ["paste 42 hi"],
            "d303: not pasted into the target"
        );
        assert_eq!(got.unwrap(), Inserted::Pasted);
        assert_eq!(desk.brought.get(), 2, "d303: brought forward once more");
    }

    /// d303: with the front never taken, the target is brought forward once, as before.
    #[test]
    fn d303_an_undisturbed_paste_brings_its_target_forward_once() {
        let mut desk = FakeDesk::default();
        insert_with(&mut desk, &target("notepad.exe", TargetKind::TextBox), "hi").unwrap();
        assert_eq!(desk.calls, ["paste 42 hi"]);
        assert_eq!(
            desk.brought.get(),
            1,
            "d303: no extra step on the normal path"
        );
    }

    /// op-paste-L1: the line that says how an insert ended names where the text went and why it went
    /// there, and takes no text to name: a missed paste can be told from the log.
    #[test]
    fn the_outcome_line_names_where_and_why_and_takes_no_text() {
        assert_eq!(
            outcome_line(Inserted::Clipboard, "elevated target"),
            "dictation: insert: Clipboard (elevated target)"
        );
        assert_eq!(
            outcome_line(Inserted::PartlyTyped, "lost the front while typing"),
            "dictation: insert: PartlyTyped (lost the front while typing)"
        );
    }

    /// Records each call; `elevated` is the fake integrity check.
    #[derive(Default)]
    struct FakeDesk {
        elevated: bool,
        /// Windows refuses to bring the target forward.
        refuse_front: bool,
        /// The saved window was closed (or its handle now belongs to another app).
        gone: bool,
        /// The terminal lost the front after the first chunk.
        lose_front_typing: bool,
        /// Nothing read the paste (d240); the value is whether the text stayed on the clipboard.
        unread: Option<bool>,
        /// Another window takes the front during the quiet time (d303).
        thief: Option<Thief>,
        /// How often the paste brought its target forward.
        brought: std::cell::Cell<usize>,
        calls: Vec<String>,
    }

    /// The window that takes the front from the target.
    const THIEF: isize = 666;

    #[derive(Clone, Copy, PartialEq)]
    enum Thief {
        /// Gives the front up when the target is brought forward again.
        LetsGo,
        /// Keeps it: Windows refuses to bring the target back over it.
        Stays,
        /// Keeps it, though Windows reports the target brought forward.
        TakesItAgain,
    }

    impl Desk for FakeDesk {
        fn elevated(&self, _hwnd: isize) -> bool {
            self.elevated
        }
        fn same_window(&self, _t: &Target) -> bool {
            !self.gone
        }
        fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
            self.calls.push(format!("clipboard {text}"));
            Ok(())
        }
        fn paste(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()> {
            if self.refuse_front {
                return Err(NotInFront.into());
            }
            // d303: the product's own steps, so a key sent to the wrong window shows as one.
            let (front, sent_to) = (std::cell::Cell::new(0), std::cell::Cell::new(None));
            keys_to_target(
                || {
                    self.brought.set(self.brought.get() + 1);
                    match self.thief {
                        Some(Thief::Stays) if self.brought.get() > 1 => {
                            return Err(NotInFront.into())
                        }
                        Some(Thief::TakesItAgain) if self.brought.get() > 1 => {}
                        _ => front.set(hwnd),
                    }
                    Ok(())
                },
                || {
                    if self.thief.is_some() {
                        front.set(THIEF);
                    }
                },
                || front.get() == hwnd,
                || {
                    sent_to.set(Some(front.get()));
                    Ok(())
                },
            )?;
            if let Some(to) = sent_to.get() {
                self.calls.push(format!("paste {to} {text}"));
            }
            match self.unread {
                Some(left) => Err(NotRead { left }.into()),
                None => Ok(()),
            }
        }
        fn type_text(&mut self, hwnd: isize, text: &str) -> anyhow::Result<()> {
            if self.lose_front_typing {
                let first = chunks(text).into_iter().next().unwrap_or_default();
                self.calls.push(format!("type {hwnd} {first}"));
                return Err(LostFront {
                    typed_chars: first.chars().count(),
                }
                .into());
            }
            self.calls.push(format!("type {hwnd} {text}"));
            Ok(())
        }
    }

    fn target(exe: &str, kind: TargetKind) -> Target {
        Target {
            hwnd: 42,
            exe: exe.into(),
            title: "t".into(),
            caret: None,
            element: None,
            elevated: false,
            kind,
            pid: 1,
            thread: 2,
        }
    }

    #[test]
    fn elevated_target_uses_clipboard() {
        // Elevated when captured.
        let mut desk = FakeDesk::default();
        let t = Target {
            elevated: true,
            ..target("taskmgr.exe", TargetKind::TextBox)
        };
        assert_eq!(
            insert_with(&mut desk, &t, "hi").unwrap(),
            Inserted::Clipboard
        );
        assert_eq!(desk.calls, ["clipboard hi"]);

        // Or found elevated by the integrity check at insert time.
        let mut desk = FakeDesk {
            elevated: true,
            ..Default::default()
        };
        let t = target("regedit.exe", TargetKind::TextBox);
        assert_eq!(
            insert_with(&mut desk, &t, "hi").unwrap(),
            Inserted::Clipboard
        );
        assert_eq!(desk.calls, ["clipboard hi"]);
    }

    #[test]
    fn text_box_is_pasted() {
        let mut desk = FakeDesk::default();
        let t = target("notepad.exe", TargetKind::TextBox);
        assert_eq!(
            insert_with(&mut desk, &t, "a\nb").unwrap(),
            Inserted::Pasted
        );
        assert_eq!(desk.calls, ["paste 42 a\nb"]);
    }

    /// d240: a paste nothing read is never reported as pasted. The dictation is already on the
    /// clipboard, so the user is told it is ready to paste.
    #[test]
    fn d240_a_paste_nothing_read_is_reported_as_on_the_clipboard() {
        let mut desk = FakeDesk {
            unread: Some(true),
            ..Default::default()
        };
        let t = target("notepad.exe", TargetKind::TextBox);
        assert_eq!(
            insert_with(&mut desk, &t, "hi").ok(),
            Some(Inserted::Clipboard),
            "a paste nothing read"
        );
        assert_eq!(desk.calls, ["paste 42 hi"], "written once, not again");
    }

    /// d240: something else was copied while nothing read the paste: that copy is the user's and
    /// stays, and the caller is told the paste didn't happen.
    #[test]
    fn d240_a_copy_made_during_an_unread_paste_is_left_alone() {
        let mut desk = FakeDesk {
            unread: Some(false),
            ..Default::default()
        };
        let t = target("notepad.exe", TargetKind::TextBox);
        let e = insert_with(&mut desk, &t, "hi").expect_err("not pasted, not on the clipboard");
        assert!(e.is::<NotRead>(), "{e:#}");
        assert_eq!(desk.calls, ["paste 42 hi"]);
    }

    /// If Windows won't bring the saved app back, the text goes to the clipboard, never into
    /// whatever has focus.
    #[test]
    fn refused_front_falls_back_to_clipboard() {
        let mut desk = FakeDesk {
            refuse_front: true,
            ..Default::default()
        };
        let t = target("notepad.exe", TargetKind::TextBox);
        assert_eq!(
            insert_with(&mut desk, &t, "hi").unwrap(),
            Inserted::Clipboard
        );
        assert_eq!(desk.calls, ["clipboard hi"]);
    }

    #[test]
    fn desktop_target_uses_clipboard() {
        let mut desk = FakeDesk::default();
        let t = target("explorer.exe", TargetKind::Desktop);
        assert_eq!(
            insert_with(&mut desk, &t, "x").unwrap(),
            Inserted::Clipboard
        );
        assert_eq!(desk.calls, ["clipboard x"]);
    }

    #[test]
    fn terminal_is_typed_flat() {
        let mut desk = FakeDesk::default();
        let t = target("WindowsTerminal.exe", TargetKind::Unknown);
        assert_eq!(
            insert_with(&mut desk, &t, "a\nb\r\nc").unwrap(),
            Inserted::Typed
        );
        assert_eq!(desk.calls, ["type 42 a b c"]);
    }

    #[test]
    fn terminals_are_known() {
        for exe in ["WindowsTerminal.exe", "conhost.exe", "WEZTERM-GUI.EXE"] {
            assert!(is_terminal(exe), "{exe}");
        }
        for exe in ["notepad.exe", "chrome.exe", ""] {
            assert!(!is_terminal(exe), "{exe}");
        }
        assert_eq!(flatten_newlines("a\r\nb\nc\rd"), "a b c d");
        assert_eq!(flatten_newlines("plain"), "plain");
        // Tabs and Unicode line breaks become spaces; Ctrl+C and Esc never reach a terminal.
        assert_eq!(
            flatten_newlines("a\tb\u{85}c\u{2028}d\u{2029}e"),
            "a b c d e"
        );
        assert_eq!(flatten_newlines("x\u{3}y\u{1b}z\u{7f}"), "xyz");
    }

    /// H1, F2, planner #36: the terminal lost the front part way through typing: nothing more is
    /// typed anywhere, the full draft as dictated (line breaks kept) goes on the clipboard, and
    /// the result says only part was typed.
    #[test]
    fn partly_typed_leaves_full_draft_on_clipboard() {
        let mut desk = FakeDesk {
            lose_front_typing: true,
            ..Default::default()
        };
        let long = format!("first line\n{}", "word ".repeat(20));
        let t = target("WindowsTerminal.exe", TargetKind::Unknown);
        assert_eq!(
            insert_with(&mut desk, &t, &long).unwrap(),
            Inserted::PartlyTyped
        );
        let first: String = flatten_newlines(&long).chars().take(TYPE_CHUNK).collect();
        assert_eq!(
            desk.calls,
            [format!("type 42 {first}"), format!("clipboard {long}")]
        );
    }

    /// F3: the apps that read a paste late get the longer wait before the clipboard is restored.
    #[test]
    fn late_clipboard_readers_are_known() {
        for class in [
            "Chrome_WidgetWin_1",
            "Chrome_WidgetWin_0",
            "MozillaWindowClass",
            "ApplicationFrameWindow",
            "Windows.UI.Core.CoreWindow",
            "WinUIDesktopWin32WindowClass",
            "SunAwtFrame",
            "Qt5152QWindowIcon",
            "Qt673QWindowIcon",
        ] {
            assert!(reads_clipboard_late(class), "{class}");
        }
        for class in [
            "Notepad",
            "ConsoleWindowClass",
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "",
        ] {
            assert!(!reads_clipboard_late(class), "{class}");
        }
    }

    /// Windows refusing the front before any typing also goes to the clipboard.
    #[test]
    fn terminal_refused_front_falls_back_to_clipboard() {
        struct Refuses(Vec<String>);
        impl Desk for Refuses {
            fn elevated(&self, _: isize) -> bool {
                false
            }
            fn same_window(&self, _: &Target) -> bool {
                true
            }
            fn to_clipboard(&mut self, text: &str) -> anyhow::Result<()> {
                self.0.push(format!("clipboard {text}"));
                Ok(())
            }
            fn paste(&mut self, _: isize, _: &str) -> anyhow::Result<()> {
                unreachable!("a terminal is typed into")
            }
            fn type_text(&mut self, _: isize, _: &str) -> anyhow::Result<()> {
                Err(NotInFront.into())
            }
        }
        let mut desk = Refuses(Vec::new());
        let t = target("conhost.exe", TargetKind::Unknown);
        assert_eq!(
            insert_with(&mut desk, &t, "ls").unwrap(),
            Inserted::Clipboard
        );
        assert_eq!(desk.0, ["clipboard ls"]);
    }

    /// M3: a saved window that was closed (its handle maybe reused) is never pasted or typed into.
    #[test]
    fn closed_window_uses_clipboard() {
        for exe in ["notepad.exe", "WindowsTerminal.exe"] {
            let mut desk = FakeDesk {
                gone: true,
                ..Default::default()
            };
            let t = target(exe, TargetKind::TextBox);
            assert_eq!(
                insert_with(&mut desk, &t, "hi").unwrap(),
                Inserted::Clipboard
            );
            assert_eq!(desk.calls, ["clipboard hi"], "{exe}");
        }
    }

    /// vb-hunt-d-M5: an app that keeps the clipboard open past the paste's own tries is waited out
    /// for seconds, and if it never lets go the user is told their clipboard was lost, never a
    /// silent Pasted.
    #[test]
    fn a_clipboard_held_past_the_retries_tells_the_user_it_was_lost() {
        let mut tries = 0;
        let mut waited = std::time::Duration::ZERO;
        let why = finish_restore(
            RestoreTry::Held,
            || {
                tries += 1;
                RestoreTry::Held
            },
            |d| waited += d,
            &[],
        );
        let why = why.expect("the user is told");
        assert!(why.contains("another app"), "{why}");
        assert_eq!(tries, RESTORE_TRIES);
        assert!(
            waited >= std::time::Duration::from_secs(4),
            "seconds, not the paste's 300 ms: {waited:?}"
        );
    }

    /// vb-d-M5-L2: a second dictation while the first one's restore still waits finds Whisper's own
    /// text on the clipboard. It takes over what the user had instead of saving that text, and the
    /// waiting restore stands down.
    #[test]
    fn a_second_paste_takes_over_the_clipboard_still_waiting_to_go_back() {
        let waiting = Waiting::new();
        let ticket = waiting.park(7, "the user's");
        let (saved, taken) = saved_for_paste(&waiting, 7, || Ok("dictation one")).unwrap();
        assert_eq!((saved, taken), ("the user's", true));
        let mut tried = false;
        let old = waiting.try_with(ticket, |_, _| {
            tried = true;
            RestoreTry::Back(Vec::new())
        });
        assert_eq!(
            old,
            RestoreTry::Kept,
            "no notice: nothing of theirs is lost"
        );
        assert!(
            !tried,
            "the first restore writes nothing over the second paste"
        );
    }

    /// vb-d-M5-L2: what the user copied since the first dictation is theirs: it is saved, not the
    /// clipboard still waiting.
    #[test]
    fn a_copy_made_while_a_restore_waits_is_what_the_next_paste_saves() {
        let waiting = Waiting::new();
        waiting.park(7, "the older one");
        let (saved, taken) = saved_for_paste(&waiting, 9, || Ok("copied since")).unwrap();
        assert_eq!((saved, taken), ("copied since", false));
    }

    /// vb-d-M5-L2: a restore that has landed leaves nothing to take over, and one that was
    /// replaced never clears the newer one.
    #[test]
    fn only_the_newest_waiting_restore_can_be_taken_over() {
        let waiting = Waiting::new();
        let first = waiting.park(7, "first");
        assert_eq!(
            waiting.try_with(first, |_, _| RestoreTry::Held),
            RestoreTry::Held
        );
        let second = waiting.park(8, "second");
        waiting.give_up(first);
        assert_eq!(
            waiting.try_with(second, |_, _| RestoreTry::Held),
            RestoreTry::Held
        );
        let (saved, taken) = saved_for_paste(&waiting, 8, || Ok("now")).unwrap();
        assert_eq!((saved, taken), ("second", true));

        let third = waiting.park(9, "third");
        let landed = waiting.try_with(third, |_, _| RestoreTry::Back(Vec::new()));
        assert_eq!(landed, RestoreTry::Back(Vec::new()));
        let (saved, taken) = saved_for_paste(&waiting, 9, || Ok("now")).unwrap();
        assert_eq!((saved, taken), ("now", false));
    }

    /// vc-dm5-failwrite-thread-L1: a retry only ever writes over the clipboard it was parked for,
    /// after a failed write too, so a copy made during the wait stays.
    #[test]
    fn a_waiting_restore_is_told_to_keep_a_copy_made_since_it_was_parked() {
        let waiting = Waiting::new();
        let ticket = waiting.park(7, "the user's");
        let mut told = None;
        waiting.try_with(ticket, |_, only_if| {
            told = only_if;
            RestoreTry::Held
        });
        assert_eq!(told, Some(7));
    }

    /// vb-hunt-d-M5: a clipboard freed while the restore waits is put back, with no notice.
    #[test]
    fn a_clipboard_freed_while_retrying_is_put_back_silently() {
        let mut tries = 0;
        let why = finish_restore(
            RestoreTry::Held,
            || {
                tries += 1;
                if tries < 4 {
                    RestoreTry::Held
                } else {
                    RestoreTry::Back(Vec::new())
                }
            },
            |_| {},
            &[],
        );
        assert_eq!(why, None);
        assert_eq!(tries, 4);
    }

    /// A copy the user made since the paste is theirs: kept, no notice, nothing retried.
    #[test]
    fn a_user_copy_since_the_paste_is_kept_without_a_notice() {
        let unsaved = ["an app's drawing object".to_string()];
        let why = finish_restore(
            RestoreTry::Kept,
            || panic!("a kept clipboard is never retried"),
            |_| panic!("nor waited for"),
            &unsaved,
        );
        assert_eq!(why, None);
    }

    /// vb-hunt-d-M5: the parts of the user's clipboard that weren't put back, or couldn't be saved
    /// before the paste, are named; any other failure says why.
    #[test]
    fn parts_not_put_back_or_not_saved_are_named() {
        let unsaved = ["an app's private data".to_string()];
        let why = finish_restore(
            RestoreTry::Back(vec!["HTML Format".to_string()]),
            || panic!("put back: not retried"),
            |_| {},
            &unsaved,
        )
        .expect("the user is told");
        assert!(why.contains("HTML Format"), "{why}");
        assert!(why.contains("an app's private data"), "{why}");
        let why = finish_restore(
            RestoreTry::Failed("Windows refused to empty the clipboard".to_string()),
            || panic!("failed: not retried"),
            |_| {},
            &[],
        )
        .expect("the user is told");
        assert!(
            why.contains("Windows refused to empty the clipboard"),
            "{why}"
        );
        assert_eq!(
            finish_restore(RestoreTry::Back(Vec::new()), || panic!(), |_| {}, &[]),
            None
        );
    }

    /// vb-hunt-d-M5: a picture copied as an enhanced metafile only (Office, Visio) is saved and
    /// put back; its synthesized metafile picture comes back with it.
    #[test]
    fn an_emf_only_clipboard_is_saved() {
        let (kept, unsaved) = plan(&[14, 3]);
        assert_eq!(kept, vec![(14, Keep::Emf)]);
        assert_eq!(unsaved, Vec::<u32>::new());
    }

    /// A bitmap comes back through its DIB (Windows makes the bitmap and palette from it); a handle
    /// format with nothing to make it from is named, never dropped silently.
    #[test]
    fn a_bitmap_is_kept_through_its_dib_and_a_lone_handle_format_is_named() {
        let (kept, unsaved) = plan(&[2, 8, 17, 9]);
        assert_eq!(kept, vec![(8, Keep::Bytes), (17, Keep::Bytes)]);
        assert_eq!(unsaved, Vec::<u32>::new());
        let (kept, unsaved) = plan(&[13, 0x300, 0x80, 3]);
        assert_eq!(kept, vec![(13, Keep::Bytes)]);
        assert_eq!(unsaved, vec![0x300, 0x80, 3]);
    }

    #[test]
    fn chunks_keep_whole_characters() {
        let text = "é".repeat(TYPE_CHUNK + 5) + "😀";
        let parts = chunks(&text);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].chars().count(), TYPE_CHUNK);
        assert_eq!(parts.concat(), text);
        assert!(chunks("").is_empty());
    }
}
