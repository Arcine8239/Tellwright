//! The system and test clocks. The idle timer and the scheduler read time only through these.

use chrono::{DateTime, Utc};
use std::sync::Mutex;
use whisper_ai::clock::Clock;

/// The real wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// A clock tests set by hand.
pub struct TestClock(Mutex<DateTime<Utc>>);

impl TestClock {
    pub fn new(t: DateTime<Utc>) -> Self {
        Self(Mutex::new(t))
    }

    pub fn set(&self, t: DateTime<Utc>) {
        *self.0.lock().unwrap() = t;
    }
}

impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clock_reports_set_time() {
        let clock = TestClock::new(DateTime::<Utc>::UNIX_EPOCH);
        let t = DateTime::parse_from_rfc3339("2026-11-29T23:30:00+09:00").unwrap();
        clock.set(t.with_timezone(&Utc));
        assert_eq!(clock.now().to_rfc3339(), "2026-11-29T14:30:00+00:00");
    }
}
