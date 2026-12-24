//! The one job queue in front of llama-server (`--parallel 1`, one cache slot). Rules (t6 "Rules every
//! plan shares"):
//! - Classes, highest first: Dictation, Meeting, Rulesheet. One request at a time.
//! - While a dictation session is open, no Meeting or Rulesheet job starts.
//! - A Dictation job (or prefill) preempts a running Meeting or Rulesheet job: it is stopped and put
//!   back at the front of its class, to restart from scratch.
//! - At most one prefill is pending; a newer one replaces it. Prefill is a no-op unless prefix reuse is on.
//! - Waiting Meeting jobs with the same prefix and the same merge key (the meeting id, given with
//!   `submit_keyed`) pile up into one larger job, kept within ctx_size. Two meetings never merge, and a
//!   job sent with plain `submit` never merges (VB M2).
//!   The newest handle gets the merged reply; the older handles close with no tokens and `Merged`.
//! - Rulesheet starts only after the queue has been idle for 60 s.
//!
//! Dictation tokens stream as they come. Meeting and Rulesheet replies arrive whole when the job
//! finishes, so a preempted restart never sends a token twice. A Meeting or Rulesheet reply cut off at
//! the length cap is dropped (the handle closes empty), so a half reply is never taken for a whole one.
//! Every handle then gets its `Outcome` (VB H2): a failed or cut-short Dictation job says so, so the
//! overlay shows an error card instead of a partial draft.

use super::client::{Client, End, Transport, MAX_REPLY_TOKENS};
use super::{JobHandle, Llm, Outcome, Priority, Prompt, Recorded, Sampling, Temperatures};
use crate::tokens::estimate;
use crossbeam_channel::Sender;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const RULESHEET_IDLE: Duration = Duration::from_secs(60);
const CTX_SIZE: usize = 4096;
/// How long a failed request waits before the worker takes the next job (the server may be loading).
const RETRY_PAUSE: Duration = Duration::from_millis(500);

struct Job {
    prompt: Prompt,
    prio: Priority,
    tx: Sender<String>,
    cancel: Arc<AtomicBool>,
    outcome: Sender<Outcome>,
    /// Only jobs with the same key merge; `None` never merges.
    merge_key: Option<String>,
    /// How to sample its reply (decision 43).
    sampling: Sampling,
    /// The reply's cap in tokens: `MAX_REPLY_TOKENS`, or more for a final meeting summary (LF-M1).
    reply_cap: u32,
}

struct State {
    /// Waiting jobs, one queue per class (index = class order).
    waiting: [VecDeque<Job>; 3],
    prefill: Option<String>,
    dictation_open: bool,
    /// The class of the running job and its preempt flag.
    running: Option<(Priority, Arc<AtomicBool>)>,
    /// Last time a non-Rulesheet job was submitted or finished, or a prefill ran.
    last_activity: Instant,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    prefix_reuse: AtomicBool,
    rulesheet_idle: Mutex<Duration>,
    ctx_size: Mutex<usize>,
    /// The temperature each sampling sends (decision 43).
    temperatures: Mutex<Temperatures>,
}

/// The queue. Dropping it stops the worker after the running request.
pub struct Queue {
    shared: Arc<Shared>,
}

fn class(p: Priority) -> usize {
    match p {
        Priority::Dictation => 0,
        Priority::Meeting => 1,
        Priority::Rulesheet => 2,
    }
}

impl Queue {
    /// A queue sending to the llama-server at `server_url`. Prefix reuse starts off.
    pub fn new(server_url: String) -> Queue {
        Queue::through(Box::new(Client::new(server_url)))
    }

    /// A queue for a model on a server the user picked. It serves one feature, so nothing else
    /// waits for or stops its jobs, and a rulesheet needn't wait for the PC to be idle. `ctx` is how
    /// much the model reads: waiting parts of one meeting merge within it, as they do for the
    /// built-in model.
    pub fn remote(model: crate::providers::TextModel, ctx: usize) -> Queue {
        Queue::through(Box::new(model))
            .with_ctx_size(ctx)
            .with_rulesheet_idle(Duration::ZERO)
    }

    fn through(client: Box<dyn Transport>) -> Queue {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                waiting: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
                prefill: None,
                dictation_open: false,
                running: None,
                last_activity: Instant::now(),
                shutdown: false,
            }),
            wake: Condvar::new(),
            prefix_reuse: AtomicBool::new(false),
            rulesheet_idle: Mutex::new(RULESHEET_IDLE),
            ctx_size: Mutex::new(CTX_SIZE),
            temperatures: Mutex::new(Temperatures::default()),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("whisper-llm-queue".into())
            .spawn(move || run(&worker, client.as_ref()))
            .expect("starting the text model queue");
        Queue { shared }
    }

    /// The queue the app uses: prefix reuse and the context size from the recorded launch setting
    /// (planner #21: 8192 from the spike; Meeting chunks merge within it).
    pub fn from_recorded(server_url: String, r: &Recorded) -> Queue {
        let default = Temperatures::default();
        Queue::new(server_url)
            .with_prefix_reuse(r.prefix_reuse)
            .with_ctx_size(r.ctx_size as usize)
            .with_temperatures(Temperatures {
                light: r.light_temperature.unwrap_or(default.light),
                styled: r.styled_temperature.unwrap_or(default.styled),
            })
    }

    /// The temperature each sampling sends (from the model's `recorded.toml` section).
    pub fn with_temperatures(self, t: Temperatures) -> Queue {
        *self.shared.temperatures.lock().unwrap() = t;
        self
    }

    /// Turns prefill on (from `Recorded.prefix_reuse`).
    pub fn with_prefix_reuse(self, on: bool) -> Queue {
        self.shared.prefix_reuse.store(on, Ordering::SeqCst);
        self
    }

    /// The context size from `Recorded.ctx_size` (Meeting chunks merge within it).
    pub fn with_ctx_size(self, n: usize) -> Queue {
        *self.shared.ctx_size.lock().unwrap() = n;
        self
    }

    /// How long the queue must be idle before a Rulesheet job starts (60 s; tests shorten it).
    pub fn with_rulesheet_idle(self, idle: Duration) -> Queue {
        *self.shared.rulesheet_idle.lock().unwrap() = idle;
        self
    }

    /// A dictation session opened (keybind) or closed (insert or cancel). While open, no Meeting or
    /// Rulesheet job starts.
    pub fn set_dictation_open(&self, open: bool) {
        let mut s = self.shared.state.lock().unwrap();
        s.dictation_open = open;
        s.last_activity = Instant::now();
        // The slot goes back to dictation at once, so its prefill and draft don't wait (VB H3).
        if open {
            preempt(&s);
        }
        self.shared.wake.notify_all();
    }
}

impl Queue {
    /// How long this queue has been quiet: zero while a dictation is open or a job waits or runs,
    /// else the time since the last submit, job end or dictation open or close. Rule 6's check
    /// before the meeting model loads for a rulesheet (vc-t6-15w-L1).
    pub fn idle_for(&self) -> Duration {
        let s = self.shared.state.lock().unwrap();
        let busy =
            s.dictation_open || s.running.is_some() || s.waiting.iter().any(|w| !w.is_empty());
        if busy {
            Duration::ZERO
        } else {
            s.last_activity.elapsed()
        }
    }

    /// A Dictation job starts on the other model's server (t6 Task 15: the two servers share the
    /// iGPU): a running Meeting or Rulesheet job here stops and restarts from the front of its
    /// class, as if the Dictation job were in this queue.
    pub fn yield_to_dictation(&self) {
        let s = self.shared.state.lock().unwrap();
        preempt(&s);
        self.shared.wake.notify_all();
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let mut s = self.shared.state.lock().unwrap();
        s.shutdown = true;
        if let Some((_, stop)) = &s.running {
            stop.store(true, Ordering::SeqCst);
        }
        self.shared.wake.notify_all();
    }
}

/// Stops a running lower-class job so a Dictation job can have the slot.
fn preempt(s: &State) {
    if let Some((prio, stop)) = &s.running {
        if *prio != Priority::Dictation {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

impl Queue {
    fn enqueue(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: Option<String>,
        sampling: Sampling,
        reply_cap: u32,
    ) -> JobHandle {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (outcome_tx, outcome) = crossbeam_channel::bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let job = Job {
            prompt,
            prio,
            tx,
            cancel: cancel.clone(),
            outcome: outcome_tx,
            merge_key,
            sampling,
            reply_cap,
        };
        let ctx = *self.shared.ctx_size.lock().unwrap();
        let mut s = self.shared.state.lock().unwrap();
        if prio != Priority::Rulesheet {
            s.last_activity = Instant::now();
        }
        if prio == Priority::Dictation {
            preempt(&s);
        }
        let queue = &mut s.waiting[class(prio)];
        match queue.back_mut() {
            Some(last) if prio == Priority::Meeting && can_merge(last, &job, ctx) => {
                last.prompt.suffix = format!("{}\n\n{}", last.prompt.suffix, job.prompt.suffix);
                // The older handle closes empty, as Merged: its chunk now rides in this one.
                let _ = last.outcome.send(Outcome::Merged);
                last.tx = job.tx;
                last.cancel = job.cancel;
                last.outcome = job.outcome;
                last.reply_cap = last.reply_cap.max(job.reply_cap);
            }
            _ => queue.push_back(job),
        }
        self.shared.wake.notify_all();
        JobHandle {
            tokens: rx,
            cancel,
            outcome,
        }
    }
}

impl Llm for Queue {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        self.enqueue(prompt, prio, None, Sampling::Styled, MAX_REPLY_TOKENS)
    }

    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        self.enqueue(
            prompt,
            prio,
            Some(merge_key.to_string()),
            Sampling::Styled,
            MAX_REPLY_TOKENS,
        )
    }

    fn submit_keyed_capped(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: &str,
        max_tokens: u32,
    ) -> JobHandle {
        let key = Some(merge_key.to_string());
        self.enqueue(prompt, prio, key, Sampling::Styled, max_tokens)
    }

    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        self.enqueue(prompt, prio, None, sampling, MAX_REPLY_TOKENS)
    }

    /// A no-op unless prefix reuse is on.
    fn prefill(&self, prefix: &str) {
        if !self.shared.prefix_reuse.load(Ordering::SeqCst) {
            return;
        }
        let mut s = self.shared.state.lock().unwrap();
        s.prefill = Some(prefix.to_string());
        s.last_activity = Instant::now();
        preempt(&s);
        self.shared.wake.notify_all();
    }
}

fn can_merge(last: &Job, next: &Job, ctx: usize) -> bool {
    !last.cancel.load(Ordering::SeqCst)
        && last.merge_key.is_some()
        && last.merge_key == next.merge_key
        && last.prompt.prefix == next.prompt.prefix
        && estimate(&last.prompt.prefix)
            + estimate(&last.prompt.suffix)
            + estimate(&next.prompt.suffix)
            + 1
            + last.reply_cap.max(next.reply_cap) as usize
            <= ctx
}

enum Work {
    Job(Job, Arc<AtomicBool>),
    Prefill(String),
}

/// Waits for the next piece of work the rules allow, or None at shutdown.
fn next(shared: &Shared) -> Option<Work> {
    let mut s = shared.state.lock().unwrap();
    loop {
        if s.shutdown {
            return None;
        }
        let idle = *shared.rulesheet_idle.lock().unwrap();
        let mut wait = Duration::from_secs(3600);
        let pick = if !s.waiting[0].is_empty() {
            Some(0)
        } else if s.prefill.is_some() {
            let prefix = s.prefill.take().unwrap();
            s.last_activity = Instant::now();
            return Some(Work::Prefill(prefix));
        } else if s.dictation_open {
            None
        } else if !s.waiting[1].is_empty() {
            Some(1)
        } else if !s.waiting[2].is_empty() {
            let quiet = s.last_activity.elapsed();
            if quiet >= idle {
                Some(2)
            } else {
                wait = idle - quiet;
                None
            }
        } else {
            None
        };
        if let Some(c) = pick {
            let job = s.waiting[c].pop_front().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            s.running = Some((job.prio, stop.clone()));
            return Some(Work::Job(job, stop));
        }
        s = shared.wake.wait_timeout(s, wait).unwrap().0;
    }
}

fn run(shared: &Shared, client: &dyn Transport) {
    while let Some(work) = next(shared) {
        match work {
            Work::Prefill(prefix) => {
                // A failed prefill only costs speed; the real request still sends the whole prompt.
                // So it gives way to a cancelled edit waiting behind it: that take is over, and the
                // server may never answer.
                let given_up = || {
                    let s = shared.state.lock().unwrap();
                    s.shutdown
                        || s.waiting[class(Priority::Dictation)]
                            .iter()
                            .any(|job| job.cancel.load(Ordering::SeqCst))
                };
                let _ = client.prefill(&prefix, &given_up);
            }
            Work::Job(job, stop) => {
                let temperature = shared.temperatures.lock().unwrap().of(job.sampling);
                let ended = run_job(client, &job, temperature, &stop);
                let mut s = shared.state.lock().unwrap();
                s.running = None;
                if job.prio != Priority::Rulesheet {
                    s.last_activity = Instant::now();
                }
                match ended {
                    // Sent before the job (and its token sender) is dropped, so it is ready when the
                    // caller sees the tokens close.
                    Some(outcome) => {
                        let _ = job.outcome.send(outcome);
                    }
                    None if s.shutdown => {
                        let _ = job
                            .outcome
                            .send(Outcome::Failed("the text model queue stopped".into()));
                    }
                    None => s.waiting[class(job.prio)].push_front(job),
                }
            }
        }
    }
}

/// Runs one job: its outcome, or `None` when it was preempted and must restart.
fn run_job(
    client: &dyn Transport,
    job: &Job,
    temperature: f32,
    stop: &AtomicBool,
) -> Option<Outcome> {
    if job.cancel.load(Ordering::SeqCst) {
        return Some(Outcome::Cancelled);
    }
    // A preempt between picking the job and sending it: don't send, requeue (VB H3).
    if stop.load(Ordering::SeqCst) {
        return None;
    }
    let streaming = job.prio == Priority::Dictation;
    let mut whole = String::new();
    let halted = || job.cancel.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst);
    let result = client.stream_capped(
        &job.prompt,
        temperature,
        job.reply_cap,
        &mut |t| {
            if streaming {
                let _ = job.tx.send(t.to_string());
            } else {
                whole.push_str(t);
            }
        },
        &halted,
    );
    if job.cancel.load(Ordering::SeqCst) {
        return Some(Outcome::Cancelled);
    }
    if stop.load(Ordering::SeqCst) {
        return None;
    }
    Some(match result {
        Ok(End::Done) => {
            if !streaming && !whole.is_empty() {
                let _ = job.tx.send(whole);
            }
            Outcome::Done
        }
        // A Dictation job's tokens are already out. A Meeting reply is handed back as far as it
        // came (LF-M1: a cut summary is kept, never lost); a Rulesheet reply is dropped.
        Ok(End::Truncated) => {
            if job.prio == Priority::Meeting && !whole.is_empty() {
                let _ = job.tx.send(whole);
            }
            Outcome::Truncated
        }
        Ok(End::Stopped) => Outcome::Cancelled,
        Err(e) => {
            // The server may be loading; don't hammer it with the next job.
            std::thread::sleep(RETRY_PAUSE);
            Outcome::Failed(format!("{e:#}"))
        }
    })
}
