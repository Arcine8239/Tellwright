//! Naming segments from page events, diarization and remembered voices (t7 Task 5 part 2, M2-ASR).
//!
//! Order of trust for a call segment: the page's active-speaker indicator, then a matching caption,
//! then its voice cluster (named by the page elsewhere in the meeting, or by a remembered voice),
//! then "Speaker N". The mic is the user, unless it is a call voice bleeding into the mic.

use super::asr::{Segment, Track};
use super::diarize::Turn;
use super::{ReaderEventAi, ReaderKind, Readers};
use std::collections::{HashMap, HashSet};

/// Where a speaker's name came from (the `speakers.source` column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameSource {
    Page,
    Voice,
    Rename,
    User,
    /// "Speaker N": nobody knows yet; the UI invites a rename.
    Unknown,
}

/// A segment with its speaker's name. `emb` is the speaker embedding, kept so a rename after the
/// audio is deleted can still be remembered.
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub seg: Segment,
    pub name: String,
    pub source: NameSource,
    pub emb: Option<Vec<f32>>,
}

/// Cosine similarity at which two embeddings count as the same voice. Decision 37, from M2-SPIKE
/// (CAM++ on 64 solo turns of 2-10 s, AMI ES2004a): at 0.45 none of 1500 different-speaker pairs
/// matched and 94% of same-speaker pairs did (0.5 matched 89%). A wrong name is worse than an
/// unnamed voice.
pub const VOICE_MATCH: f32 = 0.45;
/// Core's wiring marks a mic segment `bleed` when the call track's energy over it is at least this
/// many times the mic's. Decision 37, provisional until M2-SPIKE Step 3 (speakers, mic, echo
/// cancellation on and off): on the AMI headset proxy, 3 marks 10% of the user's own speech as
/// bleed (0.3 marked 32%) and still catches 89% of others' speech.
pub const BLEED_ENERGY_RATIO: f32 = 3.0;
/// An active-speaker event holds for this long unless its tab's next speaker, or its tab's readers
/// going lost, ends it first. The page doesn't repeat the event while the same person talks, so it
/// holds longer while the voice that was speaking when it lit keeps talking (VB M3).
const SPEAKING_HOLD_MS: u64 = 20_000;
/// A pause between one voice's diarized turns that still counts as the same turn (VB M3).
const TURN_GAP_MS: u64 = 2_000;
/// Share of a cluster's speech one indicator name must cover to name the cluster (VB M2).
/// Decision 37, provisional until live calls (CR1, CR3) show a real page indicator's share clears
/// it: on three AMI meetings (M2-SPIKE cluster purity) it sits above every runner-up share
/// measured (up to 0.33) and below every main speaker's share (0.71 and up).
const MIN_VOTE_SHARE: f32 = 0.4;
/// A caption may arrive this long before a segment starts or after it ends.
const CAPTION_BEFORE_MS: u64 = 5_000;
const CAPTION_AFTER_MS: u64 = 10_000;
/// Share of a caption's words that must be in the segment.
const CAPTION_MATCH: f32 = 0.6;

/// Names every segment, in the order given. `seg_embs` runs parallel to `segs` (`Some` for mic
/// segments with bleed); `clusters` holds each diarization cluster's mean embedding; event times
/// are on the meeting clock. Page events are trusted per tab (see `Trust`).
pub fn assign(
    segs: &[Segment],
    seg_embs: &[Option<Vec<f32>>],
    events: &[ReaderEventAi],
    turns: &[Turn],
    clusters: &[(u32, Vec<f32>)],
    voices: &[(String, Vec<f32>)],
    user: &str,
) -> Vec<Named> {
    let mut events: Vec<&ReaderEventAi> = events.iter().collect();
    events.sort_by_key(|e| e.t_ms);
    let trust = Trust::new(&events);
    let speaking = speaking_spans(&events, &trust, turns, user);
    let captions: Vec<(u64, String, HashSet<String>)> = events
        .iter()
        .filter(|e| trust.trusted(e.tab, e.t_ms))
        .filter_map(|e| match &e.kind {
            ReaderKind::Caption { name, text } => {
                Some((e.t_ms, call_name(name, user)?, words(text)))
            }
            _ => None,
        })
        .collect();
    let cluster_names = cluster_names(turns, &speaking, &trust, clusters, voices);
    let voice_of = |e: &[f32]| -> Option<String> {
        voices
            .iter()
            .map(|(n, v)| (n, cosine(e, v)))
            .filter(|(_, s)| *s >= VOICE_MATCH)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(n, _)| n.clone())
    };
    let emb_of = |c: u32| {
        clusters
            .iter()
            .find(|(id, _)| *id == c)
            .map(|(_, e)| e.clone())
    };

    // Walk in order of speech so "Speaker N" numbers follow first speech.
    let mut order: Vec<usize> = (0..segs.len()).collect();
    order.sort_by_key(|&i| segs[i].start_ms);
    let mut unknown: HashMap<Option<u32>, usize> = HashMap::new();
    let mut speaker_n = |key: Option<u32>| {
        let next = unknown.len() + 1;
        format!("Speaker {}", *unknown.entry(key).or_insert(next))
    };
    let mut out: Vec<Option<Named>> = vec![None; segs.len()];
    for i in order {
        let seg = &segs[i];
        let named = |name: String, source, emb| Named {
            seg: seg.clone(),
            name,
            source,
            emb,
        };
        let seg_emb = seg_embs.get(i).cloned().flatten();
        if seg.track == Track::Mic {
            let bleed: Option<Vec<f32>> = if seg.bleed { seg_emb.clone() } else { None };
            let near = bleed.as_deref().and_then(|e| {
                clusters
                    .iter()
                    .map(|(c, ce)| (*c, cosine(e, ce)))
                    .filter(|(_, s)| *s >= VOICE_MATCH)
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(c, _)| c)
            });
            out[i] = Some(match (bleed, near) {
                // A call voice heard through the mic is that voice's speaker, named or "Speaker N",
                // never the user (VB M1).
                (Some(_), Some(c)) => match cluster_names.get(&c) {
                    Some((name, by_page)) => {
                        let source = if *by_page {
                            NameSource::Page
                        } else {
                            NameSource::Voice
                        };
                        named(name.clone(), source, seg_emb)
                    }
                    None => named(speaker_n(Some(c)), NameSource::Unknown, seg_emb),
                },
                (Some(e), None) => match voice_of(e.as_slice()) {
                    Some(name) => named(name, NameSource::Voice, seg_emb),
                    None => named(user.to_string(), NameSource::User, None),
                },
                (None, _) => named(user.to_string(), NameSource::User, None),
            });
            continue;
        }

        let cluster = turns
            .iter()
            .map(|t| {
                (
                    t.cluster,
                    overlap((seg.start_ms, seg.end_ms), (t.start_ms, t.end_ms)),
                )
            })
            .filter(|(_, ms)| *ms > 0)
            .max_by_key(|(_, ms)| *ms)
            .map(|(c, _)| c);
        let emb = cluster.and_then(emb_of);
        let mid = seg.start_ms + seg.end_ms.saturating_sub(seg.start_ms) / 2;
        let healthy = trust.healthy(mid);

        let direct = healthy
            .then(|| indicator(seg, &speaking).or_else(|| caption(seg, &captions)))
            .flatten();
        let found = direct.map(|n| (n, NameSource::Page)).or_else(|| {
            let (name, by_page) = cluster_names.get(&cluster?)?;
            // In a lost span the cluster's page name is still known by voice, not by the page.
            let source = if *by_page && healthy {
                NameSource::Page
            } else {
                NameSource::Voice
            };
            Some((name.clone(), source))
        });
        out[i] = Some(match found {
            Some((name, source)) => named(name, source, emb),
            None => named(speaker_n(cluster), NameSource::Unknown, emb),
        });
    }
    out.into_iter()
        .map(|n| n.expect("every segment named"))
        .collect()
}

/// A page name that may name call-track speech: none for a blank one (Zoom's unmatched speaker,
/// VB M5), and none for the user, shown as Meet's "You" or by their own name, since the user is
/// never on the call track. The user's spans still end the span before them, but never vote on a
/// cluster or name a call segment, so a stranger's backchannel can't become the user's (VB R2-M1).
fn call_name(name: &str, user: &str) -> Option<String> {
    let name = name.trim();
    let is_user = name.eq_ignore_ascii_case("you") || name.eq_ignore_ascii_case(user.trim());
    (!name.is_empty() && !is_user).then(|| name.to_string())
}

/// Each cluster's name, with whether the page gave it: the indicator name covering at least
/// `MIN_VOTE_SHARE` of the cluster's speech in trusted page time (so a long lost span or a
/// caption-only tab can't dilute it), else a remembered voice. Each name goes to one cluster only,
/// the best-scoring one, ties to the lower cluster id (VB M2).
fn cluster_names(
    turns: &[Turn],
    speaking: &[(u64, u64, String)],
    trust: &Trust,
    clusters: &[(u32, Vec<f32>)],
    voices: &[(String, Vec<f32>)],
) -> HashMap<u32, (String, bool)> {
    let mut total: HashMap<u32, u64> = HashMap::new();
    let mut votes: HashMap<(u32, &str), u64> = HashMap::new();
    for t in turns {
        *total.entry(t.cluster).or_default() += trust.page_ms(t.start_ms, t.end_ms);
        for (a, b, name) in speaking {
            let ms = overlap((t.start_ms, t.end_ms), (*a, *b));
            if ms > 0 {
                *votes.entry((t.cluster, name.as_str())).or_default() += ms;
            }
        }
    }
    let mut by_page: Vec<(f32, u64, u32, &str)> = votes
        .iter()
        .filter_map(|(&(c, name), &ms)| {
            let share = ms as f32 / total.get(&c).copied().unwrap_or(0).max(ms) as f32;
            (share >= MIN_VOTE_SHARE).then_some((share, ms, c, name))
        })
        .collect();
    by_page.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(b.3))
    });
    let mut named: HashMap<u32, (String, bool)> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for (_, _, c, name) in by_page {
        if !named.contains_key(&c) && used.insert(name.to_string()) {
            named.insert(c, (name.to_string(), true));
        }
    }
    let mut by_voice: Vec<(f32, u32, &str)> = clusters
        .iter()
        .flat_map(|(c, ce)| {
            voices
                .iter()
                .map(move |(n, v)| (cosine(ce, v), *c, n.as_str()))
        })
        .filter(|(s, _, _)| *s >= VOICE_MATCH)
        .collect();
    by_voice.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(b.2)));
    for (_, c, name) in by_voice {
        if !named.contains_key(&c) && used.insert(name.to_string()) {
            named.insert(c, (name.to_string(), false));
        }
    }
    named
}

/// A browser tab, as `ReaderEventAi::tab`; `None` is one tab of its own.
type Tab = Option<i64>;

/// Which page events to believe. "Readers lost" is scoped per tab (chief of staff ruling): a tab
/// that loses its readers (a second meeting tab closing, a page change) distrusts only its own
/// events, never another tab's.
struct Trust {
    /// Per tab, the spans [start, end) in which its readers were lost.
    lost: HashMap<Tab, Vec<(u64, u64)>>,
    /// Per meeting tab (one that ever sent a speaker or a caption), the time of its first event.
    meeting_first: HashMap<Tab, u64>,
    /// Trusted speaker and caption events, in time order, as (time, tab): which tab is the call.
    active: Vec<(u64, Tab)>,
    /// Tabs that ever sent an active speaker: only their time can vote on a cluster's name.
    speakers: HashSet<Tab>,
    /// Every event time, sorted and unique: trust only changes at these.
    times: Vec<u64>,
}

impl Trust {
    /// `events` must be sorted by time.
    fn new(events: &[&ReaderEventAi]) -> Trust {
        let mut lost: HashMap<Tab, Vec<(u64, u64)>> = HashMap::new();
        let mut since: HashMap<Tab, u64> = HashMap::new();
        let mut first: HashMap<Tab, u64> = HashMap::new();
        let mut meeting: HashSet<Tab> = HashSet::new();
        let mut speakers: HashSet<Tab> = HashSet::new();
        for e in events {
            first.entry(e.tab).or_insert(e.t_ms);
            if matches!(e.kind, ReaderKind::Speaking { .. }) {
                speakers.insert(e.tab);
            }
            let readers = match &e.kind {
                ReaderKind::Status { readers, .. } => readers,
                ReaderKind::Speaking { .. } | ReaderKind::Caption { .. } => {
                    meeting.insert(e.tab);
                    continue;
                }
                ReaderKind::Participants { .. } => continue,
            };
            match readers {
                Readers::Lost => {
                    since.entry(e.tab).or_insert(e.t_ms);
                }
                Readers::Ok => {
                    if let Some(a) = since.remove(&e.tab) {
                        lost.entry(e.tab).or_default().push((a, e.t_ms));
                    }
                }
            }
        }
        for (tab, a) in since {
            lost.entry(tab).or_default().push((a, u64::MAX));
        }
        first.retain(|tab, _| meeting.contains(tab));
        let mut times: Vec<u64> = events.iter().map(|e| e.t_ms).collect();
        times.dedup();
        let mut trust = Trust {
            lost,
            meeting_first: first,
            active: Vec::new(),
            speakers,
            times,
        };
        let active = events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    ReaderKind::Speaking { .. } | ReaderKind::Caption { .. }
                )
            })
            .filter(|e| trust.trusted(e.tab, e.t_ms))
            .map(|e| (e.t_ms, e.tab))
            .collect();
        trust.active = active;
        trust
    }

    /// Whether an event from `tab` at `t` is believed: its own tab's readers weren't lost then.
    fn trusted(&self, tab: Tab, t: u64) -> bool {
        !self
            .lost
            .get(&tab)
            .is_some_and(|spans| spans.iter().any(|&(a, b)| t >= a && t < b))
    }

    /// Whether the page can name speech at `t`: the call's tab (the last one to send a trusted
    /// speaker or caption by then) still has its readers. A tab that never sent either (a pairing
    /// test) can't keep the meeting healthy (VB M4). With no meeting tab seen yet there is nothing
    /// to distrust.
    fn healthy(&self, t: u64) -> bool {
        if let Some(&(_, tab)) = self.active.iter().rev().find(|(at, _)| *at <= t) {
            return self.trusted(tab, t);
        }
        let seen: Vec<Tab> = self
            .meeting_first
            .iter()
            .filter(|&(_, &f)| f <= t)
            .map(|(&tab, _)| tab)
            .collect();
        seen.is_empty() || seen.iter().any(|&tab| self.trusted(tab, t))
    }

    /// Whether `t` is trusted page time: the call's tab (as in `healthy`) shows active speakers and
    /// still has its readers. Before any trusted speaker or caption, nothing could vote.
    fn page_time(&self, t: u64) -> bool {
        self.active
            .iter()
            .rev()
            .find(|(at, _)| *at <= t)
            .is_some_and(|&(_, tab)| self.speakers.contains(&tab) && self.trusted(tab, t))
    }

    /// How much of [a, b) is trusted page time. It only changes at event times, so each piece
    /// between them is judged at its start.
    fn page_ms(&self, a: u64, b: u64) -> u64 {
        let mut cuts: Vec<u64> = vec![a];
        cuts.extend(self.times.iter().copied().filter(|&t| t > a && t < b));
        cuts.push(b);
        cuts.windows(2)
            .filter(|w| w[1] > w[0] && self.page_time(w[0]))
            .map(|w| w[1] - w[0])
            .sum()
    }
}

/// Who the page showed as speaking, and when: each trusted speaking event until its own tab's next
/// speaking event or its own tab's readers going lost. A `Status` with readers ok never ends a span
/// (chief of staff ruling), and another tab's events never do. Past `SPEAKING_HOLD_MS` the span
/// holds only while the voice speaking when it lit keeps talking (VB M3). Blank names and the user
/// end the span before them but name nobody (see `call_name`).
fn speaking_spans(
    events: &[&ReaderEventAi],
    trust: &Trust,
    turns: &[Turn],
    user: &str,
) -> Vec<(u64, u64, String)> {
    let mut turns: Vec<&Turn> = turns.iter().collect();
    turns.sort_by_key(|t| (t.start_ms, t.end_ms));
    let mut spans = Vec::new();
    for (i, e) in events.iter().enumerate() {
        let ReaderKind::Speaking { name } = &e.kind else {
            continue;
        };
        if !trust.trusted(e.tab, e.t_ms) {
            continue;
        }
        let Some(name) = call_name(name, user) else {
            continue;
        };
        let next = events[i + 1..]
            .iter()
            .filter(|n| n.tab == e.tab)
            .find(|n| {
                matches!(
                    n.kind,
                    ReaderKind::Speaking { .. }
                        | ReaderKind::Status {
                            readers: Readers::Lost,
                            ..
                        }
                )
            })
            .map_or(u64::MAX, |n| n.t_ms);
        let mut end = next.min(e.t_ms.saturating_add(SPEAKING_HOLD_MS));
        if end < next {
            // The voice that held most of the first stretch, and its turns running on from it.
            let mut held: HashMap<u32, u64> = HashMap::new();
            for t in &turns {
                *held.entry(t.cluster).or_default() +=
                    overlap((t.start_ms, t.end_ms), (e.t_ms, end));
            }
            let voice = held
                .into_iter()
                .filter(|(_, ms)| *ms > 0)
                .max_by_key(|(c, ms)| (*ms, std::cmp::Reverse(*c)))
                .map(|(c, _)| c);
            if let Some(c) = voice {
                for t in turns.iter().filter(|t| t.cluster == c) {
                    if t.start_ms <= end.saturating_add(TURN_GAP_MS) && t.end_ms > end {
                        end = t.end_ms.min(next);
                    }
                }
            }
        }
        spans.push((e.t_ms, end, name));
    }
    spans
}

/// The indicator's name covering most of the segment, if it covers at least a third of it.
fn indicator(seg: &Segment, speaking: &[(u64, u64, String)]) -> Option<String> {
    let mut by_name: HashMap<&str, u64> = HashMap::new();
    for (a, b, name) in speaking {
        *by_name.entry(name.as_str()).or_default() += overlap((seg.start_ms, seg.end_ms), (*a, *b));
    }
    let (name, ms) = by_name
        .into_iter()
        .max_by_key(|(n, ms)| (*ms, std::cmp::Reverse(*n)))?;
    let len = seg.end_ms.saturating_sub(seg.start_ms).max(1);
    (ms * 3 >= len && ms > 0).then(|| name.to_string())
}

/// The name on a caption near the segment whose words are mostly in it.
fn caption(seg: &Segment, captions: &[(u64, String, HashSet<String>)]) -> Option<String> {
    let said = words(&seg.text);
    captions
        .iter()
        .filter(|(t, _, w)| {
            t.saturating_add(CAPTION_BEFORE_MS) >= seg.start_ms
                && *t <= seg.end_ms.saturating_add(CAPTION_AFTER_MS)
                && !w.is_empty()
        })
        .map(|(_, name, w)| (name, w.intersection(&said).count() as f32 / w.len() as f32))
        .filter(|(_, share)| *share >= CAPTION_MATCH)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(n, _)| n.clone())
}

fn words(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn overlap((a0, a1): (u64, u64), (b0, b1): (u64, u64)) -> u64 {
    a1.min(b1).saturating_sub(a0.max(b0))
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}
