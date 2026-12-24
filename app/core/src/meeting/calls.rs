//! Call apps (d264, zoom-0): the programs whose audio Whisper records as a meeting's call side besides
//! the browsers the extension covers, and the rule for when "Always" may start a recording without
//! the card. Types and pure rules only: the data-driven table is zoom-1 (`proc.rs`), the detector
//! zoom-2 (`detect.rs`), the commands' bodies and the card zoom-3.

use crate::ipc::dictation::OverlayEvent;
use crate::ipc::meeting::CallAppMode;
use crate::meeting::store::MeetingDb;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What kind of program a call app is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    Browser,
    App,
}

/// One entry of the call-app table (zoom-1 fills it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallApp {
    /// The stable id ("zoom", "chrome"): the `call_app.<id>` pref key and what the commands take.
    pub id: &'static str,
    /// The name the user sees, fixed here: never a window title.
    pub display: &'static str,
    pub kind: CallKind,
    /// The executable file names that count as this app, lower case, matched by file name.
    pub exes: &'static [&'static str],
}

/// The call-app table: the one place a program is added (zoom-1). Executable names are lower case
/// (matched ignoring case); Zoom's helper names are unverified until the real-Zoom check (zoom-6).
pub const CALL_APPS: &[CallApp] = &[
    CallApp {
        id: "chrome",
        display: "Chrome",
        kind: CallKind::Browser,
        exes: &["chrome.exe"],
    },
    CallApp {
        id: "edge",
        display: "Edge",
        kind: CallKind::Browser,
        exes: &["msedge.exe"],
    },
    CallApp {
        id: "brave",
        display: "Brave",
        kind: CallKind::Browser,
        exes: &["brave.exe"],
    },
    CallApp {
        id: "firefox",
        display: "Firefox",
        kind: CallKind::Browser,
        exes: &["firefox.exe"],
    },
    CallApp {
        id: "opera",
        display: "Opera",
        kind: CallKind::Browser,
        exes: &["opera.exe"],
    },
    CallApp {
        id: "vivaldi",
        display: "Vivaldi",
        kind: CallKind::Browser,
        exes: &["vivaldi.exe"],
    },
    CallApp {
        id: "arc",
        display: "Arc",
        kind: CallKind::Browser,
        exes: &["arc.exe"],
    },
    CallApp {
        id: "chromium",
        display: "Chromium",
        kind: CallKind::Browser,
        exes: &["chromium.exe"],
    },
    CallApp {
        id: "zoom",
        display: "Zoom",
        kind: CallKind::App,
        exes: &["zoom.exe", "cpthost.exe"],
    },
];

impl CallApp {
    /// Whether `exe` (a file name) is one of this app's executables, ignoring case.
    pub fn has_exe(&self, exe: &str) -> bool {
        self.exes.iter().any(|e| e.eq_ignore_ascii_case(exe))
    }
}

/// The window classes of the in-call window of a call app (zoom-2): the detector counts a call only
/// while a visible window of one of these classes belongs to the app's process tree. Browsers have
/// none (the extension covers web meetings). UNVERIFIED until the real-Zoom check with the user
/// present (zoom-6): the home-screen window must NOT be in this list, the meeting window must.
pub fn call_window_classes(id: &str) -> &'static [&'static str] {
    match id {
        "zoom" => &["ZPContentViewWndClass", "ConfMultiTabContentWndClass"],
        _ => &[],
    }
}

/// The app with this id ("zoom"), if the table has it.
pub fn call_app_by_id(id: &str) -> Option<&'static CallApp> {
    CALL_APPS.iter().find(|a| a.id == id)
}

/// How recent the last keyboard or mouse input must be for "Always" to start a recording (d271).
pub const ALWAYS_RECENT_INPUT: Duration = Duration::from_secs(5 * 60);

/// Whether "Always for <app>" may start a recording without the card (d271, VB's gap): only while the
/// Windows session is unlocked and the last input was at most `ALWAYS_RECENT_INPUT` ago. An unknown
/// time since the last input (the OS call failed) is not recent: the card is shown instead, so the
/// recording is never started with nobody there to see it.
pub fn always_may_start(unlocked: bool, since_input: Option<Duration>) -> bool {
    unlocked && since_input.is_some_and(|d| d <= ALWAYS_RECENT_INPUT)
}

/// Whether recording a call app is switched on: true because migration meeting #10 widens the CHECK
/// on `capture_source` to take `app` (zoom-4). It is tied to the migration list by a test, so it
/// cannot be true while the database would refuse an `app` source (Planner). On its own branch
/// only until the orchestrator's go (d277).
pub const CALL_RECORDING_ENABLED: bool = true;

/// Why recording a call app is refused, while it is.
pub fn recording_available() -> Result<(), String> {
    if CALL_RECORDING_ENABLED {
        Ok(())
    } else {
        Err("Recording a call app isn't available yet".into())
    }
}

/// How long after an automatic start the Undo still works (d268).
pub const UNDO_WINDOW: Duration = Duration::from_secs(10);
/// How long the core lets a call view stay up with no `call_card_closed` from the page.
pub const CARD_BACKSTOP: Duration = Duration::from_secs(30);

/// The backstop of the views after the question (the start notice, the failure line, the failed-Undo
/// card that waits for Stop): they have no timeout of their own, so the core's is long; the page's
/// `call_card_closed` or a dictation ends them first (vc-zoom3-backstop-M1).
pub const VIEW_BACKSTOP: Duration = Duration::from_secs(10 * 60);

/// What a detected call does, by the app's mode and the guard (d271).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDetect {
    Nothing,
    Card,
    AutoStart,
}

/// Never: nothing. Ask: the card. Always: starts at once only while someone is there (unlocked, input
/// in the last five minutes), else the card; the setting itself is never changed here.
pub fn on_detect(mode: CallAppMode, unlocked: bool, since_input: Option<Duration>) -> OnDetect {
    match mode {
        CallAppMode::Never => OnDetect::Nothing,
        CallAppMode::Ask => OnDetect::Card,
        CallAppMode::Always if always_may_start(unlocked, since_input) => OnDetect::AutoStart,
        CallAppMode::Always => OnDetect::Card,
    }
}

/// A meeting the call watch started by itself ("Always"): what the Undo may take back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoStart {
    pub meeting: i64,
    /// The call app that started it: the Undo puts THIS app back to Ask.
    pub app: &'static str,
    pub at: Instant,
}

/// The meeting the Undo may discard now: the auto-started one, still the live one, within
/// `UNDO_WINDOW` of its start. A late click can never delete a long meeting.
pub fn undo_target(auto: Option<AutoStart>, live: Option<i64>, now: Instant) -> Option<i64> {
    let auto = auto?;
    (live == Some(auto.meeting) && now.saturating_duration_since(auto.at) <= UNDO_WINDOW)
        .then_some(auto.meeting)
}

/// Whether `e` is one of the call views (the card, the start notice, the failure line, the end).
pub fn is_call_event(e: &OverlayEvent) -> bool {
    matches!(
        e,
        OverlayEvent::CallPrompt { .. }
            | OverlayEvent::CallStarted { .. }
            | OverlayEvent::CallFailed { .. }
            | OverlayEvent::CallGone { .. }
    )
}

/// Whether the overlay is showing a call view, and since when. Any other overlay event takes the
/// overlay (`taken_by_other`), so the page's close never hides a dictation that started meanwhile.
pub struct CardFlag {
    up_since: Mutex<Option<(Instant, Duration)>>,
}

impl CardFlag {
    pub const fn new() -> Self {
        CardFlag {
            up_since: Mutex::new(None),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<(Instant, Duration)>> {
        self.up_since.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A question card was sent to the overlay at `now`; it ends by itself after `CARD_BACKSTOP`.
    pub fn shown(&self, now: Instant) {
        self.shown_for(now, CARD_BACKSTOP);
    }

    /// A call view was sent at `now`; the core hides it itself only after `limit` with no close.
    pub fn shown_for(&self, now: Instant, limit: Duration) {
        *self.slot() = Some((now, limit));
    }

    /// Whether a call view is up now.
    pub fn is_up(&self) -> bool {
        self.slot().is_some()
    }

    /// Another view (a dictation) took the overlay.
    pub fn taken_by_other(&self) {
        *self.slot() = None;
    }

    /// The page ended its call view: true if one was up, so the caller hides the overlay.
    pub fn close(&self) -> bool {
        self.slot().take().is_some()
    }

    /// A call view has been up for its limit with no close: the core hides it itself.
    pub fn expired(&self, now: Instant) -> bool {
        self.slot()
            .is_some_and(|(t, limit)| now.saturating_duration_since(t) >= limit)
    }
}

impl Default for CardFlag {
    fn default() -> Self {
        Self::new()
    }
}

/// How long the overlay may be marked as owned by another view before the mark is ignored (a
/// dictation whose Hide never came must not keep a call from showing for ever).
const BUSY_LIMIT: Duration = Duration::from_secs(10 * 60);

/// What the app's overlay shows, as the core tracks it for the call views: whether a call view is up
/// (`card`), and whether any other view (a dictation) owns it (`busy`).
pub struct OverlayState {
    busy_since: Mutex<Option<Instant>>,
    pub card: CardFlag,
}

impl OverlayState {
    pub const fn new() -> Self {
        OverlayState {
            busy_since: Mutex::new(None),
            card: CardFlag::new(),
        }
    }

    /// Notes an event on its way to the overlay: a call view changes nothing; Hide frees the overlay;
    /// any other view takes it (and ends the call view).
    pub fn note(&self, e: &OverlayEvent, now: Instant) {
        if is_call_event(e) {
            return;
        }
        self.card.taken_by_other();
        *self.busy_since.lock().unwrap_or_else(|p| p.into_inner()) =
            (!matches!(e, OverlayEvent::Hide)).then_some(now);
    }

    /// Whether another view owns the overlay now: a call must not move or resize the window then.
    pub fn busy(&self, now: Instant) -> bool {
        self.busy_since
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|t| now.saturating_duration_since(t) < BUSY_LIMIT)
    }
}

impl Default for OverlayState {
    fn default() -> Self {
        Self::new()
    }
}

/// The one overlay of the app.
pub static OVERLAY: OverlayState = OverlayState::new();

/// Whether the card says "Always is on, but you're away": the app is on Always and the guard still
/// chose the card.
pub fn always_held(mode: CallAppMode, decision: OnDetect) -> bool {
    mode == CallAppMode::Always && decision == OnDetect::Card
}

const DETECT_KEY: &str = "call_detect";

fn mode_key(id: &str) -> String {
    format!("call_app.{id}")
}

/// Whether the detector runs at all (on by default: the card is the consent).
pub fn detect_on(db: &MeetingDb) -> anyhow::Result<bool> {
    Ok(db.pref(DETECT_KEY)?.as_deref() != Some("0"))
}

pub fn set_detect(db: &MeetingDb, on: bool) -> anyhow::Result<()> {
    db.set_pref(DETECT_KEY, if on { "1" } else { "0" })
}

/// The mode of call app `id` (Ask until set; anything unreadable is Ask).
pub fn mode(db: &MeetingDb, id: &str) -> anyhow::Result<CallAppMode> {
    Ok(match db.pref(&mode_key(id))?.as_deref() {
        Some("always") => CallAppMode::Always,
        Some("never") => CallAppMode::Never,
        _ => CallAppMode::Ask,
    })
}

/// Sets the mode of call app `id`: only an app that has a card (not a browser) has one.
pub fn set_mode(db: &MeetingDb, id: &str, mode: CallAppMode) -> anyhow::Result<()> {
    let known = call_app_by_id(id).is_some_and(|a| a.kind == CallKind::App);
    anyhow::ensure!(known, "{id} isn't a call app that can be recorded");
    let text = match mode {
        CallAppMode::Ask => "ask",
        CallAppMode::Always => "always",
        CallAppMode::Never => "never",
    };
    db.set_pref(&mode_key(id), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn the_table_names_are_fixed_and_unique() {
        let mut ids: Vec<&str> = CALL_APPS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "ids are unique");
        assert!(n >= 9, "the eight browsers and zoom");
        for a in CALL_APPS {
            assert_eq!(
                a.id,
                a.id.to_ascii_lowercase(),
                "{}: id is lower case",
                a.id
            );
            assert!(!a.display.is_empty(), "{}: has a fixed display name", a.id);
            assert!(!a.exes.is_empty(), "{}: names an executable", a.id);
            for e in a.exes {
                assert_eq!(*e, e.to_ascii_lowercase(), "{e}: exe names are lower case");
                assert!(e.ends_with(".exe"), "{e}: is a file name");
            }
        }
        let zoom = call_app_by_id("zoom").expect("zoom is in the table");
        assert_eq!((zoom.display, zoom.kind), ("Zoom", CallKind::App));
        assert!(zoom.has_exe("Zoom.exe"), "matching ignores case");
        assert!(!zoom.has_exe("chrome.exe"));
        let chrome = call_app_by_id("chrome").unwrap();
        assert_eq!((chrome.display, chrome.kind), ("Chrome", CallKind::Browser));
        assert!(call_app_by_id("nope").is_none());
    }

    #[test]
    fn only_zoom_has_call_window_classes_and_browsers_have_none() {
        assert!(!call_window_classes("zoom").is_empty());
        for a in CALL_APPS.iter().filter(|a| a.kind == CallKind::Browser) {
            assert!(call_window_classes(a.id).is_empty(), "{}", a.id);
        }
        assert!(call_window_classes("nope").is_empty());
    }

    #[test]
    fn every_exe_belongs_to_one_app() {
        let mut seen = std::collections::HashSet::new();
        for a in CALL_APPS {
            for e in a.exes {
                assert!(seen.insert(*e), "{e} is listed twice");
            }
        }
        assert!(!seen.is_empty());
    }

    #[test]
    fn always_starts_only_for_someone_there() {
        assert!(always_may_start(true, Some(Duration::ZERO)));
        assert!(always_may_start(
            true,
            Some(4 * MIN + Duration::from_secs(59))
        ));
        assert!(
            always_may_start(true, Some(5 * MIN)),
            "exactly five minutes is still recent"
        );
        assert!(!always_may_start(
            true,
            Some(5 * MIN + Duration::from_millis(1))
        ));
        assert!(
            !always_may_start(true, Some(60 * MIN)),
            "an hour away is the card"
        );
    }

    #[test]
    fn a_locked_session_gets_the_card_even_with_fresh_input() {
        assert!(!always_may_start(false, Some(Duration::ZERO)));
        assert!(!always_may_start(false, None));
    }

    #[test]
    fn an_unknown_idle_time_gets_the_card() {
        assert!(!always_may_start(true, None));
    }

    fn db() -> (tempfile::TempDir, MeetingDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = MeetingDb::open(&dir.path().join("whisper.db")).unwrap();
        (dir, db)
    }

    const AWAY: Duration = Duration::from_secs(60 * 60);

    #[test]
    fn what_a_detected_call_does_follows_the_mode_and_the_always_guard() {
        use CallAppMode::*;
        let fresh = Some(Duration::from_secs(5));
        // Never: nothing, whoever is there.
        assert_eq!(on_detect(Never, true, fresh), OnDetect::Nothing);
        // Ask: always the card, even with someone at the keyboard.
        assert_eq!(on_detect(Ask, true, fresh), OnDetect::Card);
        assert_eq!(on_detect(Ask, false, None), OnDetect::Card);
        // Always: starts at once only while someone is there (d271); else the card.
        assert_eq!(on_detect(Always, true, fresh), OnDetect::AutoStart);
        assert_eq!(on_detect(Always, false, fresh), OnDetect::Card, "locked");
        assert_eq!(on_detect(Always, true, Some(AWAY)), OnDetect::Card, "away");
        assert_eq!(
            on_detect(Always, true, None),
            OnDetect::Card,
            "unknown idle time"
        );
    }

    #[test]
    fn the_always_setting_stays_always_after_a_card_fallback() {
        let (_d, db) = db();
        set_mode(&db, "zoom", CallAppMode::Always).unwrap();
        let mode_now = mode(&db, "zoom").unwrap();
        assert_eq!(on_detect(mode_now, false, None), OnDetect::Card);
        assert_eq!(
            mode(&db, "zoom").unwrap(),
            CallAppMode::Always,
            "the guard is not a reset"
        );
    }

    #[test]
    fn undo_is_for_the_meeting_the_call_just_started_and_only_for_ten_seconds() {
        let t0 = Instant::now();
        let auto = Some(AutoStart {
            meeting: 7,
            app: "zoom",
            at: t0,
        });
        assert_eq!(
            undo_target(auto, Some(7), t0 + Duration::from_millis(9_900)),
            Some(7)
        );
        assert_eq!(
            undo_target(auto, Some(7), t0 + UNDO_WINDOW),
            Some(7),
            "ten seconds exactly"
        );
        assert_eq!(
            undo_target(auto, Some(7), t0 + UNDO_WINDOW + Duration::from_millis(1)),
            None,
            "a late click must not delete a long meeting"
        );
        assert_eq!(
            undo_target(auto, Some(8), t0),
            None,
            "another meeting is live"
        );
        assert_eq!(undo_target(auto, None, t0), None, "nothing is live");
        assert_eq!(
            undo_target(None, Some(7), t0),
            None,
            "it was not auto-started"
        );
    }

    #[test]
    fn the_card_is_hidden_only_while_a_call_view_is_up() {
        let flag = CardFlag::new();
        let t0 = Instant::now();
        assert!(!flag.close(), "nothing was shown");
        flag.shown(t0);
        flag.taken_by_other(); // a dictation took the overlay
        assert!(!flag.close(), "so the close hides nothing");
        flag.shown(t0);
        assert!(flag.close(), "the call view was up: hide it");
        assert!(!flag.close(), "once");
    }

    #[test]
    fn a_page_that_never_closes_the_card_is_covered_by_the_backstop() {
        let flag = CardFlag::new();
        let t0 = Instant::now();
        assert!(!flag.expired(t0 + CARD_BACKSTOP), "nothing shown");
        flag.shown(t0);
        assert!(!flag.expired(t0 + CARD_BACKSTOP - Duration::from_millis(1)));
        assert!(flag.expired(t0 + CARD_BACKSTOP));
        flag.taken_by_other();
        assert!(
            !flag.expired(t0 + CARD_BACKSTOP * 2),
            "another view took the overlay"
        );
    }

    #[test]
    fn the_call_prefs_default_and_round_trip() {
        let (_d, db) = db();
        assert!(
            detect_on(&db).unwrap(),
            "detection is on by default (the card is the consent)"
        );
        assert_eq!(mode(&db, "zoom").unwrap(), CallAppMode::Ask);
        set_detect(&db, false).unwrap();
        assert!(!detect_on(&db).unwrap());
        for m in [CallAppMode::Always, CallAppMode::Never, CallAppMode::Ask] {
            set_mode(&db, "zoom", m).unwrap();
            assert_eq!(mode(&db, "zoom").unwrap(), m);
        }
        assert!(
            set_mode(&db, "nope", CallAppMode::Always).is_err(),
            "an unknown app"
        );
        assert!(
            set_mode(&db, "chrome", CallAppMode::Always).is_err(),
            "a browser has no card"
        );
    }

    /// d264 (Planner): nothing may record an app source while the database's CHECK refuses it, so
    /// the switch is on exactly when the meeting list has migration #10.
    #[test]
    fn recording_a_call_app_is_available_only_with_migration_10() {
        let has_10 = crate::store::migrations::meeting::list().len() >= 10;
        assert_eq!(CALL_RECORDING_ENABLED, has_10);
        assert_eq!(recording_available().is_ok(), has_10);
    }

    #[test]
    fn only_the_call_events_are_call_events() {
        let app = || crate::ipc::meeting::CallAppInfo {
            id: "zoom".into(),
            display: "Zoom".into(),
        };
        assert!(is_call_event(&OverlayEvent::CallPrompt {
            app: app(),
            always_held: false
        }));
        assert!(is_call_event(&OverlayEvent::CallStarted {
            app: app(),
            auto: false
        }));
        assert!(is_call_event(&OverlayEvent::CallFailed {
            app: app(),
            reason: "x".into()
        }));
        assert!(is_call_event(&OverlayEvent::CallGone { app: app() }));
        assert!(!is_call_event(&OverlayEvent::Hide));
        assert!(!is_call_event(&OverlayEvent::Mode { label: "x".into() }));
    }

    #[test]
    fn always_is_held_only_when_the_guard_refused_an_always_start() {
        use CallAppMode::*;
        assert!(
            always_held(Always, on_detect(Always, false, None)),
            "locked"
        );
        assert!(
            always_held(Always, on_detect(Always, true, Some(AWAY))),
            "away"
        );
        assert!(
            !always_held(Always, on_detect(Always, true, Some(Duration::ZERO))),
            "it started"
        );
        assert!(
            !always_held(Ask, on_detect(Ask, false, None)),
            "Ask is just the card"
        );
        assert!(!always_held(
            Never,
            on_detect(Never, true, Some(Duration::ZERO))
        ));
    }

    #[test]
    fn a_dictation_takes_the_overlay_and_its_hide_frees_it() {
        let o = OverlayState::new();
        let t0 = Instant::now();
        let app = || crate::ipc::meeting::CallAppInfo {
            id: "zoom".into(),
            display: "Zoom".into(),
        };
        assert!(!o.busy(t0));
        // A call view neither takes the overlay nor frees it.
        o.note(&OverlayEvent::CallGone { app: app() }, t0);
        assert!(!o.busy(t0));
        // A call view is up; a dictation's event takes the overlay and ends the call view.
        o.card.shown(t0);
        o.note(&OverlayEvent::Mode { label: "x".into() }, t0);
        assert!(o.busy(t0));
        assert!(!o.card.is_up());
        // Its Hide frees it.
        o.note(&OverlayEvent::Hide, t0);
        assert!(!o.busy(t0));
        // A Hide that never came does not keep calls away for ever.
        o.note(&OverlayEvent::Mode { label: "x".into() }, t0);
        assert!(o.busy(t0 + BUSY_LIMIT - Duration::from_secs(1)));
        assert!(!o.busy(t0 + BUSY_LIMIT));
    }

    /// vc-zoom3-backstop-M1: only the question card ends at 30 s; the notice and the failed-Undo card
    /// (which waits for Stop) outlive it.
    #[test]
    fn only_the_question_card_ends_at_thirty_seconds() {
        let t0 = Instant::now();
        let q = CardFlag::new();
        q.shown_for(t0, CARD_BACKSTOP);
        assert!(q.expired(t0 + CARD_BACKSTOP));
        let n = CardFlag::new();
        n.shown_for(t0, VIEW_BACKSTOP);
        assert!(
            !n.expired(t0 + CARD_BACKSTOP * 2),
            "the notice is still up at 60 s"
        );
        assert!(!n.expired(t0 + VIEW_BACKSTOP - Duration::from_secs(1)));
        assert!(n.expired(t0 + VIEW_BACKSTOP), "but not for ever");
    }
}
