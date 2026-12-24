//! Corrections whose learn found the database busy (SQLITE_BUSY or SQLITE_LOCKED), kept in memory
//! and retried on the next learn or on the learn worker's own timer, so a word isn't lost to a lock
//! (VC, #17 Low; Planner and CoS; d197 vc-t17-paste-M1). What waits is also kept in one
//! file in the app's data folder, so a quit doesn't lose it: the next start learns it. No log line
//! quotes a word.

use crate::ipc::settings::WordSource;
use crate::store::db::Db;
use crate::store::words::Learned;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How many times learning from drafts has been turned off since the app started
/// (vc-t17-learn-L1).
static LEARNING_OFFS: AtomicU64 = AtomicU64::new(0);

/// Notes that learning from drafts was just turned off (`set_words_learning_of`). The words that
/// wait in the app's waiting file are forgotten now, too: none stay on disk once it is off.
pub(crate) fn note_learning_off() {
    LEARNING_OFFS.fetch_add(1, Ordering::SeqCst);
    if let Some(path) = WAITING_PATH.get() {
        forget_waiting(path);
    }
}

/// The off count now, for [`LearnQueue::save`].
pub(crate) fn learning_offs() -> u64 {
    LEARNING_OFFS.load(Ordering::SeqCst)
}

/// The app's waiting file, set once by the learn worker (never in tests, so a test never touches
/// the user's data folder).
pub(crate) static WAITING_PATH: std::sync::OnceLock<std::path::PathBuf> =
    std::sync::OnceLock::new();

/// Held across a save's check and write, and by [`forget_waiting`], so a turn-off can't fall
/// between them and leave words on disk.
static WAITING_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Deletes the waiting file: learning was turned off.
pub(crate) fn forget_waiting(path: &Path) {
    let _file = WAITING_FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    match std::fs::remove_file(path) {
        Ok(()) => log::info!(
            "dictation: learning from drafts is off; the waiting corrections were forgotten"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("dictation: the waiting corrections' file wasn't deleted: {e:#}"),
    }
}

/// Learning from drafts as one learn sees it: `on`, and how many times it had been turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Learning {
    pub(crate) on: bool,
    pub(crate) offs: u64,
}

impl Learning {
    /// The switch as just read, with the off count read after it.
    pub(crate) fn now(on: bool) -> Self {
        Learning {
            on,
            offs: LEARNING_OFFS.load(Ordering::SeqCst),
        }
    }
}

/// d197: a word whose learn finally failed, and why (the last error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lost {
    pub(crate) word: String,
    pub(crate) cause: String,
}

/// d197: the words lost in one report as one notice for `notices::write_failed`: (what wasn't
/// saved, as the user's sentence, and the last cause). One word is "The word W wasn't saved to
/// your word list"; several are one line, "N learned words (W1, W2, ...) weren't saved to your
/// word list".
pub(crate) fn lost_notice(lost: &[Lost]) -> Option<(String, String)> {
    let last = lost.last()?;
    let what = match lost {
        [one] => format!("The word {} wasn't saved to your word list", one.word),
        many => {
            let words: Vec<&str> = many.iter().map(|l| l.word.as_str()).collect();
            format!(
                "{} learned words ({}) weren't saved to your word list",
                many.len(),
                words.join(", ")
            )
        }
    };
    Some((what, last.cause.clone()))
}

/// The most corrections that wait; one more drops the oldest.
pub(crate) const LEARN_QUEUE_CAP: usize = 16;

/// d197 (vc-t17-paste-M1): the learn worker's first wait before it retries what waits on its own.
pub(crate) const RETRY_FIRST: Duration = Duration::from_secs(2);
/// The longest wait between two retries.
pub(crate) const RETRY_MAX: Duration = Duration::from_secs(60);

/// The wait before the learn worker's next retry, after `last` (None: the first): 2 s, then twice
/// the last, at most a minute.
pub(crate) fn next_retry(last: Option<Duration>) -> Duration {
    last.map_or(RETRY_FIRST, |d| (d * 2).min(RETRY_MAX))
}

/// The file in the app's data folder that keeps what waits across a quit.
pub(crate) const WAITING_FILE: &str = "learn-waiting.json";

/// One waiting correction as kept in [`WAITING_FILE`].
#[derive(Serialize, Deserialize)]
struct Saved {
    heard: String,
    text: String,
    source: WordSource,
    at: String,
}

/// One correction that found the database busy, with the time it was made.
struct Pending {
    heard: String,
    text: String,
    source: WordSource,
    at: DateTime<Utc>,
}

/// The corrections waiting for a database that was busy, oldest first.
#[derive(Default)]
pub(crate) struct LearnQueue {
    pending: VecDeque<Pending>,
    /// The off count the last learn saw: a different one means learning went off in between.
    offs: u64,
    /// d197: the words whose learn finally failed, for the notice (`take_lost`).
    lost: Vec<Lost>,
    /// Every `word_learn` this queue made, for the tests.
    #[cfg(test)]
    attempts: usize,
}

impl LearnQueue {
    /// Learns one correction of `heard` to `text` (`Db::word_learn`), after first retrying what
    /// waits, oldest first. A busy database keeps the correction waiting, and the answer is `None`
    /// for now; any other error is logged, and the word reported lost (`take_lost`, d197). With
    /// learning from drafts off nothing is learned, and what waits is dropped: the person turned it
    /// off. So is what waits
    /// when it went off and back on since the last learn (the off count moved; vc-t17-learn-L1).
    /// When the retry finds the database still busy, the new correction waits behind it untried,
    /// so one learn waits out at most one busy timeout, as before the queue (vc-t17-learn-L2).
    /// A retried correction is stored silently: its dictation is long gone, so it has no card.
    pub(crate) fn learn(
        &mut self,
        db: &Db,
        learning: Learning,
        heard: &str,
        text: &str,
        source: WordSource,
        now: DateTime<Utc>,
    ) -> Option<Learned> {
        if !self.follow(learning) {
            return None;
        }
        let new = Pending {
            heard: heard.to_string(),
            text: text.to_string(),
            source,
            at: now,
        };
        if self.retry(db) {
            self.keep(new);
            return None;
        }
        match self.word_learn(db, heard, text, source, now) {
            Ok(learned) => Some(learned),
            Err(e) if busy(&e) => {
                self.keep(new);
                None
            }
            Err(e) => {
                log::warn!("dictation: a correction wasn't learned: {e:#}");
                self.lost.push(Lost {
                    word: text.to_string(),
                    cause: format!("{e:#}"),
                });
                None
            }
        }
    }

    /// How many corrections wait.
    pub(crate) fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// The words that wait, oldest first, for a notice when they can't be kept across a quit.
    pub(crate) fn waiting_words(&self) -> Vec<String> {
        self.pending.iter().map(|p| p.text.clone()).collect()
    }

    /// d197: the learn worker's own retry of what waits, with no new edit (vc-t17-paste-M1). The
    /// switch is honoured as in [`LearnQueue::learn`]: off, or turned off since, drops what waits.
    pub(crate) fn retry_waiting(&mut self, db: &Db, learning: Learning) {
        if self.follow(learning) {
            self.retry(db);
        }
    }

    /// d197: an edit's corrections whose learning switches couldn't be read wait, untried, for the
    /// retry, which reads the switches again (vc-t17-paste-M1); the cap holds as for a busy learn.
    pub(crate) fn wait_all(
        &mut self,
        fixes: Vec<(String, String)>,
        source: WordSource,
        now: DateTime<Utc>,
    ) {
        for (heard, text) in fixes {
            self.keep(Pending {
                heard,
                text,
                source,
                at: now,
            });
        }
    }

    /// Keeps what waits in `path` for the next start, or removes the file when nothing waits (so
    /// no word stays on disk once all are learned). `offs` reads the off count now
    /// ([`learning_offs`]), under the file's lock: if learning went off since the queue last
    /// looked, what waits is dropped first, never written back.
    pub(crate) fn save(&mut self, path: &Path, offs: impl FnOnce() -> u64) -> anyhow::Result<()> {
        // Under the file's lock, with the count read here: a turn-off (count, then delete under
        // this lock) either comes first, so the moved count drops what waits, or after, and
        // deletes what was written.
        let _file = WAITING_FILE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let offs = offs();
        if offs != self.offs {
            self.offs = offs;
            self.drop_waiting("was turned off since the last correction");
        }
        if self.pending.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let saved: Vec<Saved> = self
            .pending
            .iter()
            .map(|p| Saved {
                heard: p.heard.clone(),
                text: p.text.clone(),
                source: p.source,
                at: crate::store::db::ts(&p.at),
            })
            .collect();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written whole, then moved over the last: a crash mid-write never leaves half a file.
        let part = path.with_extension("json.part");
        std::fs::write(&part, serde_json::to_vec(&saved)?)?;
        std::fs::rename(&part, path)?;
        Ok(())
    }

    /// At start: what the last run left waiting in `path`, put back to wait for the retry; how
    /// many. No file is none; a file that can't be read is an error (the caller tells the user).
    pub(crate) fn restore(&mut self, path: &Path) -> anyhow::Result<usize> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let saved: Vec<Saved> = serde_json::from_slice(&bytes)?;
        let back = saved
            .into_iter()
            .map(|s| -> anyhow::Result<Pending> {
                let at = DateTime::parse_from_rfc3339(&s.at)?.with_timezone(&Utc);
                Ok(Pending {
                    heard: s.heard,
                    text: s.text,
                    source: s.source,
                    at,
                })
            })
            .collect::<anyhow::Result<Vec<Pending>>>()?;
        let n = back.len();
        for p in back {
            self.keep(p);
        }
        Ok(n)
    }

    /// Follows the learning switch as one learn sees it: false when learning is off. Off, or turned
    /// off since the last learn (the off count moved; vc-t17-learn-L1), drops what waits: the
    /// person turned it off.
    fn follow(&mut self, learning: Learning) -> bool {
        if learning.offs != self.offs {
            self.offs = learning.offs;
            self.drop_waiting("was turned off since the last correction");
        }
        if !learning.on {
            self.drop_waiting("is off");
        }
        learning.on
    }

    /// The words whose learn finally failed since the last call, for the d197 notice: the oldest
    /// dropped at the cap, and a correction (new or waiting) that met another error.
    pub(crate) fn take_lost(&mut self) -> Vec<Lost> {
        std::mem::take(&mut self.lost)
    }

    /// Learns what waits, oldest first, until the database is busy again: true when it was.
    fn retry(&mut self, db: &Db) -> bool {
        while let Some(p) = self.pending.pop_front() {
            match self.word_learn(db, &p.heard, &p.text, p.source, p.at) {
                Ok(_) => {}
                Err(e) if busy(&e) => {
                    self.pending.push_front(p);
                    return true;
                }
                Err(e) => {
                    log::warn!("dictation: a waiting correction wasn't learned: {e:#}");
                    self.lost.push(Lost {
                        word: p.text,
                        cause: format!("{e:#}"),
                    });
                }
            }
        }
        false
    }

    fn drop_waiting(&mut self, why: &str) {
        if !self.pending.is_empty() {
            log::info!(
                "dictation: learning from drafts {why}; {} waiting correction(s) dropped",
                self.pending.len()
            );
            self.pending.clear();
        }
    }

    fn word_learn(
        &mut self,
        db: &Db,
        heard: &str,
        text: &str,
        source: WordSource,
        at: DateTime<Utc>,
    ) -> anyhow::Result<Learned> {
        #[cfg(test)]
        {
            self.attempts += 1;
        }
        db.word_learn(heard, text, source, at)
    }

    fn keep(&mut self, p: Pending) {
        if self.pending.len() >= LEARN_QUEUE_CAP {
            if let Some(oldest) = self.pending.pop_front() {
                self.lost.push(Lost {
                    word: oldest.text,
                    cause: "the learn queue was full".into(),
                });
            }
            log::warn!(
                "dictation: {LEARN_QUEUE_CAP} corrections already wait for a busy database; the oldest was dropped"
            );
        }
        log::info!("dictation: a correction waits to be learned");
        self.pending.push_back(p);
    }
}

/// SQLITE_BUSY or SQLITE_LOCKED anywhere in the error's chain.
pub(crate) fn busy(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<rusqlite::Error>()
            .and_then(rusqlite::Error::sqlite_error_code)
            .is_some_and(|code| {
                matches!(
                    code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::tests::temp_db;
    use chrono::TimeZone;
    use rusqlite::Connection;
    use std::path::Path;
    use std::time::Duration;

    /// Learning on, never turned off (explicit counts: the global one is shared by every test).
    fn on() -> Learning {
        Learning { on: true, offs: 0 }
    }

    fn off() -> Learning {
        Learning { on: false, offs: 0 }
    }

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap() + chrono::Duration::minutes(minute)
    }

    /// The test db, failing at once on a lock instead of waiting out its busy timeout.
    fn quick_db() -> (Db, tempfile::TempDir) {
        let (db, tmp) = temp_db();
        db.conn().busy_timeout(Duration::ZERO).unwrap();
        (db, tmp)
    }

    /// Another connection holding the write lock, as another part of the app mid-write: every
    /// write from `db` gets SQLITE_BUSY until it is dropped.
    fn lock(tmp: &Path) -> Connection {
        let other = Connection::open(tmp.join("data").join("whisper.db")).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        other
    }

    fn spellings(db: &Db) -> Vec<String> {
        let mut all: Vec<String> = db.words().unwrap().into_iter().map(|w| w.text).collect();
        all.sort();
        all
    }

    #[test]
    fn a_busy_learn_waits_and_the_next_learn_stores_it() {
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        let got = q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        assert_eq!(got, None, "nothing learned yet");
        assert_eq!(q.waiting(), 1);
        drop(held);
        assert!(spellings(&db).is_empty(), "nothing stored while busy");
        let got = q.learn(&db, on(), "Torai", "Tauri", WordSource::Draft, at(1));
        assert!(matches!(got, Some(Learned::Suggested(_))), "{got:?}");
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven", "Tauri"]);
    }

    #[test]
    fn still_busy_keeps_them_in_order() {
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        q.learn(&db, on(), "Torai", "Tauri", WordSource::AfterPaste, at(1));
        assert_eq!(q.waiting(), 2, "the retry found it busy too: both wait");
        assert_eq!(
            q.pending.iter().map(|p| p.at).collect::<Vec<_>>(),
            [at(0), at(1)]
        );
        drop(held);
        q.learn(&db, on(), "Volcan", "Vulkan", WordSource::Draft, at(2));
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven", "Tauri", "Vulkan"]);
        // Each keeps its own source.
        let tauri = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "Tauri")
            .unwrap();
        assert_eq!(tauri.source, WordSource::AfterPaste);
    }

    #[test]
    fn learning_turned_off_drops_what_waits() {
        // Planner: words queued before the person turned learning from drafts off are never
        // stored, not even once learning is back on.
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        assert_eq!(q.waiting(), 1);
        drop(held);
        let got = q.learn(&db, off(), "Volcan", "Vulkan", WordSource::Draft, at(1));
        assert_eq!(got, None, "learning is off");
        assert_eq!(q.waiting(), 0, "dropped, not kept for later");
        assert!(spellings(&db).is_empty());
        let got = q.learn(&db, on(), "Torai", "Tauri", WordSource::Draft, at(2));
        assert!(matches!(got, Some(Learned::Suggested(_))), "{got:?}");
        assert_eq!(spellings(&db), ["Tauri"], "only the new word");
    }

    #[test]
    fn at_most_sixteen_wait_and_the_oldest_goes_first() {
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        for m in 0..=LEARN_QUEUE_CAP as i64 {
            q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(m));
        }
        assert_eq!(q.waiting(), LEARN_QUEUE_CAP);
        assert_eq!(
            q.pending.front().map(|p| p.at),
            Some(at(1)),
            "at(0) dropped"
        );
        assert_eq!(
            q.pending.back().map(|p| p.at),
            Some(at(LEARN_QUEUE_CAP as i64))
        );
        drop(held);
        q.learn(&db, on(), "Torai", "Tauri", WordSource::Draft, at(100));
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven", "Tauri"]);
    }

    #[test]
    fn a_refused_correction_is_not_kept() {
        // Only a busy database waits: a refused correction (a common word) is done with.
        let (db, _tmp) = quick_db();
        let mut q = LearnQueue::default();
        let got = q.learn(&db, on(), "the", "then", WordSource::Draft, at(0));
        assert_eq!(got, Some(Learned::Refused));
        assert_eq!(q.waiting(), 0);
    }

    #[test]
    fn learning_turned_off_and_on_between_learns_drops_what_waits() {
        // vc-t17-learn-L1: off and back on with no correction in between still drops the words
        // that waited from before it went off.
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        assert_eq!(q.waiting(), 1);
        drop(held);
        let back_on = Learning { on: true, offs: 1 };
        let got = q.learn(&db, back_on, "Torai", "Tauri", WordSource::Draft, at(1));
        assert!(matches!(got, Some(Learned::Suggested(_))), "{got:?}");
        assert_eq!(q.waiting(), 0);
        assert_eq!(
            spellings(&db),
            ["Tauri"],
            "only the word made after it came back on"
        );
    }

    #[test]
    fn turning_learning_off_in_settings_is_noted() {
        let (db, _tmp) = temp_db();
        let before = Learning::now(true).offs;
        crate::ipc::settings::set_words_learning_of(&db, false, None).unwrap();
        assert!(Learning::now(true).offs > before, "the off count moved");
    }

    #[test]
    fn a_busy_retry_queues_the_new_correction_without_trying_it() {
        // vc-t17-learn-L2: while the database stays busy, one learn waits out one busy answer
        // at most (the retry's), as before the queue; the new correction waits behind it.
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        assert_eq!(q.attempts, 1);
        let got = q.learn(&db, on(), "Torai", "Tauri", WordSource::Draft, at(1));
        assert_eq!(got, None);
        assert_eq!(
            q.attempts, 2,
            "one try for this learn: the retry, not the new correction"
        );
        assert_eq!(
            q.pending.iter().map(|p| p.at).collect::<Vec<_>>(),
            [at(0), at(1)]
        );
        drop(held);
        q.learn(&db, on(), "Volcan", "Vulkan", WordSource::Draft, at(2));
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven", "Tauri", "Vulkan"]);
    }

    #[test]
    fn d197_the_oldest_dropped_at_the_cap_is_reported_lost() {
        // d197: a word is never dropped in silence; the person is told.
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Volcan", "Vulkan", WordSource::Draft, at(0));
        for m in 1..LEARN_QUEUE_CAP as i64 {
            q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(m));
        }
        assert!(q.take_lost().is_empty(), "nothing lost at the cap");
        q.learn(&db, on(), "Torai", "Tauri", WordSource::Draft, at(99));
        assert_eq!(
            q.take_lost(),
            [Lost {
                word: "Vulkan".into(),
                cause: "the learn queue was full".into()
            }],
            "the oldest, by the word it would have stored, and why"
        );
        assert!(q.take_lost().is_empty(), "told once");
        drop(held);
    }

    #[test]
    fn d197_the_worker_retries_after_2_s_then_doubles_up_to_a_minute() {
        let secs = Duration::from_secs;
        assert_eq!(next_retry(None), secs(2));
        assert_eq!(next_retry(Some(secs(2))), secs(4));
        assert_eq!(next_retry(Some(secs(16))), secs(32));
        assert_eq!(next_retry(Some(secs(32))), secs(60), "capped at a minute");
        assert_eq!(next_retry(Some(secs(60))), secs(60));
    }

    #[test]
    fn d197_a_waiting_word_is_stored_by_the_timer_retry_with_no_new_edit() {
        // vc-t17-paste-M1: no next edit has to come for a busy word to be stored.
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        q.retry_waiting(&db, on());
        assert_eq!(q.waiting(), 1, "still busy: it keeps waiting");
        drop(held);
        q.retry_waiting(&db, on());
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven"]);
        assert!(q.take_lost().is_empty(), "stored, not lost");
    }

    #[test]
    fn d197_a_timer_retry_with_learning_off_drops_what_waits() {
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        drop(held);
        q.retry_waiting(&db, off());
        assert_eq!(q.waiting(), 0, "the person turned learning off");
        assert!(spellings(&db).is_empty());
        let (db, tmp) = quick_db();
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        drop(held);
        q.retry_waiting(&db, Learning { on: true, offs: 1 });
        assert_eq!(q.waiting(), 0, "turned off and back on since: dropped too");
        assert!(spellings(&db).is_empty());
    }

    #[test]
    fn d197_fixes_whose_switch_read_failed_wait_for_the_timer_retry() {
        // vc-t17-paste-M1: a failed read of the learning switches no longer drops the edit's
        // corrections with a log line; they wait, untried, and the retry reads the switches again.
        let (db, _tmp) = quick_db();
        let mut q = LearnQueue::default();
        let fixes = vec![
            ("Orivage".to_string(), "Oriven".to_string()),
            ("Torai".to_string(), "Tauri".to_string()),
        ];
        q.wait_all(fixes, WordSource::Draft, at(0));
        assert_eq!(q.waiting(), 2);
        assert_eq!(q.attempts, 0, "untried");
        q.retry_waiting(&db, on());
        assert_eq!(q.waiting(), 0);
        assert_eq!(spellings(&db), ["Oriven", "Tauri"]);
    }

    #[test]
    fn d197_fixes_whose_switch_read_failed_keep_the_cap() {
        let mut q = LearnQueue::default();
        let fixes = (0..=LEARN_QUEUE_CAP)
            .map(|n| ("heard".to_string(), format!("Word{n}")))
            .collect();
        q.wait_all(fixes, WordSource::Draft, at(0));
        assert_eq!(q.waiting(), LEARN_QUEUE_CAP);
        assert_eq!(
            q.take_lost(),
            [Lost {
                word: "Word0".into(),
                cause: "the learn queue was full".into()
            }]
        );
    }

    #[test]
    fn d197_what_waits_at_quit_is_learned_at_the_next_start() {
        // vc-t17-paste-M1: a quit doesn't lose what waits; the next start learns it.
        let (db, tmp) = quick_db();
        let file = tmp.path().join(WAITING_FILE);
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        q.learn(&db, on(), "Torai", "Tauri", WordSource::AfterPaste, at(1));
        q.save(&file, || 0).unwrap();
        drop(q);
        drop(held);
        let mut next = LearnQueue::default();
        assert_eq!(next.restore(&file).unwrap(), 2);
        assert_eq!(
            next.pending.iter().map(|p| p.at).collect::<Vec<_>>(),
            [at(0), at(1)],
            "in order, with their times"
        );
        next.retry_waiting(&db, on());
        assert_eq!(spellings(&db), ["Oriven", "Tauri"]);
        let tauri = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "Tauri")
            .unwrap();
        assert_eq!(tauri.source, WordSource::AfterPaste, "its own source");
        next.save(&file, || 0).unwrap();
        assert!(
            !file.exists(),
            "all learned: the file is gone, no word stays on disk"
        );
    }

    #[test]
    fn d197_learning_turned_off_forgets_the_waiting_file_before_a_quit() {
        // CoS: off, then quit, then start: nothing is learned, and no word stays on disk.
        let (db, tmp) = quick_db();
        let file = tmp.path().join(WAITING_FILE);
        let mut q = LearnQueue::default();
        let held = lock(tmp.path());
        q.learn(&db, on(), "Orivage", "Oriven", WordSource::Draft, at(0));
        q.save(&file, || 0).unwrap();
        assert!(file.exists());
        // What turning learning off does (`note_learning_off` with the app's file).
        forget_waiting(&file);
        assert!(!file.exists(), "forgotten at once");
        // The worker's next save sees the off count moved: dropped, not written back.
        q.save(&file, || 1).unwrap();
        assert!(!file.exists(), "not written back");
        assert_eq!(q.waiting(), 0);
        drop(q);
        drop(held);
        // The next start.
        let mut next = LearnQueue::default();
        assert_eq!(next.restore(&file).unwrap(), 0);
        next.retry_waiting(&db, on());
        assert!(spellings(&db).is_empty(), "nothing learned");
    }

    #[test]
    fn d197_no_waiting_file_is_nothing_and_a_broken_one_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(WAITING_FILE);
        let mut q = LearnQueue::default();
        assert_eq!(q.restore(&file).unwrap(), 0);
        std::fs::write(&file, b"not json").unwrap();
        assert!(q.restore(&file).is_err(), "the caller tells the user");
        assert_eq!(q.waiting(), 0);
    }

    #[test]
    fn d197_lost_words_make_one_notice_in_fe1s_words() {
        assert_eq!(lost_notice(&[]), None, "nothing lost, no notice");
        let full = |w: &str| Lost {
            word: w.into(),
            cause: "the learn queue was full".into(),
        };
        // fe1's write_failed takes what was lost as the user's sentence ("The meeting name
        // wasn't saved"), and adds ": cause" itself.
        assert_eq!(
            lost_notice(&[full("Vulkan")]),
            Some((
                "The word Vulkan wasn't saved to your word list".to_string(),
                "the learn queue was full".to_string()
            ))
        );
        let disk = Lost {
            word: "Tauri".into(),
            cause: "disk I/O error".into(),
        };
        assert_eq!(
            lost_notice(&[full("Vulkan"), full("Oriven"), disk]),
            Some((
                "3 learned words (Vulkan, Oriven, Tauri) weren't saved to your word list"
                    .to_string(),
                "disk I/O error".to_string()
            )),
            "one notice for several, with the last cause"
        );
    }
}
