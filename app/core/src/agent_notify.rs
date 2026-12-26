//! The agent's Windows notices and unseen badge (t6-31 plan §C, decision 70), as pure logic. When a
//! job ends, asks for the user's OK, or pauses at its cost limit, one notice says so; clicking it
//! opens that job. Approve, Deny and Continue are only ever in the app, never on a notice, so
//! nothing is approved by one stray click. The badge (ended jobs not opened since, jobs paused at
//! the cost limit, and the approvals waiting) is Agent AI's `AgentState::badge`: the tray and the
//! UI show that one number.
//!
//! Privacy (the CoS's rulings on VB's review): a notice's text is a fixed status and the user's own
//! request, clipped to `MAX_TEXT` characters ("Agent finished: Email Ms Lee that my budget report…").
//! Never the agent's answer or headline (it can quote email or page text), page content, or
//! anything typed into a page. One notice per job (a newer one replaces it), gone at reboot, and
//! taken out of Windows' notification history once the user opens the job in the app (or, for a
//! request or a pause, answers it). Windows' own settings (quiet hours, Do Not Disturb, the lock
//! screen) are never touched.
//!
//! What was shown is kept across restarts (`Shown::to_store`), so nothing notifies twice; jobs that
//! changed while the app was closed get at most one combined notice (`Shown::at_start`).
//!
//! The types here are the notices' own view of Agent AI's `JobRow` and `RequestRow`, so this logic
//! is tested without the agent; the wiring maps one onto the other. Showing a notice goes through
//! `Notifier`, so tests (and desktop-suite test instances, rule 7) never show a real one.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// The most characters of the user's request a notice shows.
pub const MAX_TEXT: usize = 60;
/// A job paused at its cost limit (Agent AI's `JobRow.status`).
pub const CEILING: &str = "ceiling";
/// The most notices shown one by one at a time; more become one summary notice.
pub const MAX_AT_ONCE: usize = 3;
/// The most "already shown" keys kept across restarts (the oldest go first).
pub const MAX_KEPT: usize = 500;

/// A job as the notices see it (Agent AI's `JobRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobView {
    pub id: String,
    /// done, error, cancelled, ceiling, or a running status.
    pub status: String,
    /// The user's own request, as they said or typed it: the only words a notice shows.
    pub request: String,
    /// Whether the job has ended (`ended_at` is set).
    pub ended: bool,
    /// Agent AI's `seen`: false only for a job that ended and hasn't been opened since (it is true
    /// for any job that hasn't ended).
    pub seen: bool,
    /// When the user last opened the job in the app (Agent AI's `seen_at`, ms since the epoch),
    /// whatever its state. A notice leaves only for an opening after it was shown (VB t6-31-be
    /// M3); Agent AI's `agent_job_seen` moves it to now on each opening. `JobRow.seen_at` is
    /// rfc3339: the wiring parses it with chrono to ms, the clock `notify`'s `now` is on.
    pub seen_at: Option<i64>,
}

/// An approval waiting for the user (Agent AI's `RequestRow`): only which job asks. Its words are
/// never on a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingView {
    pub id: String,
    pub job: String,
}

/// One Windows notice. `job` is what a click opens, and the notice's tag (one per job); empty for
/// a summary notice, whose click opens the Agent page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToast {
    pub title: String,
    pub text: String,
    pub job: String,
}

/// The fixed statuses a notice may say.
const DONE: &str = "Agent finished";
const FAILED: &str = "Agent job failed";
const NEEDS_OK: &str = "Needs your OK";
/// Names no amount: after Continue a job can pause again at a higher one (VB t6-31-be L4); the app
/// shows the amount.
const PAUSED: &str = "Paused at its cost limit";

/// The user's request cut to `MAX_TEXT` characters, with "…" when cut.
fn clip(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MAX_TEXT {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_TEXT - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// A notice for `job`: a fixed status and the user's own request.
fn toast(jobs: &[JobView], job: &str, status: &str) -> AgentToast {
    let request = jobs
        .iter()
        .find(|j| j.id == job)
        .map(|j| clip(&j.request))
        .filter(|r| !r.is_empty());
    AgentToast {
        title: "Agent".into(),
        text: match request {
            Some(r) => format!("{status}: {r}"),
            None => status.to_string(),
        },
        job: job.to_string(),
    }
}

/// What a job's notice in Windows' history is about, which decides when it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The job ended: it leaves once the user opens the job.
    Ended,
    /// A request or a pause: it leaves once the user opens the job or answers it (VB t6-31-be M2).
    Asking,
}

/// A job's notice still in Windows' history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Live {
    kind: Kind,
    /// When it was shown (ms since the epoch): only an opening after this takes it out, so a job
    /// watched before it asked keeps its "Needs your OK" (VB t6-31-be M3).
    shown_at: i64,
}

/// What has been shown already, so each event gets one notice, and which jobs have a notice still
/// in Windows' history.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Shown {
    keys: HashSet<String>,
    /// The keys in the order they were shown, so the oldest go first past `MAX_KEPT`.
    order: Vec<String>,
    live: HashMap<String, Live>,
}

impl Shown {
    /// The keys to keep across restarts, newest last, at most `MAX_KEPT`.
    pub fn to_store(&self) -> Vec<String> {
        self.order[self.order.len().saturating_sub(MAX_KEPT)..].to_vec()
    }

    /// Forgets a key, so the same event can notify again (a job pausing at its limit a second
    /// time).
    fn unmark(&mut self, key: &str) {
        if self.keys.remove(key) {
            self.order.retain(|k| k != key);
        }
    }

    /// Marks a key shown; false when it was already.
    fn mark(&mut self, key: String) -> bool {
        if !self.keys.insert(key.clone()) {
            return false;
        }
        self.order.push(key);
        true
    }

    /// At start, from what was kept: everything already shown stays shown, its notices are
    /// tracked again so opening their jobs takes them out of the history (VB t6-31-be L5), and
    /// whatever changed while the app was closed gets at most one combined notice (one alone if
    /// just one), not one each (the CoS's ruling on VB t6-31-be L1). Notices from before count as
    /// shown at `now` (ms): the app was closed, so nothing opened them since.
    pub fn at_start(
        kept: &[String],
        jobs: &[JobView],
        waiting: &[WaitingView],
        now: i64,
    ) -> (Shown, Option<AgentToast>) {
        let mut shown = Shown::default();
        for key in kept {
            shown.mark(key.clone());
            if let Some((job, kind)) = live_of(key) {
                let live = Live {
                    kind,
                    shown_at: now,
                };
                shown.live.insert(job.to_string(), live);
            }
        }
        let mut missed = due(jobs, waiting, &mut shown);
        let toast = match missed.len() {
            0 => None,
            1 => missed.pop(),
            n => Some(summary(n)),
        };
        if let Some(t) = &toast {
            if !t.job.is_empty() {
                shown.track(jobs, &t.job, now);
            }
        }
        (shown, toast)
    }

    /// Tracks a notice just shown for `job`.
    fn track(&mut self, jobs: &[JobView], job: &str, now: i64) {
        let live = Live {
            kind: kind_for(jobs, job),
            shown_at: now,
        };
        self.live.insert(job.to_string(), live);
    }

    /// The jobs whose notice should leave Windows' history now: an ended job once opened in the
    /// app; a request or a pause once its job is opened after the notice was shown, or it is
    /// answered (no request waits and the job isn't paused). A job no longer in `jobs` goes too,
    /// so the wiring passes every job with a notice (VB t6-31-be L6), not a capped page.
    pub fn opened(&mut self, jobs: &[JobView], waiting: &[WaitingView]) -> Vec<String> {
        let mut gone: Vec<String> = self
            .live
            .iter()
            .filter(|(id, live)| {
                let Some(j) = jobs.iter().find(|j| &j.id == *id) else {
                    return true;
                };
                let opened = j.seen_at.is_some_and(|at| at > live.shown_at);
                match live.kind {
                    Kind::Ended => opened || (j.ended && j.seen),
                    Kind::Asking => {
                        let asking = waiting.iter().any(|r| &r.job == *id)
                            || (!j.ended && j.status == CEILING);
                        opened || !asking
                    }
                }
            })
            .map(|(id, _)| id.clone())
            .collect();
        gone.sort();
        for id in &gone {
            self.live.remove(id);
        }
        gone
    }
}

impl Shown {
    /// The jobs with a notice still in Windows' history: the wiring passes each of them to
    /// `opened` (VB t6-31-be L6).
    pub fn live_jobs(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.live.keys().cloned().collect();
        ids.sort();
        ids
    }
}

/// The jobs kept keys' notices are about, for `Shown::at_start`'s list.
pub fn kept_jobs(kept: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = kept
        .iter()
        .filter_map(|k| live_of(k).map(|(job, _)| job.to_string()))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The job and kind a kept key's notice is about.
fn live_of(key: &str) -> Option<(&str, Kind)> {
    if let Some(job) = key.strip_prefix("job:") {
        return Some((job, Kind::Ended));
    }
    if let Some(job) = key.strip_prefix("ceiling:") {
        return Some((job, Kind::Asking));
    }
    // "request:<id>@<job>"
    let rest = key.strip_prefix("request:")?;
    rest.rsplit_once('@').map(|(_, job)| (job, Kind::Asking))
}

/// The kind of notice a job has now.
fn kind_for(jobs: &[JobView], job: &str) -> Kind {
    match jobs.iter().find(|j| j.id == job) {
        Some(j) if j.ended => Kind::Ended,
        _ => Kind::Asking,
    }
}

fn summary(n: usize) -> AgentToast {
    AgentToast {
        title: "Agent".into(),
        text: format!("{n} agent jobs finished or need your OK"),
        job: String::new(),
    }
}

/// The notices due now: each waiting request, each job paused at its cost limit, and each ended,
/// unseen job not shown before. A job the user cancelled gets none (they did it); one already
/// opened gets none.
pub fn due(jobs: &[JobView], waiting: &[WaitingView], shown: &mut Shown) -> Vec<AgentToast> {
    let mut out = Vec::new();
    for r in waiting {
        if shown.mark(format!("request:{}@{}", r.id, r.job)) {
            out.push(toast(jobs, &r.job, NEEDS_OK));
        }
    }
    // The cost limit (decision 70) waits for the user like a request: the job's status is
    // "ceiling" and it hasn't ended (Agent AI's seam). A job that left it (Continue) can pause
    // there again: its key is forgotten.
    for j in jobs.iter().filter(|j| j.ended || j.status != CEILING) {
        shown.unmark(&format!("ceiling:{}", j.id));
    }
    for j in jobs.iter().filter(|j| !j.ended && j.status == CEILING) {
        if shown.mark(format!("ceiling:{}", j.id)) {
            out.push(toast(jobs, &j.id, PAUSED));
        }
    }
    for j in jobs
        .iter()
        // The #11 live findings (F1): a job the user declined is theirs too.
        .filter(|j| j.ended && !j.seen && j.status != "cancelled" && j.status != "declined")
    {
        if shown.mark(format!("job:{}", j.id)) {
            let status = if j.status == "error" { FAILED } else { DONE };
            out.push(toast(jobs, &j.id, status));
        }
    }
    out
}

/// Shows and withdraws notices. The app's are Windows toasts; tests and test instances use
/// `FakeNotifier`.
pub trait Notifier: Send + Sync {
    fn show(&self, toast: &AgentToast);
    /// Takes the job's notice out of Windows' notification history.
    fn remove(&self, job: &str);
}

/// Records instead of showing (tests, and desktop-suite test instances: rule 7).
#[derive(Debug, Default)]
pub struct FakeNotifier {
    pub shown: Mutex<Vec<AgentToast>>,
    pub removed: Mutex<Vec<String>>,
}

impl Notifier for FakeNotifier {
    fn show(&self, toast: &AgentToast) {
        self.shown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(toast.clone());
    }
    fn remove(&self, job: &str) {
        self.removed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(job.to_string());
    }
}

/// On each agent change: takes finished notices out of the history (`Shown::opened`), then shows
/// the notices due now (more than `MAX_AT_ONCE` become one summary, whose click opens the Agent
/// page). `now` is ms since the epoch, on Agent AI's `seen_at` clock. Returns how many events it
/// noticed.
pub fn notify(
    notifier: &dyn Notifier,
    jobs: &[JobView],
    waiting: &[WaitingView],
    shown: &mut Shown,
    now: i64,
) -> usize {
    for job in shown.opened(jobs, waiting) {
        notifier.remove(&job);
    }
    let toasts = due(jobs, waiting, shown);
    if toasts.len() > MAX_AT_ONCE {
        notifier.show(&summary(toasts.len()));
    } else {
        for t in &toasts {
            shown.track(jobs, &t.job, now);
            notifier.show(t);
        }
    }
    toasts.len()
}

/// Shows nothing: platforms without Windows toasts, and installs Windows won't show them for (the
/// tray badge is then the only sign, the CoS's fallback (c)).
pub struct Silent;

impl Notifier for Silent {
    fn show(&self, _toast: &AgentToast) {}
    fn remove(&self, _job: &str) {}
}

/// The wiring (t6-31-be §C): Agent AI's rows as the notices' views, and the thread that notices
/// and sets the tray's badge on each `agent` event.
pub mod wire {
    use super::*;
    use crate::agent::AgentState;
    use crate::ipc::agent::{AgentEvent, JobRow, RequestRow};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;
    use tauri::{AppHandle, Listener, Manager};

    /// The installed app's AppUserModelID: tauri.conf.json's `identifier`, which the installer's
    /// Start menu shortcut carries (checked in the slot).
    pub const AUMID: &str = "local.whisper.app";
    /// Events in a burst (a running job's steps) are noticed once, this long after the first.
    const SETTLE: Duration = Duration::from_millis(300);

    /// A job as the notices see it. Only `text`, the user's own request, is ever shown.
    pub fn view(row: &JobRow) -> JobView {
        JobView {
            id: row.id.clone(),
            status: row.status.clone(),
            request: row.text.clone(),
            ended: row.ended_at.is_some(),
            seen: row.seen,
            seen_at: row.seen_at.as_deref().and_then(ms),
        }
    }

    /// Only which job asks: the request's words are never on a notice.
    pub fn waiting(row: &RequestRow) -> WaitingView {
        WaitingView {
            id: row.id.clone(),
            job: row.job.clone(),
        }
    }

    /// An RFC 3339 time as ms since the epoch.
    fn ms(rfc3339: &str) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(rfc3339)
            .ok()
            .map(|t| t.timestamp_millis())
    }

    /// What the notices see now: every job that needs a look, every job an ask waits on, and `live`
    /// (jobs with a notice showing), with no cap (VB t6-31-be L6).
    pub fn snapshot(
        state: &AgentState,
        live: &[String],
    ) -> Result<(Vec<JobView>, Vec<WaitingView>), String> {
        let waiting: Vec<WaitingView> = state.requests()?.iter().map(self::waiting).collect();
        let mut ids = live.to_vec();
        ids.extend(waiting.iter().map(|w| w.job.clone()));
        let jobs = state.attention_jobs(&ids)?.iter().map(view).collect();
        Ok((jobs, waiting))
    }

    /// The main window's page for a notice's click (the tray's main-section path, which a window
    /// still starting takes when it mounts): a job's detail, or the Agent page for a summary.
    pub fn section(job: &str) -> String {
        if job.is_empty() {
            crate::agent::PAGE.to_string()
        } else {
            format!("{}/job/{job}", crate::agent::PAGE)
        }
    }

    /// The notifier for this process: a fake in a desktop-suite test instance (rule 7), Windows
    /// toasts in the app, nothing where Windows won't show them.
    fn notifier(app: &AppHandle) -> Arc<dyn Notifier> {
        if crate::is_test_instance() {
            return Arc::new(FakeNotifier::default());
        }
        // A trial copy shows no Windows notices: they would go under the installed app's name.
        #[cfg(windows)]
        if !crate::trial::is_trial() {
            let h = app.clone();
            let on_click: toast::OnClick = Arc::new(move |job: String| {
                let app = h.clone();
                let _ = h.run_on_main_thread(move || {
                    crate::tray::open_main_section(&app, &section(&job));
                });
            });
            if let Some(t) = toast::WindowsToasts::new(AUMID, on_click) {
                return Arc::new(t);
            }
            log::info!("agent: Windows notices are off for this app; the tray badge stays");
        }
        #[cfg(not(windows))]
        let _ = app;
        Arc::new(Silent)
    }

    fn now() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    /// Starts the notices: what changed while Whisper was closed (one notice at most), then one
    /// pass per burst of `agent` events. Keeps what was shown and sets the tray's badge.
    pub fn start(app: &AppHandle) {
        let (tx, rx) = mpsc::channel::<()>();
        app.listen(<AgentEvent as tauri_specta::Event>::NAME, move |_| {
            let _ = tx.send(());
        });
        let app = app.clone();
        let spawned = std::thread::Builder::new()
            .name("agent-notices".into())
            .spawn(move || run(&app, &rx));
        if let Err(e) = spawned {
            log::warn!("agent: the notices didn't start: {e}");
        }
    }

    fn run(app: &AppHandle, rx: &mpsc::Receiver<()>) {
        let notifier = notifier(app);
        let state = app.state::<AgentState>();
        let kept = state.notices_kept().unwrap_or_default();
        let (mut shown, mut stored) = match snapshot(&state, &kept_jobs(&kept)) {
            Ok((jobs, waiting)) => {
                let (shown, missed) = Shown::at_start(&kept, &jobs, &waiting, now());
                if let Some(t) = missed {
                    notifier.show(&t);
                }
                tray(app, &state, &waiting);
                (shown, kept)
            }
            Err(e) => {
                log::warn!("agent: reading jobs for notices failed: {e}");
                (Shown::at_start(&kept, &[], &[], now()).0, kept)
            }
        };
        keep(&state, &shown, &mut stored);
        while rx.recv().is_ok() {
            std::thread::sleep(SETTLE);
            while rx.try_recv().is_ok() {}
            match snapshot(&state, &shown.live_jobs()) {
                Ok((jobs, waiting)) => {
                    notify(&*notifier, &jobs, &waiting, &mut shown, now());
                    keep(&state, &shown, &mut stored);
                    tray(app, &state, &waiting);
                }
                Err(e) => log::warn!("agent: reading jobs for notices failed: {e}"),
            }
        }
    }

    /// Saves what was shown when it changed.
    fn keep(state: &AgentState, shown: &Shown, stored: &mut Vec<String>) {
        let now = shown.to_store();
        if now != *stored {
            match state.keep_notices(&now) {
                Ok(()) => *stored = now,
                Err(e) => log::warn!("agent: keeping the shown notices failed: {e}"),
            }
        }
    }

    /// The tray's badge: Agent AI's `AgentState::badge` (`jobs::badge`), the same number the UI
    /// shows from the State event (VC t6-31fe L6: one count, one source).
    fn tray(app: &AppHandle, state: &AgentState, waiting: &[WaitingView]) {
        match state.badge() {
            Ok(badge) => {
                let asks = u32::try_from(waiting.len()).unwrap_or(u32::MAX);
                crate::tray::set_agent_attention(app, badge, asks);
            }
            Err(e) => log::warn!("agent: reading the badge failed: {e}"),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn row(id: &str, ended_at: Option<&str>, seen: bool, seen_at: Option<&str>) -> JobRow {
            JobRow {
                id: id.into(),
                text: "Book a table at Sono".into(),
                status: "done".into(),
                created_at: "2026-12-01T10:00:00Z".into(),
                due_at: None,
                late: false,
                cost_usd: 0.0,
                headline: Some("Booked: confirmation A81 for jo@example.com".into()),
                source: "voice".into(),
                models: vec![],
                started_at: None,
                ended_at: ended_at.map(Into::into),
                input_tokens: 0,
                output_tokens: 0,
                seen,
                seen_at: seen_at.map(Into::into),
                can_reply: false,
            }
        }

        /// The view takes the user's request, never the headline, and Agent AI's seen_at as ms.
        #[test]
        fn a_job_row_becomes_a_view_without_its_headline() {
            let v = view(&row(
                "j",
                Some("2026-12-01T10:05:00Z"),
                true,
                Some("2026-12-01T10:06:00.250Z"),
            ));
            assert_eq!(v.request, "Book a table at Sono");
            assert!(v.ended && v.seen);
            assert_eq!(v.seen_at, Some(1_796_119_560_250));
            assert!(!format!("{v:?}").contains("A81"), "no headline");
            let open = view(&row("k", None, true, None));
            assert!(!open.ended && open.seen_at.is_none());
            assert_eq!(
                view(&row("x", None, true, Some("not a time"))).seen_at,
                None
            );
        }

        /// A notice's click opens through the main-section path: the job's detail, or the Agent
        /// page for a summary.
        #[test]
        fn a_click_opens_the_job_or_the_agent_page() {
            assert_eq!(section("j-1"), "agent/job/j-1");
            assert_eq!(section(""), "agent");
        }
    }
}

/// Windows notices (t6-31, the CoS's pick (b)): WinRT toasts through the `windows` crate, under the
/// installed app's AppUserModelID. Each is tagged with its job (a newer one replaces it), expires
/// at reboot, and is removed from the history when its job is opened or answered. Nothing asks to
/// break through quiet hours or Do Not Disturb (no alarm or reminder scenario, no priority), and no
/// Windows setting is changed.
#[cfg(windows)]
pub mod toast {
    use super::{AgentToast, Notifier};
    use std::sync::Arc;
    use windows::core::{IInspectable, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    };

    /// The notices' group in Windows' history.
    const GROUP: &str = "agent";

    /// What a click on a notice does with its job's id (empty: the Agent page): the wiring opens
    /// the main window on `agent/job/<id>` through the tray's main-section path.
    pub type OnClick = Arc<dyn Fn(String) + Send + Sync>;

    pub struct WindowsToasts {
        aumid: HSTRING,
        on_click: OnClick,
    }

    impl WindowsToasts {
        /// `None` when Windows won't show this app's notices: an install with no AppUserModelID
        /// shortcut, or notices turned off for the app. The caller then keeps to the tray badge
        /// (the CoS's fallback (c)) and says so in its log.
        pub fn new(aumid: &str, on_click: OnClick) -> Option<WindowsToasts> {
            let aumid = HSTRING::from(aumid);
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&aumid).ok()?;
            (notifier.Setting().ok()? == NotificationSetting::Enabled)
                .then_some(WindowsToasts { aumid, on_click })
        }

        fn notifier(&self) -> windows::core::Result<ToastNotifier> {
            ToastNotificationManager::CreateToastNotifierWithId(&self.aumid)
        }

        fn try_show(&self, t: &AgentToast) -> windows::core::Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(toast_xml(t)))?;
            let toast = ToastNotification::CreateToastNotification(&doc)?;
            toast.SetExpiresOnReboot(true)?;
            if !t.job.is_empty() {
                toast.SetTag(&HSTRING::from(tag(&t.job)))?;
                toast.SetGroup(&HSTRING::from(GROUP))?;
            }
            let (job, on_click) = (t.job.clone(), self.on_click.clone());
            toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, _| {
                    on_click(job.clone());
                    Ok(())
                },
            ))?;
            self.notifier()?.Show(&toast)
        }

        fn try_remove(&self, job: &str) -> windows::core::Result<()> {
            ToastNotificationManager::History()?.RemoveGroupedTagWithId(
                &HSTRING::from(tag(job)),
                &HSTRING::from(GROUP),
                &self.aumid,
            )
        }
    }

    impl Notifier for WindowsToasts {
        fn show(&self, t: &AgentToast) {
            // Only the error: a notice's words never reach the log.
            if let Err(e) = self.try_show(t) {
                log::warn!("agent: a notice wasn't shown: {e}");
            }
        }

        fn remove(&self, job: &str) {
            if let Err(e) = self.try_remove(job) {
                log::warn!("agent: a notice wasn't taken out of the history: {e}");
            }
        }
    }

    /// A notice's tag: the job's id, cut to Windows' 64-character limit.
    pub fn tag(job: &str) -> String {
        job.chars().take(64).collect()
    }

    /// The toast's XML: a generic two-line toast, its job's id as the launch argument.
    pub fn toast_xml(t: &AgentToast) -> String {
        format!(
            r#"<toast launch="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            escape(&t.job),
            escape(&t.title),
            escape(&t.text)
        )
    }

    fn escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Pure: the XML a toast would carry, escaped; nothing is shown (rule 7).
        #[test]
        fn the_toast_xml_is_escaped_and_carries_the_job() {
            let xml = toast_xml(&AgentToast {
                title: "Agent".into(),
                text: "Agent finished: Book <2> at \"Sono\" & co".into(),
                job: "j-1".into(),
            });
            assert!(xml.starts_with(r#"<toast launch="j-1">"#), "{xml}");
            assert!(xml.contains("Book &lt;2&gt; at &quot;Sono&quot; &amp; co"));
            assert!(
                !xml.contains("scenario"),
                "no break-through of Do Not Disturb"
            );
            assert_eq!(tag(&"x".repeat(80)).chars().count(), 64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job; `seen` follows Agent AI's rows: a job is "seen" unless it ended unopened.
    fn job(id: &str, status: &str, request: &str, ended: bool, seen_at: Option<i64>) -> JobView {
        JobView {
            id: id.into(),
            status: status.into(),
            request: request.into(),
            ended,
            seen: !ended || seen_at.is_some(),
            seen_at,
        }
    }

    fn waiting(id: &str, job: &str) -> WaitingView {
        WaitingView {
            id: id.into(),
            job: job.into(),
        }
    }

    fn texts(t: &[AgentToast]) -> Vec<(&str, &str)> {
        t.iter()
            .map(|t| (t.text.as_str(), t.job.as_str()))
            .collect()
    }

    fn removed(fake: &FakeNotifier) -> Vec<String> {
        fake.removed.lock().unwrap().clone()
    }

    /// The CoS's privacy ruling: a fixed status and the user's own request, clipped to 60.
    #[test]
    fn a_notice_is_a_status_and_the_users_own_request() {
        let jobs = [
            job(
                "j1",
                "done",
                "Email Ms Lee that my budget report is late, and say sorry",
                true,
                None,
            ),
            job("j2", "running", "Find a flat", false, None),
            job("j3", "error", "Download the timetable", true, None),
        ];
        let mut shown = Shown::default();
        assert_eq!(
            texts(&due(&jobs, &[], &mut shown)),
            vec![
                (
                    "Agent finished: Email Ms Lee that my budget report is late, and say sorry",
                    "j1"
                ),
                ("Agent job failed: Download the timetable", "j3"),
            ]
        );
        assert!(due(&jobs, &[], &mut shown).is_empty(), "once per job");
    }

    #[test]
    fn requests_are_clipped_to_60_characters() {
        let long = "word ".repeat(30);
        assert_eq!(clip(&long).chars().count(), MAX_TEXT);
        assert!(clip(&long).ends_with('\u{2026}'));
        assert_eq!(clip("  short   one "), "short one");
        let jobs = [job("j", "done", &long, true, None)];
        let t = due(&jobs, &[], &mut Shown::default());
        assert_eq!(t[0].text, format!("Agent finished: {}", clip(&long)));
    }

    /// A request's notice says only "Needs your OK" and the user's request: never what the
    /// request would type or click.
    #[test]
    fn a_request_notice_carries_the_users_request_only() {
        let jobs = [job("j1", "waiting", "Book a table at Sono", false, None)];
        let mut shown = Shown::default();
        let t = due(&jobs, &[waiting("r1", "j1")], &mut shown);
        assert_eq!(
            texts(&t),
            vec![("Needs your OK: Book a table at Sono", "j1")]
        );
        assert!(due(&jobs, &[waiting("r1", "j1")], &mut shown).is_empty());
    }

    /// A job paused at its cost limit asks once, and again after a later pause (VB L4).
    #[test]
    fn the_cost_limit_asks_once_per_pause() {
        let paused = [job("j", "ceiling", "Find a flat in Leeds", false, None)];
        let mut shown = Shown::default();
        assert_eq!(
            texts(&due(&paused, &[], &mut shown)),
            vec![("Paused at its cost limit: Find a flat in Leeds", "j")]
        );
        assert!(due(&paused, &[], &mut shown).is_empty());
        let running = [job("j", "running", "Find a flat in Leeds", false, None)];
        assert!(due(&running, &[], &mut shown).is_empty());
        assert_eq!(
            due(&paused, &[], &mut shown).len(),
            1,
            "the next pause asks too"
        );
    }

    #[test]
    fn opened_and_cancelled_jobs_get_no_notice() {
        let jobs = [
            job("opened", "done", "x", true, Some(1)),
            job("cancelled", "cancelled", "y", true, None),
            job("declined", "declined", "z", true, None),
        ];
        assert!(due(&jobs, &[], &mut Shown::default()).is_empty());
    }

    /// What was shown is kept across restarts, so nothing notifies twice, and what changed while
    /// the app was closed gets one combined notice (the CoS's ruling on VB's L1).
    #[test]
    fn a_restart_never_notifies_twice() {
        let mut before = Shown::default();
        let old = [job("old", "done", "x", true, None)];
        due(&old, &[], &mut before);
        let kept = before.to_store();
        let now = [
            job("old", "done", "x", true, None),
            job("a", "done", "", true, None),
            job("b", "done", "", true, None),
            job("c", "error", "", true, None),
        ];
        let (mut shown, missed) = Shown::at_start(&kept, &now, &[], 100);
        let missed = missed.expect("one combined notice");
        assert_eq!(
            (missed.text.as_str(), missed.job.as_str()),
            ("3 agent jobs finished or need your OK", "")
        );
        assert!(due(&now, &[], &mut shown).is_empty(), "nothing twice");
        let (_, one) = Shown::at_start(&kept, &now[..2], &[], 100);
        assert_eq!(one.map(|t| t.job), Some("a".to_string()));
        let (_, none) = Shown::at_start(&kept, &old, &[], 100);
        assert_eq!(none, None);
        let mut many = Shown::default();
        for i in 0..MAX_KEPT + 5 {
            many.mark(format!("job:{i}"));
        }
        let store = many.to_store();
        assert_eq!((store.len(), store[0].as_str()), (MAX_KEPT, "job:5"));
    }

    /// An ended job's notice leaves Windows' history once the job is opened in the app.
    #[test]
    fn opening_an_ended_job_takes_its_notice_out() {
        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        notify(
            &fake,
            &[job("j", "done", "ok", true, None)],
            &[],
            &mut shown,
            10,
        );
        assert!(removed(&fake).is_empty());
        let opened = [job("j", "done", "ok", true, Some(20))];
        notify(&fake, &opened, &[], &mut shown, 30);
        notify(&fake, &opened, &[], &mut shown, 40);
        assert_eq!(removed(&fake), vec!["j".to_string()], "once");
    }

    /// VB t6-31-be M2 (the CoS's ruling): Agent AI's `seen` is true for any job that hasn't ended,
    /// so a waiting or paused job's notice stays until the user opens the job or answers it.
    #[test]
    fn a_waiting_or_paused_notice_stays_until_opened_or_answered() {
        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        let asking = [job("j", "waiting", "Book a table", false, None)];
        assert!(
            asking[0].seen,
            "Agent AI's rows: unfinished jobs read as seen"
        );
        notify(&fake, &asking, &[waiting("r", "j")], &mut shown, 10);
        notify(&fake, &asking, &[waiting("r", "j")], &mut shown, 11);
        assert!(removed(&fake).is_empty(), "seen alone doesn't remove it");
        // Opened in the app: out.
        let opened = [job("j", "waiting", "Book a table", false, Some(12))];
        notify(&fake, &opened, &[waiting("r", "j")], &mut shown, 13);
        assert_eq!(removed(&fake), vec!["j".to_string()]);

        // Answered without opening: out too.
        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        let paused = [job("p", "ceiling", "Find a flat", false, None)];
        notify(&fake, &paused, &[], &mut shown, 10);
        notify(&fake, &paused, &[], &mut shown, 11);
        assert!(removed(&fake).is_empty());
        let running = [job("p", "running", "Find a flat", false, None)];
        notify(&fake, &running, &[], &mut shown, 12);
        assert_eq!(removed(&fake), vec!["p".to_string()]);
    }

    /// VB t6-31-be M3: a job the user opened before it asked (a typed job watched on the Agent
    /// page) keeps its later "Needs your OK" or pause notice until it is opened again or answered.
    #[test]
    fn a_job_opened_before_it_asked_keeps_its_notice() {
        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        let watched = [job("j", "waiting", "Book a table", false, Some(5))];
        notify(&fake, &watched, &[waiting("r", "j")], &mut shown, 10);
        assert_eq!(fake.shown.lock().unwrap().len(), 1);
        notify(&fake, &watched, &[waiting("r", "j")], &mut shown, 11);
        assert!(
            removed(&fake).is_empty(),
            "the earlier opening doesn't count"
        );
        let again = [job("j", "waiting", "Book a table", false, Some(12))];
        notify(&fake, &again, &[waiting("r", "j")], &mut shown, 13);
        assert_eq!(removed(&fake), vec!["j".to_string()]);

        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        let paused = [job("p", "ceiling", "Find a flat", false, Some(5))];
        notify(&fake, &paused, &[], &mut shown, 10);
        notify(&fake, &paused, &[], &mut shown, 11);
        assert!(removed(&fake).is_empty());
    }

    /// VB t6-31-be L5: notices from before a restart are tracked again, so opening their jobs
    /// still takes them out of the history.
    #[test]
    fn notices_from_before_a_restart_still_leave_when_opened() {
        let mut before = Shown::default();
        let jobs = [
            job("j", "done", "x", true, None),
            job("k", "waiting", "y", false, Some(5)),
        ];
        due(&jobs, &[waiting("r", "k")], &mut before);
        let kept = before.to_store();
        let (mut shown, _) = Shown::at_start(&kept, &jobs, &[waiting("r", "k")], 100);
        let fake = FakeNotifier::default();
        notify(&fake, &jobs, &[waiting("r", "k")], &mut shown, 110);
        assert!(removed(&fake).is_empty(), "nothing opened since the start");
        let later = [
            job("j", "done", "x", true, Some(120)),
            job("k", "waiting", "y", false, Some(5)),
        ];
        notify(&fake, &later, &[], &mut shown, 130);
        assert_eq!(
            removed(&fake),
            vec!["j".to_string(), "k".to_string()],
            "j opened; k answered"
        );
    }

    /// More than MAX_AT_ONCE at once: one summary notice, opening the Agent page.
    #[test]
    fn many_at_once_become_one_summary() {
        let fake = FakeNotifier::default();
        let jobs: Vec<JobView> = (0..5)
            .map(|i| job(&format!("j{i}"), "done", "ok", true, None))
            .collect();
        assert_eq!(notify(&fake, &jobs, &[], &mut Shown::default(), 10), 5);
        let shown = fake.shown.lock().unwrap();
        assert_eq!(
            texts(&shown),
            vec![("5 agent jobs finished or need your OK", "")]
        );
    }

    /// Rule 7: tests show nothing real; the fake records what would have shown.
    #[test]
    fn the_fake_notifier_records_instead_of_showing() {
        let fake = FakeNotifier::default();
        let mut shown = Shown::default();
        let n = notify(
            &fake,
            &[job("j", "done", "Done.", true, None)],
            &[waiting("r", "k")],
            &mut shown,
            10,
        );
        assert_eq!(n, 2);
        assert_eq!(fake.shown.lock().unwrap().len(), 2);
        assert_eq!(notify(&fake, &[], &[], &mut shown, 11), 0);
    }
}
