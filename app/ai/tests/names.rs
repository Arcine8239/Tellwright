//! t7 Task 5 part 2: naming segments from page events, diarization and remembered voices.
//! Synthetic inputs only; the model-suite accuracy check comes with the spike recording.

use whisper_ai::meeting::asr::{Segment, Track};
use whisper_ai::meeting::diarize::Turn;
use whisper_ai::meeting::names::{assign, NameSource, Named};
use whisper_ai::meeting::{Platform, ReaderEventAi, ReaderKind, Readers};

const USER: &str = "Alex";

fn seg(track: Track, start_s: u64, end_s: u64, text: &str, bleed: bool) -> Segment {
    Segment {
        track,
        start_ms: start_s * 1000,
        end_ms: end_s * 1000,
        text: text.into(),
        bleed,
    }
}

fn call(start_s: u64, end_s: u64, text: &str) -> Segment {
    seg(Track::Call, start_s, end_s, text, false)
}

/// An event from the call's tab (tab 1).
fn ev(t_s: u64, kind: ReaderKind) -> ReaderEventAi {
    tab_ev(1, t_s, kind)
}

fn tab_ev(tab: i64, t_s: u64, kind: ReaderKind) -> ReaderEventAi {
    ReaderEventAi {
        t_ms: t_s * 1000,
        platform: Platform::Meet,
        kind,
        tab: Some(tab),
    }
}

fn speaking(t_s: u64, name: &str) -> ReaderEventAi {
    tab_speaking(1, t_s, name)
}

fn tab_speaking(tab: i64, t_s: u64, name: &str) -> ReaderEventAi {
    tab_ev(tab, t_s, ReaderKind::Speaking { name: name.into() })
}

fn status(t_s: u64, readers: Readers) -> ReaderEventAi {
    tab_status(1, t_s, readers)
}

fn tab_status(tab: i64, t_s: u64, readers: Readers) -> ReaderEventAi {
    tab_ev(
        tab,
        t_s,
        ReaderKind::Status {
            readers,
            reason: "test".into(),
        },
    )
}

fn turn(start_s: u64, end_s: u64, cluster: u32) -> Turn {
    Turn {
        start_ms: start_s * 1000,
        end_ms: end_s * 1000,
        cluster,
    }
}

const A: [f32; 3] = [1.0, 0.0, 0.0];
const B: [f32; 3] = [0.0, 1.0, 0.0];
const C: [f32; 3] = [0.0, 0.0, 1.0];

fn clusters() -> Vec<(u32, Vec<f32>)> {
    vec![(0, A.to_vec()), (1, B.to_vec()), (2, C.to_vec())]
}

fn names(out: &[Named]) -> Vec<&str> {
    out.iter().map(|n| n.name.as_str()).collect()
}

#[test]
fn page_speaker_names_segment() {
    let segs = [call(10, 14, "The budget is fine.")];
    let out = assign(
        &segs,
        &[None],
        &[speaking(9, "Priya")],
        &[turn(10, 14, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].name, "Priya");
    assert_eq!(out[0].source, NameSource::Page);
    assert_eq!(out[0].seg, segs[0]);
}

#[test]
fn mic_is_user() {
    let segs = [seg(Track::Mic, 5, 8, "Hi everyone.", false)];
    let out = assign(
        &segs,
        &[None],
        &[speaking(5, "Priya")],
        &[],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out[0].name, USER);
    assert_eq!(out[0].source, NameSource::User);
}

#[test]
fn mic_bleed_goes_by_voice() {
    // Priya talks on the call (cluster 0); her voice also reaches the laptop mic.
    let segs = [
        call(10, 14, "We cut travel by half."),
        seg(Track::Mic, 10, 14, "We cut travel by half.", true),
        seg(Track::Mic, 20, 23, "Sounds good to me.", false),
    ];
    let embs = [None, Some(vec![0.95, 0.1, 0.0]), None];
    let out = assign(
        &segs,
        &embs,
        &[speaking(9, "Priya")],
        &[turn(10, 14, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Priya", USER]);
    assert_eq!(out[1].emb.as_deref(), Some(&[0.95, 0.1, 0.0][..]));

    // Bleed whose voice matches no one on the call is still the user.
    let embs = [None, Some(C.to_vec()), None];
    let out = assign(
        &segs,
        &embs,
        &[speaking(9, "Priya")],
        &[turn(10, 14, 0)],
        &clusters()[..1],
        &[],
        USER,
    );
    assert_eq!(out[1].name, USER);
}

#[test]
fn named_keeps_embedding() {
    let segs = [
        call(0, 4, "one"),
        call(5, 9, "two"),
        seg(Track::Mic, 10, 12, "three", false),
    ];
    let turns = [turn(0, 4, 0), turn(5, 9, 1)];
    let out = assign(
        &segs,
        &[None, None, None],
        &[],
        &turns,
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out[0].emb.as_deref(), Some(&A[..]));
    assert_eq!(out[1].emb.as_deref(), Some(&B[..]));
    assert_eq!(out[2].emb, None, "the user's own mic is not diarized");
}

#[test]
fn no_events_falls_back() {
    // Cluster 1 is a remembered voice; clusters 2 and 0 are strangers, 2 speaking first.
    let segs = [
        call(0, 3, "a"),
        call(4, 7, "b"),
        call(8, 11, "c"),
        call(12, 15, "d"),
    ];
    let turns = [
        turn(0, 3, 2),
        turn(4, 7, 1),
        turn(8, 11, 0),
        turn(12, 15, 2),
    ];
    let voices = [("Sam".to_string(), vec![0.05, 0.99, 0.0])];
    let out = assign(
        &segs,
        &[None, None, None, None],
        &[],
        &turns,
        &clusters(),
        &voices,
        USER,
    );
    assert_eq!(names(&out), ["Speaker 1", "Sam", "Speaker 2", "Speaker 1"]);
    assert_eq!(out[1].source, NameSource::Voice);
    assert_eq!(out[0].source, NameSource::Unknown);
}

#[test]
fn captions_fill_gaps() {
    let segs = [call(30, 34, "let's ship it on march third")];
    let events = [ev(
        35,
        ReaderKind::Caption {
            name: "Jordan".into(),
            text: "Let's ship it on March third.".into(),
        },
    )];
    let out = assign(
        &segs,
        &[None],
        &events,
        &[turn(30, 34, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out[0].name, "Jordan");
    assert_eq!(out[0].source, NameSource::Page);

    // A caption with other words doesn't name it.
    let events = [ev(
        35,
        ReaderKind::Caption {
            name: "Jordan".into(),
            text: "Totally unrelated words here.".into(),
        },
    )];
    let out = assign(
        &segs,
        &[None],
        &events,
        &[turn(30, 34, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out[0].name, "Speaker 1");
}

#[test]
fn cluster_named_from_page_elsewhere() {
    // Priya's indicator lit only for her first turn; her later turn (same voice) still gets her name.
    let segs = [call(10, 14, "first"), call(40, 44, "later")];
    let turns = [turn(10, 14, 0), turn(40, 44, 0)];
    let events = [speaking(9, "Priya"), speaking(15, "Sam")];
    let out = assign(
        &segs,
        &[None, None],
        &events,
        &turns,
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Priya"]);
}

#[test]
fn readers_lost_span_uses_voices() {
    // The page reader is lost from 100 s to 200 s; a stale "Sam" indicator there is not trusted.
    let segs = [
        call(120, 124, "numbers look right"),
        call(210, 214, "back again"),
    ];
    let turns = [turn(120, 124, 0), turn(210, 214, 1)];
    let events = [
        status(100, Readers::Lost),
        speaking(119, "Sam"),
        status(200, Readers::Ok),
        speaking(209, "Mei"),
    ];
    let voices = [("Priya".to_string(), A.to_vec())];
    let out = assign(
        &segs,
        &[None, None],
        &events,
        &turns,
        &clusters(),
        &voices,
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Mei"]);
    assert_eq!(out[0].source, NameSource::Voice);
    assert_eq!(out[1].source, NameSource::Page);

    // No remembered voice: the lost span falls back to "Speaker N".
    let out = assign(
        &segs,
        &[None, None],
        &events,
        &turns,
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(out[0].name, "Speaker 1");
}

#[test]
fn status_ok_never_ends_speaking() {
    // Ruling: an `ok` heartbeat mid-turn leaves the speaker in place; only the next speaker or the
    // readers going lost ends a speaking span. No diarization, so only the indicator can name it.
    let segs = [call(12, 16, "still my turn")];
    let events = [speaking(10, "Priya"), status(11, Readers::Ok)];
    let out = assign(&segs, &[None], &events, &[], &[], &[], USER);
    assert_eq!(out[0].name, "Priya");
    assert_eq!(out[0].source, NameSource::Page);

    // The next speaker does end it.
    let events = [
        speaking(10, "Priya"),
        status(11, Readers::Ok),
        speaking(12, "Sam"),
    ];
    let out = assign(&segs, &[None], &events, &[], &[], &[], USER);
    assert_eq!(out[0].name, "Sam");

    // So does `lost`, and the page isn't trusted after it.
    let events = [speaking(10, "Priya"), status(11, Readers::Lost)];
    let out = assign(&segs, &[None], &events, &[], &[], &[], USER);
    assert_eq!(out[0].name, "Speaker 1");
    assert_eq!(out[0].source, NameSource::Unknown);
}

#[test]
fn readers_lost_is_per_tab() {
    // Tab 1 is the call. Tab 2, a second Meet tab, loses its readers at 100 s and never recovers.
    let segs = [call(106, 110, "first"), call(141, 145, "second")];
    let events = [
        tab_status(1, 90, Readers::Ok),
        tab_status(2, 95, Readers::Ok),
        tab_status(2, 100, Readers::Lost),
        tab_speaking(1, 105, "Priya"),
        tab_status(1, 120, Readers::Ok),
        tab_speaking(1, 130, "Mei"),
        // Stale: inside tab 2's own lost span, so not believed.
        tab_speaking(2, 140, "Sam"),
    ];
    let out = assign(&segs, &[None, None], &events, &[], &[], &[], USER);
    assert_eq!(names(&out), ["Priya", "Mei"]);
    assert!(out.iter().all(|n| n.source == NameSource::Page));

    // A tab's lost span still distrusts that tab's own events: with only tab 2, "Sam" is ignored
    // and the voice names the segment.
    let events = [
        tab_status(2, 95, Readers::Ok),
        tab_status(2, 100, Readers::Lost),
        tab_speaking(2, 140, "Sam"),
    ];
    let voices = [("Priya".to_string(), A.to_vec())];
    let out = assign(
        &segs[1..],
        &[None],
        &events,
        &[turn(141, 145, 0)],
        &clusters(),
        &voices,
        USER,
    );
    assert_eq!(out[0].name, "Priya");
    assert_eq!(out[0].source, NameSource::Voice);
}

/// The AI side's reader event shape mirrors core's (`app/core/src/ipc/meeting.rs`), minus core's
/// `#[serde(other)] Unknown`, which core drops instead of converting. The matches below are
/// exhaustive and name every field, so a variant or field added on one side fails to compile here
/// until both sides agree.
#[test]
fn reader_kind_mirrors_core() {
    fn kind(k: &ReaderKind) -> &'static str {
        match k {
            ReaderKind::Participants { names: _ } => "participants",
            ReaderKind::Speaking { name: _ } => "speaking",
            ReaderKind::Caption { name: _, text: _ } => "caption",
            ReaderKind::Status {
                readers: Readers::Ok,
                reason: _,
            } => "ok",
            ReaderKind::Status {
                readers: Readers::Lost,
                reason: _,
            } => "lost",
        }
    }
    fn platform(p: Platform) -> &'static str {
        match p {
            Platform::Meet => "meet",
            Platform::Zoom => "zoom",
        }
    }
    let ReaderEventAi {
        t_ms,
        platform: p,
        kind: k,
        tab,
    } = tab_speaking(7, 3, "Priya");
    assert_eq!(
        (t_ms, platform(p), kind(&k), tab),
        (3000, "meet", "speaking", Some(7))
    );
    assert_eq!(platform(Platform::Zoom), "zoom");

    // Participants and ok heartbeats never name anyone by themselves: Priya's span holds for 20 s
    // through the heartbeats, then the later segment is unknown.
    let events = [
        ev(
            5,
            ReaderKind::Participants {
                names: vec!["Priya".into(), "Sam".into()],
            },
        ),
        status(6, Readers::Ok),
        speaking(9, "Priya"),
        status(21, Readers::Ok),
        status(36, Readers::Ok),
    ];
    assert_eq!(
        events.iter().map(|e| kind(&e.kind)).collect::<Vec<_>>(),
        ["participants", "ok", "speaking", "ok", "ok"]
    );
    let segs = [call(10, 14, "hello"), call(40, 44, "later")];
    let out = assign(&segs, &[None, None], &events, &[], &[], &[], USER);
    assert_eq!(names(&out), ["Priya", "Speaker 1"]);
    assert_eq!(out[0].source, NameSource::Page);
    assert_eq!(out[1].source, NameSource::Unknown);
}

#[test]
fn no_diarization_still_names() {
    let segs = [call(10, 14, "with page"), call(50, 54, "without")];
    let out = assign(
        &segs,
        &[None, None],
        &[speaking(9, "Priya"), speaking(15, "Sam")],
        &[],
        &[],
        &[],
        USER,
    );
    assert_eq!(out[0].name, "Priya");
    assert_eq!(out[1].name, "Speaker 1");
    assert_eq!(out[1].emb, None);
}

// VB M1: a stranger on the call heard through the mic is that voice's "Speaker N", never the user.
#[test]
fn stranger_bleed_is_not_the_user() {
    // Cluster 2 talks on the call, unnamed by the page and by remembered voices.
    let segs = [
        call(10, 14, "the vendor said no"),
        seg(Track::Mic, 10, 14, "the vendor said no", true),
        seg(Track::Mic, 20, 23, "okay, noted", false),
    ];
    let embs = [None, Some(vec![0.0, 0.1, 0.95]), Some(C.to_vec())];
    let out = assign(
        &segs,
        &embs,
        &[],
        &[turn(10, 14, 2)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Speaker 1", "Speaker 1", USER]);
    assert_eq!(out[1].source, NameSource::Unknown);
    assert_eq!(out[1].emb.as_deref(), Some(&[0.0, 0.1, 0.95][..]));
    // Not marked bleed: the user, even with a voice that matches the call (VB: the bleed filter).
    assert_eq!(out[2].source, NameSource::User);
    assert_eq!(out[2].emb, None);
}

// VB M2: a 1 s overlap from a held indicator doesn't name a cluster, and one name goes to one
// cluster only, by page or by remembered voice.
#[test]
fn one_name_one_cluster() {
    // Priya's indicator holds 9 s to 29 s; Sam's cluster 1 starts at 28 s and talks to 40 s.
    let segs = [call(10, 14, "mine"), call(30, 40, "his")];
    let turns = [turn(10, 14, 0), turn(28, 40, 1)];
    let out = assign(
        &segs,
        &[None, None],
        &[speaking(9, "Priya")],
        &turns,
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Speaker 1"]);

    // Both clusters under Priya's indicator: only the one with more of its speech there is Priya.
    let segs = [
        call(60, 64, "later, cluster 0"),
        call(70, 74, "later, cluster 1"),
    ];
    let turns = [
        turn(10, 15, 0),
        turn(16, 19, 1),
        turn(60, 64, 0),
        turn(70, 74, 1),
    ];
    let out = assign(
        &segs,
        &[None, None],
        &[speaking(9, "Priya"), speaking(20, "")],
        &turns,
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Speaker 1"]);

    // Two clusters close to one remembered voice: the closer one gets it.
    let near_sam = [
        (0, A.to_vec()),
        (1, vec![0.1, 0.9, 0.1]),
        (3, vec![0.05, 0.99, 0.0]),
    ];
    let voices = [("Sam".to_string(), vec![0.0, 1.0, 0.0])];
    let segs = [call(0, 4, "a"), call(5, 9, "b")];
    let out = assign(
        &segs,
        &[None, None],
        &[],
        &[turn(0, 4, 1), turn(5, 9, 3)],
        &near_sam,
        &voices,
        USER,
    );
    assert_eq!(names(&out), ["Speaker 1", "Sam"]);
}

// VB M5: Zoom's blank name and Meet's "You" are never speaker names. VB R2-M1: the user is never
// on the call track, so "You" (or the user's own name) never names call speech, directly or by a
// cluster vote: a stranger talking under the user's indicator stays a stranger.
#[test]
fn blank_and_you_names() {
    let segs = [
        call(10, 14, "mm-hm, right"),
        call(30, 34, "let's ship it on march third"),
        call(50, 54, "the numbers look right"),
        call(70, 74, "later, the same voice as the first"),
    ];
    let events = [
        speaking(9, "You"),
        speaking(25, ""),
        ev(
            35,
            ReaderKind::Caption {
                name: "".into(),
                text: "Let's ship it on March third.".into(),
            },
        ),
        ev(
            55,
            ReaderKind::Caption {
                name: "You".into(),
                text: "The numbers look right.".into(),
            },
        ),
        speaking(68, USER),
    ];
    let out = assign(
        &segs,
        &[None, None, None, None],
        &events,
        &[turn(10, 14, 0), turn(70, 74, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(
        names(&out),
        ["Speaker 1", "Speaker 2", "Speaker 2", "Speaker 1"]
    );
    assert!(out
        .iter()
        .all(|n| !n.name.is_empty() && n.name != "You" && n.name != USER));
    assert!(out.iter().all(|n| n.source == NameSource::Unknown));
}

// VB M3: a monologue keeps its speaker past the 20 s hold while the same voice keeps talking.
// The long talker's cluster 0 has no page name (cluster 1 holds "Priya" with a cleaner share, and
// cluster 0's "Sam" share, 25 s of 144 s, is under 40%), so only the held indicator can name its
// late segment.
#[test]
fn long_turn_keeps_its_speaker() {
    let segs = [
        call(2, 6, "cluster 1 under Priya"),
        call(120, 124, "still going, two minutes in"),
        call(200, 204, "cluster 0 again, no indicator"),
    ];
    let turns = [
        turn(1, 7, 1),
        turn(8, 33, 0),
        turn(34, 80, 0),
        turn(81, 150, 0),
        turn(200, 204, 0),
    ];
    let events = [
        speaking(0, "Priya"),
        speaking(8, "Sam"),
        // Lit once at 33 s; the page doesn't repeat it while she talks to 150 s.
        speaking(33, "Priya"),
    ];
    let out = assign(&segs, &[None, None, None], &events, &turns, &[], &[], USER);
    assert_eq!(names(&out), ["Priya", "Priya", "Speaker 1"]);
    assert_eq!(out[1].source, NameSource::Page);
    assert_eq!(
        out[2].source,
        NameSource::Unknown,
        "cluster 0 has no page name"
    );

    // Without diarization the 20 s hold still ends it.
    let segs = [call(10, 14, "start"), call(100, 104, "still going")];
    let out = assign(
        &segs,
        &[None, None],
        &[speaking(9, "Priya")],
        &[],
        &[],
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Speaker 1"]);
}

// VB M4: a pairing-test tab that only says "ok" can't keep the meeting healthy once the call's tab
// is lost: a cluster named by the page earlier is then named by voice.
#[test]
fn pairing_tab_does_not_mask_a_lost_call_tab() {
    let pairing = |t_s: u64| ReaderEventAi {
        t_ms: t_s * 1000,
        platform: Platform::Meet,
        kind: ReaderKind::Status {
            readers: Readers::Ok,
            reason: "pairing test".into(),
        },
        tab: None,
    };
    let segs = [call(10, 14, "first"), call(60, 64, "after the tab is lost")];
    let events = [
        pairing(5),
        speaking(9, "Priya"),
        status(20, Readers::Lost),
        pairing(50),
    ];
    let out = assign(
        &segs,
        &[None, None],
        &events,
        &[turn(10, 14, 0), turn(60, 64, 0)],
        &clusters(),
        &[],
        USER,
    );
    assert_eq!(names(&out), ["Priya", "Priya"]);
    assert_eq!(out[0].source, NameSource::Page);
    assert_eq!(out[1].source, NameSource::Voice);
}

// VB: empty inputs, mismatched embedding sizes and NaN never panic or name anyone.
#[test]
fn odd_inputs_are_safe() {
    assert!(assign(&[], &[], &[], &[], &[], &[], USER).is_empty());
    let segs = [seg(Track::Mic, 0, 2, "hi", true), call(3, 5, "yo")];
    let out = assign(
        &segs,
        &[Some(vec![f32::NAN, 1.0])],
        &[],
        &[turn(3, 5, 0)],
        &[(0, vec![1.0, 0.0, 0.0])],
        &[("Sam".to_string(), vec![f32::NAN; 3])],
        USER,
    );
    assert_eq!(names(&out), [USER, "Speaker 1"]);
}
