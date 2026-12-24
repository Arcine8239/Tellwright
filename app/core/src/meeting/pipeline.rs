//! A stopped meeting's notes (t7-9, wiring t7 Task 8's last part): the two recorded tracks are
//! transcribed (Parakeet, the meetings model, or the address the user chose for meeting speech), merged, corrected by the user's words (Dict Backend's
//! t10 W2 seam), named (diarization, remembered voices, the user's mic) and summarized (the meeting
//! model, E4B), then written by `Meetings::finish`.
//!
//! It runs as the meeting's summarizer (`Meetings::set_summarizer`), on the thread `MeetingsConfig::after`
//! starts at the stop. Only the summary waits out the notes grace, right before it reads the notes
//! (`Meetings::final_notes`), so the grace overlaps transcription and naming (t7-grace-overlap).
//! Each heavy model is loaded for its step and dropped after it, so only one is resident at a time;
//! the meeting model itself is loaded and unloaded by the text models' lifecycle
//! (`models::Lifecycle`: loaded at the stop, unloaded when the run ends).
//!
//! A retry summarizes the transcript an earlier run stored; it transcribes the audio kept for it
//! (d170) only when no transcript was made. Once that audio is gone (its 30 days passed) the stored
//! transcript is all it has, rather than failing for want of audio.

use super::{files, flag_span, naming, session, Meetings, SummaryJob};
use crate::ai_config::AiFeature;
use crate::dictation::speech_choice;
use crate::ipc::meeting::{Segment as Row, TextModelState};
use anyhow::Context;
use std::collections::HashMap;
use std::path::Path;
use whisper_ai::meeting::asr::{self, MeetingSpeech, Segment, Track};
use whisper_ai::meeting::diarize::{self, Clustering, Turn};
use whisper_ai::meeting::names::{self, NameSource, Named};
use whisper_ai::meeting::summary::Flag;

/// Samples per millisecond at the meeting's sample rate.
const PER_MS: u64 = session::SAMPLE_RATE as u64 / 1_000;

/// A meeting's two tracks, 16 kHz mono from 0 ms on the meeting clock; a track that wasn't
/// recorded (no mic) is empty.
#[derive(Debug, Default)]
pub struct Audio {
    pub mic: Vec<f32>,
    pub call: Vec<f32>,
}

/// Speech to text for both tracks: `Speech` in the app, fakes in tests.
pub trait Asr {
    /// Every segment with words, from both tracks, each on the meeting clock, and how many audio
    /// frames were dropped on the way (0 when none).
    fn transcribe(&self, audio: &Audio) -> anyhow::Result<(Vec<Segment>, u64)>;

    /// As `transcribe`, allowed to end early with an error once `live` turns false (the run was
    /// superseded), so nothing more is sent to a service for it.
    fn transcribe_while(
        &self,
        audio: &Audio,
        live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)> {
        let _ = live;
        self.transcribe(audio)
    }
}

/// Who spoke when on the call track, and voice embeddings: the diarizer in the app.
pub trait Voices {
    fn turns(&self, call: &[f32], clustering: Clustering) -> anyhow::Result<Vec<Turn>>;
    fn embed(&self, pcm: &[f32]) -> anyhow::Result<Vec<f32>>;
}

/// What the summary is made from.
pub struct SummaryInput<'a> {
    /// The merge key for the model queue: the meeting's id.
    pub meeting_id: &'a str,
    pub notes: &'a str,
    pub flags: &'a [Flag],
    pub named: &'a [Named],
}

/// Corrects segment texts in place (the W2 seam).
pub type Replace = Box<dyn Fn(&mut [Segment]) + Send + Sync>;

/// Waits until the meeting model can take the summary (vc-t7-9-M1).
pub type Ready = Box<dyn Fn() -> anyhow::Result<()> + Send + Sync>;

type Loader<T> = Box<dyn Fn() -> anyhow::Result<Box<T>> + Send + Sync>;

/// The name of the service or computer a feature runs on now; `None` is this PC.
pub type RanOn = Box<dyn Fn(AiFeature) -> Option<String> + Send + Sync>;

/// The pipeline's steps. Loaders run once per meeting, and what they load is dropped after its step.
pub struct Steps {
    pub asr: Loader<dyn Asr>,
    pub voices: Loader<dyn Voices>,
    /// Corrects segment texts with the user's words (t10 W2). Runs on the merged segments, before
    /// naming and the summary, so both see the corrected names. A no-op until W2 lands.
    pub replace: Replace,
    /// Waits, for a bounded time, until the meeting model can take the summary (vc-t7-9-M1): after a
    /// failed run it was unloaded, and a retry's load takes seconds. `Err` says why it isn't there.
    pub model_ready: Ready,
    /// The summary's Markdown, or why there is none.
    pub summarize: Box<dyn Fn(SummaryInput<'_>) -> anyhow::Result<String> + Send + Sync>,
    /// Decision 93 point 3: a meeting too short for the model (`summary::too_little`: under 20
    /// words or 3 lines) gets its summary from code (`summary::too_short`). On in the app.
    pub skip_short: bool,
    /// Sleeps out the rest of the notes grace before the notes are read (t7-grace-overlap):
    /// `std::thread::sleep` in the app; tests record it.
    pub sleep: Box<dyn Fn(std::time::Duration) + Send + Sync>,
    /// Asked as transcription or a summary starts, and saved with what it made.
    pub ran_on: RanOn,
}

/// The W2 seam's default: leaves every segment as it is.
pub fn no_replacements() -> Replace {
    Box::new(|_| {})
}

/// Makes and writes meeting `job.id`'s notes: the transcript, its speakers and the summary. Every
/// outcome is reported to `m` (`finish`, or `summary_done` with the error), so the meeting never
/// stays `processing`. A panic is one of them (vc-t7-9-M2): it fails the meeting at once (retryable,
/// audio kept), which lets work mode go and unloads the meeting model, rather than holding both
/// until the stuck-summary expiry.
pub fn run(m: &Meetings, job: SummaryJob, steps: &Steps) {
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make_notes(m, job, steps)));
    if done.is_err() {
        log::error!("meeting {}: making its notes panicked", job.id);
        let failed = m.summary_done(
            job,
            Err("Making the notes stopped unexpectedly. Try again.".into()),
        );
        if let Err(e) = failed {
            log::warn!("meeting {}: the failure wasn't saved: {e:#}", job.id);
        }
    }
}

/// Why a run stopped early: work mode went off (or a newer run took over) while it went.
const SUPERSEDED: &str = "work mode went off; the notes are made at the next On";

fn make_notes(m: &Meetings, job: SummaryJob, steps: &Steps) {
    let id = job.id;
    // vc-hunt-L38: a run work mode Off superseded stops at its next step, so the CPU is let go and
    // the next On's run (which waits for this one) starts soon.
    let live = || m.is_current(job);
    let made = transcript(m, id, steps, &live);
    let reported = match made {
        Ok(t) => {
            // Where this run's transcript was made (not for one an earlier run stored).
            if let Some(on) = &t.ran_on {
                if let Err(e) = m.db.set_transcript_ran_on(id, on.as_deref()) {
                    log::warn!("meeting {id}: where it was written down wasn't saved: {e:#}");
                }
            }
            let summary = if live() {
                summarize(m, id, steps, &t.named).map_err(|e| format!("{e:#}"))
            } else {
                Err(SUPERSEDED.into())
            };
            let summary = summary.map(|(markdown, on)| {
                // Before `finish`, so the summary never shows without it.
                if m.is_current(job) {
                    if let Err(e) = m.db.set_summary_ran_on(id, on.as_deref()) {
                        log::warn!("meeting {id}: where it was summed up wasn't saved: {e:#}");
                    }
                }
                markdown
            });
            // vc-hunt-L2: written with the names as they are now, renames held off till saved.
            m.without_renames(|| {
                let (markdown, summary) = with_current_names(m, id, &t, summary);
                m.finish(job, &markdown, &t.rows, summary)
            })
        }
        Err(e) => {
            log::warn!("meeting {id}: no transcript: {e:#}");
            m.summary_done(job, Err(format!("The transcript couldn't be made: {e:#}")))
        }
    };
    if let Err(e) = reported {
        log::warn!("meeting {id}: its notes weren't saved: {e:#}");
    }
}

/// A meeting's named transcript, as stored and as the summary reads it.
struct Transcript {
    markdown: String,
    rows: Vec<Row>,
    named: Vec<Named>,
    /// Each speaker's label and the name `markdown` and `named` give them (vc-hunt-L2).
    names: Vec<(String, String)>,
    /// Where this run transcribed it; `None` when an earlier run's transcript is used.
    ran_on: Option<Option<String>>,
}

fn transcript(
    m: &Meetings,
    id: i64,
    steps: &Steps,
    live: &dyn Fn() -> bool,
) -> anyhow::Result<Transcript> {
    let (mic_path, call_path) = session::wav_paths(&files::audio_dir(&m.cfg.data_dir, id));
    // An earlier run already made the transcript (its summary failed, and the audio is kept for the
    // retry: vc-t7-9-L1, d170), or the audio is gone (its 30 days passed, d170): summarize what was
    // stored. The same audio would give the same transcript, and transcribing again would undo the
    // speakers renamed since, so only a missing transcript is made again. The transcript file is
    // written only after its segments are saved, and it counts as made only with them (VB TV-M1, belt
    // and braces): with no segments the kept audio is transcribed again, which for a meeting with no
    // speech just finds none again.
    let made = !m.db.segments(id)?.is_empty()
        && !files::read_or_empty(&m.folder_of(id)?.join(files::TRANSCRIPT))?
            .trim()
            .is_empty();
    if made || (!mic_path.exists() && !call_path.exists()) {
        return stored(m, id);
    }
    let audio = Audio {
        mic: read_wav(&mic_path)?,
        call: read_wav(&call_path)?,
    };
    let ran_on = (steps.ran_on)(AiFeature::MeetingSpeech);
    let made = {
        let asr = (steps.asr)().context("loading the meeting speech model")?;
        asr.transcribe_while(&audio, live)
    };
    // vc-hunt-L38: superseded while it transcribed: stop before the diarizer loads.
    anyhow::ensure!(live(), "{SUPERSEDED}");
    let (segments, dropped) = made?;
    m.record_dropped_frames(id, dropped)?;
    let mut segments = asr::merge(segments);
    for s in segments.iter_mut().filter(|s| s.track == Track::Mic) {
        s.bleed = naming::is_bleed(&audio.mic, &audio.call, s.start_ms, s.end_ms);
    }
    (steps.replace)(&mut segments);

    // What the extension saw on the page while it recorded (d237): who is there, who spoke.
    let events = super::readers::kept(&files::audio_dir(&m.cfg.data_dir, id));
    let (turns, clusters, seg_embs) = match (steps.voices)() {
        Ok(v) => voices(
            &*v,
            &audio,
            &segments,
            diarize::ParticipantCount::from_events(&events).clustering(),
        ),
        Err(e) => {
            // Names then come from the mic alone ("Speaker 1" for the call): still a transcript.
            log::warn!("meeting {id}: no speaker diarization: {e:#}");
            (Vec::new(), Vec::new(), vec![None; segments.len()])
        }
    };
    let remembered = m.db.voices()?;
    let user = m.user_name()?;
    let mut named = names::assign(
        &segments,
        &seg_embs,
        &events,
        &turns,
        &clusters,
        &remembered,
        &user,
    );
    let speakers = speakers(&named);
    let kept = m.without_renames(|| store_speakers(m, id, &speakers))?;
    let label_of: HashMap<&str, &str> = speakers
        .iter()
        .map(|s| (s.name.as_str(), s.label.as_str()))
        .collect();
    let rows = named
        .iter()
        .map(|n| Row {
            label: label_of[n.name.as_str()].to_string(),
            start_ms: n.seg.start_ms,
            end_ms: n.seg.end_ms,
            text: n.seg.text.trim().to_string(),
        })
        .collect();
    // The transcript and the summary give a kept name too (vc-hunt-L16).
    for n in &mut named {
        if let Some(name) = kept.get(label_of[n.name.as_str()]) {
            n.name.clone_from(name);
        }
    }
    let names = speakers
        .iter()
        .map(|s| {
            let name = kept.get(&s.label).unwrap_or(&s.name);
            (s.label.clone(), name.clone())
        })
        .collect();
    Ok(Transcript {
        markdown: markdown(&named),
        rows,
        named,
        names,
        ran_on: Some(ran_on),
    })
}

/// Stores a run's speakers (vc-hunt-L16). A label whose stored speaker the user renamed keeps that
/// name, and its `rename` source, with this run's voice: a retry from the audio doesn't undo it.
/// Labels follow first speech, so the same audio gives the same labels. Returns the names kept, by
/// label. Run with renames held off (`Meetings::without_renames`).
fn store_speakers(
    m: &Meetings,
    id: i64,
    speakers: &[Speaker],
) -> anyhow::Result<HashMap<String, String>> {
    let kept: HashMap<String, String> =
        m.db.speakers(id)?
            .into_iter()
            .filter(|s| s.source == "rename")
            .map(|s| (s.label, s.name))
            .collect();
    for s in speakers {
        let (name, source) = match kept.get(&s.label) {
            Some(name) => (name.as_str(), super::SpeakerSource::Rename),
            None => (s.name.as_str(), store_source(s.source)),
        };
        m.set_speaker(id, &s.label, name, source, s.emb.as_deref())?;
    }
    Ok(kept)
}

/// The transcript and summary with each speaker renamed since `t` was made given their name as
/// stored now (vc-hunt-L2): in the transcript's `**name**:` marks, and in the summary wherever the
/// old name stands whole. A name two speakers had is left as it is: the text can't tell them
/// apart. Run with renames held off (`Meetings::without_renames`).
fn with_current_names(
    m: &Meetings,
    id: i64,
    t: &Transcript,
    summary: Result<String, String>,
) -> (String, Result<String, String>) {
    let now = match m.db.speakers(id) {
        Ok(now) => now,
        Err(e) => {
            log::warn!("meeting {id}: its speakers weren't read again before saving: {e:#}");
            return (t.markdown.clone(), summary);
        }
    };
    let renames: Vec<(String, String)> = t
        .names
        .iter()
        .filter(|(label, old)| !t.names.iter().any(|(l, n)| l != label && n == old))
        .filter_map(|(label, old)| {
            let new = &now.iter().find(|s| &s.label == label)?.name;
            (new != old).then(|| (old.clone(), new.clone()))
        })
        .collect();
    let marks: Vec<(String, String)> = renames
        .iter()
        .map(|(old, new)| (format!("**{old}**:"), format!("**{new}**:")))
        .collect();
    // The summary is prose: "You" there is a word, not only the user's name, so it isn't swapped.
    let prose: Vec<(String, String)> = renames
        .iter()
        .filter(|(old, _)| old != super::YOU)
        .cloned()
        .collect();
    let summary = summary.map(|s| replace_names(&s, &prose));
    (replace_names(&t.markdown, &marks), summary)
}

/// `text` with every `(old, new)` of `renames` made in one pass, so a swap stays a swap, and only
/// where `old` stands whole: not inside a longer word or number ("Speaker 1" leaves "Speaker 10"
/// alone). The longest name that fits wins.
fn replace_names(text: &str, renames: &[(String, String)]) -> String {
    let mut renames: Vec<&(String, String)> =
        renames.iter().filter(|(old, _)| !old.is_empty()).collect();
    if renames.is_empty() {
        return text.to_string();
    }
    renames.sort_by_key(|(old, _)| std::cmp::Reverse(old.len()));
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        let whole = |old: &str| rest.starts_with(old) && !word(rest[old.len()..].chars().next());
        let found = if word(text[..i].chars().next_back()) {
            None
        } else {
            renames.iter().find(|(old, _)| whole(old.as_str()))
        };
        match found {
            Some((old, new)) => {
                out.push_str(new);
                i += old.len();
            }
            None => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// The diarized turns, each cluster's voice, and the voice of each mic segment that is the call
/// bleeding in (`None` for the rest).
#[allow(clippy::type_complexity)]
fn voices(
    v: &dyn Voices,
    audio: &Audio,
    segments: &[Segment],
    clustering: Clustering,
) -> (Vec<Turn>, Vec<(u32, Vec<f32>)>, Vec<Option<Vec<f32>>>) {
    let turns = v.turns(&audio.call, clustering).unwrap_or_else(|e| {
        log::warn!("meeting: diarization failed: {e:#}");
        Vec::new()
    });
    let clusters = naming::cluster_means(&audio.call, &turns, |pcm| v.embed(pcm));
    let seg_embs = segments
        .iter()
        .map(|s| {
            let bleed = s.track == Track::Mic && s.bleed;
            bleed
                .then(|| span(&audio.mic, s.start_ms, s.end_ms))
                .flatten()
                .and_then(|pcm| v.embed(pcm).ok())
        })
        .collect();
    (turns, clusters, seg_embs)
}

/// The transcript stored by an earlier run, as the summary reads it.
fn stored(m: &Meetings, id: i64) -> anyhow::Result<Transcript> {
    // A meeting with no speech has no rows: its summary says so.
    let rows = m.db.segments(id)?;
    let names: Vec<(String, String)> =
        m.db.speakers(id)?
            .into_iter()
            .map(|s| (s.label, s.name))
            .collect();
    let name_of: HashMap<String, String> = names.iter().cloned().collect();
    let named = rows
        .iter()
        .map(|r| Named {
            seg: Segment {
                track: Track::Call,
                start_ms: r.start_ms,
                end_ms: r.end_ms,
                text: r.text.clone(),
                bleed: false,
            },
            name: name_of.get(&r.label).cloned().unwrap_or(r.label.clone()),
            source: NameSource::Unknown,
            emb: None,
        })
        .collect();
    let markdown = files::read_or_empty(&m.folder_of(id)?.join(files::TRANSCRIPT))?;
    Ok(Transcript {
        markdown,
        rows,
        named,
        names,
        ran_on: None,
    })
}

/// The summary and where it was made (`None`: this PC).
fn summarize(
    m: &Meetings,
    id: i64,
    steps: &Steps,
    named: &[Named],
) -> anyhow::Result<(String, Option<String>)> {
    let notes = m.final_notes(id, &*steps.sleep)?;
    let flags: Vec<Flag> = m.db.flags(id)?.into_iter().map(flag_span).collect();
    // M1(a): too short for the model, which would make up what wasn't said: no model wait, no call.
    if steps.skip_short && whisper_ai::meeting::summary::too_little(named) {
        // Written by code, here.
        let short = whisper_ai::meeting::summary::too_short(named, &flags, &notes);
        return Ok((short, None));
    }
    (steps.model_ready)()?;
    let ran_on = (steps.ran_on)(AiFeature::MeetingSummary);
    let summary = (steps.summarize)(SummaryInput {
        meeting_id: &id.to_string(),
        notes: &notes,
        flags: &flags,
        named,
    })?;
    Ok((summary, ran_on))
}

/// One speaker of the meeting, as stored.
#[derive(Debug, Clone, PartialEq)]
struct Speaker {
    label: String,
    name: String,
    source: NameSource,
    emb: Option<Vec<f32>>,
}

/// One speaker per name, labelled `S1`, `S2`, … in order of first speech. A speaker's source and
/// voice are those of their first segment that has them.
fn speakers(named: &[Named]) -> Vec<Speaker> {
    let mut out: Vec<Speaker> = Vec::new();
    for n in named {
        match out.iter_mut().find(|s| s.name == n.name) {
            Some(s) => {
                if s.emb.is_none() {
                    s.emb.clone_from(&n.emb);
                }
            }
            None => out.push(Speaker {
                label: format!("S{}", out.len() + 1),
                name: n.name.clone(),
                source: n.source,
                emb: n.emb.clone(),
            }),
        }
    }
    out
}

fn store_source(s: NameSource) -> super::SpeakerSource {
    use super::SpeakerSource as S;
    match s {
        NameSource::Page => S::Page,
        NameSource::Voice => S::Voice,
        NameSource::Rename => S::Rename,
        NameSource::User => S::User,
        NameSource::Unknown => S::Unknown,
    }
}

/// The transcript file: one `[mm:ss] **Name**: text` line per segment (`[h:mm:ss]` past an hour),
/// the form the Meetings view reads back (`transcriptLines`).
fn markdown(named: &[Named]) -> String {
    let mut out = String::from("# Transcript\n\n");
    for n in named {
        let text = n.seg.text.trim();
        if text.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "[{}] **{}**: {text}\n",
            clock(n.seg.start_ms),
            n.name
        ));
    }
    out
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The samples of `start_ms..end_ms`, cut to the audio there is; `None` if none.
fn span(pcm: &[f32], start_ms: u64, end_ms: u64) -> Option<&[f32]> {
    let len = pcm.len() as u64;
    let start = start_ms.saturating_mul(PER_MS).min(len) as usize;
    let end = end_ms.saturating_mul(PER_MS).min(len) as usize;
    (end > start).then(|| &pcm[start..end])
}

/// A meeting track as 16 kHz mono samples; a track that wasn't recorded is empty.
fn read_wav(path: &Path) -> anyhow::Result<Vec<f32>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut r =
        hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = r.spec();
    anyhow::ensure!(
        spec.channels == 1
            && spec.sample_rate == session::SAMPLE_RATE
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int,
        "{} isn't 16 kHz mono 16-bit audio",
        path.display()
    );
    // A recording cut short by a crash may end mid-sample: keep what was read.
    Ok(r.samples::<i16>()
        .map_while(Result::ok)
        .map(|v| v as f32 / i16::MAX as f32)
        .collect())
}

/// The app's steps: Parakeet, the diarizer and the meeting model, from the models folder.
pub fn app_steps() -> Steps {
    Steps {
        asr: Box::new(|| {
            if speech_choice::meeting_speech_at_an_address() {
                return Ok(Box::new(Speech(speech_choice::ChosenMeeting)) as Box<dyn Asr>);
            }
            let t = asr::Transcriber::start(&whisper_ai::models::models_dir())?;
            Ok(Box::new(Speech(t)) as Box<dyn Asr>)
        }),
        voices: Box::new(|| {
            let d = diarize::Diarizer::new(&whisper_ai::models::models_dir())?;
            Ok(Box::new(Diarized(d)) as Box<dyn Voices>)
        }),
        replace: no_replacements(),
        model_ready: Box::new(app_model_ready),
        summarize: Box::new(app_summary),
        skip_short: true,
        sleep: Box::new(std::thread::sleep),
        ran_on: Box::new(crate::ai_config::ran_on),
    }
}

/// How long a summary waits for the meeting model: a load takes 4-9 s (VB M-c), more on a busy PC.
pub const MODEL_WAIT: std::time::Duration = std::time::Duration::from_secs(180);
const MODEL_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Polls `state` until the model is ready: `Err` at once if it failed to load, or once `wait` has
/// passed. Unloaded counts as not ready yet: the lifecycle asks for the load as the run starts.
pub fn wait_ready(
    mut state: impl FnMut() -> TextModelState,
    wait: std::time::Duration,
    poll: std::time::Duration,
) -> anyhow::Result<()> {
    let until = std::time::Instant::now() + wait;
    loop {
        match state() {
            TextModelState::Ready => return Ok(()),
            TextModelState::Failed { reason } => {
                anyhow::bail!("the notes model didn't load: {reason}")
            }
            TextModelState::Loading | TextModelState::Unloaded => {}
        }
        if std::time::Instant::now() >= until {
            anyhow::bail!(
                "the notes model didn't get ready within {} s",
                wait.as_secs()
            );
        }
        std::thread::sleep(poll);
    }
}

#[cfg(windows)]
fn app_model_ready() -> anyhow::Result<()> {
    let text = super::models::app_text().map_err(anyhow::Error::msg)?;
    wait_ready(
        || text.life.state(whisper_ai::llm::Role::Meeting),
        MODEL_WAIT,
        MODEL_POLL,
    )
}

#[cfg(not(windows))]
fn app_model_ready() -> anyhow::Result<()> {
    anyhow::bail!("meeting summaries need the Windows app's text models")
}

/// The least a model must read at once for a summary: its instructions, the longest reply and some
/// of the meeting.
#[cfg(windows)]
const MIN_SUMMARY_CTX: u32 = 6144;

/// The summary from the meeting model, through the app's one model queue.
#[cfg(windows)]
fn app_summary(input: SummaryInput<'_>) -> anyhow::Result<String> {
    let text = super::models::app_text().map_err(anyhow::Error::msg)?;
    // The parts of the meeting are sized to the model that writes the summary.
    let ctx = crate::ai_config::ai().text_context(
        crate::ai_config::AiFeature::MeetingSummary,
        &text.roles.meeting,
    )?;
    anyhow::ensure!(
        ctx >= MIN_SUMMARY_CTX,
        "the summary model reads only {ctx} tokens at once; give it at least {MIN_SUMMARY_CTX}"
    );
    let settings = whisper_ai::meeting::summary::Settings::app(ctx);
    // No chunk notes were made during the meeting: every window is made from the transcript.
    let summary = whisper_ai::meeting::summary::finish_with(
        &*text.llm,
        input.meeting_id,
        &[],
        input.notes,
        input.flags,
        input.named,
        &settings,
    )?;
    Ok(summary.markdown)
}

#[cfg(not(windows))]
fn app_summary(_: SummaryInput<'_>) -> anyhow::Result<String> {
    anyhow::bail!("meeting summaries need the Windows app's text models")
}

/// Meeting speech in the app: the built-in Parakeet, or the address the user chose. The two tracks
/// go in as they are; `MeetingSpeech` cuts them.
struct Speech<S>(S);

impl<S: MeetingSpeech> Asr for Speech<S> {
    fn transcribe(&self, audio: &Audio) -> anyhow::Result<(Vec<Segment>, u64)> {
        self.transcribe_while(audio, &|| true)
    }

    fn transcribe_while(
        &self,
        audio: &Audio,
        live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)> {
        self.0.tracks(&audio.mic, &audio.call, live)
    }
}

struct Diarized(diarize::Diarizer);

impl Voices for Diarized {
    fn turns(&self, call: &[f32], clustering: Clustering) -> anyhow::Result<Vec<Turn>> {
        self.0.turns(call, clustering)
    }
    fn embed(&self, pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
        self.0.embed(pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, start_ms: u64, text: &str, emb: Option<Vec<f32>>) -> Named {
        Named {
            seg: Segment {
                track: Track::Call,
                start_ms,
                end_ms: start_ms + 1_000,
                text: text.into(),
                bleed: false,
            },
            name: name.into(),
            source: NameSource::Unknown,
            emb,
        }
    }

    #[test]
    fn speakers_are_labelled_in_order_of_first_speech() {
        let n = [
            named("Sam", 0, "hi", None),
            named("Speaker 1", 1_000, "hello", None),
            named("Sam", 2_000, "so", None),
            named("Speaker 1", 3_000, "yes", Some(vec![1.0])),
        ];
        let s = speakers(&n);
        let got: Vec<_> = s
            .iter()
            .map(|s| (s.label.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(got, [("S1", "Sam"), ("S2", "Speaker 1")]);
        assert_eq!(s[1].emb, Some(vec![1.0]), "a later segment's voice is kept");
    }

    #[test]
    fn the_transcript_file_reads_back_in_the_meetings_view_form() {
        let n = [
            named("Sam", 65_000, " Hello there ", None),
            named("Speaker 1", 3_725_000, "Bye.", None),
            named("Sam", 3_726_000, "  ", None),
        ];
        assert_eq!(
            markdown(&n),
            "# Transcript\n\n[01:05] **Sam**: Hello there\n[1:02:05] **Speaker 1**: Bye.\n"
        );
    }

    #[test]
    fn waiting_for_the_model_ends_when_it_is_ready_failed_or_too_late() {
        use std::time::Duration;
        let (wait, poll) = (Duration::from_millis(200), Duration::from_millis(1));
        assert!(wait_ready(|| TextModelState::Ready, wait, poll).is_ok());

        let mut states = vec![
            TextModelState::Ready,
            TextModelState::Loading,
            TextModelState::Unloaded,
        ];
        assert!(wait_ready(|| states.pop().unwrap(), wait, poll).is_ok());
        assert!(states.is_empty(), "polled until ready");

        let failed = wait_ready(
            || TextModelState::Failed {
                reason: "out of memory".into(),
            },
            wait,
            poll,
        );
        assert!(format!("{:#}", failed.unwrap_err()).contains("out of memory"));

        let started = std::time::Instant::now();
        let late = wait_ready(|| TextModelState::Loading, Duration::from_millis(30), poll);
        assert!(format!("{:#}", late.unwrap_err()).contains("didn't get ready"));
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    /// Meeting speech gets both tracks and the run's own `live`, so a chosen address can stop
    /// sending when the run is superseded; its error reaches the meeting in its own words.
    #[test]
    fn meeting_speech_gets_both_tracks_and_whether_the_run_is_still_wanted() {
        struct Fake;
        impl MeetingSpeech for Fake {
            fn tracks(
                &self,
                mic: &[f32],
                call: &[f32],
                live: &dyn Fn() -> bool,
            ) -> anyhow::Result<(Vec<Segment>, u64)> {
                anyhow::ensure!(live(), "Groq refused the key");
                Ok((Vec::new(), (mic.len() * 10 + call.len()) as u64))
            }
        }
        let audio = Audio {
            mic: vec![0.0; 2],
            call: vec![0.0; 3],
        };
        assert_eq!(Speech(Fake).transcribe(&audio).unwrap().1, 23);
        assert_eq!(
            Speech(Fake).transcribe_while(&audio, &|| true).unwrap().1,
            23
        );
        let e = Speech(Fake).transcribe_while(&audio, &|| false);
        assert_eq!(format!("{:#}", e.unwrap_err()), "Groq refused the key");
    }

    #[test]
    fn a_missing_track_reads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_wav(&dir.path().join("mic.wav")).unwrap().is_empty());
    }
}
