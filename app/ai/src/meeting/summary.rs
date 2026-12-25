//! Chunk and final meeting summaries through the one model queue (t7 Task 6, M2-SUMMARY).
//!
//! Every request fits `recorded.toml`'s `ctx_size` (8192 from P0-SPIKE, decision 21) with
//! `llm::MAX_REPLY_TOKENS` kept free for the reply: a chunk window too big for one request is
//! split; the final merge sees only chunk summaries, the user's notes and the flagged spans, and
//! merges chunk summaries in batches first when they don't fit.
//!
//! Each request's reply is read whole, then the job's `Outcome` decides: a cut-off, failed or
//! cancelled request is an error, never a partial summary. A failed request is sent again after
//! the waits in `Backoff` (llama-server may be loading), then it's an error.
//!
//! Every request goes to the queue with `submit_keyed` and the meeting's id as the merge key, so
//! the queue only ever piles up chunks of the same meeting and two meetings never mix (VB M2).
//!
//! Chunk notes are kept per window (`CHUNK_MS` of meeting time, `window_of`). `finish` rebuilds
//! any window it has no notes for from the transcript, so a failed, cancelled or never-sent chunk
//! loses nothing; `WindowNotes` tells which windows those are, including a window whose words rode
//! in a later chunk request that then failed (VB L6).
//!
//! Decision 34: code carries the structure and the model writes the prose. The user's notes become
//! an ordered heading list that `finish` must keep (one retry, then missing headings are inserted);
//! tasks come from the chunks' `TASK:` lines, merged without repeats, and the final list never
//! drops one; a clean-up pass evens out bullets, repeats and spacing; and the last, open window
//! goes into the final request as transcript instead of a chunk request of its own.

use super::names::Named;
use crate::llm::{Llm, Outcome, Priority, Prompt, Roles, MAX_REPLY_TOKENS};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a backoff wait looks at the cancel flag.
const WAIT_STEP: Duration = Duration::from_millis(50);
const CANCELLED: &str = "the meeting summary was cancelled";

/// A flagged moment, in meeting milliseconds: the important 30 s and the 30 s of context before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flag {
    pub important: (u64, u64),
    pub context: (u64, u64),
}

/// The finished summary and the tasks pulled out of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub markdown: String,
    pub tasks: Vec<String>,
    /// The meeting's sentences with a named item or a figure that the summary lacked before the
    /// backstop ran (`absent_sentences`; the orchestrator's A': the model is measured first). For the
    /// evals' output only: the app logs counts, never a sentence.
    pub absent_before: Vec<String>,
    /// What the backstop added under Other points ("Name said: ..."), one entry per line added; the
    /// lines hold at most `MAX_RESTORED` of the meeting's sentences in all.
    pub restored: Vec<String>,
    /// Decision 152: what the people check changed, dropped or left as it was for VC to read, one
    /// entry each ("owner:", "folded:", "unsure owner:", "dropped:", "put back:", "unsure:"). For the
    /// evals' output only: the app logs counts, never the meeting's words.
    pub people: Vec<String>,
    /// Decision 224: how many of the meeting's sentences the figure backstop (`add_missing_figures`)
    /// added under Other points, a figure the summary lacked in each. A count only. The gate and the
    /// evals fail a run where it is over `MAX_FIGURE_ADDS` (`too_many_figure_adds`); the summary
    /// itself is never trimmed.
    pub figures_added: usize,
}

/// What one `chunk` call gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkNotes {
    /// Notes on the window (empty for a window with no speech). Every request of the window came
    /// back whole the first time, so any earlier window that rode in one of them is covered too.
    Notes(String),
    /// The queue merged this window into a later chunk's request (waiting Meeting jobs with the
    /// same prompt and meeting id pile up into one). That later call's notes cover it if that call
    /// succeeds the first time; `WindowNotes` keeps track. Not an error.
    Merged,
    /// Anything else. `notes`: what the window's own requests gave (`None` when all of them rode
    /// in later requests). `rode`: some of the window's words rode in a later request, as for
    /// `Merged`. `resent`: a request failed and was sent again, and the resend carries only this
    /// window's words, so an earlier window that had ridden in the first send is not covered.
    Mixed {
        notes: Option<String>,
        rode: bool,
        resent: bool,
    },
}

impl ChunkNotes {
    /// The notes, or `None` when the whole window rode in later chunk requests.
    pub fn notes(&self) -> Option<&str> {
        match self {
            ChunkNotes::Notes(n) => Some(n.as_str()),
            ChunkNotes::Merged => None,
            ChunkNotes::Mixed { notes, .. } => notes.as_deref(),
        }
    }

    /// Some of the window's words rode in a later chunk request of the same meeting.
    pub fn rode(&self) -> bool {
        match self {
            ChunkNotes::Notes(_) => false,
            ChunkNotes::Merged => true,
            ChunkNotes::Mixed { rode, .. } => *rode,
        }
    }

    /// A request was sent again after failing: earlier windows that rode in it are not covered.
    pub fn resent(&self) -> bool {
        matches!(self, ChunkNotes::Mixed { resent: true, .. })
    }
}

/// Waits before each resend of a failed request; once they run out, the request is an error.
/// While llama-server loads or restarts (4-9 s, VB M-c) every request fails within about 0.5 s,
/// so the default waits cover about 10 s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backoff {
    pub waits: Vec<Duration>,
}

impl Default for Backoff {
    /// 1 s, 2 s, 3 s, 4 s: five tries over about 10 s (plus the queue's 0.5 s pause per failure).
    fn default() -> Backoff {
        Backoff {
            waits: [1, 2, 3, 4].map(Duration::from_secs).to_vec(),
        }
    }
}

/// How requests are sent: the context size they fit, the waits before a resend, and a cancel
/// flag. Once `cancel` is set (a stop or shutdown), a wait ends within `WAIT_STEP` and no further
/// request is sent: the call returns a "cancelled" error.
#[derive(Debug, Clone)]
pub struct Settings {
    pub ctx: u32,
    pub backoff: Backoff,
    pub cancel: Option<Arc<AtomicBool>>,
    /// The second reading (decision 110, the user: "keep every fact"): `finish_with` has the model
    /// read the meeting again, for facts and tasks only, in windows shifted by half a window. The
    /// app's settings (`app`, `recorded`) have it.
    pub second_reading: bool,
}

impl Settings {
    /// `ctx` with the default backoff, no cancel flag, and one reading (the fake-model tests).
    pub fn new(ctx: u32) -> Settings {
        Settings {
            ctx,
            backoff: Backoff::default(),
            cancel: None,
            second_reading: false,
        }
    }

    /// The app's settings at `ctx`: `new`, with the second reading.
    pub fn app(ctx: u32) -> Settings {
        Settings {
            second_reading: true,
            ..Settings::new(ctx)
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::SeqCst))
    }

    /// The app's settings (`app`) at the recorded `ctx_size` (8192 from P0-SPIKE).
    pub fn recorded() -> anyhow::Result<Settings> {
        Ok(Settings::app(ctx_size()?))
    }
}

/// How much call the wiring hands to one `chunk` call during a meeting: one window.
pub const CHUNK_MS: u64 = 5 * 60_000;
/// Tokens kept free in every request for the reply: the queue's cap on any reply.
pub const REPLY_ROOM: usize = MAX_REPLY_TOKENS as usize;
/// LF-M1 (CoS ruling): the final request's reply cap, above the queue's `MAX_REPLY_TOKENS`, so a long
/// meeting's summary fits; `room` keeps it free in every final request.
pub const FINISH_REPLY_TOKENS: usize = 3072;
/// LF-M1: the line a summary cut at its reply cap ends with (kept, never dropped).
pub const CUT_SHORT: &str = "_(summary cut short)_";
/// Tokens the final request keeps for one merged summary of the chunks.
pub const MERGED_TOKENS: usize = 900;
/// Slack for the estimate and the chat template the queue wraps around a prompt.
const MARGIN: usize = 96;
/// Characters per token in `tokens`' estimate (the crate's one estimate, `tokens::estimate`).
const CHARS_PER_TOKEN: usize = 3;

pub const CHUNK_PROMPT: &str = include_str!("prompts/chunk.md");
pub const MERGE_PROMPT: &str = include_str!("prompts/merge.md");
pub const FINISH_PROMPT: &str = include_str!("prompts/finish.md");
/// The second reading's request: facts and tasks only (`Settings::second_reading`).
pub const REREAD_PROMPT: &str = include_str!("prompts/reread.md");

const MERGE_SEP: &str = "\n\n---\n\n";
const NO_SPEECH: &str = "_No speech was recorded in this meeting._";

/// Decision 93 point 3: under this many words of speech, or under `TOO_SHORT_LINES` lines, a
/// meeting's summary is made in code (`too_short`), without the model.
pub const TOO_SHORT_WORDS: usize = 20;
/// Decision 93 point 3: under this many transcript lines a meeting is too short for the model.
pub const TOO_SHORT_LINES: usize = 3;

/// Whether a meeting is too short for the model (decision 93 point 3): under `TOO_SHORT_WORDS`
/// words or under `TOO_SHORT_LINES` lines of speech.
pub fn too_little(named: &[Named]) -> bool {
    let lines = named
        .iter()
        .filter(|n| !n.seg.text.trim().is_empty())
        .count();
    word_count(named) < TOO_SHORT_WORDS || lines < TOO_SHORT_LINES
}

/// The most words the length guide asks for: a thorough summary of a meeting with enough said.
pub const GUIDE_WORDS: usize = 550;

/// How much of what was said the guide allows at most: it never asks for more than this share of the
/// spoken words, so a short or sparse meeting is not padded.
const GUIDE_SHARE: f64 = 0.8;

/// A long meeting's guide grows with what was said: this share of the spoken words, once that is
/// more than `GUIDE_WORDS` (a 31-minute meeting of about 4,500 words is guided to about 990), up to
/// `GUIDE_MAX_WORDS`.
const GUIDE_LONG_SHARE: f64 = 0.22;

/// The most words the guide ever asks for, however long the meeting (CoS ruling, about 1.5 times the
/// 660 words of a normal summary).
pub const GUIDE_MAX_WORDS: usize = 1000;

/// The summary's length guide, in words, always on (summaries are thorough; decision 93 point 2,
/// amended): about `GUIDE_WORDS` (more for a long meeting, up to
/// `GUIDE_MAX_WORDS`), or `GUIDE_SHARE` of the spoken words if that is less, with no floor. A guide in the request, never a cap (decision 35): coverage beats length,
/// so the facts the code adds can take a summary past it.
pub fn length_words(named: &[Named]) -> usize {
    let said = word_count(named) as f64;
    let thorough = (GUIDE_WORDS as f64)
        .max(said * GUIDE_LONG_SHARE)
        .min(GUIDE_MAX_WORDS as f64);
    thorough.min(said * GUIDE_SHARE).round() as usize
}

/// The words of speech in a named transcript.
pub fn word_count(named: &[Named]) -> usize {
    named
        .iter()
        .map(|n| n.seg.text.split_whitespace().count())
        .sum()
}

/// M1(a): the summary of a meeting too short for the model (`too_little`), made in code: the
/// user's notes, a line saying it was too short, every line as said, and each flagged moment at
/// its press time. Nothing is inferred (the live #11 meeting's one "Yeah." became "strong
/// positive sentiment").
pub fn too_short(named: &[Named], flags: &[Flag], notes: &str) -> String {
    let mut out = Vec::new();
    let notes = notes.trim();
    if !notes.is_empty() {
        out.push(format!("## Your notes\n\n{notes}"));
    }
    let lines: Vec<String> = named
        .iter()
        .filter(|n| !n.seg.text.trim().is_empty())
        .map(|n| format!("- {}", line(n)))
        .collect();
    if lines.is_empty() {
        out.push(NO_SPEECH.to_string());
    } else {
        let words = word_count(named);
        out.push(format!(
            "_Too short to summarise: {} line{}, {words} word{}._",
            lines.len(),
            if lines.len() == 1 { "" } else { "s" },
            if words == 1 { "" } else { "s" }
        ));
        out.push(format!("## What was said\n\n{}", lines.join("\n")));
    }
    if !flags.is_empty() {
        let moments: Vec<String> = flags
            .iter()
            .map(|f| format!("- [{}] Flagged.", stamp(f.important.1)))
            .collect();
        out.push(format!("## Important moments\n\n{}", moments.join("\n")));
    }
    out.join("\n\n")
}

const MAX_MERGE_ROUNDS: usize = 6;
/// Marks where the middle of a part of the meeting's notes was cut to fit the final request.
const CUT: &str = "\n[…shortened to fit…]\n";
/// Ends a summary whose final request had to cut meeting notes (S-L1).
pub const CUT_NOTICE: &str =
    "_Some detail from the middle of this meeting was shortened to fit the summary._";

/// Estimated tokens in `text`: the same estimate the queue merges Meeting jobs by.
// shortcut: 3 characters per token (over-counts English), not the server's tokenizer; switch to
// /tokenize if a request ever overflows ctx_size (MARGIN absorbs the usual error).
pub fn tokens(text: &str) -> usize {
    crate::tokens::estimate(text)
}

/// The context size every request fits: the meeting model's `ctx_size` in `recorded.toml`'s
/// `[meeting]` section (t6 Task 15; 8192 from P0-SPIKE).
pub fn ctx_size() -> anyhow::Result<u32> {
    Ok(Roles::load()?.meeting.ctx_size)
}

/// The window a segment belongs to: its start time over `CHUNK_MS`. `finish` takes chunk notes
/// indexed by it.
pub fn window_of(n: &Named) -> usize {
    (n.seg.start_ms / CHUNK_MS) as usize
}

/// `named` (in time order) cut into its windows, each with its index. A window with no speech
/// has no entry.
pub fn windows(named: &[Named]) -> Vec<(usize, &[Named])> {
    named
        .chunk_by(|a, b| window_of(a) == window_of(b))
        .map(|w| (window_of(&w[0]), w))
        .collect()
}

/// Chunk results per window, kept as they come in, for `finish`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowNotes {
    slots: Vec<Slot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Slot {
    /// No result recorded (a window with no speech, or one never sent).
    #[default]
    Empty,
    /// The chunk call failed, was cut off or was cancelled.
    Failed,
    Got(ChunkNotes),
}

impl WindowNotes {
    pub fn new() -> WindowNotes {
        WindowNotes::default()
    }

    /// Records the result of `chunk` for window `window` (see `window_of`).
    pub fn record(&mut self, window: usize, result: &anyhow::Result<ChunkNotes>) {
        if self.slots.len() <= window {
            self.slots.resize(window + 1, Slot::Empty);
        }
        self.slots[window] = match result {
            Ok(c) => Slot::Got(c.clone()),
            Err(_) => Slot::Failed,
        };
    }

    /// One entry per window for `finish`: `None` for a window to rebuild from the transcript.
    /// A window whose words rode in a later request counts as covered only when some later window
    /// got notes and no later window failed or was resent. The queue doesn't say which later
    /// request it rode in, so any doubt rebuilds it; a rebuilt window's own notes are dropped, so
    /// nothing appears twice.
    pub fn notes(&self) -> Vec<Option<String>> {
        (0..self.slots.len())
            .map(|i| match &self.slots[i] {
                Slot::Got(c) if !c.rode() || self.vouched(i) => {
                    Some(c.notes().unwrap_or_default().to_string())
                }
                _ => None,
            })
            .collect()
    }

    fn vouched(&self, i: usize) -> bool {
        let later = &self.slots[i + 1..];
        let broken = later.iter().any(|s| match s {
            Slot::Failed => true,
            Slot::Got(c) => c.resent(),
            Slot::Empty => false,
        });
        let covered = later
            .iter()
            .any(|s| matches!(s, Slot::Got(c) if c.notes().is_some()));
        covered && !broken
    }
}

/// Notes on one window of named transcript (about 5 minutes) of meeting `meeting_id`, at meeting
/// priority, within the recorded `ctx_size`. `meeting_id` is the queue's merge key: only chunks of
/// the same meeting are merged. Record the result in a `WindowNotes` for `finish`.
pub fn chunk(llm: &dyn Llm, meeting_id: &str, named: &[Named]) -> anyhow::Result<ChunkNotes> {
    chunk_with(llm, meeting_id, named, &Settings::recorded()?)
}

/// `chunk` at a given context size, with the default backoff.
pub fn chunk_ctx(
    llm: &dyn Llm,
    meeting_id: &str,
    named: &[Named],
    ctx: u32,
) -> anyhow::Result<ChunkNotes> {
    chunk_with(llm, meeting_id, named, &Settings::new(ctx))
}

/// `chunk` with given settings. A window too big for one request is split into several.
pub fn chunk_with(
    llm: &dyn Llm,
    meeting_id: &str,
    named: &[Named],
    s: &Settings,
) -> anyhow::Result<ChunkNotes> {
    let p = chunk_pieces(llm, meeting_id, named, s, CHUNK_PROMPT)?;
    let notes = (!p.notes.is_empty()).then(|| p.notes.join("\n\n"));
    Ok(match (notes, p.merged > 0, p.resent) {
        (notes, false, false) => ChunkNotes::Notes(notes.unwrap_or_default()),
        (None, true, false) => ChunkNotes::Merged,
        (notes, rode, resent) => ChunkNotes::Mixed {
            notes,
            rode,
            resent,
        },
    })
}

/// A window's requests: the notes, one per request that came back, how many the queue merged
/// into later requests, whether any was sent again after failing, and how many replies were cut
/// at their cap (LF-M1, VB CUT-L1: kept as far as their complete lines go).
struct Pieces {
    notes: Vec<String>,
    merged: usize,
    resent: bool,
    cut: usize,
}

/// `prompt`: `CHUNK_PROMPT`, or `REREAD_PROMPT` for the second reading.
fn chunk_pieces(
    llm: &dyn Llm,
    meeting_id: &str,
    named: &[Named],
    s: &Settings,
    prompt: &str,
) -> anyhow::Result<Pieces> {
    let mut p = Pieces {
        notes: Vec::new(),
        merged: 0,
        resent: false,
        cut: 0,
    };
    if named.is_empty() {
        return Ok(p);
    }
    let cap = room(s.ctx, prompt)?;
    let lines = named.iter().map(line);
    for piece in pack(lines, cap * CHARS_PER_TOKEN, "\n") {
        chunk_piece(llm, meeting_id, prompt, &piece, s, 0, &mut p)?;
    }
    Ok(p)
}

/// The fewest words a merge request is asked to write, however many batches share the notes' room.
const MIN_MERGE_WORDS: usize = 120;

/// How many times a chunk piece whose reply was cut is halved (3 levels: 15 requests at most).
const MAX_HALVINGS: usize = 3;

/// One chunk request. A reply cut at its cap is not kept short: everything after the cut (the
/// facts and tasks it ends with) would be lost, so the piece is redone as its two halves (decision
/// 106, thoroughness first). Halving stops after `MAX_HALVINGS` levels (at most 15 requests for a
/// window whose every reply is cut, VB TW-L1); a piece still cut then counts as cut.
fn chunk_piece(
    llm: &dyn Llm,
    meeting_id: &str,
    prompt: &str,
    piece: &str,
    s: &Settings,
    depth: usize,
    p: &mut Pieces,
) -> anyhow::Result<()> {
    let sent = run(llm, meeting_id, prompt, piece.to_string(), s, None)?;
    p.resent |= sent.resent;
    if sent.cut && depth < MAX_HALVINGS {
        let lines: Vec<&str> = piece.lines().collect();
        if lines.len() > 1 {
            let (first, second) = lines.split_at(lines.len() / 2);
            chunk_piece(llm, meeting_id, prompt, &first.join("\n"), s, depth + 1, p)?;
            return chunk_piece(llm, meeting_id, prompt, &second.join("\n"), s, depth + 1, p);
        }
    }
    p.cut += usize::from(sent.cut);
    match sent.reply {
        Reply::Text(t) => p.notes.push(t),
        Reply::Merged => p.merged += 1,
    }
    Ok(())
}

/// The final summary of meeting `meeting_id`, with the user's notes as the outline and every
/// flagged moment in it. Every request it sends carries `meeting_id` as the merge key.
///
/// `windows[i]` is the chunk notes for window `i` (`window_of`; `WindowNotes::notes` gives it):
/// `Some` when covered (`Some("")` for nothing to add), `None` when missing. A missing window, or
/// one past the end of `windows`, is rebuilt from `named`, so no part of the meeting is lost.
pub fn finish(
    llm: &dyn Llm,
    meeting_id: &str,
    windows: &[Option<String>],
    notes: &str,
    flags: &[Flag],
    named: &[Named],
) -> anyhow::Result<Summary> {
    finish_with(
        llm,
        meeting_id,
        windows,
        notes,
        flags,
        named,
        &Settings::recorded()?,
    )
}

/// `finish` at a given context size, with the default backoff.
pub fn finish_ctx(
    llm: &dyn Llm,
    meeting_id: &str,
    windows: &[Option<String>],
    notes: &str,
    flags: &[Flag],
    named: &[Named],
    ctx: u32,
) -> anyhow::Result<Summary> {
    finish_with(
        llm,
        meeting_id,
        windows,
        notes,
        flags,
        named,
        &Settings::new(ctx),
    )
}

/// `finish` with given settings. Errors rather than give a partial summary when any request
/// fails, is cut off, is cancelled, or rode in another job.
pub fn finish_with(
    llm: &dyn Llm,
    meeting_id: &str,
    windows: &[Option<String>],
    notes: &str,
    flags: &[Flag],
    named: &[Named],
    s: &Settings,
) -> anyhow::Result<Summary> {
    let started = Instant::now();
    note_notes(&format!("=== summary of {meeting_id} ==="));
    let ctx = s.ctx;
    let notes = notes.trim();
    // A missing window is made from its transcript. Here a request the queue merged away went into
    // some other caller's request (of this meeting), so this summary would miss it: an error, not
    // a partial summary.
    // VB CUT-L1: chunk and merge replies cut at their cap, so the summary can say part was cut.
    let parts_cut = std::cell::Cell::new(0usize);
    let rebuild = |w: usize| -> anyhow::Result<Option<String>> {
        let seg: Vec<Named> = named
            .iter()
            .filter(|n| window_of(n) == w)
            .cloned()
            .collect();
        let p = chunk_pieces(llm, meeting_id, &seg, s, CHUNK_PROMPT)?;
        parts_cut.set(parts_cut.get() + p.cut);
        anyhow::ensure!(
            p.merged == 0,
            "part of this meeting's transcript rode in another meeting summary request"
        );
        Ok((!p.notes.is_empty()).then(|| p.notes.join("\n\n")))
    };
    let count = named
        .iter()
        .map(|n| window_of(n) + 1)
        .max()
        .unwrap_or(0)
        .max(windows.len());
    // Decision 34, option (a): the last window, when no chunk covers it (the one still open at
    // stop), goes into the final request as transcript, not through a chunk request of its own,
    // when it fits there.
    let tail_window = count.checked_sub(1).filter(|&w| {
        !matches!(windows.get(w), Some(Some(_))) && named.iter().any(|n| window_of(n) == w)
    });
    let mut items: Vec<String> = Vec::new();
    for w in (0..count).filter(|w| Some(*w) != tail_window) {
        let text = match windows.get(w) {
            Some(Some(t)) => Some(t.trim().to_string()).filter(|t| !t.is_empty()),
            _ => rebuild(w)?,
        };
        items.extend(text);
    }
    // Every window "covered" with nothing to add, yet there is speech: rebuild it all.
    if items.is_empty() && tail_window.is_none() && !named.is_empty() {
        for w in 0..count {
            items.extend(rebuild(w)?);
        }
    }
    for (i, t) in items.iter().enumerate() {
        note_notes(&format!("--- chunk notes {}{NL}{t}", i + 1));
    }
    if items.is_empty() && tail_window.is_none() {
        let markdown = if notes.is_empty() {
            NO_SPEECH.to_string()
        } else {
            format!("## Your notes\n\n{notes}\n\n{NO_SPEECH}")
        };
        return Ok(Summary {
            markdown,
            tasks: Vec::new(),
            absent_before: Vec::new(),
            restored: Vec::new(),
            people: Vec::new(),
            figures_added: 0,
        });
    }

    // Facts come out of the chunk notes like tasks: listed once each for the final request, and
    // added in code to a summary that lacks them.
    // VB TF-M2, TW-L3: a fact the meeting never said is dropped as it is read, never put to the model
    // or into the summary, and never in the place of one it did say.
    let said = Said::new(named, notes);
    let ungrounded = std::cell::Cell::new(0usize);
    let grounded = |f: &str| {
        let ok = said.grounds(f);
        if !ok {
            ungrounded.set(ungrounded.get() + 1);
        }
        ok
    };
    let (taken, mut facts) = take_facts(items, &grounded);
    let mut items = taken;
    // The window still open at stop goes into the final request as transcript, or its notes do; a
    // chunk pass reads it either way, once, so its facts are listed with the rest (and sized for).
    let (mut tail_items, tail_facts) = match tail_window {
        Some(w) => take_facts(rebuild(w)?.into_iter().collect(), &grounded),
        None => (Vec::new(), Vec::new()),
    };
    for f in tail_facts {
        add_fact(&mut facts, &f, &grounded);
    }
    // The second reading (decision 110, the user: "keep every fact"): the model reads the meeting
    // again for facts and tasks only, in windows shifted by half a window, so a sentence the notes
    // left out, or one at a window's edge, gets a second chance. A line of it is kept only when it
    // says something the first notes don't (`says_more`), and it goes through the same grounding
    // and merging: nothing the meeting never said, and nothing listed twice.
    let mut reread_tasks: Vec<Task> = Vec::new();
    if s.second_reading {
        let first = Known::of(
            items
                .iter()
                .chain(&tail_items)
                .chain(&facts)
                .map(String::as_str),
        );
        let meeting = Known::of(named.iter().map(|n| n.seg.text.as_str()));
        // d207: a fact of the second reading is new unless one line the code keeps says it: a listed
        // fact, or a task of the notes. A Discussion bullet doesn't count (the final reply may drop
        // it), and neither do words spread over the notes: a plain fact, with no name or figure of its
        // own, had all its words somewhere in them, so it was never listed and was lost (#16's dense
        // run 1).
        let kept_lines: Vec<Known> = facts
            .iter()
            .map(String::as_str)
            .chain(
                items
                    .iter()
                    .chain(&tail_items)
                    .flat_map(|i| i.lines())
                    .filter(|l| {
                        let t = l.trim();
                        task_tag(bullet_body(t).unwrap_or(t)).is_some()
                    }),
            )
            .map(|l| Known::of(std::iter::once(l)))
            .collect();
        let new_fact = |f: &str| {
            kept_lines
                .iter()
                .all(|k| says_more(fact_body(f), k, &meeting))
                && grounded(f)
        };
        let before = facts.len();
        let mut rest = Vec::new();
        let parts = shifted_windows(named);
        for (i, part) in parts.iter().enumerate() {
            let p = chunk_pieces(llm, meeting_id, part, s, REREAD_PROMPT)?;
            anyhow::ensure!(
                p.merged == 0,
                "part of this meeting's transcript rode in another meeting summary request"
            );
            for t in p.notes {
                note_notes(&format!("--- second reading {}{NL}{t}", i + 1));
                let (left, found) = take_facts(vec![t], &new_fact);
                for f in found {
                    add_fact(&mut facts, &f, &grounded);
                }
                rest.extend(left);
            }
        }
        let (_, found) = take_tasks(rest);
        reread_tasks = found
            .into_iter()
            .filter(|t| says_more(&t.show(), &first, &meeting))
            .collect();
        let added = facts.len().saturating_sub(before);
        note_notes(&format!(
            "--- second reading: {added} fact(s) and {} task(s) the notes lacked",
            reread_tasks.len()
        ));
        eprintln!(
            "whisper: second reading of a meeting ({} parts): {added} fact(s) and {} task(s) the \
             notes lacked",
            parts.len(),
            reread_tasks.len()
        );
    }
    for t in &tail_items {
        note_notes(&format!(
            "--- chunk notes of the window still open at stop{NL}{t}"
        ));
    }
    // Option 1 (orchestrator, dense x2 smoke on 57bffcd0): the facts' speaker tags are tidied
    // before they are listed or added ("(<Lena>)", ", (Jordan)", "(Priya) (Priya)").
    let tag_speakers = speaker_names(named);
    let mut tidied: Vec<String> = Vec::new();
    for f in &facts {
        let f = tidy_tags(f, &tag_speakers);
        if !tidied.contains(&f) {
            tidied.push(f);
        }
    }
    let facts = tidied;
    note_notes(&format!(
        "--- facts ({}){NL}{}",
        facts.len(),
        facts_block(&facts)
    ));
    let outline = outline(notes);
    // Decision 93 point 2: the length guide, sized to this meeting, on every final request.
    let guide = length_words(named);
    let head = |n: &str, f: &str, t: &str, fa: &str, c: &str| {
        format!(
            "Length: about {guide} words.\n\nHeadings:\n{n}\n\nFlagged moments:\n{f}\n\n\
             Tasks found so far:\n{t}\n\nFacts to include (every one must be in the summary):\n{fa}\n\n\
             Meeting notes:\n{c}"
        )
    };
    let avail =
        room(ctx, FINISH_PROMPT)?.saturating_sub(tokens(&head("", "", "", "", "")) + REASK_ROOM);
    // The chunk part always keeps room for one merged summary. The task list may take a third of
    // the rest (anything cut from it is put back in code); notes and flags share the remainder.
    let side = avail
        .checked_sub(MERGED_TOKENS + 64)
        .ok_or_else(|| anyhow::anyhow!("ctx_size {ctx} is too small for a meeting summary"))?;
    let tasks_cap = side / 3;
    let side = side - tasks_cap;
    // The fact list takes what it needs, up to a quarter of the rest (what doesn't fit is added in
    // code to a summary that lacks it).
    let facts_cap = tokens(&facts_block(&facts)).min(side / 4);
    let side = side - facts_cap;
    let notes_text = if outline.is_empty() {
        NO_NOTES.to_string()
    } else {
        outline
            .iter()
            .map(Heading::line)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let flags_full = flags_block(flags, named, usize::MAX);
    let notes_cap =
        tokens(&notes_text).min((side / 2).max(side.saturating_sub(tokens(&flags_full))));
    let notes_text = clip_start(
        &notes_text,
        notes_cap * CHARS_PER_TOKEN,
        "\n[notes shortened to fit]",
    );
    // The headings the request carries whole: a long outline is cut from its end. The rest still
    // go into the summary, in order, with NOTHING_CAPTURED (the model never saw them).
    let carried = outline
        .iter()
        .zip(notes_text.lines())
        .take_while(|(h, l)| h.line() == *l)
        .count();
    if carried < outline.len() {
        eprintln!(
            "whisper: {} of the {} headings in a meeting's notes did not fit its final summary \
             request; they are added with nothing under them",
            outline.len() - carried,
            outline.len()
        );
    }
    let flags_text = flags_block(
        flags,
        named,
        side.saturating_sub(tokens(&notes_text)) * CHARS_PER_TOKEN,
    );
    let rest =
        avail.saturating_sub(tokens(&notes_text) + tokens(&flags_text) + tasks_cap + facts_cap);
    let mut tail_text = String::new();
    // The tail transcript's lines, when they go in as they are: the re-ask reads them for promises
    // too (planner #52).
    let mut tail_lines: Vec<String> = Vec::new();
    if let Some(w) = tail_window {
        let lines: Vec<String> = named
            .iter()
            .filter(|n| window_of(n) == w)
            .map(line)
            .collect();
        let text = format!("\n\n{TAIL_LABEL}\n{}", lines.join("\n"));
        if tokens(&text) <= rest / 2 {
            tail_text = text;
            tail_lines = lines;
        } else {
            items.append(&mut tail_items);
        }
    }

    // Tasks come out of the chunk notes and are merged in code (decision 34); the notes go on
    // without them.
    let (mut items, mut tasks) = take_tasks(items);
    for t in reread_tasks {
        add_task(&mut tasks, t);
    }
    let discussion_notes = discussion_lines(&items);
    note_notes(&format!(
        "--- tasks before the final request{NL}{}",
        tasks_block(&tasks)
    ));
    let tasks_text = clip_lines(
        &tasks_block(&tasks),
        tasks_cap * CHARS_PER_TOKEN,
        MORE_TASKS,
    );
    let dropped = ungrounded.get();
    if dropped > 0 {
        eprintln!(
            "whisper: {dropped} fact(s) in the chunk notes were not in the meeting's transcript; dropped"
        );
    }
    let listed = facts.len();
    let facts_text = clip_lines(
        &facts_block(&facts),
        facts_cap * CHARS_PER_TOKEN,
        MORE_FACTS,
    );
    let chunk_cap = avail.saturating_sub(
        tokens(&notes_text)
            + tokens(&flags_text)
            + tokens(&tasks_text)
            + tokens(&facts_text)
            + tokens(&tail_text),
    ) * CHARS_PER_TOKEN;

    // The words the merged notes may take beside the facts and tasks (a word is about 6 characters
    // with its space): every merge request is asked to stay within its share, so a merge compresses
    // the notes and the code does not have to cut their middle.
    let notes_words = chunk_cap / 6;
    // Merge chunk summaries in batches until they fit beside the notes and flags, or a round
    // stops shrinking them.
    let merge_cap = room(ctx, MERGE_PROMPT)? * CHARS_PER_TOKEN;
    let mut rounds = 0;
    while joined_chars(&items) > chunk_cap && rounds < MAX_MERGE_ROUNDS {
        let before = joined_chars(&items);
        let (merged, cut) = merge_round(llm, meeting_id, items, merge_cap, notes_words, s)?;
        items = merged;
        parts_cut.set(parts_cut.get() + cut);
        rounds += 1;
        if joined_chars(&items) >= before {
            break;
        }
    }
    // shortcut: a model that ignores the reply budget can leave merges too long; cut the middle of
    // each long part rather than fail, so the meeting's end and each part's tasks stay (S-L1).
    let (chunk_text, cut) = fit(&items, chunk_cap);
    let chunk_text = if chunk_text.is_empty() {
        "(none yet)".to_string()
    } else {
        chunk_text
    };

    let request = format!(
        "{}{tail_text}",
        head(
            &notes_text,
            &flags_text,
            &tasks_text,
            &facts_text,
            &chunk_text
        )
    );
    // R6-L1: where the time at stop goes, for the timing gate (counts and seconds only, no text).
    let before_final = started.elapsed();
    let final_started = Instant::now();
    let (raw, cut_short) = run_text_cut(
        llm,
        meeting_id,
        FINISH_PROMPT,
        request.clone(),
        s,
        Some(FINISH_REPLY_TOKENS as u32),
    )?;
    let final_took = final_started.elapsed();
    let raw_chars = raw.chars().count();
    let mut reply = cleanup(&raw);
    let mut reask = "not needed".to_string();
    // One re-ask at most (decisions 34 and 38), naming what to fix: the user's headings missing
    // or out of order (only those the request carried), and body lines that say a speaker will do
    // something the task list lacks, or give a date its task lacks. The model decides; the code
    // never writes a task. Decision 106: speed does not matter for summaries, so there is no
    // deadline and no time test (CoS ruling after the dense 6-run: no time cap), a
    // reply cut at its cap is asked again too, and the asks stop when one fixes nothing or at
    // `MAX_REASKS`; the code then fills the missing headings. It is a patch
    // (decision 45 (a), `apply_patch`): the merged reply is kept unless it leaves more problems
    // than the first.
    let sent = &outline[..carried];
    let mut speakers: Vec<String> = Vec::new();
    for n in named {
        if !speakers.contains(&n.name) {
            speakers.push(n.name.clone());
        }
    }
    let mut asked = 0;
    loop {
        let note = fixes(&reply, sent, &tasks, &speakers, &tail_lines);
        if note.is_empty() || asked >= MAX_REASKS {
            break;
        }
        asked += 1;
        // Decision 45 (a): the patch re-ask. The model writes only what is missing (the
        // headings' sections and `TASK:` lines, about PATCH_TOKENS), and the code merges it
        // into the first reply, so a re-ask costs a few seconds instead of a whole summary. Its
        // reply is capped, so a summary that lacks many tasks is asked again while each ask
        // brings some (the second dense check: 2-3 problems were left after one).
        let note = clip_start(
            &format!("\n\n{PATCH_ASK}{note}"),
            REASK_ROOM * CHARS_PER_TOKEN,
            "\n[…]",
        );
        let reask_started = Instant::now();
        let again = run_patch(llm, meeting_id, format!("{request}{note}"), s);
        let took = reask_started.elapsed().as_secs_f32();
        reask = format!("{asked} ask(s), the last {took:.1} s");
        match again {
            Ok((patch, capped)) => {
                let (merged, added, headings) = apply_patch(&reply, &patch, sent);
                let mut patched = tasks.clone();
                for t in added.iter().cloned() {
                    add_task(&mut patched, t);
                }
                let left = problems(&merged, sent, &patched, &speakers, &tail_lines);
                let before = problems(&reply, sent, &tasks, &speakers, &tail_lines);
                reask = format!(
                    "patch {asked} ran, {took:.1} s: {headings} heading(s) and {} task line(s) \
                     merged, reply {} characters{}, {left} problem(s) left",
                    added.len(),
                    patch.chars().count(),
                    if capped { " (capped)" } else { "" }
                );
                if left <= before {
                    reply = merged;
                    tasks = patched;
                }
                // Again only while an ask makes progress.
                if left >= before {
                    break;
                }
            }
            Err(e) if s.cancelled() => return Err(e),
            Err(e) => {
                eprintln!(
                    "whisper: a meeting summary's re-ask failed, so the first reply is kept: {e:#}"
                );
                break;
            }
        }
    }
    // Thorough mode (decision 38 amended by the CoS): the model decides the tasks, but a body promise
    // the re-ask rounds could not turn into one gets a task copied from the sentence itself (owner
    // and wording as written there; never new content, none without a named owner).
    let mut discussion = discussion_notes;
    discussion.extend(discussion_lines(&items));
    let copied = promised_tasks(&reply, &tasks, &speakers, &facts, &discussion, &said, named);
    if !copied.is_empty() {
        eprintln!(
            "whisper: {} task(s) copied from the summary's own sentences (the re-ask did not give them)",
            copied.len()
        );
        for t in copied {
            add_copied(&mut tasks, t);
        }
    }
    let md = ensure_outline(&reply, &outline);
    // Decision 93 point 4: moments are flags at their press times, and every time is a real one.
    let (md, dropped, inner) = drop_unflagged(&md, flags);
    let real: Vec<u64> = named
        .iter()
        .map(|n| n.seg.start_ms / 1000)
        .chain(flags.iter().map(|f| f.important.1 / 1000))
        .collect();
    let (md, body) = keep_real_times(&md, &real);
    let removed = inner + body;
    // Every time, date and figure in a summary sentence is in the meeting's own words (never invent
    // content): a sentence with one that is not is asked again, then the item is stripped, and the
    // rest stays only if the meeting said it too.
    let support = Support::new(named, notes);
    let (md, fixed) = if named.is_empty() {
        // No transcript lines: nothing a time, date or figure could be checked against.
        (md, FigureCounts::default())
    } else {
        let mut check = FigureCheck {
            llm,
            meeting_id,
            request: &request,
            settings: s,
            support: &support,
            said: &said,
            asks: 0,
            counts: FigureCounts::default(),
        };
        let md = check.fix(&md)?;
        check.fix_tasks(&mut tasks);
        (md, check.counts)
    };
    if fixed.asked + fixed.stripped + fixed.dropped + fixed.hit_bound > 0 {
        eprintln!(
            "whisper: summary times, dates and figures the meeting never said: {} sentence(s) asked \
             again ({} asks), {} stripped, {} dropped, sentences past the {MAX_FIGURE_ASKS}-ask bound: {}",
            fixed.asked, fixed.asks, fixed.stripped, fixed.dropped, fixed.hit_bound
        );
    }
    if dropped + removed > 0 {
        eprintln!(
            "whisper: a meeting summary named {dropped} moment(s) that were no flag's and \
             {removed} time(s) that were no line's; they were taken out"
        );
    }
    let md = ensure_flags(&md, flags, named);
    // A fact the summary lacks is added, never dropped.
    let (md, added) = add_missing_facts(&md, &facts);
    eprintln!(
        "whisper: facts: {listed} kept, {dropped} not in the transcript, {added} added under Other points"
    );
    // The final model's own lines copy the notes' tags: they are tidied the same way.
    let md = tidy_md(&md, &tag_speakers);
    // Decision 152: a line that gives the speaker a role they gave someone else goes, with the right
    // line kept or put back in the meeting's words; a task the owner asked a named person to do is
    // that person's. Before the held tasks are put back, so a wrong owner can't come back with them.
    let (md, mut people) = fix_role_lines(&md, named);
    let (md, sent) = fix_sent_lines(&md, named);
    people.extend(sent);
    // Decision 157: a proposal is credited to whoever said it first.
    let (md, credits) = fix_credits(&md, named);
    people.extend(credits);
    // VC vc-t7long2-L1: a "$" figure says what the meeting said of its number.
    let (md, figures) = fix_dollars(&md, named);
    people.extend(figures);
    let tasks = fix_owners(tasks, &[], named, &mut people);
    let held = tasks.clone();
    // Decision 230: the final list's owners are checked against the notes' tasks and the meeting.
    let mut kept = merge_alike(fix_owners(
        final_tasks(tasks, &md),
        &held,
        named,
        &mut people,
    ));
    let count = |p: &str| people.iter().filter(|e| e.starts_with(p)).count();
    if !people.is_empty() {
        eprintln!(
            "whisper: people: {} task owner(s) changed, {} folded, {} owner(s) unsure, {} role line(s) dropped, {} put back, {} unsure",
            count("owner:"),
            count("folded:"),
            count("unsure owner:"),
            count("dropped:"),
            count("put back:"),
            count("unsure:")
        );
    }
    // Decision 134 (d): every task the code holds reaches the summary whole (`put_back_held`). The
    // held ones get the same owner check first, so a task it moved isn't put back under its old owner
    // (take-back run on 7b2dd679: the chair task listed for Farid and again for Tom).
    let held = fix_owners(held.clone(), &held, named, &mut people);
    put_back_held(&mut kept, held);
    mark_unshown(&mut kept, named, &mut people);
    let all: Vec<String> = kept
        .iter()
        .map(|t| match task_context(t, named) {
            Some(c) => format!("{} (context: {c})", t.show()),
            None => t.show(),
        })
        .collect();
    let (all, figures) = fix_dollar_lines(&all, named);
    people.extend(figures);
    // VC vc-t7fix-L1: how many task lines got a context line (a count only, decision 110).
    let contexts = all.iter().filter(|l| l.contains(" (context: ")).count();
    if contexts > 0 {
        eprintln!("whisper: task context: {contexts} task line(s) got a context line");
    }
    let md = set_tasks(&md, &all);
    // A figure the meeting said that the summary lacks is added as the meeting's own sentence.
    let (md, figures_added, pairs) = add_missing_figures(&md, named);
    if figures_added > 0 {
        eprintln!(
            "whisper: figures: {figures_added} sentence(s) of the meeting added under Other points (a figure the summary lacked), {pairs} of them with the sentence before"
        );
    }
    // Decision 224: every one is kept; past the gate's limit the log says so (a count only).
    if figures_added > MAX_FIGURE_ADDS {
        eprintln!(
            "whisper: figures: {figures_added} figure sentence(s) added, more than the gate's {MAX_FIGURE_ADDS} (all kept)"
        );
    }
    // The orchestrator's A' (VC vc-t7long-M2, M3): the model is measured first, then each sentence
    // with a named item or a figure the summary lacks is added as the meeting said it, at most
    // `MAX_RESTORED`. The logs carry counts only, never the meeting's words.
    let (absent_before, total) = absent_sentences(&md, named);
    let (md, restored) = add_absent_sentences(&md, named);
    if absent_before.len() > MAX_RESTORED {
        eprintln!(
            "whisper: backstop: {} transcript sentences with a named item or a figure were not in the summary, more than its cap of {MAX_RESTORED}",
            absent_before.len()
        );
    }
    for i in 1..=restored.len() {
        eprintln!(
            "whisper: backstop: line {i} of {} added under Other points as the meeting said it (a named item or a figure the summary lacked; a pronoun's lead-in rides in the same line)",
            restored.len()
        );
    }
    let (absent, _) = absent_sentences(&md, named);
    let absent = absent.len();
    note_notes(&format!(
        "--- diagnostic: {absent} of {total} transcript sentences with a named item or a figure have one that is not in the final summary ({} before the backstop, {} added)",
        absent_before.len(),
        restored.len()
    ));
    eprintln!(
        "whisper: {absent} of {total} transcript sentences with a named item or a figure have one that is not in the final summary ({} before the backstop, {} added)",
        absent_before.len(),
        restored.len()
    );
    let mut markdown = spacing(&md);
    if cut {
        markdown = format!("{markdown}\n\n{CUT_NOTICE}");
    }
    // LF-M1 and VB CUT-L1: the final reply, or a chunk or merge it was made from, was cut at its
    // cap; what came is kept, and the summary says so.
    let parts_cut = parts_cut.get();
    if parts_cut > 0 {
        eprintln!("whisper: {parts_cut} part(s) of a meeting summary were cut at their cap");
    }
    if cut_short || parts_cut > 0 {
        markdown = format!("{markdown}\n\n{CUT_SHORT}");
    }
    let tasks = parse_tasks(&markdown);
    eprintln!(
        "whisper: meeting summary timing: {rounds} merge round(s), {:.1} s before the final request; \
         final request about {} prompt tokens, reply {raw_chars} characters, {:.1} s; re-ask {reask}; \
         {:.1} s in all",
        before_final.as_secs_f32(),
        tokens(FINISH_PROMPT) + tokens(&request),
        final_took.as_secs_f32(),
        started.elapsed().as_secs_f32()
    );
    Ok(Summary {
        markdown,
        tasks,
        absent_before,
        restored,
        people,
        figures_added,
    })
}

/// The most times the patch re-ask is asked: each ask is capped at `PATCH_TOKENS`, so a summary that
/// lacks many tasks takes several (it stops as soon as one makes no progress).
const MAX_REASKS: usize = 4;

/// Tokens every final request keeps free for the re-ask's note of what to fix (the patch ask is
/// kept short so its lines and a few task lines fit, decision 45 (a)).
const REASK_ROOM: usize = 128;
/// The patch re-ask's reply, in tokens (decision 45 (a)). This branch's requests carry no reply cap
/// of their own, so the ask states it; the timing line records the reply's length.
const PATCH_TOKENS: usize = 300;
/// The patch re-ask's opening (decision 45 (a)); `fixes` follows it with what is missing.
const PATCH_ASK: &str =
    "Your summary missed what is listed below. Reply only with the missing parts, under 300 tokens.";

/// The patch re-ask's request (decision 45 (a), planner #52). Its reply is capped at `PATCH_TOKENS`
/// (the crate's token estimate): past it the job is stopped, and only the reply's complete lines
/// are kept, so a cut line never merges. This branch's requests carry no `max_tokens` of their own,
/// so the cap is applied as the reply streams in. Returns the reply and whether the cap cut it.
fn run_patch(
    llm: &dyn Llm,
    meeting_id: &str,
    suffix: String,
    s: &Settings,
) -> anyhow::Result<(String, bool)> {
    if s.cancelled() {
        anyhow::bail!("{CANCELLED}");
    }
    let prompt = Prompt {
        prefix: FINISH_PROMPT.to_string(),
        suffix,
    };
    let job = llm.submit_keyed(prompt, Priority::Meeting, meeting_id);
    let mut reply = String::new();
    let mut capped = false;
    for piece in job.tokens.iter() {
        reply.push_str(&piece);
        if tokens(&reply) > PATCH_TOKENS {
            capped = true;
            job.cancel();
            break;
        }
        if s.cancelled() {
            job.cancel();
            anyhow::bail!("{CANCELLED}");
        }
    }
    if !capped {
        match job.outcome() {
            Outcome::Done => return Ok((reply.trim().to_string(), false)),
            // Cut at the server's own limit: keep the complete lines, as for the cap.
            Outcome::Truncated => {}
            Outcome::Merged => {
                anyhow::bail!("the queue merged the meeting summary's re-ask into another job")
            }
            Outcome::Failed(why) => anyhow::bail!("the meeting summary's re-ask failed: {why}"),
            Outcome::Cancelled => anyhow::bail!("the meeting summary's re-ask was cancelled"),
        }
    }
    let cut: String = reply.chars().take(PATCH_TOKENS * CHARS_PER_TOKEN).collect();
    let complete = cut.rfind('\n').map_or("", |end| &cut[..end]);
    Ok((complete.trim().to_string(), true))
}

/// The seconds a `[m:ss]` / `[mm:ss]` / `[h:mm:ss]` token stands for (brackets included).
fn stamp_secs(token: &str) -> Option<u64> {
    let inner = token.strip_prefix('[')?.strip_suffix(']')?;
    let parts: Vec<&str> = inner.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    parts.iter().try_fold(0u64, |acc, p| {
        p.chars()
            .all(|c| c.is_ascii_digit())
            .then(|| p.parse::<u64>().ok())
            .flatten()
            .map(|n| acc * 60 + n)
    })
}

/// `line` with each time a flag's (compared in seconds, so "[5:00]" is 05:00) written as the flag's
/// time, and each time that is no flag's taken out with its space before. Other bracketed text
/// is kept.
fn strip_unflagged_times(line: &str, flag_secs: &[u64]) -> (String, usize) {
    let mut out = String::with_capacity(line.len());
    let mut removed = 0;
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let Some(len) = rest[open..].find(']') else {
            break;
        };
        let token = &rest[open..open + len + 1];
        match stamp_secs(token) {
            Some(s) if flag_secs.contains(&s) => {
                out.push_str(&rest[..open]);
                out.push_str(&format!("[{}]", stamp(s * 1000)));
            }
            Some(_) => {
                out.push_str(rest[..open].trim_end_matches(' '));
                removed += 1;
            }
            None => out.push_str(&rest[..open + len + 1]),
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    (out, removed)
}

/// "Important moments" holds the flagged moments only (planner #52, decision 93 point 4): a line
/// there not led by a flag's time (no time, or a time that is no flag's) is dropped, and counted.
/// The model sometimes adds moments nobody flagged; `ensure_flags` then adds any flag still
/// missing, at its press time. A section left with no lines goes too. Returns the text, the count
/// of dropped lines, and the count of other times taken out of the kept ones.
fn drop_unflagged(md: &str, flags: &[Flag]) -> (String, usize, usize) {
    let secs: Vec<u64> = flags.iter().map(|f| f.important.1 / 1000).collect();
    let mut out: Vec<String> = Vec::new();
    let mut in_moments = false;
    let mut dropped = 0;
    let mut times = 0;
    let mut heading_at: Option<usize> = None;
    let close = |out: &mut Vec<String>, heading_at: &mut Option<usize>| {
        if let Some(h) = heading_at.take() {
            if out[h + 1..].iter().all(|x| x.trim().is_empty()) {
                out.truncate(h);
            }
        }
    };
    for l in md.lines() {
        if l.starts_with("## ") {
            if in_moments {
                close(&mut out, &mut heading_at);
            }
            in_moments = l.to_lowercase().contains("important");
            if in_moments {
                heading_at = Some(out.len());
            }
        } else if in_moments {
            let b = l
                .trim_start()
                .trim_start_matches(['-', '*', '+'])
                .trim_start();
            if b.is_empty() {
                out.push(l.to_string());
                continue;
            }
            // Only a line led by a flag's time stays (compared in seconds, VB nit).
            let lead = b
                .starts_with('[')
                .then(|| b.find(']').and_then(|e| stamp_secs(&b[..=e])))
                .flatten();
            if !lead.is_some_and(|s| secs.contains(&s)) {
                dropped += 1;
                continue;
            }
            // M1(b): every other time in the bullet is a flag's, written as the flag's time.
            let (kept, removed) = strip_unflagged_times(l, &secs);
            times += removed;
            out.push(kept);
            continue;
        }
        out.push(l.to_string());
    }
    if in_moments {
        close(&mut out, &mut heading_at);
    }
    (out.join("\n"), dropped, times)
}

/// Decision 93 point 4: every `[m:ss]` time in the summary is a real moment, the start of one of
/// the meeting's lines or a flag's press time (`secs`); any other is taken out (the words around it
/// stay), and counted. A matching time is written the one way (`stamp`). Headings are left as they
/// are: they are the user's own outline.
fn keep_real_times(md: &str, secs: &[u64]) -> (String, usize) {
    let mut removed = 0;
    let out: Vec<String> = md
        .lines()
        .map(|l| {
            if l.starts_with('#') {
                return l.to_string();
            }
            let (kept, n) = strip_unflagged_times(l, secs);
            removed += n;
            kept
        })
        .collect();
    (out.join("\n"), removed)
}

/// Merges a patch re-ask's reply into the first reply (decision 45 (a)): each section whose
/// heading is one of `sent` the first reply lacks goes in its place (the rest of the missing ones
/// are `ensure_outline`'s), and every `TASK: who | what | when` line, or bullet under a tasks
/// heading, is returned as a task to merge into the list. The code never writes a task itself.
/// Returns the merged Markdown, the tasks, and how many headings were filled.
fn apply_patch(md: &str, patch: &str, sent: &[Heading]) -> (String, Vec<Task>, usize) {
    let patch = clip_end(patch, PATCH_TOKENS * CHARS_PER_TOKEN * 2);
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut tasks = Vec::new();
    let mut in_tasks = false;
    for l in patch.lines() {
        let t = l.trim();
        if let Some(h) = heading_text(t) {
            in_tasks = is_tasks_heading(t);
            sections.push((norm(h), Vec::new()));
            continue;
        }
        let bullet = bullet_body(t);
        if let Some(rest) = task_tag(bullet.unwrap_or(t)) {
            tasks.extend(Task::from_line(rest));
            continue;
        }
        if in_tasks {
            tasks.extend(bullet.and_then(Task::from_bullet));
            continue;
        }
        if let Some((_, body)) = sections.last_mut() {
            if !t.is_empty() {
                body.push(l.trim_end().to_string());
            }
        }
    }
    let lines: Vec<String> = md.lines().map(str::to_string).collect();
    let missing = locate(&lines, sent);
    let mut filled = 0;
    let body = |i: usize| -> Option<Vec<String>> {
        if missing[i].is_some() {
            return None;
        }
        let want = norm(&sent[i].text);
        sections
            .iter()
            .find(|(h, b)| *h == want && !b.is_empty())
            .map(|(_, b)| b.clone())
    };
    let mut kept = lines.clone();
    for (i, h) in sent.iter().enumerate() {
        if body(i).is_none() {
            continue;
        }
        filled += 1;
        // A heading the first reply has out of order: the patch rewrote its section, so the
        // misplaced one goes, and the patched one goes in its place.
        let want = norm(&h.text);
        if let Some(j) = kept
            .iter()
            .position(|l| heading_text(l).is_some_and(|h| norm(h) == want))
        {
            let end = kept[j + 1..]
                .iter()
                .position(|l| heading_text(l).is_some())
                .map_or(kept.len(), |p| j + 1 + p);
            kept.drain(j..end);
        }
    }
    let md = kept.join("\n");
    let merged = fill_outline(&md, sent, &|i| {
        body(i).unwrap_or_else(|| vec![NOTHING_CAPTURED.to_string()])
    });
    (merged, tasks, filled)
}
/// Introduces the transcript of the last window when it goes into the final request as it is.
const TAIL_LABEL: &str = "Transcript of the meeting's last minutes, not in the notes yet:";
/// Under a heading from the user's notes the summary had nothing for (decision 34).
pub const NOTHING_CAPTURED: &str = "Nothing specific was captured on this.";

/// One heading of the user's outline: its depth (0 for a top-level line) and the user's words.
struct Heading {
    depth: usize,
    text: String,
}

impl Heading {
    /// `## text` at the top level, `### text` one level in, and so on.
    fn line(&self) -> String {
        format!("{} {}", "#".repeat((self.depth + 2).min(6)), self.text)
    }
}

/// The user's notes as an ordered heading list (decision 34): each line or bullet is one heading,
/// and an indented line sits under the less indented line above it.
fn outline(notes: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut indents: Vec<usize> = Vec::new();
    for raw in notes.lines() {
        let text = strip_marker(raw.trim());
        if text.is_empty() {
            continue;
        }
        let indent: usize = raw
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum();
        while indents.last().is_some_and(|&i| i >= indent) {
            indents.pop();
        }
        out.push(Heading {
            depth: indents.len(),
            text,
        });
        indents.push(indent);
    }
    out
}

/// A notes line without its "#"s, list marker, numbering or checkbox, or a trailing colon.
fn strip_marker(line: &str) -> String {
    let mut t = line.trim_start_matches('#').trim_start();
    t = bullet_body(t).unwrap_or(t);
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        let after = &t[digits..];
        if let Some(r) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            t = r.trim_start();
        }
    }
    for b in ["[ ] ", "[x] ", "[X] "] {
        t = t.strip_prefix(b).unwrap_or(t);
    }
    t.trim().trim_end_matches(':').trim().to_string()
}

/// The text after a list marker ("- ", "* ", "+ ", "• " and the like), if `t` is a bullet.
fn bullet_body(t: &str) -> Option<&str> {
    ["- ", "* ", "+ ", "• ", "· ", "– ", "— "]
        .iter()
        .find_map(|m| t.strip_prefix(*m))
        .map(str::trim_start)
}

/// Lower case, letters and digits only, single spaces.
fn norm(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Markdown heading's text, or `None` for any other line.
fn heading_text(l: &str) -> Option<&str> {
    let t = l.trim_start();
    t.starts_with('#')
        .then(|| t.trim_start_matches('#').trim().trim_matches('*').trim())
}

/// The line of each outline heading in `lines`, taken in order; `None` for one missing or out of
/// order.
fn locate(lines: &[String], outline: &[Heading]) -> Vec<Option<usize>> {
    let mut from = 0;
    outline
        .iter()
        .map(|h| {
            let want = norm(&h.text);
            let hit = (from..lines.len())
                .find(|&i| heading_text(&lines[i]).is_some_and(|t| norm(t) == want));
            if let Some(i) = hit {
                from = i + 1;
            }
            hit
        })
        .collect()
}

/// How many of the outline's headings `md` lacks or has out of order.
fn missing_headings(md: &str, outline: &[Heading]) -> usize {
    let lines: Vec<String> = md.lines().map(str::to_string).collect();
    locate(&lines, outline)
        .iter()
        .filter(|f| f.is_none())
        .count()
}

/// The fixed sections after the user's headings.
fn is_closing_section(l: &str) -> bool {
    l.starts_with("## ")
        && heading_text(l).is_some_and(|t| {
            let t = norm(t);
            [
                "other points",
                "other discussion",
                "important moments",
                "decisions",
                "tasks",
            ]
            .iter()
            .any(|s| t.starts_with(*s))
        })
}

/// Inserts each outline heading `md` lacks, in its place (before the next heading of the outline
/// that is there, else before the closing sections), with `NOTHING_CAPTURED` under it, and writes
/// every heading as the outline's own line.
fn ensure_outline(md: &str, outline: &[Heading]) -> String {
    let md = fill_outline(md, outline, &|_| vec![NOTHING_CAPTURED.to_string()]);
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    // The code carries the structure (decision 34): each heading the model wrote is rewritten to
    // the outline's own line, at the outline's level ("# budget" from the model becomes "## budget").
    for (h, at) in outline.iter().zip(locate(&lines, outline)) {
        if let Some(i) = at {
            lines[i] = h.line();
        }
    }
    lines.join("\n")
}

/// Inserts each outline heading `md` lacks, in its place (before the next heading of the outline
/// that is there, else before the closing sections), with `body(i)` under heading `i`.
fn fill_outline(md: &str, outline: &[Heading], body: &dyn Fn(usize) -> Vec<String>) -> String {
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    for _ in 0..outline.len() {
        let found = locate(&lines, outline);
        let Some(i) = found.iter().position(Option::is_none) else {
            break;
        };
        let at = match found[i + 1..].iter().find_map(|f| *f) {
            Some(next) => next,
            None => {
                let start = found[..i]
                    .iter()
                    .rev()
                    .find_map(|f| *f)
                    .map_or(0, |p| p + 1);
                lines[start..]
                    .iter()
                    .position(|l| is_closing_section(l))
                    .map_or(lines.len(), |p| start + p)
            }
        };
        let mut section = vec![outline[i].line()];
        section.extend(body(i));
        section.push(String::new());
        lines.splice(at..at, section);
    }
    lines.join("\n")
}

/// A task: who, what, and when (`None` without a date).
#[derive(Debug, Clone)]
struct Task {
    who: String,
    what: String,
    /// The due date: the latest date said for the task. What reads a task's date reads this one.
    when: Option<String>,
    /// d211: the other dates said for the same task, in the order said, each once and never `when`
    /// (no date said in a meeting is dropped). The task shows them all, `when` last.
    earlier: Vec<String>,
    /// Decision 231: the notes and the meeting don't settle its owner (decision 230); its line ends
    /// with `UNSURE_MARK`.
    unsure: bool,
}

/// Decision 231 (the orchestrator, on d230's unsure mark): what ends the line of a task whose owner is
/// unsure, after its date and before any "(context: ...)", where the user reads the task list.
const UNSURE_MARK: &str = " (owner unsure)";

/// Decision 231: `line` without its closing `UNSURE_MARK`, and whether it had one. Every reader of a
/// task line takes it off first, so it is never read as the task's date or words.
fn without_unsure_mark(line: &str) -> (&str, bool) {
    let line = line.trim_end();
    let mark = UNSURE_MARK.trim_start();
    match line.len().checked_sub(mark.len()) {
        Some(at) if line.is_char_boundary(at) && line[at..].eq_ignore_ascii_case(mark) => {
            (line[..at].trim_end(), true)
        }
        _ => (line, false),
    }
}

/// Decision 134 (d), the put-back guard: every task the code holds reaches the summary whole, whatever
/// the model did with the list. One that no kept task holds (the same owner and all its words) and
/// that was merged into none is put back as it is.
fn put_back_held(kept: &mut Vec<Task>, held: Vec<Task>) {
    for h in held {
        let there = kept
            .iter()
            .any(|t| merges(&h, t) || (t.who.eq_ignore_ascii_case(&h.who) && holds(&h, t)));
        if !there {
            kept.push(h);
        }
    }
}

/// Chunk tasks this alike are one task, merged (share of the shorter one's words).
const SAME_TASK: f32 = 0.7;
/// A task the final summary lists that is this like a listed one is that task, not a new one.
const SAME_AS_LISTED: f32 = 0.6;
const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "at", "be", "by", "for", "from", "in", "it", "of", "on", "or", "the", "this",
    "that", "to", "will", "with",
];

/// Whether `what` starts like the rest of a sentence cut where its verb stood: "this cut, and it was
/// decided ...", "this reduction" (smoke on 0e0850d5). A demonstrative with a verb cue in the next two
/// words is a task ("this needs sign-off from legal", VB TK-L1).
fn is_fragment_start(what: &str) -> bool {
    const CUES: &[&str] = &[
        "needs", "need", "must", "should", "has", "have", "will", "can", "is", "was", "are",
        "were", "would", "could", "may", "might", "to",
    ];
    let mut words = what.split_whitespace().map(|w| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    });
    let first = words.next().unwrap_or_default();
    let next: Vec<String> = words.take(2).collect();
    // "this week send the deck", "this Friday call Sam": a date phrase before the verb (VB TL-L1).
    let dated = next.first().is_some_and(|w| {
        DATE_WORDS.contains(&w.as_str()) || MONTHS.iter().any(|(m, a)| w == m || w == a)
    });
    ["this", "that", "these", "those"].contains(&first.as_str())
        && !dated
        && !next.iter().any(|w| CUES.contains(&w.as_str()))
}

/// Words that name a day or a stretch of time, as the second word of a task that starts "this ...".
const DATE_WORDS: &[&str] = &[
    "week",
    "weekend",
    "today",
    "tomorrow",
    "tonight",
    "morning",
    "afternoon",
    "evening",
    "quarter",
    "month",
    "year",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

impl Task {
    fn new(who: &str, what: &str, when: Option<String>) -> Option<Task> {
        let who = who.trim();
        let what = what.trim().trim_end_matches('.').trim();
        // Option 1 (orchestrator, dense x2 smoke on 57bffcd0): a trailing tag that names the owner
        // says nothing "Owner:" doesn't ("Mei: shrink ... (Mei) (Mei)"), so it goes, as a date
        // that is only the owner's name does. A tag naming anyone else stays.
        let what = without_owner_tags(what, who);
        let when = when.filter(|w| !names_owner(w, who));
        if !what.chars().any(char::is_alphanumeric)
            || what.eq_ignore_ascii_case("none")
            || who.starts_with('<')
            || what.starts_with('<')
            || is_fragment_start(what)
        {
            return None;
        }
        Some(Task {
            who: who.to_string(),
            what: what.to_string(),
            when,
            earlier: Vec::new(),
            unsure: false,
        })
    }

    /// d211: every date said for the task, in the order said, `when` (the latest) last.
    fn dates(&self) -> Vec<String> {
        self.earlier
            .iter()
            .cloned()
            .chain(self.when.clone())
            .collect()
    }

    /// d211: `date` said for the task after the dates it has: it becomes the due date, and a date it
    /// already had (any case) is shown once, where it was said last, as first written.
    fn add_date(&mut self, date: String) {
        let mut dates = self.dates();
        // Said before: the first spelling stays.
        let same = |d: &String| d.trim().eq_ignore_ascii_case(date.trim());
        let date = dates.iter().find(|d| same(d)).cloned().unwrap_or(date);
        dates.retain(|d| !d.trim().eq_ignore_ascii_case(date.trim()));
        dates.push(date);
        self.when = dates.pop();
        self.earlier = dates;
    }

    /// d211: the dates of `t`, the same task, into this one, which keeps its own due date when it has
    /// one: a date of `t`'s it lacks goes before it (`merge_alike`).
    fn take_dates_keeping_own(&mut self, t: &Task) {
        if self.when.is_none() {
            self.when = t.when.clone();
            self.earlier = t.earlier.clone();
            return;
        }
        for d in t.dates() {
            if !self
                .dates()
                .iter()
                .any(|o| o.trim().eq_ignore_ascii_case(d.trim()))
            {
                self.earlier.push(d);
            }
        }
    }

    /// The part after "TASK:" of a chunk's `TASK: who | what | when` line.
    fn from_line(rest: &str) -> Option<Task> {
        let parts: Vec<&str> = rest.split('|').map(str::trim).collect();
        let (who, what, when) = match parts.as_slice() {
            [] => return None,
            [what] => ("", *what, None),
            [who, what] => (*who, *what, None),
            [who, what, when, ..] => (*who, *what, Some(*when)),
        };
        let when = when
            .filter(|w| !w.is_empty() && !no_date(w))
            .map(str::to_string);
        Task::new(who, what, when)
    }

    /// A summary bullet: "Owner: what (when)", the owner and date optional.
    fn from_bullet(b: &str) -> Option<Task> {
        let b = b
            .trim()
            .trim_start_matches("[ ] ")
            .trim_start_matches("[x] ")
            .trim_start_matches("[X] ")
            .trim();
        // Decision 231: the unsure mark is no date.
        let (b, unsure) = without_unsure_mark(b);
        let (who, rest) = match b.split_once(':') {
            Some((w, r)) if !w.trim().is_empty() && w.split_whitespace().count() <= 4 => {
                (w.trim(), r.trim())
            }
            _ => ("", b),
        };
        let (who, rest) = unlabel_owner(who, rest);
        let (what, when) = match rest.strip_suffix(')').and_then(|r| r.rsplit_once('(')) {
            // VC vc-t7long2-L1: "(N/A)" is no date.
            Some((what, when)) if no_date(when) => (what.trim(), None),
            Some((what, when)) if !when.trim().is_empty() => {
                (what.trim(), Some(when.trim().to_string()))
            }
            _ => (rest, None),
        };
        // d211: a copied list of dates ("Friday, then Monday") is the dates said, the last the due
        // date.
        // date. Built as `add_date` builds a task's dates (VC L3): a date said again is shown once.
        let dates: Vec<String> = when
            .as_deref()
            .map(|w| w.split(", then ").map(|d| d.trim().to_string()).collect())
            .unwrap_or_default();
        let mut t = Task::new(who, what, None)?;
        for d in dates {
            if !d.is_empty() && !names_owner(&d, &t.who) {
                t.add_date(d);
            }
        }
        Some(Task { unsure, ..t })
    }

    fn show(&self) -> String {
        let mut s = if self.who.is_empty() {
            self.what.clone()
        } else {
            format!("{}: {}", self.who, self.what)
        };
        if !self.earlier.is_empty() {
            // d211: every date said, in the order said, the latest last.
            s.push_str(&format!(" ({})", self.dates().join(", then ")));
        } else if let Some(when) = &self.when {
            // VC vc-t7norm-L2 and L1: words that end with their own date (in brackets or not, "by
            // next Wednesday") show it once. A name in brackets is no date: "tell Priya (Priya)"
            // keeps it.
            let words = self.what.trim_end().trim_end_matches(')').to_lowercase();
            if is_name_tag(when) || !words.ends_with(&when.to_lowercase()) {
                s.push_str(&format!(" ({when})"));
            }
        }
        if self.unsure {
            s.push_str(UNSURE_MARK);
        }
        s
    }

    /// The same task: the same owner (or one without), and at least `share` of the shorter
    /// description's words in the other.
    fn same(&self, o: &Task, share: f32) -> bool {
        let (a, b) = (keywords(&self.who), keywords(&o.who));
        let owner = a.is_empty() || b.is_empty() || a.iter().any(|w| b.contains(w));
        let (ka, kb) = (keywords(&self.what), keywords(&o.what));
        // One says nothing the other lacks in its names and figures (VB TW3-M1): "email Jordan about
        // the EU terms" is not "email Marta about the EU terms". A task's own date counts as part of
        // it ("...with the CTO (Tuesday)" has Tuesday), and either one may be the smaller.
        let text = |t: &Task| format!("{} {}", t.what, t.when.as_deref().unwrap_or_default());
        let within = |small: &Task, big: &Task| {
            let big_text = text(big);
            let (kw, figures) = (keywords(&big_text), numbers(&big_text));
            names(&small.what).iter().all(|w| kw.contains(w))
                && numbers(&small.what).iter().all(|f| figures.contains(f))
        };
        // The one with fewer words must be within the other; of two the same size either may be, but
        // a task with no name or figure is not within a named one only for having nothing to check
        // (VB TB-L1).
        let bare = |t: &Task| names(&t.what).is_empty() && numbers(&t.what).is_empty();
        let strict = |small: &Task, big: &Task| within(small, big) && !(bare(small) && !bare(big));
        let alike = if ka.len() < kb.len() {
            within(self, o)
        } else if ka.len() > kb.len() {
            within(o, self)
        } else {
            strict(self, o) || strict(o, self)
        };
        owner && alike && overlap(&ka, &kb) >= share
    }
}

/// The model can copy the request's own label into a task: "Owner: Hugo will send the menu". The
/// word "Owner" is no person (fe1-f3-ownerprefix-L1): the name after it is the owner, the words
/// after "will" the task; with no such name the task has no owner.
fn unlabel_owner<'a>(who: &'a str, rest: &'a str) -> (&'a str, &'a str) {
    if !who.eq_ignore_ascii_case("owner") {
        return (who, rest);
    }
    let Some((left, what)) = rest.split_once(" will ") else {
        return ("", rest);
    };
    let name = left.split('(').next().unwrap_or_default().trim();
    if name.is_empty() || name.split_whitespace().count() > 3 || what.trim().is_empty() {
        return ("", rest);
    }
    (name, what.trim())
}

/// The words that carry meaning: lower case, no small words, a plural "s" dropped.
fn keywords(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP_WORDS.contains(w))
        .map(|w| {
            let stem = if w.len() > 3 {
                w.strip_suffix('s').unwrap_or(w)
            } else {
                w
            };
            stem.to_string()
        })
        .collect()
}

/// The share of the shorter list's words that are in the other.
fn overlap(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return if a == b { 1.0 } else { 0.0 };
    }
    let shared = a.iter().filter(|w| b.contains(*w)).count().min(b.len());
    shared as f32 / a.len().min(b.len()) as f32
}

/// Adds `t` to `list`, or merges it into the task it repeats (keeping the fuller wording, the
/// latest date seen, since a later window can reschedule, and any owner either has).
fn add_task(list: &mut Vec<Task>, t: Task) {
    match list
        .iter_mut()
        .find(|o| o.same(&t, SAME_TASK) && !other_dates(o, &t))
    {
        Some(old) => absorb(old, t),
        None => list.push(t),
    }
}

/// Whether `a` and `b` each give a date, wherever it sits (in brackets or in the words), and the two
/// differ: two tasks then, as `merges` reads them (VC vc-t7norm-L1). The same words with another
/// date in brackets are one task moved, not two: the later date wins (`absorb`).
fn other_dates(a: &Task, b: &Task) -> bool {
    let words = |t: &Task| {
        t.what
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
    };
    if words(a) == words(b) {
        return false;
    }
    let dates = |t: &Task| {
        let mut d = date_words(&format!(
            "{} {}",
            t.what,
            t.when.as_deref().unwrap_or_default()
        ));
        d.sort();
        d.dedup();
        d
    };
    let (da, db) = (dates(a), dates(b));
    !da.is_empty() && !db.is_empty() && da != db
}

/// Whether a task's bracket `when` is a name and no date: words written as names only (a capital,
/// then small letters too), none of them a day, a month or a figure ("Priya", "Priya Shah"; not
/// "next Wednesday", "Q3", "ASAP" or "next sprint").
fn is_name_tag(when: &str) -> bool {
    let words: Vec<&str> = when.split_whitespace().collect();
    !words.is_empty()
        && date_words(when).is_empty()
        && !when.chars().any(|c| c.is_ascii_digit())
        && words
            .iter()
            .all(|w| w.starts_with(char::is_uppercase) && w.contains(char::is_lowercase))
}

/// `t` into the task `old` it repeats: the fuller wording, every date either said in the order said
/// (`t`'s after `old`'s, so the latest is the due date; d211), any owner either has.
fn absorb(old: &mut Task, t: Task) {
    // Decision 231: a task one of whose lines has an unsure owner keeps the mark.
    old.unsure |= t.unsure;
    if t.what.len() > old.what.len() {
        old.what = t.what.clone();
    }
    for d in t.dates() {
        old.add_date(d);
    }
    if old.who.is_empty() {
        old.who = t.who;
    }
}

/// Whether every word of `small`'s description, but its date words, is in `big`'s (its description and
/// its date).
fn holds(small: &Task, big: &Task) -> bool {
    let text = format!("{} {}", big.what, big.when.as_deref().unwrap_or_default());
    let words = keywords(&text);
    // A day or a date word of the smaller one is no word to find ("by Thursday" for a listed Friday).
    let dates = date_words(&small.what);
    keywords(&small.what)
        .iter()
        .filter(|w| !dates.contains(w))
        .all(|w| words.contains(w))
}

/// Whether a listed task takes the wording of the promise that holds all of its words (VB TH-M2): it
/// has at least two words besides dates, and the promise says no day or date the listed task lacks.
fn adopts(listed: &Task, promise: &Task) -> bool {
    let own = date_words(&listed.what);
    let words = keywords(&listed.what)
        .into_iter()
        .filter(|w| !own.contains(w))
        .count();
    let known = date_words(&format!(
        "{} {}",
        listed.what,
        listed.when.as_deref().unwrap_or_default()
    ));
    // A listed task with no day at all takes the promise's day (re-smoke on 6a9e382a: "get two contractor
    // quotes" listed without "by next Wednesday"); one with another day keeps its own.
    words >= 2 && (known.is_empty() || date_words(&promise.what).iter().all(|d| known.contains(d)))
}

/// Adds a task copied from a sentence of the summary: into the task it repeats only when one says all
/// the words of the other ("update the guide" and "update the interview guide this week ..."), else
/// as a task of its own: "ask legal about the EU terms" is not the longer "email Marta about the EU
/// terms ... to ask about it", though most of its words are there (CoS ruling after the final gate).
fn add_copied(list: &mut Vec<Task>, t: Task) {
    let near = |o: &Task| o.same(&t, SAME_AS_LISTED);
    // The listed task the promise holds and whose wording it may take (`adopts`) first, as
    // `promised_tasks` decided (VB TG-L5): an earlier one with another day keeps its own.
    let adopted = list
        .iter()
        .position(|o| near(o) && holds(o, &t) && adopts(o, &t));
    let held = list
        .iter()
        .position(|o| near(o) && (holds(&t, o) || holds(o, &t)));
    match adopted.or(held) {
        Some(i) => absorb(&mut list[i], t),
        None => list.push(t),
    }
}

/// The names and figures of a task's description, lower case, once each. The first word is not a
/// name for starting a sentence with a capital ("Send the deck").
fn anchors(t: &Task) -> Vec<String> {
    let mut chars = t.what.chars();
    let text: String = match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    };
    let mut out = names(&text);
    out.extend(numbers(&text));
    out.sort();
    out.dedup();
    out
}

/// At least this share of the smaller task's other words must be in the bigger one for two tasks with
/// the same names and figures to be one task.
const MERGE_WORDS: f32 = 0.5;

/// ... and at least this many of them (VB TH-M1: one shared word of two is not half a task).
const MERGE_SHARED: usize = 2;

/// Two tasks that are one: the same owner, the same names and figures (at least one), and half of the
/// smaller one's other words in the bigger one; and not two different dates. "Ask legal about the EU
/// terms" and "email Marta Kovacs about the EU terms" have other names, so they are two tasks.
fn merges(a: &Task, b: &Task) -> bool {
    let (wa, wb) = (keywords(&a.who), keywords(&b.who));
    if wa.is_empty() || wb.is_empty() || !wa.iter().any(|w| wb.contains(w)) {
        return false;
    }
    if let (Some(x), Some(y)) = (&a.when, &b.when) {
        if !x.eq_ignore_ascii_case(y) {
            return false;
        }
    }
    // VC vc-t7norm-L1: a date counts wherever it sits, in brackets or in the words ("(next
    // Wednesday)", "by next Wednesday"); two different dates are two tasks.
    let dates = |t: &Task| {
        let mut d = date_words(&format!(
            "{} {}",
            t.what,
            t.when.as_deref().unwrap_or_default()
        ));
        d.sort();
        d.dedup();
        d
    };
    let (da, db) = (dates(a), dates(b));
    if !da.is_empty() && !db.is_empty() && da != db {
        return false;
    }
    let undated = |t: &Task| -> Vec<String> {
        anchors(t)
            .into_iter()
            .filter(|w| !da.contains(w) && !db.contains(w))
            .collect()
    };
    let (aa, ab) = (undated(a), undated(b));
    // Only a date in common (no name or figure) is a weaker anchor: more of the words must agree.
    let date_only = aa.is_empty() && !da.is_empty() && da == db;
    if (aa.is_empty() && !date_only) || aa != ab {
        return false;
    }
    let rest = |t: &Task| -> Vec<String> {
        keywords(&t.what)
            .into_iter()
            .filter(|w| !aa.contains(w) && !da.contains(w) && !db.contains(w))
            .collect()
    };
    let (ra, rb) = (rest(a), rest(b));
    let (small, big) = if ra.len() <= rb.len() {
        (&ra, &rb)
    } else {
        (&rb, &ra)
    };
    let shared = small.iter().filter(|w| big.contains(*w)).count();
    if date_only {
        return shared > MERGE_SHARED && share(small, big) >= SAME_TASK;
    }
    shared >= MERGE_SHARED && share(small, big) >= MERGE_WORDS
}

/// Verbs that hand something to someone: an action of its own, not another wording of one.
const HAND_OVERS: &[&str] = &["send", "share", "email", "give", "forward", "deliver"];

/// The tasks with those that are one task merged (see `merges`): the fuller wording stays, with any
/// date either has, at the place of the first. A date only the other wording says keeps that wording
/// with it (vc-d230-keptwords-L1); `merges` already holds names and figures equal.
fn merge_alike(list: Vec<Task>) -> Vec<Task> {
    let mut out: Vec<Task> = Vec::new();
    for t in list {
        match out.iter().position(|o| merges(o, &t)) {
            Some(i) => {
                let old = &mut out[i];
                // Decision 231: the merged task keeps either line's unsure mark.
                old.unsure |= t.unsure;
                // d211: every date either said is kept; the first line's stays the due date.
                old.take_dates_keeping_own(&t);
                let mut other = t;
                if other.what.len() > old.what.len() {
                    std::mem::swap(&mut old.what, &mut other.what);
                }
                let have = date_words(&format!("{} {}", old.what, old.dates().join(" ")));
                // A hand-over the kept wording doesn't say ("send the revised deck" beside "mark the
                // changes in the revised deck") is kept with it.
                let lost = other
                    .what
                    .split_whitespace()
                    .next()
                    .and_then(|w| keywords(w).into_iter().next())
                    .is_some_and(|v| {
                        HAND_OVERS.contains(&v.as_str()) && !keywords(&task_text(old)).contains(&v)
                    });
                if date_words(&other.what).iter().any(|d| !have.contains(d)) || lost {
                    join_detail(old, &other);
                }
            }
            None => out.push(t),
        }
    }
    out
}

/// `s` without a leading "TASK:" (any case), if it has one.
fn task_tag(s: &str) -> Option<&str> {
    s.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("task:"))
        .map(|_| &s[5..])
}

/// Takes the tasks out of chunk notes: `TASK:` lines anywhere, and bullets under a "Tasks:" line
/// (notes in the older format). The notes keep everything else; the tasks come back in order,
/// each repeat merged into the first (decision 34).
fn take_tasks(items: Vec<String>) -> (Vec<String>, Vec<Task>) {
    let mut tasks = Vec::new();
    let mut kept = Vec::new();
    for item in items {
        let mut lines = Vec::new();
        let mut in_tasks = false;
        for l in item.lines() {
            let t = l.trim();
            let bullet = bullet_body(t);
            if let Some(rest) = task_tag(bullet.unwrap_or(t)) {
                if let Some(task) = Task::from_line(rest) {
                    add_task(&mut tasks, task);
                }
                continue;
            }
            if bullet.is_none() && t.ends_with(':') && t.len() <= 40 {
                in_tasks = t.to_lowercase().starts_with("task");
                if in_tasks {
                    continue;
                }
            } else if in_tasks {
                if let Some(b) = bullet {
                    if let Some(task) = Task::from_bullet(b) {
                        add_task(&mut tasks, task);
                    }
                    continue;
                }
            }
            lines.push(l);
        }
        let text = lines.join("\n").trim().to_string();
        if !text.is_empty() {
            kept.push(text);
        }
    }
    (kept, tasks)
}

/// `s` without a leading "FACT:" (any case), if it has one.
fn fact_tag(s: &str) -> Option<&str> {
    s.get(..5)
        .filter(|p| p.eq_ignore_ascii_case("fact:"))
        .map(|_| s[5..].trim())
}

/// The whole numbers in `s`: each as its digits ("9.5" keeps its point), a figure written as "25,000"
/// (or 25000) as the thousands it is ("25"), so "25 thousand", "25,000" and "25k" are one figure.
/// Nothing in square brackets counts (a moment's time), and no list number ("14. ").
fn numbers(s: &str) -> Vec<String> {
    let mut text = String::new();
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => text.push(c),
            _ => {}
        }
    }
    let t = text.trim_start();
    let t = bullet_body(t).unwrap_or(t);
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let t = match t[digits..]
        .strip_prefix(". ")
        .or_else(|| t[digits..].strip_prefix(") "))
    {
        Some(rest) if digits > 0 => rest,
        _ => t,
    };
    let chars: Vec<char> = t.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut n = String::new();
        let mut grouped = false;
        while i < chars.len() {
            let c = chars[i];
            let joins = (c == ',' || c == '.')
                && i + 1 < chars.len()
                && chars[i + 1].is_ascii_digit()
                && !n.is_empty();
            if c.is_ascii_digit() {
                n.push(c);
            } else if joins {
                if c == '.' {
                    n.push(c);
                } else {
                    grouped = true;
                }
            } else {
                break;
            }
            i += 1;
        }
        // 25,000 (or 25000) is 25 thousand; 2,400 stays 2400.
        let whole = !n.contains('.');
        if whole && n.len() > 3 && n.ends_with("000") && (grouped || n.len() >= 5) {
            n.truncate(n.len() - 3);
        }
        out.push(n);
    }
    out
}

/// The figures in `text`, one line at a time (see `numbers`): the evals' check for a figure the
/// meeting never said uses the same reading, so "25,000", "25k" and "25 thousand" agree everywhere.
pub fn figures(text: &str) -> Vec<String> {
    text.lines().flat_map(numbers).collect()
}

/// The most characters one fact keeps: far above any real fact (the longest in the dense meeting's
/// six confirm runs was 234), so only a runaway line meets it; a chunk reply's cap bounds a fact
/// anyway.
const FACT_CHARS: usize = 600;
/// The most facts a meeting keeps (the rest are in its notes).
const MAX_FACTS: usize = 500;

/// Takes the facts out of chunk notes: `FACT:` lines anywhere (bulleted or not), and bullets under a
/// "Facts:" line. The notes keep everything else; each fact comes back once, in order (a repeat from
/// another window is merged into the first, keeping the fuller wording).
fn take_facts(items: Vec<String>, ok: &dyn Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let mut facts: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    for item in items {
        let mut lines = Vec::new();
        let mut in_facts = false;
        for l in item.lines() {
            let t = l.trim();
            let bullet = bullet_body(t);
            if let Some(rest) = fact_tag(bullet.unwrap_or(t)) {
                add_fact(&mut facts, rest, ok);
                continue;
            }
            if bullet.is_none() && t.ends_with(':') && t.len() <= 40 {
                in_facts = t.to_lowercase().starts_with("fact");
                if in_facts {
                    continue;
                }
            } else if in_facts {
                if let Some(b) = bullet {
                    add_fact(&mut facts, b, ok);
                    continue;
                }
            }
            lines.push(l);
        }
        let text = lines.join("\n").trim().to_string();
        if !text.is_empty() {
            kept.push(text);
        }
    }
    (kept, facts)
}

/// How much of one fact's wording another must share to count as the same fact.
const SAME_FACT: f32 = 0.8;

/// `fact` whole; past `FACT_CHARS`, up to its last sentence end within them (without the mark, as
/// facts are listed), with who said it kept, or none when it has no sentence end there. Never cut
/// mid-sentence (confirm gate on 23de5ef3: a fact cut at 200 characters, "... so everything for",
/// went into the summary as a task).
fn short_fact(fact: &str) -> Option<String> {
    let chars: Vec<char> = fact.chars().collect();
    if chars.len() <= FACT_CHARS {
        return Some(fact.to_string());
    }
    // A mark with a space after it ends a sentence ("9.5" is a figure).
    let end = (1..FACT_CHARS)
        .rev()
        .find(|&i| ['.', '!', '?'].contains(&chars[i]) && chars.get(i + 1) == Some(&' '))?;
    let kept: String = chars[..end].iter().collect();
    let kept = kept.trim();
    if kept.is_empty() {
        return None;
    }
    // Who said it stays (VB L2): the cut takes the fact's end, where "(who)" is. A long bracket
    // there is an aside, not a speaker, and stays out with the rest.
    let who = fact[fact_body(fact).len()..].trim();
    Some(
        if who.is_empty() || who.chars().count() > WHO_CHARS || kept.ends_with(who) {
            kept.to_string()
        } else {
            format!("{kept} {who}")
        },
    )
}

/// The longest "(who)" a cut fact keeps (`short_fact`): a speaker or two, with the brackets.
const WHO_CHARS: usize = 40;

/// A fact is a whole statement: under this many words (not counting who said it) it is a fragment
/// the chunk model left ("Eleven (Mei)", "EU side (Alex)"), which says nothing a summary could use.
/// Three words with a figure ("Cap is 5,000") or a name ("Omar withdrew yesterday") are a fact (VB
/// TW-L2, the second dense check).
const MIN_FACT_WORDS: usize = 4;

/// Whether `fact` is a fragment (see `MIN_FACT_WORDS`).
fn is_fragment(fact: &str) -> bool {
    let body = fact_body(fact);
    let words = body.split_whitespace().count();
    let named = names(body).iter().any(|w| !NOT_NAMES.contains(&w.as_str()));
    words < MIN_FACT_WORDS - 1 || (words < MIN_FACT_WORDS && numbers(body).is_empty() && !named)
}

/// The words of a fact itself, without who said it in brackets at the end.
fn fact_body(fact: &str) -> &str {
    match fact.trim_end().strip_suffix(')') {
        Some(rest) => rest.rfind('(').map_or(fact, |i| &fact[..i]),
        None => fact,
    }
}

/// `line`'s last "(...)" tag, if it ends with one: the text before it (trimmed at the end) and the
/// tag's words.
fn last_tag(line: &str) -> Option<(&str, &str)> {
    let r = line.trim_end().strip_suffix(')')?;
    let i = r.rfind('(')?;
    Some((r[..i].trim_end(), &r[i + 1..]))
}

/// `line` as its text and its trailing "(...)" tags in order: "x (A) (b)" is ("x", ["A", "b"]).
fn trailing_tags(line: &str) -> (&str, Vec<&str>) {
    let mut rest = line.trim_end();
    let mut tags = Vec::new();
    while let Some((text, tag)) = last_tag(rest) {
        tags.push(tag);
        rest = text;
    }
    tags.reverse();
    (rest, tags)
}

/// A tag's words without the "<>" the model copies from the reread prompt's "(<who said it>)".
fn tag_name(tag: &str) -> &str {
    tag.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim()
}

/// Whether a tag's words name `owner`.
fn names_owner(tag: &str, owner: &str) -> bool {
    !owner.is_empty() && tag_name(tag).eq_ignore_ascii_case(owner)
}

/// `what` without its trailing tags that name `owner` (and a comma before them).
fn without_owner_tags<'a>(what: &'a str, owner: &str) -> &'a str {
    let mut rest = what;
    while let Some((text, tag)) = last_tag(rest) {
        if text.is_empty() || !names_owner(tag, owner) {
            break;
        }
        rest = text.trim_end_matches(',').trim_end();
    }
    rest
}

/// The names a speaker tag may give: each speaker's name, and its first word ("Priya" of
/// "Priya Shah").
fn speaker_names(named: &[Named]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in named {
        let first = n.name.split_whitespace().next().unwrap_or_default();
        for s in [n.name.trim(), first] {
            if !s.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(s)) {
                out.push(s.to_string());
            }
        }
    }
    out
}

/// Option 1 (orchestrator, dense x2 smoke on 57bffcd0): the speaker tags at the end of `line`
/// tidied. "(<Lena>)" is "(Lena)", ", (Jordan)" is " (Jordan)", and "(Priya) (Priya)" is
/// "(Priya)". Only a tag naming one of `speakers` changes: other words in brackets, and two
/// different speakers, stay as they are.
fn tidy_tags(line: &str, speakers: &[String]) -> String {
    let (text, tags) = trailing_tags(line);
    let who = |t: &str| {
        let n = tag_name(t);
        !n.is_empty() && speakers.iter().any(|s| s.eq_ignore_ascii_case(n))
    };
    if text.is_empty() || !tags.iter().any(|&t| who(t)) {
        return line.to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    for &t in &tags {
        let shown = if who(t) { tag_name(t) } else { t };
        if who(t) && out.last().is_some_and(|l| l.eq_ignore_ascii_case(shown)) {
            continue;
        }
        out.push(shown);
    }
    let text = if who(tags[0]) {
        text.trim_end_matches(',').trim_end()
    } else {
        text
    };
    let tags: Vec<String> = out.iter().map(|t| format!("({t})")).collect();
    format!("{text} {}", tags.join(" "))
}

/// Words a model puts where a date would go when there is none ("N/A", "TBD", "Date: N/A", "no date
/// given"), and "-" or "none" (VC vc-t7long2-L1).
fn no_date(w: &str) -> bool {
    let low = w.trim().trim_end_matches('.').to_lowercase();
    let low = ["date:", "due date:", "due:", "deadline:"]
        .iter()
        .find_map(|p| low.strip_prefix(p))
        .unwrap_or(low.as_str())
        .trim()
        .to_string();
    [
        "-",
        "none",
        "n/a",
        "na",
        "tbd",
        "not specified",
        "unspecified",
        "no date",
        "no date given",
        "no due date",
        "no deadline",
    ]
    .contains(&low.as_str())
}

/// `body` without its "no date" tags ("(Date: N/A)", "(N/A)"), the space before each one too.
fn without_no_date_tags(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        if !inner.trim().is_empty() && no_date(inner) {
            out.push_str(rest[..open].trim_end());
        } else {
            out.push_str(&rest[..=open + close]);
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// `body` without LaTeX marks a model copied (VC vc-t7long2-L1): a backslash before a mark ("\\%"),
/// and math marks around a percentage ("$6\\%$" is "6%").
fn without_latex(body: &str) -> String {
    let mut s = body.to_string();
    for (m, c) in [
        ("\\%", "%"),
        ("\\$", "$"),
        ("\\&", "&"),
        ("\\_", "_"),
        ("\\#", "#"),
    ] {
        s = s.replace(m, c);
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(at) = rest.find('$') {
        let tail = &rest[at + 1..];
        let len = tail
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',' || c == '%'))
            .unwrap_or(tail.len());
        if len > 1 && tail[..len].ends_with('%') && tail[len..].starts_with('$') {
            out.push_str(&rest[..at]);
            out.push_str(&tail[..len]);
            rest = &tail[len + 1..];
        } else {
            out.push_str(&rest[..=at]);
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// Sections that keep their own copy of a topic's bullet.
const OWN_COPY_SECTIONS: &[&str] = &["decisions", "important moments", "tasks", "action items"];

/// `md` with each bullet's speaker tags tidied (`tidy_tags`), its "no date" tags and LaTeX marks taken
/// off. A bullet the tidying made the same as one before it in its section is that bullet again, and
/// goes; so does a topic bullet said word for word in an earlier topic section (VC L1: Decisions,
/// Important moments and the task list keep their own copies).
fn tidy_md(md: &str, speakers: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut section: Vec<String> = Vec::new();
    let mut earlier: Vec<String> = Vec::new();
    let mut topic = true;
    for raw in md.lines() {
        // Decision 134 (d): a request-only note copied into the summary goes, and a bullet that was
        // only that note.
        let owned;
        let l = if raw.contains(MORE_TASKS) || raw.contains(MORE_FACTS) {
            owned = without_more_notes(raw);
            if owned.trim_start_matches(['-', ' ']).is_empty() {
                continue;
            }
            owned.as_str()
        } else {
            raw
        };
        if let Some(h) = heading_text(l) {
            if topic {
                earlier.append(&mut section);
            }
            section.clear();
            topic = !OWN_COPY_SECTIONS.contains(&h.to_lowercase().as_str());
            out.push(l.to_string());
            continue;
        }
        let Some(body) = l.strip_prefix("- ") else {
            out.push(l.to_string());
            continue;
        };
        let body = without_latex(&without_no_date_tags(body));
        let t = format!("- {}", tidy_tags(&body, speakers));
        if (t != l && section.contains(&t)) || (topic && earlier.contains(&t)) {
            continue;
        }
        section.push(t.clone());
        out.push(t);
    }
    out.join("\n")
}

/// Whether `big` says all of `small`: every figure of it, and at least `SAME_FACT` of its words.
/// A terser fact with more figures is never covered by a wordier one with fewer (VB TW-M1).
fn covers(big: &str, small: &str) -> bool {
    let (fb, fs) = (numbers(big), numbers(small));
    if !fs.iter().all(|f| fb.contains(f)) {
        return false;
    }
    let (kb, ks) = (keywords(big), keywords(small));
    // Every name, month or place of the smaller is in the bigger (VB TW2-M1): "Mei will present"
    // is not "Priya will present", and "... in November" is more than "...".
    if !names(small).iter().all(|w| kb.contains(w)) {
        return false;
    }
    if ks.is_empty() {
        return !fs.is_empty();
    }
    share(&ks, &kb) >= SAME_FACT
}

/// The capitalised words of `text` (names, months, places; not a small word at a sentence's start),
/// as `keywords` reads them.
fn names(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().next().is_some_and(char::is_uppercase))
        .flat_map(keywords)
        .collect()
}

/// Adds `fact` to `list` if the meeting said it (`ok`, the grounding test, runs first so a made-up
/// fuller fact can't take a grounded one's place, VB TW-L3), unless one there already covers it; a
/// fact that covers one there takes its place.
fn add_fact(list: &mut Vec<String>, fact: &str, ok: &dyn Fn(&str) -> bool) {
    let fact = fact.trim().trim_end_matches('.').trim();
    if fact.is_empty() || fact.eq_ignore_ascii_case("none") || fact == "-" || is_fragment(fact) {
        return;
    }
    let Some(fact) = short_fact(fact) else {
        return;
    };
    if is_fragment(&fact) || !ok(&fact) {
        return;
    }
    if let Some(i) = list.iter().position(|o| covers(o, &fact)) {
        // Said again, or in fewer words: the listed one stays, unless the new one says all of it and
        // more (VB TW2-M1).
        if covers(&fact, &list[i]) && keywords(&fact).len() > keywords(&list[i]).len() {
            list[i] = fact;
        }
        return;
    }
    match list.iter().position(|o| covers(&fact, o)) {
        Some(i) => list[i] = fact,
        None if list.len() < MAX_FACTS => list.push(fact),
        None => {}
    }
}

/// `named` (in time order) cut into windows shifted by half a window (`CHUNK_MS`): the second
/// reading's parts, each across the edge between two of the notes' windows.
fn shifted_windows(named: &[Named]) -> Vec<&[Named]> {
    let at = |n: &Named| (n.seg.start_ms + CHUNK_MS / 2) / CHUNK_MS;
    named.chunk_by(|a, b| at(a) == at(b)).collect()
}

/// The words and figures of some texts (`says_more`).
struct Known {
    words: std::collections::HashSet<String>,
    figures: std::collections::HashSet<String>,
}

impl Known {
    fn of<'a>(texts: impl Iterator<Item = &'a str>) -> Known {
        let mut k = Known {
            words: std::collections::HashSet::new(),
            figures: std::collections::HashSet::new(),
        };
        for t in texts {
            k.words.extend(keywords(t));
            k.figures.extend(with_spoken(figures(t), t));
        }
        k
    }
}

/// How many words a line of the second reading must add, when it adds no figure and no name.
const NEW_WORDS: usize = 2;

/// Whether `text`, a fact or task of the second reading, says something the `first` notes (for a
/// fact, one line of them) don't: a figure or a name they lack, or `NEW_WORDS` other words they
/// lack, each one the `meeting` said (a word it never said is only the model's rewording). A listed fact or task said again in other
/// words says nothing more, so it is not listed twice (decision 110: no repeats padding the summary).
fn says_more(text: &str, first: &Known, meeting: &Known) -> bool {
    let fresh = |w: &String| !first.words.contains(w) && meeting.words.contains(w);
    let figure = numbers(text)
        .iter()
        .any(|f| !first.figures.contains(f) && meeting.figures.contains(f));
    // The first word starts the sentence: no name for its capital letter.
    let rest = text.split_once(' ').map_or("", |(_, r)| r);
    let name = names(rest)
        .iter()
        .any(|w| !NOT_NAMES.contains(&w.as_str()) && fresh(w));
    let mut words: Vec<String> = keywords(text)
        .into_iter()
        .filter(|w| !FILLER.contains(&w.as_str()) && fresh(w))
        .collect();
    words.sort();
    words.dedup();
    figure || name || words.len() >= NEW_WORDS
}

/// The fact list for the final request.
fn facts_block(facts: &[String]) -> String {
    if facts.is_empty() {
        return "(none)".to_string();
    }
    facts
        .iter()
        .map(|f| format!("- {f}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A fact's own words: without its speaker in brackets at the end, its figures and the units that go
/// with a figure ("thousand", "percent"), as keywords.
fn fact_words(fact: &str) -> Vec<String> {
    let body = match fact.trim_end().strip_suffix(')') {
        Some(rest) => rest.rfind('(').map_or(fact, |i| &fact[..i]),
        None => fact,
    };
    keywords(body)
        .into_iter()
        .filter(|w| {
            !w.chars().any(|c| c.is_ascii_digit())
                && !["thousand", "million", "percent", "dollar", "k", "m"].contains(&w.as_str())
        })
        .collect()
}

/// The share of `words` that `said` has.
fn share(words: &[String], said: &[String]) -> f32 {
    if words.is_empty() {
        return 1.0;
    }
    words.iter().filter(|w| said.contains(*w)).count() as f32 / words.len() as f32
}

/// Words that can start a fact with a capital and are no name: pronouns and spoken numbers.
const NOT_NAMES: &[&str] = &[
    "i",
    "we",
    "you",
    "he",
    "she",
    "it",
    "they",
    "them",
    "us",
    "me",
    "him",
    "her",
    "his",
    "its",
    "our",
    "my",
    "their",
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
];

/// How much of a fact's own words a summary bullet must have, besides its figures and names, for the
/// fact to count as in it said in other words (CoS ruling A: thorough coverage; a bullet that lacks
/// the fact's key nouns, "reserved instance", is not it; 85% after the dense 6-run, where a bullet with
/// 7 of a fact's 9 words, and not "systems", counted as the fact).
const FACT_WORDS: f32 = 0.85;

/// Whether one bullet of summary `md` has `fact`: every figure of it, every name (capitalised word)
/// of it, and 85% of its other words. The figure in one bullet and the name in another don't count
/// (VB TF-M1).
fn has_fact(md: &str, fact: &str) -> bool {
    let figures = numbers(fact);
    // A pronoun or a spoken number is neither a name nor a word to find (VB TW3-L2).
    let words: Vec<String> = fact_words(fact)
        .into_iter()
        .filter(|w| !NOT_NAMES.contains(&w.as_str()))
        .collect();
    let named: Vec<String> = names(fact_body(fact))
        .into_iter()
        .filter(|w| !NOT_NAMES.contains(&w.as_str()))
        .collect();
    // Two names or two figures could have changed places ("Sam pays Alex", "Alex pays Sam"): the
    // line must then have them in the fact's order. One name and one figure have no one to change
    // with.
    let two = |of: &[String]| of.iter().any(|w| *w != of[0]);
    let order: Vec<String> = if two(&named) || two(&figures) {
        in_order(fact_body(fact))
            .filter(|w| named.contains(w) || figures.contains(w))
            .collect()
    } else {
        Vec::new()
    };
    md.lines().filter(|l| !l.starts_with('#')).any(|l| {
        let have = numbers(l);
        let said = keywords(l);
        let mut left = in_order(l);
        figures.iter().all(|n| have.contains(n))
            && named.iter().all(|w| said.contains(w))
            && share(&words, &said) >= FACT_WORDS
            && order.iter().all(|w| left.any(|x| x == *w))
    })
}

/// `text` word by word: a figure as `numbers` reads it, else the word as `keywords` does.
fn in_order(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().flat_map(|w| {
        let figures = numbers(w);
        if figures.is_empty() {
            keywords(w)
        } else {
            figures
        }
    })
}

/// What the meeting said, as the facts are grounded on it: every run of up to `GROUND_LINES`
/// neighbouring transcript lines, and the notes, each with its figures and words, worked out once.
struct Said {
    windows: Vec<(Vec<String>, Vec<String>)>,
}

/// How many neighbouring transcript lines one fact may draw on.
const GROUND_LINES: usize = 3;

impl Said {
    fn new(named: &[Named], notes: &str) -> Said {
        let texts: Vec<&str> = named.iter().map(|n| n.seg.text.as_str()).collect();
        let mut windows: Vec<(Vec<String>, Vec<String>)> = (0..texts.len())
            .map(|i| {
                let text = texts[i..(i + GROUND_LINES).min(texts.len())].join("\n");
                (with_spoken(figures(&text), &text), keywords(&text))
            })
            .collect();
        if !notes.trim().is_empty() {
            windows.push((with_spoken(figures(notes), notes), keywords(notes)));
        }
        Said { windows }
    }

    /// Whether the meeting said `text` (a summary sentence): within a few neighbouring lines, every
    /// figure and every name of it is there, and half its other words.
    fn grounds_sentence(&self, text: &str) -> bool {
        let figs = numbers(text);
        let named: Vec<String> = names(text)
            .into_iter()
            .filter(|w| !NOT_NAMES.contains(&w.as_str()))
            .collect();
        let words: Vec<String> = fact_words(text)
            .into_iter()
            .filter(|w| !NOT_NAMES.contains(&w.as_str()))
            .collect();
        self.windows.iter().any(|(have, said)| {
            figs.iter().all(|f| have.contains(f))
                && named.iter().all(|w| said.contains(w))
                && share(&words, said) >= 0.5
        })
    }

    /// Whether the meeting said `fact`: within a few neighbouring lines, every figure of it is a
    /// figure there and about half its words are words there. A fact the chunk model made up, or
    /// put together from places far apart, is not (VB TF-M2, TT-L2).
    fn grounds(&self, fact: &str) -> bool {
        let (figs, words) = (numbers(fact), fact_words(fact));
        self.windows
            .iter()
            .any(|(have, said)| figs.iter().all(|f| have.contains(f)) && share(&words, said) >= 0.5)
    }
}

/// Adds each fact in `facts` that `md` lacks, as a bullet at the end of "## Other points" (made
/// before the closing sections if the summary has none): a fact is never dropped. Returns the new
/// summary and how many were added.
fn add_missing_facts(md: &str, facts: &[String]) -> (String, usize) {
    let missing: Vec<&String> = facts.iter().filter(|f| !has_fact(md, f)).collect();
    if missing.is_empty() {
        return (md.to_string(), 0);
    }
    let bullets: Vec<String> = missing.iter().map(|f| format!("- {f}")).collect();
    (put_under_other_points(md, bullets), missing.len())
}

/// `bullets` at the end of "## Other points" of `md` (made before the closing sections if the
/// summary has none).
fn put_under_other_points(md: &str, bullets: Vec<String>) -> String {
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    let other = lines.iter().position(|l| {
        l.starts_with("## ") && heading_text(l).is_some_and(|t| norm(t).starts_with("other points"))
    });
    match other {
        Some(i) => {
            let end = lines[i + 1..]
                .iter()
                .position(|l| l.starts_with("## "))
                .map_or(lines.len(), |p| i + 1 + p);
            // After the section's last line, before any blank lines that end it.
            let mut at = end;
            while at > i + 1 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.splice(at..at, bullets);
        }
        None => {
            let at = lines
                .iter()
                .position(|l| is_closing_section(l))
                .unwrap_or(lines.len());
            let mut section = vec!["## Other points".to_string()];
            section.extend(bullets);
            section.push(String::new());
            lines.splice(at..at, section);
        }
    }
    lines.join("\n")
}

/// The longest sentence of the meeting that is added for a figure, in characters.
const FIGURE_SENTENCE_CHARS: usize = 300;

/// The sentences of `text`, each with its closing mark: cut after "." "?" or "!" followed by a space.
fn sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        let ends =
            matches!(c, '.' | '?' | '!') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if ends {
            out.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    out.push(cur.trim().to_string());
    out.retain(|s| !s.is_empty());
    out
}

/// The figures a sentence of the meeting says that a summary should keep: a number in digits, but not a
/// bare count under ten ("5 chairs"); a number in words only with a unit after it ("eighteen percent",
/// "thirty two thousand"), so "two people" is none.
fn said_figures(sentence: &str) -> Vec<String> {
    let toks: Vec<&str> = sentence.split_whitespace().collect();
    let clean = |t: &str| {
        t.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let is_unit = |t: &str| AFTER_FIGURE.contains(&clean(t).as_str());
    let is_word = |t: &str| {
        let c = clean(t);
        !c.is_empty()
            && c.split('-')
                .all(|p| NUMBER_WORDS.iter().any(|(n, _)| *n == p))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t.chars().any(|c| c.is_ascii_digit()) {
            let lower = t.to_lowercase();
            let marked = lower.contains('%')
                || lower.contains('$')
                || lower
                    .trim_end_matches(|c: char| !c.is_alphanumeric())
                    .ends_with('k')
                || toks.get(i + 1).is_some_and(|n| is_unit(n));
            for n in numbers(t) {
                if marked || !n.parse::<f64>().is_ok_and(|v| v < 10.0) {
                    out.push(n);
                }
            }
            i += 1;
        } else if is_word(t) {
            let mut j = i;
            while j < toks.len() && is_word(toks[j]) {
                j += 1;
            }
            if toks.get(j).is_some_and(|n| is_unit(n)) {
                let phrase = toks[i..j].join(" ");
                if let Some(v) = spoken_numbers(&phrase).last() {
                    out.push(v.to_string());
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// The unit of time `word` names, one name per unit ("sec" and "seconds" are "second").
fn time_unit(word: &str) -> Option<&'static str> {
    Some(match word {
        "second" | "seconds" | "sec" | "secs" => "second",
        "minute" | "minutes" | "min" | "mins" => "minute",
        "hour" | "hours" | "hr" | "hrs" => "hour",
        "day" | "days" => "day",
        "week" | "weeks" => "week",
        "month" | "months" => "month",
        "year" | "years" => "year",
        _ => return None,
    })
}

/// The figures of `text` said with a unit of time, each with its unit: "90 seconds", "a 90-second
/// clip" and "ninety seconds" are all ("90", "second").
fn timed_figures(text: &str) -> Vec<(String, &'static str)> {
    let toks: Vec<String> = text
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let is_word = |t: &str| {
        !t.is_empty()
            && t.split('-')
                .all(|p| NUMBER_WORDS.iter().any(|(n, _)| *n == p))
    };
    let number = |t: &str| -> Option<String> {
        if t.chars().any(|c| c.is_ascii_digit()) {
            numbers(t).pop()
        } else if is_word(t) {
            spoken_numbers(t).last().map(u32::to_string)
        } else {
            None
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i].as_str();
        // "90-second", "ninety-minute": the number and the unit in one word.
        if let Some((head, tail)) = t.rsplit_once('-') {
            if let (Some(u), Some(n)) = (time_unit(tail), number(head)) {
                out.push((n, u));
                i += 1;
                continue;
            }
        }
        if t.chars().any(|c| c.is_ascii_digit()) {
            if let (Some(n), Some(u)) =
                (numbers(t).pop(), toks.get(i + 1).and_then(|w| time_unit(w)))
            {
                out.push((n, u));
            }
            i += 1;
        } else if is_word(t) {
            let mut j = i;
            while j < toks.len() && is_word(&toks[j]) {
                j += 1;
            }
            if let Some(u) = toks.get(j).and_then(|w| time_unit(w)) {
                if let Some(v) = spoken_numbers(&toks[i..j].join(" ")).last() {
                    out.push((v.to_string(), u));
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// Every figure the meeting said (see `said_figures`) that occurs nowhere in the finished summary `md`
/// is added: the transcript sentence that holds it, as the meeting said it, with its speaker, as a
/// bullet under "## Other points" (the CoS ruling after the final gate: the chunk model drops a
/// figure's clause now and then, and "every number appears"). Each missing figure once, in the order
/// of the meeting. Returns the new summary and how many sentences were added.
fn add_missing_figures(md: &str, named: &[Named]) -> (String, usize, usize) {
    // The figures the summary's own text says (VB TH-L3): not the task list's (a figure only a task
    // has is in no sentence), and a number in words only with a unit after it, as `said_figures`
    // reads the meeting ("one of the vendors" says no 1).
    let mut have: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut in_tasks = false;
    for l in md.lines() {
        if heading_text(l).is_some() {
            in_tasks = is_tasks_heading(l);
        }
        if !in_tasks {
            have.extend(numbers(l));
            have.extend(said_figures(l));
            // And one before a unit of time ("about ninety seconds" has the meeting's "90 seconds").
            have.extend(timed_figures(l).into_iter().map(|(n, _)| n));
        }
    }
    // The figures the summary says with a unit of time: "90 seconds" is not there when the summary has
    // only "a 90 minute pairing session" (re-smoke on 6a9e382a).
    let mut timed: std::collections::BTreeSet<(String, &str)> =
        md.lines().flat_map(timed_figures).collect();
    // The summary's lines, each with its figures and words, for the subject test below.
    let lines: Vec<(Vec<String>, Vec<String>)> = md
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| (numbers(l), keywords(l)))
        .collect();
    // The figures already given with their sentence before them.
    let mut shown: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    // Each added sentence, and whether the one before it rides along.
    let mut bullets: Vec<(String, bool)> = Vec::new();
    for n in named {
        let all = sentences(&n.seg.text);
        let mut last_added: Option<usize> = None;
        for (k, sentence) in all.iter().enumerate() {
            let figs = said_figures(sentence);
            let sentence_timed = timed_figures(sentence);
            let untimed: Vec<String> = sentence_timed
                .iter()
                .filter(|(n, u)| figs.contains(n) && !timed.contains(&(n.clone(), *u)))
                .map(|(n, _)| n.clone())
                .collect();
            let missing = !figs.iter().all(|f| have.contains(f)) || !untimed.is_empty();
            // A figure the summary has, but in no line with a word of the sentence before it, has lost
            // its subject ("save 18 percent" with no "reserved instance"): that sentence pair is added
            // too (orchestrator extension; switch `FIGURE_SUBJECT`).
            let subjectless = FIGURE_SUBJECT && !missing && k > 0 && last_added != Some(k - 1) && {
                let before = keywords(&all[k - 1]);
                before.len() >= FIGURE_SUBJECT_WORDS
                    && figs.iter().any(|f| {
                        !shown.contains(f)
                            && !lines
                                .iter()
                                .any(|(n, w)| n.contains(f) && before.iter().any(|b| w.contains(b)))
                    })
            };
            if !missing && !subjectless {
                continue;
            }
            shown.extend(figs.iter().cloned());
            let mut wanted: Vec<String> = figs
                .iter()
                .filter(|f| !have.contains(*f))
                .cloned()
                .collect();
            wanted.extend(untimed);
            have.extend(figs);
            timed.extend(sentence_timed);
            // With the sentence before it from the same line (CoS: the figure's subject is often
            // there), unless that one was added itself or the two are too long together.
            let before = k
                .checked_sub(1)
                .filter(|p| last_added != Some(*p))
                .map(|p| all[p].as_str())
                .filter(|b| b.chars().count() + sentence.chars().count() < FIGURE_PAIR_CHARS);
            let text = match before {
                Some(b) => format!("{b} {sentence}"),
                None => short_sentence(sentence, &wanted),
            };
            last_added = Some(k);
            let bullet = format!("- {} said: {text}", n.name);
            // Decision 224: no repeats (a figure added is in `have`, so this is a backstop only).
            if !bullets.iter().any(|(b, _)| *b == bullet) {
                bullets.push((bullet, before.is_some()));
            }
        }
    }
    if bullets.is_empty() {
        return (md.to_string(), 0, 0);
    }
    // Decision 224 (VB TH-L1): no cap; every one is added, in the meeting's order, in one list.
    let pairs = bullets.iter().filter(|(_, pair)| *pair).count();
    let bullets: Vec<String> = bullets.into_iter().map(|(b, _)| b).collect();
    let added = bullets.len();
    (put_under_other_points(md, bullets), added, pairs)
}

/// Decision 224 (VB TH-L1): the most meeting sentences the figure backstop may add to one summary in
/// a gate or eval run before the run fails (more is a model summary that lost too many figures).
/// Never a cap on the summary: every sentence with a figure it lacks is added. Above every count the
/// runs have logged (11 at most).
pub const MAX_FIGURE_ADDS: usize = 16;

/// Decision 224: why a gate or eval run fails for the figure backstop's count, or `None`. More than
/// `MAX_FIGURE_ADDS` sentences added fails it; the summary keeps them all.
pub fn too_many_figure_adds(s: &Summary) -> Option<String> {
    (s.figures_added > MAX_FIGURE_ADDS).then(|| {
        format!(
            "{} figure sentences added by the backstop, more than {MAX_FIGURE_ADDS} (decision 224: the model's summary lost too many figures)",
            s.figures_added
        )
    })
}

/// Whether a figure the summary has, in no line with a word of the sentence before it, is added with
/// that sentence (the reserved-instance "18 percent" of the dense meeting). Measured offline on the
/// final gate's summaries: 7 to 9 pairs a dense run, none in the sparse meetings.
const FIGURE_SUBJECT: bool = true;

/// The fewest content words the sentence before must have to be a subject ("Noted." is none).
const FIGURE_SUBJECT_WORDS: usize = 3;

/// The bullets under the "Discussion:" lines of chunk notes (the notes keep no tasks or facts by now).
fn discussion_lines(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let mut in_discussion = false;
        for l in item.lines() {
            let t = l.trim();
            match bullet_body(t) {
                Some(b) if in_discussion => out.push(b.trim().to_string()),
                Some(_) => {}
                None if t.ends_with(':') && t.len() <= 40 => {
                    in_discussion = t.to_lowercase().starts_with("discussion");
                }
                None => {}
            }
        }
    }
    out
}

/// The fewest content words (see `content_words`) the sentence before must have to be a task's context.
const CONTEXT_WORDS: usize = 4;

/// Words of a greeting, a thanks or a closing, and of a short answer: they say nothing about a subject.
const FILLER: &[&str] = &[
    "thanks",
    "thank",
    "all",
    "everyone",
    "everybody",
    "folks",
    "team",
    "bye",
    "goodbye",
    "hello",
    "hi",
    "morning",
    "afternoon",
    "evening",
    "good",
    "great",
    "fine",
    "okay",
    "ok",
    "noted",
    "cheers",
    "see",
    "later",
    "talk",
    "soon",
    "welcome",
    "much",
    "very",
    "have",
    "nice",
    "enjoy",
    "appreciate",
    "so",
    "well",
    "now",
    "right",
    "sure",
    "yes",
    "yeah",
    "no",
    "is",
    "are",
    "was",
    "day",
    "rest",
    "everything",
    "else",
    "then",
    "here",
    "there",
    "again",
    "just",
    "really",
    "you",
    "your",
    "yours",
    "can",
    "could",
    "please",
];

/// The words of `sentence` that say something: its keywords, but not the words of a greeting or a short
/// answer, and not the names in it (but the first word, which a capital letter starts).
fn content_words(sentence: &str) -> Vec<String> {
    let rest = sentence.split_once(' ').map_or("", |(_, r)| r);
    let named = names(rest);
    keywords(sentence)
        .into_iter()
        .filter(|w| !FILLER.contains(&w.as_str()) && !named.contains(w))
        .collect()
}

/// Whether a task's object is only a pronoun: "write that up", "send it", "write up that".
fn pronoun_object(what: &str) -> bool {
    const PRONOUNS: &[&str] = &["that", "it", "this"];
    const PARTICLES: &[&str] = &["up", "out", "on", "off", "over", "through", "down"];
    let toks: Vec<String> = what
        .split_whitespace()
        .take(3)
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    // "confirm that the totals are final": "that" starts a clause there.
    const CLAUSE_VERBS: &[&str] = &[
        "confirm", "check", "ensure", "verify", "say", "note", "mention", "remember", "explain",
        "tell", "agree", "decide", "announce", "report", "show", "see", "know", "find",
    ];
    match toks.as_slice() {
        [verb, p, ..] if PRONOUNS.contains(&p.as_str()) => {
            !(p == "that" && CLAUSE_VERBS.contains(&verb.as_str()))
        }
        [_, part, p, ..] => PARTICLES.contains(&part.as_str()) && PRONOUNS.contains(&p.as_str()),
        _ => false,
    }
}

/// The context of a task whose object is only a pronoun (CoS ruling, no glue): the sentence before the
/// transcript sentence that says the task (80% of its words), from the same speaker line, as the
/// meeting said it, when it has `CONTEXT_WORDS` content words or more. The line is kept as it is; the owner and
/// the subject sit in one task line.
fn task_context(t: &Task, named: &[Named]) -> Option<String> {
    if !pronoun_object(&t.what) {
        return asked_context(t, named);
    }
    let want = keywords(&t.what);
    if want.is_empty() {
        return None;
    }
    let mut best: Option<(f32, String)> = None;
    for n in named {
        let all = sentences(&n.seg.text);
        for k in 1..all.len() {
            let have = share(&want, &keywords(&all[k]));
            let better = best.as_ref().is_none_or(|b| have > b.0);
            if have >= 0.8 && better && content_words(&all[k - 1]).len() >= CONTEXT_WORDS {
                best = Some((have, all[k - 1].clone()));
            }
        }
    }
    best.map(|b| b.1)
}

/// Words of a person in an ask ("send it to me"): not the thing asked for.
const PERSON_WORDS: &[&str] = &[
    "i", "me", "my", "you", "your", "we", "us", "our", "him", "her",
];

/// Decision 151: the context a task line of a summary's task list ("Who: what (when)", its old
/// "(context: ...)" taken off) gets from the meeting `named` now, as the app adds it after the last model
/// call. For the evals' replay of saved summaries only.
pub fn context_of_task_line(line: &str, named: &[Named]) -> Option<String> {
    context_of_task_line_as(line, named, true)
}

/// `context_of_task_line`, with a closing bracket read as the task's date (`bracket_is_date`) or as
/// part of its words: a shown line looks the same either way ("... (Ravi)"), so the replay reads it
/// both ways and prints any line where the two differ (VC, decision 151).
pub fn context_of_task_line_as(
    line: &str,
    named: &[Named],
    bracket_is_date: bool,
) -> Option<String> {
    task_context(&task_of_line(line, bracket_is_date)?, named)
}

/// The task a line of a summary's task list shows ("Who: what (when)"), its "(context: ...)" taken off;
/// a closing bracket is its date when `bracket_is_date`, else part of its words.
fn task_of_line(line: &str, bracket_is_date: bool) -> Option<Task> {
    let line = line.split(" (context: ").next().unwrap_or(line);
    // Decision 231: the unsure mark is no date and no words.
    let (line, unsure) = without_unsure_mark(line);
    let (who, rest) = line.split_once(": ").unwrap_or(("", line));
    let dated = rest
        .strip_suffix(')')
        .and_then(|r| r.rsplit_once(" ("))
        .filter(|_| bracket_is_date);
    let (what, when) = match dated {
        Some((what, when)) => (what, Some(when.to_string())),
        None => (rest, None),
    };
    Task::new(who, what, when).map(|t| Task { unsure, ..t })
}

/// Decision 152: the people check on a saved summary, as the app runs it after the last model call:
/// its role lines, then its task owners (the task lines as `Summary::tasks` shows them), merged and
/// given their context again. Returns the summary, its task lines and what the check did. For the
/// evals' replay of saved summaries only.
pub fn check_people(
    md: &str,
    tasks: &[String],
    named: &[Named],
) -> (String, Vec<String>, Vec<String>) {
    check_people_as(md, tasks, named, true)
}

/// `check_people`, with each task line's closing bracket read as its date (`bracket_is_date`) or as
/// part of its words (see `context_of_task_line_as`).
pub fn check_people_as(
    md: &str,
    tasks: &[String],
    named: &[Named],
    bracket_is_date: bool,
) -> (String, Vec<String>, Vec<String>) {
    let (md, mut people) = fix_role_lines(md, named);
    let (md, sent) = fix_sent_lines(&md, named);
    people.extend(sent);
    let (md, credits) = fix_credits(&md, named);
    people.extend(credits);
    let list: Vec<Task> = tasks
        .iter()
        .filter_map(|l| task_of_line(l, bracket_is_date))
        .collect();
    let mut list = merge_alike(fix_owners(list, &[], named, &mut people));
    mark_unshown(&mut list, named, &mut people);
    let lines: Vec<String> = list
        .iter()
        .map(|t| match task_context(t, named) {
            Some(c) => format!("{} (context: {c})", t.show()),
            None => t.show(),
        })
        .collect();
    let (md, figures) = fix_dollars(&md, named);
    people.extend(figures);
    let (lines, figures) = fix_dollar_lines(&lines, named);
    people.extend(figures);
    let md = set_tasks(&md, &lines);
    (md, lines, people)
}

/// Adds `entry` to `people` once.
fn note(people: &mut Vec<String>, entry: String) {
    if !people.contains(&entry) {
        people.push(entry);
    }
}

/// Who a transcript sentence says should do a task (decision 152).
enum Asked {
    /// Nothing says the owner is wrong.
    Keep,
    /// The owner asked this person by name; with the sentence.
    Person(String, String),
    /// The owner asked someone, but who is open (no name, two names, or the owner too); with the
    /// sentence.
    Unsure(String),
}

/// Words of a person or a thing in a role line ("they will tell them"): not what the role is.
const OTHER_PRONOUNS: &[&str] = &[
    "he", "she", "they", "them", "his", "her", "hers", "their", "it", "its", "him",
];

/// The capitalised words of `lead` that name someone other than `owner`: a speaker of the meeting, or
/// the person a line opens by calling ("Theo, could you ..."). Each once, as said.
/// Words that open a reply ("Okay, I will ...") and so end in a comma first in a sentence, though no
/// one is called by them.
const OPENERS: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "no",
    "nope",
    "okay",
    "ok",
    "alright",
    "sure",
    "fine",
    "right",
    "well",
    "so",
    "agreed",
    "thanks",
    "good",
    "great",
    "perfect",
    "noted",
    "understood",
    "true",
    "exactly",
    "absolutely",
    "definitely",
    "sorry",
    "also",
    "and",
    "but",
    "then",
    "now",
    "actually",
    "honestly",
    "look",
    "listen",
    "oh",
    "ah",
];

fn other_people(lead: &[&str], speakers: &[String], owner: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, w) in lead.iter().enumerate() {
        if !w.chars().next().is_some_and(char::is_uppercase) {
            continue;
        }
        let called = i == 0
            && w.ends_with(',')
            && !OPENERS.contains(&w.trim_end_matches(',').to_lowercase().as_str());
        for k in keywords(w) {
            let person = speakers.contains(&k) || called;
            if person
                && !NOT_NAMES.contains(&k.as_str())
                && !owner.contains(&k)
                && !out.iter().any(|o| keywords(o).contains(&k))
            {
                out.push(w.trim_matches(|c: char| !c.is_alphanumeric()).to_string());
            }
        }
    }
    out
}

/// d243: a sentence that starts with a speaker's name and asks "can we" or "could we" ("Priya, can we
/// look at it again"): a request to that person, not a plan of the speaker's own ("I" in it, or
/// "let's", is one). Only a name that speaks in the meeting counts: "Anyway, can we" or "Team, can
/// we" asks nobody by name.
fn is_request_to_named(toks: &[&str], words: &[String], names: &[String]) -> bool {
    toks.first()
        .is_some_and(|w| w.ends_with(',') && w.chars().next().is_some_and(char::is_uppercase))
        && words.first().is_some_and(|w| names.contains(w))
        && words
            .windows(2)
            .any(|p| (p[0] == "can" || p[0] == "could") && p[1] == "we")
        && !words
            .iter()
            .any(|w| w == "i" || w.starts_with("i'") || w == "let's")
}

/// Decision 152: who should do task `t`, by the sentences of its owner that say it (its verb, and 70%
/// of its telling words, 2 or more besides the verb). The owner asking one person by name before the
/// verb ("Ravi, can you update ...") makes it that person's. "I" or "we" with no "you" keeps it. An ask
/// with no name, two names, or the owner in it too, or sentences that disagree, leave it open.
fn asked_owner(t: &Task, named: &[Named]) -> Asked {
    let clean = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let Some(verb) = t.what.split_whitespace().next().map(clean) else {
        return Asked::Keep;
    };
    let owner = keywords(&t.who);
    if verb.is_empty() || owner.is_empty() {
        return Asked::Keep;
    }
    let verb_words = keywords(&verb);
    let want: Vec<String> = keywords(&t.what)
        .into_iter()
        .filter(|w| {
            !PERSON_WORDS.contains(&w.as_str())
                && !ASK_GLUE.contains(&w.as_str())
                && !FILLER.contains(&w.as_str())
        })
        .collect();
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    // Every word of a speaker's name, stop words too: "Will, can you" calls Will.
    let names: Vec<String> = named
        .iter()
        .flat_map(|n| n.name.split_whitespace())
        .map(clean)
        .collect();
    let mut found: Vec<Asked> = Vec::new();
    for n in named {
        if !keywords(&n.name).iter().any(|w| owner.contains(w)) {
            continue;
        }
        let sents = sentences(&n.seg.text);
        for (i, ask) in sents.iter().enumerate() {
            let toks: Vec<&str> = ask.split_whitespace().collect();
            let own: Vec<String> = toks.iter().map(|w| clean(w)).collect();
            // d243: "Priya, can we look at it again in November" asks Priya, and "it" is the
            // sentence before: the task's verb need not be said in the ask, and the thing is.
            let back = i > 0
                && is_request_to_named(&toks, &own, &names)
                && own
                    .iter()
                    .any(|w| ["it", "that", "this"].contains(&w.as_str()));
            let (at, text) = match toks.iter().position(|w| clean(w) == verb) {
                Some(at) => (at, ask.clone()),
                None if back => {
                    let at = own
                        .iter()
                        .position(|w| w == "we")
                        .map_or(toks.len(), |p| p + 1);
                    (at, format!("{} {ask}", sents[i - 1]))
                }
                None => continue,
            };
            let said = keywords(&text);
            let wanted: Vec<String> = want
                .iter()
                .filter(|w| !back || !verb_words.contains(w))
                .cloned()
                .collect();
            let telling = wanted
                .iter()
                .filter(|w| said.contains(w) && !verb_words.contains(w))
                .count();
            if share(&wanted, &said) < 0.7 || telling < 2 {
                continue;
            }
            let lead = &toks[..at];
            let words: Vec<String> = lead.iter().map(|w| clean(w)).collect();
            let request = is_request_to_named(&toks, &own, &names);
            let first_person = !request
                && words.iter().any(|w| {
                    ["i", "we"].contains(&w.as_str()) || w.starts_with("i'") || w.starts_with("we'")
                });
            let to_you = request || words.iter().any(|w| w == "you");
            let mut others = other_people(lead, &speakers, &owner);
            // canyou-M2: a first word with a comma that names no one ("Anyway, can you") is nobody
            // when "you" are asked; any other sentence keeps it, so it stays open (VB).
            if let Some(w) = lead.first().filter(|w| to_you && w.ends_with(',')) {
                if !names.contains(&clean(w)) {
                    others.retain(|p| clean(p) != clean(w));
                }
            }
            found.push(match (first_person, to_you, others.as_slice()) {
                (true, false, []) | (false, false, []) => Asked::Keep,
                (false, true, [p]) => Asked::Person(p.clone(), ask.clone()),
                _ => Asked::Unsure(ask.clone()),
            });
        }
    }
    let asked: Vec<&Asked> = found.iter().filter(|a| !matches!(a, Asked::Keep)).collect();
    let Some(first) = asked.first() else {
        return Asked::Keep;
    };
    let keep = asked.len() < found.len();
    let one = |p: &String| {
        asked
            .iter()
            .all(|a| matches!(a, Asked::Person(q, _) if q == p))
    };
    match first {
        Asked::Person(p, said) if !keep && one(p) => Asked::Person(p.clone(), said.clone()),
        Asked::Person(_, said) | Asked::Unsure(said) => Asked::Unsure(said.clone()),
        Asked::Keep => Asked::Keep,
    }
}

/// How a reply's first sentence takes an ask: "Will do." and the like, or a promise ("Yes, I will
/// ..."), once openers like "Yes," are taken off. None when it takes nothing.
const TAKES: &[&str] = &[
    "will do",
    "on it",
    "consider it done",
    "i can do that",
    "can do",
];

fn takes_ask(reply: &str) -> bool {
    let mut low = reply.trim().to_lowercase();
    loop {
        let first = low.split_whitespace().next().unwrap_or("").to_string();
        if first.ends_with(',') && OPENERS.contains(&first.trim_end_matches(',')) {
            low = low[first.len()..].trim_start().to_string();
        } else {
            break;
        }
    }
    let bare = low.trim_end_matches(|c: char| !c.is_alphanumeric());
    TAKES.contains(&bare) || low.starts_with("i will ") || low.starts_with("i'll ")
}

/// Decision 157 (VC vc-t7norm-M1, the d153 unnamed ask): who takes task `t`, an ask of its owner that
/// names no one, in the very next turn: the next segment is another speaker's, within 60 s, and its
/// first sentence takes it ("Will do.", "Yes, I will ..."). The ask has 2 or more of the task's telling
/// words (not the verb); the ask and the reply together hold 70% of them. None when the owner says
/// the task of themself ("I", "we", "let's"), names someone in the ask, or two takers disagree. With
/// the ask and the reply.
fn taken_by(t: &Task, named: &[Named]) -> Option<(String, String, String)> {
    let clean = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
            .to_lowercase()
    };
    let owner = keywords(&t.who);
    let verb = t.what.split_whitespace().next().map(clean)?;
    if owner.is_empty() || verb.is_empty() {
        return None;
    }
    let verb_words = keywords(&verb);
    let want: Vec<String> = keywords(&t.what)
        .into_iter()
        .filter(|w| {
            !PERSON_WORDS.contains(&w.as_str())
                && !ASK_GLUE.contains(&w.as_str())
                && !FILLER.contains(&w.as_str())
                && !verb_words.contains(w)
        })
        .collect();
    if want.len() < 2 {
        return None;
    }
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    let is_owner = |n: &Named| keywords(&n.name).iter().any(|w| owner.contains(w));
    let mut taken: Option<(String, String, String)> = None;
    for (i, n) in named.iter().enumerate() {
        if !is_owner(n) {
            continue;
        }
        for ask in sentences(&n.seg.text) {
            let said = keywords(&ask);
            if want.iter().filter(|w| said.contains(w)).count() < 2 {
                continue;
            }
            let words: Vec<String> = ask.split_whitespace().map(clean).collect();
            let own = words.iter().any(|w| {
                ["i", "we", "let's", "lets"].contains(&w.as_str())
                    || w.starts_with("i'")
                    || w.starts_with("we'")
            });
            if own {
                return None;
            }
            // "Agreed, launch on March 3rd." answers someone; it asks no one ("Yeah, can you ...?"
            // still does).
            let asks = ask.trim_end().ends_with('?') || words.iter().any(|w| w == "you");
            if !asks
                && words
                    .first()
                    .is_some_and(|w| ["agreed", "yes", "yeah", "yep"].contains(&w.as_str()))
            {
                continue;
            }
            let toks: Vec<&str> = ask.split_whitespace().collect();
            if !other_people(&toks, &speakers, &owner).is_empty() {
                continue;
            }
            let Some(r) = named.get(i + 1) else {
                continue;
            };
            if is_owner(r) || r.seg.start_ms > n.seg.start_ms + 60_000 {
                continue;
            }
            let Some(reply) = sentences(&r.seg.text).into_iter().next() else {
                continue;
            };
            if !takes_ask(&reply) {
                continue;
            }
            let heard: Vec<String> = said.into_iter().chain(keywords(&reply)).collect();
            // Decision 230 (every right owner stays): when the ask is for something to come to the
            // asker ("send the revised deck to me", "send us"), a task of theirs with a verb neither says
            // is the asker's own part ("review the revised deck"), not the ask taken. Other asks
            // take a task worded another way ("make sure" listed as "ensure", d157).
            let to_asker = words.iter().any(|w| w == "me" || w == "us");
            if to_asker && !verb_words.iter().all(|w| heard.contains(w)) {
                continue;
            }
            if share(&want, &heard) < 0.7 {
                continue;
            }
            match &taken {
                Some((who, _, _)) if who != &r.name => return None,
                Some(_) => {}
                None => taken = Some((r.name.clone(), ask.clone(), reply)),
            }
        }
    }
    taken
}

/// Decision 234 (summary owners): whether a line of the meeting shows `who` taking task `what` or
/// being given it. Taking it: `who` says they will do it ("I will send ..."), or takes the ask of the
/// turn before ("Will do."). Given it: someone calls `who` by name and asks for it ("Priya, can you
/// ..."), or says "<who> will ..." of it. The action is the task's first word, and the line (with what
/// "it" points back to) holds 2 in 5 of its other words. Each part of a joined task ("...; ...")
/// needs its own line.
fn shown(who: &str, what: &str, named: &[Named]) -> bool {
    what.split("; ").all(|part| part_shown(who, part, named))
}

/// A line's words as said, lowercased, a curly apostrophe as a straight one.
fn said_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// A word without its ending, so "drafting" is "draft" and "shares" is "share".
fn root(w: &str) -> &str {
    let w = ["ing", "ed", "es", "s"]
        .iter()
        .find_map(|e| w.strip_suffix(e).filter(|r| r.len() > 2))
        .unwrap_or(w);
    match w.strip_suffix('e') {
        Some(r) if w.len() > 3 => r,
        _ => w,
    }
}

/// Where the action may start after a speaker's own "I will", "I'll", "let me" and the like.
fn self_cues(t: &[String]) -> Vec<usize> {
    const MODAL: &[&str] = &[
        "will", "can", "could", "need", "have", "want", "should", "would", "am", "also", "owe",
    ];
    let mut out = Vec::new();
    for (i, w) in t.iter().enumerate() {
        let next = t.get(i + 1).map_or("", String::as_str);
        if ["i'll", "i'm", "i'd", "we'll"].contains(&w.as_str())
            || (["i", "we"].contains(&w.as_str()) && MODAL.contains(&next))
        {
            out.push(i + 1);
        }
        if (w == "let" && next == "me") || (w == "my" && next == "action") {
            out.push(i + 2);
        }
    }
    out
}

/// Where the action may start after an ask: "can you", "you will", "please" and the like.
fn you_cues(t: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, w) in t.iter().enumerate() {
        let (w, next) = (w.as_str(), t.get(i + 1).map_or("", String::as_str));
        if ["please", "you'll"].contains(&w)
            || (w == "you"
                && ["will", "should", "need", "have", "can", "to", "both"].contains(&next))
        {
            out.push(i + 1);
        }
        if (["can", "could", "will", "would"].contains(&w) && next == "you")
            || (w == "can" && next == "we")
        {
            out.push(i + 2);
        }
    }
    out
}

/// The one of `people` a sentence calls: its first word after any opener, or its last, set off by a
/// comma.
fn called_in(sentence: &str, people: &[String]) -> Option<String> {
    let ws: Vec<&str> = sentence.split_whitespace().collect();
    let known = |w: &str| {
        let c = w
            .trim_end_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        people.contains(&c).then_some(c)
    };
    let mut i = 0;
    while i + 1 < ws.len()
        && ws[i]
            .strip_suffix(',')
            .is_some_and(|w| OPENERS.contains(&w.to_lowercase().as_str()))
    {
        i += 1;
    }
    ws.get(i)
        .and_then(|w| w.strip_suffix(','))
        .and_then(known)
        .or_else(|| match ws.as_slice() {
            [.., a, b] if a.ends_with(',') => known(b),
            _ => None,
        })
}

/// `shown`, for one part of a task.
fn part_shown(who: &str, what: &str, named: &[Named]) -> bool {
    // The words that may stand between "I" or "you" and the action.
    const BEFORE_ACTION: &[&str] = &[
        "will",
        "can",
        "could",
        "need",
        "needs",
        "have",
        "has",
        "want",
        "should",
        "would",
        "am",
        "are",
        "is",
        "be",
        "going",
        "to",
        "also",
        "then",
        "just",
        "first",
        "still",
        "now",
        "personally",
        "quickly",
        "definitely",
        "go",
        "and",
        "ahead",
        "try",
        "owe",
        "both",
        "all",
        "two",
        "like",
    ];
    let own = said_words(who);
    let Some(first) = own.first() else {
        return false;
    };
    // A task sent to its own owner is shown by nothing.
    if sent_to(what, &keywords(who)) {
        return false;
    }
    let (head, tail) = what.trim().split_once(' ').unwrap_or((what.trim(), ""));
    let Some(verb) = said_words(head).first().map(|w| root(w).to_string()) else {
        return false;
    };
    let is_owner = |name: &str| {
        let n = said_words(name);
        n == own || (n.first() == Some(first) && (n.len() == 1 || own.len() == 1))
    };
    let speakers: Vec<String> = named
        .iter()
        .filter_map(|n| said_words(&n.name).into_iter().next())
        .collect();
    let names: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    let days = date_words(what);
    let rest: Vec<String> = keywords(tail)
        .into_iter()
        .filter(|w| {
            !PERSON_WORDS.contains(&w.as_str())
                && !ASK_GLUE.contains(&w.as_str())
                && !FILLER.contains(&w.as_str())
                && !names.contains(w)
                && !days.contains(w)
        })
        .map(|w| root(&w).to_string())
        .collect();
    let objects = |text: &str| {
        let have: Vec<String> = keywords(text).iter().map(|w| root(w).to_string()).collect();
        let hit = rest.iter().filter(|w| have.contains(w)).count();
        rest.is_empty() || (hit >= 1 && hit * 5 >= rest.len() * 2)
    };
    // The action right after a cue, or after a later "and", "then" or "or" while it is still the same
    // doer's: not past words that hand it to someone else ("I need you to ...", "I will ask Sam to
    // ..."), vc-d234-ask-M1.
    let others = speakers.clone();
    let handed = |w: &str| {
        ["you", "him", "her", "them", "ask", "tell"].contains(&w)
            || (w != first.as_str() && others.iter().any(|s| s == w))
    };
    let acts = |t: &[String], starts: &[usize]| {
        let is_verb = |mut i: usize| {
            while t
                .get(i)
                .is_some_and(|w| BEFORE_ACTION.contains(&w.as_str()))
            {
                i += 1;
            }
            t.get(i).is_some_and(|w| root(w) == verb)
        };
        starts.iter().any(|&at| {
            is_verb(at)
                || t.iter()
                    .enumerate()
                    .skip(at)
                    .take_while(|(_, w)| !handed(w))
                    .any(|(j, w)| ["and", "then", "or"].contains(&w.as_str()) && is_verb(j + 1))
        })
    };
    let mut known = speakers;
    known.push(first.clone());
    let calls = |sentence: &str| called_in(sentence, &known);
    // "Priya will ...", "Priya to ..." (not "to Priya to ..."), whoever says it.
    let name_will = |t: &[String]| -> Vec<usize> {
        (0..t.len().saturating_sub(1))
            .filter(|&k| {
                t[k] == *first
                    && ["will", "to", "can", "has", "owns"].contains(&t[k + 1].as_str())
                    && (k == 0 || t[k - 1] != "to")
            })
            .map(|k| k + 1)
            .collect()
    };
    named.iter().enumerate().any(|(i, n)| {
        let prev = i.checked_sub(1).map(|p| &named[p]);
        let said = sentences(&n.seg.text);
        let with_prev = match prev {
            Some(p) => format!("{} {}", n.seg.text, p.seg.text),
            None => n.seg.text.clone(),
        };
        if is_owner(&n.name) {
            let takes = said.iter().any(|s| {
                let t = said_words(s);
                let points_back = t
                    .iter()
                    .any(|w| ["it", "that", "them", "this"].contains(&w.as_str()));
                let mut starts = self_cues(&t);
                starts.extend(name_will(&t));
                acts(&t, &starts) && objects(if points_back { &with_prev } else { &n.seg.text })
            });
            return takes
                || prev.is_some_and(|p| {
                    !is_owner(&p.name)
                        && n.seg.start_ms <= p.seg.start_ms + 60_000
                        && said.first().is_some_and(|reply| takes_ask(reply))
                        && sentences(&p.seg.text).iter().any(|ask| {
                            let t = said_words(ask);
                            let mut starts = you_cues(&t);
                            let reply = said
                                .first()
                                .map_or(String::new(), |r| said_words(r).join(" "));
                            if TAKES.iter().any(|k| reply.ends_with(k)) {
                                starts.push(0);
                            }
                            calls(ask).is_none_or(|c| c == *first)
                                && acts(&t, &starts)
                                && objects(&with_prev)
                        })
                });
        }
        let mut called: Option<String> = None;
        said.iter().any(|s| {
            let here = calls(s);
            if here.is_some() {
                called = here.clone();
            }
            let t = said_words(s);
            let mut starts = name_will(&t);
            let you = you_cues(&t);
            if called.as_ref() == Some(first) {
                starts.extend(&you);
                if here.as_ref() == Some(first) {
                    starts.extend(t.iter().position(|w| w == first).map(|k| k + 1));
                }
            }
            // "... before you both have read it", in a sentence that names `who`.
            if t.contains(first) && called.as_ref().is_none_or(|c| c == first) {
                starts.extend(you.iter().filter(|&&at| {
                    t[at.saturating_sub(2)..(at + 2).min(t.len())]
                        .iter()
                        .any(|w| w == "both")
                }));
            }
            acts(&t, &starts) && objects(&with_prev)
        })
    })
}

/// Decision 234: a named owner no line shows taking the task or being given it is unsure, and the
/// task's line says so (decision 231). With no transcript there is nothing to check against.
fn mark_unshown(tasks: &mut [Task], named: &[Named], people: &mut Vec<String>) {
    if named.is_empty() {
        return;
    }
    let (mut owned, mut unsure) = (0, 0);
    for t in tasks {
        // "Team: ..." names no one.
        if keywords(&t.who)
            .iter()
            .all(|w| FILLER.contains(&w.as_str()))
        {
            continue;
        }
        owned += 1;
        // "Mei: provide names to Mei" has the wrong name on one side of it, whatever a line shows.
        let why = if t.unsure {
            None
        } else if named_after(&t.what, RECEIVING, &keywords(&t.who)) {
            Some("they are also the one receiving it")
        } else if !shown(&t.who, &t.what, named) {
            Some("decision 234: no line shows them taking it or being given it")
        } else {
            None
        };
        if let Some(why) = why {
            note(people, format!("unsure owner: {} ({why})", t.show()));
            t.unsure = true;
        }
        unsure += usize::from(t.unsure);
    }
    eprintln!("whisper: people: {unsure} of {owned} named task owner(s) unsure");
}

/// Decision 152: each task of `list` whose owner asked a named person to do it becomes that person's
/// (`asked_owner`), and folds into a task of theirs that holds the same words, or that it holds (the
/// fuller wording stays, with either date). One whose owner is open stays as it is. `people` gets an
/// entry for each.
fn fix_owners(
    list: Vec<Task>,
    held: &[Task],
    named: &[Named],
    people: &mut Vec<String>,
) -> Vec<Task> {
    let names: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    let mut out: Vec<Task> = Vec::new();
    let mut changed: Vec<usize> = Vec::new();
    for mut t in list {
        // d207: a task sent to its own owner ("Lena: send the draft to Lena and Priya") is the task of
        // whoever said they would send it to them (#16's dense run 2).
        if sent_to(&t.what, &keywords(&t.who)) {
            if let Some((p, said)) = sender_of(&t, named) {
                note(
                    people,
                    format!(
                        "owner: {} -> {p} (sent to its own owner; the meeting: {said})",
                        t.show()
                    ),
                );
                t.who = p;
                changed.push(out.len());
                out.push(t);
                continue;
            }
        }
        // d234's dense run 2: "Alex: have Priya re-examine ..." says itself that Priya does it.
        if let Some((p, what)) = had_done(&t, named) {
            note(
                people,
                format!("owner: {} -> {p} (the task says {p} does it)", t.show()),
            );
            t.earlier.retain(|d| !goes_to(d, &p));
            t.when = t
                .when
                .take()
                .filter(|w| !goes_to(w, &p))
                .or_else(|| t.earlier.pop());
            t.who = p;
            t.what = what;
            t.unsure = false;
            changed.push(out.len());
            out.push(t);
            continue;
        }
        // Decision 230: the owner checked against the notes' tasks (`held`) and the meeting.
        match settle_owner(&t, held, named) {
            Settled::Keep => {}
            Settled::To(p, why) => {
                note(people, format!("owner: {} -> {p} ({why})", t.show()));
                // A "to <new owner>" tag says nothing now; of dates before it (d211) the last is due.
                t.earlier.retain(|d| !goes_to(d, &p));
                t.when = t
                    .when
                    .take()
                    .filter(|w| !goes_to(w, &p))
                    .or_else(|| t.earlier.pop());
                t.who = p;
                t.unsure = false;
                changed.push(out.len());
                out.push(t);
                continue;
            }
            Settled::Unsure(why) => {
                // An ask by name (decision 152) or one taken up in the next turn (157) is the
                // meeting settling who, below.
                let settles = matches!(asked_owner(&t, named), Asked::Person(..))
                    || taken_by(&t, named).is_some();
                if settles {
                    t.unsure = false;
                } else {
                    note(people, format!("unsure owner: {} ({why})", t.show()));
                    // Decision 231: the line says so where the user reads it.
                    t.unsure = true;
                    out.push(t);
                    continue;
                }
            }
        }
        let asked = asked_owner(&t, named);
        let taken = match asked {
            Asked::Person(..) => None,
            _ => taken_by(&t, named),
        };
        if let Some((p, ask, reply)) = taken {
            // Decision 157: an ask that names no one is whoever takes it in the next turn.
            note(
                people,
                format!(
                    "owner: {} -> {p} (the meeting: {ask} {p}: {reply})",
                    t.show()
                ),
            );
            t.who = p;
            changed.push(out.len());
            out.push(t);
            continue;
        }
        match asked {
            Asked::Keep => {}
            Asked::Unsure(said) => note(
                people,
                format!("unsure owner: {} (the meeting: {said})", t.show()),
            ),
            Asked::Person(p, said) => {
                note(
                    people,
                    format!("owner: {} -> {p} (the meeting: {said})", t.show()),
                );
                t.who = p;
                changed.push(out.len());
            }
        }
        out.push(t);
    }
    // Each changed task folds into another of its new owner's, from the last so the places hold: one
    // that holds the other, or (decision 230) the same task said another way, which keeps the
    // changed one's detail.
    let repeats = |a: &Task, b: &Task| {
        a.who.eq_ignore_ascii_case(&b.who) && (same_task(a, b, &names) || same_task(b, a, &names))
    };
    for &c in changed.iter().rev() {
        let Some(o) = (0..out.len()).find(|&o| {
            o != c
                && out[o].who.eq_ignore_ascii_case(&out[c].who)
                && (holds(&out[o], &out[c]) || holds(&out[c], &out[o]) || repeats(&out[o], &out[c]))
        }) else {
            // Decision 230: no task of the new owner's here, but a held one it repeats: it takes
            // that one's detail, so the held task is found in it and not put back beside it.
            if let Some(h) = held
                .iter()
                .find(|&h| repeats(h, &out[c]) && !holds(h, &out[c]))
            {
                join_detail(&mut out[c], h);
            }
            continue;
        };
        // d211, VC L1: the dates go in the order said, the folded task's after the kept one's when
        // it was said later.
        let said_later = c > o;
        let t = out.remove(c);
        let o = if o > c { o - 1 } else { o };
        note(
            people,
            format!("folded: {} into {}", t.show(), out[o].show()),
        );
        let alike = holds(&out[o], &t) || holds(&t, &out[o]);
        if said_later {
            for d in t.dates() {
                out[o].add_date(d);
            }
        } else {
            let mut first = t.clone();
            for d in out[o].dates() {
                first.add_date(d);
            }
            out[o].when = first.when;
            out[o].earlier = first.earlier;
        }
        if alike {
            if t.what.len() > out[o].what.len() {
                out[o].what = t.what.clone();
            }
        } else {
            join_detail(&mut out[o], &t);
        }
    }
    out
}

/// Past participles without "-ed" that are never also the verb's plain form ("set", "put" and
/// "read" are, so they stay actions).
const IRREGULAR_DONE: &[&str] = &[
    "brought", "built", "caught", "chosen", "done", "driven", "given", "gone", "got", "gotten",
    "held", "kept", "known", "left", "made", "met", "paid", "seen", "sent", "shown", "sold",
    "spoken", "taken", "taught", "told", "written",
];

/// A task "have <speaker> <do it>" or "get <speaker> to <do it>", the speaker not its owner: who
/// does it, and what they do. The speaker is named whole, or by a first name no other speaker has.
/// Not a task that only has them in it ("have Priya on the call", "have Priya's numbers ready",
/// "have Priya back by noon", "get Priya the numbers").
fn had_done(t: &Task, named: &[Named]) -> Option<(String, String)> {
    let words: Vec<&str> = t.what.split_whitespace().collect();
    let verb = words.first()?.to_ascii_lowercase();
    if verb != "have" && verb != "get" {
        return None;
    }
    // How many of the words after the verb are `name`.
    let says = |name: &str| {
        let n = name.split_whitespace().count();
        (n > 0
            && words.len() > n
            && name
                .split_whitespace()
                .zip(&words[1..])
                .all(|(a, b)| a.eq_ignore_ascii_case(b)))
        .then_some(n)
    };
    let speakers: Vec<&str> = named.iter().map(|n| n.name.trim()).collect();
    let (speaker, n) = speakers
        .iter()
        .find_map(|s| says(s).map(|n| (*s, n)))
        .or_else(|| {
            let first = |s: &str| s.split_whitespace().next().map(str::to_lowercase);
            let called = words.get(1)?.to_lowercase();
            let mut who = speakers
                .iter()
                .filter(|s| first(s).as_ref() == Some(&called));
            let one = *who.next()?;
            who.all(|s| *s == one).then_some((one, 1))
        })?;
    if speaker.eq_ignore_ascii_case(t.who.trim()) {
        return None;
    }
    let mut rest = &words[1 + n..];
    if verb == "get" {
        if !rest.first()?.eq_ignore_ascii_case("to") {
            return None;
        }
        rest = &rest[1..];
    }
    let first = rest.first()?.to_ascii_lowercase();
    // A word that starts no action: it says where or how they are to be.
    let not_an_action = [
        "a",
        "an",
        "and",
        "around",
        "as",
        "at",
        "available",
        "back",
        "by",
        "for",
        "free",
        "from",
        "her",
        "here",
        "his",
        "in",
        "of",
        "off",
        "on",
        "onboard",
        "or",
        "out",
        "over",
        "present",
        "ready",
        "the",
        "their",
        "there",
        "to",
        "up",
        "with",
    ]
    .contains(&first.as_str())
        // Something done to them ("have Priya kept in the loop").
        || IRREGULAR_DONE.contains(&first.as_str())
        || first.ends_with("ed")
        || (first.len() > 5 && first.ends_with("ing"));
    (!not_an_action).then(|| (speaker.to_string(), rest.join(" ")))
}

/// Decision 230: what the chunk notes and the meeting make of a task's owner.
enum Settled {
    /// Nothing says the owner is wrong, or the meeting says the owner does it.
    Keep,
    /// The one who does it, with why.
    To(String, String),
    /// Someone else may do it, and the notes and the meeting don't settle who; with why.
    Unsure(String),
}

/// A task's words with its date (or tag), as one text.
fn task_text(t: &Task) -> String {
    match &t.when {
        Some(w) => format!("{} {w}", t.what),
        None => t.what.clone(),
    }
}

/// Decision 230: whether `a` is task `b` said another way: `a`'s verb among `b`'s words, and two or
/// more of their telling words (not `names`, person or ask words) shared.
fn same_task(a: &Task, b: &Task, names: &[String]) -> bool {
    let telling = |t: &Task| -> Vec<String> {
        let mut w: Vec<String> = keywords(&task_text(t))
            .into_iter()
            .filter(|w| {
                !names.contains(w)
                    && !PERSON_WORDS.contains(&w.as_str())
                    && !ASK_GLUE.contains(&w.as_str())
                    && !FILLER.contains(&w.as_str())
            })
            .collect();
        w.sort();
        w.dedup();
        w
    };
    let Some(verb) = a
        .what
        .split_whitespace()
        .next()
        .and_then(|w| keywords(w).into_iter().next())
    else {
        return false;
    };
    let (ta, tb) = (telling(a), telling(b));
    keywords(&task_text(b)).contains(&verb) && ta.iter().filter(|w| tb.contains(w)).count() >= 2
}

/// Decision 230: whether a task's date tag only says it goes to `who` ("to Priya"), which says
/// nothing once `who` owns it.
fn goes_to(tag: &str, who: &str) -> bool {
    let tag = tag.trim().to_lowercase();
    let Some(rest) = tag.strip_prefix("to ") else {
        return false;
    };
    let (rest, who) = (keywords(rest), keywords(who));
    !rest.is_empty() && rest.iter().all(|w| who.contains(w))
}

/// Decision 230: `t`'s words that `into` lacks are kept in it, after its own ("send the revised deck
/// to Alex; revise budget deck and send by Friday").
fn join_detail(into: &mut Task, t: &Task) {
    let have = keywords(&task_text(into));
    if keywords(&t.what).iter().all(|w| have.contains(w)) {
        return;
    }
    let mut chars = t.what.chars();
    let what: String = match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => return,
    };
    into.what = format!("{}; {what}", into.what);
}

/// Decision 230 (d215's dense run 1, and #16's "Lena: send ... to Lena"): who does task `t`, from the
/// chunk notes' tasks (`held`) and the meeting. Someone else is in question when the task goes to a
/// person who said they would do it, when a held task of someone else's is this task said another
/// way (`same_task`), or when the task goes to its own owner. The meeting saying the owner does it
/// (`owner_said`) keeps the owner, unless the task goes to them; then the one person in question the
/// meeting says does it is the owner. None, or two, leave the task as it is, its owner unsure.
fn settle_owner(t: &Task, held: &[Task], named: &[Named]) -> Settled {
    let owner = keywords(&t.who);
    if owner.is_empty() {
        return Settled::Keep;
    }
    let is_owner = |who: &str| keywords(who).iter().any(|w| owner.contains(w));
    let mut speakers: Vec<&str> = named
        .iter()
        .map(|n| n.name.trim())
        .filter(|n| !n.is_empty())
        .collect();
    speakers.sort_unstable();
    speakers.dedup();
    let names: Vec<String> = speakers.iter().flat_map(|s| keywords(s)).collect();
    let text = task_text(t);
    let said = |who: &str| owner_said(who, &t.what, named);
    let self_sent = sent_to(&text, &owner);
    let mut asked: Vec<String> = Vec::new();
    let add = |who: &str, asked: &mut Vec<String>| {
        if !asked.iter().any(|a| a.eq_ignore_ascii_case(who)) {
            asked.push(who.to_string());
        }
    };
    for &s in &speakers {
        if !is_owner(s) && (sent_to(&text, &keywords(s)) || self_sent) && said(s) {
            add(s, &mut asked);
        }
    }
    for h in held {
        let who = h.who.trim();
        // Either way round, as the fold reads it: "review ..." beside "put the ... review in ...".
        if !who.is_empty() && !is_owner(who) && (same_task(h, t, &names) || same_task(t, h, &names))
        {
            add(who, &mut asked);
        }
    }
    if asked.is_empty() && !self_sent {
        return Settled::Keep;
    }
    if !self_sent && said(t.who.as_str()) {
        return Settled::Keep;
    }
    // Decision 234: an owner a line shows taking it or being given it stays, as it is when no one
    // else in question is shown the same. A move needs a line that shows the new owner doing it, or
    // doing a later "and ..." action of it ("Revise the deck and send it"). Otherwise the owner
    // stays, unsure.
    let shows = |who: &str| shown(who, &t.what, named);
    let said_by: Vec<&String> = asked.iter().filter(|p| said(p.as_str())).collect();
    let owners = !self_sent && shows(t.who.as_str());
    if owners && !said_by.iter().any(|p| shows(p.as_str())) {
        return Settled::Keep;
    }
    let backed: Vec<&String> = said_by
        .into_iter()
        .filter(|p| {
            shows(p.as_str())
                || t.what
                    .split(" and ")
                    .skip(1)
                    .any(|later| shown(p.as_str(), later, named))
        })
        .collect();
    let what = if self_sent {
        "it goes to its own owner"
    } else {
        "the notes or the task's own words name someone else"
    };
    match backed.as_slice() {
        [p] if !owners => Settled::To(
            (*p).clone(),
            format!("decision 230: {what}, and the meeting says {p} does it"),
        ),
        _ => Settled::Unsure(format!(
            "decision 230: {what} ({}), and the meeting doesn't settle who",
            asked.join(", ")
        )),
    }
}

/// d207: whether `text` sends or gives something to one of `people` (their names as `keywords` reads
/// them): a name of theirs among the names right after a "to" ("to Lena and Priya"). A possessive
/// ("to Lena's team") is not them.
fn sent_to(text: &str, people: &[String]) -> bool {
    named_after(text, &["to"], people)
}

/// Words a task's receiver is named after: "to Mei", "copy Mei", "provide Mei with".
const RECEIVING: &[&str] = &[
    "to", "copy", "cc", "tell", "email", "send", "give", "provide",
];

/// `sent_to`, with the names right after any of `before`.
fn named_after(text: &str, before: &[&str], people: &[String]) -> bool {
    let toks: Vec<&str> = text.split_whitespace().collect();
    toks.iter().enumerate().any(|(i, w)| {
        before.iter().any(|b| w.eq_ignore_ascii_case(b))
            && toks[i + 1..]
                .iter()
                .take_while(|w| {
                    !w.contains('\'')
                        && !w.contains('\u{2019}')
                        && (w.chars().next().is_some_and(char::is_uppercase)
                            || ["and", "or", "&"].contains(&w.to_lowercase().as_str()))
                })
                .any(|w| {
                    keywords(w)
                        .iter()
                        .any(|k| !NOT_NAMES.contains(&k.as_str()) && people.contains(k))
                })
    })
}

/// vc-d207-M1: the fact form of a task sent to its own owner. Each bullet of `md` outside its task
/// list whose subject, a speaker's name opening it (their whole name when it is there, vc-d207-L2),
/// is a person it sends to by name ("Lena will send
/// the draft to Lena and Priya") names instead the one who said they would send it (`sender_of`):
/// that speaker's name in the subject's place. With no such speaker, or two, the line stays. Returns
/// the summary and what was changed.
fn fix_sent_lines(md: &str, named: &[Named]) -> (String, Vec<String>) {
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    // vc-d207-L2: a speaker's whole name opening the line is its subject, the longest first.
    let mut full: Vec<&str> = named.iter().map(|n| n.name.trim()).collect();
    full.sort_by_key(|n| std::cmp::Reverse(n.len()));
    full.dedup();
    let mut people = Vec::new();
    let mut in_tasks = false;
    let mut lines: Vec<String> = Vec::new();
    for l in md.lines() {
        if l.starts_with('#') {
            in_tasks = is_tasks_heading(l);
            lines.push(l.to_string());
            continue;
        }
        let Some(body) = (!in_tasks).then(|| bullet_body(l.trim())).flatten() else {
            lines.push(l.to_string());
            continue;
        };
        let whole = full.iter().find_map(|n| {
            let head = body.get(..n.len())?;
            let rest = body.get(n.len()..)?.strip_prefix(' ')?;
            (!n.is_empty() && head.eq_ignore_ascii_case(n)).then_some((head, rest))
        });
        // vc-d207-L3: a whole name opening the line as a possessive ("Priya Shah's team") is not the
        // person: the line stays.
        let possessive = full.iter().any(|n| {
            !n.is_empty()
                && body
                    .get(..n.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(n))
                && body
                    .get(n.len()..)
                    .is_some_and(|after| after.starts_with(['\'', '\u{2019}']))
        });
        if possessive {
            lines.push(l.to_string());
            continue;
        }
        let Some((subject, rest)) = whole.or_else(|| body.split_once(' ')) else {
            lines.push(l.to_string());
            continue;
        };
        let who = keywords(subject);
        // A possessive ("Lena's team") is not the person.
        let is_speaker = !who.is_empty()
            && !subject.contains(['\'', '\u{2019}'])
            && who.iter().all(|w| speakers.contains(w));
        let (said, _) = trailing_tags(rest);
        if !is_speaker || !sent_to(said, &who) {
            lines.push(l.to_string());
            continue;
        }
        let fact = Task {
            who: subject.to_string(),
            what: said.to_string(),
            when: None,
            earlier: Vec::new(),
            unsure: false,
        };
        let Some((p, meeting)) = sender_of(&fact, named) else {
            lines.push(l.to_string());
            continue;
        };
        let at = l.len() - body.len() - (l.len() - l.trim_end().len());
        let fixed = format!("{}{p} {rest}", &l[..at]);
        note(
            &mut people,
            format!("subject: {body} -> {p} (sent to its own subject; the meeting: {meeting})"),
        );
        lines.push(fixed);
    }
    let mut out = lines.join("\n");
    if md.ends_with('\n') {
        out.push('\n');
    }
    (out, people)
}

/// d207: who said they would do task `t`, one sent to its own owner: the one speaker, not the owner,
/// with a line that says "I", sends it to the owner by name, and has 70% of the task's telling words.
/// With that line. None when no one does, or two people do.
fn sender_of(t: &Task, named: &[Named]) -> Option<(String, String)> {
    let owner = keywords(&t.who);
    let want: Vec<String> = keywords(&t.what)
        .into_iter()
        .filter(|w| {
            !PERSON_WORDS.contains(&w.as_str())
                && !ASK_GLUE.contains(&w.as_str())
                && !FILLER.contains(&w.as_str())
                && !owner.contains(w)
        })
        .collect();
    if want.len() < 2 {
        return None;
    }
    let mut found: Option<(String, String)> = None;
    for n in named {
        if keywords(&n.name).iter().any(|w| owner.contains(w)) {
            continue;
        }
        let text = &n.seg.text;
        let says_i = text.split_whitespace().any(|w| {
            let w = w
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .to_lowercase();
            w == "i" || w.starts_with("i'")
        });
        if !says_i || !sent_to(text, &owner) || share(&want, &keywords(text)) < 0.7 {
            continue;
        }
        match &found {
            Some((who, _)) if who != &n.name => return None,
            Some(_) => {}
            None => found = Some((n.name.clone(), text.clone())),
        }
    }
    found
}

/// The role a sentence gives the person spoken to ("Ines, you will be the release captain ..."): its
/// words after "you are" or "you will be", once a name it opens by calling is taken off.
fn role_given(sentence: &str) -> Option<&str> {
    let rest = match sentence.split_once(' ') {
        Some((first, rest))
            if first.ends_with(',') && first.chars().next().is_some_and(char::is_uppercase) =>
        {
            rest
        }
        _ => sentence,
    };
    let low = rest.to_lowercase();
    ["you are ", "you're ", "you will be ", "you'll be "]
        .iter()
        .find(|p| low.starts_with(*p))
        .map(|p| &rest[p.len()..])
}

/// Whether summary `line` gives `who` (their words) a role: "Alex is ...", "Alex will be ...", "he
/// would be ...", "designated himself ...".
fn gives_role(line: &str, who: &[String]) -> bool {
    let low = format!(" {}", line.to_lowercase());
    let own = who.iter().any(|w| {
        [" is ", " was ", " will be ", " would be "]
            .iter()
            .any(|v| low.contains(&format!(" {w}{v}")))
    });
    own || [
        "himself",
        "herself",
        "themselves",
        "themself",
        " he would be ",
        " she would be ",
        " he will be ",
        " she will be ",
        " they would be ",
        " they will be ",
    ]
    .iter()
    .any(|p| low.contains(p))
}

/// Decision 152 (VC vc-t7long2-M2): a summary line outside the task list that gives a speaker the role
/// they gave someone else ("You are, Sam. You are the single point of contact ..." said by Alex, and
/// "Alex is the single point of contact") goes. Only when the meeting names who was given it, in that
/// sentence or the one before it in the same line, and only one person; else the line stays and is
/// printed. A wrong line is dropped when the summary has a line with that person and the role (60% of
/// its words); otherwise it is replaced by the meeting's words ("Name said: ..."). Returns the summary
/// and what was done.
fn fix_role_lines(md: &str, named: &[Named]) -> (String, Vec<String>) {
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    let mut people = Vec::new();
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    for n in named {
        let speaker = keywords(&n.name);
        let all = sentences(&n.seg.text);
        for (k, claim) in all.iter().enumerate() {
            let Some(role) = role_given(claim) else {
                continue;
            };
            let words: Vec<String> = content_words(role)
                .into_iter()
                .filter(|w| {
                    !PERSON_WORDS.contains(&w.as_str()) && !OTHER_PRONOUNS.contains(&w.as_str())
                })
                .collect();
            if words.len() < 2 {
                continue;
            }
            let about = |l: &str| {
                let have = keywords(l);
                share(&words, &have) >= 0.6
            };
            // Who was given it: named in the sentence, or the one before it in the same line.
            let before = k.checked_sub(1).map(|j| all[j].as_str());
            let mut given: Vec<(String, bool)> = Vec::new();
            for (text, in_before) in [(claim.as_str(), false)]
                .into_iter()
                .chain(before.map(|b| (b, true)))
            {
                let toks: Vec<&str> = text.split_whitespace().collect();
                for p in other_people(&toks, &speakers, &speaker) {
                    if !given.iter().any(|(g, _)| keywords(g) == keywords(&p)) {
                        given.push((p, in_before));
                    }
                }
            }
            let given_words: Vec<String> = given.iter().flat_map(|(g, _)| keywords(g)).collect();
            let mut in_tasks = false;
            let mut wrong: Vec<usize> = Vec::new();
            for (i, l) in lines.iter().enumerate() {
                if heading_text(l).is_some() {
                    in_tasks = is_tasks_heading(l);
                    continue;
                }
                let have = keywords(l);
                if !in_tasks
                    && l.trim_start().starts_with("- ")
                    && speaker.iter().any(|w| have.contains(w))
                    && !given_words.iter().any(|w| have.contains(w))
                    && gives_role(l, &speaker)
                    && about(l)
                {
                    wrong.push(i);
                }
            }
            if wrong.is_empty() {
                continue;
            }
            let [(q, q_before)] = given.as_slice() else {
                for &i in &wrong {
                    note(
                        &mut people,
                        format!("unsure: {} (the meeting: {claim})", lines[i].trim()),
                    );
                }
                continue;
            };
            let q_words = keywords(q);
            let right = lines.iter().enumerate().find(|(i, l)| {
                !wrong.contains(i) && q_words.iter().any(|w| keywords(l).contains(w)) && about(l)
            });
            match right {
                Some((_, r)) => {
                    let r = r.trim().to_string();
                    for &i in &wrong {
                        note(
                            &mut people,
                            format!("dropped: {} (the summary has: {r})", lines[i].trim()),
                        );
                    }
                }
                None => {
                    let said = match (*q_before, before) {
                        (true, Some(b)) => format!("{b} {claim}"),
                        _ => claim.clone(),
                    };
                    let put = format!("- {} said: {said}", n.name);
                    note(
                        &mut people,
                        format!("put back: {} -> {put}", lines[wrong[0]].trim()),
                    );
                    lines[wrong[0]] = put;
                    wrong.remove(0);
                    for &i in &wrong {
                        note(
                            &mut people,
                            format!("dropped: {} (put back above)", lines[i].trim()),
                        );
                    }
                }
            }
            for &i in wrong.iter().rev() {
                lines.remove(i);
            }
        }
    }
    (lines.join("\n"), people)
}

/// Verbs that credit someone with a proposal, each with its past form.
const CREDIT_VERBS: &[(&str, &str)] = &[
    ("proposed", "proposed"),
    ("proposes", "proposed"),
    ("proposing", "proposed"),
    ("suggested", "suggested"),
    ("suggests", "suggested"),
    ("suggesting", "suggested"),
    ("recommended", "recommended"),
    ("recommends", "recommended"),
    ("recommending", "recommended"),
];

/// Words that can stand between a name and its credit verb ("Alex also proposed").
const CREDIT_ADVERBS: &[&str] = &["also", "then", "first", "initially", "later", "again"];

/// What the meeting says of a summary line's credit.
enum Credit {
    Keep,
    /// The line with the right name; with the sentence that said the proposal first.
    Fix(String, String),
    /// Who proposed it is open; with the first sentence.
    Unsure(String),
}

/// Decision 157 (VC vc-t7norm-L3): who a summary line credits with a proposal ("Alex proposed ...",
/// "..., proposing ..."), against who said it first. The credited person is the last speaker named
/// before the verb in its sentence (not a possessive, "Lena's recruiter"). What was proposed is the
/// rest of that clause; its telling words (no figures in digits, no names) are 2 or more. The first
/// transcript sentence with 2 or more of them and 60% says who proposed it. Another speaker first,
/// with the credited person never saying it as fully, renames the credit: the name before the verb, or
/// a new clause for a verb far from its name (", and Lena proposed ..."); else the line stays, printed.
fn credit_of(line: &str, named: &[Named], speakers: &[String]) -> Credit {
    let clean = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let toks: Vec<&str> = line.split_whitespace().collect();
    let Some(v) = toks
        .iter()
        .position(|w| CREDIT_VERBS.iter().any(|(c, _)| *c == clean(w)))
    else {
        return Credit::Keep;
    };
    let ends = |w: &str| w.ends_with(['.', '!', '?', ';']);
    let mut subject = None;
    for j in (0..v).rev() {
        let w = toks[j];
        if ends(w) {
            break;
        }
        if w.ends_with("'s") || w.ends_with("\u{2019}s") {
            continue;
        }
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric());
        let k = keywords(bare);
        if bare.chars().next().is_some_and(char::is_uppercase)
            && !k.is_empty()
            && k.iter()
                .all(|x| speakers.contains(x) && !NOT_NAMES.contains(&x.as_str()))
        {
            subject = Some((j, bare.to_string()));
            break;
        }
    }
    let Some((j, who)) = subject else {
        return Credit::Keep;
    };
    let mut object: Vec<&str> = Vec::new();
    for w in &toks[v + 1..] {
        object.push(w);
        if ends(w) || w.ends_with(',') {
            break;
        }
    }
    let telling_of = |words: &[&str]| -> Vec<String> {
        keywords(&words.join(" "))
            .into_iter()
            .filter(|w| {
                !PERSON_WORDS.contains(&w.as_str())
                    && !ASK_GLUE.contains(&w.as_str())
                    && !FILLER.contains(&w.as_str())
                    && !speakers.contains(w)
                    && !w.chars().all(|c| c.is_ascii_digit())
            })
            .collect()
    };
    let mut telling = telling_of(&object);
    if telling.len() < 2 {
        return Credit::Keep;
    }
    let who_words = keywords(&who);
    let saying = |telling: &[String], least: f32| {
        let mut said: Vec<(&Named, String, f32)> = Vec::new();
        for n in named {
            for s in sentences(&n.seg.text) {
                let k = keywords(&s);
                let hits = telling.iter().filter(|w| k.contains(w)).count();
                let part = hits as f32 / telling.len() as f32;
                if hits >= 2 && part >= least {
                    said.push((n, s, part));
                }
            }
        }
        said
    };
    let mut said = saying(&telling, 0.6);
    if said.is_empty() {
        // "a signing bonus to bridge the difference": the thing proposed, whole, before what it
        // is for.
        if let Some(to) = object.iter().position(|w| *w == "to") {
            let head = telling_of(&object[..to]);
            if head.len() >= 2 {
                said = saying(&head, 1.0);
                telling = head;
            }
        }
    }
    let Some((first, sentence, part)) = said.first() else {
        return Credit::Keep;
    };
    let by = |n: &Named| keywords(&n.name).iter().any(|w| who_words.contains(w));
    if by(first) {
        return Credit::Keep;
    }
    // "suggested adopting ...": the credited person's own "Let's adopt that", answering the turn that
    // said what, or "Let's adopt the one-day loop", is that proposal, whoever described the thing
    // (vc-d234r4-credit-M1). The same verb about another thing is not (vc-d234left-credit-M1).
    let action = object
        .first()
        .map(|w| clean(w))
        .filter(|w| w.ends_with("ing"));
    if let Some(action) = action {
        let end = toks[v + 1..]
            .iter()
            .position(|w| ends(w))
            .map_or(toks.len(), |i| v + 2 + i);
        let mut things = telling_of(&toks[v + 1..end]);
        // A shared "next week" names no thing.
        things.retain(|w| root(w) != root(&action) && !WHEN_WORDS.contains(&w.as_str()));
        things.sort();
        things.dedup();
        for (i, n) in named.iter().enumerate().filter(|(_, n)| by(n)) {
            let answers = i > 0 && said.iter().any(|(t, ..)| std::ptr::eq(*t, &named[i - 1]));
            for s in sentences(&n.seg.text) {
                let Some(rest) = proposed_object(&s, &action) else {
                    continue;
                };
                let k = keywords(&s);
                if (answers && points_back(&rest))
                    || things.iter().filter(|w| k.contains(w)).count() >= 2
                {
                    return Credit::Keep;
                }
            }
        }
    }
    // "Lena, I think you wanted to talk about ..." gives it to Lena; an ask ("Priya, can you send
    // ...?") gives the one asked nothing (VC vc-d230next-credit-M1).
    let to = said_words(sentence);
    if called_in(sentence, &said_words(&who)).is_some()
        && to.iter().any(|w| w == "you")
        && you_cues(&to).is_empty()
    {
        return Credit::Keep;
    }
    // The credited person may have told it first over two sentences of one turn, with someone else's
    // reply then repeating its words in one.
    let covers = |text: &str| {
        let k = keywords(text);
        telling.iter().filter(|w| k.contains(w)).count() as f32 / telling.len() as f32
    };
    if named
        .iter()
        .take_while(|n| !std::ptr::eq(*n, *first))
        .any(|n| by(n) && covers(&n.seg.text) >= *part)
    {
        return Credit::Keep;
    }
    let shown = format!("{}: {sentence}", first.name);
    // The credited person's "I'll ..." uses the thing; it proposes nothing.
    let commits = |s: &str| {
        let low = s.trim_start().to_lowercase();
        low.starts_with("i'll ") || low.starts_with("i will ")
    };
    if said
        .iter()
        .any(|(n, s, p)| by(n) && p >= part && !commits(s))
    {
        return Credit::Unsure(shown);
    }
    let verb = clean(toks[v]);
    let past = CREDIT_VERBS
        .iter()
        .find(|(c, _)| *c == verb)
        .map_or("proposed", |(_, p)| p);
    let mut out: Vec<String> = toks.iter().map(|w| w.to_string()).collect();
    let near = v == j + 1 || (v == j + 2 && CREDIT_ADVERBS.contains(&clean(toks[j + 1]).as_str()));
    if near {
        out[j] = toks[j].replacen(&who, &first.name, 1);
        if let Some(last) = out.last_mut() {
            let tag = format!("({who})");
            if last.starts_with(&tag) {
                *last = last.replacen(&tag, &format!("({})", first.name), 1);
            }
        }
    } else if toks[v - 1].ends_with(',') && verb.ends_with("ing") {
        out[v] = format!("and {} {past}", first.name);
    } else if clean(toks[v - 1]) == "and" {
        out[v] = format!("{} {past}", first.name);
    } else {
        return Credit::Unsure(shown);
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    Credit::Fix(format!("{indent}{}", out.join(" ")), shown)
}

/// Words that say when, as `keywords` gives them.
const WHEN_WORDS: &[&str] = &[
    "next",
    "last",
    "week",
    "month",
    "quarter",
    "year",
    "weekend",
    "today",
    "tomorrow",
    "tonight",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// What `sentence` proposes doing `action` ("adopting") to: the words after its verb, when the verb
/// comes right after "let's", "let us", "we should", "we could", "can we", "could we" or "why don't
/// we". None when it proposes no such thing.
fn proposed_object(sentence: &str, action: &str) -> Option<Vec<String>> {
    const CUES: &[&[&str]] = &[
        &["let's"],
        &["let", "us"],
        &["we", "should"],
        &["we", "could"],
        &["can", "we"],
        &["could", "we"],
        &["why", "don't", "we"],
    ];
    let words = said_words(sentence);
    CUES.iter().find_map(|cue| {
        words
            .windows(cue.len() + 1)
            .position(|w| w[..cue.len()] == **cue && root(&w[cue.len()]) == root(action))
            .map(|i| words[i + cue.len() + 1..].to_vec())
    })
}

/// "that", "this" or "it" as the whole of what is proposed ("adopt that from next week"), not as part
/// of it ("move that launch").
fn points_back(object: &[String]) -> bool {
    const THEN: &[&str] = &[
        "from", "then", "now", "too", "next", "starting", "for", "as", "and", "to", "in", "on",
    ];
    object
        .first()
        .is_some_and(|w| ["that", "this", "it"].contains(&w.as_str()))
        && object.get(1).is_none_or(|w| THEN.contains(&w.as_str()))
}

/// `fix_dollars` on each task line.
fn fix_dollar_lines(lines: &[String], named: &[Named]) -> (Vec<String>, Vec<String>) {
    let (text, changed) = fix_dollars(&lines.join("\n"), named);
    let out = if lines.is_empty() {
        Vec::new()
    } else {
        text.split('\n').map(str::to_string).collect()
    };
    (out, changed)
}

/// A word with its punctuation off, lower case.
fn bare_word(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// vc-dense-e73d7aa9-M1: "<speaker>'s <thing>" that the meeting only ever gave as "her <thing>" or
/// "his <thing>" says "the <thing>": the model guessed whose. The name stays when anyone said it with
/// the name or as "your", the named person said "my" or "our", or their name came up just before the
/// "her" or "his" (in that turn or the one before).
fn fix_possessive(line: &str, named: &[Named], speakers: &[String]) -> Option<String> {
    let mut out: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    let words: Vec<Vec<String>> = named
        .iter()
        .map(|n| n.seg.text.split_whitespace().map(bare_word).collect())
        .collect();
    let mut changed = false;
    for i in 0..out.len().saturating_sub(1) {
        let Some(name) = out[i]
            .strip_suffix("'s")
            .or_else(|| out[i].strip_suffix("\u{2019}s"))
        else {
            continue;
        };
        let key = keywords(name);
        if key.len() != 1 || !speakers.contains(&key[0]) {
            continue;
        }
        let (name, thing) = (name.to_lowercase(), bare_word(&out[i + 1]));
        let (theirs, with_name) = (format!("{name}'s"), format!("{name}\u{2019}s"));
        let (mut guessed, mut kept) = (false, false);
        for (t, turn) in words.iter().enumerate() {
            let by_name = keywords(&named[t].name).contains(&key[0]);
            for (at, pair) in turn.windows(2).enumerate() {
                if pair[1] != thing {
                    continue;
                }
                match pair[0].as_str() {
                    "her" | "his" => {
                        guessed = true;
                        let before = t.checked_sub(1).map(|p| words[p].as_slice());
                        let came_up = before
                            .into_iter()
                            .flatten()
                            .chain(&turn[..at])
                            .any(|w| *w == name);
                        kept |= !by_name && came_up;
                    }
                    "your" => kept = true,
                    "my" | "our" => kept |= by_name,
                    w => kept |= w == theirs || w == with_name,
                }
            }
        }
        if guessed && !kept {
            let first = out[..i].iter().all(|w| w == "-" || w.starts_with('['));
            out[i] = if first { "The" } else { "the" }.to_string();
            changed = true;
        }
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    changed.then(|| format!("{indent}{}", out.join(" ")))
}

/// vc-dense-e73d7aa9-M1: "<A> stated ... (<B>)" names two people for one remark. When one of B's turns
/// says it (60% of three or more telling words) and none of A's does, the line says B.
fn fix_report(line: &str, named: &[Named], speakers: &[String]) -> Option<String> {
    const SAID: &[&str] = &["stated", "said", "noted"];
    let body = line.trim_end().trim_end_matches('.').strip_suffix(')')?;
    let (body, tag) = body.rsplit_once('(')?;
    let tag = tag.trim();
    let toks: Vec<&str> = body.split_whitespace().collect();
    let v = toks
        .iter()
        .position(|w| SAID.contains(&bare_word(w).as_str()))?;
    let at = v.checked_sub(1)?;
    let who = toks[at].trim_matches(|c: char| !c.is_alphanumeric());
    let speaker = |w: &str| {
        let k = keywords(w);
        !k.is_empty() && k.iter().all(|x| speakers.contains(x))
    };
    let (who_k, tag_k) = (keywords(who), keywords(tag));
    if !speaker(who) || !speaker(tag) || who_k.iter().any(|w| tag_k.contains(w)) {
        return None;
    }
    // Only a one-word name is swapped: "Priya Shah said" stays.
    if at.checked_sub(1).is_some_and(|p| speaker(toks[p])) {
        return None;
    }
    let telling: Vec<String> = keywords(&toks[v + 1..].join(" "))
        .into_iter()
        .filter(|w| {
            !PERSON_WORDS.contains(&w.as_str())
                && !ASK_GLUE.contains(&w.as_str())
                && !FILLER.contains(&w.as_str())
                && !speakers.contains(w)
        })
        .collect();
    if telling.len() < 3 {
        return None;
    }
    let says = |of: &[String]| {
        named.iter().any(|n| {
            let k = keywords(&n.seg.text);
            keywords(&n.name).iter().any(|w| of.contains(w))
                && telling.iter().filter(|w| k.contains(w)).count() as f32 / telling.len() as f32
                    >= 0.6
        })
    };
    if !says(&tag_k) || says(&who_k) {
        return None;
    }
    // `who` is a slice of `line`: that place, not an earlier mention of the name.
    let who_at = who.as_ptr() as usize - line.as_ptr() as usize;
    Some(format!(
        "{}{tag}{}",
        &line[..who_at],
        &line[who_at + who.len()..]
    ))
}

/// Decision 157: each bullet outside the task list that credits a proposal to someone other than who
/// said it first gets the right name (`credit_of`), and so do a guessed possessive (`fix_possessive`)
/// and a report whose tag names another (`fix_report`). Returns the summary and an entry for each
/// change ("credit:") and each open case ("unsure credit:").
fn fix_credits(md: &str, named: &[Named]) -> (String, Vec<String>) {
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    let mut people = Vec::new();
    let mut in_tasks = false;
    let mut lines: Vec<String> = Vec::new();
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            in_tasks = trimmed
                .trim_start_matches('#')
                .trim()
                .eq_ignore_ascii_case("tasks");
        } else if !in_tasks && trimmed.starts_with("- ") {
            let mut line = line.to_string();
            for fix in [fix_report, fix_possessive] {
                if let Some(new) = fix(&line, named, &speakers) {
                    note(
                        &mut people,
                        format!("credit: {} -> {}", line.trim_start(), new.trim_start()),
                    );
                    line = new;
                }
            }
            let trimmed = line.trim_start();
            match credit_of(&line, named, &speakers) {
                Credit::Keep => {}
                Credit::Fix(new, said) => {
                    note(
                        &mut people,
                        format!(
                            "credit: {} -> {} (the meeting: {said})",
                            trimmed,
                            new.trim_start()
                        ),
                    );
                    lines.push(new);
                    continue;
                }
                Credit::Unsure(said) => note(
                    &mut people,
                    format!("unsure credit: {trimmed} (the meeting: {said})"),
                ),
            }
            lines.push(line);
            continue;
        }
        lines.push(line.to_string());
    }
    (lines.join("\n"), people)
}

/// Words after a number that give it a scale.
const SCALES: &[(&str, &str)] = &[
    ("thousand", "thousand"),
    ("k", "thousand"),
    ("grand", "thousand"),
    ("million", "million"),
    ("billion", "billion"),
];

/// Words after a number (or the word after that) that say it counts something, not money.
const COUNT_UNITS: &[&str] = &[
    "percent",
    "accounts",
    "account",
    "customers",
    "users",
    "people",
    "seats",
    "signups",
    "minutes",
    "hours",
    "days",
    "weeks",
    "months",
    "years",
    "roles",
    "hires",
    "tickets",
    "calls",
    "licences",
    "licenses",
    "employees",
    "members",
    "items",
    "units",
    "requests",
    "orders",
    "points",
];

/// How the meeting says number `num` (digits, commas taken off): the kinds of word after each time
/// it is said ("dollars", a scale, a count), other words not counted.
fn said_as(num: &str, named: &[Named]) -> Vec<&'static str> {
    let mut kinds: Vec<&'static str> = Vec::new();
    for n in named {
        let toks: Vec<&str> = n.seg.text.split_whitespace().collect();
        for (i, t) in toks.iter().enumerate() {
            let bare = t.trim_matches(|c: char| !c.is_alphanumeric());
            let digits = bare.trim_end_matches(['k', 'K']);
            if digits.replace(',', "") != num || digits.is_empty() {
                continue;
            }
            let word = |k: usize| {
                toks.get(k)
                    .map(|w| {
                        w.trim_matches(|c: char| !c.is_alphanumeric())
                            .to_lowercase()
                    })
                    .unwrap_or_default()
            };
            let (next, after) = (word(i + 1), word(i + 2));
            let kind =
                if t.starts_with('$') || ["dollars", "dollar", "bucks"].contains(&next.as_str()) {
                    "dollars"
                } else if bare.len() > digits.len() {
                    "thousand"
                } else if let Some((_, scale)) = SCALES.iter().find(|(w, _)| *w == next) {
                    *scale
                } else if t
                    .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '%')
                    .ends_with('%')
                    || COUNT_UNITS.contains(&next.as_str())
                    || COUNT_UNITS.contains(&after.as_str())
                {
                    "count"
                } else {
                    continue;
                };
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }
    kinds
}

/// VC vc-t7long2-L1: each figure of `md` written "$N" with no scale ("$140 base") says what the meeting
/// said of N. The meeting says N only in thousands (or millions): "N thousand". Only as a count ("2,400
/// active accounts"): "N". In dollars, with "dollars" after it here too: "$N". A figure with its scale
/// ("$60k", "$140,000", "$5 thousand") or one the meeting never says as written stays; one the meeting
/// says more than one way stays and is printed. Returns the text and an entry for each line changed
/// ("figure:") or printed ("unsure figure:").
pub fn fix_dollars(md: &str, named: &[Named]) -> (String, Vec<String>) {
    let mut changed = Vec::new();
    let mut lines = Vec::new();
    for line in md.lines() {
        let mut out = String::new();
        let mut unsure: Vec<String> = Vec::new();
        let mut rest = line;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            let tail = &rest[at + 1..];
            let len = tail
                .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.'))
                .unwrap_or(tail.len());
            let raw = tail[..len].trim_end_matches([',', '.']);
            if raw.is_empty() || !raw.starts_with(|c: char| c.is_ascii_digit()) {
                out.push('$');
                rest = tail;
                continue;
            }
            let after = &tail[raw.len()..];
            let glued = after.starts_with(|c: char| c.is_alphabetic());
            let next_word: String = after
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            let scaled = glued || SCALES.iter().any(|(w, _)| *w == next_word);
            let num = raw.replace(',', "");
            let kinds = if scaled {
                Vec::new()
            } else {
                said_as(&num, named)
            };
            match kinds.as_slice() {
                [] => {
                    out.push('$');
                    out.push_str(raw);
                }
                ["dollars"] if next_word == "dollars" || next_word == "dollar" => {
                    out.push('$');
                    out.push_str(raw);
                    let skip = after.len() - after.trim_start().len() + next_word.len();
                    rest = &after[skip..];
                    continue;
                }
                ["dollars"] => {
                    out.push('$');
                    out.push_str(raw);
                }
                ["count"] => out.push_str(raw),
                [scale] => {
                    out.push_str(raw);
                    out.push(' ');
                    out.push_str(scale);
                }
                _ => {
                    out.push('$');
                    out.push_str(raw);
                    unsure.push(format!("{raw} said as {}", kinds.join(" and ")));
                }
            }
            rest = after;
        }
        out.push_str(rest);
        if out != line {
            note(
                &mut changed,
                format!("figure: {} -> {}", line.trim(), out.trim()),
            );
        }
        for u in unsure {
            note(
                &mut changed,
                format!("unsure figure: {} ({u} in the meeting)", line.trim()),
            );
        }
        lines.push(out);
    }
    (lines.join("\n"), changed)
}

/// Words of an ask that say nothing about what is asked for: particles and the small words around a
/// verb ("write that up as a ticket"). The verb's own match does not count either (decision 151).
const ASK_GLUE: &[&str] = &[
    "up", "out", "over", "down", "off", "back", "as", "into", "onto", "about", "also", "too",
    "can", "could", "would", "should", "please",
];

/// The context of a task whose object the meeting said only as "that" or "this", though the task itself
/// names something else (VC vc-t7long-M1: "Mei, can you write that up as a ticket" became "write up the
/// small change as a ticket", from Mei's next line). Its context is the sentence before the ask, from
/// the same speaker line, as the meeting said it, with `CONTEXT_WORDS` content words or more.
///
/// Decision 151 (a): an uncertain match gives no context, since a wrong line is worse than none. So the
/// ask is a transcript sentence that:
/// - is to the owner: it names the owner before the verb ("Mei, can you ..."), or the owner says it of
///   themself ("I will ...", no "you" before the verb); an ask that names another person before the
///   verb is that person's, even when the speaker owns the task;
/// - has, from the task's verb on, a "that" or "this" object ("it" can point anywhere) and words all
///   (80%) in the task, 2 of them or more besides the verb that say something (not `ASK_GLUE`).
///
/// The best match must be one: when asks that match as well have other sentences before them, or the
/// sentence before is too short, or the task already has one of its own words (its subject is named),
/// there is no context.
fn asked_context(t: &Task, named: &[Named]) -> Option<String> {
    let clean = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let verb = clean(t.what.split_whitespace().next()?);
    let owner = keywords(&t.who);
    if verb.is_empty() || owner.is_empty() {
        return None;
    }
    let verb_words = keywords(&verb);
    let task_words = keywords(&t.what);
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    // Each ask that matches: how well, and its context (none when the sentence before can't be one).
    let mut found: Vec<(f32, Option<String>)> = Vec::new();
    for n in named {
        let by_owner = keywords(&n.name).iter().any(|w| owner.contains(w));
        let all = sentences(&n.seg.text);
        for k in 1..all.len() {
            let ask = &all[k];
            let toks: Vec<&str> = ask.split_whitespace().collect();
            let Some(at) = toks.iter().position(|w| clean(w) == verb) else {
                continue;
            };
            // Who is asked: the words before the verb.
            let lead = &toks[..at];
            let lead_names = names(&lead.join(" "));
            let called =
                |w: &str| w.ends_with(',') && w.chars().next().is_some_and(char::is_uppercase);
            let vocative: Vec<String> = lead
                .first()
                .filter(|w| called(w))
                .map(|w| keywords(w))
                .unwrap_or_default()
                .into_iter()
                .filter(|w| !NOT_NAMES.contains(&w.as_str()))
                .collect();
            let other = lead_names
                .iter()
                .filter(|w| speakers.contains(w))
                .chain(vocative.iter())
                .any(|w| !owner.contains(w));
            if other {
                continue;
            }
            let addressed = lead_names.iter().any(|w| owner.contains(w));
            let lead_words: Vec<String> = lead.iter().map(|w| clean(w)).collect();
            let first_person = lead_words.iter().any(|w| {
                ["i", "we"].contains(&w.as_str()) || w.starts_with("i'") || w.starts_with("we'")
            });
            let to_you = lead_words.iter().any(|w| w == "you");
            let own = by_owner && first_person && !to_you;
            if !addressed && !own {
                continue;
            }
            let rest = toks[at..].join(" ");
            if !pronoun_object(&rest) {
                continue;
            }
            let object = rest.split_whitespace().take(3).map(clean);
            if !object.clone().any(|w| w == "that" || w == "this")
                || object.clone().any(|w| w == "it")
            {
                continue;
            }
            let said: Vec<String> = keywords(&rest)
                .into_iter()
                .filter(|w| !PERSON_WORDS.contains(&w.as_str()))
                .collect();
            let have = share(&said, &task_words);
            let telling = said
                .iter()
                .filter(|w| {
                    task_words.contains(w)
                        && !verb_words.contains(w)
                        && !ASK_GLUE.contains(&w.as_str())
                        && !FILLER.contains(&w.as_str())
                })
                .count();
            if have < 0.8 || telling < 2 {
                continue;
            }
            let before = &all[k - 1];
            let content = content_words(before);
            let ask_words = keywords(ask);
            let subject_named = content
                .iter()
                .chain(names(before).iter())
                .any(|w| !ask_words.contains(w) && task_words.contains(w));
            let context =
                (content.len() >= CONTEXT_WORDS && !subject_named).then(|| before.clone());
            found.push((have, context));
        }
    }
    let top = found.iter().map(|f| f.0).fold(f32::MIN, f32::max);
    let mut best = found.into_iter().filter(|f| f.0 >= top).map(|f| f.1);
    let first = best.next()??;
    best.all(|c| c.as_deref() == Some(first.as_str()))
        .then_some(first)
}

/// How many transcript sentences with a named item or a figure have one the final summary `md` lacks,
/// and how many have any: a count for the notes file, to see how often the model drops a sentence's
/// subject (the dense meeting's EU line).
///
/// Decision 134: the sentences themselves, so the long gate names each one. For the evals' output
/// only: the app logs the count, never a sentence (they are the user's meeting words).
pub fn absent_sentences(md: &str, named: &[Named]) -> (Vec<String>, usize) {
    let mut figs: std::collections::BTreeSet<String> = figures(md).into_iter().collect();
    figs.extend(spoken_numbers(md).iter().map(u32::to_string));
    let words = keywords(md);
    let speakers: Vec<String> = named.iter().flat_map(|n| keywords(&n.name)).collect();
    let (mut absent, mut total) = (Vec::new(), 0);
    for n in named {
        for sentence in sentences(&n.seg.text) {
            // The first word starts the sentence: no name for its capital letter.
            let rest = sentence.split_once(' ').map_or("", |(_, r)| r);
            let named_items: Vec<String> = names(rest)
                .into_iter()
                .filter(|w| !NOT_NAMES.contains(&w.as_str()) && !speakers.contains(w))
                .collect();
            let said = said_figures(&sentence);
            if said.is_empty() && named_items.is_empty() {
                continue;
            }
            total += 1;
            if said.iter().any(|f| !figs.contains(f))
                || named_items.iter().any(|w| !words.contains(w))
            {
                absent.push(sentence);
            }
        }
    }
    (absent, total)
}

/// The most of the meeting's sentences the backstop adds to one summary (the orchestrator's A'; decision
/// 144 (a): sentences, not bullets, so a lead-in counts). A run that needs more fails the gate; the
/// cap is never raised.
pub const MAX_RESTORED: usize = 3;

/// Words that open a sentence that says nothing without the one before it ("That gives me the
/// weekend ...").
const OPENING_PRONOUNS: &[&str] = &[
    "that", "it", "this", "these", "those", "they", "he", "she", "there",
];

/// The orchestrator's A' (VC vc-t7long-M2, M3) with decision 144 (a): the sentences of the meeting
/// with a named item or a figure the summary `md` lacks (`absent_sentences`), in the order said, each
/// added under Other points as the meeting said it ("Name said: ..."). A sentence the summary covers by
/// then (an earlier one added its name) is not added. One that opens with a pronoun goes in with the
/// sentence before it from the same line (when the two are not too long together), in one bullet,
/// even if the summary covers that one: there it is only the context. The cap counts sentences, so
/// such a pair costs 2; when it does not fit, the sentence stays out (absent after) and a later one
/// that stands alone may take the slot. A lead-in the backstop added itself is not repeated: the
/// pronoun sentence joins its bullet. Returns the summary and the bullets added.
pub fn add_absent_sentences(md: &str, named: &[Named]) -> (String, Vec<String>) {
    let mut out = md.to_string();
    let mut bullets: Vec<(String, Vec<String>)> = Vec::new();
    let mut used = 0;
    let mut tried: Vec<String> = Vec::new();
    while used < MAX_RESTORED {
        let (absent, _) = absent_sentences(&out, named);
        let Some(want) = absent.into_iter().find(|s| !tried.contains(s)) else {
            break;
        };
        tried.push(want.clone());
        let Some((who, lead)) = speaker_and_lead_in(&want, named) else {
            continue;
        };
        match lead {
            Some(l) => {
                let joined = bullets
                    .iter_mut()
                    .find(|(w, said)| *w == who && said.last() == Some(&l));
                match joined {
                    Some((_, said)) if used < MAX_RESTORED => {
                        said.push(want);
                        used += 1;
                    }
                    None if used + 2 <= MAX_RESTORED => {
                        bullets.push((who, vec![l, want]));
                        used += 2;
                    }
                    _ => continue,
                }
            }
            None => {
                bullets.push((who, vec![want]));
                used += 1;
            }
        }
        out = put_under_other_points(
            md,
            bullets
                .iter()
                .map(|b| format!("- {}", said_line(b)))
                .collect(),
        );
    }
    (out, bullets.iter().map(said_line).collect())
}

/// A backstop bullet's text: "Name said: " and its sentences.
fn said_line((who, said): &(String, Vec<String>)) -> String {
    format!("{who} said: {}", said.join(" "))
}

/// The speaker of `want`, a sentence of the meeting, and its lead-in: the sentence before it from the
/// same line when it opens with a pronoun (see `OPENING_PRONOUNS`) and the two are under
/// `FIGURE_PAIR_CHARS`.
fn speaker_and_lead_in(want: &str, named: &[Named]) -> Option<(String, Option<String>)> {
    let first = want
        .split_whitespace()
        .next()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .unwrap_or_default();
    for n in named {
        let all = sentences(&n.seg.text);
        let Some(k) = all.iter().position(|s| s == want) else {
            continue;
        };
        let lead = k.checked_sub(1).map(|p| all[p].clone()).filter(|b| {
            OPENING_PRONOUNS.contains(&first.as_str())
                && b.chars().count() + want.chars().count() < FIGURE_PAIR_CHARS
        });
        return Some((n.name.clone(), lead));
    }
    None
}

/// The most characters a sentence and the one before it make together when they are added as a pair.
const FIGURE_PAIR_CHARS: usize = 450;

/// `sentence` cut to `FIGURE_SENTENCE_CHARS` at word boundaries, around the first of the figures
/// `wanted` (VB TH-L2: a figure at the end of a long sentence is the one that is missing); from its
/// start when none of them is found as digits.
fn short_sentence(sentence: &str, wanted: &[String]) -> String {
    let chars: Vec<char> = sentence.chars().collect();
    if chars.len() <= FIGURE_SENTENCE_CHARS {
        return sentence.to_string();
    }
    let mut at = 0;
    let mut pos = 0;
    for tok in sentence.split_inclusive(char::is_whitespace) {
        if numbers(tok).iter().any(|n| wanted.contains(n)) {
            at = pos;
            break;
        }
        pos += tok.chars().count();
    }
    let start = at.saturating_sub(FIGURE_SENTENCE_CHARS / 2);
    let end = (start + FIGURE_SENTENCE_CHARS).min(chars.len());
    let start = end.saturating_sub(FIGURE_SENTENCE_CHARS);
    // On word boundaries: a part word at either end is left out.
    let start = if start == 0 {
        0
    } else {
        (start..end)
            .find(|i| chars[*i - 1].is_whitespace())
            .unwrap_or(start)
    };
    let end = if end == chars.len() {
        end
    } else {
        (start..end)
            .rev()
            .find(|i| chars[*i].is_whitespace())
            .unwrap_or(end)
    };
    let body: String = chars[start..end].iter().collect();
    format!(
        "{}{}{}",
        if start > 0 { "… " } else { "" },
        body.trim(),
        if end < chars.len() { " …" } else { "" }
    )
}

/// The task list for the final request.
fn tasks_block(tasks: &[Task]) -> String {
    if tasks.is_empty() {
        return "(none)".to_string();
    }
    tasks
        .iter()
        .map(|t| format!("- {}", t.show()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The merged list as given, then every task the summary lists that is not in it: a task is
/// never dropped (decision 34). A listed task without a date takes the date the summary gives
/// the same task (decision 38: the model decides, the code never invents one).
fn final_tasks(mut list: Vec<Task>, md: &str) -> Vec<Task> {
    let held = list.len();
    for b in parse_tasks(md) {
        // Decision 134 (d): a request-only note is never a task's words, and a held task's start cut
        // off (a cut list copied, or a task the model cut short) is no task of its own: the whole
        // one is held.
        let b = without_more_notes(&b);
        let Some(t) = Task::from_bullet(&b) else {
            continue;
        };
        if list[..held].iter().any(|o| cut_start(&t, o)) {
            continue;
        }
        match list.iter_mut().find(|o| o.same(&t, SAME_AS_LISTED)) {
            // A held task keeps its own dates: a date only the model's list gives is taken only by
            // a task without one (decision 38), with any dates the bullet lists (d211).
            Some(o) => {
                if o.when.is_none() {
                    o.when = t.when;
                    o.earlier = t.earlier;
                }
            }
            None => list.push(t),
        }
    }
    list
}

/// Day and date words: weekdays, months, today and the like, and ordinals ("14th").
fn date_words(text: &str) -> Vec<String> {
    const DAYS: &[&str] = &[
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "today",
        "tonight",
        "tomorrow",
        "week",
        "month",
        "eod",
        "january",
        "february",
        "march",
        "april",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            DAYS.contains(w)
                || (w.len() > 2
                    && w.chars().next().is_some_and(|c| c.is_ascii_digit())
                    && ["st", "nd", "rd", "th"].iter().any(|s| w.ends_with(*s)))
        })
        .map(str::to_string)
        .collect()
}

/// The verbs of "<Name> said (that) she will ...".
const REPORTED_SAYS: &[&str] = &["said", "says", "stated", "noted", "confirmed", "mentioned"];

/// How many words of `words` (lower case, after a verb of `REPORTED_SAYS`) say "(that) he / she / they
/// will", when a promise follows them: not "will not".
fn reported_will(words: &[&str]) -> Option<usize> {
    let words = match words {
        ["that", rest @ ..] => (1, rest),
        rest => (0, rest),
    };
    let (that, rest) = words;
    match rest {
        ["he" | "she" | "they", "will", next, ..] if !["not", "never", "no"].contains(next) => {
            Some(that + 2)
        }
        ["he'll" | "she'll" | "they'll", ..] => Some(that + 1),
        _ => None,
    }
}

/// Words that start a noun phrase (a determiner or a quantifier): after "agreed to" or "going to" they
/// make "to" a preposition.
const DETERMINERS: &[&str] = &[
    "this", "the", "that", "a", "an", "his", "her", "their", "our", "its", "these", "those", "my",
    "your", "some", "each", "every", "all", "both", "any", "no", "several", "many", "few", "more",
    "most", "other", "another", "one", "two", "three", "four", "five", "six", "seven", "eight",
    "nine", "ten", "eleven", "twelve", "twenty", "thirty", "hundred",
];

/// Whether `word` (lower case, as `promises` reads it) starts a noun phrase: a determiner, a quantifier,
/// a number ("3 hires") or a possessive name ("Dana's plan").
fn noun_start(word: &str) -> bool {
    DETERMINERS.contains(&word)
        || word.chars().next().is_some_and(|c| c.is_ascii_digit())
        || word.ends_with("'s")
}

/// What a body line says a speaker will do (decision 38): "<speaker> will …", "<speaker> is going
/// to …" or "<speaker> is booking …", each up to the end of its sentence. Not "will not …".
/// Also "<speaker> agreed / offered / volunteered to …", and a first-person "I'll …" / "I will …"
/// / "I'm going to …" line the summary attributes to one speaker with a closing "(Name)": both
/// seen on the model with the task left out of the list (window 3, app-check 18b's hiring-sync).
fn promises(line: &str, speakers: &[String]) -> Vec<Task> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let low: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
                .to_lowercase()
                .replace('\u{2019}', "'")
        })
        .collect();
    let mut out = Vec::new();
    for who in speakers {
        let name: Vec<String> = who.split_whitespace().map(str::to_lowercase).collect();
        let n = name.len();
        if n == 0 {
            continue;
        }
        for i in 0..low.len().saturating_sub(n) {
            if low[i..i + n] != name[..] {
                continue;
            }
            let rest: Vec<&str> = low[i + n..].iter().map(String::as_str).collect();
            let (skip, to) = match rest.as_slice() {
                ["will", next, ..] if !["not", "never", "no"].contains(next) => (1, false),
                ["is", "going", "to", ..] => (3, true),
                ["is", "booking", ..] => (1, false),
                // Seen on the model (hiring-sync, app-check 18b): "Alex agreed to draft the
                // offer letter", with no task listed.
                ["agreed" | "offered" | "volunteered", "to", ..] => (2, true),
                // Seen on the model (re-smoke on 6a9e382a): "Sam stated that he will get two
                // contractor quotes by next Wednesday", with the task listed without its day.
                [say, more @ ..] if REPORTED_SAYS.contains(say) => match reported_will(more) {
                    Some(k) => (k + 1, false),
                    None => continue,
                },
                _ => continue,
            };
            // "agreed to this cut", "is going to the offsite": "to" is no start of a verb there.
            if to && rest.get(skip).is_some_and(|w| noun_start(w)) {
                continue;
            }
            if let Some(t) = Task::new(who, &promise_text(&words[i + n + skip..]), None) {
                out.push(t);
            }
        }
    }
    // A first-person line the summary attributes to one speaker: "I'll draft the offer letter at
    // 140 base plus the signing bonus (Alex)", also seen on the model (hiring-sync).
    if let Some(who) = attributed(line, speakers) {
        out.extend(first_person(line, &who));
    }
    out
}

/// The first "I'll / I will / I'm going to …" promise in `text`, as `who`'s task (not "I will not"),
/// or "I agreed / offered / volunteered to …" (vc-ai-stime-L1).
fn first_person(text: &str, who: &str) -> Option<Task> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let low: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
                .to_lowercase()
                .replace('\u{2019}', "'")
        })
        .collect();
    for i in 0..low.len() {
        let rest: Vec<&str> = low[i..].iter().map(String::as_str).collect();
        let (skip, to) = match rest.as_slice() {
            ["i'll", ..] => (1, false),
            ["i", "will", next, ..] if !["not", "never", "no"].contains(next) => (2, false),
            ["i'm", "going", "to", ..] => (3, true),
            ["i", "am", "going", "to", ..] => (4, true),
            ["i", "agreed" | "offered" | "volunteered", "to", ..] => (3, true),
            _ => continue,
        };
        if to && rest.get(skip).is_some_and(|w| noun_start(w)) {
            continue;
        }
        return Task::new(who, &promise_text(&words[i + skip..]), None);
    }
    None
}

/// What a promise says, up to the end of its sentence, without a closing "(Name)" attribution.
fn promise_text(words: &[&str]) -> String {
    let mut what = Vec::new();
    for w in words {
        if w.starts_with('(') {
            break;
        }
        what.push(*w);
        if w.ends_with(['.', ';', '!', '?']) {
            break;
        }
    }
    what.join(" ")
}

/// The one speaker a summary line is attributed to, when it ends "(Name)" or "(Name).".
fn attributed(line: &str, speakers: &[String]) -> Option<String> {
    let t = line.trim_end().trim_end_matches('.');
    let inner = t.strip_suffix(')')?.rsplit_once('(')?.1.trim();
    speakers
        .iter()
        .find(|s| s.eq_ignore_ascii_case(inner))
        .cloned()
}

/// Body lines (under the user's headings, Other points, or the topics of a summary without
/// notes) that say a speaker will do something the task list lacks, or give a day or date the
/// matching task lacks (decision 38).
fn task_gaps(md: &str, tasks: &[Task], speakers: &[String], tail: &[String]) -> Vec<String> {
    let mut gaps = Vec::new();
    let mut body = true;
    // The tail transcript's lines (planner #52): a speaker's own "I'll …" there is a promise too.
    for l in tail {
        if tail_promises(l, speakers)
            .iter()
            .any(|said| lacks(tasks, said))
        {
            gaps.push(l.trim().to_string());
        }
    }
    for l in md.lines() {
        if let Some(h) = heading_text(l) {
            let h = norm(h);
            body = !(h.starts_with("important moments")
                || h.starts_with("decisions")
                || is_tasks_heading(l));
            continue;
        }
        if !body {
            continue;
        }
        if promises(l, speakers).iter().any(|said| lacks(tasks, said)) {
            gaps.push(l.trim().to_string());
        }
    }
    gaps
}

/// The promises in the summary's body ("Mei will fix it by Thursday") that no task covers, each as the
/// task its own sentence says (owner and wording as written there: never new content, and none for a
/// sentence without a named speaker as its owner). The same body lines `task_gaps` reads, and the
/// fact lines the chunk notes gave (grounded in the transcript).
fn promised_tasks(
    md: &str,
    tasks: &[Task],
    speakers: &[String],
    facts: &[String],
    notes: &[String],
    said: &Said,
    named: &[Named],
) -> Vec<Task> {
    let have = final_tasks(tasks.to_vec(), md);
    let mut out: Vec<Task> = Vec::new();
    let mut body = true;
    // The fact lines first (CoS ruling after the dense 6-run): "Alex will ask legal about the EU terms"
    // sat in a fact, which is added to the summary after this copy step, and was never read.
    // The chunk notes' Discussion lines next (CoS ruling after the 6a39ee59 gate: "Alex will ask legal
    // about the EU terms this week" was only a Discussion line in one run): a line the meeting did not
    // say is no promise.
    // A Discussion line is a model paraphrase, so its owner is checked against the transcript too (VB
    // TJ-L1): `owner_said`, and no question or reported request (`reported`).
    let fact_lines: Vec<String> = facts.iter().map(|f| format!("- {f}")).collect();
    let note_lines: Vec<String> = notes
        .iter()
        .filter(|b| said.grounds(b))
        .map(|b| format!("- {b}"))
        .collect();
    let lines = fact_lines
        .iter()
        .map(|l| (l.as_str(), false))
        .chain(note_lines.iter().map(|l| (l.as_str(), true)))
        .chain(md.lines().map(|l| (l, false)));
    for (l, from_notes) in lines {
        if let Some(h) = heading_text(l) {
            let h = norm(h);
            body = !(h.starts_with("important moments")
                || h.starts_with("decisions")
                || is_tasks_heading(l));
            continue;
        }
        if !body {
            continue;
        }
        for promise in promises(l, speakers) {
            // A question or a state ("will be out") is no promise (VB TA2-L2).
            if promise.what.ends_with('?') || promise.what.starts_with("be ") {
                continue;
            }
            if from_notes
                && (reported(l, &promise.who, &promise.what)
                    || !owner_said(&promise.who, &promise.what, named))
            {
                continue;
            }
            // "Kim mentioned that they will raise prices" may report someone else's promise (VB
            // TM-M1): from any line, the owner must have said it of themselves or been named before
            // its verb in the meeting.
            if says_of(l, &promise.who) && !owner_said(&promise.who, &promise.what, named) {
                continue;
            }
            let what = copy_text(&promise.what, speakers);
            let Some(task) = Task::new(&promise.who, &what, None) else {
                continue;
            };
            // Only a promise no listed task is about: a listed one with another date is that task
            // (VB TA2-L1). It is that task only when one says all the words of the other: "ask legal
            // about the EU terms" is not a listed "email Marta Kovacs ... to ask about the EU terms".
            // A listed task with fewer words ("update the guide", "write that up") is copied over, so
            // it takes the promise's wording (`add_copied`).
            let mut covered = false;
            let mut fuller = false;
            for t in have.iter().filter(|t| t.same(&task, SAME_AS_LISTED)) {
                if holds(&task, t) {
                    covered = true;
                    fuller = false;
                    break;
                }
                if holds(t, &task) {
                    covered = true;
                    fuller = fuller || adopts(t, &task);
                }
            }
            if covered && !fuller {
                continue;
            }
            // The same promise copied before (a fact line is read first): the fuller wording stays, so
            // a date the body line says is kept (VB TG-L1).
            match out.iter_mut().find(|t| t.same(&task, SAME_AS_LISTED)) {
                Some(old) => {
                    if task.what.len() > old.what.len() {
                        old.what = task.what;
                    }
                }
                None => out.push(task),
            }
        }
    }
    out
}

/// Whether `line` has `who`'s first name right before a verb of `REPORTED_SAYS` ("Kim said that she
/// will ...").
fn says_of(line: &str, who: &str) -> bool {
    let first = who.split_whitespace().next().unwrap_or("").to_lowercase();
    let toks: Vec<String> = line
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect();
    toks.windows(2)
        .any(|w| w[0] == first && REPORTED_SAYS.contains(&w[1].as_str()))
}

/// Whether `line` names `who` after a word that reports a question or a request ("Kim asked whether Mei
/// will send the deck"): that is no promise of `who`. The mention read is the one right before the
/// promise `what`, and only its own sentence's words since any earlier mention of `who` count: in "Kim
/// asked Alex to review it. Alex agreed to send it Friday." the promise is Alex's own (VB TJ-L6).
fn reported(line: &str, who: &str, what: &str) -> bool {
    const REPORTING: &[&str] = &[
        "whether", "if", "asked", "asks", "wonder", "wonders", "wondered", "know", "unless",
    ];
    let first = who.split_whitespace().next().unwrap_or("").to_lowercase();
    let lower = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    // Each word's tokens, the last one marked when its word ends a sentence.
    let mut toks: Vec<String> = Vec::new();
    let mut ends: Vec<bool> = Vec::new();
    for w in line.split_whitespace() {
        let parts = lower(w);
        let count = parts.len();
        for (k, p) in parts.into_iter().enumerate() {
            toks.push(p);
            ends.push(k + 1 == count && w.ends_with(['.', '!', '?', ';']));
        }
    }
    let mentions: Vec<usize> = (0..toks.len()).filter(|&i| toks[i] == first).collect();
    let Some(&earliest) = mentions.first() else {
        return false;
    };
    // Where the promise's words start after a mention, and the last mention before them.
    let said = lower(what);
    let starts = |p: usize| !said.is_empty() && toks[p..].starts_with(&said);
    let at = (earliest + 1..toks.len()).find(|&p| starts(p));
    let i = at
        .and_then(|p| mentions.iter().rev().find(|&&m| m < p).copied())
        .unwrap_or(earliest);
    let start = (0..i)
        .rev()
        .find(|&k| ends[k] || toks[k] == first)
        .map_or(0, |k| k + 1);
    toks[start..i]
        .iter()
        .any(|t| REPORTING.contains(&t.as_str()))
}

/// Whether the meeting has a sentence that says `what` (half its words) with `who` as the one who does
/// it: `who` says it of themselves ("I will ..."), or the sentence asks `who` before its verb ("Alex,
/// can you ask legal ..."). "Nina will email Alex" is not "I will email Nina", said by Alex.
fn owner_said(who: &str, what: &str, named: &[Named]) -> bool {
    const SELF: &[&str] = &["i", "i'll", "i'm", "i've", "i'd", "we'll"];
    const ASKERS: &[&str] = &["ask", "asks", "asked", "can", "could"];
    const LEADS: &[&str] = &["okay", "ok", "so", "hey", "and", "now", "right", "well"];
    let want = keywords(what);
    let Some(verb) = want.first() else {
        return false;
    };
    let first = who.split_whitespace().next().unwrap_or("").to_lowercase();
    let toks = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
            .filter(|t| !t.is_empty())
            .map(|t| t.to_lowercase().replace('\u{2019}', "'"))
            .collect()
    };
    named.iter().any(|n| {
        sentences(&n.seg.text).iter().any(|sentence| {
            if share(&want, &keywords(sentence)) < 0.5 {
                return false;
            }
            let t = toks(sentence);
            // Said of themselves: "I'll ...", and "let me", "I'd", "my action", "we'll" (VB TJ-L5).
            let pair = |a: &str, b: &str| t.windows(2).any(|p| p[0] == a && p[1] == b);
            let myself = n.name.to_lowercase().split_whitespace().next() == Some(first.as_str())
                && (t.iter().any(|w| SELF.contains(&w.as_str()))
                    || pair("let", "me")
                    || pair("my", "action"));
            let verb_at = t.iter().position(|w| keywords(w).contains(verb));
            // The one asked (VB TJ-L7): named as the sentence's vocative ("Alex, can you ...", also
            // after an opening "okay" or the like) or right after an ask ("ask / asked / can Alex"),
            // before the verb. Any other mention ("Alex sent the draft late, so I will fix it") is not.
            let raw: Vec<String> = sentence
                .split_whitespace()
                .take(2)
                .map(|w| {
                    w.trim_start_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase()
                })
                .collect();
            let vocative = format!("{first},");
            let called = match raw.as_slice() {
                [w, ..] if *w == vocative => Some(0),
                [lead, w] if *w == vocative && LEADS.contains(&lead.trim_end_matches(',')) => {
                    Some(1)
                }
                _ => None,
            };
            let before = t.iter().enumerate().any(|(i, w)| {
                *w == first
                    && verb_at.is_none_or(|v| i < v)
                    && (called == Some(i) || (i > 0 && ASKERS.contains(&t[i - 1].as_str())))
            });
            myself || before
        })
    })
}

/// A promise's text as the copied task has it: cut where another speaker's promise starts in the same
/// sentence ("..., and Priya will review it"), without the "and" or comma left dangling (VB TA2-M2).
fn copy_text(what: &str, speakers: &[String]) -> String {
    let words: Vec<&str> = what.split_whitespace().collect();
    let low: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let mut end = words.len();
    'cut: for j in 1..words.len() {
        for who in speakers {
            let name: Vec<String> = who.split_whitespace().map(str::to_lowercase).collect();
            let n = name.len();
            if n == 0 || j + n >= low.len() || low[j..j + n] != name[..] {
                continue;
            }
            let rest: Vec<&str> = low[j + n..].iter().map(String::as_str).collect();
            if matches!(
                rest.as_slice(),
                ["will", ..]
                    | ["is", "going", "to", ..]
                    | ["is", "booking", ..]
                    | ["agreed" | "offered" | "volunteered", "to", ..]
            ) {
                end = j;
                break 'cut;
            }
        }
    }
    let mut kept: Vec<&str> = words[..end].to_vec();
    while kept.last().is_some_and(|w| {
        ["and", "but", "while", "so", "then", "or"].contains(
            &w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
                .as_str(),
        )
    }) {
        kept.pop();
    }
    kept.join(" ").trim_end_matches([',', ';', ':']).to_string()
}

/// Number words and what they say, for a figure said aloud ("eleven", "half").
const NUMBER_WORDS: &[(&str, u32)] = &[
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
    ("eighteen", 18),
    ("nineteen", 19),
    ("twenty", 20),
    ("thirty", 30),
    ("forty", 40),
    ("fifty", 50),
    ("sixty", 60),
    ("seventy", 70),
    ("eighty", 80),
    ("ninety", 90),
    ("hundred", 100),
    ("half", 50),
];

/// The days of a month said as words, first to thirty-first.
const ORDINALS: [&str; 31] = [
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
    "twenty-first",
    "twenty-second",
    "twenty-third",
    "twenty-fourth",
    "twenty-fifth",
    "twenty-sixth",
    "twenty-seventh",
    "twenty-eighth",
    "twenty-ninth",
    "thirtieth",
    "thirty-first",
];

/// The months, each as written out and abbreviated.
const MONTHS: [(&str, &str); 12] = [
    ("january", "jan"),
    ("february", "feb"),
    ("march", "mar"),
    ("april", "apr"),
    ("may", "may"),
    ("june", "jun"),
    ("july", "jul"),
    ("august", "aug"),
    ("september", "sep"),
    ("october", "oct"),
    ("november", "nov"),
    ("december", "dec"),
];

/// Words before a time or date that go with it ("at 3:30", "on March 14").
const BEFORE_WHEN: &[&str] = &[
    "at", "around", "by", "from", "until", "before", "after", "on", "about", "of",
];

/// Words after a figure that go with it ("25 thousand", "3:30 pm").
const AFTER_FIGURE: &[&str] = &[
    "percent", "thousand", "million", "billion", "dollars", "dollar", "k", "pm", "am", "p.m", "a.m",
];

/// The numbers said in words in `text`, in the order they come ("twenty-five" and "twenty five" are
/// 25 as well as 20 and 5; "sixth" is 6; "half" is 50).
pub fn spoken_numbers(text: &str) -> Vec<u32> {
    let toks: Vec<String> = text
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let word = |w: &str| NUMBER_WORDS.iter().find(|(n, _)| *n == w).map(|(_, v)| *v);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if let Some(k) = ORDINALS.iter().position(|o| *o == t.as_str()) {
            out.push(k as u32 + 1);
            continue;
        }
        let parts: Vec<Option<u32>> = t.split('-').map(word).collect();
        if parts.iter().any(Option::is_none) {
            continue;
        }
        let vals: Vec<u32> = parts.into_iter().flatten().collect();
        out.extend(&vals);
        if vals.len() > 1 {
            out.push(vals.iter().sum());
        } else if let [v] = vals.as_slice() {
            if *v >= 20 && *v < 100 && v % 10 == 0 {
                if let Some(next) = toks.get(i + 1).and_then(|n| word(n)).filter(|n| *n < 10) {
                    out.push(v + next);
                }
            }
        }
    }
    out
}

/// The numbers of `text` in the order they are said: a figure written in digits, a number word, -2 for
/// "oh" and -3 for "o'clock", and -1 for any other word.
fn number_seq(text: &str) -> Vec<i32> {
    text.split_whitespace()
        .map(|t| {
            let c = t
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_lowercase();
            if let Ok(v) = c.parse::<u32>() {
                return v as i32;
            }
            match c.as_str() {
                "oh" => -2,
                "o'clock" | "oclock" => -3,
                w => NUMBER_WORDS
                    .iter()
                    .find(|(n, _)| *n == w)
                    .map_or(-1, |(_, v)| *v as i32),
            }
        })
        .collect()
}

/// Whether the numbers `seq` say the time `parts` (hours, minutes): "3 30", "three thirty", "ten oh
/// two", "nine forty five" or "three o'clock". Two numbers far apart on a line are not a time.
fn said_as_time(seq: &[i32], parts: &[u32]) -> bool {
    let [h, m] = parts else {
        return false;
    };
    let (h, m) = (*h as i32, *m as i32);
    (0..seq.len()).any(|i| {
        if seq[i] != h {
            return false;
        }
        match &seq[i + 1..] {
            [-3, ..] => m == 0,
            [-2, x, ..] => *x == m,
            [x, y, ..] => {
                *x == m
                    || ((20..100).contains(x) && x % 10 == 0 && (1..10).contains(y) && x + y == m)
            }
            [x] => *x == m,
            [] => false,
        }
    })
}

/// `figs` and the numbers said in words in `text` ("eleven" is 11), so a sentence that writes 11 is
/// grounded in a line that says it in words.
fn with_spoken(mut figs: Vec<String>, text: &str) -> Vec<String> {
    figs.extend(spoken_numbers(text).iter().map(u32::to_string));
    figs
}

/// What the meeting said, as a summary's times, dates and figures are checked against it.
struct Support {
    /// Each transcript or notes line: lower case, with the whole numbers in it (digits, and numbers
    /// said in words).
    lines: Vec<(String, Vec<u32>, Vec<i32>)>,
    /// Every figure in them, as `figures` reads it, and the numbers said in words.
    figures: std::collections::BTreeSet<String>,
}

impl Support {
    fn new(named: &[Named], notes: &str) -> Support {
        let mut lines = Vec::new();
        let mut figs = std::collections::BTreeSet::new();
        for t in named
            .iter()
            .map(|n| n.seg.text.as_str())
            .chain(notes.lines())
        {
            let mut nums: Vec<u32> = t
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|d| d.parse().ok())
                .collect();
            let spoken = spoken_numbers(t);
            figs.extend(figures(t));
            figs.extend(spoken.iter().map(u32::to_string));
            nums.extend(spoken);
            lines.push((t.to_lowercase(), nums, number_seq(t)));
        }
        Support {
            lines,
            figures: figs,
        }
    }

    /// Whether the meeting said `item`: a time as written, or both its numbers in one line; a date
    /// as its month and its day in one line; a figure as one of the figures said.
    fn has(&self, item: &Item) -> bool {
        match item {
            Item::Time(t) => {
                let parts: Vec<u32> = t.split(':').filter_map(|d| d.parse().ok()).collect();
                self.lines
                    .iter()
                    .any(|(l, _, seq)| l.contains(t.as_str()) || said_as_time(seq, &parts))
            }
            Item::Date(m, d) => {
                let (full, short) = MONTHS[*m];
                self.lines.iter().any(|(l, nums, _)| {
                    nums.contains(d)
                        && l.split(|c: char| !c.is_alphanumeric())
                            .any(|w| w == full || w == short || (short == "sep" && w == "sept"))
                })
            }
            Item::Figure(f) => f.iter().all(|x| self.figures.contains(x)),
        }
    }
}

/// A time, a date or a figure in a sentence.
enum Item {
    Time(String),
    /// A month (an index into `MONTHS`) and a day.
    Date(usize, u32),
    Figure(Vec<String>),
}

/// An item and the words it takes in its sentence (token indices, `from` up to `to`, counting the
/// "at" before it and the "pm" or "thousand" after it).
struct Span {
    from: usize,
    to: usize,
    item: Item,
}

/// A word without the punctuation around it.
fn core(t: &str) -> &str {
    t.trim_matches(|c: char| !c.is_alphanumeric())
}

/// Whether `c` is a clock time: `h:mm`, `hh:mm` or `mm:ss`, and `:ss` more.
fn is_clock(c: &str) -> bool {
    let parts: Vec<&str> = c.split(':').collect();
    (parts.len() == 2 || parts.len() == 3)
        && !parts[0].is_empty()
        && parts[0].len() <= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && parts[1..].iter().all(|p| p.len() == 2)
}

/// The month `c` names, as an index into `MONTHS`.
fn month_of(c: &str) -> Option<usize> {
    let l = c.to_lowercase();
    // The verb ("5 may attend") is not the month: only "May" with a capital is.
    if l == "may" && !c.starts_with(char::is_uppercase) {
        return None;
    }
    MONTHS
        .iter()
        .position(|(full, short)| l == *full || l == *short || (*short == "sep" && l == "sept"))
}

/// The day of the month `c` is ("14", "3rd").
fn day_of(c: &str) -> Option<u32> {
    let digits: String = c.chars().take_while(char::is_ascii_digit).collect();
    let rest = &c[digits.len()..];
    let d: u32 = digits.parse().ok()?;
    ((1..=31).contains(&d) && (rest.is_empty() || ["st", "nd", "rd", "th"].contains(&rest)))
        .then_some(d)
}

/// The times, dates and figures in a sentence's words (a bracketed moment stamp and a list number are
/// none of them).
fn spans(toks: &[&str]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t.starts_with('[') {
            i += 1;
            continue;
        }
        let c = core(t);
        let from = if i > 0 && BEFORE_WHEN.contains(&core(toks[i - 1]).to_lowercase().as_str()) {
            i - 1
        } else {
            i
        };
        if is_clock(c) {
            let mut to = i + 1;
            while toks
                .get(to)
                .is_some_and(|n| AFTER_FIGURE.contains(&core(n).to_lowercase().as_str()))
            {
                to += 1;
            }
            out.push(Span {
                from,
                to,
                item: Item::Time(c.to_string()),
            });
            i = to;
            continue;
        }
        if let (Some(m), Some(d)) = (month_of(c), toks.get(i + 1).and_then(|n| day_of(core(n)))) {
            out.push(Span {
                from,
                to: i + 2,
                item: Item::Date(m, d),
            });
            i += 2;
            continue;
        }
        if let (Some(d), Some(m)) = (day_of(c), toks.get(i + 1).and_then(|n| month_of(core(n)))) {
            out.push(Span {
                from,
                to: i + 2,
                item: Item::Date(m, d),
            });
            i += 2;
            continue;
        }
        let list_number =
            i == 0 && t.ends_with(['.', ')']) && c.chars().all(|ch| ch.is_ascii_digit());
        if !list_number && c.chars().any(|ch| ch.is_ascii_digit()) {
            let figs = numbers(c);
            if !figs.is_empty() {
                let mut to = i + 1;
                while toks
                    .get(to)
                    .is_some_and(|n| AFTER_FIGURE.contains(&core(n).to_lowercase().as_str()))
                {
                    to += 1;
                }
                out.push(Span {
                    from,
                    to,
                    item: Item::Figure(figs),
                });
                i = to;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The most times the model is asked to put one sentence right, and in all for one summary.
const FIGURE_ASKS: usize = 2;
const MAX_FIGURE_ASKS: usize = 24;

/// The ask for one sentence with an item the meeting never said.
const FIGURE_ASK: &str = "One line of the summary has details that are not in the transcript. \
    Write that one line again with only what the transcript says. Reply with the corrected line alone, \
    or the single word REMOVE if nothing in it was said.";

/// What the check did, for the log.
#[derive(Default)]
struct FigureCounts {
    asked: usize,
    /// How many times the model was asked in all (up to two per sentence).
    asks: usize,
    stripped: usize,
    dropped: usize,
    /// Sentences the model was not asked about because the summary had used `MAX_FIGURE_ASKS` asks:
    /// they are stripped as they stand.
    hit_bound: usize,
}

/// The check on one summary: its model, its request, what the meeting said.
struct FigureCheck<'a> {
    llm: &'a dyn Llm,
    meeting_id: &'a str,
    request: &'a str,
    settings: &'a Settings,
    support: &'a Support,
    said: &'a Said,
    asks: usize,
    counts: FigureCounts,
}

/// A line break.
const NL: &str = "\n";

/// Appends `text` to the file named by `WHISPER_SUMMARY_NOTES_FILE`, if set: each chunk's notes, the
/// facts and the tasks before the final request (the dense eval uses it to tell a line the chunk never
/// wrote from one lost later; the app never sets it).
fn note_notes(text: &str) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("WHISPER_SUMMARY_NOTES_FILE") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{text}");
        }
    }
}

/// Appends what the check changed to the file named by `WHISPER_SUMMARY_DROPPED_FILE`, if set (the
/// evals use it to see a wrongly dropped fact; the app never sets it, and logs counts only).
fn note_change(kind: &str, before: &str, after: &str) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("WHISPER_SUMMARY_DROPPED_FILE") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{kind}: {before} => {after}");
        }
    }
}

impl FigureCheck<'_> {
    /// `text` without the times, dates and figures the meeting never said (and the "at" before and
    /// the "pm" after each), and whether anything went.
    fn strip(&self, text: &str) -> (String, bool) {
        let toks: Vec<&str> = text.split_whitespace().collect();
        let gone: std::collections::BTreeSet<usize> = self
            .unsupported(&toks)
            .iter()
            .flat_map(|sp| sp.from..sp.to)
            .collect();
        if gone.is_empty() {
            return (text.to_string(), false);
        }
        let kept = toks
            .iter()
            .enumerate()
            .filter(|(i, _)| !gone.contains(i))
            .map(|(_, t)| *t)
            .collect::<Vec<_>>()
            .join(" ");
        let mut kept = kept.trim_start_matches([',', ';', ' ']).replace(" ,", ",");
        // The last item took the sentence's closing mark with it: put it back (VB TF-M3).
        let last = toks.len() - 1;
        if gone.contains(&last) {
            if let Some(mark) = toks[last]
                .chars()
                .last()
                .filter(|c| ['.', '!', '?'].contains(c))
            {
                if !kept.ends_with(['.', '!', '?']) {
                    kept.truncate(kept.trim_end_matches([',', ';', ' ']).len());
                    kept.push(mark);
                }
            }
        }
        (kept, true)
    }

    /// The tasks with the times, dates and figures the meeting never said taken out of them: the task
    /// stays (its owner and what they will do), without the time.
    fn fix_tasks(&mut self, tasks: &mut [Task]) {
        for t in tasks {
            let (what, changed) = self.strip(&t.what);
            if changed && what.chars().any(char::is_alphabetic) {
                self.counts.stripped += 1;
                note_change("task stripped", &t.what, &what);
                t.what = what;
            }
            if let Some(when) = &t.when {
                let (kept, changed) = self.strip(when);
                if changed {
                    self.counts.stripped += 1;
                    t.when = Some(kept).filter(|k| k.chars().any(char::is_alphanumeric));
                }
            }
            // d211: an earlier date the meeting never said goes the same way.
            let mut earlier = Vec::new();
            for d in std::mem::take(&mut t.earlier) {
                let (kept, changed) = self.strip(&d);
                if changed {
                    self.counts.stripped += 1;
                }
                if kept.chars().any(char::is_alphanumeric) {
                    earlier.push(kept);
                }
            }
            t.earlier = earlier;
            if t.when.is_none() {
                t.when = t.earlier.pop();
            }
        }
    }

    /// `md` with each sentence put right (see `fix_sentence`); in the Tasks section a bullet only
    /// loses what the meeting never said, and stays.
    fn fix(&mut self, md: &str) -> anyhow::Result<String> {
        let mut out: Vec<String> = Vec::new();
        let mut tasks_section = false;
        for l in md.lines() {
            if heading_text(l).is_some() {
                tasks_section = is_tasks_heading(l);
                out.push(l.to_string());
                continue;
            }
            if l.trim().is_empty() {
                out.push(l.to_string());
                continue;
            }
            if tasks_section {
                let trimmed = l.trim_start();
                let (prefix, body) = match bullet_body(trimmed) {
                    Some(b) => (&l[..l.len() - b.len()], b),
                    None => ("", l),
                };
                let (kept, changed) = self.strip(body);
                if changed && kept.chars().any(char::is_alphabetic) {
                    self.counts.stripped += 1;
                    note_change("task line stripped", body, &kept);
                    out.push(format!("{prefix}{kept}"));
                } else {
                    out.push(l.to_string());
                }
                continue;
            }
            if let Some(line) = self.fix_line(l)? {
                out.push(line);
            }
        }
        Ok(out.join("\n"))
    }

    /// One line, a sentence at a time; `None` if nothing of it is left.
    fn fix_line(&mut self, line: &str) -> anyhow::Result<Option<String>> {
        let trimmed = line.trim_start();
        let (prefix, body) = match bullet_body(trimmed) {
            Some(b) => (&line[..line.len() - b.len()], b),
            None => ("", line),
        };
        let mut kept: Vec<String> = Vec::new();
        for sentence in body.split_inclusive(". ") {
            if let Some(s) = self.fix_sentence(sentence.trim_end())? {
                kept.push(s);
            }
        }
        Ok((!kept.is_empty()).then(|| format!("{prefix}{}", kept.join(" "))))
    }

    /// The unsupported items of `sentence`, with the words each takes.
    fn unsupported(&self, toks: &[&str]) -> Vec<Span> {
        spans(toks)
            .into_iter()
            .filter(|sp| !self.support.has(&sp.item))
            .collect()
    }

    /// A sentence of the summary, put right: itself if all its times, dates and figures are the
    /// meeting's; else asked again (the model's corrected line, if it is supported and grounded, takes
    /// its place); else the unsupported items stripped, if the rest is what the meeting said; else
    /// `None`, the sentence gone.
    fn fix_sentence(&mut self, sentence: &str) -> anyhow::Result<Option<String>> {
        let mut current = sentence.to_string();
        let mut asked = 0;
        loop {
            let toks: Vec<&str> = current.split_whitespace().collect();
            let bad = self.unsupported(&toks);
            if bad.is_empty() {
                return Ok(Some(current));
            }
            if asked == 0 && self.asks >= MAX_FIGURE_ASKS {
                self.counts.hit_bound += 1;
            }
            if asked < FIGURE_ASKS && self.asks < MAX_FIGURE_ASKS {
                asked += 1;
                self.asks += 1;
                self.counts.asks += 1;
                if asked == 1 {
                    self.counts.asked += 1;
                }
                let items: Vec<String> = bad
                    .iter()
                    .map(|sp| toks[sp.from..sp.to].join(" "))
                    .collect();
                match self.ask(&current, &items.join(", "))? {
                    Some(Reply2::Remove) => {
                        self.counts.dropped += 1;
                        note_change("dropped", sentence, "");
                        return Ok(None);
                    }
                    Some(Reply2::Line(new)) => {
                        // Only the sentence put right counts (VB TF-M1, TF-M2): most of its words and
                        // all its names are the sentence's. A line that is no longer than it was but
                        // is not what the meeting said is not taken.
                        if self.corrects(&current, &new) {
                            let toks: Vec<&str> = new.split_whitespace().collect();
                            if self.unsupported(&toks).is_empty() {
                                if self.said.grounds_sentence(&new) {
                                    note_change("rewritten", sentence, &new);
                                    return Ok(Some(new));
                                }
                            } else {
                                current = new;
                            }
                        }
                    }
                    None => {}
                }
                continue;
            }
            // Asked enough: strip what the meeting never said, keep the rest only if it is grounded.
            let (stripped, _) = self.strip(&current);
            if stripped.chars().any(char::is_alphabetic) && self.said.grounds_sentence(&stripped) {
                self.counts.stripped += 1;
                note_change("stripped", sentence, &stripped);
                return Ok(Some(stripped));
            }
            self.counts.dropped += 1;
            note_change("dropped", sentence, "");
            return Ok(None);
        }
    }

    /// Whether `new` is `old` put right and not another sentence: most of its words are `old`'s and
    /// every name in it is.
    fn corrects(&self, old: &str, new: &str) -> bool {
        let known = keywords(old);
        names(new).iter().all(|w| known.contains(w)) && share(&keywords(new), &known) >= 0.6
    }

    /// One ask to the model about one sentence.
    fn ask(&self, line: &str, items: &str) -> anyhow::Result<Option<Reply2>> {
        let line: String = line.chars().take(300).collect();
        let note = format!("\n\n{FIGURE_ASK}\nNot in the transcript: {items}\nLine: {line}");
        match run_patch(
            self.llm,
            self.meeting_id,
            format!("{}{note}", self.request),
            self.settings,
        ) {
            Ok((reply, _)) => Ok(reply
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| bullet_body(l).unwrap_or(l).trim())
                .map(|l| {
                    if l.trim_matches(|c: char| !c.is_alphanumeric())
                        .eq_ignore_ascii_case("remove")
                    {
                        Reply2::Remove
                    } else {
                        Reply2::Line(l.to_string())
                    }
                })),
            Err(e) if self.settings.cancelled() => Err(e),
            Err(_) => Ok(None),
        }
    }
}

/// What the model said about a sentence.
enum Reply2 {
    Remove,
    Line(String),
}

/// Whether the task list lacks a promise: no listed task is the same, or the listed one lacks the
/// day or date the promise gives (decision 38).
fn lacks(tasks: &[Task], said: &Task) -> bool {
    match tasks.iter().find(|t| t.same(said, SAME_AS_LISTED)) {
        None => true,
        Some(t) => {
            let has = format!(
                "{} {}",
                t.what.to_lowercase(),
                t.when.as_deref().unwrap_or_default().to_lowercase()
            );
            let dates = date_words(&said.what);
            !dates.is_empty() && !dates.iter().any(|d| has.contains(d.as_str()))
        }
    }
}

/// What a tail-transcript line ("[05:05] Ravi: I'll schedule … for Tuesday.") promises: each
/// first-person sentence ("I'll", "I will", "I'm going to", "I agreed to") by the line's speaker, a
/// known one, and each "<Name> agreed to …" (`tail_sentence`). A question ("Should I book it?", "I'll
/// send it, okay?") is not a promise.
fn tail_promises(line: &str, speakers: &[String]) -> Vec<Task> {
    let Some((_, rest)) = line.split_once("] ") else {
        return Vec::new();
    };
    let Some((who, text)) = rest.split_once(": ") else {
        return Vec::new();
    };
    let Some(who) = speakers.iter().find(|s| s.eq_ignore_ascii_case(who.trim())) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '!' | '?') {
            let sentence = &text[start..i + c.len_utf8()];
            start = i + c.len_utf8();
            if c != '?' {
                out.extend(tail_sentence(sentence, who, speakers));
            }
        }
    }
    if start < text.len() {
        out.extend(tail_sentence(&text[start..], who, speakers));
    }
    out
}

/// A tail sentence's promises: the speaker's own (`first_person`), and a known speaker's "<Name>
/// agreed / offered / volunteered to …" as `promises` reads it (vc-ai-stime-L1). Not "<Name> will …":
/// in a tail line that is the speaker's report of someone else.
fn tail_sentence(sentence: &str, who: &str, speakers: &[String]) -> Vec<Task> {
    let low = sentence.to_lowercase();
    let agreed = |t: &Task| {
        let name = t.who.to_lowercase();
        ["agreed", "offered", "volunteered"]
            .iter()
            .any(|v| low.contains(&format!("{name} {v} to ")))
    };
    let mut out: Vec<Task> = first_person(sentence, who).into_iter().collect();
    out.extend(promises(sentence, speakers).into_iter().filter(agreed));
    out
}

/// What to fix, for the one re-ask: the headings missing or out of order, and the lines that look
/// like a task or date left out of the task list. Empty when there is nothing to fix.
fn fixes(
    md: &str,
    sent: &[Heading],
    tasks: &[Task],
    speakers: &[String],
    tail: &[String],
) -> String {
    let lines: Vec<String> = md.lines().map(str::to_string).collect();
    let missing: Vec<String> = sent
        .iter()
        .zip(locate(&lines, sent))
        .filter(|(_, at)| at.is_none())
        .map(|(h, _)| h.line())
        .collect();
    let gaps = task_gaps(md, &final_tasks(tasks.to_vec(), md), speakers, tail);
    let mut note = String::new();
    if !missing.is_empty() {
        note.push_str("\nEach heading below, exactly as given, with its bullets:\n");
        note.push_str(&missing.join("\n"));
    }
    if !gaps.is_empty() {
        note.push_str(
            "\nFor each line below that is a task, one line \"TASK: who | what | day or date\" \
             (\"-\" if none):\n",
        );
        note.push_str(&gaps.join("\n"));
    }
    note
}

/// How many problems `fixes` finds: missing headings plus task lines.
fn problems(
    md: &str,
    sent: &[Heading],
    tasks: &[Task],
    speakers: &[String],
    tail: &[String],
) -> usize {
    missing_headings(md, sent)
        + task_gaps(md, &final_tasks(tasks.to_vec(), md), speakers, tail).len()
}

/// Makes the last tasks section hold exactly `tasks` ("- None" for none), adding it at the end
/// when there is none.
fn set_tasks(md: &str, tasks: &[String]) -> String {
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    let body: Vec<String> = if tasks.is_empty() {
        vec!["- None".to_string()]
    } else {
        tasks.iter().map(|t| format!("- {t}")).collect()
    };
    match lines
        .iter()
        .rposition(|l| heading_text(l).is_some() && is_tasks_heading(l))
    {
        Some(i) => {
            let end = lines[i + 1..]
                .iter()
                .position(|l| heading_text(l).is_some())
                .map_or(lines.len(), |p| i + 1 + p);
            lines.splice(i + 1..end, body);
        }
        None => {
            lines.push(String::new());
            lines.push("## Tasks".to_string());
            lines.extend(body);
        }
    }
    lines.join("\n")
}

/// What the final request says in place of the notes of a meeting that has none.
const NO_NOTES: &str = "(no notes)";

/// The clean-up pass, no model (decision 34): every bullet becomes "- ", a line that repeats
/// another in its section exactly (bullet, case, punctuation and spacing aside) goes, and the
/// spacing is made even. Lines that differ in any word all stay (chief of staff, VC R4-H1): a
/// changed date, name, figure or a negation is a correction, not a repeat.
fn cleanup(md: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in md.lines() {
        let l = raw.trim_end();
        let t = l.trim_start();
        // The model can copy the request's placeholder into its answer, as a heading or a line.
        let words = t
            .trim_start_matches(['#', '-', '*', ' '])
            .trim_end_matches('.');
        if words.eq_ignore_ascii_case(NO_NOTES) {
            continue;
        }
        if t.starts_with('#') {
            seen.clear();
            out.push(t.to_string());
            continue;
        }
        let l = match bullet_body(t) {
            Some(body) => {
                let indent = &l[..l.len() - t.len()];
                format!("{indent}- {body}")
            }
            None => l.to_string(),
        };
        // The line's words alone ("- " is not a word), so only an exact repeat matches.
        let key = norm(&l);
        if !key.is_empty() {
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
        }
        out.push(l);
    }
    spacing(&out.join("\n"))
}

/// One blank line before each heading, none right after one, never two in a row, none at the
/// ends.
fn spacing(md: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in md.lines().map(str::trim_end) {
        if l.is_empty() {
            if out
                .last()
                .is_some_and(|p| !p.is_empty() && !p.starts_with('#'))
            {
                out.push("");
            }
            continue;
        }
        if l.starts_with('#') {
            while out.last() == Some(&"") {
                out.pop();
            }
            if !out.is_empty() {
                out.push("");
            }
        }
        out.push(l);
    }
    while out.last() == Some(&"") {
        out.pop();
    }
    out.join("\n")
}

/// One merge round: the items packed into batches of at most `cap` characters, each batch
/// merged into one. A batch holding a single item passes through as it is (S-L4), unless no batch
/// holds more than one, when re-summarising is the only way left to shrink them.
fn merge_round(
    llm: &dyn Llm,
    meeting_id: &str,
    items: Vec<String>,
    cap: usize,
    notes_words: usize,
    s: &Settings,
) -> anyhow::Result<(Vec<String>, usize)> {
    let batches = pack_counted(items, cap, MERGE_SEP);
    let progress = batches.iter().any(|(_, n)| *n > 1);
    // Each batch's share of the words the merged notes may take (never under `MIN_MERGE_WORDS`).
    let words = (notes_words / batches.len().max(1)).max(MIN_MERGE_WORDS);
    // The merged items, and how many replies were cut.
    let mut acc: (Vec<String>, usize) = (Vec::new(), 0);
    for (batch, n) in batches {
        if n == 1 && progress {
            acc.0.push(batch);
        } else {
            merge_batch(llm, meeting_id, &batch, words, s, 0, &mut acc)?;
        }
    }
    Ok(acc)
}

/// One merge request. A reply cut at its cap is not kept short (what it left out is lost): the batch
/// is merged again as two halves, up to `MAX_HALVINGS` times over (CoS ruling A).
fn merge_batch(
    llm: &dyn Llm,
    meeting_id: &str,
    batch: &str,
    words: usize,
    s: &Settings,
    depth: usize,
    acc: &mut (Vec<String>, usize),
) -> anyhow::Result<()> {
    let request = format!("Length: write at most {words} words in all.\n\n{batch}");
    let (text, was_cut) = run_text_cut(llm, meeting_id, MERGE_PROMPT, request, s, None)?;
    if was_cut && depth < MAX_HALVINGS {
        if let Some((first, second)) = halves(batch) {
            // Each half is asked for half the words, so the two together fit the same share.
            let half = (words / 2).max(MIN_MERGE_WORDS);
            merge_batch(llm, meeting_id, &first, half, s, depth + 1, acc)?;
            return merge_batch(llm, meeting_id, &second, half, s, depth + 1, acc);
        }
    }
    acc.1 += usize::from(was_cut);
    acc.0.push(text);
    Ok(())
}

/// A merge batch in two: at a boundary between its parts, or else at a line.
fn halves(batch: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = batch.split(MERGE_SEP).collect();
    if parts.len() > 1 {
        let (a, b) = parts.split_at(parts.len() / 2);
        return Some((a.join(MERGE_SEP), b.join(MERGE_SEP)));
    }
    let lines: Vec<&str> = batch.lines().collect();
    if lines.len() > 1 {
        let (a, b) = lines.split_at(lines.len() / 2);
        return Some((a.join("\n"), b.join("\n")));
    }
    None
}

fn joined_chars(items: &[String]) -> usize {
    chars(&items.join("\n\n"))
}

/// `items` joined within `cap` characters, and whether anything was cut. Over `cap`, every item
/// longer than an even share loses the middle of its text, keeping its start and (longer) its end
/// with the tasks, so the end of the meeting is never what goes. Logged, without the text.
fn fit(items: &[String], cap: usize) -> (String, bool) {
    let joined = items.join("\n\n");
    let total = chars(&joined);
    if total <= cap {
        return (joined, false);
    }
    eprintln!(
        "whisper: a meeting's notes ({total} characters) were over the {cap} its final summary \
         request holds after merging; the middle of each long part was cut"
    );
    let n = items.len();
    let budget = cap.saturating_sub(2 * n.saturating_sub(1));
    // The even share, once the items shorter than it are kept whole.
    let mut lens: Vec<usize> = items.iter().map(|i| chars(i)).collect();
    lens.sort_unstable();
    let (mut left, mut rest, mut limit) = (budget, n, budget);
    for len in lens {
        let fair = left / rest.max(1);
        if len > fair {
            limit = fair;
            break;
        }
        left -= len;
        rest -= 1;
    }
    let clipped: Vec<String> = items.iter().map(|i| clip_middle(i, limit, CUT)).collect();
    (clip_middle(&clipped.join("\n\n"), cap, CUT), true)
}

/// Tokens left for content once the prompt, the reply room and the margin are taken out of `ctx`.
fn room(ctx: u32, prompt: &str) -> anyhow::Result<usize> {
    // LF-M1: the final request keeps its larger reply free, and so does a merge request, so the
    // parts merges make still fit the final request (merge and final rooms keep their ratio).
    let reply = if prompt == FINISH_PROMPT || prompt == MERGE_PROMPT {
        FINISH_REPLY_TOKENS
    } else {
        REPLY_ROOM
    };
    (ctx as usize)
        .checked_sub(tokens(prompt) + reply + MARGIN)
        .filter(|n| *n >= 128)
        .ok_or_else(|| anyhow::anyhow!("ctx_size {ctx} is too small for a meeting summary"))
}

/// What one request gave back.
enum Reply {
    /// The whole reply.
    Text(String),
    /// The queue merged this request into a later one with the same prompt; that one's caller
    /// gets the reply.
    Merged,
}

/// A request's reply, and whether it had to be sent more than once.
struct Sent {
    reply: Reply,
    resent: bool,
    /// The reply was cut at its cap; `reply` holds its complete lines (LF-M1).
    cut: bool,
}

/// One job at meeting priority, keyed by the meeting's id so the queue merges it only with
/// chunks of the same meeting. The reply (sent whole by the queue) is read until the token
/// channel closes, then the job's outcome decides: `Done` gives the reply, `Merged` says it rode
/// in a later job, and `Truncated`, `Cancelled` or `Failed` is an error, never a partial reply. A
/// `Failed` request is sent again after each of the backoff's waits (S-M1); a cut-off or cancelled
/// one is not. Once the settings' cancel flag is set, nothing more is sent and a wait ends early.
fn run(
    llm: &dyn Llm,
    meeting_id: &str,
    prefix: &str,
    suffix: String,
    s: &Settings,
    cap: Option<u32>,
) -> anyhow::Result<Sent> {
    let prompt = Prompt {
        prefix: prefix.to_string(),
        suffix,
    };
    let mut waits = s.backoff.waits.iter();
    let mut tries = 0;
    loop {
        if s.cancelled() {
            anyhow::bail!("{CANCELLED}");
        }
        tries += 1;
        let job = match cap {
            Some(c) => llm.submit_keyed_capped(prompt.clone(), Priority::Meeting, meeting_id, c),
            None => llm.submit_keyed(prompt.clone(), Priority::Meeting, meeting_id),
        };
        let text: String = job.tokens.iter().collect();
        let mut cut = false;
        let reply = match job.outcome() {
            Outcome::Done => {
                let text = text.trim();
                anyhow::ensure!(
                    !text.is_empty(),
                    "the text model returned an empty meeting summary"
                );
                Reply::Text(text.to_string())
            }
            Outcome::Merged => Reply::Merged,
            Outcome::Failed(why) => match waits.next() {
                Some(wait) => {
                    pause(*wait, s)?;
                    continue;
                }
                None => anyhow::bail!("the meeting summary request failed {tries} times: {why}"),
            },
            // LF-M1: never dropped. Its complete lines are kept (an open section closes on its
            // last full line); only a reply with none is an error.
            Outcome::Truncated => {
                let kept = complete_lines(&text);
                anyhow::ensure!(
                    !kept.is_empty(),
                    "the meeting summary reply was cut at its cap before one line was complete"
                );
                cut = true;
                Reply::Text(kept)
            }
            Outcome::Cancelled => anyhow::bail!("the meeting summary job was cancelled"),
        };
        return Ok(Sent {
            reply,
            resent: tries > 1,
            cut,
        });
    }
}

/// A cut reply's complete lines (LF-M1): the line it stopped in goes, and so does a heading left with
/// nothing under it, so no section ends open.
fn complete_lines(text: &str) -> String {
    let done = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut lines: Vec<&str> = done.lines().collect();
    while lines
        .last()
        .is_some_and(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
    {
        lines.pop();
    }
    lines.join("\n").trim().to_string()
}

/// Sleeps `wait` in `WAIT_STEP` steps; an error as soon as the settings' cancel flag is set.
fn pause(wait: Duration, s: &Settings) -> anyhow::Result<()> {
    let end = Instant::now() + wait;
    loop {
        if s.cancelled() {
            anyhow::bail!("{CANCELLED} while waiting to resend a failed request");
        }
        let now = Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep(WAIT_STEP.min(end - now));
    }
}

/// `run` for a merge or final request, with a reply cap, saying whether the reply was cut at it
/// (LF-M1). A cut reply is logged (a count, never its words). Its reply belongs to this summary
/// alone, so a request the queue merged into another job is an error.
fn run_text_cut(
    llm: &dyn Llm,
    meeting_id: &str,
    prefix: &str,
    suffix: String,
    s: &Settings,
    cap: Option<u32>,
) -> anyhow::Result<(String, bool)> {
    let sent = run(llm, meeting_id, prefix, suffix, s, cap)?;
    if sent.cut {
        eprintln!(
            "whisper: a meeting summary reply was cut at its cap; its complete lines are kept"
        );
    }
    match sent.reply {
        Reply::Text(t) => Ok((t, sent.cut)),
        Reply::Merged => anyhow::bail!(
            "the queue merged a meeting summary request into another job, so its reply went there"
        ),
    }
}

fn line(n: &Named) -> String {
    format!(
        "[{}] {}: {}",
        stamp(n.seg.start_ms),
        n.name,
        n.seg.text.trim()
    )
}

/// `mm:ss`, or `h:mm:ss` from the first hour on.
fn stamp(ms: u64) -> String {
    let s = ms / 1000;
    match s / 3600 {
        0 => format!("{:02}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// Joins items with `sep` into pieces of at most `cap` characters; an item over `cap` is split.
fn pack(items: impl IntoIterator<Item = String>, cap: usize, sep: &str) -> Vec<String> {
    pack_counted(items, cap, sep)
        .into_iter()
        .map(|(p, _)| p)
        .collect()
}

/// `pack`, with how many items (or pieces of a split item) went into each piece.
fn pack_counted(
    items: impl IntoIterator<Item = String>,
    cap: usize,
    sep: &str,
) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0;
    for item in items {
        for piece in split_text(&item, cap) {
            if !cur.is_empty() && chars(&cur) + chars(sep) + chars(&piece) > cap {
                out.push((std::mem::take(&mut cur), n));
                n = 0;
            }
            if !cur.is_empty() {
                cur.push_str(sep);
            }
            cur.push_str(&piece);
            n += 1;
        }
    }
    if !cur.is_empty() {
        out.push((cur, n));
    }
    out
}

/// Splits `text` into pieces of at most `cap` characters, at whitespace where it can.
fn split_text(text: &str, cap: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let len = chars(word);
        if n > 0 && n + len > cap {
            out.push(std::mem::take(&mut cur));
            n = 0;
        }
        for c in word.chars() {
            if n == cap {
                out.push(std::mem::take(&mut cur));
                n = 0;
            }
            cur.push(c);
            n += 1;
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// The request-only notes of a task or fact list cut to fit (decision 134 (d)): for the model, never
/// a summary's words.
const MORE_TASKS: &str = "[more tasks: the app keeps them]";
const MORE_FACTS: &str = "[more facts: the app keeps them]";

/// `text` without the request-only notes (`MORE_TASKS`, `MORE_FACTS`).
fn without_more_notes(text: &str) -> String {
    text.replace(MORE_TASKS, "")
        .replace(MORE_FACTS, "")
        .trim_end()
        .to_string()
}

/// Whether `t` is `whole`'s start, cut off: no other owner, no date, and `whole`'s description begins
/// with all of `t`'s and goes on. A number cut in two is another number, no cut: "pay invoice 4" is
/// not the start of "pay invoice 45 and 46" (VB L3); a word cut in two is ("ask whether Dana need").
fn cut_start(t: &Task, whole: &Task) -> bool {
    let (a, b) = (t.what.to_lowercase(), whole.what.to_lowercase());
    let digit = |c: char| c.is_ascii_digit();
    (t.who.is_empty() || t.who.eq_ignore_ascii_case(&whole.who))
        && t.when.is_none()
        && a.len() < b.len()
        && b.starts_with(&a)
        && !(a.ends_with(digit) && b[a.len()..].starts_with(digit))
}

/// `text`'s first whole lines within `cap` characters, with `note` on a line of its own after them
/// when anything was cut: a list line is never cut mid-line (decision 134 (d); the dense smoke on
/// 57bffcd0 sent "- Lena: ask whether Dana need", and the model copied it and the note as a task).
fn clip_lines(text: &str, cap: usize, note: &str) -> String {
    if chars(text) <= cap {
        return text.to_string();
    }
    let room = cap.saturating_sub(chars(note) + 1);
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0;
    for l in text.lines() {
        let n = chars(l) + usize::from(!kept.is_empty());
        if used + n > room {
            break;
        }
        used += n;
        kept.push(l);
    }
    if kept.is_empty() {
        note.to_string()
    } else {
        format!("{}\n{note}", kept.join("\n"))
    }
}

/// The first `cap` characters, with `note` at the end when anything was cut.
fn clip_start(text: &str, cap: usize, note: &str) -> String {
    if chars(text) <= cap {
        return text.to_string();
    }
    let keep: String = text.chars().take(cap.saturating_sub(chars(note))).collect();
    format!("{keep}{note}")
}

/// At most `cap` characters: the start (a third) and the end (two thirds) with `note` between
/// them, when anything was cut.
fn clip_middle(text: &str, cap: usize, note: &str) -> String {
    let n = chars(text);
    if n <= cap {
        return text.to_string();
    }
    let keep = cap.saturating_sub(chars(note));
    if keep == 0 {
        return text.chars().skip(n - cap).collect();
    }
    let head = keep / 3;
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(n - tail).collect();
    format!("{start}{note}{end}")
}

/// The last `cap` characters (the words nearest the click), marked when cut.
fn clip_end(text: &str, cap: usize) -> String {
    let n = chars(text);
    if n <= cap {
        return text.to_string();
    }
    let tail: String = text.chars().skip(n - cap.saturating_sub(1)).collect();
    format!("…{tail}")
}

fn spoken(named: &[Named], (lo, hi): (u64, u64)) -> String {
    named
        .iter()
        .filter(|n| n.seg.start_ms < hi && n.seg.end_ms > lo)
        .map(|n| format!("{}: {}", n.name, n.seg.text.trim()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One line per flag: its time, the important span, then the context. Over `cap` characters in
/// all, the context goes first, then the important text is cut from the start.
fn flags_block(flags: &[Flag], named: &[Named], cap: usize) -> String {
    if flags.is_empty() {
        return "(none)".to_string();
    }
    let per = cap / flags.len();
    flags
        .iter()
        .map(|f| {
            let head = format!("- [{}]", stamp(f.important.1));
            let imp = spoken(named, f.important);
            let imp = if imp.is_empty() {
                "(no speech)".to_string()
            } else {
                imp
            };
            let before = spoken(named, f.context);
            let full = format!("{head} Important: {imp} Before: {before}");
            if before.is_empty() || chars(&full) > per {
                let short = format!("{head} Important: {imp}");
                if chars(&short) <= per {
                    return short;
                }
                let left = per.saturating_sub(chars(&head) + 12);
                return if left < 20 {
                    head
                } else {
                    format!("{head} Important: {}", clip_end(&imp, left))
                };
            }
            full
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Adds a bullet under "## Important moments" for any flag the model left out of that section
/// (a flag's time elsewhere in the summary doesn't count). Flags in the same second each need
/// their own line there.
fn ensure_flags(md: &str, flags: &[Flag], named: &[Named]) -> String {
    let mut lines: Vec<String> = md.lines().map(str::to_string).collect();
    let is_heading = |l: &str| l.starts_with("## ");
    let section = lines
        .iter()
        .position(|l| is_heading(l) && l.to_lowercase().contains("important"))
        .map(|i| {
            let end = lines[i + 1..]
                .iter()
                .position(|l| is_heading(l))
                .map_or(lines.len(), |p| i + 1 + p);
            (i, end)
        });
    let body: &[String] = match section {
        Some((i, end)) => &lines[i + 1..end],
        None => &[],
    };
    // How many flags so far want each time; a time is covered as many times as it has lines.
    let mut wanted: HashMap<String, usize> = HashMap::new();
    let missing: Vec<String> = flags
        .iter()
        .filter_map(|f| {
            let at = format!("[{}]", stamp(f.important.1));
            let n = wanted.entry(at.clone()).or_insert(0);
            *n += 1;
            if body.iter().filter(|l| l.contains(&at)).count() >= *n {
                return None;
            }
            let said = spoken(named, f.important);
            let said = if said.is_empty() {
                "(no speech)".to_string()
            } else {
                clip_end(&said, 300)
            };
            Some(format!("- {at} Flagged: {said}"))
        })
        .collect();
    if missing.is_empty() {
        return md.to_string();
    }
    if let Some((i, end)) = section {
        // Keep the bullets together, above any blank line before the next heading.
        let mut at = end;
        while at > i + 1 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        lines.splice(at..at, missing);
        return lines.join("\n");
    }
    let at = lines
        .iter()
        .position(|l| {
            let l = l.to_lowercase();
            l.starts_with("## decisions") || l.starts_with("## tasks")
        })
        .unwrap_or(lines.len());
    let mut block = vec!["## Important moments".to_string()];
    block.extend(missing);
    block.push(String::new());
    lines.splice(at..at, block);
    lines.join("\n")
}

/// A heading for the task list: the whole word "task(s)", "todo(s)", "to-do" or "action item(s)",
/// so "## Multitasking" is not one.
fn is_tasks_heading(heading: &str) -> bool {
    let h = heading.to_lowercase();
    let words: Vec<&str> = h
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words
        .iter()
        .any(|w| matches!(*w, "task" | "tasks" | "todo" | "todos"))
        || words.windows(2).any(|p| {
            matches!(
                (p[0], p[1]),
                ("action", "item" | "items") | ("to", "do" | "dos")
            )
        })
}

/// The bullets under the tasks heading, without checkboxes; "None" means no tasks.
fn parse_tasks(md: &str) -> Vec<String> {
    let mut tasks = Vec::new();
    let mut inside = false;
    for l in md.lines() {
        let t = l.trim();
        if t.starts_with('#') {
            inside = is_tasks_heading(t);
            continue;
        }
        if !inside {
            continue;
        }
        let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) else {
            continue;
        };
        let item = item
            .trim_start_matches("[ ] ")
            .trim_start_matches("[x] ")
            .trim_start_matches("[X] ")
            .trim();
        if !item.is_empty() && !item.trim_end_matches('.').eq_ignore_ascii_case("none") {
            tasks.push(item.to_string());
        }
    }
    tasks
}

#[cfg(test)]
mod reask_tests {
    use super::*;

    /// Decision 93 point 4: dropped moments and removed body times are counted for the log.
    #[test]
    fn dropped_moments_and_body_times_are_counted() {
        let at = |s: u64| Flag {
            important: (s * 1000 - 30_000, s * 1000),
            context: (0, 0),
        };
        let md = "## Important moments\n- [05:00] Kept.\n- [04:10] Made up.\n- No time.\n## Tasks\n- None";
        let (out, dropped, times) = drop_unflagged(md, &[at(300)]);
        assert_eq!((dropped, times), (2, 0), "{out}");
        let (_, dropped, times) = drop_unflagged(
            "## Important moments\n- [05:00] Kept, raised at [04:10].",
            &[at(300)],
        );
        assert_eq!(
            (dropped, times),
            (0, 1),
            "a time in a kept moment is a time, not a moment"
        );
        let (out, removed) =
            keep_real_times("## Overview\n- At [04:45] and [12:34] and [9:99x].", &[285]);
        assert_eq!(
            (out.as_str(), removed),
            ("## Overview\n- At [04:45] and and [9:99x].", 1)
        );
    }
}

#[cfg(test)]
mod mfsum_tests {
    use super::*;
    use crate::meeting::asr::{Segment, Track};
    use crate::meeting::names::NameSource;

    fn said(at_s: u64, name: &str, text: &str) -> Named {
        Named {
            seg: Segment {
                track: Track::Call,
                start_ms: at_s * 1000,
                end_ms: at_s * 1000 + 4000,
                text: text.to_string(),
                bleed: false,
            },
            name: name.to_string(),
            source: NameSource::Page,
            emb: None,
        }
    }

    fn task(who: &str, what: &str, when: Option<&str>) -> Task {
        Task::new(who, what, when.map(str::to_string)).expect("a task")
    }

    /// d211, VC L3: a copied list of dates reads back as `add_date` builds one: a date said again is
    /// shown once, where it was said last, as first written.
    #[test]
    fn d211_a_copied_list_of_dates_reads_back_each_date_once() {
        let b = Task::from_bullet("Priya: send the deck (Friday, then Monday, then friday)")
            .expect("a task");
        assert_eq!(b.when.as_deref(), Some("Friday"), "{b:?}");
        assert_eq!(b.show(), "Priya: send the deck (Monday, then Friday)");
        let b = Task::from_bullet("Priya: send the deck (Friday, then friday)").expect("a task");
        assert_eq!(b.show(), "Priya: send the deck (Friday)");
    }

    /// d211 point 3: what reads a merged task's due date (`when`: the dedupe, `other_dates`,
    /// `merges`, `holds`) gets one date, the latest said, while the task shows every date said.
    #[test]
    fn d211_a_merged_tasks_due_date_is_the_latest_said() {
        let mut list = Vec::new();
        for when in ["Friday", "Monday", "Wednesday"] {
            add_task(&mut list, task("Priya", "send the deck", Some(when)));
        }
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].when.as_deref(), Some("Wednesday"), "{list:?}");
        assert_eq!(
            list[0].show(),
            "Priya: send the deck (Friday, then Monday, then Wednesday)"
        );
        // A model's bullet that copies the list reads back as one due date, the latest.
        let b = Task::from_bullet("Priya: send the deck (Friday, then Monday)").expect("a task");
        assert_eq!(b.when.as_deref(), Some("Monday"), "{b:?}");
        assert_eq!(b.show(), "Priya: send the deck (Friday, then Monday)");
    }

    /// VB TG-L5: of two listed tasks one promise holds, the wording goes to the one that may take it
    /// (`adopts`), not the first: the first keeps its own other day.
    #[test]
    fn mfsum_tg_l5_a_copied_promise_goes_to_the_listed_task_that_adopts_it() {
        let mut list = vec![
            task("Kim", "send the deck to Ola", Some("Monday")),
            task("Kim", "send the budget sheet to Ola", None),
        ];
        let whole = "send the deck and the budget sheet to Ola on Friday";
        add_copied(&mut list, task("Kim", whole, None));
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[0].what, "send the deck to Ola", "{list:?}");
        assert_eq!(list[0].when.as_deref(), Some("Monday"), "{list:?}");
        assert_eq!(list[1].what, whole, "{list:?}");
    }

    /// VB TG-L5, must not change: with no listed task that adopts it, the first one the promise holds
    /// still takes it (the old rule).
    #[test]
    fn mfsum_tg_l5_with_no_adopting_task_the_first_held_one_takes_it() {
        let mut list = vec![task("Kim", "update the guide", Some("Monday"))];
        let whole = "update the interview guide on Friday";
        add_copied(&mut list, task("Kim", whole, None));
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].what, whole, "{list:?}");
        assert_eq!(list[0].when.as_deref(), Some("Monday"), "{list:?}");
    }

    /// VB TH-L3: "one of the vendors" says no 1, and a figure only the task list has is in no sentence of
    /// the summary: the meeting's figure sentence is added for each.
    #[test]
    fn mfsum_th_l3_a_number_word_or_a_task_figure_does_not_hide_a_missing_figure() {
        let line = "Cloud came in 1 percent under plan.";
        let md = "## Overview\n- Priya picked one of the vendors.\n## Tasks\n- None";
        let (out, added, _) = add_missing_figures(md, &[said(10, "Priya", line)]);
        assert_eq!(added, 1, "{out}");
        assert!(out.contains(line), "{out}");

        let line = "Cloud came in 6 percent under plan.";
        let md = "## Overview\n- Cloud costs came up.\n## Tasks\n- Priya: cut cloud by 6 percent";
        let (out, added, _) = add_missing_figures(md, &[said(10, "Priya", line)]);
        assert_eq!(added, 1, "{out}");
        assert!(out.contains(line), "{out}");
    }

    /// Decision 224 (VB TH-L1): no cap. Every meeting sentence with a figure the summary lacks is
    /// added, past `MAX_FIGURE_ADDS` too, each once, in one list under Other points.
    #[test]
    fn mfsum_th_l1_every_figure_sentence_is_added_past_the_gate_limit() {
        let lines: Vec<String> = (0..MAX_FIGURE_ADDS + 4)
            .map(|i| format!("Line {i} came in {} percent under plan.", 10 + i))
            .collect();
        let named: Vec<Named> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| said(10 + 10 * i as u64, "Priya", line))
            .collect();
        let md = "## Overview\n- Cloud costs came up.\n## Tasks\n- None";
        let (out, added, _) = add_missing_figures(md, &named);
        assert_eq!(added, MAX_FIGURE_ADDS + 4, "{out}");
        for line in &lines {
            assert_eq!(out.matches(line.as_str()).count(), 1, "{line}\n{out}");
        }
        assert_eq!(out.matches("## Other points").count(), 1, "{out}");
    }

    /// Decision 224, must not change: a figure sentence said again, by the same speaker or another, is
    /// added once.
    #[test]
    fn mfsum_th_l1_a_figure_sentence_said_again_is_added_once() {
        let line = "Cloud came in 7 percent under plan.";
        let named = [
            said(10, "Priya", line),
            said(20, "Priya", line),
            said(30, "Sam", line),
        ];
        let md = "## Overview\n- Cloud costs came up.\n## Tasks\n- None";
        let (out, added, _) = add_missing_figures(md, &named);
        assert_eq!(added, 1, "{out}");
        assert_eq!(out.matches(line).count(), 1, "{out}");
    }

    /// VB TH-L3, must not change: a figure a body line already says, in digits or in words with its
    /// unit, is not added again.
    #[test]
    fn mfsum_th_l3_a_figure_in_a_body_line_is_not_added_again() {
        let named = [said(10, "Priya", "Cloud came in 6 percent under plan.")];
        for md in [
            "## Overview\n- Cloud came in 6 percent under plan (Priya).\n## Tasks\n- None",
            "## Overview\n- Cloud came in six percent under plan (Priya).\n## Tasks\n- None",
        ] {
            let (out, added, _) = add_missing_figures(md, &named);
            assert_eq!(added, 0, "{out}");
            assert_eq!(out, md);
        }
    }

    /// VB L3: "Priya: pay invoice 4" is no cut start of "pay invoice 45 and 46" (a number cut in two is
    /// another number): the summary's task is a task of its own.
    #[test]
    fn mfsum_vb_l3_a_number_cut_in_two_is_no_cut_start() {
        let whole = task("Priya", "pay invoice 45 and 46", None);
        let part = task("Priya", "pay invoice 4", None);
        assert!(!cut_start(&part, &whole));
        let md = "## Overview\n- Invoices.\n## Tasks\n- Priya: pay invoice 4";
        let list = final_tasks(vec![whole], md);
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[1].what, "pay invoice 4", "{list:?}");
    }

    /// VB L3, must not change: a task cut mid-word ("Lena: ask whether Dana need") is still the held
    /// task's start, and no task of its own.
    #[test]
    fn mfsum_vb_l3_a_cut_mid_word_is_still_a_cut_start() {
        let whole = task("Lena", "ask whether Dana needs a laptop", None);
        let part = task("Lena", "ask whether Dana need", None);
        assert!(cut_start(&part, &whole));
        let md = "## Overview\n- Laptops.\n## Tasks\n- Lena: ask whether Dana need";
        let list = final_tasks(vec![whole], md);
        assert_eq!(list.len(), 1, "{list:?}");
    }

    /// vc-ai-stime-L1: a tail line's "I agreed to ..." and "<Name> agreed to ..." are promises too: each
    /// is a task gap when no task has it.
    #[test]
    fn mfsum_stime_l1_a_tail_agreed_to_is_a_task_gap() {
        let speakers = ["Ravi".to_string(), "Kim".to_string()];
        let md = "## Overview\n- The deck came up.\n## Tasks\n- None";
        for line in [
            "[05:05] Ravi: Okay, I agreed to send the deck by Friday.",
            "[05:10] Ravi: Kim agreed to send the deck by Friday.",
        ] {
            let tail = [line.to_string()];
            let gaps = task_gaps(md, &[], &speakers, &tail);
            assert_eq!(gaps, [line.to_string()], "{line}");
        }
    }

    /// vc-ai-stime-L1, must not change: "agreed to" a noun ("this cut") is still no promise.
    #[test]
    fn mfsum_stime_l1_a_tail_agreed_to_a_noun_is_no_gap() {
        let speakers = ["Ravi".to_string(), "Kim".to_string()];
        let md = "## Overview\n- The budget came up.\n## Tasks\n- None";
        for line in [
            "[05:05] Ravi: I agreed to this cut.",
            "[05:10] Ravi: Kim agreed to this cut.",
        ] {
            let gaps = task_gaps(md, &[], &speakers, &[line.to_string()]);
            assert!(gaps.is_empty(), "{line}: {gaps:?}");
        }
    }

    /// No added fact is left out because another is worded like it. A rule
    /// on the words alone can't tell these pairs apart, and a lost fact is worse than a repeat.
    #[test]
    fn mfsum_doubles_no_added_fact_is_left_out_for_another() {
        for (a, b) in [
            ("Sam pays Alex (Mei)", "Alex pays Sam (Mei)"),
            (
                "The order is 3 chairs and 5 tables (Sam)",
                "The order is 5 chairs and 3 tables (Sam)",
            ),
            (
                "The team approved the budget (Sam)",
                "The team approved cutting the budget (Sam)",
            ),
            (
                "The team approved the budget (Sam)",
                "The team approved the budget cut (Sam)",
            ),
        ] {
            let facts = vec![a.to_string(), b.to_string()];
            let (out, added) = add_missing_facts("## Overview\n- The fete.", &facts);
            assert_eq!(added, 2, "{a} / {b}: {out}");
        }
    }

    /// Names or figures that have changed places say another thing, so the fact is not in the
    /// summary by that line.
    #[test]
    fn mfsum_order_swapped_roles_are_not_already_there() {
        for (line, fact) in [
            ("Alex pays Sam.", "Sam pays Alex (Mei)"),
            (
                "Priya has 60 and Jordan has 40.",
                "Priya has 40 and Jordan has 60 (Mei)",
            ),
            (
                "The order is 5 chairs and 3 tables.",
                "The order is 3 chairs and 5 tables (Sam)",
            ),
        ] {
            let md = format!("## Other points\n- {line}");
            assert!(!has_fact(&md, fact), "{fact} / {line}");
        }
        for (line, fact) in [
            ("Sam pays Alex on Friday (Mei)", "Sam pays Alex (Mei)"),
            (
                "Mei said that Priya has 40 and Jordan has 60.",
                "Priya has 40 and Jordan has 60 (Mei)",
            ),
            (
                "Alex pays Sam back after Sam pays Alex.",
                "Sam pays Alex (Mei)",
            ),
            // One name and one figure have no one to change places with.
            ("40 chairs: Priya has them.", "Priya has 40 chairs (Mei)"),
        ] {
            let md = format!("## Other points\n- {line}");
            assert!(has_fact(&md, fact), "{fact} / {line}");
        }
    }

    /// Decision 134 (d), the put-back guard: a held task the kept list lacks is put back as it is; one
    /// a kept task holds (the same owner and all its words) is not put back twice.
    #[test]
    fn mfsum_put_back_held_puts_back_a_held_task_the_list_lacks() {
        let mut kept = vec![task("Kim", "send the deck to Ola by Friday", None)];
        let held = vec![
            task("Kim", "send the deck to Ola", None),
            task("Sam", "book the room for the offsite", None),
        ];
        put_back_held(&mut kept, held);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(kept[0].what, "send the deck to Ola by Friday", "{kept:?}");
        assert_eq!(kept[1].who, "Sam", "{kept:?}");
        assert_eq!(kept[1].what, "book the room for the offsite", "{kept:?}");
    }

    /// Decision 231: the "(owner unsure)" mark that ends a task line (before any "(context: ...)") is
    /// no date and no words of the task. Each reader of a line, the saved-summary replay's
    /// (`task_of_line`) and the summary list's (`Task::from_bullet`), takes it off; the task shows
    /// it again as it was.
    #[test]
    fn d231_a_task_line_reader_takes_the_owner_unsure_mark_off() {
        for (line, when) in [
            (
                "Alex: send the deck (Friday) (owner unsure)",
                Some("Friday"),
            ),
            ("Alex: send the deck (owner unsure)", None),
            (
                "Alex: send the deck (Friday) (owner unsure) (context: The deck is late.)",
                Some("Friday"),
            ),
        ] {
            let shown = line.split(" (context: ").next().unwrap_or(line);
            for t in [task_of_line(line, true), Task::from_bullet(shown)] {
                let t = t.expect("a task");
                assert_eq!(
                    (t.who.as_str(), t.what.as_str(), t.when.as_deref()),
                    ("Alex", "send the deck", when),
                    "{line}"
                );
                assert_eq!(t.show(), shown, "{line}");
            }
        }
        // A line without the mark reads and shows as before.
        let t = task_of_line("Alex: send the deck (Friday)", true).expect("a task");
        assert_eq!(t.when.as_deref(), Some("Friday"));
        assert_eq!(t.show(), "Alex: send the deck (Friday)");
    }

    /// Decision 231, the duplicate check: a marked line and the same task unmarked are one task, its
    /// date the date, not the mark.
    #[test]
    fn d231_the_duplicate_check_reads_a_marked_line_as_the_same_task() {
        let marked = "Alex: send the deck to Priya (Friday) (owner unsure)";
        let plain = "Alex: send the deck to Priya (Friday)";
        for lines in [[marked, plain], [plain, marked]] {
            let list: Vec<Task> = lines.iter().filter_map(|l| task_of_line(l, true)).collect();
            let kept = merge_alike(list);
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(kept[0].what, "send the deck to Priya", "{kept:?}");
            assert_eq!(kept[0].when.as_deref(), Some("Friday"), "{kept:?}");
            assert_eq!(kept[0].show(), marked, "{kept:?}");
        }
    }

    /// vc-dense-e73d7aa9-M1: two actions on one thing merge with both wordings; the shorter action
    /// ("send the revised deck") is not lost to the longer line about the same deck.
    #[test]
    fn d230_a_merge_of_two_actions_keeps_both() {
        let send = "Priya: send the revised deck to Alex (by Friday)";
        let mark = "Priya: mark the changes in a different colour in the revised deck so Alex does not have to hunt for them (by Friday)";
        for lines in [[send, mark], [mark, send]] {
            let list: Vec<Task> = lines.iter().filter_map(|l| task_of_line(l, true)).collect();
            let kept = merge_alike(list);
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(
                kept[0].show(),
                "Priya: mark the changes in a different colour in the revised deck so Alex does not have to hunt for them; send the revised deck to Alex (by Friday)",
                "{kept:?}"
            );
        }
    }

    /// vc-d230-keptwords-L1: two lines of one task merge into the fuller wording, and a date only the
    /// shorter line says in its words is kept with it.
    #[test]
    fn d230_a_merge_keeps_the_date_words_of_the_shorter_line() {
        let short = "Alex: send Priya the deck by Friday";
        let long = "Alex: send Priya the revised budget deck";
        for lines in [[short, long], [long, short]] {
            let list: Vec<Task> = lines.iter().filter_map(|l| task_of_line(l, true)).collect();
            let kept = merge_alike(list);
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(
                kept[0].show(),
                "Alex: send Priya the revised budget deck; send Priya the deck by Friday",
                "{kept:?}"
            );
        }
        // A date the kept task already has adds nothing.
        let dated = "Alex: send Priya the revised budget deck (Friday)";
        for lines in [[short, dated], [dated, short]] {
            let list: Vec<Task> = lines.iter().filter_map(|l| task_of_line(l, true)).collect();
            let kept = merge_alike(list);
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(kept[0].show(), dated, "{kept:?}");
        }
    }
}
