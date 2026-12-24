//! A schedule's repeat (t6-26): every N minutes, hours, days or weeks, or a clock time on chosen days
//! in the user's local time ("every weekday at 7am" is `weekdays@07:00`). The sidecar checks the same
//! forms before the user is asked (app/ai/agent/src/schedule.ts); both are tested against
//! app/ai/agent/test/schedule-every.json.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc};

/// The shortest repeat a schedule may have.
pub const MIN_EVERY_MINUTES: i64 = 5;
const MAX_COUNT: i64 = 10_000;

/// What `every` takes, for the error a bad one gets.
pub const FORMS: &str = "every: a repeat like 30m, 2h, 1d or 1w (at least 5m), or a time on days like daily@07:00, weekdays@07:00, weekends@09:30 or mon,wed,fri@18:00 (24-hour, local time)";

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const ALL: u8 = 0b111_1111;
const WEEKDAYS: u8 = 0b001_1111;
const WEEKENDS: u8 = 0b110_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// Every `count` of `unit` (m, h, d or w).
    Every { count: i64, unit: char },
    /// At `hour:minute` local time on the days in `days` (bit 0 is Monday).
    At { days: u8, hour: u32, minute: u32 },
}

fn days_mask(list: &str) -> Option<u8> {
    match list {
        "daily" => return Some(ALL),
        "weekdays" => return Some(WEEKDAYS),
        "weekends" => return Some(WEEKENDS),
        _ => {}
    }
    let mut mask = 0u8;
    for d in list.split(',') {
        let bit = 1 << DAYS.iter().position(|x| *x == d)?;
        if mask & bit != 0 {
            return None;
        }
        mask |= bit;
    }
    (mask != 0).then_some(mask)
}

fn days_name(mask: u8) -> String {
    match mask {
        ALL => "daily".into(),
        WEEKDAYS => "weekdays".into(),
        WEEKENDS => "weekends".into(),
        _ => DAYS
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, d)| *d)
            .collect::<Vec<_>>()
            .join(","),
    }
}

fn digits(s: &str, min: usize, max: usize) -> Option<u32> {
    let ok = (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| s.parse().ok()).flatten()
}

impl Repeat {
    /// One of the forms (any case, spaces around), else `None`.
    pub fn parse(every: &str) -> Option<Repeat> {
        let s = every.trim().to_ascii_lowercase();
        if let Some((days, time)) = s.split_once('@') {
            let days = days_mask(days)?;
            let (h, m) = time.split_once(':')?;
            let (hour, minute) = (digits(h, 1, 2)?, digits(m, 2, 2)?);
            return (hour < 24 && minute < 60).then_some(Repeat::At { days, hour, minute });
        }
        let unit = s.chars().last()?;
        if !matches!(unit, 'm' | 'h' | 'd' | 'w') {
            return None;
        }
        let count = i64::from(digits(&s[..s.len() - 1], 1, 5)?);
        let r = Repeat::Every { count, unit };
        ((1..=MAX_COUNT).contains(&count) && r.step()? >= Duration::minutes(MIN_EVERY_MINUTES))
            .then_some(r)
    }

    /// The form as stored and shown: `30m`, `weekdays@07:00`, `mon,fri@18:00`.
    pub fn canonical(&self) -> String {
        match *self {
            Repeat::Every { count, unit } => format!("{count}{unit}"),
            Repeat::At { days, hour, minute } => {
                format!("{}@{hour:02}:{minute:02}", days_name(days))
            }
        }
    }

    /// A repeat's fixed step; `None` for a clock time.
    fn step(&self) -> Option<Duration> {
        match *self {
            Repeat::Every { count, unit } => Some(match unit {
                'm' => Duration::minutes(count),
                'h' => Duration::hours(count),
                'd' => Duration::days(count),
                _ => Duration::weeks(count),
            }),
            Repeat::At { .. } => None,
        }
    }

    /// The first run after `after` at this clock time, in `tz`.
    fn next_at<Tz: TimeZone>(&self, after: DateTime<Utc>, tz: &Tz) -> DateTime<Utc> {
        let Repeat::At { days, hour, minute } = *self else {
            unreachable!("next_at is for a clock time");
        };
        let today = after.with_timezone(tz).date_naive();
        for i in 0..=8 {
            let date = today + Duration::days(i);
            if days & (1 << date.weekday().num_days_from_monday()) == 0 {
                continue;
            }
            let t = local(tz, date, hour, minute);
            if t > after {
                return t;
            }
        }
        // Unreachable: every mask has a day within a week.
        after + Duration::days(1)
    }

    /// The first run of a new schedule, never before `now` (t6-26: a fresh "30m" showed "next 12
    /// seconds ago"). A repeat runs one step after it is made, or at `requested` when that is later;
    /// a requested time already past moves on by whole steps. A clock time runs at its next time.
    pub fn first_run<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        requested: Option<DateTime<Utc>>,
        tz: &Tz,
    ) -> DateTime<Utc> {
        match (self.step(), requested) {
            (_, Some(t)) if t > now => t,
            (Some(step), Some(t)) => advance(t, now, step),
            (Some(step), None) => now + step,
            (None, _) => self.next_at(now, tz),
        }
    }

    /// The run after a due one (`due` <= `now`): missed runs collapse into the next one after `now`.
    pub fn next_run<Tz: TimeZone>(
        &self,
        due: DateTime<Utc>,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> DateTime<Utc> {
        match self.step() {
            Some(step) => advance(due, now, step),
            None => self.next_at(now, tz),
        }
    }
}

/// `from` plus as many whole steps as put it after `now`.
fn advance(from: DateTime<Utc>, now: DateTime<Utc>, step: Duration) -> DateTime<Utc> {
    let step_ms = step.num_milliseconds().max(1);
    let behind = (now - from).num_milliseconds().max(0);
    from + Duration::milliseconds((behind / step_ms + 1) * step_ms)
}

/// `hour:minute` on `date` in `tz`. A time that happens twice (clocks going back) is the first; one
/// that doesn't happen (clocks going forward) is the first minute after the gap.
fn local<Tz: TimeZone>(tz: &Tz, date: NaiveDate, hour: u32, minute: u32) -> DateTime<Utc> {
    let mut at = date
        .and_hms_opt(hour, minute, 0)
        .expect("checked hour and minute");
    for _ in 0..=(24 * 60) {
        match tz.from_local_datetime(&at) {
            LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => return t.with_timezone(&Utc),
            LocalResult::None => at += Duration::minutes(1),
        }
    }
    Utc.from_utc_datetime(&at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::{America::New_York, Europe::Berlin};

    #[derive(serde::Deserialize)]
    struct Cases {
        canonical: Vec<(String, String)>,
        invalid: Vec<String>,
        phrasings: Vec<(String, String)>,
    }

    fn cases() -> Cases {
        serde_json::from_str(include_str!("../../../ai/agent/test/schedule-every.json")).unwrap()
    }

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn parse(s: &str) -> Repeat {
        Repeat::parse(s).unwrap_or_else(|| panic!("{s:?} should parse"))
    }

    /// The same forms as the sidecar (schedule-every.json): what it checks before asking is what
    /// the core takes.
    #[test]
    fn the_forms_match_the_sidecars() {
        let c = cases();
        for (input, form) in &c.canonical {
            assert_eq!(parse(input).canonical(), *form, "{input:?}");
        }
        for input in &c.invalid {
            assert_eq!(Repeat::parse(input), None, "{input:?}");
        }
        // Every form the sidecar suggests is one the core takes, and stores as is.
        for (_, form) in &c.phrasings {
            assert_eq!(parse(form).canonical(), *form, "{form:?}");
        }
    }

    #[test]
    fn a_new_repeat_runs_one_step_after_it_is_made() {
        let now = utc("2026-12-01T10:00:00Z");
        assert_eq!(
            parse("30m").first_run(now, None, &Berlin),
            utc("2026-12-01T10:30:00Z")
        );
        // A requested start later than now is kept; one already past moves on by whole steps.
        let later = utc("2026-12-02T00:00:00Z");
        assert_eq!(parse("1d").first_run(now, Some(later), &Berlin), later);
        assert_eq!(
            parse("1h").first_run(now, Some(utc("2026-12-01T07:15:00Z")), &Berlin),
            utc("2026-12-01T10:15:00Z")
        );
        assert_eq!(
            parse("1h").first_run(now, Some(now), &Berlin),
            utc("2026-12-01T11:00:00Z")
        );
    }

    /// "Every weekday at 7am", in local time: from a Friday evening the next run is Monday 7:00.
    #[test]
    fn a_weekday_time_runs_at_the_next_weekday() {
        let r = parse("weekdays@07:00");
        // Friday 4 Dec 2026, 18:00 in Berlin (CET, UTC+1).
        let fri_evening = utc("2026-12-04T17:00:00Z");
        assert_eq!(
            r.first_run(fri_evening, None, &Berlin),
            utc("2026-12-07T06:00:00Z"),
            "Monday 7 Dec 07:00 CET"
        );
        // From Monday 06:59 it is 07:00 the same day; at 07:00 exactly it is the next day.
        let mon_0659 = utc("2026-12-07T05:59:00Z");
        assert_eq!(
            r.first_run(mon_0659, None, &Berlin),
            utc("2026-12-07T06:00:00Z")
        );
        assert_eq!(
            r.next_run(
                utc("2026-12-07T06:00:00Z"),
                utc("2026-12-07T06:00:00Z"),
                &Berlin
            ),
            utc("2026-12-08T06:00:00Z")
        );
        // Days by name.
        let r = parse("mon,fri@18:00");
        assert_eq!(
            r.first_run(utc("2026-12-01T00:00:00Z"), None, &New_York),
            utc("2026-12-04T23:00:00Z"),
            "Friday 4 Dec 18:00 EST"
        );
    }

    /// DST-safe: 7:00 local stays 7:00 local across a clock change (the UTC time moves).
    #[test]
    fn a_daily_time_keeps_its_local_time_across_dst() {
        let r = parse("daily@07:00");
        // Berlin: CEST (UTC+2) ends Sunday 31 Oct 2027 at 03:00 -> 02:00; after it, CET (UTC+1).
        let sat = r.first_run(utc("2027-10-30T04:00:00Z"), None, &Berlin);
        assert_eq!(sat, utc("2027-10-30T05:00:00Z"), "Sat 30 Oct 07:00 CEST");
        let sun = r.next_run(sat, sat, &Berlin);
        assert_eq!(sun, utc("2027-10-31T06:00:00Z"), "Sun 31 Oct 07:00 CET");
        // New York: EST -> EDT on 14 Mar 2027.
        let before = r.first_run(utc("2027-03-13T13:00:00Z"), None, &New_York);
        assert_eq!(before, utc("2027-03-14T11:00:00Z"), "Sun 14 Mar 07:00 EDT");
    }

    /// A time the clocks skip runs at the first minute after the gap; one they repeat runs once,
    /// the first time.
    #[test]
    fn skipped_and_repeated_local_times() {
        // New York, 14 Mar 2027: 02:00 -> 03:00, so 02:30 doesn't happen; it runs at 03:00 EDT.
        let r = parse("daily@02:30");
        assert_eq!(
            r.first_run(utc("2027-03-14T05:00:00Z"), None, &New_York),
            utc("2027-03-14T07:00:00Z")
        );
        // New York, 7 Nov 2027: 01:30 happens twice; the first is 01:30 EDT (05:30 UTC).
        let r = parse("daily@01:30");
        let first = r.first_run(utc("2027-11-07T04:00:00Z"), None, &New_York);
        assert_eq!(first, utc("2027-11-07T05:30:00Z"));
        // The next run is the next day, not the repeated 01:30 an hour later.
        assert_eq!(
            r.next_run(first, first, &New_York),
            utc("2027-11-08T06:30:00Z")
        );
    }

    /// Missed runs (work mode off) collapse into one: the next run is after now.
    #[test]
    fn missed_runs_collapse() {
        let due = utc("2026-12-01T10:00:00Z");
        let now = utc("2026-12-01T13:10:00Z");
        assert_eq!(
            parse("1h").next_run(due, now, &Berlin),
            utc("2026-12-01T14:00:00Z")
        );
        assert!(parse("weekdays@07:00").next_run(due, now, &Berlin) > now);
    }
}
