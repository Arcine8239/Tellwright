//! The low-level Enter hook (D1-INPUT). While armed (the overlay is up), Enter never reaches the
//! app underneath: each press is swallowed and reported on a channel. The hook runs on its own
//! thread with a message loop, installed only while armed. Windows silently removes a low-level
//! hook that answers too slowly, so a probe checks every 5 s that the hook still sees keys.

#[cfg(windows)]
pub use win::EnterHook;

#[cfg(windows)]
mod win {
    use crossbeam_channel::Sender;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_ESCAPE, VK_F24, VK_RETURN, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN,
        WM_QUIT, WM_SYSKEYDOWN,
    };

    /// Marks our own probe key presses, so a real F24 is never swallowed.
    const PROBE_TAG: usize = 0x5748_5350; // "WHSP"
    const PROBE_EVERY: Duration = Duration::from_secs(5);
    const PROBE_WAIT: Duration = Duration::from_millis(100);

    // The hook procedure is a plain function, so its state is global. Only one hook is armed at a
    // time (`arm` refuses a second).
    static ARMED: AtomicBool = AtomicBool::new(false);
    static PROBE_SEEN: AtomicBool = AtomicBool::new(false);
    static ENTER_TX: Mutex<Option<Sender<()>>> = Mutex::new(None);
    /// Set while the flow owns Esc (the "hey whisper" context state: Esc keeps the words).
    static ESC_TX: Mutex<Option<Sender<()>>> = Mutex::new(None);
    /// Set while the voice agent listens (t6-31): Shift+Esc is swallowed and sent here (Stop all),
    /// not as Esc.
    static STOP_TX: Mutex<Option<Sender<()>>> = Mutex::new(None);

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && ARMED.load(Ordering::Acquire) {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if kb.vkCode == u32::from(VK_F24.0) && kb.dwExtraInfo == PROBE_TAG {
                PROBE_SEEN.store(true, Ordering::Release);
                return LRESULT(1);
            }
            let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
            if kb.vkCode == u32::from(VK_RETURN.0) {
                if down {
                    if let Some(tx) = ENTER_TX.lock().ok().and_then(|g| g.clone()) {
                        let _ = tx.try_send(());
                    }
                }
                return LRESULT(1);
            }
            if kb.vkCode == u32::from(VK_ESCAPE.0) {
                // Shift+Esc while the voice agent listens: Stop all (t6-31).
                let shift = GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0;
                if let Some(tx) = STOP_TX
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .filter(|_| shift)
                {
                    if down {
                        let _ = tx.try_send(());
                    }
                    return LRESULT(1);
                }
                if let Some(tx) = ESC_TX.lock().ok().and_then(|g| g.clone()) {
                    if down {
                        let _ = tx.try_send(());
                    }
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// The armed hook. Dropping it disarms and removes the hook.
    pub struct EnterHook {
        thread: u32,
        hook_thread: Option<JoinHandle<()>>,
        prober: Option<JoinHandle<()>>,
        stop: Arc<AtomicBool>,
        alive: Arc<AtomicBool>,
    }

    impl EnterHook {
        /// Installs the hook; every Enter press while it lives sends `()` on `tx`.
        pub fn arm(tx: Sender<()>) -> anyhow::Result<EnterHook> {
            anyhow::ensure!(
                ARMED
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok(),
                "the Enter hook is already armed"
            );
            *ENTER_TX.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);

            let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
            let hook_thread = match std::thread::Builder::new()
                .name("enter-hook".into())
                .spawn(move || run_hook(ready_tx))
            {
                Ok(t) => t,
                Err(e) => {
                    // Nothing was hooked: disarm, so the next arm isn't refused for good (F4).
                    disarm_globals();
                    return Err(e.into());
                }
            };
            let thread = match ready_rx.recv() {
                Ok(Ok(thread)) => thread,
                Ok(Err(e)) => {
                    disarm_globals();
                    let _ = hook_thread.join();
                    return Err(e);
                }
                Err(_) => {
                    disarm_globals();
                    anyhow::bail!("the Enter hook thread exited at start");
                }
            };

            let stop = Arc::new(AtomicBool::new(false));
            let alive = Arc::new(AtomicBool::new(true));
            // Built before the prober starts, so a failed spawn drops it: the hook is removed and
            // Enter is let through again (never left swallowed with nothing to disarm it).
            let mut hook = EnterHook {
                thread,
                hook_thread: Some(hook_thread),
                prober: None,
                stop: stop.clone(),
                alive: alive.clone(),
            };
            hook.prober = Some(
                std::thread::Builder::new()
                    .name("enter-hook-probe".into())
                    .spawn(move || {
                        probe_loop(
                            &stop,
                            &alive,
                            PROBE_EVERY,
                            PROBE_WAIT,
                            &PROBE_SEEN,
                            send_probe,
                        )
                    })?,
            );
            Ok(hook)
        }

        /// False once a probe went unseen: Windows dropped the hook, so Enter may reach the app.
        /// It stays false; the caller falls back (focusable overlay, clipboard).
        pub fn alive(&self) -> bool {
            self.alive.load(Ordering::Acquire)
        }

        /// While `Some`, Esc is swallowed too and each press is sent on `tx` (the flow sets it in
        /// the context state, where Esc means "keep as words"); `None` lets Esc through again.
        pub fn set_esc(&self, tx: Option<Sender<()>>) {
            *ESC_TX.lock().unwrap_or_else(|p| p.into_inner()) = tx;
        }

        /// While `Some`, Shift+Esc is swallowed and each press is sent on `tx` instead of as Esc (the
        /// voice agent's Stop all, t6-31); `None` lets it through again (or to `set_esc`).
        pub fn set_stop(&self, tx: Option<Sender<()>>) {
            *STOP_TX.lock().unwrap_or_else(|p| p.into_inner()) = tx;
        }

        /// Test hook: blocks the hook thread for `d`, as a hung process would.
        #[doc(hidden)]
        pub fn stall(&self, d: Duration) {
            // SAFETY: posts to the hook thread's own queue.
            unsafe {
                let _ = PostThreadMessageW(
                    self.thread,
                    WM_APP,
                    WPARAM(d.as_millis() as usize),
                    LPARAM(0),
                );
            }
        }
    }

    impl Drop for EnterHook {
        fn drop(&mut self) {
            // The prober stops first, so no probe is sent once the hook is disarmed (a disarmed
            // hook would pass that F24 on to the app in front).
            self.stop.store(true, Ordering::Release);
            if let Some(t) = self.prober.take() {
                let _ = t.join();
            }
            disarm_globals();
            // SAFETY: WM_QUIT ends the hook thread's loop, which then unhooks.
            unsafe {
                let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(t) = self.hook_thread.take() {
                let _ = t.join();
            }
        }
    }

    fn disarm_globals() {
        *ENTER_TX.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *ESC_TX.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *STOP_TX.lock().unwrap_or_else(|p| p.into_inner()) = None;
        ARMED.store(false, Ordering::Release);
    }

    fn run_hook(ready: Sender<anyhow::Result<u32>>) {
        // SAFETY: the hook is installed and removed on this thread, which pumps messages for it.
        unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let module = match GetModuleHandleW(None) {
                Ok(m) => m,
                Err(e) => {
                    let _ = ready.send(Err(e.into()));
                    return;
                }
            };
            let hook =
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(module.into()), 0) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready.send(Err(anyhow::anyhow!("the Enter hook was refused: {e}")));
                        return;
                    }
                };
            let _ = ready.send(Ok(GetCurrentThreadId()));
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_APP {
                    std::thread::sleep(Duration::from_millis(msg.wParam.0 as u64));
                }
            }
            let _ = UnhookWindowsHookEx(hook);
        }
    }

    fn f24(flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_F24.0),
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: PROBE_TAG,
                },
            },
        }
    }

    /// The real probe: one tagged F24 press and release, which the live hook swallows.
    fn send_probe() {
        // d313: the probe is an F24 too, so the desktop run is told of it.
        #[cfg(feature = "desktop-tests")]
        let before = crate::input::focus::input_tick();
        // SAFETY: two fully initialised INPUTs.
        unsafe {
            SendInput(
                &[f24(KEYBD_EVENT_FLAGS(0)), f24(KEYEVENTF_KEYUP)],
                std::mem::size_of::<INPUT>() as i32,
            );
        }
        #[cfg(feature = "desktop-tests")]
        crate::input::focus::report_own_input(before);
    }

    /// Every `every`, clears `seen`, calls `send` and waits up to `wait` for the hook to set
    /// `seen`; an unseen probe marks the hook dead for good. The real prober passes the global
    /// flag and `send_probe`; unit tests pass their own, so no key is sent and no hook is stalled.
    fn probe_loop(
        stop: &AtomicBool,
        alive: &AtomicBool,
        every: Duration,
        wait: Duration,
        seen: &AtomicBool,
        mut send: impl FnMut(),
    ) {
        let mut next = Instant::now() + every;
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep((every / 4).min(Duration::from_millis(50)));
            if Instant::now() < next || !alive.load(Ordering::Acquire) {
                continue;
            }
            next = Instant::now() + every;
            seen.store(false, Ordering::Release);
            send();
            let t = Instant::now();
            while !seen.load(Ordering::Acquire) && t.elapsed() < wait {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !seen.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
                log::warn!("the Enter hook stopped answering; Windows may have removed it");
                alive.store(false, Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::probe_loop;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::Duration;

        /// Runs the probe loop until `count` probes were sent or the hook reads dead (or a 10 s
        /// backstop), then `after` more, with `answer` deciding whether each probe is seen. Counted,
        /// not timed, so a loaded machine only makes it slower (the app-check flake under a cold
        /// build). Returns whether the hook still reads as alive and how many probes were sent.
        fn run_probe(
            count: usize,
            after: Duration,
            answer: impl Fn(usize) -> bool + Sync,
        ) -> (bool, usize) {
            let stop = AtomicBool::new(false);
            let alive = AtomicBool::new(true);
            let seen = AtomicBool::new(false);
            let sent = AtomicUsize::new(0);
            std::thread::scope(|s| {
                s.spawn(|| {
                    probe_loop(
                        &stop,
                        &alive,
                        Duration::from_millis(20),
                        Duration::from_millis(30),
                        &seen,
                        || {
                            let n = sent.fetch_add(1, Ordering::SeqCst);
                            if answer(n) {
                                seen.store(true, Ordering::Release);
                            }
                        },
                    )
                });
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                while sent.load(Ordering::SeqCst) < count
                    && alive.load(Ordering::Acquire)
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(after);
                stop.store(true, Ordering::Release);
            });
            (alive.load(Ordering::Acquire), sent.load(Ordering::SeqCst))
        }

        #[test]
        fn answered_probes_keep_the_hook_alive() {
            let (alive, sent) = run_probe(3, Duration::from_millis(50), |_| true);
            assert!(alive);
            assert!(sent >= 3, "only {sent} probes in 10 s");
        }

        /// The logic `hook_probe_detects_dead_hook` checks on the real desktop, with no real hook
        /// stalled and no key sent (rule 7).
        #[test]
        fn an_unseen_probe_marks_the_hook_dead_and_stops_probing() {
            // Waits for the dead mark itself (no probe count ends the wait: the third probe is sent
            // before its 30 ms wait marks the hook dead, and a prober stalled past the 200 ms below
            // would read alive; t6-vf-167), or the 10 s backstop; a further 200 ms then shows
            // probing stopped.
            let (alive, sent) = run_probe(usize::MAX, Duration::from_millis(200), |n| n < 2);
            assert!(!alive, "an unanswered probe left the hook alive");
            assert_eq!(sent, 3, "probing went on after the hook was found dead");
        }
    }
}
