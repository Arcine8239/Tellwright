//! Meeting notes (t7 Task 3, M2-AUDIO part 2): the live meeting session, flags, notes, the meeting
//! records and files, and the summary's status. t7 Task 8 plugs in the real capture, the
//! transcription and naming pipeline, and the summary (`set_summarizer`, `finish`).

pub mod calls;
pub mod callwatch;
pub mod capture;
pub mod detect;
pub mod files;
pub(crate) mod host;
pub mod keys;
pub mod models;
pub mod naming;
pub mod pipeline;
pub mod proc;
pub mod readers;
mod search;
pub mod session;
pub mod store;
mod tasks;
pub mod words;

use crate::ipc::meeting::{
    CaptureSource, MeetingDetail, MeetingEvent, MeetingRow, MeetingStatus, NotesLeft, Pairing,
    Segment, SpeakerRow,
};
use anyhow::Context;
use chrono::{DateTime, FixedOffset, Utc};
use session::{Capture, Session, WorkHold};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use store::{MeetingDb, NameSource};
use whisper_ai::clock::Clock;
use whisper_ai::meeting::summary::Flag;

pub use store::NameSource as SpeakerSource;

/// The meeting session state, managed from startup by `crate::manage_feature_state`. The live
/// service is built on first use by `service()`.
// shortcut: a process-wide service until lib.rs (t6) manages a real `MeetingState`; then move it in.
#[derive(Default)]
pub struct MeetingState;

/// The live meeting's sound level (an f32, 0 to 1, at most ten a second).
const LEVEL_EVENT: &str = "meeting-level";

/// The listener's default port (a setting in `meeting_prefs`).
pub const DEFAULT_PORT: u16 = 47821;

/// How long after a stop the notepad may still save that meeting's notes: covers its 1 s debounce,
/// its flush on the Stopped event and a slow machine, with room to spare.
pub const NOTES_GRACE: chrono::TimeDelta = chrono::TimeDelta::seconds(10);

/// A summary still running after this is treated as stuck: failed, retryable, work mode let go.
/// It is the floor: a meeting's own limit grows with its recording (`summary_timeout`).
pub const SUMMARY_TIMEOUT: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// The longest any meeting's summary may run before it is treated as stuck.
pub const SUMMARY_TIMEOUT_CAP: chrono::TimeDelta = chrono::TimeDelta::hours(3);

/// How long a summary may run (t7-9, CoS ruling): the notes are transcribed after the stop, so twice
/// the recording's length, at least `floor`, at most `SUMMARY_TIMEOUT_CAP`. `None` (length unknown)
/// is `floor`.
pub fn summary_timeout(
    floor: chrono::TimeDelta,
    recorded: Option<chrono::TimeDelta>,
) -> chrono::TimeDelta {
    recorded
        .map_or(floor, |r| r * 2)
        .max(floor)
        .min(SUMMARY_TIMEOUT_CAP.max(floor))
}

/// How long a failed or interrupted meeting's audio is kept for a retry (d170).
pub const AUDIO_KEPT_FOR: chrono::TimeDelta = chrono::TimeDelta::days(30);

/// When a failed or interrupted meeting's kept audio goes (d170, d172): `AUDIO_KEPT_FOR` after the
/// meeting's end, or its start if it has none. A retry doesn't move it.
fn audio_expires(row: &MeetingRow) -> Option<DateTime<Utc>> {
    let end = row.ended_at.as_deref().unwrap_or(row.started_at.as_str());
    let end = DateTime::parse_from_rfc3339(end).ok()?;
    Some(end.with_timezone(&Utc) + AUDIO_KEPT_FOR)
}

/// Whether a failed or interrupted meeting's kept audio is past its `AUDIO_KEPT_FOR` (d170).
fn audio_expired(row: &MeetingRow, now: DateTime<Utc>) -> bool {
    row.status != MeetingStatus::Ready && audio_expires(row).is_some_and(|t| now >= t)
}

/// d176: a folder with no meeting may be all that is left after a damaged or restored database:
/// it goes only `AUDIO_KEPT_FOR` after its last change.
fn orphan_expired(dir: &std::path::Path, now: DateTime<Utc>) -> bool {
    last_change(dir).is_some_and(|t| now - t >= AUDIO_KEPT_FOR)
}

/// When anything in audio folder `dir` last changed: its newest file's modified time, or the
/// folder's own when it holds none. `None` if that can't be read.
fn last_change(dir: &std::path::Path) -> Option<DateTime<Utc>> {
    let mut newest = None;
    for entry in std::fs::read_dir(dir).ok()? {
        let modified = entry.ok()?.metadata().ok()?.modified().ok()?;
        newest = newest.max(Some(modified));
    }
    if newest.is_none() {
        newest = std::fs::metadata(dir).ok()?.modified().ok();
    }
    newest.map(DateTime::<Utc>::from)
}

/// Deletes a meeting audio folder; none there is fine.
fn delete_dir(dir: &std::path::Path) -> anyhow::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            let what = format!("deleting {}", dir.display());
            Err(anyhow::Error::new(e).context(what))
        }
        _ => Ok(()),
    }
}

/// How long past `NOTES_GRACE` the stop-time summary waits before reading the notes (Verification B L2).
pub const SUMMARY_MARGIN: chrono::TimeDelta = chrono::TimeDelta::seconds(2);

/// d199: how often the service's scrub tick looks at a delete's clean-up still owed (its waits
/// are 10 s and up).
const SCRUB_TICK: std::time::Duration = std::time::Duration::from_secs(5);

/// d197: what the user is told when a meeting delete's clean-up (`MeetingDb::delete_meeting`)
/// couldn't finish.
const DELETE_NOT_CLEARED: &str = "A deleted meeting's text isn't fully cleared from Tellwright's \
     database yet; Tellwright keeps trying";

/// The span a flag marks: the 30 s before the click as important, the 30 s before that as context,
/// clamped at the meeting's start.
pub fn flag_span(at_ms: u64) -> Flag {
    let important = (at_ms.saturating_sub(30_000), at_ms);
    Flag {
        important,
        context: (at_ms.saturating_sub(60_000), important.0),
    }
}

/// What a `Meetings` service is built from. Tests pass temp folders, a test clock and fakes.
pub struct MeetingsConfig {
    pub db_path: PathBuf,
    /// The default notes folder: a meeting stored before vc-hunt-M1 is in its `meetings`, by name.
    pub docs_dir: PathBuf,
    /// vc-hunt-M1: the notes folder the user chose (Settings), read at each start. A new meeting's
    /// folder goes in its `meetings` and is stored in full, so a later change leaves it there.
    pub notes_dir: Box<dyn Fn() -> PathBuf + Send + Sync>,
    pub data_dir: PathBuf,
    pub clock: Arc<dyn Clock>,
    /// The local time zone for folder names; `None` uses the PC's.
    pub offset: Option<FixedOffset>,
    pub capture: Box<dyn Fn() -> Box<dyn Capture> + Send + Sync>,
    pub work: Arc<dyn WorkHold>,
    pub emit: Arc<dyn Fn(MeetingEvent) + Send + Sync>,
    /// The process of the window the call is probably in, when `start` isn't given one
    /// (`proc::call_window`; tests fake it, never asking the real desktop).
    pub find_call: Box<dyn Fn() -> Option<u32> + Send + Sync>,
    /// Turns the call window's pid into the call browser (its top process and name), or `None`
    /// when it isn't a browser or is Whisper (`proc::call_browser`): then everything but Whisper is
    /// recorded.
    pub resolve_pid: Box<dyn Fn(Option<u32>) -> Option<proc::CallBrowser> + Send + Sync>,
    /// Runs a job after a delay, on its own thread: the stop's summary run (at once; it waits out
    /// `NOTES_GRACE` itself, right before it reads the notes) and a resumed or retried one (after
    /// what's left of the grace). The app sleeps on a thread; tests record the job and run it by hand.
    pub after: After,
    /// The two text models' load rules (t6 Task 15): a meeting loads the meeting model, its
    /// summary keeps it, and it unloads when the summary ends. `None` until the app wires it.
    pub text_models: Option<Arc<models::Lifecycle>>,
    /// The live meeting began (`Some`, its audio origin) or ended (`None`): the app tells the tray
    /// (`tray::set_meeting`, its status line and meeting clock).
    pub live_changed: Box<dyn Fn(Option<std::time::Instant>) + Send + Sync>,
    /// How the recorder opens its track files: on disk (`None`), or in tests one that fails.
    pub open_track: Option<session::OpenTrack>,
    /// Meeting `id`'s audio couldn't be written (vc-hunt-M4), with the io error's kind. Told on the
    /// recorder's thread: the app calls `interrupt` on another, since ending the session joins the
    /// recorder. Tests record it and call `interrupt` by hand.
    pub recording_failed: Arc<dyn Fn(i64, std::io::ErrorKind) + Send + Sync>,
    /// Moves a deleted meeting's notes to the Recycle Bin (`files::recycle`), or leaves them where
    /// they are on a drive with none. Tests pass a fake that never reaches the real one
    /// (vc-hunt-H5, ruling d171).
    pub recycle: Recycle,
    /// d197: tells the user a write to whisper.db finally failed (`notices::write_failed`), never a
    /// silent drop: what was lost, and why. Tests record it.
    pub write_failed: Arc<dyn Fn(String, String) + Send + Sync>,
    /// d199: a write `write_failed` told of is done after all (a delete's clean-up the tick
    /// finished), so the notice lets it go (`notices::write_cleared`). Tests record it.
    pub write_cleared: Arc<dyn Fn(String) + Send + Sync>,
    /// How long the PC has been awake, from any fixed point: sleep and hibernation don't count
    /// (`awake_time` in the app; tests set it). A summary run's age is measured on it, so the lid
    /// closing mid-summary doesn't make the run look stuck (vc-hunt-M28).
    pub awake: Arc<dyn Fn() -> std::time::Duration + Send + Sync>,
}

/// How long the PC has been awake since it booted, without the time it slept or hibernated
/// (vc-hunt-M28): `QueryUnbiasedInterruptTime`, in 100 ns units.
#[cfg(windows)]
pub fn awake_time() -> std::time::Duration {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryUnbiasedInterruptTime(unbiased: *mut u64) -> i32;
    }
    let mut ticks = 0u64;
    // SAFETY: the call writes one u64 into `ticks`, which outlives it. It can't fail with a valid
    // pointer (the docs' only failure is a bad one).
    unsafe { QueryUnbiasedInterruptTime(&mut ticks) };
    std::time::Duration::from_nanos(ticks.saturating_mul(100))
}

/// Elsewhere (unit builds only): the monotonic clock since first asked.
#[cfg(not(windows))]
pub fn awake_time() -> std::time::Duration {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

struct Live {
    id: i64,
    /// When it started, on the wall clock (flags, the reader events' meeting clock) ...
    started: DateTime<Utc>,
    /// ... and the same moment as the audio's origin: both tracks are stamped in ms since it.
    origin: std::time::Instant,
    /// The one clock its reader events go through (Verification B L1).
    readers: readers::MeetingClock,
    folder: PathBuf,
    session: Session,
    /// d197: the silent call's writes to whisper.db, each on a thread of its own; the stop waits
    /// for them. `None` once the stop took them: a hook after that does nothing (VC L2).
    kept_silent: Arc<Mutex<Option<Vec<std::thread::JoinHandle<()>>>>>,
}

/// One run of a meeting's summary. The summarizer is handed it and reports back with it (`finish`,
/// `summary_done`); only the meeting's current run is acted on, so a run that work mode going off
/// (or a newer run) superseded can't fail, overwrite or release anything (VB N1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SummaryJob {
    pub id: i64,
    ticket: u64,
}

type Summarizer = Arc<dyn Fn(SummaryJob) + Send + Sync>;
/// The mic a recording came back on, with its flag, until the start has stored its capture (vc-mrec-M2).
type MicNow = Arc<std::sync::Mutex<Option<(Option<String>, bool)>>>;

/// What `Meetings::run_or_queue` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Began {
    Started,
    /// Work mode is off: it waits in the queue.
    Queued,
    /// Nothing: someone else already took it.
    Skipped,
}

/// Why a summary run is being started (`Meetings::run_or_queue`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// The stop: the recording's work-mode hold carries over to the summary.
    Stop,
    Retry,
    /// Drained from the queue: told as SummaryResumed; still off, it just stays queued.
    Resume,
}

/// A job `MeetingsConfig::after` runs later.
pub type Job = Box<dyn FnOnce() + Send>;

/// Runs a job after a delay (`MeetingsConfig::after`).
pub type After = Box<dyn Fn(std::time::Duration, Job) + Send + Sync>;

/// Moves one file to the Recycle Bin, or leaves it on a drive with none
/// (`MeetingsConfig::recycle`).
pub type Recycle = Box<dyn Fn(&std::path::Path) -> anyhow::Result<files::Recycled> + Send + Sync>;

/// Every meeting operation the IPC commands and t7 Task 8 call.
pub struct Meetings {
    cfg: MeetingsConfig,
    db: Arc<MeetingDb>,
    live: Mutex<Option<Live>>,
    summarizer: Mutex<Option<Summarizer>>,
    /// Work mode and the summaries being written, under one lock (VB H2, M3).
    summaries: Arc<Mutex<Summaries>>,
    /// Held by a speaker rename, and by the pipeline while it stores a run's speakers and while it
    /// writes the transcript and summary (`without_renames`), so a rename is never lost between
    /// the pipeline's read of the names and its write (vc-hunt-L2, L16).
    names: Mutex<()>,
    /// The meeting whose mic sends only zeros right now (0: none), set by its recorder. Not under
    /// `live`, so `get` never waits for a start or a stop (d197).
    mic_quiet: Arc<AtomicI64>,
    /// Who hears a live meeting's sound level (`on_level`).
    level: OnceLock<session::LevelTold>,
}

/// Whether work mode is on (from `work_mode_changed`; off until told, like the real WorkMode, whose
/// registration's first On drains the queue: VB N3), and each summary being written: since when
/// (on the awake clock, vc-hunt-M28), and its run's ticket. Each running summary keeps one
/// work-mode hold until it is saved or fails.
/// A run whose ticket is no longer current does nothing. At most one meeting's run is in `running`
/// (vc-hunt-M29): the rest wait in the database's queue.
struct Summaries {
    work_on: bool,
    running: std::collections::HashMap<i64, (std::time::Duration, u64)>,
    next_ticket: u64,
    /// Meetings being deleted: none of them gets a summary run (vc-hunt-H5).
    deleting: std::collections::HashSet<i64>,
    /// Each meeting's runs still at work on their threads, current or not: one that expired may
    /// still be working, so a retry waits for it (vc-hunt-L3).
    alive: std::collections::HashMap<i64, usize>,
    /// The tickets of runs whose summarizer was called (`run_later`): a run that never got that far
    /// has nothing going when it is superseded.
    started: std::collections::HashSet<u64>,
    /// Runs superseded while going (work mode Off, or a newer run), by (meeting, ticket), with when
    /// (awake clock). Their pipeline stops at its next step and reports; until then no other run
    /// starts, so a meeting never runs twice at once (vc-hunt-L38) and one model set stays the
    /// limit (vc-hunt-M29).
    superseded: std::collections::HashMap<(i64, u64), std::time::Duration>,
}

/// One summary run at work on its thread, counted in `Summaries::alive` until it returns or unwinds
/// (vc-hunt-L3).
struct Alive<'a>(&'a Mutex<Summaries>, i64);

impl<'a> Alive<'a> {
    fn new(summaries: &'a Mutex<Summaries>, id: i64) -> Alive<'a> {
        *lock(summaries).alive.entry(id).or_default() += 1;
        Alive(summaries, id)
    }
}

impl Drop for Alive<'_> {
    fn drop(&mut self) {
        let mut st = lock(self.0);
        if let Some(n) = st.alive.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                st.alive.remove(&self.1);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The pairing token: 128 bits from the OS CSPRNG, as hex. Never logged.
fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("Couldn't make a pairing code: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Meetings {
    /// Opens the meeting records. A meeting still marked live, or still being summed up, is from a
    /// crash: it is queued, and finished (transcript, summary, audio deleted) once work mode is on
    /// and the summarizer is set, like any queued summary (t7 Task 8 `crash_meeting_finishes`).
    /// Once: one a crash cut off again becomes `unfinished`, for a retry by hand. One cut off before
    /// it recorded anything is forgotten (vb-hunt-cr-L3); the rest are given an end (vb-hunt-cr-M1).
    pub fn open(cfg: MeetingsConfig) -> anyhow::Result<Meetings> {
        let db = Arc::new(MeetingDb::open(&cfg.db_path)?);
        if let Err(e) = forget_unrecorded(&db, &cfg.docs_dir, &cfg.data_dir) {
            log::warn!("meetings cut off before they recorded weren't forgotten: {e:#}");
        }
        let crashed = db.queue_crashed()?;
        if !crashed.is_empty() {
            log::info!(
                "meetings {crashed:?} were cut off by a crash; they finish once work mode is on"
            );
        }
        db.mark_unfinished()?;
        if let Err(e) = end_cut_off(&db, &cfg.data_dir, cfg.clock.now()) {
            log::warn!("meetings cut off by a crash weren't given an end: {e:#}");
        }
        Ok(Meetings {
            cfg,
            db,
            live: Mutex::new(None),
            summarizer: Mutex::new(None),
            summaries: Arc::new(Mutex::new(Summaries {
                work_on: false,
                running: Default::default(),
                next_ticket: 0,
                deleting: Default::default(),
                alive: Default::default(),
                started: Default::default(),
                superseded: Default::default(),
            })),
            names: Mutex::new(()),
            mic_quiet: Default::default(),
            level: Default::default(),
        })
    }

    /// Who hears a live meeting's sound level, set once as the app builds the service.
    pub fn on_level(&self, told: session::LevelTold) {
        let _ = self.level.set(told);
    }

    pub fn db(&self) -> &MeetingDb {
        &self.db
    }

    fn now(&self) -> DateTime<Utc> {
        self.cfg.clock.now()
    }

    fn local(&self, t: DateTime<Utc>) -> DateTime<FixedOffset> {
        match self.cfg.offset {
            Some(o) => t.with_timezone(&o),
            None => t.with_timezone(&chrono::Local).fixed_offset(),
        }
    }

    /// Meeting `id`'s folder: stored in full (vc-hunt-M1), which `join` keeps as it is; one stored
    /// before by name is under the default notes folder.
    fn folder_of(&self, id: i64) -> anyhow::Result<PathBuf> {
        Ok(files::meetings_dir(&self.cfg.docs_dir).join(self.db.get(id)?.dir))
    }

    /// Runs `f` with speaker renames held off (vc-hunt-L2, L16): the pipeline stores a run's
    /// speakers, and writes the transcript and summary with the names as they are then, without a
    /// rename landing in between and being lost.
    pub(crate) fn without_renames<T>(&self, f: impl FnOnce() -> T) -> T {
        let _names = lock(&self.names);
        f()
    }

    /// One reader event on the live meeting's clock, for naming (t7 Task 8 routes the listener's
    /// events here): the live meeting's id and the event, or `None` with no meeting running or for
    /// an event naming doesn't use.
    pub fn reader_event(
        &self,
        e: &crate::ipc::meeting::ReaderEvent,
    ) -> Option<(i64, whisper_ai::meeting::ReaderEventAi)> {
        let mut live = lock(&self.live);
        let l = live.as_mut()?;
        Some((l.id, l.readers.convert(e)?))
    }

    /// Keeps one reader event with the live meeting, for naming its speakers. With no meeting
    /// running, or for what naming doesn't use, it is dropped.
    pub fn keep_reader_event(&self, e: &crate::ipc::meeting::ReaderEvent) {
        let Some((id, on_clock)) = self.reader_event(e) else {
            return;
        };
        let audio = files::audio_dir(&self.cfg.data_dir, id);
        if let Err(err) = readers::keep(&audio, e, on_clock.t_ms) {
            log::debug!("meeting {id}: a page event wasn't kept: {err}");
        }
    }

    /// Whether the user paired the browser extension (d237): only then does anything listen.
    pub fn extension_paired(&self) -> anyhow::Result<bool> {
        Ok(self.db.pref("extension")?.as_deref() == Some("1"))
    }

    pub fn set_extension_paired(&self, on: bool) -> anyhow::Result<()> {
        self.db.set_pref("extension", if on { "1" } else { "0" })
    }

    /// What to listen with: the pairing once the user paired, else nothing.
    pub fn listener_pairing(&self) -> anyhow::Result<Option<Pairing>> {
        Ok(if self.extension_paired()? {
            Some(self.pairing()?)
        } else {
            None
        })
    }

    /// The live meeting's audio origin (ms since it is the tracks' `t_ms`), if one is running.
    pub fn live_origin(&self) -> Option<std::time::Instant> {
        lock(&self.live).as_ref().map(|l| l.origin)
    }

    /// The live meeting's id, if one is running.
    pub fn live_id(&self) -> Option<i64> {
        lock(&self.live).as_ref().map(|l| l.id)
    }

    /// Starts meeting notes. Keeps work mode on until `stop`.
    pub fn start(&self, target_pid: Option<u32>) -> anyhow::Result<i64> {
        self.start_inner(target_pid, None)
    }

    /// Starts a meeting recording the call app `call` (already re-checked by pid and exe): its
    /// process tree, kept as the `App` source with its fixed display name (zoom-3).
    pub fn start_call(&self, call: proc::CallBrowser) -> anyhow::Result<i64> {
        self.start_inner(Some(call.pid), Some(call))
    }

    fn start_inner(
        &self,
        target_pid: Option<u32>,
        forced: Option<proc::CallBrowser>,
    ) -> anyhow::Result<i64> {
        let mut live = lock(&self.live);
        anyhow::ensure!(
            live.is_none(),
            "A meeting is already running. Stop it before starting another."
        );
        let started = self.now();
        // One origin for the meeting: the call and mic tracks count from it, and the reader events
        // from `started`, the same moment on the wall clock (`reader_event`).
        let origin = std::time::Instant::now();
        // vc-hunt-M1: in the notes folder the user chose, as it is now.
        let meetings_dir = files::meetings_dir(&(self.cfg.notes_dir)());
        let name = files::new_folder(&meetings_dir, self.local(started));
        let folder = meetings_dir.join(&name);
        std::fs::create_dir_all(&folder)
            .with_context(|| format!("creating {}", folder.display()))?;
        // Stored in full, so the meeting stays in this folder whatever the user picks later.
        let id = self.db.create(started, &folder.to_string_lossy())?;
        let audio = files::audio_dir(&self.cfg.data_dir, id);
        // The call's browser: the one given, else the window the call is probably in (VB H1).
        let browser = match forced {
            Some(call) => Some(call),
            None => {
                let candidate = target_pid.or_else(|| (self.cfg.find_call)());
                (self.cfg.resolve_pid)(candidate)
            }
        };
        let pid = browser.as_ref().map(|b| b.pid);
        let emit = self.cfg.emit.clone();
        let db = self.db.clone();
        // d197 (the 30 s busy test): the recorder's thread calls this, and the capture's when the
        // call's browser closes; neither may wait for whisper.db, where a write can hold it for the
        // busy wait. Told at once; kept on a thread of its own, which the stop waits for.
        let kept_silent: Arc<Mutex<Option<Vec<std::thread::JoinHandle<()>>>>> =
            Arc::new(Mutex::new(Some(Vec::new())));
        let keeping = kept_silent.clone();
        let on_silent_call: session::CallLost = Arc::new(move || {
            // VC L2: once the stop took the writes, the meeting has ended: a call lost now (its
            // browser closing late) is no silent call of the meeting, so nothing is told or kept,
            // and no write runs past the stop's own. Held while the write starts, so the stop
            // waits for every write started before it took them.
            let mut kept = lock(&keeping);
            let Some(kept) = kept.as_mut() else {
                return;
            };
            emit(MeetingEvent::CallSilent { id });
            let db = db.clone();
            // Kept, so a view opened later still says so (VB M-2).
            let keep = std::thread::Builder::new()
                .name("meeting-call-silent".into())
                .spawn(move || {
                    if let Err(e) = db.set_call_silent(id) {
                        log::warn!("meeting {id}: the silent call wasn't kept: {e:#}");
                    }
                });
            match keep {
                Ok(keep) => kept.push(keep),
                Err(e) => log::warn!("meeting {id}: the silent call wasn't kept: {e}"),
            }
        });
        let emit = self.cfg.emit.clone();
        let db = self.db.clone();
        // A mic lost mid-meeting is told at once and kept, while the call goes on, and so is its
        // coming back (vc-hunt-H1): the gap between is kept with the meeting.
        // vc-mrec-M2: the mic it came back on, kept for the start to store again should the start's
        // own capture info land after it.
        let mic_now = MicNow::default();
        let mic_seen = mic_now.clone();
        let on_mic: session::MicChanged = Arc::new(move |change| match change {
            session::MicChange::Lost { at_ms } => {
                log::warn!("meeting {id}: the mic was lost at {at_ms} ms; the call still records");
                if let Err(e) = db.add_mic_gap(id, at_ms) {
                    log::warn!("meeting {id}: the lost mic wasn't kept: {e:#}");
                }
                emit(MeetingEvent::MicLost { id, at_ms })
            }
            session::MicChange::Back {
                at_ms,
                name,
                echo_cancelled,
            } => {
                log::info!("meeting {id}: the mic is back at {at_ms} ms");
                if let Err(e) = db.mic_back(id, at_ms) {
                    log::warn!("meeting {id}: the mic coming back wasn't kept: {e:#}");
                }
                if let Err(e) = db.set_mic_device(id, name.as_deref(), echo_cancelled) {
                    log::warn!("meeting {id}: the mic it came back on wasn't kept: {e:#}");
                }
                *mic_seen.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some((name.clone(), echo_cancelled));
                emit(MeetingEvent::MicBack {
                    id,
                    at_ms,
                    mic_name: name,
                    echo_cancelled,
                })
            }
        });
        let emit = self.cfg.emit.clone();
        let db = self.db.clone();
        // A mic sending only exact zeros is told, and the meeting goes on (vc-hunt-M8). It is kept
        // only while the mic has sent nothing else, so a mute never claims the whole recording
        // (vb-mrec-M1). While it lasts, the live meeting says it (vc-mrec-midmute-L1).
        let quiet_now = self.mic_quiet.clone();
        // A deleted meeting's id can come again: what an earlier recording left isn't this one's.
        quiet_now.store(0, Ordering::SeqCst);
        let on_mic_silent: session::MicQuietTold = Arc::new(move |quiet| {
            let (keep, event) = match quiet {
                session::MicQuiet::Silent { all_so_far } => {
                    log::warn!("meeting {id}: the mic sends only zeros");
                    quiet_now.store(id, Ordering::SeqCst);
                    (all_so_far.then_some(true), MeetingEvent::MicSilent { id })
                }
                session::MicQuiet::Heard => {
                    quiet_now.store(0, Ordering::SeqCst);
                    (Some(false), MeetingEvent::MicHeard { id })
                }
            };
            if let Some(silent) = keep {
                if let Err(e) = db.set_mic_silent(id, silent) {
                    log::warn!("meeting {id}: the mic's silence wasn't kept: {e:#}");
                }
            }
            emit(event)
        });
        let failed = self.cfg.recording_failed.clone();
        // A write error ends the meeting at once (vc-hunt-M4), off the recorder's thread.
        let on_failed: session::RecordingFailed = Arc::new(move |kind| {
            log::warn!("meeting {id}: its audio couldn't be written ({kind})");
            failed(id, kind)
        });
        let told = session::Told {
            silent_call: Some(on_silent_call),
            mic: Some(on_mic),
            mic_silent: Some(on_mic_silent),
            failed: Some(on_failed),
            open_track: self.cfg.open_track.clone(),
            level: self.level.get().cloned(),
        };
        let session = match Session::start_told(
            (self.cfg.capture)(),
            pid,
            origin,
            &audio,
            session::FLUSH_EVERY,
            told,
        ) {
            Ok(s) => s,
            Err(e) => {
                // Nothing was recorded: forget the meeting rather than offer a summary retry (L3).
                let _ = std::fs::remove_dir_all(&audio);
                let _ = std::fs::remove_dir(&folder);
                self.forget_failed_start(id);
                anyhow::bail!("Couldn't start recording the meeting: {e:#}");
            }
        };
        // What is being recorded is kept with the meeting and shown, never a silent fallback (VB H1).
        let info = session.capture_info();
        if info.source == CaptureSource::AllButWhisper {
            log::warn!("meeting {id}: no call browser; recording everything but Whisper");
        }
        // Every tab in the browser is recorded: the meeting names it (VB pre-read Q1).
        // A call app (Zoom) is captured as a process, as a browser is, and kept as the `App` source.
        let source = match (&browser, info.source) {
            (Some(b), CaptureSource::Browser) if b.kind == calls::CallKind::App => {
                CaptureSource::App
            }
            (_, s) => s,
        };
        let app = browser
            .filter(|_| info.source == CaptureSource::Browser)
            .map(|b| b.name);
        // If it can't be kept the user couldn't be told what's recorded: the meeting doesn't start
        // (VB M-1).
        if let Err(e) = self.db.set_capture(
            id,
            source,
            app.as_deref(),
            info.echo_cancelled,
            info.mic,
            info.mic_name.as_deref(),
            info.mic_fallback,
            info.mic_blocked,
        ) {
            let _ = session.stop();
            let _ = std::fs::remove_dir_all(&audio);
            let _ = std::fs::remove_dir(&folder);
            self.forget_failed_start(id);
            anyhow::bail!("Couldn't start recording the meeting: {e:#}");
        }
        // vc-mrec-M2: a mic that came back before the line above landed is what records now.
        let came_back = mic_now.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some((name, echo_cancelled)) = came_back {
            if let Err(e) = self.db.set_mic_device(id, name.as_deref(), echo_cancelled) {
                log::warn!("meeting {id}: the mic it came back on wasn't kept: {e:#}");
            }
        }
        if info.mic_blocked {
            log::warn!("meeting {id}: Windows blocks the mic; recording the call only");
        } else if !info.mic {
            log::warn!("meeting {id}: no mic; recording the call only");
        }
        self.cfg.work.hold();
        let start_ms = u64::try_from(started.timestamp_millis()).unwrap_or(0);
        *live = Some(Live {
            id,
            started,
            origin,
            readers: readers::MeetingClock::new(start_ms, origin),
            folder,
            session,
            kept_silent,
        });
        // Told under the lock, so a stop on another thread can't tell the tray first (VB L1).
        (self.cfg.live_changed)(Some(origin));
        drop(live);
        (self.cfg.emit)(MeetingEvent::Started { id });
        // The meeting model starts loading now, on its own thread: this runs on the app's main
        // thread (VC W-M1). A load that fails leaves the meeting recording, its summary waits
        // (rule 10), and the HUD hears it as `NotesModel`.
        if let Some(text) = &self.cfg.text_models {
            text.meeting_started_soon();
        }
        Ok(id)
    }

    /// Forgets a meeting whose start failed. If even that fails, it's logged and the start's own
    /// error is the one the user sees; the row is marked unfinished so it never reads as live (F3).
    fn forget_failed_start(&self, id: i64) {
        if let Err(e) = self.db.delete(id) {
            log::warn!("meeting {id}: a failed start wasn't forgotten: {e:#}");
            // This row only: other meetings may be mid-summary.
            // With why, so it never reads as a meeting whose summary could be retried (VB C-2).
            let why = Some("Recording never started");
            if let Err(e) = self.db.set_status(id, MeetingStatus::Unfinished, why) {
                log::warn!("meeting {id}: and wasn't marked unfinished: {e:#}");
            }
        }
    }

    /// Stops the live meeting: the audio is finished, the meeting moves to `processing`, and the
    /// summarizer (t7 Task 8) is asked to write it up. Work mode stays held until that summary is
    /// saved or fails (the summary needs the model); with no summarizer it is released at once.
    /// With work mode off the summary is queued (`waiting`) and the hold let go.
    pub fn stop(&self) -> anyhow::Result<i64> {
        let live = {
            let mut slot = lock(&self.live);
            let live = slot.take().context("No meeting is running.")?;
            // No meeting is live from here, whatever the stop's own result. Told under the lock, so
            // a start on another thread can't tell the tray first (VB L1).
            (self.cfg.live_changed)(None);
            live
        };
        self.end_live(live, true)
    }

    /// The Undo of a call recording that started by itself (zoom-3): stops the live meeting `id`
    /// WITHOUT asking for a summary, then deletes it as a delete does (files, then rows). Only the
    /// live meeting; anything else changes nothing.
    pub fn discard_live(&self, id: i64) -> anyhow::Result<()> {
        let live = {
            let mut slot = lock(&self.live);
            let live = slot
                .take_if(|l| l.id == id)
                .context("That meeting isn't recording any more.")?;
            (self.cfg.live_changed)(None);
            live
        };
        let _ = live.session.stop();
        for keep in lock(&live.kept_silent).take().unwrap_or_default() {
            let _ = keep.join();
        }
        // The row leaves `recording` first: a meeting in use keeps its audio, so the delete below
        // would refuse. If the delete fails, it is left as an unfinished meeting.
        self.db.set_status(
            id,
            MeetingStatus::Unfinished,
            Some("The recording was undone"),
        )?;
        (self.cfg.emit)(MeetingEvent::Stopped { id });
        if let Some(text) = &self.cfg.text_models {
            text.meeting_stopped(id);
        }
        self.cfg.work.release();
        self.text_models_done(id);
        let dir = self.db.get(id)?.dir;
        anyhow::ensure!(
            lock(&self.summaries).deleting.insert(id),
            "This meeting is already being deleted."
        );
        let deleted = self.delete_meeting_data(id, &dir);
        lock(&self.summaries).deleting.remove(&id);
        deleted.map(|_| ())
    }

    /// Ends meeting `id` at once because its audio couldn't be written (vc-hunt-M4): the live
    /// meeting is cleared (the tray too), the UI hears the error's kind only, and what was written
    /// is kept and summed up as a stopped meeting's is. Nothing if `id` isn't live any more (a stop
    /// got there first). Not on the recorder's thread: ending the session joins it.
    pub fn interrupt(&self, id: i64, kind: std::io::ErrorKind) {
        let live = {
            let mut slot = lock(&self.live);
            let live = slot.take_if(|l| l.id == id);
            // Told under the lock, as a stop does (VB L1).
            if live.is_some() {
                (self.cfg.live_changed)(None);
            }
            live
        };
        if let Some(live) = live {
            let reason = kind.to_string();
            (self.cfg.emit)(MeetingEvent::RecordingFailed { id, reason });
            if let Err(e) = self.end_live(live, false) {
                log::warn!("meeting {id}: the interrupted meeting didn't end cleanly: {e:#}");
            }
        }
    }

    /// Ends `live`, already taken from the slot (and the tray told): the audio is finished, the
    /// meeting moves to `processing`, and its summary is asked for. `report` sends a recorder error
    /// as an `Error` event; an interrupted meeting has said its own, by kind only.
    fn end_live(&self, live: Live, report: bool) -> anyhow::Result<i64> {
        let recorded = live.session.stop();
        // The silent call's write, if one still waits for the database, lands before the stop's.
        let kept = lock(&live.kept_silent).take().unwrap_or_default();
        for keep in kept {
            let _ = keep.join();
        }
        let id = live.id;
        if let Err(e) = self.db.end(id, self.now()) {
            return Err(self.end_unsaved(id, e));
        }
        // Stopped before any SummaryWaiting (VB N6).
        (self.cfg.emit)(MeetingEvent::Stopped { id });
        if let Some(text) = &self.cfg.text_models {
            text.meeting_stopped(id);
        }
        if let Err(e) = recorded {
            if report {
                (self.cfg.emit)(MeetingEvent::Error {
                    message: format!("The meeting audio wasn't saved cleanly: {e:#}"),
                });
            } else {
                log::warn!("meeting {id}: the recorder ended with: {e:#}");
            }
        }
        let summarize = lock(&self.summarizer).clone();
        match summarize {
            // The notepad may still save this meeting's last words for NOTES_GRACE after the stop
            // (t7-vf-08). The run starts at once (t7-grace-overlap, CoS ruling): transcription and
            // naming don't read the notes, and the summary waits out the rest of the grace, plus a
            // small margin, right before it reads them (`final_notes`), so the notes it reads are
            // still final. The recording's hold carries over to the summary.
            Some(summarize) => {
                self.run_or_queue(
                    id,
                    summarize,
                    std::time::Duration::ZERO,
                    Start::Stop,
                    || Ok(true),
                )?;
            }
            None => {
                self.cfg.work.release();
                // No summary will run: the meeting model isn't kept for one.
                self.text_models_done(id);
            }
        }
        Ok(id)
    }

    /// The live meeting `id` ended, but its end couldn't be saved (vc-hunt-M4). The UI still hears
    /// it stopped, and the row is marked unfinished, so it never reads as recording with no meeting
    /// live; if even that can't be saved, the next start finishes it as a crash's
    /// (`queue_crashed`). Returns the error for the stop to report.
    fn end_unsaved(&self, id: i64, e: anyhow::Error) -> anyhow::Error {
        log::warn!("meeting {id}: its end wasn't saved: {e:#}");
        let why = Some("Tellwright couldn't save the meeting's end");
        if let Err(e) = self.db.set_status(id, MeetingStatus::Unfinished, why) {
            log::warn!("meeting {id}: nor marked unfinished (the next start finishes it): {e:#}");
        }
        (self.cfg.emit)(MeetingEvent::Stopped { id });
        if let Some(text) = &self.cfg.text_models {
            text.meeting_stopped(id);
        }
        self.cfg.work.release();
        // No summary will run: the meeting model isn't kept for one.
        self.text_models_done(id);
        anyhow::anyhow!("The meeting stopped, but Tellwright couldn't save its end: {e:#}")
    }

    /// Starts `id`'s summary if work mode is on and no other meeting's run is going, else queues it
    /// (`waiting`). Decided, and the database changed, under the one lock, so an On or Off can't
    /// slip in between (VB M3, N2). `prepare` is the database change that goes with starting it;
    /// false skips the meeting (someone else already took it: VB F2).
    fn run_or_queue(
        &self,
        id: i64,
        summarize: Summarizer,
        wait: std::time::Duration,
        start: Start,
        prepare: impl FnOnce() -> anyhow::Result<bool>,
    ) -> anyhow::Result<Began> {
        let held = start == Start::Stop;
        let decided = {
            let mut st = lock(&self.summaries);
            (|| {
                // A meeting being deleted is neither run nor queued (vc-hunt-H5).
                if st.deleting.contains(&id) {
                    return anyhow::Ok(None);
                }
                // vc-hunt-M29 (d214): one meeting's run at a time, whatever starts it (the stop, a
                // Retry, work mode's On at app start, on wake or from the tray): each run loads its
                // own speech model and diarizer, and several at once can run the PC out of memory.
                // A meeting that can't start now waits in the queue; each run's end starts the next
                // (`claim`).
                let busy = st.running.keys().any(|other| *other != id) || !st.superseded.is_empty();
                if !st.work_on || busy {
                    self.db.queue(id)?;
                    return anyhow::Ok(Some(None));
                }
                if !prepare()? {
                    return Ok(None);
                }
                st.next_ticket += 1;
                let ticket = st.next_ticket;
                let now = (self.cfg.awake)();
                let old = st.running.insert(id, (now, ticket));
                if let Some((_, old_ticket)) = old {
                    if st.started.remove(&old_ticket) {
                        st.superseded.insert((id, old_ticket), now);
                    }
                }
                let newly = old.is_none();
                // Under the lock: an Off just after it would release a hold not yet taken, and the
                // late hold would never be let go (VB L1). `hold` never waits, so this can't block.
                if newly && !held {
                    self.cfg.work.hold();
                }
                Ok(Some(Some((ticket, newly))))
            })()
        };
        match decided {
            Ok(None) => {
                if held {
                    self.cfg.work.release();
                }
                Ok(Began::Skipped)
            }
            Ok(Some(Some((ticket, newly)))) => {
                // One hold per running summary: a stop's recording hold carries over, and a new
                // run's hold was taken under the lock.
                if !newly && held {
                    self.cfg.work.release();
                }
                if start == Start::Resume {
                    (self.cfg.emit)(MeetingEvent::SummaryResumed { id });
                }
                // A retried or resumed summary needs the meeting model (rules 5, 10).
                if start != Start::Stop {
                    if let Some(text) = &self.cfg.text_models {
                        text.summary_needed_soon(id);
                    }
                }
                self.run_later(SummaryJob { id, ticket }, summarize, wait);
                Ok(Began::Started)
            }
            Ok(Some(None)) => {
                if held {
                    self.cfg.work.release();
                }
                if start != Start::Resume {
                    (self.cfg.emit)(MeetingEvent::SummaryWaiting { id });
                }
                Ok(Began::Queued)
            }
            Err(e) => {
                if held {
                    self.cfg.work.release();
                }
                // Never stranded in `processing` (VB N4): it fails, and can be retried.
                self.fail(id, format!("The summary couldn't be started: {e:#}"));
                Err(e)
            }
        }
    }

    /// Marks `id`'s summary failed, best effort: off the queue, `failed` (retryable), and told.
    fn fail(&self, id: i64, message: String) {
        let _ = self.db.unqueue(id);
        if let Err(e) = self
            .db
            .set_status(id, MeetingStatus::Failed, Some(&message))
        {
            log::warn!("meeting {id} not marked failed: {e:#}");
        }
        (self.cfg.emit)(MeetingEvent::SummaryFailed { id, message });
        self.text_models_done(id);
    }

    /// Meeting `id`'s summary ended (saved or failed): the meeting model may unload (rule 4).
    fn text_models_done(&self, id: i64) {
        if let Some(text) = &self.cfg.text_models {
            text.summary_finished(id);
        }
    }

    /// Whether `job` is still its meeting's current run.
    fn is_current(&self, job: SummaryJob) -> bool {
        lock(&self.summaries)
            .running
            .get(&job.id)
            .is_some_and(|r| r.1 == job.ticket)
    }

    /// Ends `job`'s run if it is still its meeting's current one, letting its hold go, and starts
    /// the next queued meeting's run (vc-hunt-M29). False for a superseded run (work mode went off
    /// under it, or a newer run replaced it): its result is dropped, so it can't fail, overwrite or
    /// release the newer run (VB N1).
    fn claim(&self, job: SummaryJob) -> bool {
        self.claim_with(job, false)
    }

    /// `claim`, saying whether the run is ended from outside because it took too long (`expired`):
    /// its pipeline, if it started, may still be at work holding its models, so it is superseded
    /// until it reports (it stops at its next step) and the next run waits for it, keeping one
    /// model set at a time (vc-hunt-M29, VC's close).
    fn claim_with(&self, job: SummaryJob, expired: bool) -> bool {
        let current = {
            let mut st = lock(&self.summaries);
            let current = st.running.get(&job.id).is_some_and(|r| r.1 == job.ticket);
            if current {
                st.running.remove(&job.id);
                if st.started.remove(&job.ticket) && expired {
                    let now = (self.cfg.awake)();
                    st.superseded.insert((job.id, job.ticket), now);
                }
            }
            current
        };
        if current {
            // The next run starts before this one lets work mode and the meeting model go, so the
            // model stays loaded for it and work mode is never left unheld between the two.
            if let Err(e) = self.drain_queue() {
                log::warn!("meeting summaries left queued: {e:#}");
            }
            self.cfg.work.release();
            self.text_models_done(job.id);
        } else {
            log::info!(
                "meeting {}: a superseded summary run reported; dropped",
                job.id
            );
            self.end_superseded(job);
        }
        current
    }

    /// A run that was superseded while going has ended (it reported): the meeting it held back may
    /// start now (vc-hunt-L38). Nothing for a run that never started or was already counted ended.
    fn end_superseded(&self, job: SummaryJob) {
        let ended = lock(&self.summaries)
            .superseded
            .remove(&(job.id, job.ticket))
            .is_some();
        if ended {
            if let Err(e) = self.drain_queue() {
                log::warn!("meeting summaries left queued: {e:#}");
            }
        }
    }

    /// Schedules `job`. When it fires it runs only if work mode is still on and it is still its
    /// meeting's current run: an Off (which queued the summary and let its hold go) or a newer run
    /// makes it a no-op, so a summary never runs twice or without the model (VB H2).
    fn run_later(&self, job: SummaryJob, summarize: Summarizer, wait: std::time::Duration) {
        let summaries = self.summaries.clone();
        (self.cfg.after)(
            wait,
            Box::new(move || {
                let current = {
                    let mut st = lock(&summaries);
                    let current =
                        st.work_on && st.running.get(&job.id).is_some_and(|r| r.1 == job.ticket);
                    if current {
                        st.started.insert(job.ticket);
                    }
                    current
                };
                if current {
                    // Counted while it works, so a retry can't start a second run beside it once it
                    // has expired (vc-hunt-L3).
                    let _alive = Alive::new(&summaries, job.id);
                    summarize(job);
                }
            }),
        );
    }

    /// Flags now: the 60 s before it are marked for the summary. Returns the flag's meeting time.
    pub fn flag(&self) -> anyhow::Result<u64> {
        let (id, started) = {
            let live = lock(&self.live);
            let l = live
                .as_ref()
                .context("No meeting is running, so there's nothing to flag.")?;
            (l.id, l.started)
        };
        let at_ms = (self.now() - started).num_milliseconds().max(0) as u64;
        self.db.add_flag(id, at_ms)?;
        (self.cfg.emit)(MeetingEvent::Flagged { at_ms });
        Ok(at_ms)
    }

    /// The meeting keybind and the tray's meeting item (t7 Task 8): starts a meeting on the call's
    /// browser, or stops the live one. Nothing of Whisper's takes focus from the call. They have no
    /// screen to answer on, so a failure is told as `MeetingEvent::Error`.
    pub fn meeting_keybind(&self) {
        let done = if self.live_id().is_some() {
            self.stop().map(|_| ())
        } else {
            self.start(None).map(|_| ())
        };
        if let Err(e) = done {
            log::warn!("meeting keybind: {e:#}");
            (self.cfg.emit)(MeetingEvent::Error {
                message: format!("{e:#}"),
            });
        }
    }

    /// The flag keybind and the tray's flag item (t7 Task 8): flags the live meeting. With none
    /// running it does nothing, so no error appears over whatever has focus.
    pub fn flag_keybind(&self) {
        if self.live_id().is_none() {
            return log::info!("flag keybind: no meeting is running");
        }
        if let Err(e) = self.flag() {
            log::warn!("flag keybind: {e:#}");
            (self.cfg.emit)(MeetingEvent::Error {
                message: format!("{e:#}"),
            });
        }
    }

    /// Saves a meeting's notes from the notepad (which debounces typing). Only the live meeting, or
    /// one stopped less than `NOTES_GRACE` ago: a save that lands a moment after a stop from the
    /// keybind or the Meetings tab keeps its words, and never reaches the next meeting.
    pub fn save_notes(&self, id: i64, text: &str) -> anyhow::Result<()> {
        let live = lock(&self.live)
            .as_ref()
            .filter(|l| l.id == id)
            .map(|l| l.folder.clone());
        let folder = match live {
            Some(folder) => folder,
            None => {
                let row = self.db.get(id)?.row;
                let just_stopped = row
                    .ended_at
                    .as_deref()
                    .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                    .is_some_and(|ended| self.now() - ended.with_timezone(&Utc) <= NOTES_GRACE);
                // `recording` with no live session: a stop is in progress (between take and end).
                let stopping = row.status == MeetingStatus::Recording;
                // Processing, or waiting for work mode (t7-vf-30): either way the summary hasn't
                // read the notes yet, so the notepad's last words still count.
                let unsummarized = matches!(
                    row.status,
                    MeetingStatus::Processing | MeetingStatus::Waiting
                );
                anyhow::ensure!(
                    stopping || (unsummarized && just_stopped),
                    "That meeting has ended, so the notepad can't save to it. Edit its notes in the Meetings tab."
                );
                self.folder_of(id)?
            }
        };
        files::write_atomic(&folder.join(files::NOTES), text)
    }

    /// Saves a meeting's notes after the call. Refused while the notepad may still save them: during
    /// the meeting, and for `NOTES_GRACE` after it stops (t7-vf-10); and while its summary runs, which
    /// reads them (vc-hunt-L18).
    pub fn set_notes(&self, id: i64, text: &str) -> anyhow::Result<()> {
        let row = self.db.get(id)?.row;
        let in_grace = row
            .ended_at
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .is_some_and(|ended| self.now() - ended.with_timezone(&Utc) <= NOTES_GRACE);
        anyhow::ensure!(
            self.live_id() != Some(id) && row.status != MeetingStatus::Recording && !in_grace,
            "The notepad may still be saving this meeting's notes. Try again in a few seconds."
        );
        // Held through the write, so a delete can't take the meeting in between (vc-t17-del-L2).
        let st = lock(&self.summaries);
        Meetings::not_deleting(&st, id)?;
        // An edit now could be left out of the summary being written (vc-hunt-L18).
        anyhow::ensure!(
            !st.running.contains_key(&id),
            "This meeting's summary is being written from these notes. Edit them once it's done."
        );
        files::write_atomic(&self.folder_of(id)?.join(files::NOTES), text)
    }

    /// Ticks or unticks one task in meeting `id`'s summary file, so the file shows what the page
    /// does. `task` picks a line that is there; it can't add one.
    pub fn mark_task(&self, id: i64, task: &str, done: bool) -> anyhow::Result<()> {
        // Held through the write, so neither a delete nor a new summary lands in between.
        let st = lock(&self.summaries);
        Meetings::not_deleting(&st, id)?;
        let path = self.folder_of(id)?.join(files::SUMMARY);
        let md = files::read_or_empty(&path)?;
        let marked = tasks::mark(&md, task, done);
        if marked != md {
            files::write_atomic(&path, &marked)?;
        }
        Ok(())
    }

    /// vc-t17-del-L2: refuses a write to meeting `id` while it is being deleted. The writer holds
    /// the summaries lock (`st`), which the delete takes to claim the meeting, through its write:
    /// a write either lands before the delete starts, which then deletes it too, or is refused.
    fn not_deleting(st: &Summaries, id: i64) -> anyhow::Result<()> {
        anyhow::ensure!(!st.deleting.contains(&id), "This meeting is being deleted.");
        Ok(())
    }

    pub fn list(&self) -> anyhow::Result<Vec<MeetingRow>> {
        // A summarizer that never reported is caught by the service's every-minute tick (VB M2),
        // not here: the list never waits for the summaries lock, which a write waiting for the
        // database may hold (d197).
        let mut rows: Vec<MeetingRow> = self.db.list()?.into_iter().map(|m| m.row).collect();
        let mut people = self.db.named_speakers()?;
        for row in &mut rows {
            row.people = people.remove(&row.id).unwrap_or_default();
        }
        Ok(rows)
    }

    pub fn get(&self, id: i64) -> anyhow::Result<MeetingDetail> {
        let m = self.db.get(id)?;
        let capture = self.db.capture(id)?;
        let folder = files::meetings_dir(&self.cfg.docs_dir).join(&m.dir);
        let stored = self.db.speakers(id)?;
        let speakers = Meetings::shown_speakers(
            stored.clone(),
            self.db.pref("user_name")?.as_deref(),
            windows_user().as_deref(),
        );
        let transcript = Meetings::shown_transcript(
            &files::read_or_empty(&folder.join(files::TRANSCRIPT))?,
            &stored,
            &speakers,
        );
        let audio_kept_until = self.audio_kept_until(&m.row)?.map(|t| t.to_rfc3339());
        let (transcript_ran_on, summary_ran_on) = self.db.ran_on(id)?;
        let muted_now =
            m.row.status == MeetingStatus::Recording && self.mic_quiet.load(Ordering::SeqCst) == id;
        Ok(MeetingDetail {
            meeting: m.row,
            speakers,
            flags: self.db.flags(id)?,
            segments: self.db.segments(id)?,
            notes: files::read_or_empty(&folder.join(files::NOTES))?,
            transcript,
            summary: files::read_or_empty(&folder.join(files::SUMMARY))?,
            dropped_frames: self.db.dropped_frames(id)?,
            capture: capture.source,
            capture_app: capture.app,
            echo_cancelled: capture.echo_cancelled,
            mic_recorded: capture.mic_recorded,
            mic_name: capture.mic_name,
            mic_fallback: capture.mic_fallback,
            call_silent: capture.call_silent,
            mic_gaps: self.db.mic_gaps(id)?,
            mic_blocked: capture.mic_blocked,
            mic_silent: capture.mic_silent || muted_now,
            audio_kept_until,
            transcript_ran_on,
            summary_ran_on,
        })
    }

    pub fn rename(&self, id: i64, title: &str) -> anyhow::Result<()> {
        let title = title.trim();
        anyhow::ensure!(!title.is_empty(), "A meeting needs a title.");
        let st = lock(&self.summaries);
        Meetings::not_deleting(&st, id)?;
        self.db.rename(id, title)
    }

    /// Renames a speaker. Their voice is remembered under the new name, from the embedding kept
    /// with the speaker, so this works after the audio is deleted.
    pub fn rename_speaker(&self, id: i64, label: &str, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "A speaker needs a name.");
        // Never between the pipeline's read of the names and its write (vc-hunt-L2, L16); then
        // the summaries lock, held to the end, through the transcript's rewrite (vc-t17-del-L2).
        // The pipeline takes them in this order too (`without_renames`, then `claim`).
        let _names = lock(&self.names);
        let st = lock(&self.summaries);
        Meetings::not_deleting(&st, id)?;
        let before = self.db.speakers(id)?;
        if let Some(emb) = self.db.rename_speaker(id, label, name)? {
            if !emb.is_empty() {
                self.db.remember_voice(name, &emb, self.now())?;
            }
        }
        // The rename reaches this meeting's transcript text too (VB; CoS ruling), so a meeting
        // read from its text keeps the line's speaker. The rename itself is stored either way.
        if let Err(e) = self.rename_in_transcript(id, label, name, &before) {
            log::warn!("meeting {id}: the rename didn't reach its transcript text: {e:#}");
        }
        Ok(())
    }

    /// Writes `label`'s new name over its old one ("**old**:") in meeting `id`'s transcript only,
    /// through a temporary file and a rename. A name another speaker keeps is left alone: the
    /// text can't tell their lines apart.
    fn rename_in_transcript(
        &self,
        id: i64,
        label: &str,
        name: &str,
        before: &[SpeakerRow],
    ) -> anyhow::Result<()> {
        let Some(old) = before.iter().find(|s| s.label == label).map(|s| &s.name) else {
            return Ok(());
        };
        if old == name || before.iter().any(|s| s.label != label && &s.name == old) {
            return Ok(());
        }
        let path = self.folder_of(id)?.join(files::TRANSCRIPT);
        let text = files::read_or_empty(&path)?;
        let from = format!("**{old}**:");
        if text.contains(&from) {
            files::write_atomic(&path, &text.replace(&from, &format!("**{name}**:")))?;
        }
        Ok(())
    }

    /// Adds or replaces one speaker (t7 Task 8, from naming).
    pub fn set_speaker(
        &self,
        id: i64,
        label: &str,
        name: &str,
        source: NameSource,
        emb: Option<&[f32]>,
    ) -> anyhow::Result<()> {
        self.db.set_speaker(id, label, name, source, emb)
    }

    /// Records how many 20 ms audio frames the transcriber dropped (t7 Task 8, from
    /// `Transcriber::dropped_frames` at the end of the meeting). Each shifts the later audio about
    /// 20 ms earlier, so the meeting then says its timings may drift; it's logged too (VB asr L2).
    pub fn record_dropped_frames(&self, id: i64, frames: u64) -> anyhow::Result<()> {
        if frames > 0 {
            log::warn!(
                "meeting {id}: {frames} audio frames dropped; timings may drift by up to {} ms",
                frames.saturating_mul(20)
            );
        }
        self.db.set_dropped_frames(id, frames)
    }

    /// Who writes the summary after `stop` and on retry (t7 Task 8). It is handed each run and
    /// reports back with it (`finish`, `summary_done`).
    pub fn set_summarizer(&self, f: impl Fn(SummaryJob) + Send + Sync + 'static) {
        *lock(&self.summarizer) = Some(Arc::new(f));
        // Summaries queued before it was set (or that survived a restart) can go now, if work mode
        // is on (VB H1); with it off, the next On drains them (VB N3).
        if let Err(e) = self.drain_queue() {
            log::warn!("meeting summaries left queued: {e:#}");
        }
    }

    /// Writes the meeting up (t7 Task 8): the named transcript, then the summary or its failure.
    /// The audio is deleted once the summary is saved, unless "keep audio" is on; a failed summary
    /// keeps it for a retry (d170). A superseded run (VB N1) does nothing: the meeting's current
    /// run writes it.
    pub fn finish(
        &self,
        job: SummaryJob,
        transcript: &str,
        segments: &[Segment],
        summary: Result<String, String>,
    ) -> anyhow::Result<()> {
        let id = job.id;
        if !self.is_current(job) {
            // Its summary is dropped. But if work mode went off under it (the meeting waits in the
            // queue) or there is no transcript yet, keep its transcript, so the meeting shows one
            // while it waits (VB F1).
            log::info!("meeting {id}: a superseded summary run finished; its summary is dropped");
            let kept = (|| {
                let folder = self.folder_of(id)?;
                let path = folder.join(files::TRANSCRIPT);
                let waiting = self.db.queued()?.contains(&id);
                if waiting || files::read_or_empty(&path)?.trim().is_empty() {
                    // The segments first: a transcript on disk means its segments were saved, which
                    // the next run relies on to summarize it instead of transcribing (VB TV-M1).
                    self.db.set_segments(id, segments)?;
                    files::write_atomic(&path, transcript)?;
                }
                anyhow::Ok(())
            })();
            if let Err(e) = kept {
                log::warn!("meeting {id}: the transcript of a superseded run wasn't kept: {e:#}");
            }
            // Its transcript kept, the run is over: the meeting it held back may start.
            self.end_superseded(job);
            return Ok(());
        }
        let written = (|| {
            let folder = self.folder_of(id)?;
            // The segments first: a transcript on disk means its segments were saved, which a retry
            // relies on to summarize it instead of transcribing (VB TV-M1).
            self.db.set_segments(id, segments)?;
            files::write_atomic(&folder.join(files::TRANSCRIPT), transcript)?;
            anyhow::Ok(folder)
        })();
        let folder = match written {
            Ok(folder) => folder,
            Err(e) => {
                // Never leave it `processing` with work mode held (M2): it fails, and can be retried.
                if self.claim(job) {
                    self.fail(id, format!("The transcript couldn't be saved: {e:#}"));
                }
                return Err(e);
            }
        };
        self.write_summary(job, &folder, summary, false).map(|_| ())
    }

    /// Records a summary (or why it failed) for a meeting already transcribed: retries, and runs
    /// that time out. A superseded run (VB N1) does nothing.
    pub fn summary_done(
        &self,
        job: SummaryJob,
        summary: Result<String, String>,
    ) -> anyhow::Result<()> {
        self.summary_done_as(job, summary, false)
    }

    /// `summary_done`; `expired` when the run is ended because it took too long (`claim_with`).
    fn summary_done_as(
        &self,
        job: SummaryJob,
        summary: Result<String, String>,
        expired: bool,
    ) -> anyhow::Result<()> {
        let folder = match self.folder_of(job.id) {
            Ok(folder) => folder,
            Err(e) => {
                if self.claim_with(job, expired) {
                    self.fail(job.id, format!("The summary couldn't be saved: {e:#}"));
                }
                return Err(e);
            }
        };
        self.write_summary(job, &folder, summary, expired)
            .map(|_| ())
    }

    /// Records `job`'s result if it is still the current run; false (and nothing done) if not. A
    /// saved summary lets the meeting's audio go (d170, vc-t7-9-L1).
    fn write_summary(
        &self,
        job: SummaryJob,
        folder: &std::path::Path,
        summary: Result<String, String>,
        expired: bool,
    ) -> anyhow::Result<bool> {
        // Saved or failed, the model is done with this meeting: let work mode go.
        if !self.claim_with(job, expired) {
            return Ok(false);
        }
        let written = self.record_summary(job.id, folder, summary);
        if let Err(e) = &written {
            // Never left `processing`: it fails, and can be retried (VB M2).
            self.fail(job.id, format!("The summary couldn't be saved: {e:#}"));
        }
        if written? {
            // Its saved summary marked the audio: it goes now, or in the sweep (vc-hunt-M13).
            let marked = files::audio_pending(&self.cfg.data_dir, job.id);
            if let Err(e) = delete_dir(&marked) {
                log::warn!("meeting {}: its audio is left for the sweep: {e:#}", job.id);
            }
        }
        Ok(true)
    }

    /// Saves the summary, or why it failed. True if the saved summary marked the meeting's audio
    /// for deletion (`mark_audio`).
    fn record_summary(
        &self,
        id: i64,
        folder: &std::path::Path,
        summary: Result<String, String>,
    ) -> anyhow::Result<bool> {
        let marked = match summary {
            Ok(md) => {
                let path = folder.join(files::SUMMARY);
                // A remade summary keeps the ticks of the tasks it still has. An old file that
                // can't be read has none to keep, and doesn't cost the new one.
                let old = files::read_or_empty(&path).unwrap_or_else(|e| {
                    log::warn!("meeting {id}: the old summary's ticks are lost: {e:#}");
                    String::new()
                });
                let md = tasks::carry_over(&old, &md);
                files::write_atomic(&path, &md)?;
                // d170: saved, so the audio is marked for deletion before the meeting reads as
                // ready: a crash in between leaves it marked, for the sweep (vb-hunt-cr-L2).
                let marked = self.mark_audio(id);
                self.db.unqueue(id)?;
                self.db.set_status(id, MeetingStatus::Ready, None)?;
                (self.cfg.emit)(MeetingEvent::SummaryReady { id });
                marked
            }
            Err(message) => {
                self.db
                    .set_status(id, MeetingStatus::Failed, Some(&message))?;
                (self.cfg.emit)(MeetingEvent::SummaryFailed { id, message });
                false
            }
        };
        Ok(marked)
    }

    /// Asks for the summary again, for a meeting whose summary failed or was cut off. With work
    /// mode off it is queued instead.
    pub fn retry_summary(&self, id: i64) -> anyhow::Result<()> {
        let status = self.db.get(id)?.row.status;
        anyhow::ensure!(
            matches!(status, MeetingStatus::Failed | MeetingStatus::Unfinished),
            "This meeting's summary didn't fail, so there's nothing to retry."
        );
        // A run that expired may still be at work: a retry now would run a second one beside it
        // (vc-hunt-L3).
        anyhow::ensure!(
            !lock(&self.summaries).alive.contains_key(&id),
            "The last try at this summary is still running in the background. Try again in a few minutes, or restart Tellwright."
        );
        let summarize = lock(&self.summarizer)
            .clone()
            .context("Summaries aren't set up yet, so it can't be retried.")?;
        // A retry by hand starts the crash rule again: if Whisper dies in it, the next start
        // finishes it once more (vc-hunt-L17).
        self.db.reset_crash_queued(id)?;
        let wait = self.grace_left(id);
        self.run_or_queue(id, summarize, wait, Start::Retry, || {
            self.db.set_status(id, MeetingStatus::Processing, None)?;
            Ok(true)
        })?;
        Ok(())
    }

    /// Deletes a meeting at the user's word (vc-hunt-H5, ruling d171). Its audio, transcript and
    /// summary, its rows and the voice data it alone taught are gone for good; its notes, which the
    /// user may have edited, go to the Recycle Bin. On a drive with no Recycle Bin the notes stay
    /// where they are and their path is returned, so the user can be told. Only the files Whisper
    /// made for it: anything else in its folders stays, and so do the folders. Refused while it
    /// records, while its summary runs or waits for work mode, or while an expired run of it still
    /// works (vc-hunt-L3). The files go first and the rows last, so a file that can't be deleted is
    /// named and the meeting is kept. The user's command only: the agent has no tool for it
    /// (`agent::tools`).
    pub fn delete_meeting(&self, id: i64) -> anyhow::Result<Option<NotesLeft>> {
        const RECORDING: &str = "This meeting is still recording. Stop it, then delete it.";
        const SUMMARY: &str =
            "This meeting's summary isn't written yet. Delete it once the summary is done.";
        anyhow::ensure!(self.live_id() != Some(id), RECORDING);
        // Checked and claimed under the summaries lock, so no summary run starts while it goes.
        let dir = {
            let mut st = lock(&self.summaries);
            let m = self.db.get(id)?;
            match m.row.status {
                MeetingStatus::Recording => anyhow::bail!(RECORDING),
                MeetingStatus::Processing | MeetingStatus::Waiting => anyhow::bail!(SUMMARY),
                _ => {}
            }
            anyhow::ensure!(!st.running.contains_key(&id), SUMMARY);
            // vc-hunt-L3: an expired run's thread may still read its audio, as for a retry.
            anyhow::ensure!(
                !st.alive.contains_key(&id),
                "The last try at this summary is still running in the background. Try again in a few minutes, or restart Tellwright."
            );
            anyhow::ensure!(
                st.deleting.insert(id),
                "This meeting is already being deleted."
            );
            m.dir
        };
        let deleted = self.delete_meeting_data(id, &dir);
        lock(&self.summaries).deleting.remove(&id);
        deleted
    }

    /// Meeting `id`'s files, then its rows (vc-hunt-H5). The notes go to the Recycle Bin first, so
    /// if that fails nothing is gone for good; on a drive with none they stay, and their path is
    /// returned. Then the files Whisper wrote, the audio (`remove_audio`), the folder if nothing
    /// else is left in it, and the rows last, with the notes search index's copies of the files
    /// that went (vc-t17-del-M1): notes kept where they are keep theirs.
    fn delete_meeting_data(&self, id: i64, dir: &str) -> anyhow::Result<Option<NotesLeft>> {
        // d279: first, so a failure here keeps the whole meeting.
        self.db.drop_backup()?;
        let folder = files::meetings_dir(&self.cfg.docs_dir).join(dir);
        let notes = folder.join(files::NOTES);
        let mut kept = None;
        if notes.is_file() {
            let path = notes.display().to_string();
            match (self.cfg.recycle)(&notes) {
                Err(e) => anyhow::bail!(
                    "Couldn't move {} to the Recycle Bin, so the meeting is kept: {e:#}",
                    notes.display()
                ),
                Ok(files::Recycled::NoBin) => kept = Some(NotesLeft::NoBin { path }),
                // d189: Windows asked to delete them for good; No keeps them, Yes doesn't.
                Ok(files::Recycled::Declined) => kept = Some(NotesLeft::BinOff { path }),
                Ok(files::Recycled::Destroyed) => kept = Some(NotesLeft::DeletedForGood),
                // A Recycle Bin that says yes but leaves the file hasn't deleted it.
                Ok(files::Recycled::Moved) => anyhow::ensure!(
                    !notes.exists(),
                    "Couldn't move {} to the Recycle Bin, so the meeting is kept.",
                    notes.display()
                ),
            }
        }
        for name in [files::TRANSCRIPT, files::SUMMARY] {
            files::remove_if_present(&folder.join(name))?;
        }
        // A crash mid-save can leave a save's temporary file (`files::write_atomic`).
        for name in [files::NOTES, files::TRANSCRIPT, files::SUMMARY] {
            files::remove_if_present(&files::temp_of(&folder.join(name)))?;
        }
        if let Err(e) = self.remove_audio(id) {
            anyhow::bail!("Couldn't delete this meeting's audio, so the meeting is kept: {e:#}");
        }
        files::remove_dir_if_empty(&folder)?;
        // The index's copies end `/meetings/<folder name>/<file>`. A meeting made since vc-hunt-M1
        // stores its folder in full, an older one its name only: both end in the folder's name.
        let name_of = |p: Option<&std::path::Path>| {
            p.and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let parent = name_of(folder.parent());
        let name = name_of(Some(folder.as_path()));
        let mut gone = vec![files::TRANSCRIPT, files::SUMMARY];
        if !notes.exists() {
            gone.push(files::NOTES);
        }
        let unindex: Vec<String> = gone
            .iter()
            .map(|file| format!("/{parent}/{name}/{file}").replace('\\', "/"))
            .collect();
        // d197: never a silent drop. The user is told once; the service tick's tries only log.
        if let store::CleanUp::Owed(why) = self.db.delete_meeting(id, self.now(), &unindex)? {
            (self.cfg.write_failed)(DELETE_NOT_CLEARED.to_string(), why);
        }
        Ok(kept)
    }

    /// d199: the service's scrub tick: a delete's clean-up still owed, tried once its wait is
    /// over (`MeetingDb::retry_scrub`). Once it is done (the text is gone), the notice the delete
    /// raised lets it go.
    pub fn retry_scrub(&self) -> anyhow::Result<store::Retry> {
        let done = self.db.retry_scrub(self.now())?;
        if done == store::Retry::Finished {
            (self.cfg.write_cleared)(DELETE_NOT_CLEARED.to_string());
        }
        Ok(done)
    }

    /// How long meeting `id` recorded: its start to its end, `None` while it runs or if unknown.
    fn recorded(&self, id: i64) -> Option<chrono::TimeDelta> {
        let row = self.db.get(id).ok()?.row;
        let at = |t: &str| DateTime::parse_from_rfc3339(t).ok();
        Some(at(row.ended_at.as_deref()?)? - at(&row.started_at)?)
    }

    /// Meeting `id`'s notes as its summary reads them: first `sleep`s out what's left of the notes
    /// grace, plus the margin, so the notepad's last words are in (t7-vf-08). The pipeline calls it
    /// after the transcript, right before the summary, so the grace overlaps transcription
    /// (t7-grace-overlap).
    pub fn final_notes(
        &self,
        id: i64,
        sleep: &dyn Fn(std::time::Duration),
    ) -> anyhow::Result<String> {
        sleep(self.grace_left(id));
        files::read_or_empty(&self.folder_of(id)?.join(files::NOTES))
    }

    /// What's left of `id`'s notes grace, plus the margin: a summary resumed inside it (work mode
    /// turned on just after the stop) waits it out, so it reads the notepad's last words (t7-vf-30).
    fn grace_left(&self, id: i64) -> std::time::Duration {
        self.db
            .get(id)
            .ok()
            .and_then(|m| m.row.ended_at)
            .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
            .and_then(|ended| {
                (ended.with_timezone(&Utc) + NOTES_GRACE + SUMMARY_MARGIN - self.now())
                    .to_std()
                    .ok()
            })
            .unwrap_or_default()
    }

    /// Starts the next queued summary, in the queue's order, if work mode is on, the summarizer is
    /// set and no meeting's run is going (vc-hunt-M29: the rest wait for its end, `claim`). Carries
    /// on past a meeting that fails to start, returning the first error (VB M6). Work mode going
    /// off mid-drain leaves the rest queued (VB N2).
    fn drain_queue(&self) -> anyhow::Result<()> {
        if !lock(&self.summaries).work_on {
            return Ok(());
        }
        let Some(summarize) = lock(&self.summarizer).clone() else {
            return Ok(());
        };
        let mut first_error = None;
        for id in self.db.queued()? {
            let wait = self.grace_left(id);
            let resumed = self.run_or_queue(id, summarize.clone(), wait, Start::Resume, || {
                // Already off the queue: another drain took it (VB F2).
                if !self.db.unqueue(id)? {
                    return Ok(false);
                }
                self.db.set_status(id, MeetingStatus::Processing, None)?;
                Ok(true)
            });
            match resumed {
                Ok(Began::Started | Began::Skipped) => {}
                Ok(Began::Queued) => break,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Work mode turned on or off (t7 Task 8 wires `WorkMode::on_change` here; keep it quick).
    /// Off, whether by hand, idle or a failed start: summaries being written wait for the next on, and
    /// recording carries on. On: the waiting summaries are written, one at a time (vc-hunt-M29).
    pub fn work_mode_changed(&self, on: bool) -> anyhow::Result<()> {
        if on {
            lock(&self.summaries).work_on = true;
            // Every On drains, including the first one at startup (VB H1).
            return self.drain_queue();
        }
        // Off: the running summaries leave `running` and are queued under the lock, so their runs
        // are superseded and an On can't slip in between (VB M3).
        let (queued, failed) = {
            let mut st = lock(&self.summaries);
            st.work_on = false;
            let mut queued = Vec::new();
            let mut failed = Vec::new();
            let now = (self.cfg.awake)();
            let running: Vec<_> = st.running.drain().collect();
            for (id, (_, ticket)) in running {
                // vc-hunt-L38: a run already going is superseded until it ends (it stops at its
                // next step); the next On's run waits for it.
                if st.started.remove(&ticket) {
                    st.superseded.insert((id, ticket), now);
                }
                match self.db.queue(id) {
                    Ok(()) => queued.push(id),
                    Err(e) => failed.push((id, e)),
                }
            }
            (queued, failed)
        };
        for id in queued {
            self.cfg.work.release();
            (self.cfg.emit)(MeetingEvent::SummaryWaiting { id });
        }
        let mut first_error = None;
        for (id, e) in failed {
            self.cfg.work.release();
            self.fail(id, format!("The summary couldn't be put off: {e:#}"));
            first_error.get_or_insert(e);
        }
        first_error.map_or(Ok(()), Err)
    }

    /// The app is quitting (vb-hunt-cr-M2): summaries being written go back on the queue, as at a
    /// work-mode Off, and a live meeting is stopped as a Stop would (its audio finished, its end
    /// kept, its summary queued), so the next start reads neither as a crash and the next On
    /// writes them. Returns the meeting it stopped. The stop waits for the recorder thread: the app
    /// calls this off the main thread.
    pub fn shutdown(&self) -> anyhow::Result<Option<i64>> {
        // Off first, so the stop's summary is queued rather than started.
        if let Err(e) = self.work_mode_changed(false) {
            log::warn!("meetings: a summary wasn't put off at quit: {e:#}");
        }
        if self.live_id().is_none() {
            return Ok(None);
        }
        self.stop().map(Some)
    }

    /// Fails summaries that have run longer than their limit (a summarizer that crashed or never
    /// reported), so they can be retried and work mode is let go (M2). The limit is `max`, or twice
    /// the meeting's recording when that is longer, capped (`summary_timeout`, t7-9). The app runs
    /// it every minute (`service`). A run's age is the time the PC was awake since it started, so a
    /// sleep (the lid closed) never counts against it (vc-hunt-M28). An expired run whose pipeline
    /// started is superseded until it reports, so the next meeting's run never loads a second model
    /// set beside it (vc-hunt-M29).
    pub fn expire_stuck_summaries(&self, max: chrono::TimeDelta) -> anyhow::Result<Vec<i64>> {
        let now = (self.cfg.awake)();
        let (running, superseded): (Vec<_>, Vec<_>) = {
            let st = lock(&self.summaries);
            let running: Vec<(SummaryJob, std::time::Duration)> = st
                .running
                .iter()
                .map(|(id, (since, ticket))| {
                    let job = SummaryJob {
                        id: *id,
                        ticket: *ticket,
                    };
                    (job, *since)
                })
                .collect();
            let superseded: Vec<(SummaryJob, std::time::Duration)> = st
                .superseded
                .iter()
                .map(|((id, ticket), since)| {
                    let job = SummaryJob {
                        id: *id,
                        ticket: *ticket,
                    };
                    (job, *since)
                })
                .collect();
            (running, superseded)
        };
        // Each meeting's own limit, from its recording's length (read outside the lock).
        let too_long = |job: &SummaryJob, since: &std::time::Duration| {
            let ran = chrono::TimeDelta::from_std(now.saturating_sub(*since))
                .unwrap_or(chrono::TimeDelta::MAX);
            ran > summary_timeout(max, self.recorded(job.id))
        };
        // vc-hunt-L38: a superseded run that never reports holds no meeting back past its limit.
        for (job, since) in &superseded {
            if too_long(job, since) {
                log::warn!(
                    "meeting {}: a superseded run never ended; the next one starts without it",
                    job.id
                );
                self.end_superseded(*job);
            }
        }
        let stuck: Vec<SummaryJob> = running
            .into_iter()
            .filter(|(job, since)| too_long(job, since))
            .map(|(job, _)| job)
            .collect();
        let mut first_error = None;
        for job in &stuck {
            if let Err(e) = self.summary_done_as(
                *job,
                Err("The summary took too long and was stopped. Try again.".into()),
                true,
            ) {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(stuck.iter().map(|j| j.id).collect()), Err)
    }

    /// The name the user's mic is labelled with: set in Meetings settings, else "You" (M2: the
    /// Windows account name, such as "great", isn't the user's name).
    pub fn user_name(&self) -> anyhow::Result<String> {
        Ok(self.db.pref("user_name")?.unwrap_or_else(|| YOU.into()))
    }

    /// The speakers as shown (M2): a meeting saved before the "You" default labelled the user's
    /// own mic with the Windows account name. While the user has set no name, that row shows as
    /// "You"; nothing stored is rewritten, and a name the user set is shown as stored.
    fn shown_speakers(
        rows: Vec<SpeakerRow>,
        set_name: Option<&str>,
        windows_user: Option<&str>,
    ) -> Vec<SpeakerRow> {
        let (None, Some(windows)) = (set_name, windows_user) else {
            return rows;
        };
        rows.into_iter()
            .map(|mut s| {
                if s.source == "user" && s.name.trim().eq_ignore_ascii_case(windows.trim()) {
                    s.name = YOU.into();
                }
                s
            })
            .collect()
    }

    /// The stored transcript text with the shown names (VB LF-L1): a row `shown_speakers`
    /// renamed is renamed in the text too (`**old**:` to `**new**:`), so a transcript read from its
    /// text (no stored segments) still finds each line's speaker. A name another speaker keeps is
    /// left alone.
    fn shown_transcript(md: &str, stored: &[SpeakerRow], shown: &[SpeakerRow]) -> String {
        let mut out = md.to_string();
        for (s, w) in stored.iter().zip(shown) {
            let kept_by_another = stored
                .iter()
                .zip(shown)
                .any(|(o, ow)| o.label != s.label && o.name == s.name && ow.name == o.name);
            if s.name != w.name && !kept_by_another {
                out = out.replace(&format!("**{}**:", s.name), &format!("**{}**:", w.name));
            }
        }
        out
    }

    pub fn set_user_name(&self, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "Your name can't be empty.");
        self.db.set_pref("user_name", name)
    }

    pub fn keep_audio(&self) -> anyhow::Result<bool> {
        Ok(self.db.pref("keep_audio")?.as_deref() == Some("1"))
    }

    pub fn set_keep_audio(&self, on: bool) -> anyhow::Result<()> {
        self.db.set_pref("keep_audio", if on { "1" } else { "0" })
    }

    /// Whether the call detector runs (zoom-3).
    pub fn call_detect(&self) -> anyhow::Result<bool> {
        calls::detect_on(&self.db)
    }

    pub fn set_call_detect(&self, on: bool) -> anyhow::Result<()> {
        calls::set_detect(&self.db, on)
    }

    /// The mode of call app `id` (Ask until set).
    pub fn call_mode(&self, id: &str) -> anyhow::Result<crate::ipc::meeting::CallAppMode> {
        calls::mode(&self.db, id)
    }

    pub fn set_call_mode(
        &self,
        id: &str,
        mode: crate::ipc::meeting::CallAppMode,
    ) -> anyhow::Result<()> {
        calls::set_mode(&self.db, id, mode)
    }

    /// d170, d176 (a): meeting `id`'s summary is saved, so its audio is renamed to its
    /// pending-delete name (`files::audio_pending`), unless "keep audio" is on. The name is the
    /// mark: the sweep deletes a ready meeting's audio only when it carries it, so audio kept while
    /// "keep audio" was on is never swept. False (the audio kept) if there is none, or it can't be
    /// marked.
    fn mark_audio(&self, id: i64) -> bool {
        let data = &self.cfg.data_dir;
        let audio = files::audio_dir(data, id);
        match self.keep_audio() {
            Ok(false) if audio.exists() => {}
            Ok(_) => return false,
            Err(e) => {
                log::warn!("meeting {id}: its audio is kept; keep audio wasn't read: {e:#}");
                return false;
            }
        }
        let marked = files::audio_pending(data, id);
        // A mark a crash left behind goes first, so the rename has room.
        if let Err(e) = delete_dir(&marked) {
            log::warn!("meeting {id}: its audio is kept; an old mark is in the way: {e:#}");
            return false;
        }
        if let Err(e) = std::fs::rename(&audio, &marked) {
            log::warn!("meeting {id}: its audio is kept; it couldn't be marked: {e}");
            return false;
        }
        true
    }

    /// d170, d171: deletes meeting `id`'s audio, marked or not and whatever "keep audio" says, for
    /// the meeting delete (call it before the row goes); its notes, transcript and summary stay.
    /// Refused while the meeting records, or while a summary or retry for it runs or waits for work
    /// mode (d172). A failure is told.
    pub fn remove_audio(&self, id: i64) -> anyhow::Result<()> {
        // Under the summaries lock, which a retry or resume takes to start: none starts in between.
        let st = lock(&self.summaries);
        let row = self.db.get(id)?.row;
        anyhow::ensure!(
            !Meetings::audio_in_use(&st, &row),
            "This meeting is still recording or its notes are being made, so its audio can't be deleted yet."
        );
        delete_dir(&files::audio_pending(&self.cfg.data_dir, id))?;
        delete_dir(&files::audio_dir(&self.cfg.data_dir, id))
    }

    /// d170, d172, d176: deletes meeting audio nothing needs any more: audio its saved summary
    /// marked (a crash or a failed delete left it: vb-hunt-cr-L2, vc-hunt-M13); with "keep audio"
    /// off, a failed or interrupted meeting's once `AUDIO_KEPT_FOR` has passed since its end, and a
    /// folder with no meeting (a failed start's, or a damaged or restored database's) once
    /// `AUDIO_KEPT_FOR` has passed since its last change. A ready meeting's unmarked audio was kept
    /// by "keep audio" and is never swept. Never a meeting recording, or one whose summary or retry
    /// runs or waits for work mode. A database made at this start, or one that can't be read,
    /// deletes nothing. Cheap: one folder listing and one query. The app runs it at startup and
    /// every minute (`service`). Returns the meetings whose audio went.
    pub fn sweep_audio(&self) -> anyhow::Result<Vec<i64>> {
        if self.db.created_now() {
            return Ok(Vec::new());
        }
        let keep = self.keep_audio()?;
        let dirs = match std::fs::read_dir(files::audio_root(&self.cfg.data_dir)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.context("reading the meeting audio folder")?,
        };
        let found: Vec<(i64, bool, PathBuf)> = dirs
            .filter_map(|d| {
                let path = d.ok()?.path();
                let (id, marked) = files::audio_folder(path.file_name()?.to_str()?)?;
                Some((id, marked, path))
            })
            .collect();
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let now = self.now();
        // Under the summaries lock throughout, which a retry or resume takes to start: none starts
        // on a meeting in between (d172). The rows are read after the folders (a meeting's row is
        // made before its folder), and all is decided before anything is deleted, so a database
        // that can't be read deletes nothing (d176).
        let st = lock(&self.summaries);
        let rows: Vec<MeetingRow> = self.db.list()?.into_iter().map(|m| m.row).collect();
        let mut due = Vec::new();
        for (id, marked, path) in found {
            if (keep && !marked) || st.running.contains_key(&id) {
                continue;
            }
            let go = match rows.iter().find(|r| r.id == id) {
                None => orphan_expired(&path, now),
                Some(row) if Meetings::audio_in_use(&st, row) => false,
                Some(_) if marked => true,
                Some(row) => audio_expired(row, now),
            };
            if go {
                due.push((id, path));
            }
        }
        let mut gone = Vec::new();
        let mut first_error = None;
        for (id, path) in due {
            match delete_dir(&path) {
                Ok(()) => gone.push(id),
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        drop(st);
        first_error.map_or(Ok(gone), Err)
    }

    /// Whether meeting `row`'s audio is in use: it records, or a summary or retry for it runs or
    /// waits for work mode (d172). Read under the summaries lock (`st`).
    fn audio_in_use(st: &Summaries, row: &MeetingRow) -> bool {
        use MeetingStatus::{Processing, Recording, Waiting};
        let busy = matches!(row.status, Recording | Processing | Waiting);
        busy || st.running.contains_key(&row.id)
    }

    /// Until when meeting `row`'s audio is kept for a retry (d170): a failed or interrupted
    /// meeting's, while its audio is there and "keep audio" is off. `None` otherwise.
    fn audio_kept_until(&self, row: &MeetingRow) -> anyhow::Result<Option<DateTime<Utc>>> {
        use MeetingStatus::{Failed, Unfinished};
        let kept = matches!(row.status, Failed | Unfinished)
            && files::audio_dir(&self.cfg.data_dir, row.id).exists()
            && !self.keep_audio()?;
        Ok(if kept { audio_expires(row) } else { None })
    }

    /// The listener's port and pairing token. The token is made once per install and kept.
    pub fn pairing(&self) -> anyhow::Result<Pairing> {
        let port = self
            .db
            .pref("port")?
            .and_then(|p| p.parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let token = match self.db.pref("token")? {
            Some(t) => t,
            // Two first calls at once agree on one token (L4).
            None => self.db.pref_or_insert("token", &new_token()?)?,
        };
        Ok(Pairing { port, token })
    }
}

/// Forgets each meeting a crash cut off before it recorded anything (vb-hunt-cr-L3): Whisper died
/// between its row and its recorder, so it has no audio, notes or flags, and finishing it would only
/// write an empty "too short" summary. One with any of them is kept, and finished.
fn forget_unrecorded(
    db: &MeetingDb,
    docs_dir: &std::path::Path,
    data_dir: &std::path::Path,
) -> anyhow::Result<()> {
    for (id, dir) in db.cut_off_recordings()? {
        let audio = files::audio_dir(data_dir, id);
        let folder = files::meetings_dir(docs_dir).join(&dir);
        let notes = files::read_or_empty(&folder.join(files::NOTES))?;
        let recorded = session::recorded_ms(&audio).unwrap_or(0) > 0;
        if recorded || !notes.trim().is_empty() || !db.flags(id)?.is_empty() {
            continue;
        }
        log::info!("meeting {id} was cut off before it recorded anything; forgotten");
        let _ = std::fs::remove_dir_all(&audio);
        if !dir.is_empty() {
            let _ = std::fs::remove_file(folder.join(files::NOTES));
            let _ = std::fs::remove_dir(&folder);
        }
        db.delete(id)?;
    }
    Ok(())
}

/// Gives each meeting a crash cut off an end (vb-hunt-cr-M1): its start plus the audio it kept (the
/// tracks' headers are flushed every second), else when its audio was last written, else its start;
/// never past `now`. Its summary's limit then follows its length (`summary_timeout`), not the floor.
fn end_cut_off(
    db: &MeetingDb,
    data_dir: &std::path::Path,
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    for (id, started) in db.unended()? {
        let Ok(started) = DateTime::parse_from_rfc3339(&started) else {
            continue;
        };
        let started = started.with_timezone(&Utc);
        let audio = files::audio_dir(data_dir, id);
        let from_audio = session::recorded_ms(&audio)
            .filter(|ms| *ms > 0)
            .and_then(|ms| i64::try_from(ms).ok())
            .and_then(|ms| started.checked_add_signed(chrono::TimeDelta::milliseconds(ms)));
        let written = session::last_written(&audio).map(DateTime::<Utc>::from);
        let ended = from_audio.or(written).unwrap_or(started);
        db.set_ended_if_unset(id, ended.min(now).max(started))?;
    }
    Ok(())
}

/// The user's own mic when they set no name in Meetings settings (M2).
const YOU: &str = "You";

/// The Windows account name, when Windows gives one.
fn windows_user() -> Option<String> {
    std::env::var("USERNAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
}

/// The tray (and the app's notices) say what a live meeting must not hide: its mic was lost
/// (vc-hunt-H1), cleared when the mic is back or the meeting stops; its audio couldn't be written,
/// so it was stopped (vc-hunt-M4), kept until the next meeting starts.
fn tray_notice(app: &tauri::AppHandle, e: &MeetingEvent) {
    use crate::notices::{clear_matching, raise_without_overlay, Notice, NoticeCode, NoticeSource};
    let lost_mic = Some(NoticeCode::NoMicrophone);
    match e {
        MeetingEvent::MicLost { .. } => raise_without_overlay(
            app,
            Notice::new(NoticeCode::NoMicrophone, NoticeSource::Meeting)
                .with_detail("The meeting's mic stopped; the call is still recorded.".to_string()),
        ),
        MeetingEvent::RecordingFailed { reason, .. } => {
            let why = format!("The meeting stopped: its audio couldn't be written ({reason}).");
            let notice = Notice::new(NoticeCode::RecordingFailed, NoticeSource::Meeting);
            raise_without_overlay(app, notice.with_detail(why))
        }
        MeetingEvent::MicBack { .. } | MeetingEvent::Stopped { .. } => {
            clear_matching(app, NoticeSource::Meeting, lost_mic)
        }
        MeetingEvent::Started { .. } => clear_matching(app, NoticeSource::Meeting, None),
        _ => {}
    }
}

/// vc-hunt-M3: the meeting a meeting event's error is about, for the tray: `Some(Some(id))` for
/// meeting `id`'s failed summary, `Some(None)` for an error with no meeting to open (a start or a
/// stop that failed, a recorder that died); `None` for an event that is no error.
pub(crate) fn tray_error(e: &MeetingEvent) -> Option<Option<i64>> {
    match e {
        MeetingEvent::SummaryFailed { id, .. } => Some(Some(*id)),
        MeetingEvent::Error { .. } => Some(None),
        _ => None,
    }
}

/// vc-hunt-M1: the notes folder the user chose (the database's, set from Settings), else the
/// default.
fn chosen_docs_dir(app: &tauri::AppHandle) -> PathBuf {
    let store = tauri::Manager::try_state::<crate::store::StoreState>(app);
    let chosen = store.as_ref().and_then(|s| s.0.get()).map(|db| db.docs());
    chosen.unwrap_or_else(crate::store::user_docs_dir)
}

/// The app's meeting service, once `service` has built it.
static SERVICE: OnceLock<Meetings> = OnceLock::new();

/// The meeting service if it was ever built; never builds it. A quit with none built has no
/// meeting or summary to put away (vb-hunt-cr-M2).
pub fn built_service() -> Option<&'static Meetings> {
    SERVICE.get()
}

/// d197 (VC's point 3, for VB): work mode's changes reach the meetings service on a thread of
/// their own, one at a time, in the order they came. A work-mode hook runs on whichever thread
/// changed work mode (an async command's worker, the main thread at the start), and the meetings'
/// change writes whisper.db (an Off queues the summaries being written; the first one builds the
/// service, opening the database), which can wait up to the busy wait.
pub struct WorkModeRelay(std::sync::mpsc::Sender<bool>);

impl WorkModeRelay {
    /// A relay that applies each change with `apply`, on its own thread.
    pub fn new(apply: impl Fn(bool) + Send + Sync + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("meeting-work-mode".into())
            .spawn(move || {
                for on in rx {
                    apply(on);
                }
            });
        if let Err(e) = spawned {
            log::warn!("meeting summaries: work mode relay not started: {e}");
        }
        Self(tx)
    }

    /// Hands `on` to the relay's thread, at once; the changes are applied in the order given.
    pub fn changed(&self, on: bool) {
        if self.0.send(on).is_err() {
            log::warn!("meeting summaries: work mode change not applied (its thread is gone)");
        }
    }
}

/// The meetings' database: the app's own whisper.db in `data` (`store::user_data_dir()`), the file
/// `store::db::Db` opens.
pub(crate) fn db_file(data: &Path) -> PathBuf {
    data.join("whisper.db")
}

/// The app's meeting service, built on first use with the real folders and clock.
pub fn service(app: &tauri::AppHandle) -> anyhow::Result<&'static Meetings> {
    static INIT: Mutex<()> = Mutex::new(());
    if let Some(m) = SERVICE.get() {
        return Ok(m);
    }
    let _guard = lock(&INIT);
    if let Some(m) = SERVICE.get() {
        return Ok(m);
    }
    let tray = app.clone();
    let owner = app.clone();
    let watch_app = app.clone();
    let mic_app = app.clone();
    let notes_app = app.clone();
    let notice_app = app.clone();
    let cleared_app = app.clone();
    let level_app = app.clone();
    let app = app.clone();
    // d200: the portable folder in a portable copy, as for the rest of the app.
    let data = crate::store::user_data_dir();
    let emit: Arc<dyn Fn(MeetingEvent) + Send + Sync> = Arc::new(move |e| {
        use tauri_specta::Event;
        tray_notice(&app, &e);
        // vc-hunt-M3: an error is shown in the tray too, whichever tab is open, or none.
        if let Some(about) = tray_error(&e) {
            crate::tray::set_meeting_error(&app, about);
        }
        if let Err(err) = e.emit(&app) {
            log::warn!("meeting event not sent: {err}");
        }
    });
    let text_models = models::app_lifecycle();
    if let Some(life) = &text_models {
        // The meeting HUD's "Preparing the notes model…" and the rule-10 message (Task 16).
        let emit = emit.clone();
        life.watch(move |role, status| {
            if role == whisper_ai::llm::Role::Meeting {
                emit(MeetingEvent::NotesModel {
                    status: status.clone(),
                });
            }
        });
    }
    // t7-3-vb-xbranch: a meeting and its summary keep work mode on (the 30-minute idle timer).
    let work: Arc<dyn WorkHold> =
        match tauri::Manager::try_state::<crate::workmode::WorkMode>(&tray) {
            Some(wm) => Arc::new(session::WorkModeHold(wm.inner().clone())),
            None => {
                log::warn!("meetings: no work mode to hold; idle may end it during a meeting");
                Arc::new(session::NoHold)
            }
        };
    let meetings = Meetings::open(MeetingsConfig {
        // shortcut: the app database file by name; switch to D1-RUNTIME's `Db` handle when it lands.
        db_path: db_file(&data),
        docs_dir: crate::store::user_docs_dir(),
        notes_dir: Box::new(move || chosen_docs_dir(&notes_app)),
        data_dir: data,
        clock: Arc::new(crate::clock::SystemClock),
        offset: None,
        // Decision 78 (d): the mic picked in Settings (dictation's choice), read at each start.
        capture: Box::new(move || {
            let picked = crate::settings::get_settings(&mic_app).selected_microphone;
            Box::new(capture::LiveCapture::new().picking(picked))
        }),
        work,
        emit,
        // The app's text models, shared with dictation: a meeting loads the meeting model (t6 Task 15).
        text_models,
        live_changed: Box::new(move |started| crate::tray::set_meeting(&tray, started)),
        open_track: None,
        // vc-hunt-M4: ended on its own thread; the recorder's would join itself.
        recording_failed: Arc::new(|id, kind| {
            let spawned = std::thread::Builder::new()
                .name("meeting-interrupted".into())
                .spawn(move || match SERVICE.get() {
                    Some(m) => m.interrupt(id, kind),
                    None => log::warn!("meeting {id}: no service to end it"),
                });
            if let Err(e) = spawned {
                log::warn!("meeting {id}: not ended after its write error: {e}");
            }
        }),
        // A deleted meeting's notes go to the Recycle Bin (vc-hunt-H5, ruling d171). If Windows asks
        // before deleting them for good, it asks over the main window (d189).
        recycle: Box::new(move |path| {
            let main = tauri::Manager::get_webview_window(&owner, "main")
                .and_then(|w| w.hwnd().ok())
                .map(|h| h.0 as isize);
            files::recycle(path, main)
        }),
        // d197: the user is told in the main window's notices and the tray.
        write_failed: Arc::new(move |lost: String, cause: String| {
            crate::notices::write_failed(&notice_app, lost, cause)
        }),
        write_cleared: Arc::new(move |lost: String| {
            crate::notices::write_cleared(&cleared_app, &lost)
        }),
        awake: Arc::new(awake_time),
        after: Box::new(|delay, job| {
            let spawned = std::thread::Builder::new()
                .name("meeting-summary-wait".into())
                .spawn(move || {
                    std::thread::sleep(delay);
                    job();
                });
            if let Err(e) = spawned {
                log::warn!("meeting summary not scheduled: {e}");
            }
        }),
        find_call: Box::new(proc::call_window),
        resolve_pid: Box::new(|pid| {
            let pid = pid?;
            let table = proc::snapshot();
            match proc::call_browser(pid, std::process::id(), |q| table.get(&q).cloned()) {
                Ok(browser) => Some(browser),
                Err(why) => {
                    log::warn!(
                        "meeting: not recording one browser ({why}); everything but Whisper"
                    );
                    None
                }
            }
        }),
    })?;
    let service = SERVICE.get_or_init(|| meetings);
    service.on_level(Arc::new(move |level| {
        use tauri::Emitter;
        // Not a `meeting` event: nothing reads the meeting again for it.
        let _ = level_app.emit(LEVEL_EVENT, level);
    }));
    // t7-9: the stop's notes (transcript, speakers, summary) are made by the pipeline, on the thread
    // `after` started for the run. Setting it drains any summary queued before it was set.
    let steps = pipeline::app_steps();
    service.set_summarizer(move |job| pipeline::run(service, job, &steps));
    // A summarizer that never reports is failed after SUMMARY_TIMEOUT, so work mode is let go and the
    // summary can be retried, whether or not the Meetings tab is open (VB M2). The meeting audio
    // sweep runs at startup and then every minute too (d170).
    let spawned = std::thread::Builder::new()
        .name("meeting-summary-expiry".into())
        .spawn(move || loop {
            if let Err(e) = service.sweep_audio() {
                log::warn!("meeting audio not swept: {e:#}");
            }
            std::thread::sleep(std::time::Duration::from_secs(60));
            if let Err(e) = service.expire_stuck_summaries(SUMMARY_TIMEOUT) {
                log::warn!("stuck meeting summaries not expired: {e:#}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("meeting summary expiry not started: {e}");
    }
    // vc-t17-del-L4, d197, d199: a delete's clean-up still owed, tried again once its wait is
    // over (10 s on), here and never at the start; its own thread, so its seconds-long waits
    // keep to time.
    let scrubbing = std::thread::Builder::new()
        .name("meeting-scrub".into())
        .spawn(move || loop {
            if let Err(e) = service.retry_scrub() {
                log::warn!("meeting delete: the clean-up still owed not tried: {e:#}");
            }
            std::thread::sleep(SCRUB_TICK);
        });
    if let Err(e) = scrubbing {
        log::warn!("meeting delete clean-up tick not started: {e}");
    }
    // zoom-3: the call watch; nothing starts while recording a call app is off (migration #10).
    callwatch::start(&watch_app);
    Ok(service)
}

#[cfg(test)]
mod tests {
    use super::store::Retry;
    use super::*;
    use crate::clock::TestClock;
    use session::tests::ReplayCapture;
    use std::sync::atomic::{AtomicI32, Ordering};

    struct Hold(AtomicI32);
    impl WorkHold for Hold {
        fn hold(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn release(&self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Harness {
        dir: tempfile::TempDir,
        /// The notes folder the user chose (`notes_dir`): `docs` until a test changes it.
        notes: Arc<Mutex<PathBuf>>,
        /// The data folder the meetings open (their whisper.db and audio): `data` until a test
        /// changes it before `open`.
        data: PathBuf,
        clock: Arc<TestClock>,
        hold: Arc<Hold>,
        events: Arc<Mutex<Vec<MeetingEvent>>>,
        pids: Arc<Mutex<Option<Option<u32>>>>,
        origins: Arc<Mutex<Option<std::time::Instant>>>,
        /// The faked call window's pid (`find_call`).
        window: Arc<Mutex<Option<u32>>>,
        /// What the replay capture reports, and its frames when set.
        info: Arc<Mutex<session::CaptureInfo>>,
        frames: Arc<Mutex<Option<Replay>>>,
        /// When set, the next capture sends its frames only once this opens.
        frames_gate: Arc<Mutex<Option<crossbeam_channel::Receiver<()>>>>,
        /// The capture's call-lost hook of the last meeting started (`ReplayCapture::lost`).
        call_lost: Arc<Mutex<Option<session::CallLost>>>,
        /// What the replay capture says of the mic at start.
        mic_changes: Arc<Mutex<Vec<session::MicChange>>>,
        deferred: Arc<Mutex<Vec<(std::time::Duration, Job)>>>,
        /// The awake clock (`MeetingsConfig::awake`): `advance` moves it with the wall clock,
        /// `sleep_pc` doesn't.
        awake: Arc<Mutex<std::time::Duration>>,
        fail_capture: Arc<std::sync::atomic::AtomicBool>,
        /// Runs on each event after it is recorded (to act mid-operation).
        on_emit: Arc<Mutex<Option<EmitHook>>>,
        /// What the tray was told of the live meeting (`live_changed`), in order.
        tray: Arc<Mutex<Vec<Option<std::time::Instant>>>>,
        /// How the recorder opens its track files (`None`: on disk).
        open_track: Arc<Mutex<Option<session::OpenTrack>>>,
        /// The recordings a write error stopped (`recording_failed`), in order; the test calls
        /// `interrupt` for them by hand, as the app does on its own thread.
        failed: Arc<Mutex<Vec<(i64, std::io::ErrorKind)>>>,
        /// The text models' lifecycle over a recording host (no real model, rule 7).
        text: Arc<models::Lifecycle>,
        host: Arc<TextHost>,
        /// The notes the fake Recycle Bin took, in order: tests never use the real one (vc-hunt-H5).
        recycled: Arc<Mutex<Vec<PathBuf>>>,
        /// When set, the fake Recycle Bin refuses.
        recycle_fails: Arc<std::sync::atomic::AtomicBool>,
        /// When set, the notes' drive has no Recycle Bin: the fake leaves the file where it is.
        no_bin: Arc<std::sync::atomic::AtomicBool>,
        /// d189 L3: the Recycle Bin is off for the notes' drive, so Windows asks before deleting
        /// them for good: 1, the user says No (the file stays); 2, Yes (it is deleted). 0: not off.
        bin_off: Arc<std::sync::atomic::AtomicU8>,
        /// vc-t17-del-L2: runs in the fake Recycle Bin after it took the notes, mid-delete.
        in_bin: Arc<Mutex<Option<BinHook>>>,
        /// d197: what the user was told of failed writes (`write_failed`): what was lost, and why.
        write_failures: Arc<Mutex<Vec<(String, String)>>>,
        /// d199: the failed writes the notice let go (`write_cleared`).
        write_cleared: Arc<Mutex<Vec<String>>>,
    }

    type BinHook = Box<dyn Fn() + Send>;

    /// Which text models are loaded, as the lifecycle asks; nothing real runs.
    #[derive(Default)]
    struct TextHost(
        Mutex<std::collections::HashSet<whisper_ai::llm::Role>>,
        /// When set, a load waits for a token (or the sender's drop) first.
        Mutex<Option<crossbeam_channel::Receiver<()>>>,
    );

    impl models::Host for TextHost {
        fn ensure(&self, role: whisper_ai::llm::Role) -> anyhow::Result<()> {
            let gate = self.1.lock().unwrap().clone();
            if let Some(gate) = gate {
                let _ = gate.recv();
            }
            self.0.lock().unwrap().insert(role);
            Ok(())
        }
        fn release(&self, role: whisper_ai::llm::Role) {
            self.0.lock().unwrap().remove(&role);
        }
        fn loaded(&self, role: whisper_ai::llm::Role) -> bool {
            self.0.lock().unwrap().contains(&role)
        }
        fn need_bytes(&self, _: whisper_ai::llm::Role) -> u64 {
            0
        }
        fn shared(&self) -> bool {
            false
        }
        fn ready(&self, role: whisper_ai::llm::Role) -> bool {
            self.0.lock().unwrap().contains(&role)
        }
        fn failed(&self, _: whisper_ai::llm::Role) -> Option<String> {
            None
        }
    }

    impl TextHost {
        /// (dictation, meeting) loaded.
        fn loaded(&self) -> (bool, bool) {
            use whisper_ai::llm::Role;
            let roles = self.0.lock().unwrap();
            (
                roles.contains(&Role::Dictation),
                roles.contains(&Role::Meeting),
            )
        }
    }

    type EmitHook = Arc<dyn Fn(&MeetingEvent) + Send + Sync>;

    /// Frames a replay capture sends instead of its tone.
    type Replay = Vec<(session::Track, crate::audio::Frame)>;

    struct FailCapture;
    impl Capture for FailCapture {
        fn start(
            &mut self,
            _target_pid: Option<u32>,
            _origin: std::time::Instant,
            _frames: crossbeam_channel::Sender<(session::Track, crate::audio::Frame)>,
            _call_lost: session::CallLost,
            _mic_changed: session::MicChanged,
        ) -> anyhow::Result<session::CaptureInfo> {
            anyhow::bail!("no audio device")
        }
        fn stop(&mut self) {}
    }

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    impl Harness {
        fn new() -> Harness {
            let host = Arc::new(TextHost::default());
            let clock = Arc::new(TestClock::new(t("2026-11-29T11:05:00Z")));
            let text = Arc::new(models::Lifecycle::new(
                host.clone(),
                clock.clone(),
                || None,
                whisper_ai::llm::Role::Dictation,
            ));
            let dir = tempfile::tempdir().unwrap();
            let notes = Arc::new(Mutex::new(dir.path().join("docs")));
            let data = dir.path().join("data");
            Harness {
                dir,
                notes,
                data,
                clock,
                hold: Arc::new(Hold(AtomicI32::new(0))),
                events: Default::default(),
                pids: Default::default(),
                origins: Default::default(),
                window: Default::default(),
                info: Arc::new(Mutex::new(session::CaptureInfo {
                    source: CaptureSource::Browser,
                    echo_cancelled: true,
                    mic: true,
                    mic_name: None,
                    mic_fallback: false,
                    mic_blocked: false,
                })),
                frames: Default::default(),
                frames_gate: Default::default(),
                call_lost: Default::default(),
                mic_changes: Default::default(),
                deferred: Default::default(),
                awake: Default::default(),
                fail_capture: Default::default(),
                on_emit: Default::default(),
                tray: Default::default(),
                open_track: Default::default(),
                failed: Default::default(),
                text,
                host,
                recycled: Default::default(),
                recycle_fails: Default::default(),
                no_bin: Default::default(),
                bin_off: Default::default(),
                in_bin: Default::default(),
                write_failures: Default::default(),
                write_cleared: Default::default(),
            }
        }

        /// Opens the service as the app does once work mode's registration has said On.
        fn open(&self) -> Meetings {
            let m = self.open_raw();
            m.work_mode_changed(true).unwrap();
            m
        }

        /// Opens the service before work mode has said anything (work mode off).
        fn open_raw(&self) -> Meetings {
            let events = self.events.clone();
            let on_emit = self.on_emit.clone();
            let pids = self.pids.clone();
            let origins = self.origins.clone();
            let window = self.window.clone();
            let info = self.info.clone();
            let frames = self.frames.clone();
            let frames_gate = self.frames_gate.clone();
            let call_lost = self.call_lost.clone();
            let mic_changes = self.mic_changes.clone();
            let deferred = self.deferred.clone();
            let awake = self.awake.clone();
            let fail = self.fail_capture.clone();
            let tray = self.tray.clone();
            let failed = self.failed.clone();
            let recycled = self.recycled.clone();
            let recycle_fails = self.recycle_fails.clone();
            let no_bin = self.no_bin.clone();
            let bin_off = self.bin_off.clone();
            let in_bin = self.in_bin.clone();
            let write_failures = self.write_failures.clone();
            let write_cleared = self.write_cleared.clone();
            let bin = self.dir.path().join("bin");
            let notes = self.notes.clone();
            Meetings::open(MeetingsConfig {
                db_path: db_file(&self.data),
                docs_dir: self.dir.path().join("docs"),
                notes_dir: Box::new(move || notes.lock().unwrap().clone()),
                data_dir: self.data.clone(),
                clock: self.clock.clone(),
                offset: Some(FixedOffset::east_opt(9 * 3600).unwrap()),
                capture: Box::new(move || {
                    if fail.load(Ordering::SeqCst) {
                        return Box::new(FailCapture) as Box<dyn Capture>;
                    }
                    let mut c = ReplayCapture::tone(200);
                    c.started_with = pids.clone();
                    c.origin = origins.clone();
                    c.info = info.lock().unwrap().clone();
                    if let Some(f) = frames.lock().unwrap().clone() {
                        c.frames = f;
                    }
                    c.gate = frames_gate.lock().unwrap().take();
                    c.lost = call_lost.clone();
                    c.mic_changes = mic_changes.lock().unwrap().clone();
                    Box::new(c)
                }),
                work: self.hold.clone(),
                emit: Arc::new(move |e| {
                    events.lock().unwrap().push(e.clone());
                    let hook = on_emit.lock().unwrap().clone();
                    if let Some(hook) = hook {
                        hook(&e);
                    }
                }),
                find_call: Box::new(move || *window.lock().unwrap()),
                resolve_pid: Box::new(|pid| {
                    pid.map(|p| proc::CallBrowser {
                        pid: p + 1000,
                        name: "Chrome".into(),
                        kind: calls::CallKind::Browser,
                    })
                }),
                after: Box::new(move |delay, job| deferred.lock().unwrap().push((delay, job))),
                text_models: Some(self.text.clone()),
                live_changed: Box::new(move |started| tray.lock().unwrap().push(started)),
                open_track: self.open_track.lock().unwrap().clone(),
                recording_failed: Arc::new(move |id, kind| failed.lock().unwrap().push((id, kind))),
                // Moves the file out of the meeting's folder into the test's own "bin", as the real
                // Recycle Bin would, and records it; on a drive with no Recycle Bin it leaves it.
                recycle: Box::new(
                    move |path: &std::path::Path| -> anyhow::Result<files::Recycled> {
                        anyhow::ensure!(
                            !recycle_fails.load(Ordering::SeqCst),
                            "the Recycle Bin is full"
                        );
                        if no_bin.load(Ordering::SeqCst) {
                            return Ok(files::Recycled::NoBin);
                        }
                        match bin_off.load(Ordering::SeqCst) {
                            1 => return Ok(files::Recycled::Declined),
                            2 => {
                                std::fs::remove_file(path)?;
                                return Ok(files::Recycled::Destroyed);
                            }
                            _ => {}
                        }
                        std::fs::create_dir_all(&bin)?;
                        let mut taken = recycled.lock().unwrap();
                        std::fs::rename(path, bin.join(taken.len().to_string()))?;
                        taken.push(path.to_path_buf());
                        drop(taken);
                        if let Some(hook) = in_bin.lock().unwrap().as_ref() {
                            hook();
                        }
                        Ok(files::Recycled::Moved)
                    },
                ),
                write_failed: Arc::new(move |lost: String, cause: String| {
                    write_failures.lock().unwrap().push((lost, cause))
                }),
                write_cleared: Arc::new(move |lost: String| {
                    write_cleared.lock().unwrap().push(lost)
                }),
                awake: Arc::new(move || *awake.lock().unwrap()),
            })
            .unwrap()
        }

        /// Runs the delayed jobs (the stop-time summary); returns their delays.
        fn run_deferred(&self) -> Vec<std::time::Duration> {
            let jobs: Vec<_> = self.deferred.lock().unwrap().drain(..).collect();
            jobs.into_iter()
                .map(|(delay, job)| {
                    job();
                    delay
                })
                .collect()
        }

        fn advance(&self, secs: i64) {
            let now = self.clock.now();
            self.clock.set(now + chrono::Duration::seconds(secs));
            // The awake clock only goes forward: a step back of the wall clock leaves it.
            if secs > 0 {
                *self.awake.lock().unwrap() += std::time::Duration::from_secs(secs.unsigned_abs());
            }
        }

        /// The PC sleeps (the lid closed) for `secs`: the wall clock moves on, the awake clock
        /// doesn't.
        fn sleep_pc(&self, secs: i64) {
            let now = self.clock.now();
            self.clock.set(now + chrono::Duration::seconds(secs));
        }

        fn events(&self) -> Vec<MeetingEvent> {
            self.events.lock().unwrap().clone()
        }

        fn audio(&self, id: i64) -> PathBuf {
            files::audio_dir(&self.data, id)
        }
    }

    /// Tray gaps 4 and 5 (VB on tray-followups): the start tells the tray the meeting's origin, so
    /// its status line and clock show; the stop clears them.
    #[test]
    fn the_tray_follows_the_live_meeting() {
        let h = Harness::new();
        let m = h.open();
        m.start(Some(7)).unwrap();
        let origin = m.live_origin().unwrap();
        assert_eq!(*h.tray.lock().unwrap(), vec![Some(origin)]);
        m.stop().unwrap();
        assert_eq!(*h.tray.lock().unwrap(), vec![Some(origin), None]);
    }

    /// t7 Task 8 `meeting_keybind_starts`: the meeting keybind (and the tray's meeting item) starts a
    /// meeting, and a second press stops it, without a window of Whisper's.
    #[test]
    fn meeting_keybind_starts_and_stops_a_meeting() {
        let h = Harness::new();
        let m = h.open();
        m.meeting_keybind();
        let id = m.live_id().expect("the keybind started a meeting");
        m.meeting_keybind();
        assert_eq!(m.live_id(), None, "the second press stopped it");
        assert_eq!(
            h.events(),
            vec![MeetingEvent::Started { id }, MeetingEvent::Stopped { id }]
        );
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
    }

    /// t7 Task 8 `flag_keybind_flags`: the flag keybind (and the tray's flag item) flags the live
    /// meeting.
    #[test]
    fn flag_keybind_flags_the_live_meeting() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.flag_keybind();
        assert_eq!(m.get(id).unwrap().flags.len(), 1);
        assert!(matches!(
            h.events().last(),
            Some(MeetingEvent::Flagged { .. })
        ));
    }

    /// The flag keybind outside a meeting does nothing: no error pops up over whatever has focus.
    #[test]
    fn flag_keybind_without_a_meeting_does_nothing() {
        let h = Harness::new();
        let m = h.open();
        m.flag_keybind();
        assert!(h.events().is_empty(), "{:?}", h.events());
        assert!(m.list().unwrap().is_empty());
    }

    /// The keybind has no screen to answer on: a start that fails is told as an error event, which
    /// the app shows, and nothing is left running.
    #[test]
    fn a_meeting_keybind_that_fails_says_why() {
        let h = Harness::new();
        h.fail_capture.store(true, Ordering::SeqCst);
        let m = h.open();
        m.meeting_keybind();
        assert_eq!(m.live_id(), None);
        match h.events().as_slice() {
            [MeetingEvent::Error { message }] => assert!(
                message.starts_with("Couldn't start recording the meeting"),
                "{message}"
            ),
            other => panic!("expected one error event, got {other:?}"),
        }
    }

    /// A start that fails never shows a meeting in the tray.
    #[test]
    fn a_failed_start_tells_the_tray_nothing() {
        let h = Harness::new();
        h.fail_capture.store(true, Ordering::SeqCst);
        let m = h.open();
        assert!(m.start(Some(7)).is_err());
        assert!(h.tray.lock().unwrap().is_empty());
    }

    #[test]
    fn start_turns_work_mode_on() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(Some(7)).unwrap();
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 1);
        assert_eq!(h.events(), vec![MeetingEvent::Started { id }]);
        assert_eq!(m.live_id(), Some(id));
        assert_eq!(m.list().unwrap()[0].status, MeetingStatus::Recording);
        let folder = h
            .dir
            .path()
            .join("docs")
            .join("meetings")
            .join("2026-11-29-2005");
        assert!(
            folder.is_dir(),
            "the folder is named from the local start time"
        );
    }

    #[test]
    fn meeting_keeps_work_mode_on() {
        let h = Harness::new();
        let m = h.open();
        m.start(None).unwrap();
        h.advance(30 * 60);
        m.flag().unwrap();
        assert_eq!(
            h.hold.0.load(Ordering::SeqCst),
            1,
            "still held after 30 idle minutes"
        );
        m.stop().unwrap();
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn target_pid_is_resolved_before_capture() {
        let h = Harness::new();
        let m = h.open();
        m.start(Some(7)).unwrap();
        assert_eq!(*h.pids.lock().unwrap(), Some(Some(1007)));
    }

    /// zoom-3: the Undo discards the live meeting without asking for a summary, and deletes it.
    #[test]
    fn discard_live_stops_deletes_and_asks_for_no_summary() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.discard_live(id).unwrap();
        assert_eq!(m.live_id(), None);
        assert!(m.db.get(id).is_err(), "the meeting is gone");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "work mode is let go");
        assert!(
            h.events()
                .iter()
                .any(|e| matches!(e, MeetingEvent::Stopped { id: i } if *i == id)),
            "the UI hears it stopped"
        );
    }

    #[test]
    fn discarding_another_meeting_changes_nothing() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(m.discard_live(id + 99).is_err());
        assert_eq!(m.live_id(), Some(id), "still recording");
    }

    /// zoom-3 / zoom-4: Record starts with the Zoom pid and stores `app` + "Zoom". The old CHECK
    /// refuses `app`, so this runs with migration #10.
    #[test]
    fn start_call_records_the_zoom_pid_and_stores_the_app() {
        let h = Harness::new();
        let m = h.open();
        let id = m
            .start_call(proc::CallBrowser {
                pid: 7,
                name: "Zoom".into(),
                kind: crate::meeting::calls::CallKind::App,
            })
            .unwrap();
        assert_eq!(*h.pids.lock().unwrap(), Some(Some(7)));
        let row = m.db.capture(id).unwrap();
        assert_eq!(row.source, CaptureSource::App);
        assert_eq!(row.app.as_deref(), Some("Zoom"));
    }

    #[test]
    fn one_meeting_at_a_time_and_stop_needs_one() {
        let h = Harness::new();
        let m = h.open();
        assert!(m
            .stop()
            .unwrap_err()
            .to_string()
            .contains("No meeting is running"));
        m.start(None).unwrap();
        assert!(m
            .start(None)
            .unwrap_err()
            .to_string()
            .contains("already running"));
    }

    #[test]
    fn flag_marks_60s() {
        assert_eq!(
            flag_span(300_000),
            Flag {
                important: (270_000, 300_000),
                context: (240_000, 270_000)
            }
        );
        assert_eq!(
            flag_span(20_000),
            Flag {
                important: (0, 20_000),
                context: (0, 0)
            }
        );
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        h.advance(300);
        assert_eq!(m.flag().unwrap(), 300_000);
        assert!(h
            .events()
            .contains(&MeetingEvent::Flagged { at_ms: 300_000 }));
        assert_eq!(m.get(id).unwrap().flags, vec![300_000]);
        m.stop().unwrap();
        assert!(m.flag().is_err(), "no flag without a live meeting");
    }

    #[test]
    fn notes_autosave() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. budget\n2. hiring").unwrap();
        let file = h.dir.path().join("docs/meetings/2026-11-29-2005/notes.md");
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "1. budget\n2. hiring"
        );
        assert_eq!(m.get(id).unwrap().notes, "1. budget\n2. hiring");
        assert!(
            m.set_notes(id, "too early").is_err(),
            "not while the notepad owns them"
        );
        m.stop().unwrap();
        h.advance(11);
        m.set_notes(id, "edited after the call").unwrap();
        assert_eq!(m.get(id).unwrap().notes, "edited after the call");
    }

    #[test]
    fn notes_saved_just_after_a_stop_reach_their_own_meeting() {
        let h = Harness::new();
        let m = h.open();
        let first = m.start(None).unwrap();
        m.save_notes(first, "draft").unwrap();
        // Stopped from the keybind or the Meetings tab while the notepad's debounce was pending.
        m.stop().unwrap();
        h.advance(2);
        let second = m.start(None).unwrap();
        m.save_notes(first, "draft plus the last words").unwrap();
        assert_eq!(m.get(first).unwrap().notes, "draft plus the last words");
        assert_eq!(
            m.get(second).unwrap().notes,
            "",
            "nothing leaked into the next meeting"
        );
    }

    #[test]
    fn the_grace_window_after_a_stop_is_bounded() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.advance(10);
        m.save_notes(id, "at 10 s").unwrap();
        h.advance(1);
        assert!(m
            .save_notes(id, "at 11 s")
            .unwrap_err()
            .to_string()
            .contains("has ended"));
        assert_eq!(m.get(id).unwrap().notes, "at 10 s");
    }

    /// t7-vf-30: with work mode off the stopped meeting is `waiting`; the notepad's last words,
    /// saved inside the grace, still land.
    #[test]
    fn grace_saves_land_while_the_summary_waits_for_work_mode() {
        let h = Harness::new();
        let m = h.open();
        counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.work_mode_changed(false).unwrap();
        m.stop().unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        h.advance(5);
        m.save_notes(id, "last words").unwrap();
        assert_eq!(m.get(id).unwrap().notes, "last words");
        h.advance(6);
        assert!(m.save_notes(id, "too late").is_err());
    }

    /// t7-vf-30: work mode back on inside the grace: the summary waits out the rest of it.
    #[test]
    fn a_summary_resumed_inside_the_grace_waits_it_out() {
        let h = Harness::new();
        let m = h.open();
        counting_summarizer(&m);
        m.start(None).unwrap();
        m.work_mode_changed(false).unwrap();
        m.stop().unwrap();
        h.advance(3);
        m.work_mode_changed(true).unwrap();
        let waits = h.run_deferred();
        assert_eq!(
            waits,
            vec![
                (NOTES_GRACE + SUMMARY_MARGIN - chrono::TimeDelta::seconds(3))
                    .to_std()
                    .unwrap()
            ]
        );
    }

    #[test]
    fn notes_for_a_finished_meeting_are_refused() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "", &[], Ok(String::new())).unwrap();
        assert!(m
            .save_notes(id, "late")
            .unwrap_err()
            .to_string()
            .contains("has ended"));
        assert!(m.save_notes(999, "nope").is_err());
    }

    #[test]
    fn audio_deleted_after_finish() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        assert_eq!(job.id, id);
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        assert!(h.audio(id).join("mic.wav").exists());
        let segs = [Segment {
            label: "S1".into(),
            start_ms: 0,
            end_ms: 900,
            text: "Hi".into(),
        }];
        m.finish(
            job,
            "# Transcript\n[0:00] **Ada**: Hi",
            &segs,
            Ok("## Summary".into()),
        )
        .unwrap();
        assert!(!h.audio(id).exists(), "audio deleted");
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert_eq!(d.summary, "## Summary");
        assert_eq!(d.segments, segs);
        assert!(h.events().contains(&MeetingEvent::SummaryReady { id }));
    }

    #[test]
    fn keep_audio_keeps_it() {
        let h = Harness::new();
        let m = h.open();
        m.set_keep_audio(true).unwrap();
        assert!(m.keep_audio().unwrap());
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "", &[], Ok(String::new())).unwrap();
        assert!(h.audio(id).join("call.wav").exists());
    }

    const DAY: i64 = 24 * 3600;

    /// The transcript the d170 tests store.
    const TRANSCRIPT_MD: &str = "# Transcript\n[0:00] **Ada**: Hi";

    /// Records a meeting whose summary then fails: its transcript is stored. Returns the meeting.
    fn failed_meeting(h: &Harness, m: &Meetings) -> i64 {
        let id = m.start(None).unwrap();
        let job = stop_for_summary(h, m);
        m.finish(job, TRANSCRIPT_MD, &[], Err("model crashed".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        id
    }

    /// Whether meeting `id`'s stored transcript is still there.
    fn transcript_kept(m: &Meetings, id: i64) -> bool {
        m.get(id).unwrap().transcript.contains("**Ada**: Hi")
    }

    /// The service opened again on the same database: a sweep deletes nothing on a database made
    /// at this start (d176).
    fn reopen(h: &Harness, m: Meetings) -> Meetings {
        drop(m);
        h.open()
    }

    /// Writes an audio file in folder `dir`, last changed `secs` before the test clock's now.
    fn aged_file(h: &Harness, dir: &std::path::Path, secs: i64) {
        std::fs::create_dir_all(dir).unwrap();
        let file = std::fs::File::create(dir.join("call.wav")).unwrap();
        let at = h.clock.now() - chrono::TimeDelta::seconds(secs);
        file.set_modified(at.into()).unwrap();
    }

    /// d170 (vc-t7-9-L1): a summary that fails keeps the audio for a retry, with "keep audio" off;
    /// the transcript is stored either way.
    #[test]
    fn a_failed_summary_keeps_the_audio_for_a_retry() {
        let h = Harness::new();
        let m = h.open();
        assert!(!m.keep_audio().unwrap());
        let id = failed_meeting(&h, &m);
        assert!(
            h.audio(id).join("mic.wav").exists(),
            "the audio is kept for the retry"
        );
        assert!(transcript_kept(&m, id));
    }

    /// d170: the retry that saves the summary deletes the audio; the transcript stays.
    #[test]
    fn a_retry_that_saves_its_summary_deletes_the_audio() {
        let h = Harness::new();
        let m = h.open();
        let id = failed_meeting(&h, &m);
        assert!(h.audio(id).exists(), "kept for the retry");
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        m.finish(last(&asked), TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert!(!h.audio(id).exists(), "deleted once the summary is saved");
        assert!(transcript_kept(&m, id));
    }

    /// d170, d172: the meeting delete (d171) deletes the audio with `remove_audio`, and says so when
    /// it can't: not while the meeting records or a retry for it runs. The transcript stays.
    #[test]
    fn remove_audio_deletes_the_audio_and_says_when_it_cant() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(m.remove_audio(id).is_err(), "not while it records");
        assert!(h.audio(id).join("mic.wav").exists());
        let job = stop_for_summary(&h, &m);
        m.finish(job, TRANSCRIPT_MD, &[], Err("model crashed".into()))
            .unwrap();
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        assert!(m.remove_audio(id).is_err(), "nor while a retry runs");
        assert!(h.audio(id).exists());
        m.summary_done(last(&asked), Err("model crashed".into()))
            .unwrap();
        m.remove_audio(id).unwrap();
        assert!(!h.audio(id).exists(), "the audio is deleted");
        assert!(transcript_kept(&m, id), "the transcript stays");
        m.remove_audio(id).unwrap();
    }

    /// d170, d172: a failed meeting's audio goes 30 days after the meeting's end, not before, and a
    /// retry in between doesn't move that. The transcript stays, and the meeting stays retryable.
    #[test]
    fn the_sweep_deletes_a_failed_meetings_audio_30_days_after_its_end() {
        let h = Harness::new();
        let m = h.open();
        let id = failed_meeting(&h, &m);
        let m = reopen(&h, m);
        h.advance(29 * DAY);
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        m.summary_done(last(&asked), Err("model crashed".into()))
            .unwrap();
        h.advance(DAY - 60);
        assert!(m.sweep_audio().unwrap().is_empty());
        assert!(
            h.audio(id).exists(),
            "kept a minute before its 30 days are up"
        );
        h.advance(60);
        assert_eq!(m.sweep_audio().unwrap(), vec![id]);
        assert!(!h.audio(id).exists());
        assert!(transcript_kept(&m, id));
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
    }

    /// vb-hunt-cr-L2, vc-hunt-M13, d176: the sweep deletes audio left behind: a ready meeting's that
    /// its saved summary marked (Whisper closed before the delete, or the delete failed), and a
    /// forgotten meeting's (a failed start's) 30 days after its last change. The live meeting's
    /// audio is untouched.
    #[test]
    fn the_sweep_deletes_audio_left_behind() {
        let h = Harness::new();
        let m = h.open();
        let ready = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        // Left behind: the marked folder, as if the delete never happened.
        let left = files::audio_pending(&h.dir.path().join("data"), ready);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("mic.wav"), b"left").unwrap();
        let orphan = h.audio(999);
        aged_file(&h, &orphan, 31 * DAY);
        let m = reopen(&h, m);
        let live = m.start(None).unwrap();
        let mut gone = m.sweep_audio().unwrap();
        gone.sort();
        assert_eq!(gone, vec![ready, 999]);
        assert!(!left.exists() && !orphan.exists());
        assert!(
            h.audio(live).join("mic.wav").exists(),
            "the live meeting's audio is untouched"
        );
        assert!(transcript_kept(&m, ready));
    }

    /// d170: with "keep audio" on everything is kept: a failed meeting's audio past its 30 days, and
    /// a ready meeting's.
    #[test]
    fn keep_audio_on_keeps_every_meetings_audio() {
        let h = Harness::new();
        let m = h.open();
        m.set_keep_audio(true).unwrap();
        let failed = failed_meeting(&h, &m);
        let ready = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        let m = reopen(&h, m);
        h.advance(31 * DAY);
        assert!(m.sweep_audio().unwrap().is_empty());
        assert!(h.audio(failed).exists() && h.audio(ready).exists());
        assert_eq!(
            m.get(failed).unwrap().audio_kept_until,
            None,
            "kept for good"
        );
    }

    /// vc-t7-9-L1: a summary that fails keeps the audio; only a saved summary deletes it.
    #[test]
    fn a_failed_summary_keeps_the_audio() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "t", &[], Err("the text model isn't loaded".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert!(
            h.audio(id).join("call.wav").exists(),
            "kept after a failed summary"
        );
    }

    /// vc-t7-9-L1: a retry whose summary is saved deletes the audio then.
    #[test]
    fn a_retry_that_succeeds_deletes_the_audio() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "t", &[], Err("model crashed".into()))
            .unwrap();
        assert!(h.audio(id).exists(), "kept after the failure");
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        m.summary_done(last(&asked), Err("model crashed again".into()))
            .unwrap();
        assert!(h.audio(id).exists(), "kept after a failed retry");
        m.retry_summary(id).unwrap();
        h.run_deferred();
        m.summary_done(last(&asked), Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert!(!h.audio(id).exists(), "deleted once the summary is saved");
    }

    /// vc-t7-9-L1: with "keep audio" on, neither a failure nor a saved retry deletes it.
    #[test]
    fn keep_audio_keeps_it_through_a_failure_and_a_retry() {
        let h = Harness::new();
        let m = h.open();
        m.set_keep_audio(true).unwrap();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "t", &[], Err("model crashed".into()))
            .unwrap();
        assert!(h.audio(id).join("call.wav").exists());
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        m.summary_done(last(&asked), Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert!(h.audio(id).join("call.wav").exists());
    }

    /// d170: the meeting's page says until when a failed meeting's audio is kept for a retry: 30 days
    /// from its end. Nothing once it is gone, or for a ready meeting.
    #[test]
    fn the_meeting_says_until_when_its_audio_is_kept() {
        let h = Harness::new();
        let m = h.open();
        let id = failed_meeting(&h, &m);
        assert_eq!(
            m.get(id).unwrap().audio_kept_until.as_deref(),
            Some("2026-12-29T11:05:00+00:00")
        );
        let m = reopen(&h, m);
        h.advance(30 * DAY);
        m.sweep_audio().unwrap();
        assert_eq!(m.get(id).unwrap().audio_kept_until, None, "gone");
        let ready = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(ready).unwrap().audio_kept_until, None);
    }

    /// d172: the audio is never deleted while a retry for its meeting waits for work mode or runs,
    /// even past its 30 days; once those retries fail, the next sweep deletes it.
    #[test]
    fn the_sweep_skips_a_meeting_whose_retry_waits_or_runs() {
        let h = Harness::new();
        let m = h.open();
        let a = failed_meeting(&h, &m);
        let b = failed_meeting(&h, &m);
        let m = reopen(&h, m);
        h.advance(31 * DAY);
        let asked = counting_summarizer(&m);
        m.work_mode_changed(false).unwrap();
        m.retry_summary(a).unwrap();
        m.retry_summary(b).unwrap();
        assert_eq!(m.get(a).unwrap().meeting.status, MeetingStatus::Waiting);
        assert!(
            m.sweep_audio().unwrap().is_empty(),
            "queued retries keep their audio"
        );
        m.work_mode_changed(true).unwrap();
        h.run_deferred();
        // vc-hunt-M29: one run at a time, so b's retry waits for a's.
        assert_eq!(ids(&asked), vec![a], "a's retry runs, b's waits its turn");
        assert!(
            m.sweep_audio().unwrap().is_empty(),
            "a running retry and a waiting one keep their audio"
        );
        assert!(h.audio(a).exists() && h.audio(b).exists());
        m.summary_done(last(&asked), Err("model crashed".into()))
            .unwrap();
        h.run_deferred();
        assert_eq!(ids(&asked), vec![a, b], "a's end starts b's retry");
        assert_eq!(
            m.sweep_audio().unwrap(),
            vec![a],
            "a's failed retry lets its audio go; b's running retry keeps its"
        );
        assert!(h.audio(b).exists());
        m.summary_done(last(&asked), Err("model crashed".into()))
            .unwrap();
        assert_eq!(m.sweep_audio().unwrap(), vec![b]);
    }

    /// d170, d176 (a): audio kept while "keep audio" was on stays when it is turned off: only a
    /// saved summary's own mark lets a ready meeting's audio be swept.
    #[test]
    fn turning_keep_audio_off_never_sweeps_audio_kept_while_it_was_on() {
        let h = Harness::new();
        let m = h.open();
        m.set_keep_audio(true).unwrap();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        let m = reopen(&h, m);
        m.set_keep_audio(false).unwrap();
        h.advance(31 * DAY);
        assert!(m.sweep_audio().unwrap().is_empty());
        assert!(h.audio(id).join("mic.wav").exists(), "the kept audio stays");
    }

    /// vb-hunt-cr-L2: a saved summary marks its audio (renames it to its pending-delete name) before
    /// the meeting reads as ready, then deletes it. Whisper killed between the two leaves the marked
    /// folder, and the sweep deletes it.
    #[test]
    fn a_saved_summary_marks_its_audio_before_the_meeting_is_ready() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        let data = h.dir.path().join("data");
        let (audio, marked) = (h.audio(id), files::audio_pending(&data, id));
        let seen = Arc::new(Mutex::new(None));
        let s = seen.clone();
        *h.on_emit.lock().unwrap() = Some(Arc::new(move |e: &MeetingEvent| {
            if *e == (MeetingEvent::SummaryReady { id }) {
                *s.lock().unwrap() = Some((audio.exists(), marked.exists()));
            }
        }));
        m.finish(job, TRANSCRIPT_MD, &[], Ok("## Summary".into()))
            .unwrap();
        *h.on_emit.lock().unwrap() = None;
        assert_eq!(
            *seen.lock().unwrap(),
            Some((false, true)),
            "marked before it reads as ready"
        );
        let marked = files::audio_pending(&data, id);
        assert!(!marked.exists() && !h.audio(id).exists(), "then deleted");
        // Whisper killed between the mark and the delete: the marked folder is left.
        std::fs::create_dir_all(&marked).unwrap();
        std::fs::write(marked.join("mic.wav"), b"left").unwrap();
        let m = reopen(&h, m);
        assert_eq!(m.sweep_audio().unwrap(), vec![id]);
        assert!(!marked.exists());
        assert!(transcript_kept(&m, id));
    }

    /// d176: a folder with no meeting may be all that is left after a damaged or restored database:
    /// it goes only 30 days after its last change.
    #[test]
    fn a_folder_with_no_meeting_goes_30_days_after_its_last_change() {
        let h = Harness::new();
        let m = reopen(&h, h.open());
        let (young, old) = (h.audio(998), h.audio(999));
        aged_file(&h, &young, 29 * DAY);
        aged_file(&h, &old, 30 * DAY + 60);
        assert_eq!(m.sweep_audio().unwrap(), vec![999]);
        assert!(young.exists() && !old.exists());
    }

    /// d176: a database made at this start knows none of the folders: the sweep deletes nothing,
    /// even an old folder with no meeting. The next start's sweep does.
    #[test]
    fn a_database_made_at_this_start_sweeps_nothing() {
        let h = Harness::new();
        let m = h.open();
        assert!(m.db().created_now());
        let orphan = h.audio(999);
        aged_file(&h, &orphan, 40 * DAY);
        assert!(m.sweep_audio().unwrap().is_empty());
        assert!(orphan.exists(), "nothing is deleted");
        let m = reopen(&h, m);
        assert!(!m.db().created_now());
        assert_eq!(m.sweep_audio().unwrap(), vec![999]);
    }

    /// d176: a database that can't be read deletes nothing: the sweep stops with the error.
    #[test]
    fn a_database_that_cant_be_read_sweeps_nothing() {
        let h = Harness::new();
        let m = h.open();
        let id = failed_meeting(&h, &m);
        let m = reopen(&h, m);
        h.advance(31 * DAY);
        // Damaged under it: the meetings table is gone.
        let path = h.dir.path().join("data").join("whisper.db");
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch("ALTER TABLE meetings RENAME TO meetings_damaged")
            .unwrap();
        assert!(m.sweep_audio().is_err());
        assert!(h.audio(id).exists(), "nothing is deleted");
    }

    #[test]
    fn summary_failure_and_retry() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.finish(job, "t", &[], Err("the text model isn't loaded".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert!(h.events().contains(&MeetingEvent::SummaryFailed {
            id,
            message: "the text model isn't loaded".into()
        }));
        // After a restart, before the summarizer is set again.
        drop(m);
        let m = h.open();
        assert!(m
            .retry_summary(id)
            .unwrap_err()
            .to_string()
            .contains("aren't set up"));
        let asked = counting_summarizer(&m);
        m.retry_summary(id).unwrap();
        assert!(
            asked.lock().unwrap().is_empty(),
            "not on the command thread (M3)"
        );
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id]);
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        m.summary_done(last(&asked), Ok("done".into())).unwrap();
        assert!(
            m.retry_summary(id).is_err(),
            "a ready meeting has nothing to retry"
        );
    }

    #[test]
    fn work_mode_is_held_through_the_summary_until_it_is_saved_or_fails() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let held = || h.hold.0.load(Ordering::SeqCst);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        assert_eq!(held(), 1, "still held while the summary is written");
        h.run_deferred();
        m.finish(last(&jobs), "", &[], Err("model crashed".into()))
            .unwrap();
        assert_eq!(held(), 0, "released when it fails");
        m.retry_summary(id).unwrap();
        assert_eq!(held(), 1, "a retry holds again");
        m.retry_summary(id).unwrap_err();
        assert_eq!(held(), 1, "and only once");
        h.run_deferred();
        m.summary_done(last(&jobs), Ok("## Summary".into()))
            .unwrap();
        assert_eq!(held(), 0, "released when it is saved");
        m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        m.finish(last(&jobs), "", &[], Ok("ok".into())).unwrap();
        assert_eq!(held(), 0);
    }

    #[test]
    fn stop_asks_the_summarizer() {
        let h = Harness::new();
        let m = h.open();
        let asked = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        assert!(
            asked.lock().unwrap().is_empty(),
            "on its own thread, not inside the stop"
        );
        // t7-grace-overlap: the run starts at once; the pipeline waits out the notes grace itself,
        // right before it reads the notes.
        assert_eq!(h.run_deferred(), vec![std::time::Duration::ZERO]);
        assert_eq!(ids(&asked), vec![id]);
    }

    /// t7-vf-08: a notepad save that lands inside the grace window is in the notes the summary reads.
    #[test]
    fn the_summary_reads_notes_saved_after_the_stop() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let read = Arc::new(Mutex::new(None));
        let (r, m2) = (read.clone(), m.clone());
        m.set_summarizer(move |job| *r.lock().unwrap() = Some(m2.get(job.id).unwrap().notes));
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. budget").unwrap();
        m.stop().unwrap();
        h.advance(1);
        m.save_notes(id, "1. budget\n2. the last words").unwrap();
        h.run_deferred();
        assert_eq!(
            read.lock().unwrap().as_deref(),
            Some("1. budget\n2. the last words")
        );
    }

    /// The next start finds the meeting Whisper died in, keeps its notes and audio so far, and queues
    /// it to finish (t7 Task 8).
    #[test]
    fn crash_detected_and_kept() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.save_notes(id, "before the crash").unwrap();
        // The app dies: nothing is stopped or dropped.
        std::mem::forget(m);
        let m = h.open();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Waiting, "queued to finish");
        assert_eq!(d.notes, "before the crash");
        assert!(
            session::tests::flushed_samples(&h.audio(id).join("mic.wav")) > 0,
            "the audio so far is kept"
        );
        assert_eq!(m.live_id(), None);
    }

    /// t7 Task 8 `crash_meeting_finishes`: the meeting Whisper died in is finished on the next start,
    /// once work mode is on: its transcript and summary are written and its audio is deleted.
    #[test]
    fn crash_meeting_finishes() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let id = crash_mid_meeting(&h);
        let m = open_with_pipeline(&h, &fakes);
        h.run_deferred();

        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert_eq!(d.summary, "## Summary\n\n- The build is green.");
        assert!(
            d.transcript.contains("Hi, the Tauri build is green."),
            "{}",
            d.transcript
        );
        assert_eq!(fakes.asked.lock().unwrap()[0].0, "1. Release", "its notes");
        assert!(!h.audio(id).exists(), "its audio is deleted");
    }

    /// Starts a meeting with notes, then Whisper dies in it: the tracks end where they were last
    /// written, and nothing else is told (the recorder is ended here so the test can delete its
    /// files). Returns the meeting.
    fn crash_mid_meeting(h: &Harness) -> i64 {
        let m = h.open();
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. Release").unwrap();
        let live = lock(&m.live).take().unwrap();
        let _ = live.session.stop();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Recording);
        id
    }

    /// The CoS (t7-followups): a crashed meeting's audio goes only once its transcript and summary
    /// are stored, as at a normal finish. Here the transcript can't be made: nothing is stored, so
    /// the audio stays for the retry, which then finishes it and deletes the audio.
    #[test]
    fn a_crash_meeting_keeps_its_audio_until_its_notes_are_stored() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.asr_fails.store(true, Ordering::SeqCst);
        let id = crash_mid_meeting(&h);
        let m = open_with_pipeline(&h, &fakes);
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Failed, "{:?}", h.events());
        assert!(d.transcript.is_empty() && d.summary.is_empty());
        assert!(
            session::tests::flushed_samples(&h.audio(id).join("mic.wav")) > 0,
            "the audio stays"
        );

        fakes.asr_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert!(!d.transcript.is_empty() && !d.summary.is_empty());
        assert!(!h.audio(id).exists(), "deleted once both are stored");
    }

    /// The CoS (t7-followups): Whisper dies again while finishing a crashed meeting. The start after
    /// doesn't try again; the meeting is unfinished with its audio kept, and a retry by hand
    /// finishes it.
    #[test]
    fn a_second_crash_keeps_the_audio_for_a_retry_by_hand() {
        let h = Harness::new();
        let id = crash_mid_meeting(&h);
        let m = h.open();
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "its finish started");
        // ... and Whisper dies in it.
        std::mem::forget(m);

        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Unfinished);
        assert!(fakes.heard.lock().unwrap().is_empty(), "not tried again");
        assert!(
            session::tests::flushed_samples(&h.audio(id).join("mic.wav")) > 0,
            "its audio is kept"
        );

        m.retry_summary(id).unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert!(!h.audio(id).exists());
    }

    /// Verification B H1: stopped, then Whisper closed inside the grace or the summary (that job lived
    /// in memory): the next start finishes it. If Whisper dies in that too (the summary may be what
    /// took it down), the start after doesn't try again: the meeting is unfinished, and its summary
    /// can be retried by hand.
    #[test]
    fn a_meeting_closed_before_its_summary_is_finished_on_the_next_start_once() {
        let h = Harness::new();
        let m = h.open();
        m.set_summarizer(|_| {});
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        std::mem::forget(m);

        let m = h.open();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "finished on the next start");
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        std::mem::forget(m);

        let m = h.open();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Unfinished);
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert!(ids(&asked).is_empty(), "not tried again on its own");
        m.retry_summary(id).unwrap();
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id]);
    }

    /// Makes a track's header say `secs` of audio were recorded, as its once-a-second flush would
    /// have before a crash (the samples themselves aren't needed to know its length).
    fn claim_wav_length(path: &std::path::Path, secs: u32) {
        let mut bytes = std::fs::read(path).unwrap();
        let at = bytes.windows(4).position(|w| w == b"data").unwrap() + 4;
        let len = secs * session::SAMPLE_RATE * 2;
        bytes[at..at + 4].copy_from_slice(&len.to_le_bytes());
        std::fs::write(path, bytes).unwrap();
    }

    /// vb-hunt-cr-M1: a meeting a crash cut off is given an end on the next start, from the audio it
    /// kept, so its summary's limit follows its length (twice its hour), not the 15-minute floor.
    #[test]
    fn a_crash_recovered_meeting_ends_at_its_audios_length() {
        let h = Harness::new();
        let id = crash_mid_meeting(&h);
        // The mic track's header, flushed every second, says an hour was recorded.
        claim_wav_length(&h.audio(id).join("mic.wav"), 3600);
        h.advance(2 * 3600);
        let m = h.open();
        assert_eq!(
            m.get(id).unwrap().meeting.ended_at.as_deref(),
            Some("2026-11-29T12:05:00+00:00"),
            "its start plus the audio it kept"
        );
        m.set_summarizer(|_| {});
        h.run_deferred();
        h.advance(16 * 60);
        assert!(
            m.expire_stuck_summaries(SUMMARY_TIMEOUT)
                .unwrap()
                .is_empty(),
            "not failed at the floor"
        );
        h.advance(105 * 60);
        assert_eq!(m.expire_stuck_summaries(SUMMARY_TIMEOUT).unwrap(), vec![id]);
    }

    /// vc-hunt-L17: a meeting finished once after a crash, then retried by hand, is finished again on
    /// the next start if Whisper dies in that retry: the retry starts the once-per-crash count again.
    #[test]
    fn a_retry_by_hand_gets_the_crash_finish_again() {
        let h = Harness::new();
        let id = crash_mid_meeting(&h);
        let m = h.open();
        let asked = counting_summarizer(&m);
        h.run_deferred();
        m.summary_done(last(&asked), Err("model crashed".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        // Retried by hand later; Whisper dies in that run, for some other reason.
        m.retry_summary(id).unwrap();
        h.run_deferred();
        std::mem::forget(m);
        let m = h.open();
        assert_eq!(
            m.get(id).unwrap().meeting.status,
            MeetingStatus::Waiting,
            "queued to finish, not unfinished"
        );
    }

    /// vb-hunt-cr-L3: Whisper killed between a meeting's row and its recorder leaves a `recording`
    /// row with no audio. The next start forgets it (row, folder and empty tracks) rather than
    /// writing an empty summary; one with notes is kept and finished.
    #[test]
    fn a_meeting_cut_off_before_it_recorded_is_forgotten() {
        let h = Harness::new();
        let m = h.open();
        let folder = h.dir.path().join("docs/meetings/2026-11-29-2005");
        std::fs::create_dir_all(&folder).unwrap();
        let empty = m.db().create(h.clock.now(), "2026-11-29-2005").unwrap();
        // Its tracks were created, but nothing reached them.
        std::fs::create_dir_all(h.audio(empty)).unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: session::SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        for track in ["mic.wav", "call.wav"] {
            hound::WavWriter::create(h.audio(empty).join(track), spec)
                .unwrap()
                .finalize()
                .unwrap();
        }
        let noted = m.db().create(h.clock.now(), "noted").unwrap();
        m.save_notes(noted, "kept").unwrap();
        std::mem::forget(m);

        let m = h.open();
        assert!(m.get(empty).is_err(), "forgotten");
        assert!(!folder.exists() && !h.audio(empty).exists());
        let d = m.get(noted).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Waiting);
        assert_eq!(d.notes, "kept");
    }

    /// vc-hunt-L3: a summary that expired while its run still works can't be retried until that run
    /// returns, so one meeting never has two pipelines running at once.
    #[test]
    fn a_retry_waits_for_an_expired_run_to_return() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let retried = Arc::new(Mutex::new(Vec::new()));
        let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (m2, clock, r) = (m.clone(), h.clock.clone(), retried.clone());
        let awake = h.awake.clone();
        m.set_summarizer(move |job| {
            if !first.swap(false, Ordering::SeqCst) {
                return;
            }
            // The run is stuck: it expires while it still works (awake), and the user retries.
            clock.set(clock.now() + chrono::Duration::minutes(16));
            *awake.lock().unwrap() += std::time::Duration::from_secs(16 * 60);
            assert_eq!(
                m2.expire_stuck_summaries(SUMMARY_TIMEOUT).unwrap(),
                vec![job.id]
            );
            let retry = m2.retry_summary(job.id).map_err(|e| e.to_string());
            r.lock().unwrap().push(retry);
        });
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let r = retried.lock().unwrap().clone();
        assert_eq!(r.len(), 1);
        assert!(
            r[0].as_ref().unwrap_err().contains("still running"),
            "{r:?}"
        );
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        // Once that run has returned, the retry goes ahead.
        m.retry_summary(id).unwrap();
    }

    /// vc-hunt-L18: the Meetings tab can't change the notes while the summary that reads them runs;
    /// once it is saved, it can.
    #[test]
    fn notes_edits_are_refused_while_the_summary_runs() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        h.advance(11);
        let refused = m.set_notes(id, "an edit").unwrap_err().to_string();
        assert!(refused.contains("summary"), "{refused}");
        m.summary_done(last(&jobs), Ok("## Summary".into()))
            .unwrap();
        m.set_notes(id, "an edit").unwrap();
        assert_eq!(m.get(id).unwrap().notes, "an edit");
    }

    /// t7-vf-10: inside the grace the Meetings tab can't overwrite the notepad's last save.
    #[test]
    fn notes_edits_wait_for_the_notepads_grace() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.advance(5);
        m.save_notes(id, "the notepad's last words").unwrap();
        assert!(m
            .set_notes(id, "an edit")
            .unwrap_err()
            .to_string()
            .contains("Try again"));
        h.advance(6);
        m.set_notes(id, "an edit").unwrap();
        assert_eq!(m.get(id).unwrap().notes, "an edit");
    }

    /// L1: a notepad save that lands while a stop is between taking the session and ending the row.
    #[test]
    fn a_save_during_a_stop_in_progress_is_accepted() {
        let h = Harness::new();
        let m = h.open();
        // A `recording` row with no live session is exactly that window.
        let id = m.db().create(h.clock.now(), "x").unwrap();
        m.save_notes(id, "mid-stop").unwrap();
        assert_eq!(m.get(id).unwrap().notes, "mid-stop");
    }

    /// L3: a start whose capture fails leaves no meeting, folder or audio behind.
    #[test]
    fn a_failed_start_leaves_nothing_behind() {
        let h = Harness::new();
        h.fail_capture.store(true, Ordering::SeqCst);
        let m = h.open();
        assert!(m
            .start(None)
            .unwrap_err()
            .to_string()
            .contains("Couldn't start recording"));
        assert!(m.list().unwrap().is_empty());
        assert!(!h.dir.path().join("docs/meetings/2026-11-29-2005").exists());
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// M2: a transcript that can't be written fails the meeting and lets work mode go.
    #[test]
    fn a_failed_finish_never_leaves_processing_or_the_hold() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        // Make the meeting's folder unwritable for the transcript: a directory where the file goes.
        std::fs::create_dir_all(
            h.dir
                .path()
                .join("docs/meetings/2026-11-29-2005/transcript.md.tmp"),
        )
        .unwrap();
        assert!(m.finish(last(&jobs), "t", &[], Ok("s".into())).is_err());
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
        // vc-t7-9-L1: nothing was saved, so the audio stays for the retry.
        assert!(h.audio(id).exists());
    }

    /// vc-hunt-M28: the PC sleeping while a summary is written isn't the summary taking too long.
    /// A meeting ends, the lid closes for five hours, and the PC wakes: the run has been going for
    /// two minutes of awake time, so it is neither failed nor its result thrown away (and a Retry
    /// can't overlap it). Awake for longer than its limit, it still expires.
    #[test]
    fn vc_hunt_m28_a_summary_isnt_expired_by_the_pc_sleeping() {
        let h = Harness::new();
        let m = h.open();
        m.set_summarizer(|_| {});
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.advance(60);
        h.sleep_pc(5 * 3600);
        h.advance(60);
        assert!(
            m.expire_stuck_summaries(SUMMARY_TIMEOUT)
                .unwrap()
                .is_empty(),
            "two minutes awake isn't stuck"
        );
        m.list().unwrap();
        assert_eq!(
            m.get(id).unwrap().meeting.status,
            MeetingStatus::Processing,
            "the Meetings tab opening after the wake doesn't fail it either"
        );
        h.advance(15 * 60);
        assert_eq!(
            m.expire_stuck_summaries(SUMMARY_TIMEOUT).unwrap(),
            vec![id],
            "awake past its limit, it is stuck"
        );
    }

    /// M2: a summarizer that never reports is expired, failed and retryable.
    #[test]
    fn a_stuck_summary_expires() {
        let h = Harness::new();
        let m = h.open();
        m.set_summarizer(|_| {});
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.advance(60);
        assert!(m
            .expire_stuck_summaries(chrono::TimeDelta::minutes(15))
            .unwrap()
            .is_empty());
        h.advance(15 * 60);
        assert_eq!(
            m.expire_stuck_summaries(chrono::TimeDelta::minutes(15))
                .unwrap(),
            vec![id]
        );
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// L4: the pairing token is created once, even by racing first calls.
    #[test]
    fn the_first_pairing_token_is_written_once() {
        let h = Harness::new();
        let m = h.open();
        let a = m.db().pref_or_insert("token", "first").unwrap();
        let b = m.db().pref_or_insert("token", "second").unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("first", "first"));
        assert_eq!(m.pairing().unwrap().token, "first");
    }

    /// Ruling 1: with work mode off, a stopped meeting's summary waits, and runs when it is back on.
    #[test]
    fn with_work_mode_off_the_summary_waits_until_it_is_on() {
        let h = Harness::new();
        let m = h.open();
        let asked = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.work_mode_changed(false).unwrap();
        m.flag().unwrap();
        m.stop().unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        assert!(h.events().contains(&MeetingEvent::SummaryWaiting { id }));
        assert!(h.run_deferred().is_empty(), "nothing scheduled while off");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
        m.work_mode_changed(true).unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        assert_eq!(
            h.hold.0.load(Ordering::SeqCst),
            1,
            "held while it is written"
        );
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id]);
        m.summary_done(last(&asked), Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// Ruling 1: work mode off while a summary is being written queues it; its late failure is ignored.
    #[test]
    fn work_mode_off_mid_summary_queues_it() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 1);
        m.work_mode_changed(false).unwrap();
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
        m.summary_done(last(&jobs), Err("model unloaded".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        // Waiting survives a restart (it isn't a crash-cut meeting).
        drop(m);
        let m = h.open();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
    }

    /// vb-hunt-cr-M2: Quit mid-meeting stops it as a Stop would: its audio is finished, its end
    /// kept and its summary queued for the next On. The next start doesn't read it as a crash, so
    /// Whisper dying later in that summary is still its first crash and is finished again.
    #[test]
    fn a_quit_mid_meeting_stops_it_cleanly_and_queues_its_summary() {
        let h = Harness::new();
        let m = h.open();
        let asked = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.save_notes(id, "the last words").unwrap();
        h.advance(90);
        assert_eq!(m.shutdown().unwrap(), Some(id));
        assert_eq!(m.live_id(), None);
        let d = m.get(id).unwrap();
        assert!(d.meeting.ended_at.is_some(), "its end is kept");
        assert_eq!(d.meeting.status, MeetingStatus::Waiting);
        assert_eq!(
            h.events(),
            vec![
                MeetingEvent::Started { id },
                MeetingEvent::Stopped { id },
                MeetingEvent::SummaryWaiting { id },
            ]
        );
        for track in ["mic.wav", "call.wav"] {
            let wav = hound::WavReader::open(h.audio(id).join(track)).unwrap();
            assert_eq!(wav.len(), 3200, "{track} is finished");
        }
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
        assert!(
            h.run_deferred().is_empty(),
            "no summary starts as the app goes"
        );
        assert!(ids(&asked).is_empty());
        // The process goes: nothing is dropped.
        std::mem::forget(m);

        let m = h.open();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Waiting);
        assert_eq!(d.notes, "the last words");
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "written on the next On");
        // Whisper dies in that summary: the quit wasn't a crash, so this is its first and the next
        // start finishes it again.
        std::mem::forget(m);
        let m = h.open();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
    }

    /// vb-hunt-cr-M2: Quit while a crash-cut meeting's summary is being written puts it back on
    /// the queue, as a work-mode Off does; the next start resumes it rather than counting the quit
    /// as its second crash (which would leave it unfinished for a retry by hand).
    #[test]
    fn a_quit_mid_summary_queues_it_and_is_not_a_second_crash() {
        let h = Harness::new();
        let id = crash_mid_meeting(&h);
        // The dead process's recording hold went with it.
        h.hold.0.store(0, Ordering::SeqCst);
        let m = h.open();
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "its finish started");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 1);
        assert_eq!(m.shutdown().unwrap(), None, "no meeting was live");
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
        std::mem::forget(m);

        let m = h.open();
        assert_eq!(
            m.get(id).unwrap().meeting.status,
            MeetingStatus::Waiting,
            "not its second crash"
        );
        let asked = counting_summarizer(&m);
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "resumed on its own");
    }

    /// Records each run the summarizer is handed.
    fn counting_summarizer(m: &Meetings) -> Arc<Mutex<Vec<SummaryJob>>> {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        m.set_summarizer(move |job| a.lock().unwrap().push(job));
        asked
    }

    fn ids(jobs: &Mutex<Vec<SummaryJob>>) -> Vec<i64> {
        jobs.lock().unwrap().iter().map(|j| j.id).collect()
    }

    fn last(jobs: &Mutex<Vec<SummaryJob>>) -> SummaryJob {
        *jobs
            .lock()
            .unwrap()
            .last()
            .expect("the summarizer was asked")
    }

    /// Stops the live meeting and runs its summary: the run the summarizer was handed.
    fn stop_for_summary(h: &Harness, m: &Meetings) -> SummaryJob {
        let jobs = counting_summarizer(m);
        m.stop().unwrap();
        h.run_deferred();
        last(&jobs)
    }

    /// VB H1, N3: a queue that survived a restart waits while work mode is off, even with the summarizer
    /// set, and the registration's first On is what drains it.
    #[test]
    fn a_queue_that_survived_a_restart_drains_on_the_first_on() {
        let h = Harness::new();
        let m = h.open();
        counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.work_mode_changed(false).unwrap();
        m.stop().unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        drop(m);
        h.run_deferred();
        let m = h.open_raw();
        // Set before work mode's registration: nothing runs without the model (VB N3).
        let asked = counting_summarizer(&m);
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        assert!(h.run_deferred().is_empty());
        // The registration's first call, (On, Startup) (VB H1).
        m.work_mode_changed(true).unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        m.work_mode_changed(true).unwrap();
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id], "written once");
    }

    /// vc-hunt-M29 (d214, High): a meeting that ends while another's notes are being written, and a
    /// Retry meanwhile, wait their turn (`waiting`, nothing scheduled, no second hold). Each run's
    /// end starts the next, so only one meeting's models are ever loaded.
    #[test]
    fn vc_hunt_m29_a_stop_or_retry_while_notes_are_written_waits_its_turn() {
        use MeetingStatus::{Failed, Processing, Ready, Waiting};
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let held = || h.hold.0.load(Ordering::SeqCst);
        let status = |id: i64| m.get(id).unwrap().meeting.status;
        let a = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let b = m.start(None).unwrap();
        m.stop().unwrap();
        let c = m.start(None).unwrap();
        m.stop().unwrap();
        assert_eq!(
            (status(b), status(c)),
            (Waiting, Waiting),
            "they wait their turn"
        );
        assert!(
            h.run_deferred().is_empty(),
            "nothing starts while a's notes are written"
        );
        assert_eq!(held(), 1, "one hold: the one run");
        m.finish(last(&jobs), "", &[], Ok("ok".into())).unwrap();
        assert_eq!(
            (status(a), status(b), status(c)),
            (Ready, Processing, Waiting),
            "a's end starts b, and only b"
        );
        h.run_deferred();
        m.summary_done(last(&jobs), Err("model crashed".into()))
            .unwrap();
        assert_eq!(
            (status(b), status(c)),
            (Failed, Processing),
            "a failed run's end starts the next too"
        );
        h.run_deferred();
        m.retry_summary(b).unwrap();
        assert_eq!(status(b), Waiting, "a Retry while c is written waits too");
        assert!(h.run_deferred().is_empty());
        assert_eq!(held(), 1);
        m.finish(last(&jobs), "", &[], Ok("ok".into())).unwrap();
        assert_eq!(status(b), Processing);
        h.run_deferred();
        m.finish(last(&jobs), "", &[], Ok("ok".into())).unwrap();
        assert_eq!(ids(&jobs), vec![a, b, c, b]);
        assert_eq!((status(b), status(c)), (Ready, Ready));
        assert_eq!(held(), 0);
    }

    /// VB N1: a run already going when work mode goes off is superseded: after Off then On, its late
    /// result neither fails, overwrites nor releases the new run.
    #[test]
    fn a_superseded_run_never_touches_the_new_one() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let held = || h.hold.0.load(Ordering::SeqCst);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let first = last(&jobs);
        m.work_mode_changed(false).unwrap();
        m.work_mode_changed(true).unwrap();
        // vc-hunt-L38: the new run starts once the superseded one has ended (it reported).
        m.finish(first, "old", &[], Err("cancelled".into()))
            .unwrap();
        h.run_deferred();
        let second = last(&jobs);
        assert_ne!(first, second);
        assert_eq!(ids(&jobs), vec![id, id]);
        assert_eq!(held(), 1);
        m.finish(first, "old", &[], Err("model unloaded".into()))
            .unwrap();
        m.summary_done(first, Ok("old".into())).unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Processing);
        assert_eq!(m.get(id).unwrap().summary, "");
        assert_eq!(held(), 1, "the new run keeps its hold");
        m.finish(second, "t", &[], Ok("new".into())).unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(
            (d.meeting.status, d.summary.as_str()),
            (MeetingStatus::Ready, "new")
        );
        assert_eq!(held(), 0);
    }

    /// vc-hunt-L38: work mode Off then On while a meeting's notes are being made never runs that
    /// meeting twice (two speech models, two summaries with one merge key): the On's run waits for
    /// the run Off superseded to end (it stops at its next step), then goes.
    #[test]
    fn vc_hunt_l38_off_then_on_mid_run_never_runs_a_meeting_twice() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let first = last(&jobs);
        m.work_mode_changed(false).unwrap();
        m.work_mode_changed(true).unwrap();
        assert!(
            h.run_deferred().is_empty(),
            "no second run while the first is still going"
        );
        assert_eq!(ids(&jobs), vec![id]);
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        // The superseded run ends (it stopped at its next step): the waiting run starts.
        m.finish(first, "[0:00] Ada: Hi", &[], Err("stopped".into()))
            .unwrap();
        h.run_deferred();
        assert_eq!(ids(&jobs), vec![id, id]);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 1);
        m.finish(last(&jobs), "t", &[], Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// VB F1: a run that work mode going off superseded still leaves its transcript, so the waiting
    /// meeting shows one; its summary is dropped.
    #[test]
    fn a_run_superseded_by_off_keeps_its_transcript() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        m.work_mode_changed(false).unwrap();
        let segs = [Segment {
            label: "S1".into(),
            start_ms: 0,
            end_ms: 900,
            text: "Hi".into(),
        }];
        m.finish(
            last(&jobs),
            "[0:00] Ada: Hi",
            &segs,
            Err("cancelled".into()),
        )
        .unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Waiting);
        assert_eq!(d.transcript, "[0:00] Ada: Hi");
        assert_eq!(d.segments, segs);
        assert_eq!(d.summary, "");
    }

    /// VB TV-M1: a superseded run whose segments can't be saved leaves no transcript either, so the
    /// next run never takes a transcript without its segments for one that was made.
    #[test]
    fn a_superseded_run_whose_segments_cant_be_saved_keeps_no_transcript() {
        let h = Harness::new();
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        m.work_mode_changed(false).unwrap();
        m.db().exec_for_test(
            "CREATE TRIGGER no_segments BEFORE INSERT ON segments
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        );
        let segs = [Segment {
            label: "S1".into(),
            start_ms: 0,
            end_ms: 900,
            text: "Hi".into(),
        }];
        m.finish(
            last(&jobs),
            "[0:00] Ada: Hi",
            &segs,
            Err("cancelled".into()),
        )
        .unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(d.transcript, "", "no transcript without its segments");
        assert!(d.segments.is_empty());
    }

    /// VB F2: a drain started while another is running never resumes the same meeting twice.
    #[test]
    fn overlapping_drains_resume_each_meeting_once() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let jobs = counting_summarizer(&m);
        m.work_mode_changed(false).unwrap();
        let a = m.start(None).unwrap();
        m.stop().unwrap();
        let b = m.start(None).unwrap();
        m.stop().unwrap();
        // A second On lands while the first drain is between `a` and `b`.
        let weak = Arc::downgrade(&m);
        let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *h.on_emit.lock().unwrap() = Some(Arc::new(move |e: &MeetingEvent| {
            if *e == (MeetingEvent::SummaryResumed { id: a }) && !once.swap(true, Ordering::SeqCst)
            {
                if let Some(m) = weak.upgrade() {
                    m.work_mode_changed(true).unwrap();
                }
            }
        }));
        m.work_mode_changed(true).unwrap();
        *h.on_emit.lock().unwrap() = None;
        let resumed_b = || {
            h.events()
                .iter()
                .filter(|e| **e == MeetingEvent::SummaryResumed { id: b })
                .count()
        };
        assert_eq!(
            resumed_b(),
            0,
            "one run at a time (vc-hunt-M29): b waits for a"
        );
        assert_eq!(
            h.hold.0.load(Ordering::SeqCst),
            1,
            "one hold per running summary"
        );
        h.run_deferred();
        m.finish(last(&jobs), "", &[], Ok("ok".into())).unwrap();
        assert_eq!(resumed_b(), 1, "a's end resumes b, once");
        assert_eq!(ids(&jobs), vec![a]);
        h.run_deferred();
        assert_eq!(ids(&jobs), vec![a, b]);
    }

    /// VB N2: work mode going off in the middle of a drain leaves every meeting queued, none stranded
    /// in `processing`, and nothing summarized.
    #[test]
    fn work_mode_off_mid_drain_leaves_the_rest_queued() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let jobs = counting_summarizer(&m);
        m.work_mode_changed(false).unwrap();
        let a = m.start(None).unwrap();
        m.stop().unwrap();
        let b = m.start(None).unwrap();
        m.stop().unwrap();
        let weak = Arc::downgrade(&m);
        *h.on_emit.lock().unwrap() = Some(Arc::new(move |e: &MeetingEvent| {
            if *e == (MeetingEvent::SummaryResumed { id: a }) {
                if let Some(m) = weak.upgrade() {
                    m.work_mode_changed(false).unwrap();
                }
            }
        }));
        m.work_mode_changed(true).unwrap();
        *h.on_emit.lock().unwrap() = None;
        for id in [a, b] {
            assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        }
        h.run_deferred();
        assert!(jobs.lock().unwrap().is_empty());
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// VB H2: Off then On before the stop-time job fires runs the summarizer once, not twice.
    #[test]
    fn off_then_on_before_the_job_runs_the_summarizer_once() {
        let h = Harness::new();
        let m = h.open();
        let asked = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        m.work_mode_changed(false).unwrap();
        m.work_mode_changed(true).unwrap();
        assert_eq!(
            h.hold.0.load(Ordering::SeqCst),
            1,
            "one hold for the one summary"
        );
        h.run_deferred();
        assert_eq!(ids(&asked), vec![id]);
    }

    /// VB H2: the stop-time job firing while work mode is off never calls the summarizer.
    #[test]
    fn the_job_firing_while_off_does_not_summarize() {
        let h = Harness::new();
        let m = h.open();
        let asked = counting_summarizer(&m);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        m.work_mode_changed(false).unwrap();
        h.run_deferred();
        assert!(
            asked.lock().unwrap().is_empty(),
            "no summary without the model"
        );
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// VB asr L2: dropped audio frames are kept on the meeting, so it can say its timings may drift.
    #[test]
    fn dropped_audio_frames_are_recorded() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        assert_eq!(m.get(id).unwrap().dropped_frames, 0);
        m.record_dropped_frames(id, 37).unwrap();
        assert_eq!(m.get(id).unwrap().dropped_frames, 37);
        drop(m);
        assert_eq!(
            h.open().get(id).unwrap().dropped_frames,
            37,
            "kept across a restart"
        );
    }

    /// Phase B: the capture gets the meeting's one origin, and the reader events go onto the meeting
    /// clock from the same moment.
    #[test]
    fn the_tracks_and_reader_events_share_the_meetings_origin() {
        use crate::ipc::meeting::{Platform, ReaderEvent, ReaderKind};
        let h = Harness::new();
        let m = h.open();
        let before = std::time::Instant::now();
        let id = m.start(None).unwrap();
        let after = std::time::Instant::now();
        let origin = h
            .origins
            .lock()
            .unwrap()
            .expect("the capture got an origin");
        assert!(before <= origin && origin <= after);
        assert_eq!(m.live_origin(), Some(origin));
        let started_ms = h.clock.now().timestamp_millis() as u64;
        let speaking = ReaderEvent {
            t_ms: started_ms + 1_500,
            platform: Platform::Meet,
            kind: ReaderKind::Speaking { name: "Ada".into() },
            tab: Some(4),
        };
        let (live, e) = m.reader_event(&speaking).unwrap();
        assert_eq!((live, e.t_ms, e.tab), (id, 1_500, Some(4)));
        // One clock for the meeting (VB L1): an earlier stamp after it doesn't go back to 1 s.
        let earlier = ReaderEvent {
            t_ms: started_ms + 1_000,
            ..speaking.clone()
        };
        assert_eq!(m.reader_event(&earlier).unwrap().1.t_ms, 1_500);
        m.stop().unwrap();
        assert!(m.reader_event(&speaking).is_none());
        assert!(m.live_origin().is_none());
    }

    /// VB H1: started from the Meetings tab, the meeting records the call window's browser.
    #[test]
    fn start_records_the_call_windows_browser() {
        let h = Harness::new();
        let m = h.open();
        *h.window.lock().unwrap() = Some(7);
        m.start(None).unwrap();
        assert_eq!(*h.pids.lock().unwrap(), Some(Some(1007)));
        m.stop().unwrap();
        *h.window.lock().unwrap() = None;
        m.start(None).unwrap();
        assert_eq!(*h.pids.lock().unwrap(), Some(None), "no call window");
        m.stop().unwrap();
        m.start(Some(3)).unwrap();
        assert_eq!(
            *h.pids.lock().unwrap(),
            Some(Some(1003)),
            "a given pid wins"
        );
    }

    /// VB H1: what is recorded is kept with the meeting, for the UI to show.
    #[test]
    fn what_is_recorded_is_kept_with_the_meeting() {
        let h = Harness::new();
        let m = h.open();
        *h.window.lock().unwrap() = Some(7);
        let id = m.start(None).unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(
            (d.capture, d.capture_app.as_deref(), d.echo_cancelled),
            (CaptureSource::Browser, Some("Chrome"), true),
            "the recorded browser is named: all its tabs are recorded"
        );
        m.stop().unwrap();
        *h.info.lock().unwrap() = session::CaptureInfo {
            source: CaptureSource::AllButWhisper,
            echo_cancelled: false,
            mic: false,
            mic_name: None,
            mic_fallback: false,
            mic_blocked: false,
        };
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        drop(m);
        let d = h.open().get(id).unwrap();
        assert_eq!(
            (d.capture, d.capture_app, d.echo_cancelled),
            (CaptureSource::AllButWhisper, None, false),
            "kept across a restart; no browser named for everything but Whisper"
        );
    }

    /// 41 s of the user's speech a second at a time, and nothing on the call track: a silent call.
    fn silent_call_frames() -> Replay {
        let second: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.3).sin() * 0.3).collect();
        (0..41)
            .map(|s| {
                (
                    session::Track::Mic,
                    crate::audio::Frame {
                        t_ms: s * 1_000,
                        pcm: second.clone(),
                    },
                )
            })
            .collect()
    }

    /// d197 (the 30 s busy test, recording): the meeting's recorder never waits for whisper.db. A
    /// call found silent while a write holds the database (a write waiting out the 30 s busy wait
    /// holds it that long) is told at once, and the recording goes on; the meeting keeps it once
    /// the database is free.
    #[test]
    fn a_silent_call_found_while_a_write_holds_the_database_is_told_at_once() {
        let h = Harness::new();
        *h.frames.lock().unwrap() = Some(silent_call_frames());
        let (open, gate) = crossbeam_channel::bounded::<()>(1);
        *h.frames_gate.lock().unwrap() = Some(gate);
        let m = h.open();
        let id = m.start(None).unwrap();
        let held = m.db().hold_writer();
        open.send(()).unwrap();
        let told = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.events().contains(&MeetingEvent::CallSilent { id })
        });
        drop(held);
        assert!(told, "the recorder waited for the held database");
        m.stop().unwrap();
        // VC L1: the recording went on: all 41 s of the user's speech are in the mic track.
        let (mic, _) = session::wav_paths(&files::audio_dir(&h.data, id));
        assert_eq!(
            hound::WavReader::open(&mic).unwrap().len(),
            41 * 16_000,
            "the recording stopped short"
        );
        drop(m);
        assert!(
            h.open().get(id).unwrap().call_silent,
            "kept once the database was free"
        );
    }

    /// d197, VC L2: a call the capture finds lost after the meeting stopped (its browser closing
    /// late) is no silent call of the meeting: nothing is told and nothing is written after the
    /// stop's own write, so no write is left running past it.
    #[test]
    fn a_call_lost_after_the_stop_is_not_told_or_kept() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        let lost = h
            .call_lost
            .lock()
            .unwrap()
            .clone()
            .expect("the capture's hook");
        lost();
        let kept = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            m.get(id).unwrap().call_silent
        });
        assert!(!kept, "a call lost after the stop was kept");
        assert!(
            !h.events().contains(&MeetingEvent::CallSilent { id }),
            "a call lost after the stop was told"
        );
    }

    /// VB M1: a call track silent under the user's speech is told as CallSilent.
    #[test]
    fn a_silent_call_is_told_as_an_event() {
        let h = Harness::new();
        // 41 s of the user's speech a second at a time; the call track sends nothing.
        let second: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.3).sin() * 0.3).collect();
        *h.frames.lock().unwrap() = Some(
            (0..41)
                .map(|s| {
                    (
                        session::Track::Mic,
                        crate::audio::Frame {
                            t_ms: s * 1_000,
                            pcm: second.clone(),
                        },
                    )
                })
                .collect(),
        );
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        assert!(h.events().contains(&MeetingEvent::CallSilent { id }));
        // Kept: a view opened later still says so (VB M-2).
        drop(m);
        assert!(h.open().get(id).unwrap().call_silent);
    }

    /// vc-hunt-H1: a mic lost mid-meeting (unplugged, a headset dropped) is told at once as
    /// MicLost; the meeting keeps recording the call, and when the mic was lost is kept with it.
    #[test]
    fn a_lost_mic_is_told_and_kept_while_the_call_records() {
        let h = Harness::new();
        *h.mic_changes.lock().unwrap() = vec![session::MicChange::Lost { at_ms: 5_000 }];
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(
            h.events()
                .contains(&MeetingEvent::MicLost { id, at_ms: 5_000 }),
            "{:?}",
            h.events()
        );
        assert_eq!(m.live_id(), Some(id), "the meeting goes on");
        let gap = crate::ipc::meeting::MicGap {
            lost_ms: 5_000,
            back_ms: None,
        };
        assert_eq!(m.get(id).unwrap().mic_gaps, vec![gap.clone()]);
        m.stop().unwrap();
        drop(m);
        assert_eq!(h.open().get(id).unwrap().mic_gaps, vec![gap], "kept");
    }

    /// vc-hunt-M8: a mic sending only exact zeros is told as MicSilent, once, and kept; the meeting
    /// goes on recording.
    #[test]
    fn a_silent_mic_is_told_once_and_kept() {
        let h = Harness::new();
        // 100 ms frames, as a device sends: a longer zero frame is a clock's padding.
        *h.frames.lock().unwrap() = Some(mic_run(&[(0.0, 30)]));
        let m = h.open();
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        let silent = MeetingEvent::MicSilent { id };
        assert_eq!(h.events().iter().filter(|e| **e == silent).count(), 1);
        assert!(m.get(id).unwrap().mic_silent);
        assert!(!h.open().get(id).unwrap().mic_blocked);
    }

    /// Mic frames of 100 ms: each `(level, count)` in turn.
    fn mic_run(parts: &[(f32, u64)]) -> Vec<(session::Track, crate::audio::Frame)> {
        let levels = parts
            .iter()
            .flat_map(|&(level, n)| (0..n).map(move |_| level));
        levels
            .zip(0u64..)
            .map(|(level, i)| {
                let pcm = vec![level; 1_600];
                let frame = crate::audio::Frame { t_ms: i * 100, pcm };
                (session::Track::Mic, frame)
            })
            .collect()
    }

    /// vb-mrec-M1: a mute in a meeting whose mic had sound, or ends up with sound, never leaves the
    /// meeting saying the user's voice isn't in the recording; sound again is told.
    #[test]
    fn vb_mrec_m1_a_mute_never_claims_the_whole_recording() {
        let run = |parts: &[(f32, u64)]| {
            let h = Harness::new();
            *h.frames.lock().unwrap() = Some(mic_run(parts));
            let m = h.open();
            let id = m.start(None).unwrap();
            m.stop().unwrap();
            let told: Vec<&str> = h
                .events()
                .iter()
                .filter_map(|e| match e {
                    MeetingEvent::MicSilent { .. } => Some("silent"),
                    MeetingEvent::MicHeard { .. } => Some("heard"),
                    _ => None,
                })
                .collect();
            (told, m.get(id).unwrap().mic_silent)
        };
        assert_eq!(
            run(&[(0.2, 10), (0.0, 15), (0.2, 10)]),
            (vec!["silent", "heard"], false),
            "sound, a mute, sound"
        );
        assert_eq!(
            run(&[(0.2, 10), (0.0, 15)]),
            (vec!["silent"], false),
            "muted after speaking"
        );
        assert_eq!(
            run(&[(0.0, 15), (0.2, 10)]),
            (vec!["silent", "heard"], false),
            "muted at the start, then heard"
        );
    }

    /// vc-mrec-midmute-L1: a mute under way is said by the live meeting, to a view opened after it
    /// began too; once the meeting ends only a recording silent throughout says it.
    #[test]
    fn vc_mrec_midmute_l1_the_live_meeting_says_a_mute_while_it_lasts() {
        // (what `get` says while recording, once `until` was told; and after the stop)
        let run = |parts: &[(f32, u64)], until: fn(&MeetingEvent) -> bool| {
            let h = Harness::new();
            *h.frames.lock().unwrap() = Some(mic_run(parts));
            let m = h.open();
            let id = m.start(None).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !h.events().iter().any(until) {
                assert!(std::time::Instant::now() < deadline, "{:?}", h.events());
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let during = m.get(id).unwrap().mic_silent;
            m.stop().unwrap();
            (during, m.get(id).unwrap().mic_silent)
        };
        let muted = run(&[(0.2, 10), (0.0, 15)], |e| {
            matches!(e, MeetingEvent::MicSilent { .. })
        });
        assert_eq!(muted, (true, false), "muted after speaking");
        let back = run(&[(0.2, 10), (0.0, 15), (0.2, 10)], |e| {
            matches!(e, MeetingEvent::MicHeard { .. })
        });
        assert_eq!(back, (false, false), "heard again");
    }

    /// vc-hunt-M8: a mic Windows' privacy settings block is kept with the meeting, so it can say
    /// why only the call was recorded.
    #[test]
    fn a_mic_windows_blocks_is_kept_with_the_meeting() {
        let h = Harness::new();
        *h.info.lock().unwrap() = session::CaptureInfo {
            source: CaptureSource::Browser,
            echo_cancelled: false,
            mic: false,
            mic_name: None,
            mic_fallback: false,
            mic_blocked: true,
        };
        let m = h.open();
        let id = m.start(None).unwrap();
        let d = m.get(id).unwrap();
        assert!(!d.mic_recorded && d.mic_blocked && !d.mic_silent);
        m.stop().unwrap();
    }

    /// vc-hunt-H1: a mic that comes back is told as MicBack, and its gap closes: the meeting keeps
    /// that nothing of the mic was recorded between the two.
    #[test]
    fn a_mic_that_comes_back_is_told_and_its_gap_kept() {
        let h = Harness::new();
        *h.mic_changes.lock().unwrap() = vec![
            session::MicChange::Lost { at_ms: 5_000 },
            session::MicChange::Back {
                at_ms: 9_000,
                name: None,
                echo_cancelled: true,
            },
        ];
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(h.events().contains(&MeetingEvent::MicBack {
            id,
            at_ms: 9_000,
            mic_name: None,
            echo_cancelled: true,
        }));
        m.stop().unwrap();
        assert_eq!(
            m.get(id).unwrap().mic_gaps,
            vec![crate::ipc::meeting::MicGap {
                lost_ms: 5_000,
                back_ms: Some(9_000),
            }]
        );
    }

    /// vc-mrec-M2: a mic back on another device is told with its name and echo state, and the
    /// meeting's capture says the same from then on (kept, so a view opened later says it too).
    #[test]
    fn a_mic_back_on_another_mic_is_told_and_kept_with_its_name() {
        let h = Harness::new();
        *h.mic_changes.lock().unwrap() = vec![
            session::MicChange::Lost { at_ms: 5_000 },
            session::MicChange::Back {
                at_ms: 9_000,
                name: Some("Laptop Microphone".into()),
                echo_cancelled: false,
            },
        ];
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(h.events().contains(&MeetingEvent::MicBack {
            id,
            at_ms: 9_000,
            mic_name: Some("Laptop Microphone".into()),
            echo_cancelled: false,
        }));
        let d = m.get(id).unwrap();
        assert_eq!(d.mic_name.as_deref(), Some("Laptop Microphone"));
        assert!(!d.echo_cancelled);
        m.stop().unwrap();
    }

    /// PR-1: a meeting that started on a stand-in mic (the picked one wasn't connected) and got a mic
    /// back no longer says so: the mic it reopened is the one named.
    #[test]
    fn a_mic_that_comes_back_ends_the_stand_in_notice() {
        let h = Harness::new();
        h.info.lock().unwrap().mic_fallback = true;
        *h.mic_changes.lock().unwrap() = vec![
            session::MicChange::Lost { at_ms: 5_000 },
            session::MicChange::Back {
                at_ms: 9_000,
                name: Some("Desk Microphone".into()),
                echo_cancelled: true,
            },
        ];
        let m = h.open();
        let id = m.start(None).unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(d.mic_name.as_deref(), Some("Desk Microphone"));
        assert!(!d.mic_fallback, "still says the picked mic is missing");
        m.stop().unwrap();
    }

    /// VB M-1: if what's recorded can't be kept, the meeting doesn't start: the user is never left
    /// unwarned about an everything-but-Whisper recording.
    #[test]
    fn a_meeting_whose_capture_info_cant_be_kept_does_not_start() {
        let h = Harness::new();
        let m = h.open();
        m.db().exec_for_test(
            "CREATE TRIGGER no_capture BEFORE UPDATE OF capture_source ON meetings
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        );
        assert!(m
            .start(None)
            .unwrap_err()
            .to_string()
            .contains("Couldn't start recording"));
        assert!(m.list().unwrap().is_empty());
        assert_eq!(m.live_id(), None);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// F3: if forgetting a failed start fails too, the start's own error is returned and the row
    /// never reads as live.
    #[test]
    fn a_failed_start_that_cant_be_forgotten_returns_the_start_error() {
        let h = Harness::new();
        let m = h.open();
        m.db().exec_for_test(
            "CREATE TRIGGER no_capture BEFORE UPDATE OF capture_source ON meetings
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;
             CREATE TRIGGER no_delete BEFORE DELETE ON meetings
             BEGIN SELECT RAISE(FAIL, 'locked'); END;",
        );
        let err = m.start(None).unwrap_err().to_string();
        assert!(
            err.contains("Couldn't start recording") && err.contains("disk full"),
            "{err}"
        );
        assert!(m
            .list()
            .unwrap()
            .iter()
            .all(|r| r.status != MeetingStatus::Recording));
        assert_eq!(m.live_id(), None);
    }

    /// vc-hunt-M4: a write error ends the meeting at once. The app is told (and calls `interrupt`
    /// off the recorder's thread); the live meeting is cleared, so nothing shows it recording; the
    /// UI hears the error's kind only; the audio written before it is kept.
    #[test]
    fn a_write_error_ends_the_meeting_at_once_and_keeps_its_audio() {
        let h = Harness::new();
        let mut call_first = ReplayCapture::tone(100).frames;
        call_first.reverse();
        *h.frames.lock().unwrap() = Some(call_first);
        *h.open_track.lock().unwrap() = Some(session::tests::mic_on_a_full_disk());
        let m = h.open();
        let id = m.start(None).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.failed.lock().unwrap().is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let kind = std::io::ErrorKind::StorageFull;
        assert_eq!(*h.failed.lock().unwrap(), vec![(id, kind)], "told at once");
        m.interrupt(id, kind);
        assert_eq!(m.live_id(), None);
        assert_eq!(
            h.tray.lock().unwrap().last(),
            Some(&None),
            "the tray stops showing it"
        );
        let events = h.events();
        let failed = MeetingEvent::RecordingFailed {
            id,
            reason: kind.to_string(),
        };
        assert!(events.contains(&failed), "{events:?}");
        assert!(events.contains(&MeetingEvent::Stopped { id }), "{events:?}");
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MeetingEvent::Error { .. })),
            "the kind only, once: {events:?}"
        );
        assert_ne!(m.get(id).unwrap().meeting.status, MeetingStatus::Recording);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "work mode let go");
        let (_, call) = session::wav_paths(&h.audio(id));
        assert_eq!(
            hound::WavReader::open(call).unwrap().len(),
            1_600,
            "the call is kept"
        );
        // Already ended: a late or repeated interrupt does nothing.
        m.interrupt(id, kind);
        assert_eq!(h.events(), events);
    }

    /// vc-hunt-M4: a stop whose end can't be saved still ends the live meeting, says so, and the
    /// row no longer reads as recording (so a second Stop's "No meeting is running" is true).
    #[test]
    fn a_stop_whose_end_isnt_saved_still_ends_the_meeting() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.db().exec_for_test(
            "CREATE TRIGGER no_end BEFORE UPDATE OF ended_at ON meetings
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        );
        let err = m.stop().unwrap_err().to_string();
        assert!(err.contains("disk full"), "{err}");
        assert_eq!(m.live_id(), None);
        assert!(h.events().contains(&MeetingEvent::Stopped { id }));
        let status = m.get(id).unwrap().meeting.status;
        assert_eq!(status, MeetingStatus::Unfinished, "never reads as live");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "work mode let go");
    }

    /// M3: a meeting without a mic records the call only, and says so.
    #[test]
    fn a_meeting_without_a_mic_says_so() {
        let h = Harness::new();
        *h.info.lock().unwrap() = session::CaptureInfo {
            source: CaptureSource::Browser,
            echo_cancelled: false,
            mic: false,
            mic_name: None,
            mic_fallback: false,
            mic_blocked: false,
        };
        let m = h.open();
        let id = m.start(None).unwrap();
        assert!(!m.get(id).unwrap().mic_recorded);
        m.stop().unwrap();
        assert!(!m.get(id).unwrap().mic_recorded);
    }

    /// t6 Task 15: a meeting loads the meeting model and unloads the dictation model; its summary
    /// keeps the meeting model; when the summary ends it unloads and dictation's model loads again.
    #[test]
    fn a_meeting_drives_the_text_models() {
        let h = Harness::new();
        h.text.work_mode(true);
        assert_eq!(h.host.loaded(), (true, false));
        let m = h.open();
        let jobs = counting_summarizer(&m);
        m.start(None).unwrap();
        h.text.wait_loads();
        assert_eq!(h.host.loaded(), (false, true));
        m.stop().unwrap();
        assert_eq!(h.host.loaded(), (false, true), "the summary runs on it");
        h.run_deferred();
        m.finish(last(&jobs), "t", &[], Ok("## Summary".into()))
            .unwrap();
        assert_eq!(h.host.loaded(), (true, false));
    }

    /// vc-hunt-L39 (with vc-hunt-M4): a stop whose database write fails still ends meeting mode for
    /// the text models: the meeting model unloads and dictation's loads again, rather than staying
    /// in meeting mode (dictation on the wrong model) until the app restarts.
    #[test]
    fn vc_hunt_l39_a_failed_stop_still_ends_meeting_mode() {
        let h = Harness::new();
        h.text.work_mode(true);
        let m = h.open();
        let _jobs = counting_summarizer(&m);
        m.start(None).unwrap();
        h.text.wait_loads();
        assert_eq!(h.host.loaded(), (false, true));
        m.db().exec_for_test(
            "CREATE TRIGGER no_end BEFORE UPDATE OF ended_at ON meetings
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        );
        assert!(m.stop().is_err());
        h.text.wait_loads();
        assert_eq!(
            h.host.loaded(),
            (true, false),
            "out of meeting mode: dictation's model is back"
        );
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// VC W-M1: starting a meeting and retrying its summary return while the notes model is still
    /// starting (both run on the app's main thread).
    #[test]
    fn a_meeting_start_or_retry_never_waits_for_the_notes_model() {
        let gated = |h: &Harness| {
            let (go_tx, go) = crossbeam_channel::unbounded::<()>();
            *h.host.1.lock().unwrap() = Some(go);
            go_tx
        };
        let quick = std::time::Duration::from_millis(500);
        let h = Harness::new();
        h.text.work_mode(true);
        let m = h.open();
        let jobs = counting_summarizer(&m);
        let go = gated(&h);
        let t = std::time::Instant::now();
        let id = m.start(None).unwrap();
        assert!(t.elapsed() < quick, "start waited {:?}", t.elapsed());
        drop(go);
        h.text.wait_loads();
        assert_eq!(h.host.loaded(), (false, true));

        *h.host.1.lock().unwrap() = None;
        m.stop().unwrap();
        h.run_deferred();
        m.summary_done(last(&jobs), Err("model crashed".into()))
            .unwrap();
        assert_eq!(h.host.loaded(), (true, false));
        let go = gated(&h);
        let t = std::time::Instant::now();
        m.retry_summary(id).unwrap();
        assert!(t.elapsed() < quick, "retry waited {:?}", t.elapsed());
        drop(go);
        h.text.wait_loads();
        assert!(h.host.loaded().1, "the retry loads the meeting model");
    }

    /// t6 Task 15: a failed summary unloads the meeting model too; with no summarizer it isn't kept.
    #[test]
    fn a_failed_or_absent_summary_unloads_the_meeting_model() {
        let h = Harness::new();
        h.text.work_mode(true);
        let m = h.open();
        let jobs = counting_summarizer(&m);
        m.start(None).unwrap();
        h.text.wait_loads();
        m.stop().unwrap();
        h.run_deferred();
        m.summary_done(last(&jobs), Err("model crashed".into()))
            .unwrap();
        assert_eq!(h.host.loaded(), (true, false));

        let h = Harness::new();
        h.text.work_mode(true);
        let m = h.open();
        m.start(None).unwrap();
        h.text.wait_loads();
        m.stop().unwrap();
        assert_eq!(
            h.host.loaded(),
            (true, false),
            "no summarizer: nothing to keep it for"
        );
    }

    #[test]
    fn rename_is_remembered() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        let job = stop_for_summary(&h, &m);
        m.set_speaker(
            id,
            "S1",
            "Speaker 1",
            NameSource::Unknown,
            Some(&[0.1, 0.2, 0.3]),
        )
        .unwrap();
        m.finish(job, "", &[], Ok(String::new())).unwrap();
        assert!(!h.audio(id).exists(), "the audio is already gone");
        m.rename_speaker(id, "S1", "  Priya  ").unwrap();
        assert_eq!(
            m.db().voices().unwrap(),
            vec![("Priya".to_string(), vec![0.1, 0.2, 0.3])]
        );
        let s = &m.get(id).unwrap().speakers[0];
        assert_eq!((s.name.as_str(), s.source.as_str()), ("Priya", "rename"));
        assert!(m.rename_speaker(id, "S1", "  ").is_err());
    }

    #[test]
    fn ticking_a_task_marks_the_summary_file() {
        let h = Harness::new();
        let m = h.open();
        let id = m.db.create(Utc::now(), "ticks").unwrap();
        let folder = files::meetings_dir(&m.cfg.docs_dir).join("ticks");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(files::SUMMARY),
            "## Tasks\n- Mei: fix\n- Sam: book",
        )
        .unwrap();
        m.mark_task(id, "Sam: book", true).unwrap();
        assert_eq!(
            m.get(id).unwrap().summary,
            "## Tasks\n- Mei: fix\n- [x] Sam: book"
        );
    }

    #[test]
    fn an_old_summary_that_cant_be_read_doesnt_fail_the_new_one() {
        let h = Harness::new();
        let m = h.open();
        let id = m.db.create(Utc::now(), "bytes").unwrap();
        let folder = files::meetings_dir(&m.cfg.docs_dir).join("bytes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(files::SUMMARY), [0xff, 0xfe]).unwrap();
        m.record_summary(id, &folder, Ok("new".into())).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join(files::SUMMARY)).unwrap(),
            "new"
        );
    }

    #[test]
    fn the_list_gives_each_row_the_names_of_the_others_in_it() {
        let h = Harness::new();
        let m = h.open();
        let start = Utc::now();
        let id = m.db.create(start, "people").unwrap();
        for (label, name, source) in [
            ("S3", "Mei", NameSource::Rename),
            ("S0", "You", NameSource::User),
            ("S1", "Alex", NameSource::Page),
            ("S2", "Speaker 1", NameSource::Unknown),
            ("S4", "Alex", NameSource::Voice),
        ] {
            m.db.set_speaker(id, label, name, source, None).unwrap();
        }
        assert_eq!(m.list().unwrap()[0].people, ["Mei", "Alex"]);

        // #11: this PC until a provider is recorded.
        let ran = |d: MeetingDetail| (d.transcript_ran_on, d.summary_ran_on);
        assert_eq!(ran(m.get(id).unwrap()), (None, None));
        m.db.set_summary_ran_on(id, Some("OpenAI")).unwrap();
        assert_eq!(ran(m.get(id).unwrap()), (None, Some("OpenAI".into())));
    }

    #[test]
    fn text_search_finds_each_field_newest_first_and_takes_wildcards_as_text() {
        use crate::ipc::meeting::TextField::{Notes, Summary, Title, Transcript};
        let h = Harness::new();
        let m = h.open();
        let start = Utc::now();
        let meeting = |minute: i64, folder: &str, title: &str, said: &str| {
            let at = start + chrono::TimeDelta::minutes(minute);
            let id = m.db.create(at, folder).unwrap();
            m.db.end(id, at + chrono::TimeDelta::seconds(30)).unwrap();
            m.db.rename(id, title).unwrap();
            m.db.set_segments(
                id,
                &[Segment {
                    label: "S1".into(),
                    start_ms: 0,
                    end_ms: 900,
                    text: said.into(),
                }],
            )
            .unwrap();
            let path = files::meetings_dir(&m.cfg.docs_dir).join(folder);
            std::fs::create_dir_all(&path).unwrap();
            (id, path)
        };
        let (old, old_dir) = meeting(0, "old", "Budget", "the BUDGET is 100% spent");
        std::fs::write(old_dir.join(files::SUMMARY), "## Budget\n\n- Cut it").unwrap();
        let (new, new_dir) = meeting(1, "new", "Hiring", "no money talk, 1000 people");
        std::fs::write(new_dir.join(files::NOTES), "ask about the budget").unwrap();

        let hits = m.text_search("budget", 8).unwrap();
        let got: Vec<_> = hits.iter().map(|h| (h.meeting_id, h.field)).collect();
        assert_eq!(
            got,
            vec![
                (new, Notes),
                (old, Title),
                (old, Summary),
                (old, Transcript)
            ]
        );
        assert_eq!(hits[0].title, "Hiring");
        assert_eq!(hits[0].snippet, "ask about the budget");

        // `%` and `_` are only themselves.
        let ids = |q: &str| -> Vec<i64> {
            let hits = m.text_search(q, 8).unwrap();
            hits.iter().map(|h| h.meeting_id).collect()
        };
        assert_eq!(ids("100%"), vec![old]);
        assert_eq!(ids("1_0"), Vec::<i64>::new());

        // At most `limit` of each field: the newest one.
        m.db.rename(new, "Budget again").unwrap();
        let titles = m.text_search("budget", 1).unwrap();
        let titles: Vec<_> = titles.iter().filter(|h| h.field == Title).collect();
        assert_eq!(titles.len(), 1);
        assert_eq!(titles[0].meeting_id, new);
        assert!(m.text_search("  ", 8).unwrap().is_empty());
        assert!(m.text_search("budget", 0).unwrap().is_empty());
    }

    #[test]
    fn prefs_round_trip_and_pairing_is_made_once() {
        let h = Harness::new();
        let m = h.open();
        assert!(!m.user_name().unwrap().is_empty());
        m.set_user_name("  Sam ").unwrap();
        assert_eq!(m.user_name().unwrap(), "Sam");
        assert!(m.set_user_name(" ").is_err());
        let p = m.pairing().unwrap();
        assert_eq!(p.port, DEFAULT_PORT);
        assert_eq!(p.token.len(), 32);
        assert!(p.token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(m.pairing().unwrap(), p, "the same token every time");
        drop(m);
        assert_eq!(h.open().pairing().unwrap(), p, "and after a restart");
        assert_ne!(new_token().unwrap(), new_token().unwrap());
    }

    #[test]
    fn rename_needs_a_title() {
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.rename(id, " Budget review ").unwrap();
        assert_eq!(m.list().unwrap()[0].title, "Budget review");
        assert!(m.rename(id, "  ").is_err());
        assert!(m.rename(999, "x").is_err());
    }

    // ---- t7-9: the stop's notes, end to end (pipeline.rs), with fakes: no capture or model runs.

    /// What the fake pipeline steps saw and how they behave.
    #[derive(Default)]
    struct Fakes {
        asr_fails: std::sync::atomic::AtomicBool,
        summary_fails: std::sync::atomic::AtomicBool,
        /// Each transcription's (mic, call) sample counts.
        heard: Mutex<Vec<(usize, usize)>>,
        /// Each summary's input: the notes, the flag count, and each segment as "name: text".
        asked: Mutex<Vec<(String, usize, Vec<String>)>>,
        /// vc-t7-9-M1: the meeting model never gets ready.
        model_fails: std::sync::atomic::AtomicBool,
        /// vc-t7-9-M2: the summary step panics.
        summary_panics: std::sync::atomic::AtomicBool,
        /// "ready" and "summary", in the order they happened.
        order: Mutex<Vec<&'static str>>,
        /// t7-grace-overlap: "asr", "voices" and "wait" (the notes grace), in the order they happened.
        timeline: Mutex<Vec<&'static str>>,
        /// Each wait the pipeline asked for before reading the notes.
        waits: Mutex<Vec<std::time::Duration>>,
        /// Runs inside the wait: the notepad saving while the grace is still open.
        during_wait: Mutex<Option<Box<dyn Fn() + Send>>>,
        /// Decision 103: when set, time passes on this clock as the steps run: transcription takes
        /// `asr_secs`, and the notes wait takes what it asked for.
        clock: Mutex<Option<Arc<TestClock>>>,
        asr_secs: Mutex<i64>,
        /// When each summary was asked for, on `clock`: right after the notes were read.
        read_at: Mutex<Vec<DateTime<Utc>>>,
    }

    impl Fakes {
        fn pass(&self, secs: chrono::Duration) {
            if let Some(clock) = self.clock.lock().unwrap().as_ref() {
                clock.set(clock.now() + secs);
            }
        }
    }

    struct FakeAsr(Arc<Fakes>);
    impl pipeline::Asr for FakeAsr {
        fn transcribe(
            &self,
            audio: &pipeline::Audio,
        ) -> anyhow::Result<(Vec<whisper_ai::meeting::asr::Segment>, u64)> {
            use whisper_ai::meeting::asr::{Segment as Seg, Track as T};
            self.0
                .pass(chrono::Duration::seconds(*self.0.asr_secs.lock().unwrap()));
            self.0
                .heard
                .lock()
                .unwrap()
                .push((audio.mic.len(), audio.call.len()));
            // Out of order and with an empty one: the pipeline merges.
            Ok((
                vec![
                    Seg::new(T::Mic, 4_000, 16_000, "Thanks, see you Friday.".into()),
                    Seg::new(
                        T::Call,
                        1_000,
                        32_000,
                        "Hi, the Tori build is green.".into(),
                    ),
                    Seg::new(T::Call, 9_000, 8_000, "  ".into()),
                ],
                3,
            ))
        }
    }

    struct FakeVoices;
    impl pipeline::Voices for FakeVoices {
        fn turns(
            &self,
            _call: &[f32],
            _c: whisper_ai::meeting::diarize::Clustering,
        ) -> anyhow::Result<Vec<whisper_ai::meeting::diarize::Turn>> {
            Ok(vec![whisper_ai::meeting::diarize::Turn {
                start_ms: 1_000,
                end_ms: 3_000,
                cluster: 0,
            }])
        }
        fn embed(&self, _pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0])
        }
    }

    fn fake_steps(f: &Arc<Fakes>) -> pipeline::Steps {
        let (a, s, r, v, w) = (f.clone(), f.clone(), f.clone(), f.clone(), f.clone());
        pipeline::Steps {
            asr: Box::new(move || {
                a.timeline.lock().unwrap().push("asr");
                anyhow::ensure!(
                    !a.asr_fails.load(Ordering::SeqCst),
                    "meeting speech model file missing"
                );
                Ok(Box::new(FakeAsr(a.clone())) as Box<dyn pipeline::Asr>)
            }),
            voices: Box::new(move || {
                v.timeline.lock().unwrap().push("voices");
                Ok(Box::new(FakeVoices) as Box<dyn pipeline::Voices>)
            }),
            // Stands in for W2: the user's word list spells Tauri.
            replace: Box::new(|segs| {
                for seg in segs {
                    seg.text = seg.text.replace("Tori", "Tauri");
                }
            }),
            model_ready: Box::new(move || {
                r.order.lock().unwrap().push("ready");
                anyhow::ensure!(
                    !r.model_fails.load(Ordering::SeqCst),
                    "the notes model didn't get ready"
                );
                Ok(())
            }),
            summarize: Box::new(move |input| {
                s.order.lock().unwrap().push("summary");
                if let Some(clock) = s.clock.lock().unwrap().as_ref() {
                    s.read_at.lock().unwrap().push(clock.now());
                }
                assert!(
                    !s.summary_panics.load(Ordering::SeqCst),
                    "a bug in the summary step"
                );
                s.asked.lock().unwrap().push((
                    input.notes.to_string(),
                    input.flags.len(),
                    input
                        .named
                        .iter()
                        .map(|n| format!("{}: {}", n.name, n.seg.text))
                        .collect(),
                ));
                anyhow::ensure!(
                    !s.summary_fails.load(Ordering::SeqCst),
                    "the text model isn't loaded"
                );
                Ok("## Summary\n\n- The build is green.".into())
            }),
            // The fakes' meetings are a few words: the model path, unless a test sets the app's.
            skip_short: false,
            ran_on: Box::new(|_| None),
            // No real sleep: records the wait and runs what the test has happen inside it.
            sleep: Box::new(move |d| {
                w.timeline.lock().unwrap().push("wait");
                w.waits.lock().unwrap().push(d);
                w.pass(chrono::Duration::from_std(d).unwrap());
                if let Some(during) = w.during_wait.lock().unwrap().as_ref() {
                    during();
                }
            }),
        }
    }

    /// Opens the service with the pipeline as its summarizer, as `service()` does.
    fn open_with_pipeline(h: &Harness, fakes: &Arc<Fakes>) -> Arc<Meetings> {
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let (m2, steps) = (m.clone(), fake_steps(fakes));
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        m
    }

    /// Each step's place is saved as it starts, with what it made: a transcript an earlier run made
    /// keeps its own, and a summary that failed saves none.
    #[test]
    fn where_the_transcript_and_summary_were_made_is_saved() {
        use crate::ai_config::AiFeature;
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.summary_fails.store(true, Ordering::SeqCst);
        let id = crash_mid_meeting(&h);
        let speech = Arc::new(Mutex::new("Home server"));
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let (m2, mut steps, place) = (m.clone(), fake_steps(&fakes), speech.clone());
        steps.ran_on = Box::new(move |feature| {
            Some(match feature {
                AiFeature::MeetingSpeech => place.lock().unwrap().to_string(),
                _ => "Anthropic".to_string(),
            })
        });
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        h.run_deferred();

        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Failed, "{:?}", h.events());
        assert_eq!(d.transcript_ran_on.as_deref(), Some("Home server"));
        assert_eq!(d.summary_ran_on, None, "no summary was made");

        *speech.lock().unwrap() = "Somewhere else";
        fakes.summary_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert_eq!(
            d.transcript_ran_on.as_deref(),
            Some("Home server"),
            "the retry used the stored transcript"
        );
        assert_eq!(d.summary_ran_on.as_deref(), Some("Anthropic"));
    }

    /// vc-hunt-M29: how many of one kind of model are loaded at once, and the most ever.
    #[derive(Default)]
    struct Loaded {
        now: AtomicI32,
        most: AtomicI32,
    }

    /// One loaded model; dropping it unloads it.
    struct LoadedOne(Arc<Loaded>);

    impl Loaded {
        fn load(self: &Arc<Self>) -> LoadedOne {
            let n = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(n, Ordering::SeqCst);
            LoadedOne(self.clone())
        }
        fn most(&self) -> i32 {
            self.most.load(Ordering::SeqCst)
        }
    }

    impl Drop for LoadedOne {
        fn drop(&mut self) {
            self.0.now.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// A speech model that counts itself loaded, and takes long enough that runs started together
    /// overlap.
    struct CountedAsr(
        Box<dyn pipeline::Asr>,
        #[allow(dead_code)] LoadedOne, // held for its Drop
    );
    impl pipeline::Asr for CountedAsr {
        fn transcribe(
            &self,
            audio: &pipeline::Audio,
        ) -> anyhow::Result<(Vec<whisper_ai::meeting::asr::Segment>, u64)> {
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.0.transcribe(audio)
        }
    }

    /// The same for the diarizer.
    struct CountedVoices(
        Box<dyn pipeline::Voices>,
        #[allow(dead_code)] LoadedOne, // held for its Drop
    );
    impl pipeline::Voices for CountedVoices {
        fn turns(
            &self,
            call: &[f32],
            c: whisper_ai::meeting::diarize::Clustering,
        ) -> anyhow::Result<Vec<whisper_ai::meeting::diarize::Turn>> {
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.0.turns(call, c)
        }
        fn embed(&self, pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
            self.0.embed(pcm)
        }
    }

    /// vc-hunt-L38: a speech model whose transcription ends with work mode turned off (once).
    struct OffMidway(
        Box<dyn pipeline::Asr>,
        std::sync::Weak<Meetings>,
        std::sync::atomic::AtomicBool,
    );
    impl pipeline::Asr for OffMidway {
        fn transcribe(
            &self,
            audio: &pipeline::Audio,
        ) -> anyhow::Result<(Vec<whisper_ai::meeting::asr::Segment>, u64)> {
            let done = self.0.transcribe(audio);
            if !self.2.swap(true, Ordering::SeqCst) {
                if let Some(m) = self.1.upgrade() {
                    m.work_mode_changed(false).unwrap();
                }
            }
            done
        }
    }

    /// vc-hunt-L38: a run work mode Off superseded stops at its next step: no diarizer loaded, no
    /// summary asked, the CPU let go; the meeting waits for the next On.
    #[test]
    fn vc_hunt_l38_a_run_work_mode_off_superseded_stops_at_its_next_step() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let mut steps = fake_steps(&fakes);
        let load_asr = std::mem::replace(
            &mut steps.asr,
            Box::new(|| -> anyhow::Result<Box<dyn pipeline::Asr>> { anyhow::bail!("replaced") }),
        );
        let weak = Arc::downgrade(&m);
        steps.asr = Box::new(move || {
            Ok(Box::new(OffMidway(
                load_asr()?,
                weak.clone(),
                std::sync::atomic::AtomicBool::new(false),
            )) as Box<dyn pipeline::Asr>)
        });
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(
            *fakes.timeline.lock().unwrap(),
            ["asr"],
            "transcribed, then stopped: no diarizer loaded, no notes wait"
        );
        assert!(fakes.asked.lock().unwrap().is_empty(), "no summary asked");
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Waiting);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// Runs the scheduled jobs as the app does, each on its own thread and all at once, then what
    /// they scheduled, until nothing is left. Returns how many were scheduled together each round.
    fn run_deferred_on_threads(h: &Harness) -> Vec<usize> {
        let mut rounds = Vec::new();
        loop {
            let jobs: Vec<_> = h.deferred.lock().unwrap().drain(..).collect();
            if jobs.is_empty() {
                return rounds;
            }
            rounds.push(jobs.len());
            let threads: Vec<_> = jobs
                .into_iter()
                .map(|(_, job)| std::thread::spawn(job))
                .collect();
            for t in threads {
                t.join().unwrap();
            }
        }
    }

    /// vc-hunt-M29 (d214, High): work mode turning on, here at app start (it is the same On a wake
    /// or the tray gives), writes the queued meetings one at a time, in order: one speech model and
    /// one diarizer loaded at once, never one set per meeting, which runs out of memory.
    #[test]
    fn vc_hunt_m29_queued_meetings_are_written_one_at_a_time() {
        let h = Harness::new();
        let m = h.open();
        m.work_mode_changed(false).unwrap();
        let queued: Vec<i64> = (0..3)
            .map(|_| {
                let id = m.start(None).unwrap();
                m.stop().unwrap();
                id
            })
            .collect();
        drop(m);
        h.advance(60);
        // App start: the service opens, its summarizer is set, then work mode's registration says On.
        let fakes = Arc::new(Fakes::default());
        let (asr, voices) = (Arc::new(Loaded::default()), Arc::new(Loaded::default()));
        let mut steps = fake_steps(&fakes);
        let load_asr = std::mem::replace(
            &mut steps.asr,
            Box::new(|| -> anyhow::Result<Box<dyn pipeline::Asr>> { anyhow::bail!("replaced") }),
        );
        let counted = asr.clone();
        steps.asr = Box::new(move || {
            let model = load_asr()?;
            Ok(Box::new(CountedAsr(model, counted.load())) as Box<dyn pipeline::Asr>)
        });
        let load_voices = std::mem::replace(
            &mut steps.voices,
            Box::new(|| -> anyhow::Result<Box<dyn pipeline::Voices>> { anyhow::bail!("replaced") }),
        );
        let counted = voices.clone();
        steps.voices = Box::new(move || {
            let model = load_voices()?;
            Ok(Box::new(CountedVoices(model, counted.load())) as Box<dyn pipeline::Voices>)
        });
        let m = Arc::new(h.open_raw());
        m.set_user_name("Sam").unwrap();
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        m.work_mode_changed(true).unwrap();
        assert_eq!(
            h.deferred.lock().unwrap().len(),
            1,
            "one meeting's notes start, not every queued one"
        );
        assert_eq!(
            run_deferred_on_threads(&h),
            [1, 1, 1],
            "each run's end starts the next"
        );
        assert_eq!(
            (asr.most(), voices.most()),
            (1, 1),
            "one speech model and one diarizer at a time"
        );
        for id in &queued {
            assert_eq!(m.get(*id).unwrap().meeting.status, MeetingStatus::Ready);
        }
        let resumed: Vec<i64> = h
            .events()
            .iter()
            .filter_map(|e| match e {
                MeetingEvent::SummaryResumed { id } => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(resumed, queued, "in the queue's order");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// vc-hunt-M29: a speech model that runs `hook` once, right after its transcription, while it
    /// is still loaded.
    struct Midway(
        Box<dyn pipeline::Asr>,
        Arc<dyn Fn() + Send + Sync>,
        Arc<std::sync::atomic::AtomicBool>,
    );
    impl pipeline::Asr for Midway {
        fn transcribe(
            &self,
            audio: &pipeline::Audio,
        ) -> anyhow::Result<(Vec<whisper_ai::meeting::asr::Segment>, u64)> {
            let done = self.0.transcribe(audio);
            if !self.2.swap(true, Ordering::SeqCst) {
                (self.1)();
            }
            done
        }
    }

    /// vc-hunt-M29: `m`'s summarizer is the real pipeline over the fakes, its speech model and
    /// diarizer counted (`Loaded`), the speech model running `hook` once mid-run.
    fn counted_pipeline(
        m: &Arc<Meetings>,
        fakes: &Arc<Fakes>,
        hook: impl Fn() + Send + Sync + 'static,
    ) -> (Arc<Loaded>, Arc<Loaded>) {
        let (asr, voices) = (Arc::new(Loaded::default()), Arc::new(Loaded::default()));
        let mut steps = fake_steps(fakes);
        let load_asr = std::mem::replace(
            &mut steps.asr,
            Box::new(|| -> anyhow::Result<Box<dyn pipeline::Asr>> { anyhow::bail!("replaced") }),
        );
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(hook);
        let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let counted = asr.clone();
        steps.asr = Box::new(move || {
            let model = Midway(load_asr()?, hook.clone(), once.clone());
            Ok(Box::new(CountedAsr(Box::new(model), counted.load())) as Box<dyn pipeline::Asr>)
        });
        let load_voices = std::mem::replace(
            &mut steps.voices,
            Box::new(|| -> anyhow::Result<Box<dyn pipeline::Voices>> { anyhow::bail!("replaced") }),
        );
        let counted = voices.clone();
        steps.voices = Box::new(move || {
            let model = load_voices()?;
            Ok(Box::new(CountedVoices(model, counted.load())) as Box<dyn pipeline::Voices>)
        });
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        (asr, voices)
    }

    /// Runs what is scheduled now, each on its own thread, and waits for them: from inside a run,
    /// so a run started beside it overlaps it.
    fn run_now(deferred: &Arc<Mutex<Vec<(std::time::Duration, Job)>>>) {
        let jobs: Vec<_> = deferred.lock().unwrap().drain(..).collect();
        let threads: Vec<_> = jobs
            .into_iter()
            .map(|(_, job)| std::thread::spawn(job))
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }

    /// Two meetings queued with work mode off. The caller sets the pipeline first: a stop with no
    /// summarizer neither runs nor queues a summary. The caller turns work mode on.
    fn two_queued(m: &Meetings) -> Vec<i64> {
        m.work_mode_changed(false).unwrap();
        (0..2)
            .map(|_| {
                let id = m.start(None).unwrap();
                m.stop().unwrap();
                id
            })
            .collect()
    }

    /// vc-hunt-M29 with L38 (VC's close): work mode off then on while a meeting's speech model is
    /// loaded starts nothing beside it; one speech model and one diarizer at a time throughout.
    #[test]
    fn vc_hunt_m29_off_then_on_mid_run_loads_one_model_set() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let (weak, deferred) = (Arc::downgrade(&m), h.deferred.clone());
        let (asr, voices) = counted_pipeline(&m, &fakes, move || {
            let m = weak.upgrade().unwrap();
            m.work_mode_changed(false).unwrap();
            m.work_mode_changed(true).unwrap();
            run_now(&deferred);
        });
        let ids = two_queued(&m);
        assert!(
            h.deferred.lock().unwrap().is_empty(),
            "both wait for work mode"
        );
        m.work_mode_changed(true).unwrap();
        run_deferred_on_threads(&h);
        // Control (VC): the runs happened, so the assert below can't pass on an empty run.
        assert!(
            asr.most() >= 1 && voices.most() >= 1,
            "control: the runs loaded their models"
        );
        assert_eq!(
            (asr.most(), voices.most()),
            (1, 1),
            "one speech model and one diarizer at a time"
        );
        for id in &ids {
            assert_eq!(m.get(*id).unwrap().meeting.status, MeetingStatus::Ready);
        }
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// vc-hunt-M29 (VC's close): a run that expires while its pipeline is still at work (its speech
    /// model loaded) fails, but the next meeting's run waits for that pipeline to stop (at its next
    /// step) rather than loading a second model set beside it.
    #[test]
    fn vc_hunt_m29_an_expired_run_still_at_work_holds_the_next_back() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let (weak, deferred, awake) = (Arc::downgrade(&m), h.deferred.clone(), h.awake.clone());
        // Recorded, not asserted, in the hook: the pipeline catches a panic in its run.
        let expired = Arc::new(Mutex::new(Vec::new()));
        let seen = expired.clone();
        let (asr, voices) = counted_pipeline(&m, &fakes, move || {
            let m = weak.upgrade().unwrap();
            *awake.lock().unwrap() += std::time::Duration::from_secs(48 * 3600);
            let ids = m
                .expire_stuck_summaries(chrono::TimeDelta::minutes(15))
                .unwrap();
            seen.lock().unwrap().extend(ids);
            run_now(&deferred);
        });
        let ids = two_queued(&m);
        assert!(
            h.deferred.lock().unwrap().is_empty(),
            "both wait for work mode"
        );
        m.work_mode_changed(true).unwrap();
        run_deferred_on_threads(&h);
        // Control (VC): the runs happened, so the assert below can't pass on an empty run.
        assert!(
            asr.most() >= 1 && voices.most() >= 1,
            "control: the runs loaded their models"
        );
        assert_eq!(
            *expired.lock().unwrap(),
            [ids[0]],
            "the first run took too long"
        );
        assert_eq!(
            (asr.most(), voices.most()),
            (1, 1),
            "the next run never loads its models beside the expired one's"
        );
        assert_eq!(m.get(ids[0]).unwrap().meeting.status, MeetingStatus::Failed);
        assert_eq!(m.get(ids[1]).unwrap().meeting.status, MeetingStatus::Ready);
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);
    }

    /// t7-grace-overlap (CoS ruling): the stop starts the pipeline at once; only the summary waits
    /// out the notes grace, right before it reads the notes. A notepad save landing 9 s after the
    /// stop (inside the grace) is still in the notes the summary reads.
    #[test]
    fn a_save_9_s_after_the_stop_is_in_the_notes_the_summary_reads() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. Release").unwrap();
        m.stop().unwrap();
        let (clock, m2) = (h.clock.clone(), m.clone());
        *fakes.during_wait.lock().unwrap() = Some(Box::new(move || {
            clock.set(clock.now() + chrono::Duration::seconds(9));
            m2.save_notes(id, "1. Release\n2. The last words").unwrap();
        }));
        h.run_deferred();
        assert_eq!(
            *fakes.waits.lock().unwrap(),
            [(NOTES_GRACE + SUMMARY_MARGIN).to_std().unwrap()],
            "the summary waits out the whole grace: nothing moved the clock before it"
        );
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, "1. Release\n2. The last words");
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
    }

    /// Decision 103 (second addendum): the summary never reads the notes before NOTES_GRACE (and
    /// its margin) has passed since the stop, however long transcription takes; it waits only for
    /// what is left of it.
    #[test]
    fn the_notes_are_never_read_before_the_grace_has_passed() {
        for (asr, wait) in [(0, 12), (5, 7), (30, 0)] {
            let h = Harness::new();
            let fakes = Arc::new(Fakes::default());
            *fakes.clock.lock().unwrap() = Some(h.clock.clone());
            *fakes.asr_secs.lock().unwrap() = asr;
            let m = open_with_pipeline(&h, &fakes);
            m.start(None).unwrap();
            m.stop().unwrap();
            let stopped = h.clock.now();
            h.run_deferred();
            assert_eq!(
                *fakes.waits.lock().unwrap(),
                [std::time::Duration::from_secs(wait)],
                "transcription took {asr} s"
            );
            let read = fakes.read_at.lock().unwrap().clone();
            assert_eq!(read.len(), 1);
            assert!(
                read[0] - stopped >= NOTES_GRACE + SUMMARY_MARGIN,
                "transcription took {asr} s: notes read {} s after the stop",
                (read[0] - stopped).num_seconds()
            );
        }
    }

    /// t7-grace-overlap: the grace is no longer than before. A save after it is refused, as today,
    /// and the summary reads the notes as they were.
    #[test]
    fn a_save_after_the_grace_is_still_refused() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. Release").unwrap();
        m.stop().unwrap();
        let refused = Arc::new(Mutex::new(None));
        let (clock, m2, r) = (h.clock.clone(), m.clone(), refused.clone());
        *fakes.during_wait.lock().unwrap() = Some(Box::new(move || {
            clock.set(clock.now() + NOTES_GRACE + chrono::Duration::seconds(1));
            *r.lock().unwrap() = Some(m2.save_notes(id, "1. Release\n2. Too late").is_err());
        }));
        h.run_deferred();
        assert_eq!(
            *refused.lock().unwrap(),
            Some(true),
            "a save 11 s after the stop is refused"
        );
        assert_eq!(fakes.asked.lock().unwrap()[0].0, "1. Release");
    }

    /// t7-grace-overlap: transcription and diarization start at the stop (no delay before the run),
    /// before the grace ends; the notes wait comes after them, right before the summary.
    #[test]
    fn transcription_and_diarization_start_before_the_grace_ends() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        m.start(None).unwrap();
        m.stop().unwrap();
        assert_eq!(
            h.run_deferred(),
            [std::time::Duration::ZERO],
            "the run starts at the stop"
        );
        assert_eq!(*fakes.timeline.lock().unwrap(), ["asr", "voices", "wait"]);
        assert_eq!(*fakes.order.lock().unwrap(), ["ready", "summary"]);
    }

    /// The full pipeline's real stop-to-`SummaryReady` time on the 31-minute meeting
    /// (t7-grace-overlap, CoS: the morning report's true number). Not a unit test: it needs the
    /// speech, diarization and meeting models and the audio `app/ai/scripts/make-meeting-audio.py`
    /// writes, and runs by hand under locks/model:
    /// `WHISPER_MEETING_AUDIO=<dir> cargo test -p whisper-core --lib full_pipeline_timing -- --ignored --nocapture`.
    /// The meeting is recorded (a tone), its notes and flags are set as the eval meetings have them,
    /// and the 31-minute tracks are copied over its audio before the clock starts. From there it is
    /// the app's pipeline: the run starts at the stop, Parakeet and the diarizer load and run, and the
    /// notes wait is the real one (what's left of the grace, on the wall clock). The meeting model is
    /// started before the stop: the app loads it at the stop, alongside transcription (4-9 s), so its
    /// load is not on this path. Summaries run at the recorded temperature (unset: 0.8, arm A).
    #[cfg(windows)]
    #[test]
    #[ignore = "needs the models and the 31-minute audio; run by hand under locks/model"]
    fn full_pipeline_timing() {
        use std::time::{Duration, Instant};
        use whisper_ai::llm::{ChildHandle, Queue, Roles, Server, Spawner};

        struct Child(std::process::Child);
        impl ChildHandle for Child {
            fn pid(&self) -> u32 {
                self.0.id()
            }
            fn kill(&mut self) -> anyhow::Result<()> {
                self.0.kill()?;
                self.0.wait()?;
                Ok(())
            }
            fn exited(&mut self) -> Option<i32> {
                self.0
                    .try_wait()
                    .ok()
                    .flatten()
                    .map(|s| s.code().unwrap_or(-1))
            }
        }
        /// As summary_models: llama-server's host-RAM prompt cache off, so the request is cold.
        struct Plain;
        impl Spawner for Plain {
            fn spawn(
                &self,
                mut cmd: std::process::Command,
            ) -> anyhow::Result<Box<dyn ChildHandle>> {
                cmd.args(["--cache-ram", "0"]);
                Ok(Box::new(Child(cmd.spawn()?)))
            }
        }
        #[derive(Clone)]
        struct Marks(Arc<std::sync::OnceLock<Instant>>, Arc<Mutex<Vec<String>>>);
        impl Marks {
            fn mark(&self, what: &str) {
                let at = self.0.get().map_or(0.0, |t0| t0.elapsed().as_secs_f32());
                let line = format!("{at:7.1} s  {what}");
                eprintln!("{line}");
                self.1.lock().unwrap().push(line);
            }
        }
        struct TimedAsr(Box<dyn pipeline::Asr>, Marks);
        impl pipeline::Asr for TimedAsr {
            fn transcribe(
                &self,
                audio: &pipeline::Audio,
            ) -> anyhow::Result<(Vec<whisper_ai::meeting::asr::Segment>, u64)> {
                self.1.mark("transcribing");
                let done = self.0.transcribe(audio);
                self.1.mark("transcribed");
                done
            }
        }

        let dir = std::path::PathBuf::from(
            std::env::var_os("WHISPER_MEETING_AUDIO")
                .expect("WHISPER_MEETING_AUDIO: the audio folder"),
        );
        let info: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("meeting.json")).unwrap())
                .unwrap();
        let marks = Marks(Default::default(), Default::default());

        let r = Roles::load().unwrap().meeting;
        let loading = Instant::now();
        let server = Server::start(&r, &whisper_ai::models::models_dir(), &Plain).unwrap();
        while !server.ready() {
            if let Some(why) = server.failed() {
                panic!("llama-server failed to load: {why}");
            }
            assert!(
                loading.elapsed() < Duration::from_secs(180),
                "llama-server not ready"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        eprintln!(
            "meeting model loaded in {:.1} s (before the stop)",
            loading.elapsed().as_secs_f32()
        );
        let queue = Arc::new(Queue::from_recorded(server.url(), &r));

        let app = pipeline::app_steps();
        let (asr, voices, replace) = (app.asr, app.voices, app.replace);
        let (ma, mv, mr, ms, mw) = (
            marks.clone(),
            marks.clone(),
            marks.clone(),
            marks.clone(),
            marks.clone(),
        );
        let grace = (NOTES_GRACE + SUMMARY_MARGIN).to_std().unwrap();
        let steps = pipeline::Steps {
            asr: Box::new(move || {
                ma.mark("loading the speech model");
                let a = asr()?;
                Ok(Box::new(TimedAsr(a, ma.clone())) as Box<dyn pipeline::Asr>)
            }),
            voices: Box::new(move || {
                mv.mark("loading the diarizer; diarizing and naming");
                voices()
            }),
            replace,
            model_ready: Box::new(move || {
                mr.mark("meeting model ready (started before the stop)");
                Ok(())
            }),
            summarize: Box::new(move |input| {
                ms.mark(&format!(
                    "summary request ({} lines, {} flags, {} chars of notes)",
                    input.named.len(),
                    input.flags.len(),
                    input.notes.len()
                ));
                let settings = whisper_ai::meeting::summary::Settings::recorded()?;
                let summary = whisper_ai::meeting::summary::finish_with(
                    &*queue,
                    input.meeting_id,
                    &[],
                    input.notes,
                    input.flags,
                    input.named,
                    &settings,
                )?;
                ms.mark(&format!("summary back ({} chars)", summary.markdown.len()));
                Ok(summary.markdown)
            }),
            skip_short: true,
            ran_on: Box::new(|_| None),
            sleep: Box::new(move |_| {
                let left = grace.saturating_sub(mw.0.get().unwrap().elapsed());
                mw.mark(&format!(
                    "notes wait: {:.1} s of the grace left",
                    left.as_secs_f32()
                ));
                std::thread::sleep(left);
            }),
        };

        let h = Harness::new();
        let m = Arc::new(h.open());
        m.set_user_name(info["user"].as_str().unwrap()).unwrap();
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        let started = h.clock.now();
        let id = m.start(None).unwrap();
        m.save_notes(id, info["notes"].as_str().unwrap()).unwrap();
        for f in info["flags_ms"].as_array().unwrap() {
            h.clock
                .set(started + chrono::Duration::milliseconds(f.as_i64().unwrap()));
            m.flag().unwrap();
        }
        h.clock
            .set(started + chrono::Duration::milliseconds(info["length_ms"].as_i64().unwrap()));
        m.stop().unwrap();
        let (mic, call) = session::wav_paths(&h.audio(id));
        std::fs::copy(dir.join("mic.wav"), &mic).unwrap();
        std::fs::copy(dir.join("call.wav"), &call).unwrap();

        marks.0.set(Instant::now()).unwrap();
        marks.mark("stop");
        h.run_deferred();
        let total = marks.0.get().unwrap().elapsed();
        marks.mark("SummaryReady");

        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert!(h.events().contains(&MeetingEvent::SummaryReady { id }));
        let report = format!(
            "full pipeline, {:.1}-minute meeting: stop to SummaryReady {:.1} s\n{}\n",
            info["length_ms"].as_f64().unwrap() / 60_000.0,
            total.as_secs_f32(),
            marks.1.lock().unwrap().join("\n")
        );
        eprintln!("{report}");
        std::fs::write(dir.join("timing.txt"), report).unwrap();
        std::fs::write(dir.join("summary.md"), &d.summary).unwrap();
        std::fs::write(dir.join("transcript.md"), &d.transcript).unwrap();
        drop(server);
    }

    /// t7-9: a meeting started and stopped gets its notes: the transcript (merged, corrected, named),
    /// its speakers and segments, and the summary; the audio is deleted and the meeting model let go.
    #[test]
    fn a_stopped_meeting_gets_its_transcript_and_summary() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.save_notes(id, "1. Release").unwrap();
        m.flag().unwrap();
        m.stop().unwrap();
        h.run_deferred();

        let heard = fakes.heard.lock().unwrap().clone();
        assert_eq!(
            heard,
            vec![(3_200, 3_200)],
            "both recorded tracks were read"
        );
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert_eq!(d.summary, "## Summary\n\n- The build is green.");
        assert_eq!(
            d.transcript,
            "# Transcript\n\n[00:01] **Speaker 1**: Hi, the Tauri build is green.\n\
             [00:04] **Sam**: Thanks, see you Friday.\n"
        );
        let labels: Vec<_> = d
            .speakers
            .iter()
            .map(|s| (s.label.as_str(), s.name.as_str(), s.source.as_str()))
            .collect();
        assert_eq!(
            labels,
            [("S1", "Speaker 1", "unknown"), ("S2", "Sam", "user")]
        );
        let segs: Vec<_> = d
            .segments
            .iter()
            .map(|s| (s.label.as_str(), s.start_ms, s.text.as_str()))
            .collect();
        assert_eq!(
            segs,
            [
                ("S1", 1_000, "Hi, the Tauri build is green."),
                ("S2", 4_000, "Thanks, see you Friday.")
            ]
        );
        assert_eq!(d.dropped_frames, 3);
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(
            asked,
            vec![(
                "1. Release".to_string(),
                1,
                vec![
                    "Speaker 1: Hi, the Tauri build is green.".to_string(),
                    "Sam: Thanks, see you Friday.".to_string()
                ]
            )],
            "the summary reads the corrected, named transcript, the notes and the flag"
        );
        assert!(!h.audio(id).exists(), "the audio is deleted");
        assert!(h.events().contains(&MeetingEvent::SummaryReady { id }));
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "work mode is let go");
        assert!(!h.host.loaded().1, "the meeting model is unloaded");
    }

    /// t7-9: no transcript (the speech model missing) fails the summary, keeps the audio, and a retry
    /// once the model is there writes the notes.
    #[test]
    fn a_transcription_failure_is_retryable_and_keeps_the_audio() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.asr_fails.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Failed);
        assert!(
            h.events().iter().any(|e| matches!(e,
                MeetingEvent::SummaryFailed { id: i, message }
                    if *i == id && message.contains("speech model file missing"))),
            "{:?}",
            h.events()
        );
        assert!(h.audio(id).exists(), "the audio is kept for the retry");
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);

        fakes.asr_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert!(d.transcript.contains("**Sam**: Thanks, see you Friday."));
    }

    /// t7-9, d170: a summary that fails keeps the transcript and the audio; once the audio's 30 days
    /// are up it goes, and the retry summarizes the stored transcript instead of failing for want of
    /// audio.
    #[test]
    fn a_retry_after_a_failed_summary_summarizes_the_stored_transcript() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.summary_fails.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Failed);
        assert!(
            d.transcript.contains("Tauri build"),
            "the transcript is kept"
        );
        assert!(h.audio(id).exists(), "the audio is kept for the retry");
        // d176: the sweep runs on a database this start didn't create.
        let m = open_with_pipeline(&h, &fakes);
        h.advance(30 * DAY);
        assert_eq!(m.sweep_audio().unwrap(), vec![id]);
        assert!(!h.audio(id).exists());

        fakes.summary_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert_eq!(
            fakes.heard.lock().unwrap().len(),
            1,
            "no second transcription"
        );
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(asked[1].2, asked[0].2, "the same named transcript");
        assert!(d.transcript.contains("**Sam**: Thanks, see you Friday."));
        assert!(!h.audio(id).exists(), "deleted once the summary is saved");
    }

    /// VB TV-M1 (CoS: belt and braces): a transcript whose segments are missing (a meeting saved before
    /// the segments came first) is not taken as made: the retry transcribes the kept audio again.
    #[test]
    fn a_retry_with_a_transcript_but_no_segments_transcribes_again() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.summary_fails.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Failed);
        assert!(d.transcript.contains("Tauri build"));
        m.db().exec_for_test("DELETE FROM segments;");

        fakes.summary_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert_eq!(fakes.heard.lock().unwrap().len(), 2, "transcribed again");
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 2, "the model summarized the retry too");
        assert_eq!(asked[1].2, asked[0].2, "the same named transcript");
        assert!(!d.segments.is_empty());
        assert!(!h.audio(id).exists(), "deleted once the summary is saved");
    }

    /// VB TV-M1: when the transcript's segments couldn't be saved, the retry transcribes the kept
    /// audio again instead of summarizing a transcript with no segments (and then deleting the
    /// audio).
    #[test]
    fn a_retry_after_the_segments_couldnt_be_saved_transcribes_again() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        m.db().exec_for_test(
            "CREATE TRIGGER no_segments BEFORE INSERT ON segments
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        );
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert!(h.audio(id).exists(), "kept after the failed save");

        m.db().exec_for_test("DROP TRIGGER no_segments;");
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert_eq!(fakes.heard.lock().unwrap().len(), 2, "transcribed again");
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 2, "the model summarized the retry too");
        assert_eq!(asked[1].2, asked[0].2, "the same named transcript");
        assert!(!d.segments.is_empty());
        assert!(!h.audio(id).exists(), "deleted once the summary is saved");
    }

    /// t7-9: with work mode off the notes wait; the next On writes them.
    #[test]
    fn work_mode_off_holds_the_notes_until_on() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.work_mode_changed(false).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert!(fakes.heard.lock().unwrap().is_empty());
        assert!(h.events().contains(&MeetingEvent::SummaryWaiting { id }));
        m.work_mode_changed(true).unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
    }

    /// t7-9 (CoS ruling): the notes are made after the stop, so a summary may run for twice the
    /// recording, at least the floor and at most `SUMMARY_TIMEOUT_CAP`.
    #[test]
    fn the_summary_timeout_scales_with_the_recording() {
        use chrono::TimeDelta as D;
        let floor = D::minutes(15);
        assert_eq!(summary_timeout(floor, None), floor);
        assert_eq!(summary_timeout(floor, Some(D::minutes(3))), floor);
        assert_eq!(
            summary_timeout(floor, Some(D::minutes(50))),
            D::minutes(100)
        );
        assert_eq!(summary_timeout(floor, Some(D::hours(5))), D::hours(3));
    }

    /// t7-9: an hour's meeting still being transcribed at 16 minutes isn't failed; at 2 hours it is.
    #[test]
    fn a_long_meetings_summary_is_not_expired_while_it_works() {
        let h = Harness::new();
        let m = h.open();
        m.set_summarizer(|_| {});
        let id = m.start(None).unwrap();
        h.advance(3600);
        m.stop().unwrap();
        h.advance(16 * 60);
        assert!(m
            .expire_stuck_summaries(SUMMARY_TIMEOUT)
            .unwrap()
            .is_empty());
        h.advance(105 * 60);
        assert_eq!(m.expire_stuck_summaries(SUMMARY_TIMEOUT).unwrap(), vec![id]);
    }

    /// vc-t7-9-M1: the summary is asked of the meeting model only once it is ready; a model that
    /// never gets ready fails the summary (retryable), and the retry waits for it again.
    #[test]
    fn the_summary_waits_for_the_meeting_model() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.model_fails.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(*fakes.order.lock().unwrap(), ["ready"], "no summary asked");
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert!(h.events().iter().any(|e| matches!(e,
            MeetingEvent::SummaryFailed { id: i, message }
                if *i == id && message.contains("didn't get ready"))));
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0);

        fakes.model_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        assert_eq!(*fakes.order.lock().unwrap(), ["ready", "ready", "summary"]);
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
    }

    /// vc-t7-9-M2: a panic in the pipeline fails the meeting at once (retryable, audio kept), lets
    /// work mode go and unloads the meeting model, instead of holding them until the expiry.
    #[test]
    fn a_panic_fails_the_meeting_and_lets_the_model_go() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.summary_panics.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        assert!(h.events().iter().any(|e| matches!(e,
            MeetingEvent::SummaryFailed { id: i, .. } if *i == id)));
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "work mode is let go");
        assert!(!h.host.loaded().1, "the meeting model is unloaded");
        assert!(h.audio(id).exists(), "the audio is kept for the retry");

        fakes.summary_panics.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
    }

    /// Decision 78 (d): the meeting keeps which mic it recorded, and that it stood in for the one
    /// picked in Settings, so the meeting and its notepad can say so.
    #[test]
    fn a_meeting_keeps_the_mic_it_recorded_and_whether_it_stood_in() {
        let h = Harness::new();
        let m = h.open();
        *h.info.lock().unwrap() = session::CaptureInfo {
            source: CaptureSource::Browser,
            echo_cancelled: true,
            mic: true,
            mic_name: Some("Microphone (Realtek(R) Audio)".into()),
            mic_fallback: true,
            mic_blocked: false,
        };
        let id = m.start(Some(7)).unwrap();
        let d = m.get(id).unwrap();
        assert_eq!(d.mic_name.as_deref(), Some("Microphone (Realtek(R) Audio)"));
        assert!(d.mic_fallback);
        m.stop().unwrap();
        let d = m.get(id).unwrap();
        assert!(d.mic_fallback, "kept after the stop");
    }

    /// M2 (the orchestrator's live #11 meeting): with no name set in Meetings settings, the
    /// user's own mic is "You", not the Windows account name; a name the user set wins.
    #[test]
    fn with_no_name_set_the_users_mic_is_you() {
        let h = Harness::new();
        let m = h.open();
        assert_eq!(m.user_name().unwrap(), "You");
        m.set_user_name("Sam").unwrap();
        assert_eq!(m.user_name().unwrap(), "Sam");
    }

    /// M2: a meeting saved before this fix labelled the user's mic with the Windows account name.
    /// While the user has set no name, it shows as "You" (nothing stored is rewritten); other
    /// speakers, and a user who set a name, are shown as stored.
    #[test]
    fn a_saved_meeting_shows_the_windows_account_as_you() {
        let row = |label: &str, name: &str, source: &str| SpeakerRow {
            label: label.into(),
            name: name.into(),
            source: source.into(),
        };
        let rows = vec![
            row("S0", "great", "user"),
            row("S1", "great", "voice"),
            row("S2", "Priya", "voice"),
        ];
        let names = |r: Vec<SpeakerRow>| r.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(
            names(Meetings::shown_speakers(rows.clone(), None, Some("GREAT"))),
            ["You", "great", "Priya"],
            "only the user's own mic row, matched as Windows does (case-insensitive)"
        );
        assert_eq!(
            names(Meetings::shown_speakers(
                rows.clone(),
                Some("Sam"),
                Some("great")
            )),
            ["great", "great", "Priya"],
            "a name the user set: shown as stored"
        );
        assert_eq!(
            names(Meetings::shown_speakers(rows, None, None)),
            ["great", "great", "Priya"]
        );
    }

    /// M2: the meeting view gets the shown names (through `get`).
    #[test]
    fn get_shows_the_windows_account_as_you() {
        let Some(windows) = windows_user() else {
            return;
        };
        let h = Harness::new();
        let m = h.open();
        let id = m.start(None).unwrap();
        m.set_speaker(id, "S0", &windows, NameSource::User, None)
            .unwrap();
        assert_eq!(m.get(id).unwrap().speakers[0].name, "You");
        m.set_user_name("Sam").unwrap();
        assert_eq!(m.get(id).unwrap().speakers[0].name, windows);
    }

    /// M1(a), the live #11 meeting: a meeting under 20 words or 3 lines of speech (decision 93)
    /// gets its summary from code. The model is neither waited for nor asked, and the summary says
    /// the meeting was too short, with what was said.
    #[test]
    fn a_meeting_too_short_to_summarise_never_asks_the_model() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = Arc::new(h.open());
        let mut steps = fake_steps(&fakes);
        steps.skip_short = true;
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        let id = m.start(None).unwrap();
        m.flag().unwrap();
        m.stop().unwrap();
        h.run_deferred();

        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert!(
            d.summary.contains("Too short to summarise"),
            "{}",
            d.summary
        );
        assert!(
            d.summary.contains("Thanks, see you Friday."),
            "{}",
            d.summary
        );
        assert!(
            fakes.order.lock().unwrap().is_empty(),
            "no model wait, no model call"
        );
    }

    /// VB LF-L1: an old meeting's stored transcript names the user by the Windows account; while
    /// that row shows as "You", so does the transcript text, so its lines still find their speaker
    /// (and stay renamable). A voice that only shares the name keeps it.
    #[test]
    fn the_transcript_text_follows_the_shown_names() {
        let row = |label: &str, name: &str, source: &str| SpeakerRow {
            label: label.into(),
            name: name.into(),
            source: source.into(),
        };
        let stored = vec![row("S0", "great", "user"), row("S1", "Priya", "voice")];
        let shown = Meetings::shown_speakers(stored.clone(), None, Some("great"));
        let md = "# Transcript\n\n[00:02] **great**: Yeah.\n[00:05] **Priya**: Hi.\n";
        assert_eq!(
            Meetings::shown_transcript(md, &stored, &shown),
            "# Transcript\n\n[00:02] **You**: Yeah.\n[00:05] **Priya**: Hi.\n"
        );
        let shared = vec![row("S0", "great", "user"), row("S1", "great", "voice")];
        let shown = Meetings::shown_speakers(shared.clone(), None, Some("great"));
        assert_eq!(Meetings::shown_transcript(md, &shared, &shown), md);
    }

    /// VB (pre-existing, CoS ruling): renaming a speaker renames them in that meeting's transcript
    /// text too, so a meeting read from its text (no stored segments) keeps the line's speaker.
    /// Only that meeting's file changes, and a name another speaker keeps is left alone.
    #[test]
    fn a_rename_reaches_that_meetings_transcript_text() {
        let h = Harness::new();
        let m = h.open();
        let write = |id: i64, text: &str| {
            files::write_atomic(&m.folder_of(id).unwrap().join(files::TRANSCRIPT), text).unwrap()
        };
        let read = |id: i64| {
            files::read_or_empty(&m.folder_of(id).unwrap().join(files::TRANSCRIPT)).unwrap()
        };
        let text = "# Transcript\n\n[00:01] **Speaker 1**: Hi.\n[00:04] **Sam**: Bye.\n";
        let a = m.start(None).unwrap();
        m.stop().unwrap();
        let b = m.start(None).unwrap();
        m.stop().unwrap();
        for id in [a, b] {
            write(id, text);
            m.set_speaker(id, "S1", "Speaker 1", NameSource::Unknown, None)
                .unwrap();
            m.set_speaker(id, "S2", "Sam", NameSource::User, None)
                .unwrap();
        }
        m.rename_speaker(a, "S1", "Priya").unwrap();
        assert_eq!(read(a), text.replace("**Speaker 1**:", "**Priya**:"));
        assert_eq!(read(b), text, "another meeting's file is never touched");
        assert!(!m.folder_of(a).unwrap().join("transcript.md.tmp").exists());

        // Two speakers with one name: the text can't tell their lines apart, so it stays.
        m.set_speaker(b, "S3", "Sam", NameSource::Voice, None)
            .unwrap();
        m.rename_speaker(b, "S2", "Alex").unwrap();
        assert_eq!(read(b), text);
    }

    // ---- d197: no command waits on whisper.db on the main thread.

    /// d200: a portable copy's meetings resolve to its portable folder: the database they share
    /// with the rest of the app, and each meeting's audio. This PC's Whisper folder gets nothing.
    #[test]
    fn a_portable_copys_meetings_resolve_to_its_portable_folder() {
        let root = tempfile::tempdir().unwrap();
        let portable = root.path().join("Data");
        let installed = root.path().join("installed");
        let data = crate::store::user_data_dir_from(Some(portable.as_path()), || installed.clone());
        drop(crate::store::db::Db::open(&portable, &root.path().join("docs")).unwrap());
        assert!(
            db_file(&data).is_file(),
            "not the store's file: {}",
            db_file(&data).display()
        );
        assert!(db_file(&data).starts_with(&portable));
        assert!(files::audio_dir(&data, 7).starts_with(&portable));
        assert!(!installed.exists());
    }

    /// d197 (VC's point 3): a work-mode change returns at once to the thread that changed work
    /// mode, while the meetings' change waits (here for a held lock, as for a busy database), and
    /// the changes are applied in the order they came.
    #[test]
    fn work_mode_changes_reach_the_meetings_on_their_own_thread_in_order() {
        let busy = Arc::new(Mutex::new(()));
        let held = busy.lock().unwrap();
        let (seen_tx, seen) = std::sync::mpsc::channel();
        let wait = busy.clone();
        let seen_tx = Mutex::new(seen_tx);
        let relay = WorkModeRelay::new(move |on| {
            drop(wait.lock().unwrap());
            let _ = seen_tx
                .lock()
                .unwrap()
                .send((on, std::thread::current().id()));
        });
        let (returned_tx, returned) = std::sync::mpsc::channel();
        // Left waiting if it applies on this thread (the RED state): the timeout fails the test.
        std::thread::spawn(move || {
            relay.changed(false);
            relay.changed(true);
            relay.changed(false);
            let _ = returned_tx.send(std::thread::current().id());
            // Kept, so its thread keeps going until the lock is let go.
            std::thread::sleep(std::time::Duration::from_secs(5));
            drop(relay);
        });
        let changer = returned
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the change waited for the meetings");
        drop(held);
        let order: Vec<_> = (0..3)
            .map(|_| {
                seen.recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap()
            })
            .collect();
        assert_eq!(
            order.iter().map(|(on, _)| *on).collect::<Vec<_>>(),
            vec![false, true, false]
        );
        assert!(
            order.iter().all(|(_, t)| *t != changer),
            "applied on the changer's thread"
        );
    }

    /// d197: a write holding the meeting database doesn't hold up the Meetings list, a meeting's
    /// view or the meeting settings' reads: they read on their own connection, and the list
    /// doesn't wait for the summaries lock a waiting write holds.
    #[test]
    fn reads_do_not_wait_for_a_write_holding_the_database() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let m = &m;
        let held = m.db().hold_writer();
        std::thread::scope(|s| {
            // A rename waits for the database, holding the summaries lock (vc-t17-del-L2).
            s.spawn(|| m.rename(id, "Later"));
            std::thread::sleep(std::time::Duration::from_millis(200));
            let (sent, got) = std::sync::mpsc::channel();
            s.spawn(move || {
                let listed = m.list().map(|l| l.len());
                let opened = m.get(id).map(|d| d.meeting.id);
                let settings = (m.user_name(), m.keep_audio());
                let _ = sent.send(format!("{listed:?} {opened:?} {settings:?}"));
            });
            let read = got.recv_timeout(std::time::Duration::from_secs(2));
            drop(held);
            let read = read.expect("the reads waited for the held database");
            assert_eq!(read, format!("Ok(1) Ok({id}) (Ok(\"You\"), Ok(true))"));
        });
    }

    /// d197: a change whose write finally fails tells the user what wasn't saved, once; a
    /// refusal is only returned.
    #[test]
    fn a_rename_whose_write_fails_tells_the_user_what_was_not_saved() {
        use crate::ipc::meeting::RENAME_LOST;
        use crate::ipc::offmain::{settle, Failed};
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        m.db()
            .hold_writer()
            .pragma_update(None, "query_only", true)
            .unwrap();
        let mut told = Vec::new();
        let r = settle(
            Some(RENAME_LOST),
            Ok(m.rename(id, "Later")),
            |lost, cause| told.push(format!("{lost}: {cause:#}")),
        );
        assert!(matches!(r, Err(Failed::NotSaved { .. })), "{r:?}");
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].starts_with("The meeting name wasn't saved: "),
            "{told:?}"
        );
        let r = settle(Some(RENAME_LOST), Ok(m.rename(id, "  ")), |_, _| {
            panic!("a refusal told the user")
        });
        assert!(matches!(r, Err(Failed::Refused(_))), "{r:?}");
    }

    // ---- vc-hunt-H5 (ruling d171): deleting a meeting. Temp folders and a fake Recycle Bin only.

    /// A finished meeting with notes, a transcript, a summary, a flag, one speaker whose voice
    /// sample is `emb`, and its audio kept: everything a delete must clear.
    fn finished_meeting(h: &Harness, m: &Meetings, emb: &[f32]) -> i64 {
        m.set_keep_audio(true).unwrap();
        let id = m.start(None).unwrap();
        m.save_notes(id, "- budget").unwrap();
        m.flag().unwrap();
        let job = stop_for_summary(h, m);
        m.set_speaker(id, "S1", "Speaker 1", NameSource::Unknown, Some(emb))
            .unwrap();
        let segs = [Segment {
            label: "S1".into(),
            start_ms: 0,
            end_ms: 900,
            text: "Hi".into(),
        }];
        let transcript = "# Transcript\n[0:00] **Speaker 1**: Hi";
        m.finish(job, transcript, &segs, Ok("## Summary".into()))
            .unwrap();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Ready);
        h.advance(60);
        id
    }

    /// vc-hunt-H5: a deleted meeting's audio, transcript, summary and rows are gone for good, its
    /// notes are in the Recycle Bin, and its folders, left empty, are gone too.
    #[test]
    fn delete_meeting_removes_its_files_and_rows_and_recycles_its_notes() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        let notes = folder.join(files::NOTES);
        assert!(folder.join(files::TRANSCRIPT).exists());
        assert!(h.audio(id).join("mic.wav").exists());
        assert_eq!(m.delete_meeting(id).unwrap(), None, "nothing kept");
        assert_eq!(*h.recycled.lock().unwrap(), vec![notes]);
        let binned = h.dir.path().join("bin").join("0");
        assert_eq!(std::fs::read_to_string(binned).unwrap(), "- budget");
        assert!(!folder.exists(), "its folder, left empty, is gone");
        assert!(!h.audio(id).exists(), "its audio is gone");
        assert!(m.get(id).is_err());
        assert!(m.list().unwrap().is_empty());
        assert!(m.db().speakers(id).unwrap().is_empty());
        assert!(m.db().segments(id).unwrap().is_empty());
        assert!(m.db().flags(id).unwrap().is_empty());
        assert!(m.db().queued().unwrap().is_empty());
        let again = m.delete_meeting(id).unwrap_err().to_string();
        assert!(again.contains("no meeting"), "{again}");
    }

    /// vc-t17-del-L2: while a meeting is being deleted nothing else writes to it. A notes edit, a
    /// rename and a speaker's rename mid-delete are refused, so no file, title or voice of
    /// it is left once it's gone.
    #[test]
    fn a_meeting_being_deleted_takes_no_other_writes() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        let tried = Arc::new(Mutex::new(Vec::new()));
        let (m2, seen) = (m.clone(), tried.clone());
        *h.in_bin.lock().unwrap() = Some(Box::new(move || {
            let mut seen = seen.lock().unwrap();
            seen.push(m2.set_notes(id, "- late").map_err(|e| e.to_string()));
            seen.push(m2.rename(id, "Late title").map_err(|e| e.to_string()));
            seen.push(
                m2.rename_speaker(id, "S1", "Late Name")
                    .map_err(|e| e.to_string()),
            );
        }));
        let deleted = m.delete_meeting(id);
        h.in_bin.lock().unwrap().take();
        deleted.unwrap();
        let tried = tried.lock().unwrap();
        assert_eq!(tried.len(), 3, "each write came mid-delete");
        for t in tried.iter() {
            let e = t.as_ref().unwrap_err();
            assert!(e.contains("being deleted"), "{e}");
        }
        assert!(
            !folder.join(files::NOTES).exists(),
            "no notes written after the delete took them"
        );
        assert!(!folder.exists(), "its folder, left empty, is gone");
        assert!(m.get(id).is_err());
        let voices = m.db().voices().unwrap();
        assert!(
            voices.iter().all(|(name, _)| name != "Late Name"),
            "no voice taught mid-delete"
        );
    }

    /// vc-hunt-H5: deleting one meeting leaves every other meeting's files, audio and rows.
    /// d279: deleting a meeting takes the pre-update copy of the database with it.
    #[test]
    fn deleting_a_meeting_removes_the_database_copy() {
        let h = Harness::new();
        let m = h.open();
        let gone = finished_meeting(&h, &m, &[0.1, 0.2]);
        let copy =
            crate::store::migrations::backup_of(&h.dir.path().join("data").join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        m.delete_meeting(gone).unwrap();
        assert!(!copy.exists());
    }

    #[test]
    fn delete_meeting_keeps_other_meetings() {
        let h = Harness::new();
        let m = h.open();
        let gone = finished_meeting(&h, &m, &[0.1, 0.2]);
        let kept = finished_meeting(&h, &m, &[0.3, 0.4]);
        let before = m.get(kept).unwrap();
        let folder = m.folder_of(kept).unwrap();
        m.delete_meeting(gone).unwrap();
        assert_eq!(m.get(kept).unwrap(), before);
        for name in [files::NOTES, files::TRANSCRIPT, files::SUMMARY] {
            assert!(folder.join(name).exists(), "{name} kept");
        }
        assert!(h.audio(kept).join("mic.wav").exists());
        assert!(h.audio(kept).join("call.wav").exists());
        assert_eq!(m.db().flags(kept).unwrap().len(), 1);
        let left: Vec<i64> = m.list().unwrap().iter().map(|r| r.id).collect();
        assert_eq!(left, vec![kept]);
    }

    /// vc-hunt-H5 (d171): only the files Whisper made for the meeting are deleted; anything else in
    /// its folders stays, and so do the folders.
    #[test]
    fn delete_meeting_leaves_other_files_and_their_folders() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        let slides = folder.join("slides.pdf");
        std::fs::write(&slides, "mine").unwrap();
        // A pending-delete audio folder a crash left (d176) goes with the audio (`remove_audio`).
        let pending = files::audio_pending(&h.dir.path().join("data"), id);
        std::fs::create_dir_all(&pending).unwrap();
        std::fs::write(pending.join("mic.wav"), "old").unwrap();
        // A crash mid-save leaves Whisper's own temporary file: that goes too.
        let half = folder.join("transcript.md.tmp");
        std::fs::write(&half, "half a save").unwrap();
        m.delete_meeting(id).unwrap();
        assert_eq!(std::fs::read_to_string(&slides).unwrap(), "mine");
        assert!(!pending.exists(), "the pending-delete audio is gone");
        assert!(!h.audio(id).exists(), "the audio folder is gone");
        for name in [files::NOTES, files::TRANSCRIPT, files::SUMMARY] {
            assert!(!folder.join(name).exists(), "{name} deleted");
        }
        assert!(!half.exists());
        assert!(!h.audio(id).join("mic.wav").exists());
        assert!(!h.audio(id).join("call.wav").exists());
        assert!(m.get(id).is_err());
    }

    /// vc-hunt-H5 (d171): a deleted meeting's voice data goes with it, including a remembered voice
    /// it alone taught. A voice another meeting taught keeps that meeting's data: if the deleted
    /// meeting taught it last, it falls back to the other meeting's sample.
    #[test]
    fn delete_meeting_forgets_only_the_voice_data_it_taught() {
        let h = Harness::new();
        let m = h.open();
        let gone = finished_meeting(&h, &m, &[0.1, 0.2]);
        let kept = finished_meeting(&h, &m, &[0.3, 0.4]);
        let speaker = |id: i64, label: &str, emb: &[f32]| {
            m.set_speaker(id, label, label, NameSource::Unknown, Some(emb))
                .unwrap()
        };
        speaker(gone, "S2", &[0.11, 0.21]);
        speaker(gone, "S3", &[0.12, 0.22]);
        speaker(kept, "S2", &[0.31, 0.41]);
        speaker(kept, "S3", &[0.32, 0.42]);
        // Taught by `gone` alone, twice over: renamed, then renamed again.
        m.rename_speaker(gone, "S1", "Priya").unwrap();
        m.rename_speaker(gone, "S1", "Pia").unwrap();
        // Taught by both, `kept` last.
        m.rename_speaker(gone, "S2", "Sam").unwrap();
        m.rename_speaker(kept, "S2", "Sam").unwrap();
        // Taught by both, `gone` last.
        m.rename_speaker(kept, "S3", "Kim").unwrap();
        m.rename_speaker(gone, "S3", "Kim").unwrap();
        // Taught by `kept` alone.
        m.rename_speaker(kept, "S1", "Ada").unwrap();
        m.delete_meeting(gone).unwrap();
        assert_eq!(
            m.db().voices().unwrap(),
            vec![
                ("Ada".to_string(), vec![0.3, 0.4]),
                ("Kim".to_string(), vec![0.32, 0.42]),
                ("Sam".to_string(), vec![0.31, 0.41]),
            ]
        );
        assert_eq!(m.db().speakers(kept).unwrap().len(), 3, "kept");
    }

    /// vc-hunt-H5 (d171): a meeting being recorded, or whose summary is running or waits for work
    /// mode, can't be deleted, and nothing of it is touched; once its summary is done, it can.
    #[test]
    fn delete_meeting_is_refused_while_it_records_or_its_summary_runs_or_waits() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let id = m.start(None).unwrap();
        m.save_notes(id, "- live").unwrap();
        let refused = |why: &str| {
            let e = m.delete_meeting(id).unwrap_err().to_string();
            assert!(e.contains(why), "{e}");
            assert!(m.get(id).is_ok());
            assert!(m.folder_of(id).unwrap().join(files::NOTES).exists());
            assert!(h.audio(id).join("mic.wav").exists());
            assert!(h.recycled.lock().unwrap().is_empty());
        };
        refused("recording");
        let jobs = counting_summarizer(&m);
        m.stop().unwrap();
        h.run_deferred();
        let status = || m.get(id).unwrap().meeting.status;
        assert_eq!(status(), MeetingStatus::Processing);
        refused("summary");
        m.work_mode_changed(false).unwrap();
        assert_eq!(status(), MeetingStatus::Waiting);
        refused("summary");
        m.work_mode_changed(true).unwrap();
        // vc-hunt-L38: the run Off superseded holds the queue until it reports.
        assert!(h.run_deferred().is_empty(), "nothing starts beside it");
        // vc-m29-H5-L1: waiting behind that run, which still works, it can't be deleted either.
        assert_eq!(
            status(),
            MeetingStatus::Waiting,
            "it waits behind the superseded run"
        );
        refused("summary");
        m.finish(last(&jobs), "t", &[], Ok("s".into())).unwrap();
        assert_eq!(
            status(),
            MeetingStatus::Processing,
            "its end starts the new run"
        );
        refused("summary");
        h.run_deferred();
        m.finish(last(&jobs), "t", &[], Ok("s".into())).unwrap();
        m.delete_meeting(id).unwrap();
        assert!(m.get(id).is_err());
        assert_eq!(h.hold.0.load(Ordering::SeqCst), 0, "no hold left");

        // A summary that expired while its run still works: refused until that run returns, as a
        // retry is (vc-hunt-L3).
        let tried = Arc::new(Mutex::new(Vec::new()));
        let (m2, clock, seen) = (m.clone(), h.clock.clone(), tried.clone());
        let awake = h.awake.clone();
        m.set_summarizer(move |job| {
            clock.set(clock.now() + chrono::Duration::minutes(16));
            *awake.lock().unwrap() += std::time::Duration::from_secs(16 * 60);
            let expired = m2.expire_stuck_summaries(SUMMARY_TIMEOUT).unwrap();
            assert_eq!(expired, vec![job.id]);
            let delete = m2.delete_meeting(job.id).map_err(|e| e.to_string());
            seen.lock().unwrap().push(delete);
        });
        let stuck = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        let tried = tried.lock().unwrap().clone();
        assert_eq!(tried.len(), 1);
        let e = tried[0].as_ref().unwrap_err();
        assert!(e.contains("still running"), "{e}");
        let failed = m.get(stuck).unwrap().meeting.status;
        assert_eq!(failed, MeetingStatus::Failed);
        assert!(h.audio(stuck).join("mic.wav").exists());
        // Once that run has returned, the delete goes ahead.
        m.delete_meeting(stuck).unwrap();
        assert!(m.get(stuck).is_err());
    }

    /// vc-hunt-H5 (the seat's follow-up to d171): on a drive with no Recycle Bin the notes are
    /// never deleted for good. They stay where they are and the delete says where; the meeting's
    /// other data and rows still go.
    #[test]
    fn a_drive_with_no_recycle_bin_keeps_the_notes_and_says_where() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        let notes = folder.join(files::NOTES);
        h.no_bin.store(true, Ordering::SeqCst);
        assert_eq!(
            m.delete_meeting(id).unwrap(),
            Some(NotesLeft::NoBin {
                path: notes.display().to_string()
            })
        );
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "- budget");
        assert!(h.recycled.lock().unwrap().is_empty());
        for name in [files::TRANSCRIPT, files::SUMMARY] {
            assert!(!folder.join(name).exists(), "{name} deleted");
        }
        assert!(!h.audio(id).exists());
        assert!(m.get(id).is_err());
        assert!(m.db().speakers(id).unwrap().is_empty());
        assert!(m.db().segments(id).unwrap().is_empty());
    }

    /// The Markdown folder indexed for notes search as the app does it (`store::markdown::reindex`),
    /// over the meetings' own database and folder.
    fn index_docs(h: &Harness) {
        let db = crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
            .unwrap();
        crate::store::markdown::reindex(&db, &db.docs()).unwrap();
    }

    /// The notes index's paths, with forward slashes, in order.
    fn indexed(h: &Harness) -> Vec<String> {
        let path = h.dir.path().join("data").join("whisper.db");
        let db = rusqlite::Connection::open(path).unwrap();
        let mut st = db
            .prepare("SELECT path FROM notes_fts ORDER BY path")
            .unwrap();
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.into_iter().map(|p| p.replace('\\', "/")).collect()
    }

    fn slashed(p: &std::path::Path) -> String {
        p.to_string_lossy().replace('\\', "/")
    }

    /// vc-t17-del-M1: the notes search index (notes_fts) holds a copy of each Markdown file's text.
    /// A deleted meeting's transcript, summary and notes leave it with the files, not at the next
    /// reindex; a file of the user's own in that folder, which stays, keeps its entry, and so does
    /// every other meeting's.
    #[test]
    fn delete_meeting_takes_its_files_out_of_the_notes_index() {
        let h = Harness::new();
        let m = h.open();
        let gone = finished_meeting(&h, &m, &[0.1, 0.2]);
        let kept = finished_meeting(&h, &m, &[0.3, 0.4]);
        let folder = m.folder_of(gone).unwrap();
        let mine = folder.join("mine.md");
        std::fs::write(&mine, "# Mine\nmy own budget notes").unwrap();
        index_docs(&h);
        let before = indexed(&h);
        for name in [files::NOTES, files::TRANSCRIPT, files::SUMMARY] {
            let f = slashed(&folder.join(name));
            assert!(before.contains(&f), "{f} indexed: {before:?}");
        }
        m.delete_meeting(gone).unwrap();
        let after = indexed(&h);
        let theirs = format!("{}/", slashed(&m.folder_of(kept).unwrap()));
        let expected: Vec<String> = before
            .iter()
            .filter(|p| p.starts_with(&theirs) || **p == slashed(&mine))
            .cloned()
            .collect();
        assert_eq!(
            after, expected,
            "the deleted meeting's files left the notes index"
        );
        assert_eq!(
            expected.len(),
            4,
            "the other meeting's three and the user's own"
        );
    }

    /// vc-t17-del-M1 with d183: notes kept where they are (a drive with no Recycle Bin) are still
    /// there, so they keep their entry; the deleted transcript and summary lose theirs.
    #[test]
    fn notes_kept_on_a_drive_with_no_recycle_bin_stay_in_the_notes_index() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        index_docs(&h);
        assert_eq!(indexed(&h).len(), 3);
        h.no_bin.store(true, Ordering::SeqCst);
        m.delete_meeting(id).unwrap();
        assert_eq!(indexed(&h), vec![slashed(&folder.join(files::NOTES))]);
    }

    /// d189 L3: the Recycle Bin is off for the notes' drive and Windows asks first; the user says
    /// No. The notes stay where they are and the delete says where, and why; the rest of the
    /// meeting still goes, and the notes keep their place in the notes index.
    #[test]
    fn notes_the_user_wont_delete_for_good_stay_and_the_delete_says_where() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        let notes = folder.join(files::NOTES);
        index_docs(&h);
        h.bin_off.store(1, Ordering::SeqCst);
        assert_eq!(
            m.delete_meeting(id).unwrap(),
            Some(NotesLeft::BinOff {
                path: notes.display().to_string()
            })
        );
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "- budget");
        assert!(h.recycled.lock().unwrap().is_empty());
        for name in [files::TRANSCRIPT, files::SUMMARY] {
            assert!(!folder.join(name).exists(), "{name} deleted");
        }
        assert!(!h.audio(id).exists());
        assert!(m.get(id).is_err());
        assert_eq!(indexed(&h), vec![slashed(&notes)]);
    }

    /// d189 L3: the user says Yes, so the notes are deleted for good, and the delete says so.
    #[test]
    fn notes_the_user_deletes_for_good_are_gone_and_the_delete_says_so() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        index_docs(&h);
        h.bin_off.store(2, Ordering::SeqCst);
        assert_eq!(
            m.delete_meeting(id).unwrap(),
            Some(NotesLeft::DeletedForGood)
        );
        assert!(!folder.join(files::NOTES).exists());
        assert!(h.recycled.lock().unwrap().is_empty());
        assert!(m.get(id).is_err());
        assert_eq!(indexed(&h), Vec::<String>::new());
    }

    /// d189 L1: words no other meeting has, in a meeting's notes, transcript and summary.
    const MARKER: &str = "Quillfeather the aubergine signs the Zanzibar lease on Thursday";

    /// d189 L1 (VC's tip): a word only in the meeting's transcript file, so only the notes index
    /// holds it, as its text and as one of its words. The index keeps a word with the start it
    /// shares with the word before it cut off, so the search is for the word less its first letters.
    const INDEX_ONLY: &str = "Vrbltqzwmarker";
    const INDEX_ONLY_TAIL: &str = "bltqzwmarker";

    fn marked_meeting(h: &Harness, m: &Meetings) -> i64 {
        let id = m.start(None).unwrap();
        m.save_notes(id, &format!("- {MARKER}")).unwrap();
        let job = stop_for_summary(h, m);
        let segs = [Segment {
            label: "S1".into(),
            start_ms: 0,
            end_ms: 900,
            text: MARKER.into(),
        }];
        let transcript = format!(
            "# Transcript\n[0:00] **Speaker 1**: {MARKER}\n[0:01] **Speaker 1**: {INDEX_ONLY}"
        );
        m.finish(
            job,
            &transcript,
            &segs,
            Ok(format!("## Summary\n- {MARKER}")),
        )
        .unwrap();
        h.advance(60);
        id
    }

    /// Which of whisper.db and its -wal and -shm files hold `text`, byte for byte.
    fn holding(h: &Harness, text: &str) -> Vec<&'static str> {
        let data = h.dir.path().join("data");
        ["whisper.db", "whisper.db-wal", "whisper.db-shm"]
            .into_iter()
            .filter(|f| {
                std::fs::read(data.join(f))
                    .is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes()))
            })
            .collect()
    }

    /// d189 L1: a deleted meeting's text is in none of the database's files. The delete overwrites
    /// what it removes (secure_delete) and empties the log (a TRUNCATE checkpoint), so no copy is
    /// left in whisper.db, whisper.db-wal or whisper.db-shm; the notes index, open and idle beside
    /// it as in the app, loses its copy too. Another meeting stays.
    #[test]
    fn a_deleted_meetings_text_is_in_none_of_the_database_files() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let kept = finished_meeting(&h, &m, &[0.3, 0.4]);
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        assert!(
            !holding(&h, MARKER).is_empty(),
            "the marker is in the database before the delete"
        );
        assert!(
            !holding(&h, INDEX_ONLY_TAIL).is_empty(),
            "the transcript-only word is in the notes index before the delete"
        );
        m.delete_meeting(id).unwrap();
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
        assert!(m.get(kept).is_ok());
        assert_eq!(
            crate::store::markdown::search(&store, "Zanzibar").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            crate::store::markdown::search(&store, INDEX_ONLY).unwrap(),
            Vec::<String>::new()
        );
    }

    /// vc-d197-portable-M3: in a portable copy the notes index is in the portable folder's
    /// whisper.db (the store's, which the app's start has always opened there), and a meeting's
    /// delete takes the meeting's text out of that database, because the meetings open the one the
    /// data resolver gives. No copy is left in the portable folder's database files, nor in this
    /// PC's Whisper folder's.
    #[test]
    fn a_portable_copys_delete_leaves_no_text_in_either_database() {
        let mut h = Harness::new();
        let portable = h.dir.path().join("Data");
        let installed = h.dir.path().join("installed");
        h.data = crate::store::user_data_dir_from(Some(portable.as_path()), || installed.clone());
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let store = crate::store::db::Db::open(&portable, &h.dir.path().join("docs")).unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        let held = |text: &str| -> Vec<PathBuf> {
            [&portable, &installed]
                .into_iter()
                .flat_map(|dir| {
                    ["whisper.db", "whisper.db-wal", "whisper.db-shm"].map(|f| dir.join(f))
                })
                .filter(|p| {
                    std::fs::read(p)
                        .is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes()))
                })
                .collect()
        };
        assert!(
            !held(INDEX_ONLY_TAIL).is_empty(),
            "the notes index has the meeting before the delete"
        );
        m.delete_meeting(id).unwrap();
        assert_eq!(held(MARKER), Vec::<PathBuf>::new());
        assert_eq!(held(INDEX_ONLY_TAIL), Vec::<PathBuf>::new());
        assert_eq!(
            crate::store::markdown::search(&store, "Zanzibar").unwrap(),
            Vec::<String>::new()
        );
    }

    /// vc-t17-del-M2: the app rebuilds the notes index on every run (`store::markdown::reindex`),
    /// and each rebuild deletes the old copies. A deleted meeting's text is still in none of the
    /// database's files after three rebuilds, on the app's own connection to the index. (Another
    /// meeting is deleted first, so the one-time clean-up of an older version's data is done.)
    #[test]
    fn a_deleted_meetings_text_is_in_no_file_after_the_index_is_rebuilt() {
        let h = Harness::new();
        let m = h.open();
        let first = finished_meeting(&h, &m, &[0.3, 0.4]);
        m.delete_meeting(first).unwrap();
        let id = marked_meeting(&h, &m);
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        for _ in 0..3 {
            crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        }
        assert!(!holding(&h, INDEX_ONLY_TAIL).is_empty());
        m.delete_meeting(id).unwrap();
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
    }

    /// vc-t17-del-M2: a database an older version (#16) wrote holds old copies: its index rebuilds
    /// didn't overwrite what they deleted. The first delete cleans them up once (the index merged,
    /// the file rewritten, the log emptied), and notes that it has.
    #[test]
    fn copies_an_older_version_left_are_gone_after_the_first_delete() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let transcript = m.folder_of(id).unwrap().join(files::TRANSCRIPT);
        // #16's way: a connection without secure_delete, the index without its secure-delete,
        // rebuilt twice.
        let path = h.dir.path().join("data").join("whisper.db");
        let old = rusqlite::Connection::open(&path).unwrap();
        old.pragma_update(None, "secure_delete", 0).unwrap();
        old.execute(
            "INSERT INTO notes_fts (notes_fts, rank) VALUES ('secure-delete', 0)",
            [],
        )
        .unwrap();
        let body = std::fs::read_to_string(&transcript).unwrap();
        for _ in 0..2 {
            old.execute("DELETE FROM notes_fts", []).unwrap();
            old.execute(
                "INSERT INTO notes_fts (path, title, body) VALUES (?1, 'Transcript', ?2)",
                rusqlite::params![transcript.to_string_lossy(), body],
            )
            .unwrap();
        }
        drop(old);
        assert!(!holding(&h, INDEX_ONLY_TAIL).is_empty());
        assert_eq!(m.db().pref("scrubbed_once").unwrap(), None);
        m.delete_meeting(id).unwrap();
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
        assert_eq!(m.db().pref("scrubbed_once").unwrap().as_deref(), Some("1"));
    }

    /// The CoS, on vc-t17-del-M2: a word the user adds while a long clean-up holds the write lock
    /// (here 6 s, past the old 5 s wait) waits for it and is kept, not failed.
    #[test]
    fn a_word_added_during_a_long_clean_up_waits_and_is_kept() {
        let h = Harness::new();
        let _m = h.open();
        let data = h.dir.path().join("data");
        let store = crate::store::db::Db::open(&data, &h.dir.path().join("docs")).unwrap();
        let path = data.join("whisper.db");
        let (locked, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let c = rusqlite::Connection::open(&path).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(6));
            c.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        let added = store.word_add("Quillfeather", &[], Utc::now());
        holder.join().unwrap();
        assert!(added.is_ok(), "{added:?}");
        assert!(store
            .words()
            .unwrap()
            .iter()
            .any(|w| w.text == "Quillfeather"));
    }

    /// The CoS, on vc-t17-del-M2: the clean-up's checkpoint holds the write lock while it waits
    /// for a reader, and the other connections' writes wait with it, so it waits only a moment;
    /// still busy, the service tick tries it again (d197: never at the next start).
    #[test]
    fn the_clean_ups_checkpoint_waits_only_a_moment_for_a_reader() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let path = h.dir.path().join("data").join("whisper.db");
        let mut reader = rusqlite::Connection::open(&path).unwrap();
        let read = reader.transaction().unwrap();
        let n: i64 = read
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let began = std::time::Instant::now();
        m.delete_meeting(id).unwrap();
        let took = began.elapsed();
        assert!(
            took < std::time::Duration::from_secs(3),
            "the delete took {took:?}"
        );
        assert_eq!(m.db().pref("scrub_pending").unwrap().as_deref(), Some("1"));
        drop(read);
    }

    /// VC no-trace 4: a read of Whisper's own with its snapshot open while a meeting is deleted
    /// (the Meetings list reading) leaves no copy behind: the delete's checkpoint holds every
    /// connection Whisper keeps open to the file, so it waits for that read to end, and when the
    /// delete returns the meeting's text is in neither whisper.db nor its log, and nothing is owed.
    #[test]
    fn a_delete_during_an_open_read_leaves_no_copy_once_it_returns() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let m = &m;
        std::thread::scope(|s| {
            let (reading, read_open) = std::sync::mpsc::channel();
            s.spawn(move || {
                let reader = m.db().hold_reader();
                reader.execute_batch("BEGIN").unwrap();
                let n: i64 = reader
                    .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(n, 1);
                reading.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_secs(2));
                reader.execute_batch("COMMIT").unwrap();
            });
            read_open.recv().unwrap();
            m.delete_meeting(id).unwrap();
        });
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
        assert_eq!(m.db().pref("scrub_pending").unwrap(), None);
    }

    /// vc-t17-del-L4: Whisper is rarely restarted, so a checkpoint a reader kept busy is tried again
    /// by the app's every-minute tick (`retry_scrub`), never at the next start (d197): once its
    /// wait is over and the reader is done, the deleted meeting's text is in none of the
    /// database's files.
    #[test]
    fn a_busy_checkpoint_is_tried_again_without_a_restart() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let path = h.dir.path().join("data").join("whisper.db");
        let mut reader = rusqlite::Connection::open(&path).unwrap();
        let read = reader.transaction().unwrap();
        let n: i64 = read
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let t0 = h.clock.now();
        let at = |secs: i64| t0 + chrono::TimeDelta::seconds(secs);
        m.delete_meeting(id).unwrap();
        assert!(
            !holding(&h, MARKER).is_empty(),
            "the reader kept the checkpoint from running"
        );
        assert_eq!(m.db().retry_scrub(at(61)).unwrap(), Retry::StillOwed);
        assert!(
            !holding(&h, MARKER).is_empty(),
            "still busy while the reader reads"
        );
        drop(read);
        drop(reader);
        assert_eq!(m.db().retry_scrub(at(61 + 120)).unwrap(), Retry::Finished);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(m.db().pref("scrub_pending").unwrap(), None);
    }

    /// vc-b8-reindex-L1: a reindex cut off by a crash leaves the old index set aside
    /// (`store::markdown::set_aside`) until the next reindex clears it. A meeting deleted before
    /// then loses its copies there too: none of its text is left in the database's files.
    #[test]
    fn a_delete_also_clears_an_index_a_crashed_reindex_set_aside() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        store.with_conn(crate::store::markdown::set_aside).unwrap();
        assert!(!holding(&h, INDEX_ONLY_TAIL).is_empty());
        m.delete_meeting(id).unwrap();
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
    }

    /// vc-b8-delete-M1: once a clear chunk of the reindex has touched the set-aside index, FTS5
    /// can't read it ("database disk image is malformed"). A meeting's delete then still
    /// succeeds, leaves no copy of its text, and the next reindex finishes.
    #[test]
    fn a_delete_while_the_set_aside_is_half_cleared_succeeds_and_leaves_no_copy() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        store.with_conn(crate::store::markdown::set_aside).unwrap();
        // One committed chunk of the clear, as `clear_chunk` runs it.
        store
            .with_conn(|c| {
                c.execute(
                    "DELETE FROM notes_fts_old_data WHERE rowid IN (SELECT rowid FROM notes_fts_old_data LIMIT 4)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let deleted = m.delete_meeting(id);
        assert!(deleted.is_ok(), "{deleted:?}");
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
    }

    /// vc-b8-unindex-L3: a meeting stored before vc-hunt-M1 has its folder's name only (the user's
    /// meetings an older version made). Its delete takes its copies out of the notes index and the
    /// database's files, as a meeting stored in full does (the tests above). Must not change: no
    /// RED state, as the name form worked before 74a057f2 too; the gate runs a mutant against it.
    #[test]
    fn a_meeting_stored_by_name_leaves_no_copy_after_its_delete() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let folder = m.folder_of(id).unwrap();
        let name = folder.file_name().unwrap().to_string_lossy().into_owned();
        let path = h.dir.path().join("data").join("whisper.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE meetings SET dir = ?1 WHERE id = ?2",
                rusqlite::params![name, id],
            )
            .unwrap();
        assert_eq!(m.db().get(id).unwrap().dir, name);
        assert_eq!(m.folder_of(id).unwrap(), folder);
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        assert!(!holding(&h, INDEX_ONLY_TAIL).is_empty());
        m.delete_meeting(id).unwrap();
        assert!(!folder.exists());
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(holding(&h, INDEX_ONLY_TAIL), Vec::<&str>::new());
        assert_eq!(
            crate::store::markdown::search(&store, INDEX_ONLY).unwrap(),
            Vec::<String>::new()
        );
    }

    /// B8 (the Planner): the reindex's last step empties the log; a reader that keeps it busy
    /// leaves that to the every-minute tick (`retry_scrub`), and then a removed note's text is
    /// in none of the database's files, without a restart.
    #[test]
    fn a_reindexs_checkpoint_a_reader_blocks_is_tried_again() {
        let h = Harness::new();
        let m = h.open();
        let store =
            crate::store::db::Db::open(&h.dir.path().join("data"), &h.dir.path().join("docs"))
                .unwrap();
        let dir = h.dir.path().join("docs").join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kept.md"), "# Kept\nSomething else").unwrap();
        let gone = dir.join("gone.md");
        std::fs::write(&gone, "# Gone\nQuillfeather the aubergine").unwrap();
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        std::fs::remove_file(&gone).unwrap();
        let path = h.dir.path().join("data").join("whisper.db");
        let mut reader = rusqlite::Connection::open(&path).unwrap();
        let read = reader.transaction().unwrap();
        let n: i64 = read
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        crate::store::markdown::reindex(&store, &store.docs()).unwrap();
        assert!(
            !holding(&h, "Quillfeather").is_empty(),
            "the reader kept the log"
        );
        drop(read);
        drop(reader);
        // No delete's clean-up is owed; the reindex's checkpoint runs on every tick, no wait.
        assert_eq!(
            m.db().retry_scrub(h.clock.now()).unwrap(),
            Retry::NothingOwed
        );
        assert_eq!(holding(&h, "Quillfeather"), Vec::<&str>::new());
        assert_eq!(m.db().pref("checkpoint_pending").unwrap(), None);
    }

    /// d189 L1, d197: a checkpoint the delete couldn't run (a reader held the log) is not run by
    /// the next start, which must never wait on it: the service tick runs it a minute after it
    /// first sees it, and then the deleted meeting's text is in none of the database's files.
    #[test]
    fn a_checkpoint_the_delete_couldnt_run_waits_past_the_next_start_for_the_tick() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let path = h.dir.path().join("data").join("whisper.db");
        // Open and idle across the restart, as the app's other connections are, so closing the
        // meetings' connection doesn't checkpoint on its own. It has read once, so it holds the
        // file as they do.
        let idle = rusqlite::Connection::open(&path).unwrap();
        let _: i64 = idle
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        let mut reader = rusqlite::Connection::open(&path).unwrap();
        let read = reader.transaction().unwrap();
        let n: i64 = read
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        m.delete_meeting(id).unwrap();
        assert!(m.get(id).is_err(), "the delete itself went through");
        assert!(
            !holding(&h, MARKER).is_empty(),
            "the reader kept the checkpoint from running"
        );
        drop(read);
        drop(reader);
        let m = reopen(&h, m);
        assert!(
            !holding(&h, MARKER).is_empty(),
            "the start left the clean-up to the tick"
        );
        assert_eq!(m.db().pref("scrub_pending").unwrap().as_deref(), Some("1"));
        let now = h.clock.now();
        assert_eq!(m.db().retry_scrub(now).unwrap(), Retry::NotYet);
        let later = now + chrono::TimeDelta::seconds(61);
        assert_eq!(m.db().retry_scrub(later).unwrap(), Retry::Finished);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert!(m.list().unwrap().is_empty());
        drop(idle);
    }

    /// Opens a read on whisper.db that keeps a delete's checkpoint from running until it is
    /// dropped (as `the_clean_ups_checkpoint_waits_only_a_moment_for_a_reader`).
    fn hold_the_log(h: &Harness) -> rusqlite::Connection {
        let path = h.dir.path().join("data").join("whisper.db");
        let reader = rusqlite::Connection::open(&path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let n: i64 = reader
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        assert!(n > 0);
        reader
    }

    /// d197: whisper.db's clean-up never runs on the thread that opens it (the app's start, where
    /// it would freeze the app). One a delete left owed is still owed right after the open, and
    /// the service tick runs it once its first wait is over.
    #[test]
    fn a_clean_up_owed_at_open_is_left_for_the_service_tick() {
        let h = Harness::new();
        let m = h.open();
        m.db().set_pref("scrub_pending", "1").unwrap();
        assert_eq!(m.db().pref("scrubbed_once").unwrap(), None);
        let m = reopen(&h, m);
        assert_eq!(m.db().pref("scrub_pending").unwrap().as_deref(), Some("1"));
        assert_eq!(
            m.db().pref("scrubbed_once").unwrap(),
            None,
            "the open didn't rewrite"
        );
        let now = h.clock.now();
        assert_eq!(m.db().retry_scrub(now).unwrap(), Retry::NotYet);
        let later = now + chrono::TimeDelta::seconds(61);
        assert_eq!(m.db().retry_scrub(later).unwrap(), Retry::Finished);
        assert_eq!(m.db().pref("scrub_pending").unwrap(), None);
        assert_eq!(m.db().pref("scrubbed_once").unwrap().as_deref(), Some("1"));
    }

    /// d199: a delete's clean-up that failed is tried again by the service tick 10 s later, then
    /// after a wait twice as long each time it fails again, at most 5 minutes; once done, nothing
    /// more is owed.
    #[test]
    fn a_failed_clean_up_is_tried_again_after_a_growing_wait() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let reader = hold_the_log(&h);
        let t0 = h.clock.now();
        let at = |secs: i64| t0 + chrono::TimeDelta::seconds(secs);
        m.delete_meeting(id).unwrap();
        assert_eq!(m.db().pref("scrub_pending").unwrap().as_deref(), Some("1"));
        assert_eq!(m.db().retry_scrub(at(9)).unwrap(), Retry::NotYet);
        assert_eq!(m.db().retry_scrub(at(10)).unwrap(), Retry::StillOwed);
        // 20 s after that try, then 40, 80, 160, then 5 minutes each time.
        assert_eq!(m.db().retry_scrub(at(29)).unwrap(), Retry::NotYet);
        assert_eq!(m.db().retry_scrub(at(30)).unwrap(), Retry::StillOwed);
        assert_eq!(m.db().retry_scrub(at(69)).unwrap(), Retry::NotYet);
        assert_eq!(m.db().retry_scrub(at(70)).unwrap(), Retry::StillOwed);
        assert_eq!(m.db().retry_scrub(at(150)).unwrap(), Retry::StillOwed);
        assert_eq!(m.db().retry_scrub(at(310)).unwrap(), Retry::StillOwed);
        assert_eq!(m.db().retry_scrub(at(609)).unwrap(), Retry::NotYet);
        assert_eq!(m.db().retry_scrub(at(610)).unwrap(), Retry::StillOwed);
        assert_eq!(m.db().retry_scrub(at(909)).unwrap(), Retry::NotYet);
        assert!(
            !holding(&h, MARKER).is_empty(),
            "still busy while the reader reads"
        );
        drop(reader);
        assert_eq!(m.db().retry_scrub(at(910)).unwrap(), Retry::Finished);
        assert_eq!(m.db().pref("scrub_pending").unwrap(), None);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(m.db().retry_scrub(at(3600)).unwrap(), Retry::NothingOwed);
    }

    /// d199: once the service tick finishes a delete's clean-up (the text is gone), the notice the
    /// delete raised lets it go; a tick that only tried again doesn't.
    #[test]
    fn a_clean_up_that_finishes_clears_its_notice() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let reader = hold_the_log(&h);
        m.delete_meeting(id).unwrap();
        let told = h.write_failures.lock().unwrap().clone();
        assert_eq!(told.len(), 1, "{told:?}");
        h.advance(10);
        assert_eq!(m.retry_scrub().unwrap(), Retry::StillOwed);
        assert!(h.write_cleared.lock().unwrap().is_empty(), "still owed");
        drop(reader);
        h.advance(20);
        assert_eq!(m.retry_scrub().unwrap(), Retry::Finished);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(*h.write_cleared.lock().unwrap(), vec![told[0].0.clone()]);
    }

    /// d199 (VC's gap): a clean-up owed whose marker write after the failed try didn't go through
    /// (a busy database) is kept owed here, and the next tick writes the marker again; the marker
    /// the delete wrote with its rows (vb-d199-M1) is there all along, so it survives a quit: after
    /// the next start it isn't run at the open, and the service tick runs it a minute after it
    /// first sees it.
    #[test]
    fn a_clean_up_whose_marker_couldnt_be_written_still_survives_a_quit() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let path = h.dir.path().join("data").join("whisper.db");
        // Open across the restart, as the app's other connections are: the last one to close
        // would empty the log itself. It reads once, as they do: a connection that never read
        // holds no lock on the file, so the meetings' close would still be the last one.
        let idle = rusqlite::Connection::open(&path).unwrap();
        let _: i64 = idle
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        let reader = hold_the_log(&h);
        m.db().fail_marker(true);
        m.delete_meeting(id).unwrap();
        assert_eq!(
            m.db().pref("scrub_pending").unwrap().as_deref(),
            Some("1"),
            "the marker the delete wrote with its rows (vb-d199-M1)"
        );
        m.db().fail_marker(false);
        drop(reader);
        // The next tick writes it, before the clean-up's own wait is over.
        assert_eq!(m.db().retry_scrub(h.clock.now()).unwrap(), Retry::NotYet);
        assert_eq!(m.db().pref("scrub_pending").unwrap().as_deref(), Some("1"));
        // Quit, then start.
        let m = reopen(&h, m);
        assert!(
            !holding(&h, MARKER).is_empty(),
            "the start didn't run the clean-up"
        );
        let now = h.clock.now();
        assert_eq!(m.db().retry_scrub(now).unwrap(), Retry::NotYet);
        let later = now + chrono::TimeDelta::seconds(60);
        assert_eq!(m.db().retry_scrub(later).unwrap(), Retry::Finished);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        drop(idle);
    }

    /// vb-d199-M1 (d199: the clean-up survives a quit or a crash): a quit or a crash after a
    /// delete's rows are gone and before its clean-up has run (the one-time rewrite takes seconds
    /// on a large library) still leaves the clean-up owed: its marker goes in with the delete's
    /// own rows. After the next start the service tick runs it a minute after it first sees it.
    #[test]
    fn a_clean_up_cut_off_by_a_quit_is_still_owed_after_the_start() {
        let h = Harness::new();
        let m = h.open();
        let id = marked_meeting(&h, &m);
        let path = h.dir.path().join("data").join("whisper.db");
        // Open across the restart, as the app's other connections are: the last one to close
        // would empty the log itself.
        let idle = rusqlite::Connection::open(&path).unwrap();
        // It reads once, as they do: a connection that never read holds no lock on the file.
        let _: i64 = idle
            .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
            .unwrap();
        m.db().quit_before_clean_up(true);
        assert!(m.delete_meeting(id).is_err(), "the test's quit");
        let m = reopen(&h, m);
        assert_eq!(
            m.db().pref("scrub_pending").unwrap().as_deref(),
            Some("1"),
            "the delete's clean-up is owed"
        );
        let now = h.clock.now();
        assert_eq!(m.db().retry_scrub(now).unwrap(), Retry::NotYet);
        let later = now + chrono::TimeDelta::seconds(60);
        assert_eq!(m.db().retry_scrub(later).unwrap(), Retry::Finished);
        assert_eq!(holding(&h, MARKER), Vec::<&str>::new());
        assert_eq!(m.db().pref("scrub_pending").unwrap(), None);
        drop(idle);
    }

    /// vc-d197-reindex-tick-L5: the scrub tick (every 5 s) empties a reindex's log only when no
    /// reader holds it, and never waits for one: a TRUNCATE checkpoint that waited would hold up
    /// whisper.db's writes for that long, every tick. Once the reader is gone a tick empties it.
    #[test]
    fn the_ticks_reindex_checkpoint_never_waits_for_a_reader() {
        let h = Harness::new();
        let m = h.open();
        marked_meeting(&h, &m);
        m.db()
            .set_pref(crate::store::markdown::CHECKPOINT_PENDING, "1")
            .unwrap();
        let reader = hold_the_log(&h);
        // A write after the reader's snapshot, so the log holds a page it still needs.
        m.db().set_pref("tick_test", "1").unwrap();
        let began = std::time::Instant::now();
        assert_eq!(
            m.db().retry_scrub(h.clock.now()).unwrap(),
            Retry::NothingOwed
        );
        let took = began.elapsed();
        assert!(
            took < std::time::Duration::from_millis(300),
            "the tick waited {took:?}"
        );
        assert_eq!(
            m.db()
                .pref(crate::store::markdown::CHECKPOINT_PENDING)
                .unwrap()
                .as_deref(),
            Some("1"),
            "still owed while the reader holds the log"
        );
        drop(reader);
        m.db().retry_scrub(h.clock.now()).unwrap();
        assert_eq!(
            m.db()
                .pref(crate::store::markdown::CHECKPOINT_PENDING)
                .unwrap(),
            None
        );
    }

    /// d197: a delete's clean-up (seconds on a large library, here a second's wait for a reader)
    /// runs on its own connection, after the meetings' connection is let go, so the meetings'
    /// other reads don't wait for it.
    #[test]
    fn a_deletes_clean_up_doesnt_hold_up_the_meetings_reads() {
        let h = Harness::new();
        let m = Arc::new(h.open());
        let id = marked_meeting(&h, &m);
        let reader = hold_the_log(&h);
        let deleting = {
            let m = m.clone();
            std::thread::spawn(move || m.delete_meeting(id).map_err(|e| e.to_string()))
        };
        // The rows go first; the clean-up after them waits a moment for the reader.
        let path = h.dir.path().join("data").join("whisper.db");
        let look = rusqlite::Connection::open(&path).unwrap();
        let began = std::time::Instant::now();
        let there = || -> i64 {
            let sql = "SELECT count(*) FROM meetings WHERE id = ?1";
            look.query_row(sql, [id], |r| r.get(0)).unwrap()
        };
        while there() == 1 {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(10),
                "the rows never went"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let asked = std::time::Instant::now();
        m.db().pref("scrub_pending").unwrap();
        let took = asked.elapsed();
        let deleted = deleting.join().unwrap();
        drop(reader);
        assert!(deleted.is_ok(), "{deleted:?}");
        assert!(
            took < std::time::Duration::from_millis(500),
            "a read waited {took:?} for the clean-up"
        );
    }

    /// d197: a delete whose clean-up failed still deletes the meeting, and the user is told once
    /// that its text isn't fully cleared yet (never a silent drop); the tick's tries only log. A
    /// delete whose clean-up finished tells nothing.
    #[test]
    fn a_failed_clean_up_is_told_to_the_user_once() {
        let h = Harness::new();
        let m = h.open();
        let clean = finished_meeting(&h, &m, &[0.1, 0.2]);
        m.delete_meeting(clean).unwrap();
        assert!(h.write_failures.lock().unwrap().is_empty());
        let id = marked_meeting(&h, &m);
        let reader = hold_the_log(&h);
        let t0 = h.clock.now();
        m.delete_meeting(id).unwrap();
        assert!(m.get(id).is_err(), "the delete itself went through");
        let told = h.write_failures.lock().unwrap().clone();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].0.contains("isn't fully cleared"), "{told:?}");
        assert!(!told[0].1.is_empty(), "{told:?}");
        let later = t0 + chrono::TimeDelta::seconds(61);
        assert_eq!(m.db().retry_scrub(later).unwrap(), Retry::StillOwed);
        assert_eq!(
            h.write_failures.lock().unwrap().len(),
            1,
            "the retry only logs"
        );
        drop(reader);
    }

    #[test]
    fn a_file_that_cant_be_deleted_is_named_and_the_meeting_kept() {
        let h = Harness::new();
        let m = h.open();
        let id = finished_meeting(&h, &m, &[0.1, 0.2]);
        let folder = m.folder_of(id).unwrap();
        // The Recycle Bin refuses the notes: nothing is deleted for good.
        h.recycle_fails.store(true, Ordering::SeqCst);
        let e = m.delete_meeting(id).unwrap_err().to_string();
        let notes = folder.join(files::NOTES);
        assert!(e.contains(&notes.display().to_string()), "{e}");
        for name in [files::NOTES, files::TRANSCRIPT, files::SUMMARY] {
            assert!(folder.join(name).exists(), "{name} kept");
        }
        assert!(h.audio(id).join("mic.wav").exists());
        assert_eq!(m.get(id).unwrap().speakers.len(), 1);

        // A file that won't go (here a folder, not empty, where the summary should be).
        h.recycle_fails.store(false, Ordering::SeqCst);
        let summary = folder.join(files::SUMMARY);
        std::fs::remove_file(&summary).unwrap();
        std::fs::create_dir(&summary).unwrap();
        std::fs::write(summary.join("in the way"), "x").unwrap();
        let e = m.delete_meeting(id).unwrap_err().to_string();
        assert!(e.contains(&summary.display().to_string()), "{e}");
        assert!(m.db().get(id).is_ok(), "the meeting is kept");
        assert_eq!(m.db().speakers(id).unwrap().len(), 1);

        // Once it can go, a second delete finishes the job.
        std::fs::remove_dir_all(&summary).unwrap();
        m.delete_meeting(id).unwrap();
        assert!(!folder.exists());
        assert!(!h.audio(id).exists());
        assert!(m.db().get(id).is_err());
    }

    /// vc-hunt-M1: a new meeting's files go in the notes folder the user chose, read at its start.
    /// A change after that leaves the meeting where it was made, and a meeting stored by name
    /// before this fix is still read from the default folder.
    #[test]
    fn ux_meetings_follow_the_chosen_notes_folder() {
        let h = Harness::new();
        let m = h.open();
        let old = m.db().create(h.clock.now(), "2026-11-28-0900").unwrap();
        m.db().set_status(old, MeetingStatus::Ready, None).unwrap();
        let old_notes = h.dir.path().join("docs/meetings/2026-11-28-0900/notes.md");
        files::write_atomic(&old_notes, "old notes").unwrap();

        let chosen = h.dir.path().join("chosen");
        *h.notes.lock().unwrap() = chosen.clone();
        let id = m.start(None).unwrap();
        m.save_notes(id, "in the chosen folder").unwrap();
        m.stop().unwrap();
        let notes = chosen.join("meetings/2026-11-29-2005/notes.md");
        assert_eq!(
            std::fs::read_to_string(&notes).expect("notes.md is in the chosen folder"),
            "in the chosen folder"
        );
        assert!(!h.dir.path().join("docs/meetings/2026-11-29-2005").exists());

        // The user picks another folder: the meeting stays where it was made.
        *h.notes.lock().unwrap() = h.dir.path().join("later");
        h.advance(11);
        assert_eq!(m.get(id).unwrap().notes, "in the chosen folder");
        m.set_notes(id, "edited").unwrap();
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "edited");
        assert_eq!(m.get(old).unwrap().notes, "old notes");
    }

    /// vc-hunt-M3: the meeting errors the tray shows, whichever tab is open: a failed summary, with
    /// its meeting, and an error with none to open (a start that failed, a recorder that died).
    #[test]
    fn ux_meeting_errors_reach_the_tray() {
        let failed = MeetingEvent::SummaryFailed {
            id: 4,
            message: "x".into(),
        };
        assert_eq!(tray_error(&failed), Some(Some(4)));
        let error = MeetingEvent::Error {
            message: "The meeting audio wasn't saved cleanly".into(),
        };
        assert_eq!(tray_error(&error), Some(None));
        for quiet in [
            MeetingEvent::Started { id: 4 },
            MeetingEvent::Stopped { id: 4 },
            MeetingEvent::SummaryWaiting { id: 4 },
            MeetingEvent::SummaryReady { id: 4 },
            MeetingEvent::CallSilent { id: 4 },
        ] {
            assert_eq!(tray_error(&quiet), None, "{quiet:?}");
        }
    }

    /// vc-hunt-L2: a speaker renamed while the notes are being made has the new name in the
    /// transcript and summary files the pipeline then writes.
    #[test]
    fn ux_a_rename_while_the_notes_are_made_reaches_the_written_files() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = Arc::new(h.open());
        m.set_user_name("Sam").unwrap();
        let mut steps = fake_steps(&fakes);
        // The summary names who spoke first, as the model's does.
        steps.summarize = Box::new(|input| {
            let first = &input.named[0].name;
            Ok(format!("- {first} spoke first."))
        });
        let m2 = m.clone();
        m.set_summarizer(move |job| pipeline::run(&m2, job, &steps));
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        // The user renames the call's speaker while the summary waits out the notes grace.
        let m3 = m.clone();
        *fakes.during_wait.lock().unwrap() = Some(Box::new(move || {
            m3.rename_speaker(id, "S1", "Priya").unwrap();
        }));
        h.run_deferred();

        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert_eq!(d.speakers[0].name, "Priya");
        assert_eq!(
            d.transcript,
            "# Transcript\n\n[00:01] **Priya**: Hi, the Tauri build is green.\n\
             [00:04] **Sam**: Thanks, see you Friday.\n"
        );
        assert_eq!(d.summary, "- Priya spoke first.");
    }

    /// vc-hunt-L16: a retry from the kept audio keeps a name the user gave: the renamed speaker's
    /// label keeps it in the speakers, the transcript and what the summary reads.
    #[test]
    fn ux_a_retry_from_audio_keeps_renamed_speakers() {
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        fakes.summary_fails.store(true, Ordering::SeqCst);
        let m = open_with_pipeline(&h, &fakes);
        let id = m.start(None).unwrap();
        m.stop().unwrap();
        h.run_deferred();
        assert_eq!(m.get(id).unwrap().meeting.status, MeetingStatus::Failed);
        // The user's own mic, named "Sam" from the setting: no voice is remembered for it.
        m.rename_speaker(id, "S2", "Samuel").unwrap();
        // A retry summarizes a transcript already made (pipeline.rs `transcript`, VB TV-M1); with
        // transcript.md empty it counts as not made, so this retry goes from the kept audio, the
        // one path that could undo the rename.
        std::fs::write(m.folder_of(id).unwrap().join(files::TRANSCRIPT), "").unwrap();

        fakes.summary_fails.store(false, Ordering::SeqCst);
        m.retry_summary(id).unwrap();
        h.run_deferred();
        let d = m.get(id).unwrap();
        assert_eq!(d.meeting.status, MeetingStatus::Ready, "{:?}", h.events());
        assert_eq!(fakes.heard.lock().unwrap().len(), 2, "transcribed again");
        let s = d.speakers.iter().find(|s| s.label == "S2").unwrap();
        assert_eq!((s.name.as_str(), s.source.as_str()), ("Samuel", "rename"));
        assert!(
            d.transcript
                .contains("[00:04] **Samuel**: Thanks, see you Friday."),
            "{}",
            d.transcript
        );
        let asked = fakes.asked.lock().unwrap().clone();
        assert_eq!(asked[1].2[1], "Samuel: Thanks, see you Friday.");
    }

    /// d237 / vb-bl-listener-H1: what the extension posted while the meeting ran names the call.
    #[test]
    fn a_page_event_names_the_calls_speaker() {
        use crate::ipc::meeting::{Platform, ReaderEvent, ReaderKind};
        let h = Harness::new();
        let fakes = Arc::new(Fakes::default());
        let m = open_with_pipeline(&h, &fakes);
        m.start(None).unwrap();
        let started = h.clock.now().timestamp_millis() as u64;
        m.keep_reader_event(&ReaderEvent {
            t_ms: started + 1_000,
            platform: Platform::Meet,
            kind: ReaderKind::Speaking { name: "Ada".into() },
            tab: Some(1),
        });
        m.stop().unwrap();
        h.run_deferred();
        let asked = fakes.asked.lock().unwrap().clone();
        assert!(
            asked[0]
                .2
                .iter()
                .any(|l| l == "Ada: Hi, the Tauri build is green."),
            "{:?}",
            asked[0].2
        );
    }

    /// d237: the extension is off until the user pairs it, and stays paired over a restart.
    #[test]
    fn the_extension_is_unpaired_until_the_user_pairs_it() {
        let h = Harness::new();
        let m = h.open();
        assert!(!m.extension_paired().unwrap());
        assert_eq!(
            m.listener_pairing().unwrap(),
            None,
            "nothing to listen with"
        );
        m.set_extension_paired(true).unwrap();
        assert_eq!(m.listener_pairing().unwrap(), Some(m.pairing().unwrap()));
        drop(m);
        let m = h.open();
        assert!(m.extension_paired().unwrap(), "kept");
        m.set_extension_paired(false).unwrap();
        assert_eq!(m.listener_pairing().unwrap(), None);
    }
}
