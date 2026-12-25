//! Segment cleanup while the user talks (decision 42, Task 18a): the light edit, a closed speech
//! segment at a time, in the background.
//!
//! Each closed segment of 6 words or more (a shorter one waits to join the next) becomes one step:
//! the last `WINDOW` cleaned parts, which the step may revise, plus the new raw segment. So a
//! self-correction ("...french... actually no, use spanish") can reach back. Steps run one at a
//! time on a worker thread, in order; a running step is awaited, never cancelled, except by
//! `cancel`. At Enter, `finish` runs only the last step (for what is still waiting) and returns the
//! cleaned parts joined in order, with `check_meaning` run on the whole draft against the whole
//! transcript.
//!
//! A step's reply is one numbered line per part ("[1] ..."). A reply that doesn't parse replaces the
//! window with its whole text as one part, so nothing the model wrote is lost.

use super::meaning::{check_meaning, Missing};
use super::{prompt, RewriteInput};
use crate::llm::{Llm, Outcome, Priority, Prompt, Sampling};
use anyhow::{bail, Context};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Cleaned parts a step may revise.
pub const WINDOW: usize = 2;
/// A segment shorter than this many words waits to join the next one.
pub const MIN_SEGMENT_WORDS: usize = 6;
/// Steps start only once the transcript reaches this many words (decision 47): a shorter dictation
/// is one call at Enter (or the fast path), so it spends no CPU on steps while the user talks.
/// 60 (decision 47; decision 105 withdrew decision 104's 40): below it the light edit is one whole call,
/// its best quality, and Enter's time is the user's accuracy budget (1.5 s to 4.0 s by length), not
/// Gate S's. #13's 40 measured paragraph Gate S at 997 / 1,364 ms with meaning as the whole call's;
/// at 25 meaning fell. Steps still run while talking from 60 words.
pub const SEGMENT_START_WORDS: usize = 60;
const SEGMENT: &str = include_str!("prompts/segment.md");

/// The draft at Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentDraft {
    /// The cleaned parts, joined in order.
    pub text: String,
    /// The whole transcript, as spoken.
    pub transcript: String,
    /// What the transcript has that the draft lost (`check_meaning` on the whole draft).
    pub missing: Vec<Missing>,
    /// Segment steps run (0 when the dictation stayed under `SEGMENT_START_WORDS`: then the draft
    /// is one whole call, or the fast path).
    pub steps: usize,
}

enum Command {
    Push(String),
    /// Answered once every earlier command is done (the steps so far have run).
    Sync(Sender<()>),
    Finish(Sender<anyhow::Result<SegmentDraft>>),
}

/// The incremental light edit for one dictation session (light modes only).
pub struct Segments {
    commands: Option<Sender<Command>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Segments {
    /// Starts the worker for one dictation in a light mode (`input.dictation` is ignored: the
    /// segments are pushed). Fails for a styled mode, which stays one streamed call at Enter.
    pub fn start(llm: Arc<dyn Llm>, input: RewriteInput) -> anyhow::Result<Segments> {
        Segments::start_with(llm, input, SEGMENT_START_WORDS)
    }

    /// `start` with steps starting once the transcript has `start_words` words (0: from the first
    /// segment; the tests use it).
    pub fn start_with(
        llm: Arc<dyn Llm>,
        input: RewriteInput,
        start_words: usize,
    ) -> anyhow::Result<Segments> {
        if !prompt::light(&input.kind, &input.mode) {
            bail!(
                "segment cleanup is for the light modes, not {:?}",
                input.mode
            );
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let worker = std::thread::spawn(move || Worker::new(llm, input, stop, start_words).run(rx));
        Ok(Segments {
            commands: Some(tx),
            cancel,
            worker: Some(worker),
        })
    }

    /// A closed speech segment, in the order spoken. Returns at once; the step runs in the
    /// background.
    pub fn push(&self, segment: &str) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(Command::Push(segment.to_string()));
        }
    }

    /// Waits until every segment pushed so far has been through its step (for the evals, which time
    /// only the step at Enter, as the user feels it).
    pub fn wait_idle(&self) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        if let Some(commands) = &self.commands {
            if commands.send(Command::Sync(tx)).is_ok() {
                let _ = rx.recv();
            }
        }
    }

    /// At Enter: waits for any running step, runs the last one, and returns the draft.
    pub fn finish(mut self) -> anyhow::Result<SegmentDraft> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let commands = self.commands.take().context("segments already finished")?;
        commands
            .send(Command::Finish(tx))
            .context("the segment worker stopped")?;
        drop(commands);
        let result = rx.recv().context("the segment worker stopped")?;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        result
    }

    /// The flag `cancel` sets, so a `finish` running on another thread can be stopped (its running
    /// step or whole call is cancelled and `finish` returns an error).
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    /// The keybind was cancelled: the running step is cancelled and the rest dropped.
    pub fn cancel(mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.commands.take();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for Segments {
    fn drop(&mut self) {
        // Dropped without finish or cancel: stop the worker the same way as a cancel.
        if self.worker.is_some() {
            self.cancel.store(true, Ordering::SeqCst);
            self.commands.take();
        }
    }
}

/// The worker's state: the cleaned parts so far, the raw transcript and what is still waiting.
struct Worker {
    llm: Arc<dyn Llm>,
    input: RewriteInput,
    cancel: Arc<AtomicBool>,
    cleaned: Vec<String>,
    spoken: Vec<String>,
    waiting: String,
    steps: usize,
    failed: Option<String>,
    start_words: usize,
}

impl Worker {
    fn new(
        llm: Arc<dyn Llm>,
        input: RewriteInput,
        cancel: Arc<AtomicBool>,
        start_words: usize,
    ) -> Worker {
        Worker {
            llm,
            input,
            cancel,
            cleaned: Vec::new(),
            spoken: Vec::new(),
            waiting: String::new(),
            steps: 0,
            failed: None,
            start_words,
        }
    }

    fn run(mut self, commands: Receiver<Command>) {
        for command in commands {
            if self.cancel.load(Ordering::SeqCst) {
                return;
            }
            match command {
                Command::Push(segment) => {
                    self.add(&segment);
                    let started = word_count(&self.transcript()) >= self.start_words;
                    if started
                        && word_count(&self.waiting) >= MIN_SEGMENT_WORDS
                        && self.failed.is_none()
                    {
                        self.step();
                    }
                }
                Command::Sync(done) => {
                    let _ = done.send(());
                }
                Command::Finish(reply) => {
                    let _ = reply.send(self.finish());
                    return;
                }
            }
        }
    }

    fn add(&mut self, segment: &str) {
        let segment = segment.trim();
        if segment.is_empty() {
            return;
        }
        self.spoken.push(segment.to_string());
        if !self.waiting.is_empty() {
            self.waiting.push(' ');
        }
        self.waiting.push_str(segment);
    }

    fn transcript(&self) -> String {
        self.spoken.join(" ")
    }

    fn finish(&mut self) -> anyhow::Result<SegmentDraft> {
        let transcript = self.transcript();
        if transcript.is_empty() {
            bail!("there is nothing to rewrite");
        }
        if self.steps > 0 && self.failed.is_none() && !self.waiting.is_empty() {
            self.step();
        }
        // No step ran (under SEGMENT_START_WORDS): one whole call, as for a styled mode, which also
        // takes the no-model fast path when there is nothing to fix (decisions 42 and 47). A failed
        // step falls back to the same whole call on the whole transcript (the chief of staff's M3
        // ruling), so one bad step never fails the draft.
        if self.steps == 0 || self.failed.is_some() {
            if let Some(why) = self.failed.take() {
                eprintln!("whisper: a segment step failed ({why}); the draft is one whole call");
            }
            return self.whole(transcript);
        }
        let text = self
            .cleaned
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            bail!("the text model returned no draft");
        }
        // The steps together may still have lost the words: a step is judged against the parts it was
        // given, which earlier steps had already shortened, and a part goes through up to three.
        // What is kept is the transcript with its settled self-corrections resolved (VB TC-L1).
        let said = super::prepared(&transcript);
        // Decision 52's Gate L gap: the joined draft gets the aside pass, as a whole call does in
        // `rewrite::draft` (segment mode is light only).
        // It is judged before the aside pass, so what that takes out on purpose is no loss here.
        // Where it fails, that place goes back to the words said; when that is not enough, all of it.
        let retold = self.guards() && super::reworded_too_much(&self.input, &said, &text);
        let text = if retold {
            super::reworded::count_turned_down();
            super::mended(&self.input, &said, &text)
        } else {
            Some(text)
        };
        let text = match text {
            Some(text) if !(self.guards() && super::lost_words(&said, &text)) => {
                super::asides::drop_asides(self.llm.as_ref(), &text, &self.cancel)
            }
            _ => super::keep_input(&said),
        };
        Ok(self.draft(text, transcript))
    }

    /// Whether a reply that shrinks the words is kept out: a light edit without a context.
    fn guards(&self) -> bool {
        super::light_without_context(&self.input)
    }

    /// One whole call on the whole transcript (or the fast path), as `rewrite::draft` makes it.
    fn whole(&self, transcript: String) -> anyhow::Result<SegmentDraft> {
        let whole = RewriteInput {
            dictation: transcript.clone(),
            ..self.input.clone()
        };
        let text = super::draft(self.llm.as_ref(), &whole, &self.cancel, &mut |_: &str| {})?;
        Ok(self.draft(text, transcript))
    }

    fn draft(&self, text: String, transcript: String) -> SegmentDraft {
        SegmentDraft {
            missing: check_meaning(&transcript, &text),
            text,
            transcript,
            steps: self.steps,
        }
    }

    /// One step: the window and the waiting segment out, the revised parts in.
    fn step(&mut self) {
        let raw = std::mem::take(&mut self.waiting);
        let window = self.cleaned.len().saturating_sub(WINDOW);
        let mut parts: Vec<String> = self.cleaned[window..].to_vec();
        // t6-28: the segment's self-corrections that the cue rules settle are resolved first.
        parts.push(super::prepared(&raw));
        let prompt = segment_prompt(&self.input, &parts);
        match self.run_job(prompt) {
            Ok(reply) => {
                self.steps += 1;
                let revised = parse_parts(&reply, parts.len())
                    .unwrap_or_else(|| vec![joined(&reply, &parts)]);
                // Window A (p06): a step that answers the words instead of editing them keeps them.
                let revised = if self.guards() {
                    self.said_again(&parts, guard_step(&parts, revised))
                } else {
                    revised
                };
                self.cleaned.truncate(window);
                self.cleaned.extend(revised);
            }
            Err(e) => self.failed = Some(format!("{e:#}")),
        }
    }

    /// The revised parts, with the words back where the reply retells them (`super::reworded`). The
    /// window is judged as one text, since a step may move words between its parts; only then is it
    /// asked which part it was.
    fn said_again(&self, parts: &[String], revised: Vec<String>) -> Vec<String> {
        let retold = |said: &str, out: &str| super::reworded_too_much(&self.input, said, out);
        let said = parts.join(" ");
        if !retold(&said, &revised.join(" ")) {
            return revised;
        }
        super::reworded::count_turned_down();
        if revised.len() == parts.len() {
            let kept: Vec<String> = parts
                .iter()
                .zip(revised)
                .map(|(p, r)| {
                    if retold(p, &r) {
                        super::keep_input(p)
                    } else {
                        r
                    }
                })
                .collect();
            if !retold(&said, &kept.join(" ")) {
                return kept;
            }
        }
        parts.iter().map(|p| super::keep_input(p)).collect()
    }

    /// Runs one job to its end (never cancelled, except by `cancel`) and returns the reply.
    fn run_job(&self, prompt: Prompt) -> anyhow::Result<String> {
        // A step is a light edit: the low temperature (decision 43).
        let job = self
            .llm
            .submit_sampled(prompt, Priority::Dictation, Sampling::Light);
        let mut reply = String::new();
        loop {
            match job.tokens.recv_timeout(Duration::from_millis(50)) {
                Ok(token) => reply.push_str(&token),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.cancel.load(Ordering::SeqCst) {
                job.cancel();
                bail!("cancelled");
            }
        }
        match job.outcome() {
            Outcome::Done => Ok(reply),
            Outcome::Truncated => bail!("the step was cut off at the model's reply limit"),
            Outcome::Failed(why) => bail!("the text model failed: {why}"),
            other => bail!("the text model's job ended as {other:?}"),
        }
    }
}

/// A step's answer with the lost words put back (window A, p06; VB TC-L3 and the window's dilution):
/// each part that collapsed or lost a `$` or `%` is kept as it was said (tidied, as the whole call's
/// kept words are), so a part in a window with clean ones is not averaged away; and when the window
/// as a whole still collapsed (many small parts, or not one answer per part), all of its parts are
/// kept. (A lost `$` or `%` is also caught by the check at the end on the whole transcript; the
/// checks here keep the parts that later steps see the way they were said.)
fn guard_step(parts: &[String], revised: Vec<String>) -> Vec<String> {
    let lost = |said: &str, out: &str| {
        super::collapsed_counts(word_count(said), word_count(out)) || super::lost_symbols(said, out)
    };
    let all_kept = || -> Vec<String> { parts.iter().map(|p| super::keep_input(p)).collect() };
    if revised.len() == parts.len() {
        let kept: Vec<String> = parts
            .iter()
            .zip(revised)
            .map(|(p, r)| if lost(p, &r) { super::keep_input(p) } else { r })
            .collect();
        if lost(&parts.join(" "), &kept.join(" ")) {
            all_kept()
        } else {
            kept
        }
    } else if lost(&parts.join(" "), &revised.join(" ")) {
        all_kept()
    } else {
        revised
    }
}

/// A step's prompt: the light prefix (shared with whole-mode drafts, so it stays cached) plus the
/// segment rules; the parts, numbered, as the user message.
pub(crate) fn segment_prompt(input: &RewriteInput, parts: &[String]) -> Prompt {
    let prefix = format!(
        "{}\n\n{}",
        super::build_prompt(input).prefix,
        prompt::lf(SEGMENT.trim())
    );
    let suffix = parts
        .iter()
        .enumerate()
        .map(|(i, p)| format!("[{}] {}", i + 1, p.trim()).trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    Prompt { prefix, suffix }
}

/// The reply's parts, numbered 1 to `n` in order, each on its own line; a line without a number
/// continues the part before it. `None` when the reply doesn't have exactly those parts.
pub(crate) fn parse_parts(reply: &str, n: usize) -> Option<Vec<String>> {
    let mut parts: Vec<String> = Vec::new();
    for line in prompt::clean(reply).lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let numbered = line
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .and_then(|(num, text)| Some((num.trim().parse::<usize>().ok()?, text.trim())));
        match numbered {
            Some((num, text)) if num == parts.len() + 1 => parts.push(text.to_string()),
            Some(_) => return None,
            None => {
                let last = parts.last_mut()?;
                if !last.is_empty() {
                    last.push(' ');
                }
                last.push_str(line);
            }
        }
    }
    (parts.len() == n).then_some(parts)
}

/// A reply that doesn't hold every part, as one text, without the numbers the step gave its parts.
/// One goes only where it opens a line, in the order the parts were sent: the first number out of that
/// order starts a list of the edit's own, and from there on all stay. A number the user said at the
/// start of a part stays too, whether or not the reply has the step's in front of it.
fn joined(reply: &str, parts: &[String]) -> String {
    let (mut text, mut last, mut own_list) = (String::new(), 0, false);
    for line in prompt::clean(reply).lines() {
        let number = line
            .trim_start()
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .and_then(|(num, rest)| Some((num.trim().parse::<usize>().ok()?, rest.trim())));
        let sent = number.filter(|(k, rest)| {
            let mark = format!("[{k}]");
            let part = k.checked_sub(1).and_then(|i| parts.get(i));
            let said = part.is_some_and(|p| p.trim_start().starts_with(&mark));
            part.is_some() && *k > last && !own_list && (!said || rest.starts_with(&mark))
        });
        if let Some((k, _)) = sent {
            last = k;
        } else if number.is_some() {
            own_list = true;
        }
        if !text.is_empty() {
            text.push(if sent.is_some() { ' ' } else { '\n' });
        }
        text.push_str(sent.map_or(line, |(_, rest)| rest));
    }
    text.trim().to_string()
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::JobHandle;
    use crate::rewrite::{Kind, MissingKind};
    use std::sync::Mutex;

    /// How a scripted model answers a step: from the step's parts.
    type ReplyFn = Box<dyn Fn(&[String]) -> String + Send + Sync>;

    /// A model that answers each step with `reply(parts)`, and records each prompt. An aside pass
    /// (decision 52) gets `aside_reply` and is recorded apart, in `asides`.
    struct Scripted {
        reply: ReplyFn,
        got: Mutex<Vec<Prompt>>,
        sampled: Mutex<Vec<Sampling>>,
        aside_reply: Mutex<String>,
        asides: Mutex<Vec<String>>,
    }

    impl Scripted {
        fn aside(&self, prompt: &Prompt) -> Option<JobHandle> {
            if prompt.prefix != crate::rewrite::asides::aside_prompt("").prefix {
                return None;
            }
            self.asides.lock().unwrap().push(prompt.suffix.clone());
            let (tx, rx) = crossbeam_channel::unbounded();
            tx.send(self.aside_reply.lock().unwrap().clone()).unwrap();
            Some(JobHandle::done(rx, Arc::new(AtomicBool::new(false))))
        }
    }

    impl Llm for Scripted {
        fn submit(&self, prompt: Prompt, _prio: Priority) -> JobHandle {
            if let Some(job) = self.aside(&prompt) {
                return job;
            }
            let parts: Vec<String> = prompt
                .suffix
                .lines()
                .map(|l| l.split_once("] ").map_or("", |(_, t)| t).to_string())
                .collect();
            let (tx, rx) = crossbeam_channel::unbounded();
            let reply = (self.reply)(&parts);
            // In small pieces, as a stream.
            let chars: Vec<char> = reply.chars().collect();
            for piece in chars.chunks(5) {
                tx.send(piece.iter().collect()).unwrap();
            }
            self.got.lock().unwrap().push(prompt);
            JobHandle::done(rx, Arc::new(AtomicBool::new(false)))
        }
        fn prefill(&self, _prefix: &str) {}

        fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
            if let Some(job) = self.aside(&prompt) {
                return job;
            }
            self.sampled.lock().unwrap().push(sampling);
            self.submit(prompt, prio)
        }
    }

    fn scripted(reply: impl Fn(&[String]) -> String + Send + Sync + 'static) -> Arc<Scripted> {
        Arc::new(Scripted {
            reply: Box::new(reply),
            got: Mutex::new(Vec::new()),
            sampled: Mutex::new(Vec::new()),
            aside_reply: Mutex::new("NONE".into()),
            asides: Mutex::new(Vec::new()),
        })
    }

    /// Numbered lines from parts.
    fn numbered(parts: &[&str]) -> String {
        parts
            .iter()
            .enumerate()
            .map(|(i, p)| format!("[{}] {p}", i + 1).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Copies the earlier parts and capitalises the new one, adding a full stop.
    fn copy_and_tidy(parts: &[String]) -> String {
        let mut out: Vec<String> = parts[..parts.len() - 1].to_vec();
        let new = parts.last().unwrap().replace("um ", "");
        let mut c = new.chars();
        let first = c
            .next()
            .map(|f| f.to_uppercase().collect::<String>())
            .unwrap_or_default();
        out.push(format!("{first}{}.", c.as_str()));
        numbered(&out.iter().map(String::as_str).collect::<Vec<_>>())
    }

    fn input(mode: &str) -> RewriteInput {
        RewriteInput {
            mode: mode.into(),
            rules: String::new(),
            comments: vec![],
            context: None,
            dictation: String::new(),
            kind: Kind::Basic,
        }
    }

    /// Steps from the first segment (the step tests' short dictations are under the step start).
    fn run(llm: Arc<Scripted>, segments: &[&str]) -> SegmentDraft {
        let s = Segments::start_with(llm, input("basic"), 0).unwrap();
        for seg in segments {
            s.push(seg);
        }
        s.finish().unwrap()
    }

    #[test]
    fn segments_join_in_order() {
        let llm = scripted(copy_and_tidy);
        let d = run(
            llm.clone(),
            &[
                "um first we fix the login page today",
                "then we ship the release on friday",
                "and after that we plan the next sprint",
            ],
        );
        assert_eq!(
            d.text,
            "First we fix the login page today. Then we ship the release on friday. And after that we plan the next sprint."
        );
        assert_eq!(d.steps, 3);
        assert_eq!(
            d.transcript,
            "um first we fix the login page today then we ship the release on friday and after that we plan the next sprint"
        );
        // Each step is a Dictation job on the shared light prefix plus the segment rules.
        let got = llm.got.lock().unwrap();
        let light = crate::rewrite::build_prompt(&input("basic")).prefix;
        assert!(got.iter().all(|p| p.prefix.starts_with(&light)));
        assert!(got[0].prefix.ends_with(&prompt::lf(SEGMENT.trim())));
        // Every step samples as a light edit (decision 43).
        assert_eq!(*llm.sampled.lock().unwrap(), vec![Sampling::Light; 3]);
    }

    // d263: no aside cue in the joined draft, no aside request.
    #[test]
    fn the_joined_steps_make_no_aside_request_without_a_cue() {
        let llm = scripted(copy_and_tidy);
        *llm.aside_reply.lock().unwrap() = "What a week it has been for all of us".into();
        let d = run(
            llm.clone(),
            &[
                "um the van is late again this morning",
                "what a week it has been for all of us",
                "so please start the meeting without me",
            ],
        );
        assert!(d.missing.is_empty(), "{:?}", d.missing);
        assert!(llm.asides.lock().unwrap().is_empty());
    }

    // Decision 52's Gate L gap: the joined steps get the aside pass, once, on the whole draft. The aside
    // segment is six words or more (MIN_SEGMENT_WORDS): a shorter one is joined to the next segment
    // before the step runs, so it would no longer be a clause of its own.
    #[test]
    fn the_joined_steps_get_the_aside_pass() {
        let llm = scripted(copy_and_tidy);
        *llm.aside_reply.lock().unwrap() = "Bear with me hold on let me think".into();
        let d = run(
            llm.clone(),
            &[
                "um the van is late again this morning",
                "bear with me hold on let me think",
                "so please start the meeting without me",
            ],
        );
        assert_eq!(
            d.text,
            "The van is late again this morning. So please start the meeting without me."
        );
        assert!(d.missing.is_empty(), "{:?}", d.missing);
        assert_eq!(
            *llm.asides.lock().unwrap(),
            vec!["The van is late again this morning. Bear with me hold on let me think. So please start the meeting without me.".to_string()]
        );
    }

    // M3 (the chief of staff's ruling): a failed step doesn't fail the draft. The steps stop, and
    // at Enter the draft is one whole call on the whole transcript.
    #[test]
    fn failed_step_falls_back_to_one_whole_call() {
        struct FailSecondStep {
            steps: Mutex<usize>,
            whole: Mutex<Vec<Prompt>>,
        }
        impl Llm for FailSecondStep {
            fn submit(&self, prompt: Prompt, _prio: Priority) -> JobHandle {
                let (tx, rx) = crossbeam_channel::unbounded::<String>();
                if prompt.prefix.ends_with(&prompt::lf(SEGMENT.trim())) {
                    let mut n = self.steps.lock().unwrap();
                    *n += 1;
                    if *n == 2 {
                        let (otx, outcome) = crossbeam_channel::bounded(1);
                        otx.send(Outcome::Failed("the server went away".into()))
                            .unwrap();
                        drop(tx);
                        return JobHandle {
                            tokens: rx,
                            cancel: Arc::new(AtomicBool::new(false)),
                            outcome,
                        };
                    }
                    tx.send("[1] First we fix the login page today.".into())
                        .unwrap();
                } else {
                    self.whole.lock().unwrap().push(prompt);
                    tx.send("First, fix the login page today; ship the release on Friday; then plan the next sprint.".into())
                        .unwrap();
                }
                JobHandle::done(rx, Arc::new(AtomicBool::new(false)))
            }
            fn prefill(&self, _prefix: &str) {}
        }
        let llm = Arc::new(FailSecondStep {
            steps: Mutex::new(0),
            whole: Mutex::new(Vec::new()),
        });
        let s = Segments::start_with(llm.clone(), input("basic"), 0).unwrap();
        s.push("um first we fix the login page today");
        s.push("then we ship the release on friday");
        s.push("and after that we plan the next sprint");
        let d = s.finish().expect("a failed step falls back to one call");
        assert_eq!(
            d.text,
            "First, fix the login page today; ship the release on Friday; then plan the next sprint."
        );
        assert_eq!(
            *llm.steps.lock().unwrap(),
            2,
            "no step after the failed one"
        );
        let whole = llm.whole.lock().unwrap();
        assert_eq!(
            whole.len(),
            1,
            "one whole call (no aside cue in its draft, d263)"
        );
        assert!(
            whole[0]
                .suffix
                .contains("um first we fix the login page today then we ship the release"),
            "{}",
            whole[0].suffix
        );
    }

    #[test]
    fn segment_step_may_revise_last_two() {
        let llm = scripted(copy_and_tidy);
        run(
            llm.clone(),
            &[
                "one two three four five six",
                "seven eight nine ten eleven twelve",
                "thirteen fourteen fifteen sixteen seventeen eighteen",
                "nineteen twenty twenty-one twenty-two twenty-three twenty-four",
            ],
        );
        let got = llm.got.lock().unwrap();
        let lines: Vec<usize> = got.iter().map(|p| p.suffix.lines().count()).collect();
        // The window grows to 2 cleaned parts plus the new one, never more.
        assert_eq!(lines, vec![1, 2, 3, 3]);
        // The last step sees parts 2 and 3 (cleaned), not part 1.
        assert!(
            got[3].suffix.starts_with("[1] Seven eight"),
            "{}",
            got[3].suffix
        );
        assert!(got[3].suffix.contains("[3] nineteen twenty"));
        assert!(!got[3].suffix.contains("One two"));
    }

    #[test]
    fn segment_correction_reaches_back() {
        // The worked example, spoken in two segments (each 6 words or more, so each is a
        // step): the second takes back the first's choice.
        let llm = scripted(|parts| {
            if parts.len() == 1 {
                numbered(&["Make me a French menu"])
            } else {
                numbered(&["Make me a Spanish menu.", ""])
            }
        });
        let d = run(
            llm.clone(),
            &[
                "make me a french menu, ummm",
                "actually no not french make it spanish",
            ],
        );
        // The second step saw the first part, so it could revise it.
        assert!(llm.got.lock().unwrap()[1]
            .suffix
            .starts_with("[1] Make me a French menu\n[2] actually no"));
        assert_eq!(d.text, "Make me a Spanish menu.");
        assert_eq!(d.steps, 2);
    }

    /// t6-28: a step sends its segment with a settled self-correction resolved; the meaning check
    /// still reads the transcript as said.
    #[test]
    fn a_step_gets_the_self_correction_resolved() {
        let llm = scripted(copy_and_tidy);
        let d = run(
            llm.clone(),
            &["send the report on Thursday, actually no, Friday afternoon"],
        );
        assert_eq!(
            llm.got.lock().unwrap()[0].suffix,
            "[1] send the report on Friday afternoon"
        );
        assert_eq!(
            d.transcript,
            "send the report on Thursday, actually no, Friday afternoon"
        );
        assert!(d.missing.is_empty(), "{:?}", d.missing);
    }

    #[test]
    fn check_meaning_runs_on_whole_draft() {
        // A step loses "3" from an earlier, already frozen part: the whole-draft check still sees it.
        let llm = scripted(|parts| {
            let mut out: Vec<String> = parts.to_vec();
            for p in &mut out {
                *p = p.replace(" 3 ", " ");
            }
            numbered(&out.iter().map(String::as_str).collect::<Vec<_>>())
        });
        let d = run(
            llm,
            &[
                "please bring the 3 reports to the meeting",
                "and the budget sheet for the quarter too",
                "and book the room on the second floor",
                "and tell Ana the call moved to Friday",
            ],
        );
        assert!(!d.text.contains(" 3 "), "{}", d.text);
        assert!(
            d.missing
                .iter()
                .any(|m| m.kind == MissingKind::Number && m.text == "3"),
            "{:?}",
            d.missing
        );
    }

    #[test]
    fn short_segment_waits_for_the_next() {
        let llm = scripted(copy_and_tidy);
        let d = run(
            llm.clone(),
            &["um okay so", "we move the launch to next week"],
        );
        assert_eq!(d.steps, 1, "joined into one step");
        assert_eq!(
            llm.got.lock().unwrap()[0].suffix,
            "[1] um okay so we move the launch to next week"
        );
        assert_eq!(d.text, "Okay so we move the launch to next week.");
    }

    #[test]
    fn clean_short_dictation_takes_the_fast_path() {
        let llm = scripted(copy_and_tidy);
        let d = run(llm.clone(), &["I'll be there by 6"]);
        assert_eq!(d.text, "I'll be there by 6.");
        assert_eq!(d.steps, 0);
        assert!(llm.got.lock().unwrap().is_empty());
    }

    #[test]
    fn unparsed_reply_replaces_the_window() {
        let llm = scripted(|parts| {
            if parts.len() == 1 {
                numbered(&["First part here, all of it."])
            } else {
                "First part here, all of it; second part now, with more words.".to_string()
            }
        });
        let d = run(
            llm,
            &[
                "first part here all of it okay",
                "second part comes now with more words",
            ],
        );
        assert_eq!(
            d.text,
            "First part here, all of it; second part now, with more words."
        );
    }

    #[test]
    fn parse_parts_reads_numbered_lines() {
        assert_eq!(
            parse_parts("[1] Hi there.\n[2] Second\npart.\n[3]", 3),
            Some(vec![
                "Hi there.".into(),
                "Second part.".into(),
                String::new()
            ])
        );
        assert_eq!(parse_parts("[1] a\n[3] c", 2), None, "a number skipped");
        assert_eq!(parse_parts("[1] a", 2), None, "too few");
        assert_eq!(parse_parts("no numbers", 1), None);
        // clean() runs first: an aside line goes.
        assert_eq!(
            parse_parts("Here is the rewritten text:\n[1] a", 1),
            Some(vec!["a".into()])
        );
    }

    /// The model joins two parts into one line: the numbers it gave back are not part of the text, in the
    /// draft or in what the next step is given.
    #[test]
    fn a_reply_with_fewer_parts_keeps_no_numbers() {
        let llm = scripted(|parts| match parts.len() {
            1 => numbered(&["The train leaves at nine today."]),
            2 => "[1] The train leaves at nine today. We meet at the front door.".to_string(),
            _ => panic!("a joined reply is one part"),
        });
        let s = Segments::start_with(llm.clone(), input("basic"), 0).unwrap();
        s.push("the train leaves at nine today");
        s.push("we meet at the front door");
        s.wait_idle();
        let d = s.finish().unwrap();
        assert_eq!(llm.got.lock().unwrap().len(), 2, "each sentence was a step");
        assert_eq!(
            d.text,
            "The train leaves at nine today. We meet at the front door."
        );
    }

    /// Only a number the step sent goes, and only where it opens a part: the user's own "[1]" and a list
    /// the edit makes stay as they are.
    #[test]
    fn only_the_steps_own_numbers_go() {
        for (parts, reply, want) in [
            // Three parts given, two lines back.
            (
                vec!["one here", "two here", "and three"],
                "[1] One here.\n[2] Two here,\nand three.",
                "One here. Two here,\nand three.",
            ),
            (vec!["a", "b", "c"], "[1] A.\n[3] C.", "A. C."),
            // Said by the user: at the start of a part, with and without the step's number, and inside.
            (
                vec!["[1] is the note", "b"],
                "[1] [1] is the note, b.",
                "[1] is the note, b.",
            ),
            (
                vec!["[1] is the note", "b"],
                "[1] is the note, b.",
                "[1] is the note, b.",
            ),
            (
                vec!["see note [2]", "b"],
                "[1] See note [2], b.",
                "See note [2], b.",
            ),
            // A list the edit makes, with any kind of number.
            (
                vec!["we need milk and eggs", "b"],
                "[1] We need:\n[1] Milk\n[2] Eggs, b.",
                "We need:\n[1] Milk\n[2] Eggs, b.",
            ),
            (
                vec!["we need milk and eggs", "b"],
                "[1] We need:\n1. Milk\n2. Eggs, b.",
                "We need:\n1. Milk\n2. Eggs, b.",
            ),
            // Without a number a line stays as it is, its indent and the blank line before it too.
            (
                vec!["a", "b"],
                "[1] A:\n\n- one\n  - two",
                "A:\n\n- one\n  - two",
            ),
            // Never sent: there was no third part.
            (
                vec!["a", "b"],
                "[3] is the note\n- a line",
                "[3] is the note\n- a line",
            ),
        ] {
            let parts: Vec<String> = parts.iter().map(|p| p.to_string()).collect();
            assert_eq!(joined(reply, &parts), want, "{reply:?}");
        }
    }

    #[test]
    fn styled_modes_stay_one_call() {
        let llm = scripted(copy_and_tidy);
        let mut i = input("email");
        i.kind = Kind::Mode;
        assert!(Segments::start(llm.clone(), i).is_err());
        let mut ai = input("AI prompt");
        ai.kind = Kind::Mode;
        assert!(
            Segments::start(llm, ai).is_ok(),
            "AI prompt is light (decision 43)"
        );
    }

    #[test]
    fn wait_idle_returns_after_the_steps_so_far() {
        let llm = scripted(copy_and_tidy);
        let s = Segments::start_with(llm.clone(), input("basic"), 0).unwrap();
        s.push("first we fix the login page today");
        s.push("then we ship the release on friday");
        s.wait_idle();
        assert_eq!(llm.got.lock().unwrap().len(), 2);
        s.push("and that is all");
        let d = s.finish().unwrap();
        assert_eq!(d.steps, 3, "the short last segment runs at Enter");
    }

    // Decision 47: under the step start, no steps while talking; one whole call at Enter.
    #[test]
    fn short_dictation_is_one_call() {
        let llm = scripted(|_| {
            "First, fix the login page today; ship the release on Friday; then plan the next sprint.".to_string()
        });
        let s = Segments::start(llm.clone(), input("basic")).unwrap();
        for seg in [
            "um first we fix the login page today",
            "then we ship the release on friday",
            "and after that we plan the next sprint",
        ] {
            s.push(seg);
        }
        s.wait_idle();
        assert!(
            llm.got.lock().unwrap().is_empty(),
            "no step under the step start"
        );
        let d = s.finish().unwrap();
        assert_eq!(d.steps, 0);
        assert_eq!(
            d.text,
            "First, fix the login page today; ship the release on Friday; then plan the next sprint."
        );
        let got = llm.got.lock().unwrap();
        assert_eq!(got.len(), 1);
        // The whole-mode light prompt, with the whole transcript as the user message.
        let whole = RewriteInput {
            dictation: d.transcript.clone(),
            ..input("basic")
        };
        assert_eq!(got[0], crate::rewrite::build_prompt(&whole));
        assert_eq!(*llm.sampled.lock().unwrap(), vec![Sampling::Light]);
    }

    #[test]
    fn steps_start_at_the_step_start() {
        let llm = scripted(copy_and_tidy);
        let s = Segments::start(llm.clone(), input("basic")).unwrap();
        let ten = |k: usize| {
            (1..=10)
                .map(|w| format!("w{k}x{w}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // The push that reaches SEGMENT_START_WORDS starts the first step.
        let n0 = SEGMENT_START_WORDS.div_ceil(10);
        for k in 1..n0 {
            s.push(&ten(k));
        }
        s.wait_idle();
        assert!(
            llm.got.lock().unwrap().is_empty(),
            "under the start: no step yet"
        );
        s.push(&ten(n0));
        s.wait_idle();
        {
            let got = llm.got.lock().unwrap();
            assert_eq!(got.len(), 1, "at the start: the first step");
            // It takes everything said so far as one part.
            assert!(got[0].suffix.starts_with("[1] w1x1 "), "{}", got[0].suffix);
            let last = format!("w{n0}x10");
            assert!(got[0].suffix.ends_with(&last), "{}", got[0].suffix);
        }
        s.push(&ten(n0 + 1));
        let d = s.finish().unwrap();
        assert_eq!(d.steps, 2);
    }

    /// Decision 105: the light edit at its best quality, the whole call below 60 words: a dictation of
    /// the user's paragraph length (44-60 words) runs no steps while they talk, and Enter makes one
    /// whole call. The steps start at 60 words.
    #[test]
    fn a_dictation_under_60_words_is_one_whole_call() {
        let llm = scripted(copy_and_tidy);
        let s = Segments::start(llm.clone(), input("basic")).unwrap();
        let ten = |k: usize| {
            (1..=10)
                .map(|w| format!("w{k}x{w}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        for k in 1..=5 {
            s.push(&ten(k));
        }
        s.wait_idle();
        assert!(llm.got.lock().unwrap().is_empty(), "50 words: no step");
        s.push(&ten(6));
        s.wait_idle();
        assert!(
            !llm.got.lock().unwrap().is_empty(),
            "60 words: the steps have started"
        );
        s.cancel();
    }
    #[test]
    fn cancel_drops_pending_steps() {
        let llm = scripted(copy_and_tidy);
        let s = Segments::start(llm.clone(), input("basic")).unwrap();
        s.cancel();
        assert!(llm.got.lock().unwrap().is_empty());
    }

    /// Window A (p06): a step that answers the words instead of editing them keeps the words.
    #[test]
    fn a_step_that_answers_the_words_keeps_them() {
        let said = (1..=25)
            .map(|w| format!("w{w}"))
            .collect::<Vec<_>>()
            .join(" ");
        let llm = scripted(|_| "[1] Here is a short summary.".to_string());
        let d = run(llm, &[said.as_str()]);
        assert_eq!(d.steps, 1);
        assert_eq!(
            d.text,
            super::super::tidy(&said),
            "the words, tidied, not the answer"
        );
    }

    /// Steps too small for their own check can still lose the words together.
    #[test]
    fn steps_that_lose_the_words_together_keep_the_transcript() {
        let ten = |k: usize| {
            (1..=8)
                .map(|w| format!("w{k}x{w}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // Each step turns every part it is given into "Ok.": 9 to 17 words in, never over 20.
        let llm = scripted(|parts| numbered(&parts.iter().map(|_| "Ok.").collect::<Vec<_>>()));
        let segs: Vec<String> = (1..=4).map(ten).collect();
        let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
        let d = run(llm, &refs);
        assert!(d.steps >= 2);
        assert_eq!(
            d.text,
            super::super::tidy(&segs.join(" ")),
            "the transcript, not the Oks"
        );
    }

    /// The whole call (a dictation under the step start) is guarded too.
    #[test]
    fn the_whole_call_that_answers_the_words_keeps_them() {
        let said = "um summarize the transcript below in five bullet points keep every name date and number exactly as written and dont add anything that isnt in the text if the speaker corrects themselves keep only the corrected version";
        let llm = scripted(|_| "Here is a short summary of the call.".to_string());
        let s = Segments::start(llm.clone(), input("basic")).unwrap();
        s.push(said);
        let d = s.finish().unwrap();
        assert_eq!(d.steps, 0);
        assert_eq!(d.text, super::super::tidy(said));
    }

    /// A confirmed context may ask for a shorter text.
    #[test]
    fn a_context_may_shorten_the_words() {
        let said = (1..=25)
            .map(|w| format!("w{w}"))
            .collect::<Vec<_>>()
            .join(" ");
        let llm = scripted(|_| "[1] Short.".to_string());
        let mut i = input("basic");
        i.context = Some("one word please".into());
        let s = Segments::start_with(llm, i, 0).unwrap();
        s.push(&said);
        assert_eq!(s.finish().unwrap().text, "Short.");
    }

    /// VB TC-L1: the steps together keep the transcript with its settled self-corrections resolved.
    #[test]
    fn steps_that_lose_the_words_keep_the_self_corrections_settled() {
        let segs = [
            "let's meet at three pm, no wait, four pm in the office",
            "to go over the plan for the launch and then",
            "we will walk through the budget and the schedule",
            "with everyone who is coming along on the day",
        ];
        let llm = scripted(|parts| numbered(&parts.iter().map(|_| "Ok.").collect::<Vec<_>>()));
        let d = run(llm, &segs);
        assert!(d.steps >= 2);
        assert!(!d.text.contains("no wait"), "{}", d.text);
        assert!(d.text.contains("four pm"), "{}", d.text);
    }

    /// CoS ruling on window B (p10): a step that loses a $ keeps its parts.
    #[test]
    fn a_step_that_loses_a_dollar_keeps_its_parts() {
        let said = "the budget for the test devices is $1,200";
        let llm = scripted(|_| "[1] The budget for the test devices is 1200.".to_string());
        let d = run(llm, &[said]);
        assert_eq!(d.steps, 1);
        assert!(d.text.contains("$1,200"), "{}", d.text);
    }

    /// One collapsed step among clean ones: the words as a whole are still over half there, so only
    /// the step's own check keeps its part (the check at the end passes the total).
    #[test]
    fn one_collapsed_step_among_clean_ones_keeps_its_part() {
        let long: String = (1..=25)
            .map(|w| format!("a{w}"))
            .collect::<Vec<_>>()
            .join(" ");
        let ten = |k: usize| {
            (1..=10)
                .map(|w| format!("b{k}x{w}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // A part of 20 words or more comes back as its first two words and "short"; the rest as said.
        let llm = scripted(|parts| {
            let out: Vec<String> = parts
                .iter()
                .map(|p| {
                    let w: Vec<&str> = p.split_whitespace().collect();
                    if w.len() >= 20 {
                        format!("{} {} short", w[0], w[1])
                    } else {
                        p.clone()
                    }
                })
                .collect();
            numbered(&out.iter().map(String::as_str).collect::<Vec<_>>())
        });
        let segs = [long.clone(), ten(1), ten(2), ten(3), ten(4)];
        let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
        let d = run(llm, &refs);
        assert!(d.steps >= 2);
        assert!(
            d.text.contains("a25"),
            "the collapsed step's words are kept: {}",
            d.text
        );
        // VB TC-L3: the kept part is tidied (capital, full stop), as the whole call's kept words are.
        assert!(d.text.starts_with("A1 a2 "), "{}", d.text);
    }

    /// A step whose reply retells the new part, at about its length, keeps it as said; the parts before
    /// it stay as edited.
    /// Each step stays under the limit against the part it was given, which was already shortened.
    #[test]
    fn small_losses_that_add_up_keep_the_words() {
        let first = "the caretaker opens the cellar at seven and the painters bring brushes ladders buckets paper tape rollers sheets gloves masks rags lamps hooks wires plugs screws and glue";
        let steps = [
            first.replace("brushes ladders buckets paper tape rollers ", ""),
            first.replace(
                "brushes ladders buckets paper tape rollers sheets gloves masks rags lamps hooks ",
                "",
            ),
            "the caretaker opens the cellar at seven and the painters bring glue".to_string(),
        ];
        for (a, b) in [first.to_string()].iter().chain(&steps).zip(&steps) {
            assert!(
                !super::super::reworded_too_much(&input("basic"), a, b),
                "one step alone is fine"
            );
        }
        let n = Mutex::new(0);
        let shorter = steps.clone();
        let llm = scripted(move |parts| {
            let mut out = parts.to_vec();
            let mut n = n.lock().unwrap();
            if let Some(p) = out.iter_mut().find(|p| p.starts_with("the caretaker")) {
                *p = shorter[*n].clone();
            }
            *n += 1;
            numbered(&out.iter().map(String::as_str).collect::<Vec<_>>())
        });
        let rest = [
            "then the plumber checks both pipes behind the kitchen wall",
            "and the neighbours keep their bicycles away from the gate",
        ];
        let d = run(llm, &[first, rest[0], rest[1]]);
        assert_eq!(
            d.text,
            super::super::tidy(&format!("{first} {} {}", rest[0], rest[1]))
        );
    }

    /// Two things rightly taken out next to each other look like one great loss: they stay as said,
    /// and the rest of the edit stands.
    #[test]
    fn a_place_that_fails_goes_back_alone() {
        let said = [
            "um the van is booked for friday morning and the boxes are packed and stand by the door",
            "please bring the long ladder and the spare keys it is a strange story about my uncle and his boat",
            "not the blue paint that one has dried out completely take the white paint from the shelf in the cellar",
            "and um tell omar that the neighbours need the gate open until six on saturday",
            "um the painters start on monday and they need the cellar key before eight in the morning",
        ];
        let edits = [
            "The van is booked for Friday morning and the boxes are packed and stand by the door.",
            "Please bring the long ladder and the spare keys.",
            "Take the white paint from the shelf in the cellar.",
            "Tell Omar that the neighbours need the gate open until six on Saturday.",
            "The painters start on Monday and they need the cellar key before eight in the morning.",
        ];
        let llm = scripted(move |parts| {
            let edit = |p: &String| said.iter().position(|s| s == p).map(|k| edits[k]);
            let out: Vec<&str> = parts.iter().map(|p| edit(p).unwrap_or(p)).collect();
            numbered(&out)
        });
        let d = run(llm, &said);
        assert_eq!(
            d.text,
            format!(
                "{} {} It is a strange story about my uncle and his boat not the blue paint that one has dried out completely. {} {} {}",
                edits[0], edits[1], edits[2], edits[3], edits[4]
            )
        );
    }

    /// The side remarks go after the last check of the words, so what they take out can't trip it.
    #[test]
    fn side_remarks_cut_on_purpose_do_not_trip_the_last_check() {
        let remarks = "Long story short, how do I put this, what was I going to say, let me think, hold on, bear with me.";
        let words = "The painters start on Friday and they need the cellar key before eight.";
        let llm = scripted(|parts| numbered(&parts.iter().map(String::as_str).collect::<Vec<_>>()));
        *llm.aside_reply.lock().unwrap() = remarks.into();
        let said = [words, remarks, "Please tell Omar that the ladder is in the shed now and that the neighbours have asked for it twice this week."];
        let without = format!("{} {}", said[0], said[2]);
        assert!(
            super::super::reworded_too_much(&input("basic"), &said.join(" "), &without),
            "judged after the cut it would be a loss"
        );
        let d = run(llm, &said);
        assert_eq!(d.text, without);
    }

    #[test]
    fn a_step_that_retells_a_part_keeps_its_words() {
        let note = "hi Dana the boiler man came at noon and he said the pump is worn so he ordered a new one";
        let llm = scripted(move |parts| {
            let mut out: Vec<String> = parts.to_vec();
            if let Some(p) = out.iter_mut().find(|p| p.starts_with("hi Dana")) {
                *p = "The communication reported that the technician visited around midday, that the pump requires replacement.".into();
            }
            numbered(&out.iter().map(String::as_str).collect::<Vec<_>>())
        });
        let d = run(llm, &["Summarize the note below in two lines.", note]);
        assert_eq!(
            d.text,
            format!(
                "Summarize the note below in two lines. {}",
                super::super::tidy(note)
            )
        );
    }

    /// A step may move words between its parts and apply a correction across them.
    #[test]
    fn a_step_may_move_words_between_its_parts() {
        let llm = scripted(|parts| {
            match parts.len() {
            1 => "[1] Please book the small room for the team lunch".into(),
            _ => "[1] Please book the big room for the team lunch on Monday at noon, near the lift.\n[2]".into(),
        }
        });
        let d = run(
            llm,
            &[
                "please book the small room for the team lunch",
                "no the big room on Monday at noon near the lift",
            ],
        );
        assert_eq!(
            d.text,
            "Please book the big room for the team lunch on Monday at noon, near the lift."
        );
    }

    /// The reply lost its numbers: the window is judged as one text.
    #[test]
    fn a_reply_without_its_parts_is_judged_as_one_text() {
        let note = "hi Dana the boiler man came at noon and he said the pump is worn so he ordered a new one";
        let llm = scripted(|_| {
            "The communication reported that the technician visited around midday and that the pump requires replacement soon.".into()
        });
        assert_eq!(run(llm, &[note]).text, super::super::tidy(note));
    }
}
