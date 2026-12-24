//! d197 (vb-pf-M1; the CoS's option a, the Planner's 1b): what the dictation session reads from
//! whisper.db, kept in memory, and the session's writes, run on one worker. The session thread
//! never touches the database or its lock, so a busy database can't hold up a take, Enter, Esc or
//! the paste.
//!
//! - **Reads.** The session reads only [`StoreView`]'s [`Snap`]: the active words (and the by-sound
//!   switch), the mode table, the modes, each mode's comments and the keep-dictations switch. The
//!   rulesheets stay file reads (they were never in the database).
//! - **Fresh.** [`Db`] counts its commits and signals each one. The worker reloads the snapshot
//!   after every commit, so a value written through IPC is what the next take reads.
//! - **Cold start (d198).** Recording starts at once with whatever is loaded. A take reads its
//!   words and mode again when it ends; before the first load it waits up to 1.5 s for it, then
//!   uses [`Snap::default`] (the default mode, no custom words, no comments, no capture) with a
//!   notice and a log line.
//! - **Reads never wait for a write.** The snapshot loads on whisper.db's read connection
//!   ([`Db::reading`]). Only the worker, before a reload, waits for a write in progress to finish
//!   its commit (op-snap-M1: the count is bumped before the commit is written).
//! - **Writes.** A word's use count, a comment, a new mode and a kept dictation are [`Job`]s, run
//!   in order on the worker. A busy database keeps them waiting for a retry on the worker's timer.
//!   A write that finally fails is told to the person (d197).
//! - **Keep off is honoured.** A kept dictation is written only if the switch, read in the worker
//!   when the file is written, is still on ([`live_miss::write_if_kept`]).

use super::live_miss;
use crate::ipc::settings::ModeRow;
use crate::store::db::Db;
use chrono::{DateTime, Utc};
use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use whisper_ai::rewrite::capture::Capture;
use whisper_ai::store::{Comment, Store};
use whisper_ai::words::replace::Lexicon;

/// What the session reads, as loaded at one moment.
#[derive(Debug, Clone, Default)]
pub(crate) struct Snap {
    /// False until the first load (a cold start).
    pub(crate) loaded: bool,
    /// [`Db::changes`] as it was when this was loaded.
    pub(crate) changes: u64,
    pub(crate) lexicon: Lexicon,
    pub(crate) table: Vec<ModeRow>,
    pub(crate) modes: Vec<String>,
    comments: HashMap<String, Vec<Comment>>,
    pub(crate) keep: bool,
}

impl Snap {
    /// A mode's comments, oldest first (none for a mode with none).
    pub(crate) fn comments(&self, mode: &str) -> Vec<Comment> {
        self.comments.get(mode).cloned().unwrap_or_default()
    }

    /// Whether a draft clears the kept dictations: the user's switch is known to be off. Before the
    /// first load it is unknown, so nothing is cleared (and nothing captured).
    pub(crate) fn clears_captures(&self) -> bool {
        self.loaded && !self.keep
    }
}

/// Reads everything the session reads from `db`, on its read connection (never behind a write).
#[cfg(test)]
pub(crate) fn load(db: &Db) -> anyhow::Result<Snap> {
    load_at(db, db.changes())
}

/// [`load`] at a count the caller took first, so a write during the load leaves this snapshot
/// behind it and it loads again. The worker takes the count with [`Db::changes_landed`]
/// (op-snap-M1).
pub(crate) fn load_at(db: &Db, changes: u64) -> anyhow::Result<Snap> {
    let db = &db.reading();
    let entries = db.words_active()?;
    // The sound path stays off unless turned on (CoS ruling on VB t10-3 M1).
    let by_sound = db.setting(super::app::BY_SOUND_KEY)?.as_deref() == Some("on");
    // VB's w-M3: hotword-only words count their use when said, so they don't fade.
    let seen = db.words_spoken_only()?;
    let table = db.mode_table()?;
    let modes = db.list_modes()?;
    let mut comments = HashMap::new();
    for mode in &modes {
        comments.insert(mode.clone(), db.comments(mode)?);
    }
    let keep = crate::ipc::settings::keep_dictations_of(db)?;
    Ok(Snap {
        loaded: true,
        changes,
        lexicon: Lexicon {
            entries,
            by_sound,
            seen,
        },
        table,
        modes,
        comments,
        keep,
    })
}

/// Mode names compare case-insensitively, as `Db::ensure_mode` compares them.
fn has_mode(modes: &[String], mode: &str) -> bool {
    modes
        .iter()
        .any(|m| m.to_lowercase() == mode.to_lowercase())
}

/// The session's view of the store: the last [`Snap`]. Cheap to clone; reading it never waits on
/// the database.
#[derive(Clone, Default)]
pub(crate) struct StoreView {
    snap: Arc<RwLock<Arc<Snap>>>,
    /// vc-t17-snap-L3: the person was told the words and modes weren't loaded; until the next
    /// load, no take tells them again.
    cold_told: Arc<std::sync::atomic::AtomicBool>,
}

impl StoreView {
    /// The snapshot as it stands.
    pub(crate) fn current(&self) -> Arc<Snap> {
        Arc::clone(&self.snap.read().unwrap_or_else(|p| p.into_inner()))
    }

    pub(crate) fn set(&self, snap: Snap) {
        if snap.loaded {
            self.cold_told
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        *self.snap.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(snap);
    }

    /// vc-t17-snap-L3: whether a take that used the defaults tells the person now. Once per spell
    /// without a load: after a load, the next one tells again.
    pub(crate) fn cold_notice(&self) -> bool {
        !self
            .cold_told
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// The worker told the person the load keeps failing: takes don't tell them again.
    pub(crate) fn mark_cold_told(&self) {
        self.cold_told
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The session's own comment, seen at once by its next reads while the write waits. A reload
    /// before the write lands shows the database as it is until then.
    pub(crate) fn note_comment(&self, mode: &str, c: Comment) {
        self.change(|snap| {
            if !has_mode(&snap.modes, mode) {
                snap.modes.push(mode.to_string());
            }
            snap.comments.entry(mode.to_string()).or_default().push(c);
        });
    }

    /// The session's own new mode, likewise.
    pub(crate) fn note_mode(&self, mode: &str) {
        self.change(|snap| {
            if !has_mode(&snap.modes, mode) {
                snap.modes.push(mode.to_string());
            }
        });
    }

    fn change(&self, f: impl FnOnce(&mut Snap)) {
        let mut current = self.snap.write().unwrap_or_else(|p| p.into_inner());
        let mut snap = Snap::clone(&current);
        f(&mut snap);
        *current = Arc::new(snap);
    }
}

/// One write the session asked for, run on the worker after the paste.
pub(crate) enum Job {
    /// One use of each word the replacement layer fixed in a segment.
    WordsUsed { ids: Vec<i64>, at: DateTime<Utc> },
    /// A comment on a draft (its mode is created if new).
    AddComment { mode: String, c: Comment },
    /// A mode the session found, created if new.
    EnsureMode { mode: String },
    /// A kept dictation (decision 67), written only if the switch is still on.
    Capture { c: Box<Capture>, dir: PathBuf },
    /// Every kept dictation deleted: the session saw the switch off.
    ClearCaptures { dir: PathBuf },
}

impl Job {
    /// What wasn't saved, as the user's sentence for `notices::write_failed`. None for the kept
    /// dictations: they aren't a change the user made, and their words are never shown or logged.
    fn lost(&self) -> Option<String> {
        match self {
            Job::WordsUsed { ids, .. } if ids.len() == 1 => {
                Some("A word's use count wasn't saved to your word list".into())
            }
            Job::WordsUsed { ids, .. } => Some(format!(
                "{} words' use counts weren't saved to your word list",
                ids.len()
            )),
            Job::AddComment { mode, .. } => {
                Some(format!("Your comment on a {mode} draft wasn't saved"))
            }
            Job::EnsureMode { mode } => Some(format!("The new mode {mode} wasn't saved")),
            Job::Capture { .. } | Job::ClearCaptures { .. } => None,
        }
    }

    /// Runs the write. A busy database leaves what is left of it to run again: a use already
    /// counted isn't counted twice.
    fn run(&mut self, db: &Db) -> anyhow::Result<()> {
        match self {
            Job::WordsUsed { ids, at } => {
                while let Some(&id) = ids.first() {
                    db.word_used(id, *at)?;
                    ids.remove(0);
                }
                Ok(())
            }
            Job::AddComment { mode, c } => {
                db.ensure_mode(mode)?;
                db.add_comment(mode, c.clone())
            }
            Job::EnsureMode { mode } => db.ensure_mode(mode).map(|_| ()),
            Job::Capture { c, dir } => {
                // The switch as it is now, read under the capture lock (Planner 1b).
                let kept = || crate::ipc::settings::keep_dictations_of(db);
                if live_miss::write_if_kept(dir.as_path(), c, SystemTime::now(), kept)? {
                    log::info!("dictation: debug capture written");
                } else {
                    log::info!(
                        "dictation: keep-dictations is off; the draft's capture wasn't written"
                    );
                }
                Ok(())
            }
            Job::ClearCaptures { dir } => {
                live_miss::clear(dir.as_path());
                Ok(())
            }
        }
    }

    /// vc-t17-snap-L4: runs a write read back from the waiting file. It may have landed before a
    /// crash kept the file from being rewritten, so what already landed is left out: a use of a
    /// word last used at the use's time or later, and a comment its mode already has (same time,
    /// draft and text). A new mode lands once anyway.
    fn run_replayed(&mut self, db: &Db) -> anyhow::Result<()> {
        match self {
            Job::WordsUsed { ids, at } => {
                let mut left = Vec::with_capacity(ids.len());
                for &id in ids.iter() {
                    let last = db
                        .word(id)?
                        .and_then(|w| w.last_used)
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|t| t.with_timezone(&Utc));
                    if !last.is_some_and(|last| last >= *at) {
                        left.push(id);
                    }
                }
                if left.len() < ids.len() {
                    log::info!(
                        "dictation: {} use count(s) left waiting by the last run had already been saved",
                        ids.len() - left.len()
                    );
                }
                *ids = left;
            }
            Job::AddComment { mode, c } => {
                let landed = db
                    .comments(mode)?
                    .iter()
                    .any(|x| x.at == c.at && x.draft == c.draft && x.text == c.text);
                if landed {
                    log::info!(
                        "dictation: a comment left waiting by the last run had already been saved"
                    );
                    return Ok(());
                }
            }
            Job::EnsureMode { .. } | Job::Capture { .. } | Job::ClearCaptures { .. } => {}
        }
        self.run(db)
    }
}

/// The most writes that wait for a busy database; one more drops the oldest, told to the person.
pub(crate) const WRITES_CAP: usize = 64;

/// The writes waiting for the database, oldest first.
#[derive(Default)]
pub(crate) struct Writes {
    pending: VecDeque<Job>,
    /// (What wasn't saved, as the user's sentence; why) for `notices::write_failed`.
    lost: Vec<(String, String)>,
    /// What waits changed since `take_changed` (vc-t17-snap-M2).
    changed: bool,
    /// vc-t17-snap-L4: how many of the first waiting writes came back from the waiting file. One
    /// of them may have landed before a crash kept the file from being rewritten.
    replays: usize,
}

impl Writes {
    pub(crate) fn push(&mut self, job: Job) {
        if self.pending.len() >= WRITES_CAP {
            if let Some(oldest) = self.pending.pop_front() {
                self.replays = self.replays.saturating_sub(1);
                log::warn!(
                    "dictation: {WRITES_CAP} writes already wait for a busy database; the oldest was dropped"
                );
                if let Some(what) = oldest.lost() {
                    self.lost
                        .push((what, "too many changes waited for a busy database".into()));
                }
            }
        }
        self.pending.push_back(job);
        self.changed = true;
    }

    /// Runs what waits, in order, until the database is busy.
    pub(crate) fn run(&mut self, db: &Db) {
        // A busy write may have done part of its work (a use counted): the file is rewritten.
        self.changed |= !self.pending.is_empty();
        while let Some(mut job) = self.pending.pop_front() {
            let replay = self.replays > 0;
            let done = if replay {
                job.run_replayed(db)
            } else {
                job.run(db)
            };
            match done {
                Ok(()) => {}
                Err(e) if super::learn_queue::busy(&e) => {
                    self.pending.push_front(job);
                    return;
                }
                Err(e) => match job.lost() {
                    Some(what) => {
                        log::warn!("dictation: a write finally failed: {e:#}");
                        self.lost.push((what, format!("{e:#}")));
                    }
                    None => log::warn!("dictation: a kept dictation's file wasn't written: {e:#}"),
                },
            }
            if replay {
                self.replays -= 1;
            }
        }
    }

    pub(crate) fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// The writes that finally failed since the last call.
    pub(crate) fn take_lost(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.lost)
    }

    /// d197 (vc-t17-snap-M2): keeps what waits in `path` for the next start, or removes the file
    /// when nothing it keeps waits. Kept dictations never go in it.
    pub(crate) fn save(&self, path: &Path) -> anyhow::Result<()> {
        let saved: Vec<Saved> = self.pending.iter().filter_map(Job::saved).collect();
        if saved.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written whole, then moved over the last: a crash mid-write never leaves half a file.
        let part = path.with_extension("json.part");
        std::fs::write(&part, serde_json::to_vec(&saved)?)?;
        std::fs::rename(&part, path)?;
        Ok(())
    }

    /// At start: what the last run left waiting in `path`, put back to wait; how many. No file is
    /// none; a file that can't be read is an error (the caller tells the user).
    pub(crate) fn restore(&mut self, path: &Path) -> anyhow::Result<usize> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let saved: Vec<Saved> = serde_json::from_slice(&bytes)?;
        let back = saved
            .into_iter()
            .map(Saved::job)
            .collect::<anyhow::Result<Vec<Job>>>()?;
        let n = back.len();
        for job in back {
            self.push(job);
            self.replays += 1;
        }
        Ok(n)
    }

    /// Whether what waits changed since the last call (a write pushed, run or dropped), so the
    /// worker rewrites its file only then.
    fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

/// One waiting write as kept in [`WAITING_FILE`]: the user's changes only, never a kept
/// dictation (`Job::Capture`) or the clean-up of them (`Job::ClearCaptures`, which the next
/// start does anyway).
#[derive(Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "snake_case")]
enum Saved {
    WordsUsed {
        ids: Vec<i64>,
        at: String,
    },
    AddComment {
        mode: String,
        at: String,
        draft: String,
        text: String,
    },
    EnsureMode {
        mode: String,
    },
}

impl Saved {
    fn job(self) -> anyhow::Result<Job> {
        let at = |s: &str| -> anyhow::Result<DateTime<Utc>> {
            Ok(DateTime::parse_from_rfc3339(s)?.with_timezone(&Utc))
        };
        Ok(match self {
            Saved::WordsUsed { ids, at: when } => Job::WordsUsed {
                ids,
                at: at(&when)?,
            },
            Saved::AddComment {
                mode,
                at: when,
                draft,
                text,
            } => Job::AddComment {
                mode,
                c: Comment {
                    at: at(&when)?,
                    draft,
                    text,
                },
            },
            Saved::EnsureMode { mode } => Job::EnsureMode { mode },
        })
    }
}

impl Job {
    /// What the waiting file keeps of this write; None for a kept dictation.
    fn saved(&self) -> Option<Saved> {
        match self {
            Job::WordsUsed { ids, at } => Some(Saved::WordsUsed {
                ids: ids.clone(),
                at: crate::store::db::ts(at),
            }),
            Job::AddComment { mode, c } => Some(Saved::AddComment {
                mode: mode.clone(),
                at: crate::store::db::ts(&c.at),
                draft: c.draft.clone(),
                text: c.text.clone(),
            }),
            Job::EnsureMode { mode } => Some(Saved::EnsureMode { mode: mode.clone() }),
            Job::Capture { .. } | Job::ClearCaptures { .. } => None,
        }
    }
}

/// d197 (vc-t17-snap-M2): the file in the app's data folder that keeps the writes still waiting
/// for a busy database across a quit, as `learn-waiting.json` keeps the learns.
pub(crate) const WAITING_FILE: &str = "store-waiting.json";

/// vc-t17-snap-L3: how many loads in a row may fail for a reason other than a busy database before
/// the person is told (the worker tries again every [`RELOAD_WAIT`]).
pub(crate) const LOAD_FAILS_TOLD: u32 = 2;

/// vc-t17-snap-L3: the snapshot's failed loads in a row, so one that keeps failing reaches the
/// person once, never once per take or per try.
#[derive(Default)]
pub(crate) struct LoadFailures {
    count: u32,
    told: bool,
}

impl LoadFailures {
    /// A load failed (`busy`: the database was busy, which passes). True when the person is to
    /// be told now.
    pub(crate) fn failed(&mut self, busy: bool) -> bool {
        if busy {
            return false;
        }
        self.count += 1;
        let tell = self.count >= LOAD_FAILS_TOLD && !self.told;
        self.told |= tell;
        tell
    }

    /// A load worked: a later run of failures is told again. True when this run had been told,
    /// so what was told can be cleared (vb-snapL3-L2).
    pub(crate) fn loaded(&mut self) -> bool {
        std::mem::take(self).told
    }
}

/// The dictation store worker: loads the snapshot once the store is open (`db`), reloads it after
/// each commit, and runs the session's writes, retrying what a busy database keeps waiting. `told`
/// gets each write that finally failed; `not_loaded` a load that keeps failing, once, and
/// `loaded_again` the load that works after it (vb-snapL3-L2).
pub(crate) fn run_worker(
    db: impl Fn() -> Option<Db>,
    view: StoreView,
    jobs: Receiver<Job>,
    file: Option<PathBuf>,
    mut told: impl FnMut(String, String),
    mut not_loaded: impl FnMut(String),
    mut loaded_again: impl FnMut(),
) {
    let mut failures = LoadFailures::default();
    let mut changed: Option<Receiver<()>> = None;
    let mut writes = Writes::default();
    let mut retry: Option<Duration> = None;
    // vc-t17-snap-M2: what the last run left waiting waits again, first in line.
    if let Some(file) = &file {
        match writes.restore(file) {
            Ok(0) => {}
            Ok(n) => log::info!("dictation: {n} write(s) left waiting by the last run wait again"),
            Err(e) => {
                log::warn!(
                    "dictation: the writes left waiting by the last run couldn't be read: {e:#}"
                );
                told(
                    "The changes waiting to be saved from the last session weren't saved".into(),
                    format!("{e:#}"),
                );
            }
        }
    }
    let mut keep_failed = false;
    loop {
        let mut wake = None;
        match db() {
            Some(db) => {
                if changed.is_none() {
                    changed = Some(db.on_change());
                }
                let snap = view.current();
                if !snap.loaded || snap.changes != db.changes() {
                    // op-snap-M1: the count is bumped in SQLite's commit hook, before the commit
                    // is written. The worker (never the session) takes it under the writer's
                    // guard, so the reload reads every write it counts.
                    match load_at(&db, db.changes_landed()) {
                        Ok(fresh) => {
                            view.set(fresh);
                            if failures.loaded() {
                                loaded_again();
                            }
                        }
                        Err(e) => {
                            log::warn!("dictation: the store snapshot didn't load; the last one stays: {e:#}");
                            wake = Some(RELOAD_WAIT);
                            // vc-t17-snap-L3: one that keeps failing reaches the person once,
                            // and the takes don't tell it again.
                            if failures.failed(super::learn_queue::busy(&e)) {
                                view.mark_cold_told();
                                not_loaded(format!("{e:#}"));
                            }
                        }
                    }
                }
                writes.run(&db);
                // One notice per lost write: write_failed keeps each one named.
                for (what, cause) in writes.take_lost() {
                    told(what, cause);
                }
            }
            None => wake = Some(STORE_WAIT),
        }
        keep_waiting(&mut writes, file.as_deref(), &mut keep_failed, &mut told);
        retry = (writes.waiting() > 0).then(|| super::learn_queue::next_retry(retry));
        let wake = match (wake, retry) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let timer = wake.map_or_else(crossbeam_channel::never, crossbeam_channel::after);
        let signals = changed.clone().unwrap_or_else(crossbeam_channel::never);
        crossbeam_channel::select! {
            recv(jobs) -> job => match job {
                Ok(job) => {
                    writes.push(job);
                    while let Ok(job) = jobs.try_recv() {
                        writes.push(job);
                    }
                }
                Err(_) => {
                    // The app is closing: what waits is in the file for the next start.
                    keep_waiting(&mut writes, file.as_deref(), &mut keep_failed, &mut told);
                    if writes.waiting() > 0 {
                        log::info!(
                            "dictation: the app is closing; {} write(s) still wait for a busy database and run at the next start",
                            writes.waiting()
                        );
                    }
                    return;
                }
            },
            recv(signals) -> _ => {
                while signals.try_recv().is_ok() {}
            }
            recv(timer) -> _ => {}
        }
    }
}

/// Rewrites the waiting file when what waits changed. A failed write is told once (until one works
/// again): those changes would be lost if Whisper closed now.
fn keep_waiting(
    writes: &mut Writes,
    file: Option<&Path>,
    failed: &mut bool,
    told: &mut impl FnMut(String, String),
) {
    let Some(file) = file else { return };
    if !writes.take_changed() {
        return;
    }
    match writes.save(file) {
        Ok(()) => *failed = false,
        Err(e) => {
            log::warn!(
                "dictation: the writes waiting for a busy database couldn't be kept for the next start: {e:#}"
            );
            if !std::mem::replace(failed, true) {
                told(
                    format!(
                        "{} change(s) waiting for a busy database couldn't be kept in case Tellwright closes",
                        writes.waiting()
                    ),
                    format!("{e:#}"),
                );
            }
        }
    }
}

/// How often the worker looks for the store before it is open.
const STORE_WAIT: Duration = Duration::from_millis(250);
/// The wait before another try at a snapshot that didn't load.
const RELOAD_WAIT: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::tests::temp_db;
    use rusqlite::Connection;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use whisper_ai::store::Store;

    fn comment(text: &str) -> Comment {
        Comment {
            at: Utc::now(),
            draft: "Draft.".into(),
            text: text.into(),
        }
    }

    fn row(exe: &str, mode: &str) -> ModeRow {
        ModeRow {
            exe: exe.into(),
            title_contains: String::new(),
            mode: mode.into(),
            priority: 0,
        }
    }

    fn words(s: &Snap) -> Vec<String> {
        let mut all: Vec<String> = s.lexicon.entries.iter().map(|e| e.text.clone()).collect();
        all.sort();
        all
    }

    /// The test db, failing at once on a lock instead of waiting out its busy timeout.
    fn quick_db() -> (Db, tempfile::TempDir) {
        let (db, tmp) = temp_db();
        db.conn().busy_timeout(Duration::ZERO).unwrap();
        (db, tmp)
    }

    /// Another connection holding the write lock: every write from `db` gets SQLITE_BUSY.
    fn lock(tmp: &Path) -> Connection {
        let other = Connection::open(tmp.join("data").join("whisper.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        other
    }

    /// Waits up to 3 s for `f` to hold on the view's snapshot.
    fn eventually(view: &StoreView, f: impl Fn(&Snap) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if f(&view.current()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// The worker on its own thread, as the app runs it; drop the sender to stop it.
    fn worker(db: &Db, view: &StoreView) -> crossbeam_channel::Sender<Job> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (db, view) = (db.clone(), view.clone());
        std::thread::spawn(move || {
            run_worker(
                move || Some(db.clone()),
                view,
                rx,
                None,
                |_, _| {},
                |_| {},
                || {},
            )
        });
        tx
    }

    /// Waits up to 6 s for `f` to hold.
    fn within(f: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(6);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn capture_files(dir: &Path) -> usize {
        std::fs::read_dir(dir).map_or(0, |d| d.flatten().count())
    }

    #[test]
    fn d197_the_db_counts_its_commits_and_signals_them() {
        let (db, _tmp) = temp_db();
        let changed = db.on_change();
        let before = db.changes();
        db.set_setting("test.key", "on").unwrap();
        assert!(db.changes() > before, "a write is counted");
        assert!(changed.try_recv().is_ok(), "and signalled");
        let after_write = db.changes();
        db.setting("test.key").unwrap();
        db.list_modes().unwrap();
        assert_eq!(db.changes(), after_write, "a read isn't");
        db.set_rulesheet("email", "Be brief.").unwrap();
        assert!(db.changes() > after_write, "a rulesheet file write is");
    }

    #[test]
    fn d197_a_snapshot_holds_what_the_session_reads() {
        let (db, _tmp) = temp_db();
        db.word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        db.set_setting(super::super::app::BY_SOUND_KEY, "on")
            .unwrap();
        db.set_mode_table(&[row("outlook.exe", "email")]).unwrap();
        db.ensure_mode("notes").unwrap();
        db.add_comment("email", comment("Shorter.")).unwrap();
        db.set_setting(crate::ipc::settings::KEEP_DICTATIONS_KEY, "on")
            .unwrap();
        let s = load(&db).unwrap();
        assert!(s.loaded);
        assert_eq!(s.changes, db.changes());
        assert_eq!(words(&s), ["Oriven"]);
        assert!(s.lexicon.by_sound);
        assert_eq!(s.table, [row("outlook.exe", "email")]);
        assert!(s.modes.contains(&"email".to_string()), "{:?}", s.modes);
        assert!(s.modes.contains(&"notes".to_string()), "{:?}", s.modes);
        assert_eq!(
            s.comments("email")
                .into_iter()
                .map(|c| c.text)
                .collect::<Vec<_>>(),
            ["Shorter."]
        );
        assert!(s.comments("notes").is_empty());
        assert!(s.keep);
    }

    /// The words page on batch 1a: the hotword-only words (counted as used when said, VB's w-M3)
    /// are in the snapshot with the other words, loaded at start and again after a words write, so
    /// the take reads them without whisper.db.
    #[test]
    fn d197_the_snapshot_holds_the_hotword_only_words() {
        let seen =
            |s: &Snap| -> Vec<String> { s.lexicon.seen.iter().map(|e| e.text.clone()).collect() };
        let (db, _tmp) = temp_db();
        let hot = db.word_add("Parakeet", &[], Utc::now()).unwrap();
        db.conn()
            .execute("UPDATE lexicon SET kind = 'hotword' WHERE id = ?1", [hot])
            .unwrap();
        assert_eq!(seen(&load(&db).unwrap()), ["Parakeet"]);
        let view = StoreView::default();
        let _jobs = worker(&db, &view);
        assert!(eventually(&view, |s| seen(s) == ["Parakeet"]), "at start");
        let more = db.word_add("Tauri", &[], Utc::now()).unwrap();
        db.conn()
            .execute("UPDATE lexicon SET kind = 'hotword' WHERE id = ?1", [more])
            .unwrap();
        assert!(
            eventually(&view, |s| seen(s).len() == 2),
            "after a words write"
        );
    }

    #[test]
    fn d197_a_take_reads_the_snapshot_while_the_db_lock_is_held() {
        // The 30 s busy test's dictation clause, at the view: the Db mutex held by another
        // thread doesn't hold up any read the session makes.
        let (db, _tmp) = temp_db();
        db.word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        db.add_comment("email", comment("Shorter.")).unwrap();
        let view = StoreView::default();
        view.set(load(&db).unwrap());
        let (held_tx, held_rx) = mpsc::channel();
        let holder = db.clone();
        let hold = std::thread::spawn(move || {
            let _conn = holder.conn();
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });
        held_rx.recv().unwrap();
        let started = Instant::now();
        let s = view.current();
        let (got, notes) = (words(&s), s.comments("email"));
        assert!(started.elapsed() < Duration::from_millis(250));
        assert_eq!(got, ["Oriven"]);
        assert_eq!(notes.len(), 1);
        hold.join().unwrap();
    }

    #[test]
    fn d197_the_snapshot_loads_on_the_read_connection_while_the_writer_is_held() {
        // The CoS's check 3 (VB): a reload reads through the read connection, never behind the
        // writer's guard, so a long write can't hold the worker's reload up.
        let (db, _tmp) = temp_db();
        db.word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let holder = db.clone();
        let hold = std::thread::spawn(move || {
            let _conn = holder.conn();
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });
        held_rx.recv().unwrap();
        let started = Instant::now();
        let s = load(&db).unwrap();
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(500),
            "the load waited {took:?} for the writer"
        );
        assert_eq!(words(&s), ["Oriven"]);
        hold.join().unwrap();
    }

    #[test]
    fn d197_cold_start_is_the_default_mode_with_no_custom_words() {
        let s = StoreView::default().current();
        assert!(!s.loaded);
        assert!(s.lexicon.entries.is_empty());
        assert!(!s.lexicon.by_sound);
        assert!(s.table.is_empty(), "guess_mode then gives the default mode");
        assert!(!s.keep, "nothing is captured");
    }

    #[test]
    fn d197_a_load_that_keeps_failing_is_told_once() {
        // vc-t17-snap-L3: busy passes; a run of other failures is told once, at LOAD_FAILS_TOLD;
        // a load that works lets a later run be told again.
        let mut f = LoadFailures::default();
        for _ in 0..5 {
            assert!(!f.failed(true), "busy is never told");
        }
        let told: Vec<bool> = (0..5).map(|_| f.failed(false)).collect();
        let at = LOAD_FAILS_TOLD as usize - 1;
        assert_eq!(told.iter().filter(|t| **t).count(), 1, "{told:?}");
        assert!(told[at], "{told:?}");
        f.loaded();
        let again: Vec<bool> = (0..3).map(|_| f.failed(false)).collect();
        assert_eq!(again.iter().filter(|t| **t).count(), 1, "{again:?}");
    }

    #[test]
    fn d197_takes_tell_the_cold_notice_once_until_a_load() {
        // vc-t17-snap-L3: no notice per take while the words and modes stay unloaded.
        let view = StoreView::default();
        assert!(
            view.cold_notice(),
            "the first take that used the defaults tells"
        );
        assert!(!view.cold_notice(), "the next ones don't");
        view.set(Snap {
            loaded: true,
            ..Snap::default()
        });
        assert!(
            view.cold_notice(),
            "after a load, a later cold spell tells again"
        );
        let told = StoreView::default();
        told.mark_cold_told();
        assert!(!told.cold_notice(), "the worker already told the person");
    }

    #[test]
    fn d197_the_worker_tells_a_snapshot_that_keeps_failing_once() {
        // vc-t17-snap-L3: a failure that isn't busy (here a missing table) reaches the person
        // once, and the takes don't tell it again.
        let (db, tmp) = quick_db();
        let other = Connection::open(tmp.path().join("data").join("whisper.db")).unwrap();
        other
            .execute_batch("ALTER TABLE settings RENAME TO settings_gone")
            .unwrap();
        let told = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let view = StoreView::default();
        let (d, v, t) = (db.clone(), view.clone(), told.clone());
        std::thread::spawn(move || {
            run_worker(
                move || Some(d.clone()),
                v,
                rx,
                None,
                |_, _| {},
                move |cause| t.lock().unwrap().push(cause),
                || {},
            )
        });
        assert!(within(|| !told.lock().unwrap().is_empty()), "told");
        std::thread::sleep(RELOAD_WAIT + Duration::from_millis(700));
        let got = told.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "once: {got:?}");
        assert!(got[0].contains("settings"), "{got:?}");
        assert!(!view.current().loaded);
        assert!(!view.cold_notice(), "the takes don't tell it again");
        drop(tx);
    }

    /// vb-snapL3-L2: the notice that the words and modes can't be loaded says Whisper is still
    /// trying; once a load works it is cleared, once, and a load that works with nothing told
    /// clears nothing.
    #[test]
    fn vb_snapl3_l2_the_load_failing_notice_clears_once_a_load_works() {
        let (db, tmp) = quick_db();
        let other = Connection::open(tmp.path().join("data").join("whisper.db")).unwrap();
        other
            .execute_batch("ALTER TABLE settings RENAME TO settings_gone")
            .unwrap();
        let heard = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let view = StoreView::default();
        let (d, v, told, cleared) = (db.clone(), view.clone(), heard.clone(), heard.clone());
        std::thread::spawn(move || {
            run_worker(
                move || Some(d.clone()),
                v,
                rx,
                None,
                |_, _| {},
                move |_| told.lock().unwrap().push("told"),
                move || cleared.lock().unwrap().push("cleared"),
            )
        });
        assert!(within(|| !heard.lock().unwrap().is_empty()), "told");
        other
            .execute_batch("ALTER TABLE settings_gone RENAME TO settings")
            .unwrap();
        assert!(
            within(|| heard.lock().unwrap().len() == 2),
            "the notice clears once a load works: {:?}",
            heard.lock().unwrap()
        );
        assert!(view.current().loaded);
        db.word_add("Tauri", &["Torai".to_string()], Utc::now())
            .unwrap();
        assert!(eventually(&view, |s| words(s) == ["Tauri"]), "reloads");
        assert_eq!(
            *heard.lock().unwrap(),
            ["told", "cleared"],
            "cleared once; a later load clears nothing"
        );
        drop(tx);
    }

    #[test]
    fn d198_a_cold_start_never_clears_the_kept_dictations() {
        // Before the first load the switch is unknown, not off: a draft then keeps no capture
        // but deletes none either (as the start-up sweep keeps all under 7 days, VB LM-M1).
        assert!(!StoreView::default().current().clears_captures());
        let off = Snap {
            loaded: true,
            ..Snap::default()
        };
        assert!(off.clears_captures(), "loaded and off: cleared");
        let on = Snap {
            loaded: true,
            keep: true,
            ..Snap::default()
        };
        assert!(!on.clears_captures());
    }

    #[test]
    fn d197_a_value_written_through_ipc_is_what_the_next_take_reads() {
        // Planner 1b, fresh: each value, written as the IPC commands write it, reaches the
        // snapshot with no take asking for it.
        let (db, _tmp) = temp_db();
        let view = StoreView::default();
        let _jobs = worker(&db, &view);
        assert!(eventually(&view, |s| s.loaded), "loaded at start");
        db.word_add("Tauri", &["Torai".to_string()], Utc::now())
            .unwrap();
        assert!(eventually(&view, |s| words(s) == ["Tauri"]), "a word");
        db.set_mode_table(&[row("code.exe", "code")]).unwrap();
        assert!(
            eventually(&view, |s| s.table == [row("code.exe", "code")]
                && s.modes.contains(&"code".to_string())),
            "a mode"
        );
        db.add_comment("code", comment("Keep the backticks."))
            .unwrap();
        assert!(
            eventually(&view, |s| s.comments("code").len() == 1),
            "a comment"
        );
        crate::ipc::settings::set_keep_dictations_of(&db, true, &db.docs().join("debug")).unwrap();
        assert!(eventually(&view, |s| s.keep), "keep-dictations");
    }

    /// op-snap-M1: SQLite runs the commit hook, which counts and signals the write, before the
    /// commit is written. The reload it wakes must still read that commit: a snapshot that took
    /// the new count with the old rows would never load again until the next write.
    #[test]
    fn op_snap_m1_a_reload_woken_by_a_commit_reads_that_commit() {
        let (db, _tmp) = temp_db();
        let view = StoreView::default();
        let _jobs = worker(&db, &view);
        assert!(eventually(&view, |s| s.loaded), "loaded at start");
        // The worker's listener is signalled first; then the hook blocks on this full one, inside
        // the commit, until the test takes a signal.
        let stall = db.on_change_full();
        let before = db.changes();
        let writer = db.clone();
        let write =
            std::thread::spawn(move || writer.word_add("Quillfeather", &[], Utc::now()).unwrap());
        // Up to a second for a reload woken by the hook to take the new count while the commit
        // waits (with the fix, the reload waits for the commit instead).
        let end = Instant::now() + Duration::from_secs(1);
        let mut early = false;
        while Instant::now() < end && !early {
            early = view.current().changes > before;
            std::thread::sleep(Duration::from_millis(10));
        }
        stall.recv().unwrap();
        write.join().unwrap();
        assert!(
            eventually(&view, |s| words(s) == ["Quillfeather"]),
            "a reload woken by a commit read the database before the commit landed (it reloaded \
             early: {early})"
        );
    }

    #[test]
    fn d197_the_sessions_own_comment_and_mode_are_seen_at_once() {
        let view = StoreView::default();
        view.note_mode("notes");
        view.note_comment("notes", comment("Bullet points."));
        let s = view.current();
        assert!(s.modes.contains(&"notes".to_string()));
        assert_eq!(s.comments("notes").len(), 1);
    }

    #[test]
    fn d197_writes_wait_for_a_busy_db_in_order_and_land_after() {
        let (db, tmp) = quick_db();
        let id = db
            .word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        let mut w = Writes::default();
        let held = lock(tmp.path());
        w.push(Job::EnsureMode {
            mode: "meeting prep".into(),
        });
        w.push(Job::AddComment {
            mode: "notes".into(),
            c: comment("Bullet points."),
        });
        w.push(Job::WordsUsed {
            ids: vec![id],
            at: Utc::now(),
        });
        w.run(&db);
        assert_eq!(w.waiting(), 3, "busy: all wait");
        drop(held);
        w.run(&db);
        assert_eq!(w.waiting(), 0);
        assert!(w.take_lost().is_empty());
        assert!(db
            .list_modes()
            .unwrap()
            .contains(&"meeting prep".to_string()));
        assert_eq!(db.comments("notes").unwrap().len(), 1);
        let hits = db
            .words()
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .hits;
        assert_eq!(hits, 1, "counted once");
    }

    #[test]
    fn d197_a_write_that_finally_fails_is_told_in_the_users_words() {
        let (db, _tmp) = quick_db();
        let mut w = Writes::default();
        w.push(Job::AddComment {
            mode: "a/b".into(),
            c: comment("Shorter."),
        });
        w.run(&db);
        let lost = w.take_lost();
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].0, "Your comment on a a/b draft wasn't saved");
        assert!(
            lost[0].1.contains("a mode name can't contain"),
            "{}",
            lost[0].1
        );
        assert!(w.take_lost().is_empty(), "told once");
    }

    #[test]
    fn d197_writes_over_the_cap_drop_the_oldest_and_say_so() {
        let mut w = Writes::default();
        for n in 0..=WRITES_CAP {
            w.push(Job::EnsureMode {
                mode: format!("mode{n}"),
            });
        }
        assert_eq!(w.waiting(), WRITES_CAP);
        assert_eq!(
            w.take_lost(),
            [(
                "The new mode mode0 wasn't saved".to_string(),
                "too many changes waited for a busy database".to_string()
            )]
        );
    }

    #[test]
    fn d197_a_capture_is_written_only_while_keep_is_on_at_write_time() {
        // Planner 1b, keep off is honoured: the switch is read when the file is written, not
        // when the take started.
        let (db, tmp) = quick_db();
        let dir = tmp.path().join("debug");
        let capture = || Job::Capture {
            c: Box::new(live_miss::tests::capture()),
            dir: dir.clone(),
        };
        crate::ipc::settings::set_keep_dictations_of(&db, true, &dir).unwrap();
        let mut w = Writes::default();
        w.push(capture());
        w.run(&db);
        assert_eq!(capture_files(&dir), 1, "on: written");
        w.push(capture());
        crate::ipc::settings::set_keep_dictations_of(&db, false, &dir).unwrap();
        assert_eq!(capture_files(&dir), 0, "turning off deleted the first");
        w.run(&db);
        assert_eq!(
            capture_files(&dir),
            0,
            "queued while on, written after off: not written"
        );
        assert!(w.take_lost().is_empty(), "not a lost change");
    }

    #[test]
    fn d197_write_if_kept_checks_the_switch_under_the_capture_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("debug");
        let c = live_miss::tests::capture();
        let now = std::time::SystemTime::now();
        assert!(!live_miss::write_if_kept(&dir, &c, now, || Ok(false)).unwrap());
        assert_eq!(capture_files(&dir), 0);
        assert!(live_miss::write_if_kept(&dir, &c, now, || Ok(true)).unwrap());
        assert_eq!(capture_files(&dir), 1);
        assert!(live_miss::write_if_kept(&dir, &c, now, || anyhow::bail!("busy")).is_err());
        assert_eq!(capture_files(&dir), 1, "no switch read, no file");
    }

    #[test]
    fn d197_the_worker_retries_a_busy_write_on_its_own() {
        let (db, tmp) = quick_db();
        let view = StoreView::default();
        let jobs = worker(&db, &view);
        assert!(eventually(&view, |s| s.loaded));
        let held = lock(tmp.path());
        jobs.send(Job::EnsureMode {
            mode: "meeting prep".into(),
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
        let end = Instant::now() + Duration::from_secs(6);
        while Instant::now() < end
            && !db
                .list_modes()
                .unwrap()
                .contains(&"meeting prep".to_string())
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            db.list_modes()
                .unwrap()
                .contains(&"meeting prep".to_string()),
            "stored by the retry, no new job needed"
        );
    }

    #[test]
    fn d197_writes_still_waiting_are_kept_across_a_quit() {
        // vc-t17-snap-M2: a new mode, a comment and a use count still waiting at quit are written
        // by the next start, as the learns are. A kept dictation is never put in the file.
        let (db, tmp) = quick_db();
        let file = tmp.path().join(WAITING_FILE);
        let id = db
            .word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        let held = lock(tmp.path());
        let mut w = Writes::default();
        w.push(Job::EnsureMode {
            mode: "meeting prep".into(),
        });
        w.push(Job::AddComment {
            mode: "notes".into(),
            c: comment("Bullet points."),
        });
        w.push(Job::WordsUsed {
            ids: vec![id],
            at: Utc::now(),
        });
        w.push(Job::Capture {
            c: Box::new(live_miss::tests::capture()),
            dir: tmp.path().join("debug"),
        });
        w.run(&db);
        assert_eq!(w.waiting(), 4, "busy: all wait");
        w.save(&file).unwrap();
        drop(w);
        drop(held);
        let mut next = Writes::default();
        assert_eq!(next.restore(&file).unwrap(), 3, "not the kept dictation");
        next.run(&db);
        assert_eq!(next.waiting(), 0);
        assert!(next.take_lost().is_empty());
        assert!(db
            .list_modes()
            .unwrap()
            .contains(&"meeting prep".to_string()));
        let notes = db.comments("notes").unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].text, "Bullet points.");
        assert_eq!(notes[0].draft, "Draft.");
        let hits = db
            .words()
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .hits;
        assert_eq!(hits, 1);
        next.save(&file).unwrap();
        assert!(!file.exists(), "nothing waits: no file");
    }

    #[test]
    fn d197_a_waiting_write_that_landed_before_a_crash_is_not_replayed() {
        // vc-t17-snap-L4: the writes waited (kept in the file), then landed, and the app crashed
        // before the file was rewritten. The next start reads them again: they mustn't count a use
        // twice or save the comment twice. A use after them is still counted.
        let (db, tmp) = quick_db();
        let file = tmp.path().join(WAITING_FILE);
        let id = db
            .word_add("Oriven", &["Orivage".to_string()], Utc::now())
            .unwrap();
        let used = Utc::now();
        let mut w = Writes::default();
        w.push(Job::AddComment {
            mode: "notes".into(),
            c: comment("Bullet points."),
        });
        w.push(Job::WordsUsed {
            ids: vec![id],
            at: used,
        });
        w.save(&file).unwrap();
        w.run(&db);
        assert_eq!(w.waiting(), 0, "they landed");
        // The crash: the file still lists them.
        drop(w);
        let mut next = Writes::default();
        assert_eq!(next.restore(&file).unwrap(), 2);
        next.run(&db);
        assert_eq!(next.waiting(), 0);
        assert!(next.take_lost().is_empty());
        let hits = |db: &Db| db.word(id).unwrap().unwrap().hits;
        assert_eq!(hits(&db), 1, "the use is counted once");
        assert_eq!(
            db.comments("notes").unwrap().len(),
            1,
            "the comment is saved once"
        );
        // A later use, and the same comment made again later, are new.
        next.push(Job::WordsUsed {
            ids: vec![id],
            at: used + chrono::Duration::seconds(1),
        });
        next.push(Job::AddComment {
            mode: "notes".into(),
            c: Comment {
                at: Utc::now() + chrono::Duration::seconds(1),
                ..comment("Bullet points.")
            },
        });
        next.run(&db);
        assert_eq!(hits(&db), 2);
        assert_eq!(db.comments("notes").unwrap().len(), 2);
    }

    #[test]
    fn d197_a_kept_dictation_alone_leaves_no_waiting_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(WAITING_FILE);
        std::fs::write(&file, b"[]").unwrap();
        let mut w = Writes::default();
        w.push(Job::Capture {
            c: Box::new(live_miss::tests::capture()),
            dir: tmp.path().join("debug"),
        });
        w.save(&file).unwrap();
        assert!(!file.exists(), "a kept dictation never waits on disk");
    }

    #[test]
    fn d197_the_worker_keeps_what_waits_when_the_app_quits_and_runs_it_next_start() {
        let (db, tmp) = quick_db();
        let file = tmp.path().join(WAITING_FILE);
        let held = lock(tmp.path());
        let (tx, rx) = crossbeam_channel::unbounded();
        let (first, f1) = (db.clone(), file.clone());
        let run = std::thread::spawn(move || {
            run_worker(
                move || Some(first.clone()),
                StoreView::default(),
                rx,
                Some(f1),
                |_, _| {},
                |_| {},
                || {},
            )
        });
        tx.send(Job::AddComment {
            mode: "notes".into(),
            c: comment("Bullet points."),
        })
        .unwrap();
        assert!(within(|| file.exists()), "kept while it waits");
        // The quit: the session's sender goes, and the worker ends.
        drop(tx);
        run.join().unwrap();
        assert!(file.exists(), "still kept after the quit");
        drop(held);
        // The next start runs it, then the file goes.
        let (tx, rx) = crossbeam_channel::unbounded();
        let (second, f2) = (db.clone(), file.clone());
        std::thread::spawn(move || {
            run_worker(
                move || Some(second.clone()),
                StoreView::default(),
                rx,
                Some(f2),
                |_, _| {},
                |_| {},
                || {},
            )
        });
        assert!(within(|| db.comments("notes").unwrap().len() == 1));
        assert!(within(|| !file.exists()), "nothing waits: no file");
        drop(tx);
    }
}
