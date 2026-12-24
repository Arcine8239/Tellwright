//! Readers lost by silence: the extension sends a Status heartbeat every 15 s from a tab in a call.
//! A tab that goes quiet for 45 s (the extension was removed, Chrome was closed, the tab crashed)
//! gets one synthetic `Status lost silent`, so naming falls back to voices. Scoped per tab: one
//! quiet tab never marks another tab's call lost.

use crate::ipc::meeting::{Platform, ReaderEvent, ReaderKind, Readers};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use whisper_ai::meeting as ai;

pub const SILENCE_MS: u64 = 45_000;

/// A meeting's page events, kept beside its audio so they last exactly as long as it does (d170,
/// d171): one JSON event a line, `t_ms` already on the meeting clock.
pub const EVENTS_FILE: &str = "readers.jsonl";

/// Past this the rest are dropped: a long call's captions take a few MB, so only a runaway sender
/// gets here.
const MAX_EVENTS_BYTES: u64 = 32 * 1024 * 1024;

/// Adds `e`, at `t_ms` on the meeting clock, to the events kept in `audio_dir`.
pub fn keep(audio_dir: &Path, e: &ReaderEvent, t_ms: u64) -> std::io::Result<()> {
    let line = serde_json::to_string(&ReaderEvent { t_ms, ..e.clone() })?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(audio_dir.join(EVENTS_FILE))?;
    if file.metadata()?.len() >= MAX_EVENTS_BYTES {
        return Ok(());
    }
    // One write, so two events never share a line.
    file.write_all(format!("{line}\n").as_bytes())
}

/// The events kept in `audio_dir`, for naming; none if it holds no file. A line a crash cut short
/// is skipped.
pub fn kept(audio_dir: &Path) -> Vec<ai::ReaderEventAi> {
    let Ok(text) = std::fs::read(audio_dir.join(EVENTS_FILE)) else {
        return Vec::new();
    };
    // Their times are on the meeting clock already: its start is 0 and no stamp is too late.
    let mut clock = MeetingClock::new(0, std::time::Instant::now());
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| serde_json::from_str::<ReaderEvent>(l).ok())
        .filter_map(|e| clock.convert_at(&e, u64::MAX))
        .collect()
}

struct Tab {
    platform: Platform,
    last_ms: u64,
    lost: bool,
}

#[derive(Default)]
pub struct ReaderWatch {
    tabs: HashMap<Option<i64>, Tab>,
}

impl ReaderWatch {
    /// Takes one event as it arrives (`now_ms` is the arrival time, Unix ms).
    pub fn observe(&mut self, e: &ReaderEvent, now_ms: u64) {
        match &e.kind {
            // The pairing test isn't a call.
            ReaderKind::Status { reason, .. } if reason == "pairing-test" => {}
            // The user left the call in that tab: it's silent from now on, by design.
            ReaderKind::Status {
                readers: Readers::Lost,
                reason,
            } if reason == "not-in-call" => {
                self.tabs.remove(&e.tab);
            }
            kind => {
                let lost = matches!(
                    kind,
                    ReaderKind::Status {
                        readers: Readers::Lost,
                        ..
                    }
                );
                self.tabs.insert(
                    e.tab,
                    Tab {
                        platform: e.platform,
                        last_ms: now_ms,
                        lost,
                    },
                );
            }
        }
    }

    /// One `Status lost silent` per tab that has been quiet for 45 s, the first time it is.
    pub fn tick(&mut self, now_ms: u64) -> Vec<ReaderEvent> {
        let mut out = Vec::new();
        for (tab, t) in self.tabs.iter_mut() {
            if !t.lost && now_ms.saturating_sub(t.last_ms) >= SILENCE_MS {
                t.lost = true;
                out.push(ReaderEvent {
                    t_ms: now_ms,
                    platform: t.platform,
                    kind: ReaderKind::Status {
                        readers: Readers::Lost,
                        reason: "silent".into(),
                    },
                    tab: *tab,
                });
            }
        }
        out.sort_by_key(|e| e.tab);
        out
    }
}

/// Moves reader events onto the meeting clock for naming (t7 Task 5b's `ReaderEventAi`): `t_ms` goes
/// from Unix milliseconds to milliseconds since the meeting started, the clock segments use. Events
/// from before the start count as 0, and the clock never runs backward: an event stamped earlier
/// than one already converted (the browser's wall clock stepped back) takes that one's time. An
/// event stamped more than `FUTURE_SLACK_MS` past the audio's own (monotonic) clock takes the audio
/// clock's time instead: one bad stamp can't push the clock ahead (Verification B M2), and after a
/// wall-clock step forward the events still arrive, timed by the audio clock (M-3). One clock per
/// meeting, kept with it (L1).
pub struct MeetingClock {
    start_unix_ms: u64,
    origin: std::time::Instant,
    last_ms: u64,
}

/// How far past the audio's clock a reader event may be stamped (two clocks, one PC).
pub const FUTURE_SLACK_MS: u64 = 10_000;

impl MeetingClock {
    /// `start_unix_ms` and `origin` are the same moment: the meeting's start on the wall clock and
    /// the audio's origin.
    pub fn new(start_unix_ms: u64, origin: std::time::Instant) -> MeetingClock {
        MeetingClock {
            start_unix_ms,
            origin,
            last_ms: 0,
        }
    }

    /// One event for naming, or `None` for what naming doesn't use: a kind this core doesn't know (a
    /// newer extension's) and the options page's pairing test, which isn't a call.
    pub fn convert(&mut self, e: &ReaderEvent) -> Option<ai::ReaderEventAi> {
        let now_ms = self.origin.elapsed().as_millis() as u64;
        self.convert_at(e, now_ms)
    }

    /// `convert`, with the audio's clock (ms since the origin) given.
    pub fn convert_at(&mut self, e: &ReaderEvent, now_ms: u64) -> Option<ai::ReaderEventAi> {
        let kind = match &e.kind {
            ReaderKind::Unknown => return None,
            ReaderKind::Status { reason, .. } if reason == "pairing-test" => return None,
            ReaderKind::Participants { names } => ai::ReaderKind::Participants {
                names: names.clone(),
            },
            ReaderKind::Speaking { name } => ai::ReaderKind::Speaking { name: name.clone() },
            ReaderKind::Caption { name, text } => ai::ReaderKind::Caption {
                name: name.clone(),
                text: text.clone(),
            },
            ReaderKind::Status { readers, reason } => ai::ReaderKind::Status {
                readers: match readers {
                    Readers::Ok => ai::Readers::Ok,
                    Readers::Lost => ai::Readers::Lost,
                },
                reason: reason.clone(),
            },
        };
        let mut t_ms = e.t_ms.saturating_sub(self.start_unix_ms);
        if t_ms > now_ms.saturating_add(FUTURE_SLACK_MS) {
            log::debug!("meeting: a reader event stamped {t_ms} ms at {now_ms} ms takes {now_ms}");
            t_ms = now_ms;
        }
        self.last_ms = self.last_ms.max(t_ms);
        Some(ai::ReaderEventAi {
            t_ms: self.last_ms,
            platform: match e.platform {
                Platform::Meet => ai::Platform::Meet,
                Platform::Zoom => ai::Platform::Zoom,
            },
            kind,
            tab: e.tab,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(tab: i64, kind: ReaderKind) -> ReaderEvent {
        ReaderEvent {
            t_ms: 0,
            platform: Platform::Meet,
            kind,
            tab: Some(tab),
        }
    }
    fn ok() -> ReaderKind {
        ReaderKind::Status {
            readers: Readers::Ok,
            reason: "participants".into(),
        }
    }

    #[test]
    fn a_tab_quiet_for_45s_is_lost_once() {
        let mut w = ReaderWatch::default();
        w.observe(&ev(1, ok()), 1_000);
        assert!(w.tick(45_999).is_empty());
        let lost = w.tick(46_000);
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].tab, Some(1));
        assert_eq!(
            lost[0].kind,
            ReaderKind::Status {
                readers: Readers::Lost,
                reason: "silent".into()
            }
        );
        assert!(w.tick(90_000).is_empty(), "reported once per silence");
        w.observe(&ev(1, ok()), 91_000);
        assert!(w.tick(100_000).is_empty());
        assert_eq!(w.tick(136_000).len(), 1, "a new silence is reported again");
    }

    #[test]
    fn scoped_per_tab() {
        let mut w = ReaderWatch::default();
        w.observe(&ev(1, ok()), 0);
        w.observe(&ev(2, ok()), 0);
        w.observe(&ev(2, ok()), 30_000);
        let lost = w.tick(50_000);
        assert_eq!(
            lost.iter().map(|e| e.tab).collect::<Vec<_>>(),
            vec![Some(1)]
        );
    }

    #[test]
    fn leaving_the_call_or_the_pairing_test_is_never_reported_as_silence() {
        let mut w = ReaderWatch::default();
        w.observe(&ev(1, ok()), 0);
        w.observe(
            &ev(
                1,
                ReaderKind::Status {
                    readers: Readers::Lost,
                    reason: "not-in-call".into(),
                },
            ),
            1_000,
        );
        w.observe(
            &ReaderEvent {
                tab: None,
                ..ev(
                    0,
                    ReaderKind::Status {
                        readers: Readers::Ok,
                        reason: "pairing-test".into(),
                    },
                )
            },
            1_000,
        );
        assert!(w.tick(100_000).is_empty());
    }

    #[test]
    fn an_extension_lost_status_is_not_repeated_as_silence() {
        let mut w = ReaderWatch::default();
        w.observe(
            &ev(
                1,
                ReaderKind::Status {
                    readers: Readers::Lost,
                    reason: "no-match".into(),
                },
            ),
            0,
        );
        assert!(w.tick(100_000).is_empty());
    }

    /// An audio clock far past every event, for tests that aren't about the future cap.
    const LATER: u64 = u64::MAX / 2;

    fn event(t_ms: u64, kind: ReaderKind, tab: Option<i64>) -> ReaderEvent {
        ReaderEvent {
            t_ms,
            platform: Platform::Zoom,
            kind,
            tab,
        }
    }

    /// Phase B (VB diarize review): reader events reach naming on the meeting clock, tab and all.
    #[test]
    fn reader_events_move_onto_the_meeting_clock() {
        let start = 1_764_000_000_000;
        let mut clock = MeetingClock::new(start, std::time::Instant::now());
        let speaking = event(
            start + 65_000,
            ReaderKind::Speaking { name: "Ada".into() },
            Some(7),
        );
        assert_eq!(
            clock.convert_at(&speaking, LATER),
            Some(ai::ReaderEventAi {
                t_ms: 65_000,
                platform: ai::Platform::Zoom,
                kind: ai::ReaderKind::Speaking { name: "Ada".into() },
                tab: Some(7),
            })
        );
        let lost = event(
            start + 70_000,
            ReaderKind::Status {
                readers: Readers::Lost,
                reason: "silent".into(),
            },
            None,
        );
        let got = clock.convert_at(&lost, LATER).unwrap();
        assert_eq!(
            (got.t_ms, got.kind, got.tab),
            (
                70_000,
                ai::ReaderKind::Status {
                    readers: ai::Readers::Lost,
                    reason: "silent".into()
                },
                None
            )
        );
        let caption = ReaderKind::Caption {
            name: "Ada".into(),
            text: "hi".into(),
        };
        let participants = ReaderKind::Participants {
            names: vec!["Ada".into(), "Sam".into()],
        };
        for kind in [caption, participants] {
            assert!(clock
                .convert_at(&event(start + 71_000, kind, Some(7)), LATER)
                .is_some());
        }
    }

    #[test]
    fn unknown_kinds_and_the_pairing_test_are_dropped() {
        let mut clock = MeetingClock::new(0, std::time::Instant::now());
        assert_eq!(
            clock.convert_at(&event(5, ReaderKind::Unknown, Some(1)), LATER),
            None
        );
        let pairing = ReaderKind::Status {
            readers: Readers::Ok,
            reason: "pairing-test".into(),
        };
        assert_eq!(clock.convert_at(&event(5, pairing, None), LATER), None);
    }

    #[test]
    fn the_meeting_clock_starts_at_zero_and_never_runs_backward() {
        let start = 1_000_000;
        let mut clock = MeetingClock::new(start, std::time::Instant::now());
        let at = |clock: &mut MeetingClock, t| {
            clock
                .convert_at(
                    &event(t, ReaderKind::Speaking { name: "Ada".into() }, None),
                    LATER,
                )
                .unwrap()
                .t_ms
        };
        assert_eq!(at(&mut clock, start - 3_000), 0, "before the start");
        assert_eq!(at(&mut clock, start + 10_000), 10_000);
        assert_eq!(
            at(&mut clock, start + 4_000),
            10_000,
            "the browser clock stepped back"
        );
        assert_eq!(at(&mut clock, start + 12_000), 12_000);
    }

    /// VB M2: one event stamped far in the future is dropped; it doesn't push the clock ahead.
    #[test]
    fn a_future_stamp_takes_the_audio_clock_and_does_not_push_it() {
        let start = 1_000_000;
        let mut clock = MeetingClock::new(start, std::time::Instant::now());
        let speaking = |t| event(t, ReaderKind::Speaking { name: "Ada".into() }, None);
        assert_eq!(
            clock
                .convert_at(&speaking(start + 3_600_000), 5_000)
                .map(|e| e.t_ms),
            Some(5_000)
        );
        assert_eq!(
            clock
                .convert_at(&speaking(start + 14_000), 5_000)
                .map(|e| e.t_ms),
            Some(14_000),
            "inside the slack"
        );
        assert_eq!(
            clock
                .convert_at(&speaking(start + 20_000), 21_000)
                .map(|e| e.t_ms),
            Some(20_000)
        );
    }

    /// VB M-3: after the wall clock steps forward more than the slack, events still arrive, timed
    /// by the audio clock, in order.
    #[test]
    fn a_wall_clock_step_forward_keeps_events_coming() {
        let start = 1_000_000;
        let mut clock = MeetingClock::new(start, std::time::Instant::now());
        let speaking = |t| event(t, ReaderKind::Speaking { name: "Ada".into() }, None);
        let step = 60_000; // the PC's clock jumped a minute ahead at 10 s
        let times: Vec<u64> = [
            (10_000, 10_000),
            (11_000, 11_000 + step),
            (12_000, 12_000 + step),
        ]
        .into_iter()
        .map(|(now, t)| clock.convert_at(&speaking(start + t), now).unwrap().t_ms)
        .collect();
        assert_eq!(times, vec![10_000, 11_000, 12_000]);
    }

    /// d237: the page events are kept beside the meeting's audio, on its clock, for naming. A line
    /// a crash cut short is skipped.
    #[test]
    fn kept_events_come_back_for_naming() {
        let dir = std::env::temp_dir().join(format!("whisper-readers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(kept(&dir).is_empty(), "none kept yet");
        let speaking = ev(4, ReaderKind::Speaking { name: "Ada".into() });
        keep(&dir, &speaking, 1_500).unwrap();
        keep(&dir, &speaking, 2_500).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(EVENTS_FILE))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"{\"t_ms\":9,\"plat"))
            .unwrap();
        let got = kept(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let times: Vec<u64> = got.iter().map(|e| e.t_ms).collect();
        assert_eq!(times, [1_500, 2_500]);
        assert_eq!(got[0].tab, Some(4));
        assert_eq!(got[0].kind, ai::ReaderKind::Speaking { name: "Ada".into() });
    }
}
