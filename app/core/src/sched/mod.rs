//! The one scheduler. Ticks only in work mode, catches up overdue jobs and marks them late.

use crate::store::db::{Db, JobRow};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use whisper_ai::clock::Clock;

/// A recurring job: its kind (the `jobs` row key), how often it runs, and what it does.
pub struct JobSpec {
    pub kind: String,
    pub every: Duration,
    pub run: Box<dyn Fn() -> anyhow::Result<()> + Send + Sync>,
}

/// After a failed (or panicking) run, the job tries again this soon rather than a whole period
/// later (VB M2), unless its next regular run comes first.
pub const RETRY_AFTER: chrono::Duration = chrono::Duration::minutes(10);

/// The scheduler. Its job times live in the `jobs` table, so they survive restarts.
pub struct Scheduler {
    clock: Arc<dyn Clock>,
    db: Db,
    jobs: Mutex<Vec<Arc<JobSpec>>>,
}

impl Scheduler {
    pub fn new(clock: Arc<dyn Clock>, db: Db) -> Scheduler {
        Scheduler {
            clock,
            db,
            jobs: Mutex::new(Vec::new()),
        }
    }

    pub fn add(&self, spec: JobSpec) {
        let stored = self.db.job(&spec.kind).unwrap_or_else(|e| {
            log::error!("scheduler: reading job {}: {e:#}", spec.kind);
            None
        });
        if stored.as_ref().and_then(|r| r.next_run).is_none() {
            let row = JobRow {
                kind: spec.kind.clone(),
                next_run: Some(self.clock.now() + period(&spec)),
                last_run: stored.and_then(|r| r.last_run),
                late: false,
            };
            if let Err(e) = self.db.set_job(&row) {
                log::error!("scheduler: saving job {}: {e:#}", spec.kind);
            }
        }
        self.lock().push(Arc::new(spec));
    }

    pub fn kinds(&self) -> Vec<String> {
        self.lock().iter().map(|j| j.kind.clone()).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Arc<JobSpec>>> {
        self.jobs.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn tick(&self) {
        let now = self.clock.now();
        // Jobs run without the list locked, so a job may add another (VB L5).
        let jobs: Vec<Arc<JobSpec>> = self.lock().clone();
        for spec in jobs.iter() {
            let row = match self.db.job(&spec.kind) {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(e) => {
                    log::error!("scheduler: reading job {}: {e:#}", spec.kind);
                    continue;
                }
            };
            let Some(due) = row.next_run else { continue };
            if due > now {
                continue;
            }
            let ok = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (spec.run)())) {
                Ok(Ok(())) => true,
                Ok(Err(e)) => {
                    log::error!("scheduler: job {} failed: {e:#}", spec.kind);
                    false
                }
                Err(_) => {
                    log::error!("scheduler: job {} panicked", spec.kind);
                    false
                }
            };
            let every = period(spec);
            let mut next = due + every;
            while next <= now {
                next += every;
            }
            if !ok {
                next = next.min(now + RETRY_AFTER);
            }
            let row = JobRow {
                kind: spec.kind.clone(),
                next_run: Some(next),
                last_run: Some(now),
                late: now - due > LATE_AFTER,
            };
            if let Err(e) = self.db.set_job(&row) {
                log::error!("scheduler: saving job {}: {e:#}", spec.kind);
            }
        }
    }
}

/// A run more than this after its due time counts as late (the app was off or out of work mode).
const LATE_AFTER: chrono::Duration = chrono::Duration::minutes(5);

fn period(spec: &JobSpec) -> chrono::Duration {
    // A zero period would spin `tick`'s catch-up loop forever.
    chrono::Duration::from_std(spec.every)
        .unwrap_or(chrono::Duration::days(36_500))
        .max(chrono::Duration::seconds(1))
}

/// The scheduler, managed from startup by `crate::manage_feature_state`; set once the database opens.
#[derive(Default)]
pub struct SchedulerState(pub std::sync::OnceLock<Scheduler>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::store::db::tests::temp_db;
    use chrono::{DateTime, TimeZone, Utc};
    use chrono_tz::Asia::Tokyo;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

    fn counting(kind: &str, runs: &Arc<AtomicUsize>) -> JobSpec {
        let r = runs.clone();
        JobSpec {
            kind: kind.into(),
            every: WEEK,
            run: Box::new(move || {
                r.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        }
    }

    /// Sunday 2026-11-29 23:00 in Tokyo is 14:00 UTC the same day; a week on crosses both
    /// calendars' week boundary, and the instants must agree whichever zone wrote them.
    #[test]
    fn scheduler_catches_up_late() {
        let start: DateTime<Utc> = Tokyo
            .with_ymd_and_hms(2026, 11, 29, 23, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(start, Utc.with_ymd_and_hms(2026, 11, 29, 14, 0, 0).unwrap());
        let (db, _tmp) = temp_db();
        let clock = Arc::new(TestClock::new(start));
        let runs = Arc::new(AtomicUsize::new(0));
        let sched = Scheduler::new(clock.clone(), db.clone());
        sched.add(counting("rulesheet", &runs));

        let first_due = start + chrono::Duration::weeks(1);
        assert_eq!(
            db.job("rulesheet").unwrap().unwrap().next_run,
            Some(first_due)
        );

        // 12 h before it's due: nothing runs.
        clock.set(first_due - chrono::Duration::hours(12));
        sched.tick();
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        // Three days overdue: runs once, late, and next_run moves a week on.
        let now = first_due + chrono::Duration::days(3);
        clock.set(now);
        sched.tick();
        sched.tick();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let row = db.job("rulesheet").unwrap().unwrap();
        assert!(row.late);
        assert_eq!(row.last_run, Some(now));
        assert_eq!(row.next_run, Some(first_due + chrono::Duration::weeks(1)));

        // On time next week: runs, not late.
        clock.set(first_due + chrono::Duration::weeks(1));
        sched.tick();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        assert!(!db.job("rulesheet").unwrap().unwrap().late);
    }

    #[test]
    fn next_run_survives_a_restart() {
        let start = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        let (db, _tmp) = temp_db();
        let clock = Arc::new(TestClock::new(start));
        let runs = Arc::new(AtomicUsize::new(0));
        Scheduler::new(clock.clone(), db.clone()).add(counting("rulesheet", &runs));

        // A new scheduler (the app restarted) keeps the stored time instead of starting over.
        clock.set(start + chrono::Duration::days(6));
        let sched = Scheduler::new(clock.clone(), db.clone());
        sched.add(counting("rulesheet", &runs));
        clock.set(start + chrono::Duration::weeks(1));
        sched.tick();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(sched.kinds(), ["rulesheet"]);
    }

    #[test]
    fn panicking_job_is_contained_and_retried() {
        let start = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        let (db, _tmp) = temp_db();
        let clock = Arc::new(TestClock::new(start));
        let sched = Scheduler::new(clock.clone(), db.clone());
        let runs = Arc::new(AtomicUsize::new(0));
        sched.add(JobSpec {
            kind: "boom".into(),
            every: WEEK,
            run: Box::new(|| panic!("model crashed")),
        });
        sched.add(counting("other", &runs));
        let now = start + chrono::Duration::weeks(1);
        clock.set(now);
        sched.tick();
        assert_eq!(runs.load(Ordering::SeqCst), 1, "the next job still ran");
        assert_eq!(
            db.job("boom").unwrap().unwrap().next_run,
            Some(now + RETRY_AFTER)
        );
    }

    /// A job may add a job while it runs (no deadlock on the job list).
    #[test]
    fn a_job_can_add_a_job() {
        let start = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        let (db, _tmp) = temp_db();
        let clock = Arc::new(TestClock::new(start));
        let sched = Arc::new(Scheduler::new(clock.clone(), db.clone()));
        let s = Arc::downgrade(&sched);
        sched.add(JobSpec {
            kind: "parent".into(),
            every: WEEK,
            run: Box::new(move || {
                if let Some(s) = s.upgrade() {
                    s.add(JobSpec {
                        kind: "child".into(),
                        every: WEEK,
                        run: Box::new(|| Ok(())),
                    });
                }
                Ok(())
            }),
        });
        clock.set(start + chrono::Duration::weeks(1));
        sched.tick();
        assert_eq!(sched.kinds(), ["parent", "child"]);
    }

    #[test]
    fn failed_job_still_moves_on() {
        let start = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        let (db, _tmp) = temp_db();
        let clock = Arc::new(TestClock::new(start));
        let sched = Scheduler::new(clock.clone(), db.clone());
        sched.add(JobSpec {
            kind: "boom".into(),
            every: WEEK,
            run: Box::new(|| anyhow::bail!("model not loaded")),
        });
        let now = start + chrono::Duration::weeks(1);
        clock.set(now);
        sched.tick();
        let row = db.job("boom").unwrap().unwrap();
        assert_eq!(
            row.next_run,
            Some(now + RETRY_AFTER),
            "retried soon, not a week on"
        );
    }
}
