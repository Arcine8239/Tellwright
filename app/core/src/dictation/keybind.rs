//! The global keybinds: dictation's (t6-20), the voice agent's (t6-31), and the meeting and flag
//! keys (t7-meeting-keys), in one registry. All register at start and again, live, when the user
//! changes them in Dictation › Keybinds, and behave the same (the CoS's ruling: keybind trouble
//! is easy to hit). While an action has no keybind (Windows refused the combo: another app
//! holds it, or the stored binding isn't a combo), its own notice (`KeybindUnavailable`,
//! `AgentKeybindUnavailable`, `MeetingKeybindUnavailable`, `FlagKeybindUnavailable`) names the
//! combo and says where to choose another; it clears once that action has a keybind again. A key
//! the user set is never replaced.

use super::DictationState;
use crate::input::hotkey::{Combo, HotkeyId, Hotkeys};
use crate::ipc::settings::Keybind;
use crate::notices::{self, Notice, NoticeCode, NoticeSource};
use crossbeam_channel::Receiver;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// The actions whose keybinds the core registers globally, in this order.
pub(crate) const LIVE: [HotkeyId; 4] = [
    HotkeyId::Dictation,
    HotkeyId::Agent,
    HotkeyId::Meeting,
    HotkeyId::Flag,
];

/// What applying a binding did.
#[derive(Debug, PartialEq)]
pub(crate) struct Applied {
    /// The notice to raise while the action has no keybind; `None` clears it.
    pub notice: Option<Notice>,
    /// Why a change is refused: its combo can't be registered. The action keeps its old combo, and
    /// the stored binding stays the one that works.
    pub refused: Option<String>,
}

/// The notice an action shows while it has no keybind.
fn notice_code(id: HotkeyId) -> NoticeCode {
    match id {
        HotkeyId::Dictation => NoticeCode::KeybindUnavailable,
        HotkeyId::Agent => NoticeCode::AgentKeybindUnavailable,
        HotkeyId::Meeting => NoticeCode::MeetingKeybindUnavailable,
        HotkeyId::Flag => NoticeCode::FlagKeybindUnavailable,
    }
}

/// Its own notice slot, so the keys' notices never replace each other (VB t6-31-be L2).
fn notice_source(id: HotkeyId) -> NoticeSource {
    match id {
        HotkeyId::Dictation => NoticeSource::Keybind,
        HotkeyId::Agent => NoticeSource::AgentKeybind,
        HotkeyId::Meeting => NoticeSource::MeetingKeybind,
        HotkeyId::Flag => NoticeSource::FlagKeybind,
    }
}

/// Registers `new` for `id` in place of `old`, the stored binding (`None` at start). A refused
/// change keeps the old combo (`Hotkeys::register` takes it back). A binding that isn't a change
/// (the start, or a save of other actions) is never refused: it is tried again, and only the
/// notice reports it.
pub(crate) fn apply(keys: &mut Hotkeys, id: HotkeyId, old: Option<&str>, new: &str) -> Applied {
    let Err(e) = Combo::parse(new).and_then(|c| keys.register(id, c)) else {
        return Applied {
            notice: None,
            refused: None,
        };
    };
    log::error!("{}: the keybind {new} is not available: {e:#}", id.action());
    let is_change = old.is_some_and(|old| !same(old, new));
    let notice = keys.combo(id).is_none().then(|| {
        let detail = match old {
            // The old combo is gone too (Windows didn't give it back, or it never registered).
            Some(old) if is_change => format!("{old} is not registered, and {e:#}"),
            _ => format!("{e:#}"),
        };
        Notice::new(notice_code(id), notice_source(id)).with_detail(detail)
    });
    Applied {
        notice,
        refused: is_change.then(|| format!("{e:#}")),
    }
}

/// Whether two bindings are the same combo (as written, when one doesn't parse).
fn same(a: &str, b: &str) -> bool {
    match (Combo::parse(a), Combo::parse(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

/// An action's binding in a full keybinds list (`keybinds_of`), else its default.
pub(crate) fn binding_of(binds: &[Keybind], id: HotkeyId) -> String {
    binds
        .iter()
        .find(|b| b.action == id.action())
        .map_or_else(|| id.default_binding().to_string(), |b| b.binding.clone())
}

/// Each action's notice after a change: `Some` raises it, `None` clears it.
pub(crate) type Notices = Vec<(HotkeyId, Option<Notice>)>;

/// A keybinds change without the app: each `(action, old, new)` registers first; `store` runs
/// only once every changed combo is registered. Every key the save moves lets its combo go before
/// any registers, so one save can move a key onto a combo another key in it gives up (Reset after
/// chained moves, or a swap: VB batch 5). A refused change, or a store that fails, puts every moved
/// key back on its old combo. Returns the command's result and each action's notice. With no
/// registry (a test instance, rule 7, or before the keybinds start, which read what's stored) the
/// change is only stored.
pub(crate) fn change_in(
    keys: Option<&mut Hotkeys>,
    changes: &[(HotkeyId, &str, &str)],
    store: impl FnOnce() -> Result<(), String>,
) -> (Result<(), String>, Notices) {
    let Some(keys) = keys else {
        return (store(), Vec::new());
    };
    let moving: Vec<(HotkeyId, &str)> = changes
        .iter()
        .filter(|(_, old, new)| !same(old, new))
        .map(|&(id, old, _)| (id, old))
        .collect();
    for &(id, _) in &moving {
        keys.unregister(id);
    }
    let mut notices: Notices = Vec::new();
    for &(id, old, new) in changes {
        let applied = apply(keys, id, Some(old), new);
        if let Some(why) = applied.refused {
            return (Err(why), put_back(keys, &moving, notices));
        }
        notices.push((id, applied.notice));
    }
    if let Err(why) = store() {
        return (Err(why), put_back(keys, &moving, notices));
    }
    (Ok(()), notices)
}

/// After a refused save: every moved key lets its new combo go, then takes its old one back (as at
/// start, so one Windows won't give back gets its notice). The keys the save didn't move keep the
/// notices they already have.
fn put_back(keys: &mut Hotkeys, moving: &[(HotkeyId, &str)], mut notices: Notices) -> Notices {
    notices.retain(|(id, _)| !moving.iter().any(|(m, _)| m == id));
    for &(id, _) in moving {
        keys.unregister(id);
    }
    notices.extend(
        moving
            .iter()
            .map(|&(id, old)| (id, apply(keys, id, None, old).notice)),
    );
    notices
}

/// The settings change (`set_keybinds`): registers the new combos, then stores. The registry's
/// lock is held throughout, so the keybinds' start never reads a binding that is being replaced.
pub(crate) fn change(
    app: &AppHandle,
    changes: &[(HotkeyId, &str, &str)],
    store: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let Some(state) = app.try_state::<DictationState>() else {
        return store();
    };
    let (result, notices) = {
        let mut slot = lock(&state.keys);
        change_in(slot.as_mut(), changes, store)
    };
    report(app, notices);
    if result.is_ok() {
        // The tray shows the keybinds beside "Start dictation" and the agent.
        crate::tray::update_tray_menu(app);
    }
    result
}

/// How long a capture's pause lasts if the page never ends it (it reloaded mid-capture). The page
/// pauses again every 20 s while a capture stays open.
pub(crate) const PAUSE_LIMIT: Duration = Duration::from_secs(60);

/// While the Keybinds page captures a new combo (`suspend_all_bindings`), Whisper's own keybinds
/// are let go, so pressing one there reaches the page instead of running its action (VB batch 5).
/// The registry keeps them for `resume`, and a save made meanwhile is still checked and stored.
/// The pause ends by itself after `PAUSE_LIMIT` unless a newer pause or a resume came first.
pub(crate) fn pause(app: &AppHandle) {
    let Some(state) = app.try_state::<DictationState>() else {
        return;
    };
    let Some(generation) = lock(&state.keys).as_mut().map(|keys| keys.pause()) else {
        return;
    };
    let app = app.clone();
    // The timer holds no lock while it sleeps; `expire` takes the registry's, as a save does.
    let timer = std::thread::Builder::new()
        .name("keybind-pause".into())
        .spawn(move || {
            std::thread::sleep(PAUSE_LIMIT);
            expire(&app, generation);
        });
    if let Err(e) = timer {
        log::error!("keybinds: the pause timer did not start: {e}");
    }
}

/// The pause of `generation` expired: the same resume as `resume_all_bindings`, if that pause is
/// still the current one. Never writes the settings: the stored keybinds stay the user's.
fn expire(app: &AppHandle, generation: u64) {
    let Some(state) = app.try_state::<DictationState>() else {
        return;
    };
    let notices = lock(&state.keys)
        .as_mut()
        .and_then(|keys| expire_in(keys, generation));
    if let Some(notices) = notices {
        report(app, notices);
    }
}

/// `expire` without the app: `None` when a newer pause or a resume came first.
pub(crate) fn expire_in(keys: &mut Hotkeys, generation: u64) -> Option<Notices> {
    let lost = keys.resume_at(generation)?;
    let back = LIVE.iter().filter(|&&id| keys.combo(id).is_some()).count();
    log::warn!("keybinds: the capture pause expired after 60 s; {back} bindings came back");
    Some(lost_notices(lost))
}

/// The capture ended (`resume_all_bindings`): every keybind is taken back, and one another app
/// took meanwhile gets its notice.
pub(crate) fn resume(app: &AppHandle) {
    let Some(state) = app.try_state::<DictationState>() else {
        return;
    };
    let notices = lock(&state.keys)
        .as_mut()
        .map(resume_in)
        .unwrap_or_default();
    report(app, notices);
}

/// `resume` without the app: the notice for each keybind Windows didn't give back. With nothing
/// paused it does nothing (the page resumes on every mount).
pub(crate) fn resume_in(keys: &mut Hotkeys) -> Notices {
    lost_notices(keys.resume())
}

/// Each keybind lost on a resume gets its own notice. The notice and the log name the keybind by
/// its action, never its combo (the Operator's review); the settings keep the user's combo.
fn lost_notices(lost: Vec<(HotkeyId, anyhow::Error)>) -> Notices {
    lost.into_iter()
        .map(|(id, _)| {
            let action = id.action();
            log::error!("{action}: the keybind is lost after the capture");
            let detail = format!("The {action} keybind is off: another app may hold it now.");
            let notice = Notice::new(notice_code(id), notice_source(id)).with_detail(detail);
            (id, Some(notice))
        })
        .collect()
}

/// Registers each `LIVE` action's stored binding (the default if none) in a new registry kept in
/// `DictationState` for later changes, and reports refusals. Returns the presses.
pub(crate) fn start(app: &AppHandle) -> Receiver<HotkeyId> {
    let state = app.state::<DictationState>();
    let mut slot = lock(&state.keys);
    let binds = app
        .state::<crate::store::StoreState>()
        .0
        .get()
        .and_then(|db| crate::ipc::settings::keybinds_of(db).ok())
        .unwrap_or_default();
    let mut keys = Hotkeys::new();
    let notices = LIVE
        .iter()
        .map(|&id| {
            (
                id,
                apply(&mut keys, id, None, &binding_of(&binds, id)).notice,
            )
        })
        .collect();
    report(app, notices);
    let presses = keys.events();
    *slot = Some(keys);
    presses
}

/// Raises each action's notice, or clears it when that action has a keybind. Each action has its
/// own notice slot.
fn report(app: &AppHandle, notices: Notices) {
    for (id, notice) in notices {
        match notice {
            Some(n) => notices::raise(app, n),
            None => notices::clear_matching(app, notice_source(id), Some(notice_code(id))),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::hotkey::fake::{fake, FakeOs};
    use std::sync::Arc;

    const D: HotkeyId = HotkeyId::Dictation;
    const A: HotkeyId = HotkeyId::Agent;
    const M: HotkeyId = HotkeyId::Meeting;
    const F: HotkeyId = HotkeyId::Flag;

    fn combo(s: &str) -> Combo {
        Combo::parse(s).unwrap()
    }

    /// t6-20: the combo another app holds (Ctrl+Alt+Space on the user's PC) gives the user a
    /// notice naming it, instead of only a log line.
    #[test]
    fn a_refused_keybind_gives_the_notice() {
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+space");
        let a = apply(&mut keys, D, None, "ctrl+alt+space");
        let n = a.notice.expect("a notice");
        assert_eq!(
            (n.code, n.source, n.level),
            (
                NoticeCode::KeybindUnavailable,
                NoticeSource::Keybind,
                crate::notices::NoticeLevel::Error
            )
        );
        let detail = n.detail.unwrap();
        assert!(detail.contains("ctrl+alt+space"), "{detail}");
        assert!(detail.contains("another app"), "{detail}");
        assert_eq!(a.refused, None, "the start refuses nothing");
        assert_eq!(keys.combo(D), None);
    }

    /// t6-31: a refused agent key gives the agent's own notice; dictation's key still works.
    #[test]
    fn a_refused_agent_key_gives_its_own_notice() {
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+a");
        assert_eq!(apply(&mut keys, D, None, "ctrl+alt+d").notice, None);
        let n = apply(&mut keys, A, None, "ctrl+alt+a")
            .notice
            .expect("a notice");
        assert_eq!(
            (n.code, n.source),
            (
                NoticeCode::AgentKeybindUnavailable,
                NoticeSource::AgentKeybind
            )
        );
        assert!(n.detail.unwrap().contains("ctrl+alt+a"));
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+d")));
        assert_eq!(keys.combo(A), None);
    }

    /// VB t6-31-be L2: every key refused at start gives its own notice in its own slot, so
    /// dictation's decision-55 notice is never replaced by another key's
    /// (`notices::both_keybind_notices_are_kept`; t7-meeting-keys adds the meeting and flag keys).
    #[test]
    fn both_keys_refused_at_start_keep_both_notices() {
        let (mut keys, os, _press) = fake();
        for id in LIVE {
            os.lock().unwrap().take(id.default_binding());
        }
        let notices: Vec<Notice> = LIVE
            .iter()
            .map(|&id| {
                let binding = id.default_binding();
                apply(&mut keys, id, None, binding)
                    .notice
                    .expect("a notice")
            })
            .collect();
        assert_eq!(
            notices
                .iter()
                .map(|n| (n.code, n.source))
                .collect::<Vec<_>>(),
            vec![
                (NoticeCode::KeybindUnavailable, NoticeSource::Keybind),
                (
                    NoticeCode::AgentKeybindUnavailable,
                    NoticeSource::AgentKeybind
                ),
                (
                    NoticeCode::MeetingKeybindUnavailable,
                    NoticeSource::MeetingKeybind
                ),
                (
                    NoticeCode::FlagKeybindUnavailable,
                    NoticeSource::FlagKeybind
                ),
            ]
        );
    }

    /// A change registers the new combo at once and lets the old one go; no restart.
    #[test]
    fn a_change_re_registers_live() {
        let (mut keys, os, _press) = fake();
        assert_eq!(apply(&mut keys, D, None, "ctrl+alt+space").notice, None);
        let a = apply(&mut keys, D, Some("ctrl+alt+space"), "alt+w");
        assert_eq!(
            a,
            Applied {
                notice: None,
                refused: None
            }
        );
        assert_eq!(os.lock().unwrap().held.get(&D), Some(&combo("alt+w")));
        assert_eq!(keys.combo(D), Some(combo("alt+w")));
    }

    /// A change to a combo Windows refuses is refused with the reason; dictation keeps the old
    /// combo, so there is no notice (dictation still works).
    #[test]
    fn a_refused_change_keeps_the_old_keybind() {
        let (mut keys, os, _press) = fake();
        apply(&mut keys, D, None, "alt+w");
        os.lock().unwrap().take("ctrl+alt+x");
        let a = apply(&mut keys, D, Some("alt+w"), "ctrl+alt+x");
        let why = a.refused.expect("refused");
        assert!(why.contains("ctrl+alt+x"), "{why}");
        assert_eq!(a.notice, None);
        assert_eq!(os.lock().unwrap().held.get(&D), Some(&combo("alt+w")));
        // A binding that isn't a combo is refused the same way.
        let a = apply(&mut keys, D, Some("alt+w"), "ctrl+a+b");
        assert!(a.refused.is_some());
        assert_eq!(keys.combo(D), Some(combo("alt+w")));
    }

    /// The notice from the start clears once the user picks a free combo, or once the other app
    /// lets go and the same combo is saved again.
    #[test]
    fn a_working_keybind_clears_the_notice() {
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+space");
        assert!(apply(&mut keys, D, None, "ctrl+alt+space").notice.is_some());
        assert_eq!(
            apply(&mut keys, D, Some("ctrl+alt+space"), "alt+w"),
            Applied {
                notice: None,
                refused: None
            }
        );

        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+space");
        apply(&mut keys, D, None, "ctrl+alt+space");
        os.lock().unwrap().free("ctrl+alt+space");
        let a = apply(&mut keys, D, Some("ctrl+alt+space"), "Ctrl+Alt+Space");
        assert_eq!(a.notice, None);
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+space")));
    }

    /// While dictation has no keybind, saving the other actions isn't refused (dictation's binding
    /// didn't change), and the notice stays; a refused change keeps it too, naming both combos.
    #[test]
    fn with_no_keybind_the_notice_stays() {
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+space");
        apply(&mut keys, D, None, "ctrl+alt+space");
        let a = apply(&mut keys, D, Some("ctrl+alt+space"), "ctrl+alt+space");
        assert_eq!(a.refused, None);
        assert!(a.notice.is_some());

        os.lock().unwrap().take("ctrl+alt+x");
        let a = apply(&mut keys, D, Some("ctrl+alt+space"), "ctrl+alt+x");
        assert!(a.refused.is_some());
        let detail = a.notice.expect("still no keybind").detail.unwrap();
        assert!(
            detail.contains("ctrl+alt+space") && detail.contains("ctrl+alt+x"),
            "{detail}"
        );
    }

    /// The settings change stores only a combo that registered; a failed store puts the old combo
    /// back; with no registry (a test instance) it only stores.
    #[test]
    fn a_change_stores_only_what_registered() {
        let (mut keys, os, _press) = fake();
        apply(&mut keys, D, None, "alt+w");
        os.lock().unwrap().take("ctrl+alt+x");
        let mut stored = false;
        let (r, n) = change_in(Some(&mut keys), &[(D, "alt+w", "ctrl+alt+x")], || {
            stored = true;
            Ok(())
        });
        assert!(r.is_err() && !stored);
        assert_eq!(n, vec![(D, None)]);

        let (r, n) = change_in(Some(&mut keys), &[(D, "alt+w", "ctrl+alt+q")], || {
            Err("the database is not open".into())
        });
        assert_eq!(r, Err("the database is not open".to_string()));
        assert_eq!(n, vec![(D, None)]);
        assert_eq!(keys.combo(D), Some(combo("alt+w")));

        let (r, n) = change_in(Some(&mut keys), &[(D, "alt+w", "ctrl+alt+q")], || Ok(()));
        assert_eq!((r, n), (Ok(()), vec![(D, None)]));
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+q")));

        let mut stored = false;
        let (r, _) = change_in(None, &[(D, "alt+w", "ctrl+alt+x")], || {
            stored = true;
            Ok(())
        });
        assert!(r.is_ok() && stored, "a test instance only stores");
    }

    /// t6-31 (the CoS's ruling): the agent key changes live like dictation's. A save that changes
    /// both registers both; a refused agent key puts dictation's change back too, and nothing is
    /// stored, so the two keys never end up half-saved.
    #[test]
    fn the_agent_key_changes_live_with_dictation() {
        let (mut keys, os, _press) = fake();
        apply(&mut keys, D, None, "ctrl+alt+d");
        apply(&mut keys, A, None, "ctrl+alt+a");
        let (r, n) = change_in(
            Some(&mut keys),
            &[(D, "ctrl+alt+d", "alt+w"), (A, "ctrl+alt+a", "ctrl+alt+g")],
            || Ok(()),
        );
        assert_eq!((r, n), (Ok(()), vec![(D, None), (A, None)]));
        assert_eq!(keys.combo(A), Some(combo("ctrl+alt+g")));
        assert_eq!(os.lock().unwrap().held.get(&A), Some(&combo("ctrl+alt+g")));

        os.lock().unwrap().take("ctrl+alt+x");
        let mut stored = false;
        let (r, _) = change_in(
            Some(&mut keys),
            &[(D, "alt+w", "ctrl+alt+q"), (A, "ctrl+alt+g", "ctrl+alt+x")],
            || {
                stored = true;
                Ok(())
            },
        );
        let why = r.expect_err("refused");
        assert!(why.contains("ctrl+alt+x"), "{why}");
        assert!(!stored);
        assert_eq!(keys.combo(D), Some(combo("alt+w")), "dictation put back");
        assert_eq!(
            keys.combo(A),
            Some(combo("ctrl+alt+g")),
            "the agent keeps its key"
        );
    }

    /// The CoS (t6-31) left a one-save swap as a follow-up; Reset needs it (VB batch 5). Every key a
    /// save moves lets its combo go first, so two keys swap in one save. A combo held by a key the
    /// save doesn't move is still refused, saying what to do; nothing is stored and both keep theirs.
    #[test]
    fn a_one_save_swap_works_and_a_held_combo_says_what_to_do() {
        let (mut keys, _os, _press) = fake();
        apply(&mut keys, D, None, "ctrl+alt+d");
        apply(&mut keys, A, None, "ctrl+alt+a");
        let (r, n) = change_in(
            Some(&mut keys),
            &[
                (D, "ctrl+alt+d", "ctrl+alt+a"),
                (A, "ctrl+alt+a", "ctrl+alt+d"),
            ],
            || Ok(()),
        );
        assert_eq!((r, n), (Ok(()), vec![(D, None), (A, None)]));
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+a")));
        assert_eq!(keys.combo(A), Some(combo("ctrl+alt+d")));

        let mut stored = false;
        let (r, _) = change_in(
            Some(&mut keys),
            &[
                (D, "ctrl+alt+a", "ctrl+alt+d"),
                (A, "ctrl+alt+d", "ctrl+alt+d"),
            ],
            || {
                stored = true;
                Ok(())
            },
        );
        assert_eq!(
            r,
            Err("ctrl+alt+d is used by Tellwright's agent key. Change that one first, then save again."
                .to_string())
        );
        assert!(!stored);
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+a")));
        assert_eq!(keys.combo(A), Some(combo("ctrl+alt+d")));
    }

    /// The four keys as the page's Reset sends them: every action back to its default.
    fn reset<'a>(now: &'a [(HotkeyId, &'a str)]) -> Vec<(HotkeyId, &'a str, &'static str)> {
        now.iter()
            .map(|&(id, old)| (id, old, id.default_binding()))
            .collect()
    }

    fn start_with_defaults() -> (Hotkeys, Arc<Mutex<FakeOs>>) {
        let (mut keys, os, _press) = fake();
        for id in LIVE {
            assert_eq!(
                apply(&mut keys, id, None, id.default_binding()).notice,
                None
            );
        }
        (keys, os)
    }

    /// One save that moves one key, as the page's Change does.
    fn moved(keys: &mut Hotkeys, id: HotkeyId, old: &str, new: &str) {
        let (r, _) = change_in(Some(keys), &[(id, old, new)], || Ok(()));
        assert_eq!(r, Ok(()), "{id:?} to {new}");
    }

    /// VB batch 5: after chained moves (dictation off its default, then the agent onto it), Reset
    /// used to be refused, because dictation came first and its default was still the agent's.
    /// Reset now puts every key back on its default, whatever the order of the moves.
    #[test]
    fn reset_after_chained_moves_puts_every_default_back() {
        let (mut keys, _os) = start_with_defaults();
        moved(&mut keys, D, "ctrl+alt+d", "ctrl+alt+g");
        moved(&mut keys, A, "ctrl+alt+a", "ctrl+alt+d");
        moved(&mut keys, M, "ctrl+alt+shift+m", "ctrl+alt+a");

        let now = [
            (D, "ctrl+alt+g"),
            (A, "ctrl+alt+d"),
            (M, "ctrl+alt+a"),
            (F, "ctrl+alt+f"),
        ];
        let mut stored = false;
        let (r, n) = change_in(Some(&mut keys), &reset(&now), || {
            stored = true;
            Ok(())
        });
        assert_eq!(r, Ok(()));
        assert!(stored);
        assert_eq!(n, vec![(D, None), (A, None), (M, None), (F, None)]);
        for id in LIVE {
            assert_eq!(keys.combo(id), Some(id.default_combo()), "{id:?}");
        }
    }

    /// The same after the keys went round in a circle (dictation on the agent's default and the
    /// agent on dictation's): no order of single moves gets out of it, so Reset must.
    #[test]
    fn reset_after_a_circle_of_moves_puts_every_default_back() {
        let (mut keys, os) = start_with_defaults();
        moved(&mut keys, D, "ctrl+alt+d", "ctrl+alt+g");
        moved(&mut keys, A, "ctrl+alt+a", "ctrl+alt+d");
        moved(&mut keys, D, "ctrl+alt+g", "ctrl+alt+a");
        let now = [
            (D, "ctrl+alt+a"),
            (A, "ctrl+alt+d"),
            (M, "ctrl+alt+shift+m"),
            (F, "ctrl+alt+f"),
        ];
        let (r, _) = change_in(Some(&mut keys), &reset(&now), || Ok(()));
        assert_eq!(r, Ok(()));
        for id in LIVE {
            assert_eq!(keys.combo(id), Some(id.default_combo()), "{id:?}");
            let held = os.lock().unwrap().held.get(&id).copied();
            assert_eq!(held, Some(id.default_combo()), "{id:?}");
        }
    }

    /// d209 (the one-save swap is a Medium path now): a save that moves three keys fails partway.
    /// Dictation is already on its new combo when another app holds the agent's new combo, and the
    /// meeting key, let go for the save, hasn't moved yet. Meanwhile another app took dictation's
    /// old combo. (a) Every moved key that can go back is back on its old combo, in the registry
    /// and in Windows. (b) The key that can't is off, and its own notice says so, naming the combo.
    /// (c) Nothing is stored, so what is stored matches what is held: each key holds its stored
    /// combo, or is off with its notice (the start's model: a key the user set is never replaced).
    #[test]
    fn a_save_that_fails_partway_puts_the_moved_keys_back_or_says_which_is_off() {
        let (mut keys, os) = start_with_defaults();
        os.lock().unwrap().take("ctrl+alt+h");
        os.lock().unwrap().take("ctrl+alt+d");
        let before = [
            (D, "ctrl+alt+d"),
            (A, "ctrl+alt+a"),
            (M, "ctrl+alt+shift+m"),
            (F, "ctrl+alt+f"),
        ];
        let mut stored = before.to_vec();
        let (r, n) = change_in(
            Some(&mut keys),
            &[
                (D, "ctrl+alt+d", "ctrl+alt+g"),
                (A, "ctrl+alt+a", "ctrl+alt+h"),
                (M, "ctrl+alt+shift+m", "ctrl+alt+j"),
                (F, "ctrl+alt+f", "ctrl+alt+f"),
            ],
            || {
                stored = vec![
                    (D, "ctrl+alt+g"),
                    (A, "ctrl+alt+h"),
                    (M, "ctrl+alt+j"),
                    (F, "ctrl+alt+f"),
                ];
                Ok(())
            },
        );
        let why = r.expect_err("d209: the save is refused");
        assert!(why.contains("ctrl+alt+h"), "{why}");

        // (a) The agent and meeting keys are back where they were.
        for (id, old) in [(A, "ctrl+alt+a"), (M, "ctrl+alt+shift+m")] {
            assert_eq!(
                keys.combo(id),
                Some(combo(old)),
                "d209 (a): {id:?} is back on its old combo"
            );
            let held = os.lock().unwrap().held.get(&id).copied();
            assert_eq!(
                held,
                Some(combo(old)),
                "d209 (a): Windows holds {id:?}'s old combo"
            );
        }
        // (b) Dictation's old combo is gone: it is off, and its own notice names the combo.
        assert_eq!(keys.combo(D), None, "d209 (b): dictation holds nothing");
        assert!(!os.lock().unwrap().held.contains_key(&D));
        let notice = n
            .iter()
            .find(|(id, _)| *id == D)
            .and_then(|(_, notice)| notice.as_ref())
            .unwrap_or_else(|| panic!("d209 (b): no notice says dictation is off: {n:?}"));
        assert_eq!(
            (notice.code, notice.source),
            (NoticeCode::KeybindUnavailable, NoticeSource::Keybind),
            "d209 (b): dictation's own notice"
        );
        let detail = notice.detail.as_deref().unwrap_or_default();
        assert!(detail.contains("ctrl+alt+d"), "d209 (b): {detail}");
        assert!(
            n.iter().all(|(id, notice)| *id == D || notice.is_none()),
            "d209 (b): only dictation is off: {n:?}"
        );
        // (c) Nothing was stored; every key holds its stored combo, or is off with its notice.
        assert_eq!(stored, before.to_vec(), "d209 (c): nothing is stored");
        for (id, binding) in stored {
            let off = n.iter().any(|(i, notice)| *i == id && notice.is_some());
            assert!(
                keys.combo(id) == Some(combo(binding)) || (keys.combo(id).is_none() && off),
                "d209 (c): {id:?} is stored on {binding} but holds {:?}",
                keys.combo(id)
            );
        }
    }

    /// A Reset Windows refuses (another app took a default meanwhile) stores nothing and puts every
    /// key back on the combo it had, so no key is left without one.
    #[test]
    fn a_refused_reset_puts_every_key_back() {
        let (mut keys, os) = start_with_defaults();
        moved(&mut keys, D, "ctrl+alt+d", "ctrl+alt+g");
        moved(&mut keys, A, "ctrl+alt+a", "ctrl+alt+d");
        os.lock().unwrap().take("ctrl+alt+a");
        let now = [
            (D, "ctrl+alt+g"),
            (A, "ctrl+alt+d"),
            (M, "ctrl+alt+shift+m"),
            (F, "ctrl+alt+f"),
        ];
        let mut stored = false;
        let (r, n) = change_in(Some(&mut keys), &reset(&now), || {
            stored = true;
            Ok(())
        });
        let why = r.expect_err("refused");
        assert!(why.contains("ctrl+alt+a"), "{why}");
        assert!(!stored);
        assert!(n.iter().all(|(_, notice)| notice.is_none()), "{n:?}");
        for (id, was) in now {
            assert_eq!(keys.combo(id), Some(combo(was)), "{id:?}");
            let held = os.lock().unwrap().held.get(&id).copied();
            assert_eq!(held, Some(combo(was)), "{id:?}");
        }
    }

    /// VB batch 5: a save made while the page captures a combo (the keys paused) is checked and
    /// stored, and its combo is held once the capture ends; a key another app took during the
    /// capture gets its own notice when the keys come back.
    #[test]
    fn a_save_during_the_capture_registers_on_resume() {
        let (mut keys, os) = start_with_defaults();
        keys.pause();
        moved(&mut keys, D, "ctrl+alt+d", "ctrl+alt+g");
        assert!(os.lock().unwrap().held.is_empty());
        os.lock().unwrap().take("ctrl+alt+f");
        let n = resume_in(&mut keys);
        assert_eq!(n.len(), 1, "{n:?}");
        let (id, notice) = &n[0];
        let notice = notice.as_ref().expect("a notice");
        assert_eq!(*id, F);
        assert_eq!(
            (notice.code, notice.source),
            (
                NoticeCode::FlagKeybindUnavailable,
                NoticeSource::FlagKeybind
            )
        );
        let detail = notice.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("flag keybind"),
            "names the action: {detail}"
        );
        assert!(!detail.contains("ctrl+alt+f"), "names no combo: {detail}");
        let held = os.lock().unwrap().held.get(&D).copied();
        assert_eq!(held, Some(combo("ctrl+alt+g")));
        assert_eq!(keys.combo(F), None);
    }

    /// The Operator's reload fix, condition 2: if the page never resumes (it reloaded mid-capture),
    /// the pause expires after 60 s through the same resume as `resume_all_bindings`: every combo
    /// is taken back, and one another app took meanwhile gets its own notice. An expiry for an
    /// older pause does nothing.
    #[test]
    fn a_pause_expires_through_the_same_resume() {
        assert_eq!(PAUSE_LIMIT, std::time::Duration::from_secs(60));
        let (mut keys, os) = start_with_defaults();
        let old = keys.pause();
        assert!(resume_in(&mut keys).is_empty());
        let now = keys.pause();
        assert_eq!(expire_in(&mut keys, old), None, "an old timer ends nothing");
        assert!(os.lock().unwrap().held.is_empty(), "still paused");
        os.lock().unwrap().take("ctrl+alt+f");
        let n = expire_in(&mut keys, now).expect("the pause expired");
        assert_eq!(n.len(), 1, "{n:?}");
        let (id, notice) = &n[0];
        let notice = notice.as_ref().expect("a notice");
        assert_eq!(*id, F);
        assert_eq!(
            (notice.code, notice.source),
            (
                NoticeCode::FlagKeybindUnavailable,
                NoticeSource::FlagKeybind
            )
        );
        let detail = notice.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("flag keybind"),
            "names the action: {detail}"
        );
        assert!(!detail.contains("ctrl+alt+f"), "names no combo: {detail}");
        let held = os.lock().unwrap().held.get(&D).copied();
        assert_eq!(held, Some(combo("ctrl+alt+d")));
        assert_eq!(expire_in(&mut keys, now), None, "once only");
    }

    /// Condition 3: the page resumes on every mount; with nothing paused that changes nothing (no
    /// re-register, no notice). Another app holding dictation's combo shows a re-register would
    /// have lost it.
    #[test]
    fn a_resume_with_nothing_paused_changes_nothing() {
        let (mut keys, os) = start_with_defaults();
        os.lock().unwrap().take("ctrl+alt+d");
        assert!(resume_in(&mut keys).is_empty());
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+d")));
        assert_eq!(expire_in(&mut keys, 0), None);
        for id in LIVE {
            assert_eq!(keys.combo(id), Some(id.default_combo()), "{id:?}");
        }
    }

    /// The Operator's condition 3: a resume whose register fails (another app took the combo) still
    /// ends the pause, by resume or by expiry, so nothing stays paused: the next save registers at
    /// once and a later expiry has nothing to do. The lost key is off with its notice; a save tries
    /// it again.
    #[test]
    fn a_failed_resume_still_ends_the_pause() {
        for by_expiry in [false, true] {
            let (mut keys, os) = start_with_defaults();
            let generation = keys.pause();
            os.lock().unwrap().take("ctrl+alt+a");
            let n = if by_expiry {
                expire_in(&mut keys, generation).expect("expired")
            } else {
                resume_in(&mut keys)
            };
            assert_eq!(n.len(), 1, "{n:?}");
            assert_eq!(n[0].0, A);
            assert_eq!(keys.combo(A), None);
            assert_eq!(
                expire_in(&mut keys, generation),
                None,
                "not paused any more"
            );
            moved(&mut keys, D, "ctrl+alt+d", "ctrl+alt+g");
            let held = os.lock().unwrap().held.get(&D).copied();
            assert_eq!(
                held,
                Some(combo("ctrl+alt+g")),
                "a save after it is held at once"
            );
            os.lock().unwrap().free("ctrl+alt+a");
            let again = [(A, "ctrl+alt+a", "ctrl+alt+a")];
            let (r, n) = change_in(Some(&mut keys), &again, || Ok(()));
            assert_eq!(
                (r, n),
                (Ok(()), vec![(A, None)]),
                "a save tries the lost key again"
            );
            assert_eq!(keys.combo(A), Some(combo("ctrl+alt+a")));
        }
    }

    /// A key the user set is read as set; a missing one is the default (never replaced).
    #[test]
    fn bindings_come_from_the_stored_list() {
        let binds = vec![Keybind {
            action: "agent".into(),
            binding: "alt+q".into(),
        }];
        assert_eq!(binding_of(&binds, A), "alt+q");
        assert_eq!(binding_of(&binds, D), D.default_binding());
    }

    /// t7-meeting-keys (VB L1 on t7-followups): a meeting or flag key Windows refuses gives its own
    /// notice naming the combo; the other keys keep working.
    #[test]
    fn refused_meeting_and_flag_keys_give_their_own_notices() {
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+shift+m");
        os.lock().unwrap().take("ctrl+alt+f");
        assert_eq!(apply(&mut keys, D, None, "ctrl+alt+d").notice, None);
        let m = apply(&mut keys, M, None, "ctrl+alt+shift+m")
            .notice
            .expect("a notice");
        let f = apply(&mut keys, F, None, "ctrl+alt+f")
            .notice
            .expect("a notice");
        assert_eq!(
            (m.code, m.source),
            (
                NoticeCode::MeetingKeybindUnavailable,
                NoticeSource::MeetingKeybind
            )
        );
        assert_eq!(
            (f.code, f.source),
            (
                NoticeCode::FlagKeybindUnavailable,
                NoticeSource::FlagKeybind
            )
        );
        assert!(m.detail.unwrap().contains("ctrl+alt+shift+m"));
        assert!(f.detail.unwrap().contains("ctrl+alt+f"));
        assert_eq!(keys.combo(D), Some(combo("ctrl+alt+d")));
    }

    /// t7-meeting-keys (VB L2): the meeting and flag keys are in the one registry, so they register
    /// at start and a change applies at once, without a restart; a working key clears its notice.
    #[test]
    fn the_meeting_and_flag_keys_change_live() {
        assert_eq!(LIVE, [D, A, M, F]);
        let (mut keys, os, _press) = fake();
        os.lock().unwrap().take("ctrl+alt+f");
        apply(&mut keys, M, None, "ctrl+alt+shift+m");
        assert!(apply(&mut keys, F, None, "ctrl+alt+f").notice.is_some());
        let (r, n) = change_in(
            Some(&mut keys),
            &[
                (M, "ctrl+alt+shift+m", "ctrl+shift+k"),
                (F, "ctrl+alt+f", "ctrl+shift+j"),
            ],
            || Ok(()),
        );
        assert_eq!((r, n), (Ok(()), vec![(M, None), (F, None)]));
        assert_eq!(
            os.lock().unwrap().held.get(&M),
            Some(&combo("ctrl+shift+k"))
        );
        assert_eq!(keys.combo(F), Some(combo("ctrl+shift+j")));
    }
}
