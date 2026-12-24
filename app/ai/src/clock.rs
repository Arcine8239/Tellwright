use chrono::{DateTime, Utc};

/// The time source. The core supplies the system clock in the app and a settable clock in tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}
