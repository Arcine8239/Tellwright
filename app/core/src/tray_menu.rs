//! The tray's icon, tooltip and menu as plain data (docs/design/tray.md). Pure, so
//! every state is unit-tested; `tray.rs` turns it into the native menu and loads the icon.

use crate::notices::NoticeCode;
use crate::workmode::WmState;

/// Everything the tray shows depends on this.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayView {
    pub work: WmState,
    pub listening: bool,
    pub drafting: bool,
    /// Minutes since meeting notes started, while they run.
    pub meeting_mins: Option<u64>,
    /// Agent requests waiting for the user's OK.
    pub agent_waiting: u32,
    pub agent_busy: bool,
    /// t6-30: the agent's line while a scheduled job runs with work mode off ("Running your scheduled
    /// job: <name>", or waiting for the user's OK).
    pub agent_note: Option<String>,
    /// t6-31-be §C: the agent's badge, the same count the UI shows: ended jobs not opened since
    /// (cancelled ones aside), jobs paused at their cost limit, and the requests waiting
    /// (Agent AI's `AgentState::badge`, also the State event's badge).
    pub agent_attention: u32,
    /// The newest notice, if any.
    pub notice: Option<NoticeCode>,
    /// vc-hunt-M3: a meeting error the user hasn't seen yet (a failed summary, or a start or stop
    /// that failed), shown whichever tab is open, or none.
    pub meeting_error: bool,
    /// When the idle timer will turn work mode off, already formatted ("3:40 pm"); `None` is never.
    pub off_at: Option<String>,
    pub can_copy_last: bool,
    /// The user's keybinds in settings form (`ctrl+alt+space`).
    pub keys: Keys,
    /// Input devices `(id, name)`, the one in use (`None`: Windows default) and the default's name.
    pub mics: Vec<(String, String)>,
    pub mic: Option<String>,
    pub default_mic: Option<String>,
    /// The user keeps their last dictations for 7 days (Settings' switch; decision 67 as ruled).
    pub keep_dictations: bool,
}

/// KD-L1: the tray line while dictations are kept. It only turns keeping off; the tray never turns
/// it on.
pub const KEEP_DICTATIONS_OFF: &str = "keep_dictations_off";

/// vc-hunt-M3: the tray line for a meeting error; it opens the Meetings tab.
pub const MEETING_ERROR: &str = "meeting_error";

/// vc-hunt-M3: the meeting error's line, its title in the tooltip.
const MEETING_ERROR_LABEL: &str = "Meeting notes had a problem. More…";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub dictation: String,
    pub meeting: String,
    pub agent: String,
    pub flag: String,
}

impl Default for Keys {
    fn default() -> Self {
        // From `DEFAULT_KEYBINDS`, the one place the defaults live (t6-20).
        use crate::input::hotkey::HotkeyId;
        Keys {
            dictation: HotkeyId::Dictation.default_binding().into(),
            meeting: HotkeyId::Meeting.default_binding().into(),
            agent: HotkeyId::Agent.default_binding().into(),
            flag: HotkeyId::Flag.default_binding().into(),
        }
    }
}

/// The corner mark on the icon. When several apply, the first of these wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Error,
    Listening,
    Drafting,
    Meeting,
    Agent,
    None,
}

/// One menu line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Entry {
        id: &'static str,
        label: String,
        enabled: bool,
        /// Shown at the right, as Windows shows accelerators (`Ctrl+Alt+Space`).
        accel: Option<String>,
    },
    Separator,
    /// The microphone submenu: `(id, label, checked)`; the id is `mic:<device id>` or `mic:default`.
    Microphones(Vec<(String, String, bool)>),
}

fn entry(id: &'static str, label: impl Into<String>) -> Item {
    Item::Entry {
        id,
        label: label.into(),
        enabled: true,
        accel: None,
    }
}

fn info(id: &'static str, label: impl Into<String>) -> Item {
    Item::Entry {
        id,
        label: label.into(),
        enabled: false,
        accel: None,
    }
}

fn with_key(id: &'static str, label: &str, key: &str) -> Item {
    Item::Entry {
        id,
        label: label.into(),
        enabled: true,
        accel: Some(display_key(key)),
    }
}

/// `ctrl+alt+space` as Windows shows it: `Ctrl+Alt+Space`.
pub fn display_key(key: &str) -> String {
    key.split('+')
        .map(|p| {
            let p = p.trim();
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The menu line for a notice ("Fix…" opens the fix, "More…" opens Whisper on it), or `None`
/// for notices the tray doesn't show (file transcription, no model selected).
pub fn notice_label(code: NoticeCode) -> Option<&'static str> {
    Some(match code {
        NoticeCode::NoMicrophone => "No microphone found. Fix…",
        NoticeCode::MicrophoneSilent => "The microphone is silent. Fix…",
        NoticeCode::MicPermissionDenied => "Windows is blocking the microphone. Fix…",
        NoticeCode::ModelLoadFailed => "A model didn't load. Fix…",
        NoticeCode::PasteFailed | NoticeCode::PasteBlockedElevated => {
            "Couldn't type into that app. More…"
        }
        NoticeCode::TranscriptionFailed | NoticeCode::RecordingFailed => {
            "Dictation stopped working. More…"
        }
        NoticeCode::PostProcessFailed => "The draft couldn't be tidied. More…",
        NoticeCode::KeybindUnavailable => "The dictation keybind is taken. Fix…",
        NoticeCode::AgentKeybindUnavailable => "The agent keybind is taken. Fix…",
        NoticeCode::MeetingKeybindUnavailable => "The meeting keybind is taken. Fix…",
        NoticeCode::FlagKeybindUnavailable => "The flag keybind is taken. Fix…",
        NoticeCode::MicrophoneNotFound => "Your microphone wasn't found. Fix…",
        NoticeCode::AccuracyModelMissing => "The accuracy model couldn't be loaded. More…",
        // d197: shown in the tray too, so it waits there while the main window is closed.
        NoticeCode::WriteFailed => "A change wasn't saved. More…",
        // d198: a cold start's dictation used the defaults.
        NoticeCode::WordsNotLoaded => "A dictation used the default mode. More…",
        // d200: shown once; in the tray too, so it waits there while the main window is closed.
        NoticeCode::PortableHostMeetings => "Meetings found in this PC's Whisper folder. More…",
        // d202: an error, so the tray shows it while the main window is closed.
        NoticeCode::PortableNotesUnwritable => "Meeting notes can't be saved. Fix…",
        // vb-snapL3-L1: the store's loads keep failing.
        NoticeCode::WordsLoadFailing => "Your words and modes can't be loaded. More…",
        // vb-hunt-d-M5: the user's clipboard wasn't put back after a paste.
        NoticeCode::ClipboardNotRestored => "Your clipboard wasn't put back. More…",
        // d205: a repair at load that reset settings.
        NoticeCode::SettingsRepaired => "Some settings were reset. Check…",
        // d217/d225: corrections learned on their own were paused; the notice opens Your words.
        NoticeCode::LearnedWordsPaused => "Learned corrections paused. More…",
        NoticeCode::SpeechOnThisPc => "Speech runs on this PC now. More…",
        NoticeCode::FileTranscriptionFailed | NoticeCode::FilePostProcessFailed => return None,
    })
}

/// The main window's page a tray item opens (audit gaps 2 and 3): Open Whisper the dashboard,
/// Settings its first page, a model notice Dictation › "Models and work mode" ("dictation/models":
/// the speech and text models with their load state), a keybind Windows refused Dictation ›
/// Keybinds (t6-20), any other notice the dashboard. `None`:
/// not a main-window item, or a notice whose fix is a Windows page (`notice_target`).
pub fn main_section(id: &str, notice: Option<NoticeCode>) -> Option<&'static str> {
    match id {
        "open" => Some("dashboard"),
        "settings" => Some("general"),
        MEETING_ERROR => Some("meetings"),
        "notice" => match notice {
            Some(code) if notice_target(code).is_some() => None,
            Some(NoticeCode::ModelLoadFailed | NoticeCode::AccuracyModelMissing) => {
                Some("dictation/models")
            }
            Some(
                NoticeCode::KeybindUnavailable
                | NoticeCode::AgentKeybindUnavailable
                | NoticeCode::MeetingKeybindUnavailable
                | NoticeCode::FlagKeybindUnavailable,
            ) => Some("dictation/keybinds"),
            // t6-23: the microphone is picked in Settings › General. d205: a repair that reset
            // settings opens Settings.
            Some(NoticeCode::MicrophoneNotFound | NoticeCode::SettingsRepaired) => Some("general"),
            _ => Some("dashboard"),
        },
        _ => None,
    }
}

/// Whether Windows' short-time pattern (`sShortTime`, "h:mm tt" or "HH:mm") is a 24-hour clock.
pub fn uses_24h(short_time: &str) -> bool {
    short_time.contains('H')
}

/// A clock time as the user's Windows short-time pattern shows it (audit gap 6): 12 or 24 hours,
/// and the hour padded only where the pattern doubles it ("HH:mm" 09:05, "H:mm" 9:05, "h:mm tt"
/// 9:05 am, "hh:mm tt" 09:05 am; t6-vf-212).
pub fn clock(t: chrono::NaiveTime, short_time: &str) -> String {
    let format = match (
        uses_24h(short_time),
        short_time.contains("HH") || short_time.contains("hh"),
    ) {
        (true, true) => "%H:%M",
        (true, false) => "%-H:%M",
        (false, true) => "%I:%M %P",
        (false, false) => "%-I:%M %P",
    };
    t.format(format).to_string()
}

/// Where a notice's line leads: a Windows settings page for the microphone, else Whisper itself.
pub fn notice_target(code: NoticeCode) -> Option<&'static str> {
    match code {
        NoticeCode::MicPermissionDenied => Some("ms-settings:privacy-microphone"),
        NoticeCode::NoMicrophone | NoticeCode::MicrophoneSilent => Some("ms-settings:sound"),
        _ => None,
    }
}

fn shown_notice(v: &TrayView) -> Option<(NoticeCode, &'static str)> {
    v.notice.and_then(|c| notice_label(c).map(|l| (c, l)))
}

pub fn mark(v: &TrayView) -> Mark {
    let on = v.work != WmState::Off;
    // vc-hunt-M3: a meeting error is marked as a notice is.
    if shown_notice(v).is_some() || v.meeting_error {
        Mark::Error
    } else if on && v.listening {
        Mark::Listening
    } else if on && v.drafting {
        Mark::Drafting
    } else if v.meeting_mins.is_some() {
        // vc-hunt-H3: a live recording is marked whatever work mode is set to.
        Mark::Meeting
    } else if on && (v.agent_waiting > 0 || v.agent_attention > 0) {
        Mark::Agent
    } else {
        Mark::None
    }
}

/// The icon file's stem in `resources/tray/<theme>/`: `<fill>-<mark>`.
pub fn icon_stem(v: &TrayView) -> String {
    let fill = match v.work {
        WmState::Off => "off",
        WmState::Loading => "loading",
        WmState::On => "on",
    };
    let mark = match mark(v) {
        Mark::Error => "error",
        Mark::Listening => "listening",
        Mark::Drafting => "drafting",
        Mark::Meeting => "meeting",
        Mark::Agent => "agent",
        Mark::None => "none",
    };
    format!("{fill}-{mark}")
}

/// The notice title without its "Fix…" / "More…".
fn notice_title(label: &str) -> &str {
    label
        .trim_end_matches(" Fix…")
        .trim_end_matches(" More…")
        .trim_end_matches('.')
}

pub fn tooltip(v: &TrayView) -> String {
    let what = match mark(v) {
        Mark::Error => match shown_notice(v) {
            Some((_, label)) => notice_title(label).to_string(),
            None => notice_title(MEETING_ERROR_LABEL).to_string(),
        },
        Mark::Listening => "Listening".into(),
        Mark::Drafting => "Writing your draft".into(),
        Mark::Meeting => format!(
            "Taking meeting notes ({})",
            elapsed(v.meeting_mins.unwrap_or(0))
        ),
        Mark::Agent if v.agent_waiting > 0 => {
            format!("Agent needs your OK ({})", v.agent_waiting)
        }
        Mark::Agent => format!("Agent has {} for you to look at", v.agent_attention),
        Mark::None => match v.work {
            WmState::Off => "Work mode off".into(),
            WmState::Loading => "Loading models…".into(),
            WmState::On => "Work mode on".into(),
        },
    };
    format!("Tellwright · {what}")
}

/// Minutes as `h:mm`.
fn elapsed(mins: u64) -> String {
    format!("{}:{:02}", mins / 60, mins % 60)
}

/// vc-hunt-H3: a live recording always shows, with its Stop and Flag, whatever work mode is set
/// to. With work mode on these lines sit among the features instead.
fn push_live_meeting(out: &mut Vec<Item>, v: &TrayView) {
    if let Some(m) = v.meeting_mins {
        out.push(info(
            "meeting_status",
            format!("Taking meeting notes · {}", elapsed(m)),
        ));
        out.push(with_key("meeting", "Stop meeting notes", &v.keys.meeting));
        out.push(with_key("meeting_flag", "Flag this moment", &v.keys.flag));
    }
}

/// The menu, top to bottom.
pub fn items(v: &TrayView) -> Vec<Item> {
    let mut out = Vec::new();
    let notice = shown_notice(v);
    if let Some((_, label)) = notice {
        out.push(entry("notice", label));
    }
    // vc-hunt-M3: a meeting error, whichever tab is open (or none), under any notice.
    if v.meeting_error {
        out.push(entry(MEETING_ERROR, MEETING_ERROR_LABEL));
    }
    if notice.is_some() || v.meeting_error {
        out.push(Item::Separator);
    }
    let copy_last = Item::Entry {
        id: "copy_last",
        label: "Copy last dictation".into(),
        enabled: v.can_copy_last,
        accel: None,
    };
    match v.work {
        WmState::Off | WmState::Loading => {
            if v.work == WmState::Off {
                out.push(info("status", "Work mode off"));
                push_live_meeting(&mut out, v);
                // t6-30: a scheduled job woke the agent alone; one that waits for a yes can be reviewed.
                if let Some(note) = &v.agent_note {
                    out.push(info("agent_note", note.clone()));
                    if v.agent_waiting > 0 {
                        out.push(entry(
                            "agent_requests",
                            format!("Review agent requests ({})", v.agent_waiting),
                        ));
                    }
                    // t6-32 (decision 71): Stop all, wherever the agent runs.
                    out.push(entry("agent_stop_all", "Stop all agent jobs"));
                }
                out.push(entry("work_mode_on", "Turn on work mode"));
            } else {
                out.push(info("status", "Loading models…"));
                push_live_meeting(&mut out, v);
                out.push(entry("work_mode_cancel", "Stop loading"));
            }
            out.push(Item::Separator);
            out.push(copy_last);
            out.push(entry("open", "Open Tellwright"));
            out.push(entry("settings", "Settings"));
        }
        WmState::On => {
            // Every activity is named (tray.md): dictating during meeting notes keeps the clock.
            let notes = v
                .meeting_mins
                .map(|m| format!(" · meeting notes {}", elapsed(m)))
                .unwrap_or_default();
            let status = if v.listening {
                format!("Listening…{notes}")
            } else if v.drafting {
                format!("Writing your draft…{notes}")
            } else if let Some(m) = v.meeting_mins {
                format!("Taking meeting notes · {}", elapsed(m))
            } else {
                match &v.off_at {
                    Some(t) => format!("Work mode on · turns off at {t}"),
                    None => "Work mode on".into(),
                }
            };
            out.push(info("status", status));
            if v.listening || v.drafting {
                out.push(with_key(
                    "dictate_cancel",
                    "Cancel dictation",
                    &v.keys.dictation,
                ));
            } else {
                out.push(with_key("dictate", "Start dictation", &v.keys.dictation));
            }
            if v.meeting_mins.is_some() {
                out.push(with_key("meeting", "Stop meeting notes", &v.keys.meeting));
                out.push(with_key("meeting_flag", "Flag this moment", &v.keys.flag));
            } else {
                out.push(with_key("meeting", "Start meeting notes", &v.keys.meeting));
            }
            if v.agent_waiting > 0 {
                out.push(entry(
                    "agent_requests",
                    format!("Review agent requests ({})", v.agent_waiting),
                ));
            }
            let agent = if v.agent_busy {
                "Open agent · working"
            } else {
                "Open agent"
            };
            out.push(with_key("agent", agent, &v.keys.agent));
            // t6-32 (decision 71): Stop all, while the agent works or waits.
            if v.agent_busy || v.agent_waiting > 0 {
                out.push(entry("agent_stop_all", "Stop all agent jobs"));
            }
            out.push(Item::Separator);
            out.push(copy_last);
            let default = match &v.default_mic {
                Some(n) => format!("Windows default ({n})"),
                None => "Windows default".into(),
            };
            let mut mics = vec![("mic:default".to_string(), default, v.mic.is_none())];
            for (id, name) in &v.mics {
                mics.push((
                    format!("mic:{id}"),
                    name.clone(),
                    v.mic.as_deref() == Some(id),
                ));
            }
            out.push(Item::Microphones(mics));
            out.push(Item::Separator);
            out.push(entry("open", "Open Tellwright"));
            out.push(entry("settings", "Settings"));
            out.push(entry("work_mode_off", "Turn off work mode"));
        }
    }
    // KD-L1: Whisper mostly lives in the tray, so keeping dictations shows here too, with the way
    // to stop it.
    if v.keep_dictations {
        out.push(Item::Separator);
        out.push(entry(
            KEEP_DICTATIONS_OFF,
            "Keeping dictations for 7 days · Turn off and delete",
        ));
    }
    out.push(Item::Separator);
    out.push(entry("quit", "Quit Tellwright"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &TrayView) -> Vec<&'static str> {
        items(v)
            .iter()
            .map(|i| match i {
                Item::Entry { id, .. } => *id,
                Item::Separator => "—",
                Item::Microphones(_) => "microphone",
            })
            .collect()
    }

    fn label(v: &TrayView, want: &str) -> String {
        items(v)
            .into_iter()
            .find_map(|i| match i {
                Item::Entry { id, label, .. } if id == want => Some(label),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {want}"))
    }

    fn on() -> TrayView {
        TrayView {
            work: WmState::On,
            ..Default::default()
        }
    }

    /// KD-L1: the line shows only while dictations are kept, in either work state, and it only
    /// turns keeping off (no line ever turns it on).
    #[test]
    fn the_kept_dictations_line_shows_only_while_on() {
        for base in [TrayView::default(), on()] {
            assert!(!ids(&base).contains(&KEEP_DICTATIONS_OFF));
            let kept = TrayView {
                keep_dictations: true,
                ..base.clone()
            };
            let ids = ids(&kept);
            let at = ids
                .iter()
                .position(|id| *id == KEEP_DICTATIONS_OFF)
                .unwrap();
            assert_eq!(&ids[at + 1..], ["—", "quit"], "just above Quit");
            assert_eq!(
                label(&kept, KEEP_DICTATIONS_OFF),
                "Keeping dictations for 7 days · Turn off and delete"
            );
            // The one line about it is the turn-off line.
            let about: Vec<&'static str> = items(&kept)
                .iter()
                .filter_map(|i| match i {
                    Item::Entry { id, label, .. } if label.contains("dictations for 7 days") => {
                        Some(*id)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(about, [KEEP_DICTATIONS_OFF]);
        }
    }

    #[test]
    fn off_menu_is_calm() {
        let v = TrayView::default();
        assert_eq!(
            ids(&v),
            [
                "status",
                "work_mode_on",
                "—",
                "copy_last",
                "open",
                "settings",
                "—",
                "quit"
            ]
        );
        assert_eq!(icon_stem(&v), "off-none");
        assert_eq!(tooltip(&v), "Tellwright · Work mode off");
        assert!(
            matches!(&items(&v)[3], Item::Entry { enabled: false, .. }),
            "no last dictation"
        );
    }

    /// t6-30: with work mode off, a woken scheduled job shows its line, and a yes it waits for.
    #[test]
    fn off_menu_names_a_woken_scheduled_job() {
        let v = TrayView {
            agent_note: Some("Running your scheduled job: stretch".into()),
            ..Default::default()
        };
        assert_eq!(
            ids(&v)[..4],
            ["status", "agent_note", "agent_stop_all", "work_mode_on"]
        );
        assert_eq!(
            label(&v, "agent_note"),
            "Running your scheduled job: stretch"
        );
        let v = TrayView {
            agent_note: Some("Your scheduled job needs your OK: stretch".into()),
            agent_waiting: 1,
            ..Default::default()
        };
        assert_eq!(
            ids(&v)[..5],
            [
                "status",
                "agent_note",
                "agent_requests",
                "agent_stop_all",
                "work_mode_on"
            ]
        );
        assert_eq!(label(&v, "agent_requests"), "Review agent requests (1)");
    }

    #[test]
    fn loading_menu_can_stop() {
        let v = TrayView {
            work: WmState::Loading,
            ..Default::default()
        };
        assert_eq!(ids(&v)[..2], ["status", "work_mode_cancel"]);
        assert_eq!(icon_stem(&v), "loading-none");
        assert_eq!(tooltip(&v), "Tellwright · Loading models…");
    }

    #[test]
    fn on_menu_has_features_and_keys() {
        let v = TrayView {
            off_at: Some("3:40 pm".into()),
            default_mic: Some("Realtek".into()),
            mics: vec![("usb1".into(), "Yeti".into())],
            mic: Some("usb1".into()),
            ..on()
        };
        assert_eq!(
            ids(&v),
            [
                "status",
                "dictate",
                "meeting",
                "agent",
                "—",
                "copy_last",
                "microphone",
                "—",
                "open",
                "settings",
                "work_mode_off",
                "—",
                "quit"
            ]
        );
        assert_eq!(label(&v, "status"), "Work mode on · turns off at 3:40 pm");
        assert!(items(&v).contains(&Item::Entry {
            id: "dictate",
            label: "Start dictation".into(),
            enabled: true,
            accel: Some(display_key(
                crate::input::hotkey::HotkeyId::Dictation.default_binding()
            )),
        }));
        let mics = items(&v)
            .into_iter()
            .find_map(|i| match i {
                Item::Microphones(m) => Some(m),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            mics,
            [
                (
                    "mic:default".into(),
                    "Windows default (Realtek)".into(),
                    false
                ),
                ("mic:usb1".into(), "Yeti".into(), true),
            ]
        );
        assert_eq!(icon_stem(&v), "on-none");
        let never = TrayView {
            off_at: None,
            ..on()
        };
        assert_eq!(label(&never, "status"), "Work mode on");
    }

    #[test]
    fn activity_changes_lines_in_place() {
        let listening = TrayView {
            listening: true,
            ..on()
        };
        assert_eq!(label(&listening, "status"), "Listening…");
        assert_eq!(ids(&listening)[1], "dictate_cancel");
        assert_eq!(icon_stem(&listening), "on-listening");

        let drafting = TrayView {
            drafting: true,
            ..on()
        };
        assert_eq!(label(&drafting, "status"), "Writing your draft…");
        assert_eq!(tooltip(&drafting), "Tellwright · Writing your draft");

        let meeting = TrayView {
            meeting_mins: Some(64),
            ..on()
        };
        assert_eq!(label(&meeting, "status"), "Taking meeting notes · 1:04");
        assert_eq!(label(&meeting, "meeting"), "Stop meeting notes");
        assert_eq!(ids(&meeting)[2..4], ["meeting", "meeting_flag"]);
        assert_eq!(
            tooltip(&meeting),
            "Tellwright · Taking meeting notes (1:04)"
        );

        let agent = TrayView {
            agent_waiting: 2,
            agent_busy: true,
            ..on()
        };
        assert_eq!(
            ids(&agent)[3..6],
            ["agent_requests", "agent", "agent_stop_all"]
        );
        assert_eq!(label(&agent, "agent_stop_all"), "Stop all agent jobs");
        assert!(
            !ids(&on()).contains(&"agent_stop_all"),
            "only while the agent works or waits"
        );
        assert_eq!(label(&agent, "agent_requests"), "Review agent requests (2)");
        assert_eq!(label(&agent, "agent"), "Open agent · working");
        assert_eq!(icon_stem(&agent), "on-agent");
    }

    /// t6-31-be §C: finished jobs not opened yet, or a job paused at its cost limit, mark the
    /// icon too (the UI's badge count); asks still say they need the user's OK.
    #[test]
    fn the_agent_badge_marks_the_icon() {
        let unseen = TrayView {
            agent_attention: 2,
            ..on()
        };
        assert_eq!(icon_stem(&unseen), "on-agent");
        assert_eq!(
            tooltip(&unseen),
            "Tellwright · Agent has 2 for you to look at"
        );
        let asks = TrayView {
            agent_attention: 3,
            agent_waiting: 1,
            ..on()
        };
        assert_eq!(tooltip(&asks), "Tellwright · Agent needs your OK (1)");
        assert_eq!(icon_stem(&TrayView::default()), "off-none");
    }

    /// vc-hunt-H3: a live recording always shows in the tray with its Stop (and Flag), whatever
    /// work mode is set to, and the icon and tooltip say it is recording.
    #[test]
    fn a_live_meeting_shows_with_its_stop_in_every_work_mode() {
        for (work, fill) in [
            (WmState::Off, "off"),
            (WmState::Loading, "loading"),
            (WmState::On, "on"),
        ] {
            let v = TrayView {
                work,
                meeting_mins: Some(64),
                ..Default::default()
            };
            let labels: Vec<String> = items(&v)
                .into_iter()
                .filter_map(|i| match i {
                    Item::Entry { label, .. } => Some(label),
                    _ => None,
                })
                .collect();
            assert!(
                labels.iter().any(|l| l == "Taking meeting notes · 1:04"),
                "{work:?}: {labels:?}"
            );
            assert!(
                items(&v).contains(&Item::Entry {
                    id: "meeting",
                    label: "Stop meeting notes".into(),
                    enabled: true,
                    accel: Some(display_key(&v.keys.meeting)),
                }),
                "{work:?}: {labels:?}"
            );
            assert!(ids(&v).contains(&"meeting_flag"), "{work:?}");
            assert!(
                !labels.iter().any(|l| l == "Start meeting notes"),
                "{work:?}: {labels:?}"
            );
            assert_eq!(mark(&v), Mark::Meeting, "{work:?}");
            assert_eq!(icon_stem(&v), format!("{fill}-meeting"));
            assert_eq!(
                tooltip(&v),
                "Tellwright · Taking meeting notes (1:04)",
                "{work:?}"
            );
        }
    }

    #[test]
    fn marks_follow_the_priority() {
        let all = TrayView {
            listening: true,
            drafting: true,
            meeting_mins: Some(1),
            agent_waiting: 1,
            ..on()
        };
        assert_eq!(mark(&all), Mark::Listening);
        assert_eq!(
            mark(&TrayView {
                listening: false,
                ..all.clone()
            }),
            Mark::Drafting
        );
        let err = TrayView {
            notice: Some(NoticeCode::NoMicrophone),
            ..all
        };
        assert_eq!(mark(&err), Mark::Error);
        assert_eq!(icon_stem(&err), "on-error");
        assert_eq!(tooltip(&err), "Tellwright · No microphone found");
        assert_eq!(ids(&err)[..2], ["notice", "—"]);
        let off_err = TrayView {
            notice: Some(NoticeCode::PasteFailed),
            ..Default::default()
        };
        assert_eq!(icon_stem(&off_err), "off-error");
        assert_eq!(
            label(&off_err, "notice"),
            "Couldn't type into that app. More…"
        );
    }

    /// vc-hunt-M3: a meeting error marks the icon and leads the menu with a line that opens the
    /// Meetings tab, whatever work mode is set to. A notice keeps its own line, above it.
    #[test]
    fn ux_a_meeting_error_shows_in_the_tray() {
        for (base, fill) in [(TrayView::default(), "off"), (on(), "on")] {
            let v = TrayView {
                meeting_error: true,
                ..base
            };
            assert_eq!(mark(&v), Mark::Error);
            assert_eq!(icon_stem(&v), format!("{fill}-error"));
            assert_eq!(ids(&v)[..2], [MEETING_ERROR, "—"]);
            assert_eq!(
                label(&v, MEETING_ERROR),
                "Meeting notes had a problem. More…"
            );
            assert_eq!(tooltip(&v), "Tellwright · Meeting notes had a problem");
        }
        let both = TrayView {
            meeting_error: true,
            notice: Some(NoticeCode::NoMicrophone),
            ..on()
        };
        assert_eq!(ids(&both)[..3], ["notice", MEETING_ERROR, "—"]);
        assert_eq!(tooltip(&both), "Tellwright · No microphone found");
        assert_eq!(main_section(MEETING_ERROR, None), Some("meetings"));
    }

    #[test]
    fn notices_the_tray_skips_leave_no_line() {
        let v = TrayView {
            notice: Some(NoticeCode::FileTranscriptionFailed),
            ..on()
        };
        assert_eq!(mark(&v), Mark::None);
        assert_ne!(ids(&v)[0], "notice");
        assert_eq!(
            notice_target(NoticeCode::MicPermissionDenied),
            Some("ms-settings:privacy-microphone")
        );
        assert_eq!(notice_target(NoticeCode::PasteFailed), None);
    }

    #[test]
    fn keys_display_like_windows() {
        assert_eq!(display_key("ctrl+alt+space"), "Ctrl+Alt+Space");
        assert_eq!(display_key("ctrl+shift+f13"), "Ctrl+Shift+F13");
    }

    /// Audit gap 4: dictating during meeting notes keeps the meeting clock on the first line.
    #[test]
    fn status_names_every_activity() {
        let on = |listening, drafting| TrayView {
            work: WmState::On,
            listening,
            drafting,
            meeting_mins: Some(64),
            ..TrayView::default()
        };
        assert_eq!(
            label(&on(true, false), "status"),
            "Listening… · meeting notes 1:04"
        );
        assert_eq!(
            label(&on(false, true), "status"),
            "Writing your draft… · meeting notes 1:04"
        );
        assert_eq!(
            label(&on(false, false), "status"),
            "Taking meeting notes · 1:04"
        );
    }

    /// Audit gaps 2 and 3: each main-window item opens its page.
    #[test]
    fn main_window_items_open_their_page() {
        use NoticeCode::*;
        assert_eq!(main_section("open", None), Some("dashboard"));
        assert_eq!(main_section("settings", None), Some("general"));
        assert_eq!(
            main_section("notice", Some(ModelLoadFailed)),
            Some("dictation/models")
        );
        assert_eq!(main_section("notice", Some(PasteFailed)), Some("dashboard"));
        // t6-20: a refused keybind is fixed where keybinds are chosen.
        assert_eq!(
            main_section("notice", Some(KeybindUnavailable)),
            Some("dictation/keybinds")
        );
        assert_eq!(
            notice_label(KeybindUnavailable),
            Some("The dictation keybind is taken. Fix…")
        );
        // t6-31: the agent's refused keybind is fixed in the same place.
        assert_eq!(
            main_section("notice", Some(AgentKeybindUnavailable)),
            Some("dictation/keybinds")
        );
        assert_eq!(
            notice_label(AgentKeybindUnavailable),
            Some("The agent keybind is taken. Fix\u{2026}")
        );
        // t7-meeting-keys: the meeting and flag keys are chosen there too.
        for (code, label) in [
            (
                MeetingKeybindUnavailable,
                "The meeting keybind is taken. Fix\u{2026}",
            ),
            (
                FlagKeybindUnavailable,
                "The flag keybind is taken. Fix\u{2026}",
            ),
        ] {
            assert_eq!(
                main_section("notice", Some(code)),
                Some("dictation/keybinds")
            );
            assert_eq!(notice_label(code), Some(label));
        }
        // t6-23: a mic that wasn't found is fixed where the mic is picked.
        assert_eq!(
            main_section("notice", Some(MicrophoneNotFound)),
            Some("general")
        );
        assert_eq!(
            main_section("notice", Some(NoMicrophone)),
            None,
            "the Windows sound page instead"
        );
        assert_eq!(main_section("copy_last", None), None);
    }

    /// Decision 105: the accuracy-model notice names the model plainly in the tray and opens the models
    /// page, where the user can see what isn't installed.
    #[test]
    fn the_accuracy_model_notice_has_plain_tray_words_and_opens_the_models_page() {
        let label = notice_label(NoticeCode::AccuracyModelMissing).unwrap();
        assert_eq!(label, "The accuracy model couldn't be loaded. More…");
        assert!(!label.to_lowercase().contains("fallback"));
        assert_eq!(
            main_section("notice", Some(NoticeCode::AccuracyModelMissing)),
            Some("dictation/models")
        );
    }

    /// d217/d225: the paused-corrections notice has its own tray line, and "More…" opens the
    /// dashboard, where the notice's "Open Your words" button is (as d198's WordsNotLoaded does).
    /// The tray never names a word, only that corrections were paused.
    #[test]
    fn the_paused_learned_words_notice_has_a_tray_line_that_opens_the_dashboard() {
        assert_eq!(
            notice_label(NoticeCode::LearnedWordsPaused),
            Some("Learned corrections paused. More…")
        );
        assert_eq!(
            main_section("notice", Some(NoticeCode::LearnedWordsPaused)),
            Some("dashboard")
        );
        assert_eq!(notice_target(NoticeCode::LearnedWordsPaused), None);
    }

    /// Audit gap 6: the clock follows Windows' 12/24-hour setting.
    #[test]
    fn clock_follows_the_users_format() {
        assert!(uses_24h("HH:mm") && uses_24h("H:mm"));
        assert!(!uses_24h("h:mm tt"));
        let t = chrono::NaiveTime::from_hms_opt(15, 40, 0).unwrap();
        assert_eq!(clock(t, "HH:mm"), "15:40");
        assert_eq!(clock(t, "h:mm tt"), "3:40 pm");
        // t6-vf-212: the hour is padded only where the pattern doubles it.
        let morning = chrono::NaiveTime::from_hms_opt(9, 5, 0).unwrap();
        assert_eq!(clock(morning, "HH:mm"), "09:05");
        assert_eq!(clock(morning, "H:mm"), "9:05");
        assert_eq!(clock(morning, "h:mm tt"), "9:05 am");
        assert_eq!(clock(morning, "hh:mm tt"), "09:05 am");
    }
}
