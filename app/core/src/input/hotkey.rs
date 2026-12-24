//! The global hotkey registry (t6 "Rules every plan shares"), built by t6 Task 1 (D1-INPUT) on
//! `RegisterHotKey`, on its own thread with a message loop. Each feature's task registers only its
//! own id. Handy's old `crate::shortcut` registrations are switched off (Task 1 Step 0).

use crate::ipc::settings::{Keybind, DEFAULT_KEYBINDS};
use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::fmt;

/// The app's global keybinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyId {
    Dictation,
    Agent,
    Meeting,
    Flag,
}

/// A key combination: modifiers plus one Windows virtual-key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u16,
}

impl HotkeyId {
    /// The default keybind, from `DEFAULT_KEYBINDS` (settings), the one place the defaults live.
    /// The user changes it with `set_keybinds`.
    pub fn default_binding(self) -> &'static str {
        DEFAULT_KEYBINDS
            .iter()
            .find(|(action, _)| *action == self.action())
            .map(|(_, binding)| *binding)
            .expect("DEFAULT_KEYBINDS has every keybind action")
    }

    /// The default keybind as a combo (`defaults_come_from_settings_and_parse` checks each parses).
    pub fn default_combo(self) -> Combo {
        Combo::parse(self.default_binding()).expect("DEFAULT_KEYBINDS holds valid combos")
    }

    /// The `Keybind::action` name settings use for this id.
    pub fn action(self) -> &'static str {
        match self {
            HotkeyId::Dictation => "dictation",
            HotkeyId::Agent => "agent",
            HotkeyId::Meeting => "meeting",
            HotkeyId::Flag => "flag",
        }
    }

    /// The id for a `Keybind::action` name.
    pub fn from_action(action: &str) -> anyhow::Result<HotkeyId> {
        ALL_IDS
            .into_iter()
            .find(|id| id.action() == action)
            .ok_or_else(|| anyhow::anyhow!("unknown keybind action {action:?}"))
    }

    /// The number `RegisterHotKey` knows this id by.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn os_id(self) -> i32 {
        self as i32 + 1
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn from_os_id(n: usize) -> Option<HotkeyId> {
        ALL_IDS.into_iter().find(|id| id.os_id() as usize == n)
    }
}

const ALL_IDS: [HotkeyId; 4] = [
    HotkeyId::Dictation,
    HotkeyId::Agent,
    HotkeyId::Meeting,
    HotkeyId::Flag,
];

/// Key names a combo string may end in, besides letters, digits, num0-num9 and f1-f24. The
/// Keybinds page writes the same names (combo.ts; `hotkey_keys.json` pins both).
const NAMED_KEYS: [(&str, u16); 15] = [
    ("space", 0x20),
    ("tab", 0x09),
    ("enter", 0x0D),
    ("esc", 0x1B),
    ("backspace", 0x08),
    ("delete", 0x2E),
    ("insert", 0x2D),
    ("home", 0x24),
    ("end", 0x23),
    ("pageup", 0x21),
    ("pagedown", 0x22),
    ("up", 0x26),
    ("down", 0x28),
    ("left", 0x25),
    ("right", 0x27),
];

fn key_vk(name: &str) -> Option<u16> {
    let b = name.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(u16::from(b[0].to_ascii_uppercase()));
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then_some(0x70 + n - 1);
    }
    // The numpad's digits are their own keys (VK_NUMPAD0-9), not the top row's (VB batch 5).
    if let Some(n) = name.strip_prefix("num").and_then(|n| n.parse::<u16>().ok()) {
        return (name.len() == 4 && n <= 9).then_some(0x60 + n);
    }
    if name == "escape" {
        return Some(0x1B);
    }
    NAMED_KEYS
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, vk)| *vk)
}

fn key_name(vk: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_ascii_lowercase().to_string(),
        0x60..=0x69 => format!("num{}", vk - 0x60),
        0x70..=0x87 => format!("f{}", vk - 0x70 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, v)| *v == vk)
            .map_or_else(|| format!("vk{vk}"), |(k, _)| k.to_string()),
    }
}

impl Combo {
    /// Parses a settings string such as `ctrl+alt+space` or `ctrl+shift+f13`: modifiers (`ctrl` or
    /// `control`, `alt`, `shift`, `win`) then one key, joined by `+`, any case. A combo needs a
    /// modifier other than shift unless its key is f13-f23, so a plain key can't be taken from every
    /// app; f24 is reserved for Whisper's own key presses.
    pub fn parse(s: &str) -> anyhow::Result<Combo> {
        let mut c = Combo {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            anyhow::ensure!(c.vk == 0, "{s:?} has a key before its last part");
            match part.as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "alt" => c.alt = true,
                "shift" => c.shift = true,
                "win" => c.win = true,
                "" => anyhow::bail!("{s:?} is not a key combination"),
                key => {
                    c.vk = key_vk(key)
                        .ok_or_else(|| anyhow::anyhow!("{key:?} is not a key Tellwright knows"))?
                }
            }
        }
        anyhow::ensure!(c.vk != 0, "{s:?} has no key, only modifiers");
        // F24 is Whisper's own: the Enter hook's probe and bring_to_front's tap press it, so a
        // keybind on it would fire by itself.
        anyhow::ensure!(c.vk != 0x87, "{s:?}: f24 is reserved for Tellwright");
        // Shift alone isn't enough: shift+a would take every capital A from every app.
        anyhow::ensure!(
            c.ctrl || c.alt || c.win || (0x7C..=0x86).contains(&c.vk),
            "{s:?} needs ctrl, alt or win"
        );
        Ok(c)
    }
}

impl fmt::Display for Combo {
    /// The settings form, `ctrl+alt+space`; `Combo::parse` reads it back.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "ctrl+"),
            (self.alt, "alt+"),
            (self.shift, "shift+"),
            (self.win, "win+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&key_name(self.vk))
    }
}

/// Why the OS refused a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RegisterError {
    /// Another registration holds the combo; `by` names it when known.
    Taken {
        by: Option<String>,
    },
    Other(String),
}

/// The error for a combo Windows refused, naming the app that holds it when known.
fn refusal(combo: Combo, e: RegisterError) -> anyhow::Error {
    match e {
        RegisterError::Taken { by: Some(app) } => {
            anyhow::anyhow!("{combo} is already used by {app}")
        }
        RegisterError::Taken { by: None } => {
            anyhow::anyhow!("{combo} is already used by another app (Windows doesn't say which)")
        }
        RegisterError::Other(why) => anyhow::anyhow!("{combo} could not be registered: {why}"),
    }
}

/// Where registrations go: the OS (`RegisterHotKey` on the registry's thread), or a fake in tests.
/// Presses are sent on the `Sender` the backend was built with.
pub(crate) trait Backend: Send {
    fn register(&mut self, id: HotkeyId, combo: Combo) -> Result<(), RegisterError>;
    fn unregister(&mut self, id: HotkeyId);
}

/// The registered hotkeys and the channel their presses arrive on.
pub struct Hotkeys {
    backend: Box<dyn Backend>,
    bound: HashMap<HotkeyId, Combo>,
    rx: Receiver<HotkeyId>,
    /// While the Keybinds page captures a combo (`pause`): `bound` is kept, Windows holds none.
    paused: bool,
    /// Bumped by every `pause`, so a pause's expiry (`resume_at`) never ends a newer one.
    generation: u64,
}

impl Hotkeys {
    /// Starts the registry's thread. Nothing is registered until `register`.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Hotkeys {
        Hotkeys::with_backend(|tx| Box::new(os::OsBackend::start(tx)))
    }

    pub(crate) fn with_backend(make: impl FnOnce(Sender<HotkeyId>) -> Box<dyn Backend>) -> Hotkeys {
        let (tx, rx) = crossbeam_channel::unbounded();
        Hotkeys {
            backend: make(tx),
            bound: HashMap::new(),
            rx,
            paused: false,
            generation: 0,
        }
    }

    /// Registers `combo` for `id`, replacing the id's earlier combo. Fails with the clashing app's
    /// name if `RegisterHotKey` refuses (Whisper's own keybinds are named; Windows doesn't say
    /// which other app holds a combo).
    pub fn register(&mut self, id: HotkeyId, combo: Combo) -> anyhow::Result<()> {
        if self.bound.get(&id) == Some(&combo) {
            return Ok(());
        }
        if let Some((other, _)) = self.bound.iter().find(|(o, c)| **o != id && **c == combo) {
            // Say what to do (the CoS, t6-31): swapping two keys takes two saves.
            anyhow::bail!(
                "{combo} is used by Tellwright's {} key. Change that one first, then save again.",
                other.action()
            );
        }
        // Release the old combo first; if the new one is refused, take the old one back. While
        // paused, Windows holds neither: the new combo is only checked (registered, then let go
        // until `resume`), and the old one is kept for `resume` to take back.
        let old = self.bound.remove(&id);
        if old.is_some() && !self.paused {
            self.backend.unregister(id);
        }
        match self.backend.register(id, combo) {
            Ok(()) => {
                if self.paused {
                    self.backend.unregister(id);
                }
                self.bound.insert(id, combo);
                Ok(())
            }
            Err(e) => {
                if let Some(old) = old {
                    if self.paused || self.backend.register(id, old).is_ok() {
                        self.bound.insert(id, old);
                    }
                }
                Err(refusal(combo, e))
            }
        }
    }

    /// Releases the id's combo. Does nothing if it isn't registered.
    pub fn unregister(&mut self, id: HotkeyId) {
        if self.bound.remove(&id).is_some() && !self.paused {
            self.backend.unregister(id);
        }
    }

    /// Lets Windows have every combo back while the Keybinds page captures a new one (VB batch 5),
    /// so pressing one of Whisper's own there reaches the page instead of running its action. The
    /// registry keeps them; `resume` takes them back. Returns this pause's generation, for its
    /// expiry (`resume_at`); pausing again while paused only starts a new generation.
    pub fn pause(&mut self) -> u64 {
        self.generation += 1;
        if !self.paused {
            self.paused = true;
            for &id in self.bound.keys() {
                self.backend.unregister(id);
            }
        }
        self.generation
    }

    /// Takes every paused combo back. One Windows refuses (another app took it meanwhile) is lost,
    /// as at start, and returned with why. Does nothing unless paused: no re-register.
    pub fn resume(&mut self) -> Vec<(HotkeyId, anyhow::Error)> {
        if !self.paused {
            return Vec::new();
        }
        self.take_back()
    }

    /// A pause's expiry: `resume`, but only while the pause of that generation is still the
    /// current one, so an old timer never ends a newer pause. `None` when it did nothing.
    pub fn resume_at(&mut self, generation: u64) -> Option<Vec<(HotkeyId, anyhow::Error)>> {
        (self.paused && self.generation == generation).then(|| self.take_back())
    }

    fn take_back(&mut self) -> Vec<(HotkeyId, anyhow::Error)> {
        self.paused = false;
        let mut lost = Vec::new();
        for id in ALL_IDS {
            let Some(&combo) = self.bound.get(&id) else {
                continue;
            };
            if let Err(e) = self.backend.register(id, combo) {
                self.bound.remove(&id);
                lost.push((id, refusal(combo, e)));
            }
        }
        lost
    }

    /// The combo registered for `id`, if any.
    pub fn combo(&self, id: HotkeyId) -> Option<Combo> {
        self.bound.get(&id).copied()
    }

    /// Applies the keybinds from settings (`set_keybinds`) to the ids registered here; ids this
    /// registry doesn't hold are left to their own feature. A combo that can't be registered keeps
    /// the old one and returns the error.
    pub fn rebind(&mut self, binds: &[Keybind]) -> anyhow::Result<()> {
        let mut first_err = None;
        for b in binds {
            let id = HotkeyId::from_action(&b.action)?;
            if !self.bound.contains_key(&id) {
                continue;
            }
            if let Err(e) = Combo::parse(&b.binding).and_then(|c| self.register(id, c)) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Each press of a registered hotkey.
    pub fn events(&self) -> Receiver<HotkeyId> {
        self.rx.clone()
    }
}

/// The OS backend: `RegisterHotKey` with no window, so each registration belongs to the thread
/// that made it. One thread owns them all and runs the message loop; `WM_HOTKEY` presses go out on
/// the channel, and register calls come in through a queue woken by a thread message.
#[cfg(windows)]
mod os {
    use super::{Backend, Combo, HotkeyId, RegisterError};
    use crossbeam_channel::{Receiver, Sender};
    use std::time::Duration;
    use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
        MOD_SHIFT, MOD_WIN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY, WM_QUIT,
    };

    enum Cmd {
        Register(HotkeyId, Combo, Sender<Result<(), RegisterError>>),
        Unregister(HotkeyId),
    }

    pub(super) struct OsBackend {
        thread: u32,
        cmds: Sender<Cmd>,
    }

    fn mods(c: Combo) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        for (on, flag) in [
            (c.ctrl, MOD_CONTROL),
            (c.alt, MOD_ALT),
            (c.shift, MOD_SHIFT),
            (c.win, MOD_WIN),
        ] {
            if on {
                m |= flag;
            }
        }
        m
    }

    fn handle(cmd: Cmd) {
        // SAFETY: called on the hotkey thread, which owns every registration.
        unsafe {
            match cmd {
                Cmd::Register(id, c, reply) => {
                    let r =
                        RegisterHotKey(None, id.os_id(), mods(c), u32::from(c.vk)).map_err(|e| {
                            if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                                RegisterError::Taken { by: None }
                            } else {
                                RegisterError::Other(e.message())
                            }
                        });
                    let _ = reply.send(r);
                }
                Cmd::Unregister(id) => {
                    let _ = UnregisterHotKey(None, id.os_id());
                }
            }
        }
    }

    fn run(presses: Sender<HotkeyId>, cmds: Receiver<Cmd>, ready: Sender<u32>) {
        // SAFETY: message-loop calls on this thread only. The OS releases this thread's hotkeys
        // when it exits.
        unsafe {
            let mut msg = MSG::default();
            // Creates the thread's message queue before anyone posts to it.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        if let Some(id) = HotkeyId::from_os_id(msg.wParam.0) {
                            let _ = presses.send(id);
                        }
                    }
                    WM_APP => cmds.try_iter().for_each(handle),
                    _ => {}
                }
            }
        }
    }

    impl OsBackend {
        pub(super) fn start(presses: Sender<HotkeyId>) -> OsBackend {
            let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
            let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
            std::thread::Builder::new()
                .name("hotkeys".into())
                .spawn(move || run(presses, cmd_rx, ready_tx))
                .expect("the hotkey thread did not start");
            let thread = ready_rx.recv().expect("the hotkey thread exited at start");
            OsBackend {
                thread,
                cmds: cmd_tx,
            }
        }

        fn wake(&self) {
            // SAFETY: posts to the hotkey thread's own queue.
            unsafe {
                let _ = PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }

    impl Backend for OsBackend {
        fn register(&mut self, id: HotkeyId, combo: Combo) -> Result<(), RegisterError> {
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.cmds
                .send(Cmd::Register(id, combo, tx))
                .map_err(|_| RegisterError::Other("the hotkey thread has stopped".into()))?;
            self.wake();
            rx.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| {
                Err(RegisterError::Other(
                    "the hotkey thread did not answer".into(),
                ))
            })
        }

        fn unregister(&mut self, id: HotkeyId) {
            let _ = self.cmds.send(Cmd::Unregister(id));
            self.wake();
        }
    }

    impl Drop for OsBackend {
        fn drop(&mut self) {
            // SAFETY: as in `wake`. WM_QUIT ends the loop, and the thread's hotkeys go with it.
            unsafe {
                let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Off Windows (the app ships for Windows only; this keeps the crate building): no hotkeys.
#[cfg(not(windows))]
mod os {
    use super::{Backend, Combo, HotkeyId, RegisterError};
    use crossbeam_channel::Sender;

    pub(super) struct OsBackend;

    impl OsBackend {
        pub(super) fn start(_presses: Sender<HotkeyId>) -> OsBackend {
            OsBackend
        }
    }

    impl Backend for OsBackend {
        fn register(&mut self, _id: HotkeyId, _combo: Combo) -> Result<(), RegisterError> {
            Err(RegisterError::Other("global hotkeys need Windows".into()))
        }
        fn unregister(&mut self, _id: HotkeyId) {}
    }
}

/// A fake OS for tests here and in the features that register keybinds (`dictation::keybind`).
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// What the fake OS holds: each id's combo, and combos another app has taken.
    #[derive(Default)]
    pub(crate) struct FakeOs {
        pub held: HashMap<HotkeyId, Combo>,
        pub taken: HashMap<Combo, Option<String>>,
    }

    impl FakeOs {
        /// Another app takes `combo` (Windows doesn't say which).
        pub fn take(&mut self, combo: &str) {
            self.taken.insert(Combo::parse(combo).unwrap(), None);
        }

        /// That app lets it go.
        pub fn free(&mut self, combo: &str) {
            self.taken.remove(&Combo::parse(combo).unwrap());
        }
    }

    struct Fake(Arc<Mutex<FakeOs>>);

    impl Backend for Fake {
        fn register(&mut self, id: HotkeyId, combo: Combo) -> Result<(), RegisterError> {
            let mut os = self.0.lock().unwrap();
            if let Some(by) = os.taken.get(&combo) {
                return Err(RegisterError::Taken { by: by.clone() });
            }
            os.held.insert(id, combo);
            Ok(())
        }
        fn unregister(&mut self, id: HotkeyId) {
            self.0.lock().unwrap().held.remove(&id);
        }
    }

    pub(crate) fn fake() -> (Hotkeys, Arc<Mutex<FakeOs>>, Sender<HotkeyId>) {
        let os = Arc::new(Mutex::new(FakeOs::default()));
        let mut press = None;
        let keys = Hotkeys::with_backend(|tx| {
            press = Some(tx);
            Box::new(Fake(os.clone()))
        });
        (keys, os, press.unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::fake::fake;
    use super::*;

    const ALL: [HotkeyId; 4] = [
        HotkeyId::Dictation,
        HotkeyId::Agent,
        HotkeyId::Meeting,
        HotkeyId::Flag,
    ];

    /// t6-20: each default lives once, in `DEFAULT_KEYBINDS`; changing one is a one-line change
    /// there. Every default parses, needs no other edit, and no two share a combo.
    #[test]
    fn defaults_come_from_settings_and_parse() {
        let mut seen = Vec::new();
        for id in ALL {
            let (_, binding) = DEFAULT_KEYBINDS
                .iter()
                .find(|(a, _)| *a == id.action())
                .expect("every id has a default");
            assert_eq!(id.default_binding(), *binding);
            let c = Combo::parse(binding).unwrap();
            assert_eq!(id.default_combo(), c, "{id:?}");
            assert!(!seen.contains(&c), "{id:?} shares a default");
            seen.push(c);
        }
    }

    #[test]
    fn registers_defaults() {
        let (mut keys, os, press) = fake();
        for id in ALL {
            keys.register(id, id.default_combo()).unwrap();
        }
        let held = os.lock().unwrap().held.clone();
        for id in ALL {
            assert_eq!(held.get(&id), Some(&id.default_combo()), "{id:?}");
            assert_eq!(keys.combo(id), Some(id.default_combo()));
        }
        // A press the OS reports arrives on `events`, under its id.
        press.send(HotkeyId::Meeting).unwrap();
        assert_eq!(keys.events().try_recv(), Ok(HotkeyId::Meeting));
        keys.unregister(HotkeyId::Agent);
        assert!(!os.lock().unwrap().held.contains_key(&HotkeyId::Agent));
        assert_eq!(keys.combo(HotkeyId::Agent), None);
    }

    #[test]
    fn clash_names_the_app() {
        let (mut keys, os, _press) = fake();
        let zoom = Combo::parse("ctrl+alt+z").unwrap();
        os.lock()
            .unwrap()
            .taken
            .insert(zoom, Some("Zoom.exe".into()));
        let err = keys
            .register(HotkeyId::Agent, zoom)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Zoom.exe"), "{err}");
        assert!(err.contains("ctrl+alt+z"), "{err}");

        // Windows doesn't say who holds a combo; the message says so instead of guessing.
        let unknown = Combo::parse("ctrl+alt+u").unwrap();
        os.lock().unwrap().taken.insert(unknown, None);
        let err = keys
            .register(HotkeyId::Agent, unknown)
            .unwrap_err()
            .to_string();
        assert!(err.contains("another app"), "{err}");

        // A clash with one of Whisper's own keybinds names that keybind.
        keys.register(HotkeyId::Dictation, HotkeyId::Dictation.default_combo())
            .unwrap();
        let err = keys
            .register(HotkeyId::Flag, HotkeyId::Dictation.default_combo())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Tellwright") && err.contains("dictation"),
            "{err}"
        );
        assert_eq!(keys.combo(HotkeyId::Flag), None);
    }

    #[test]
    fn rebind_from_settings() {
        let (mut keys, os, _press) = fake();
        keys.register(HotkeyId::Dictation, HotkeyId::Dictation.default_combo())
            .unwrap();
        let binds = [
            Keybind {
                action: "dictation".into(),
                binding: "ctrl+shift+d".into(),
            },
            // Not registered here: left to its own feature.
            Keybind {
                action: "agent".into(),
                binding: "ctrl+alt+q".into(),
            },
        ];
        keys.rebind(&binds).unwrap();
        let held = os.lock().unwrap().held.clone();
        assert_eq!(
            held.get(&HotkeyId::Dictation),
            Some(&Combo::parse("ctrl+shift+d").unwrap())
        );
        assert!(!held.contains_key(&HotkeyId::Agent));

        // A combo the OS refuses keeps the old one.
        let taken = Combo::parse("ctrl+alt+t").unwrap();
        os.lock().unwrap().taken.insert(taken, None);
        let bad = [Keybind {
            action: "dictation".into(),
            binding: "ctrl+alt+t".into(),
        }];
        assert!(keys.rebind(&bad).is_err());
        assert_eq!(
            os.lock().unwrap().held.get(&HotkeyId::Dictation),
            Some(&Combo::parse("ctrl+shift+d").unwrap())
        );
        assert!(keys
            .rebind(&[Keybind {
                action: "nope".into(),
                binding: "ctrl+alt+n".into()
            }])
            .is_err());
    }

    #[test]
    fn combo_strings_round_trip() {
        for (s, vk) in [
            ("ctrl+alt+space", 0x20),
            ("ctrl+shift+d", b'D' as u16),
            ("alt+win+f13", 0x7C),
            ("ctrl+alt+7", b'7' as u16),
        ] {
            let c = Combo::parse(s).unwrap();
            assert_eq!(c.vk, vk, "{s}");
            assert_eq!(c.to_string(), s);
        }
        assert_eq!(
            Combo::parse("Control+Alt+Space").unwrap(),
            Combo {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
                vk: 0x20
            }
        );
        assert!(Combo::parse("shift+f13").is_ok());
        assert!(Combo::parse("f23").is_ok());
        for bad in [
            "",
            "ctrl+alt",
            "ctrl+alt+nosuchkey",
            "ctrl+a+b",
            // M6: f24 is reserved (the hook probe and the bring-to-front tap).
            "f24",
            "ctrl+alt+f24",
            // M7: shift alone would take a capital letter from every app.
            "shift+a",
            "shift+space",
        ] {
            assert!(Combo::parse(bad).is_err(), "{bad}");
        }
        for id in ALL {
            assert_eq!(HotkeyId::from_action(id.action()).unwrap(), id);
        }
    }

    /// VB batch 5: while the user presses a new combo on the Keybinds page, Whisper's own combos
    /// are let go, so pressing one there reaches the page instead of starting dictation. The
    /// registry still knows them; a change made meanwhile is checked with Windows but not held;
    /// resume takes every combo back, and one another app took meanwhile is lost, saying why.
    #[test]
    fn pause_lets_every_combo_go_and_resume_takes_them_back() {
        let (mut keys, os, _press) = fake();
        let (d, a) = (HotkeyId::Dictation, HotkeyId::Agent);
        keys.register(d, d.default_combo()).unwrap();
        keys.register(a, a.default_combo()).unwrap();
        keys.pause();
        keys.pause();
        assert!(os.lock().unwrap().held.is_empty());
        assert_eq!(keys.combo(d), Some(d.default_combo()));

        let g = Combo::parse("ctrl+alt+g").unwrap();
        keys.register(d, g).unwrap();
        assert!(os.lock().unwrap().held.is_empty(), "checked, not held");
        assert_eq!(keys.combo(d), Some(g));
        os.lock().unwrap().take("ctrl+alt+x");
        let x = Combo::parse("ctrl+alt+x").unwrap();
        assert!(keys.register(d, x).is_err());
        assert_eq!(
            keys.combo(d),
            Some(g),
            "a refused change keeps the old combo"
        );

        assert!(keys.resume().is_empty());
        assert!(keys.resume().is_empty(), "resume twice does nothing more");
        let held = os.lock().unwrap().held.clone();
        assert_eq!(held.get(&d), Some(&g));
        assert_eq!(held.get(&a), Some(&a.default_combo()));

        keys.pause();
        os.lock().unwrap().take("ctrl+alt+a");
        let lost = keys.resume();
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].0, a);
        let why = format!("{:#}", lost[0].1);
        assert!(
            why.contains("ctrl+alt+a") && why.contains("another app"),
            "{why}"
        );
        assert_eq!(keys.combo(a), None);
        assert_eq!(keys.combo(d), Some(g));
    }

    /// The Operator's reload fix, condition 1: each pause has a generation, and the 60 s expiry
    /// (`resume_at`) ends only the pause it was started for. Pause, resume, pause again: the first
    /// pause's timer fires and leaves the newer pause in place; the newer one's timer ends it.
    #[test]
    fn an_old_pause_timer_never_ends_a_newer_pause() {
        let (mut keys, os, _press) = fake();
        let d = HotkeyId::Dictation;
        keys.register(d, d.default_combo()).unwrap();
        assert!(keys.resume_at(0).is_none(), "nothing paused: no-op");
        let first = keys.pause();
        assert!(keys.resume().is_empty());
        let second = keys.pause();
        assert_ne!(first, second);
        assert!(
            keys.resume_at(first).is_none(),
            "the old timer ends nothing"
        );
        assert!(os.lock().unwrap().held.is_empty(), "still paused");
        // A re-pause during the same capture (the page's 20 s refresh) moves the expiry on too.
        let third = keys.pause();
        assert!(keys.resume_at(second).is_none());
        assert!(os.lock().unwrap().held.is_empty(), "still paused");
        assert_eq!(keys.resume_at(third).map(|lost| lost.len()), Some(0));
        assert_eq!(os.lock().unwrap().held.get(&d), Some(&d.default_combo()));
        assert!(keys.resume_at(third).is_none(), "once only");
    }

    /// VB batch 5, t6-vf-46: the Keybinds page (combo.ts) and this parser read one table, so a
    /// numpad digit, an arrow or a key on a non-US layout is the key the page showed. Each binding
    /// the page writes parses to that virtual key and prints back the same; a vk of null is a key
    /// this parser refuses. The page's own test (combo.test.ts) reads the same file.
    #[test]
    fn the_keybinds_page_table_parses_to_the_same_keys() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("hotkey_keys.json")).unwrap();
        let rows = table["rows"].as_array().unwrap();
        assert!(rows.len() > 20);
        for row in rows {
            let binding = row["binding"].as_str().unwrap();
            match row["vk"].as_u64() {
                Some(vk) => {
                    let c = Combo::parse(binding)
                        .unwrap_or_else(|e| panic!("{binding} should parse: {e:#}"));
                    assert_eq!(u64::from(c.vk), vk, "{binding}");
                    assert_eq!(c.to_string(), binding);
                }
                None => assert!(
                    Combo::parse(binding).is_err(),
                    "{binding} should be refused"
                ),
            }
        }
    }
}
